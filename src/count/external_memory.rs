//! Strict `--memory` budget external counting engine.
//!
//! Two budget-adaptive executors share the exact v3 block/directory serializer and leaf `S_max`
//! invariants (`docs/rkdb-v3-spec.md` §10), producing byte-identical `.rkdb` files:
//!
//! - In-RAM fused v3 file executor (`format_version == 3` file output and `budget >= 3 GiB`, with
//!   automatic fallback to the slab external path if input exceeds RAM during extract): Pass 1
//!   extracts canonical k-mers directly into flat per-slot `Vec<K>` arrays and sorts them once in
//!   place in parallel. If measured peak `RssAnon` exceeds `0.8 * budget`, a minimal number of whole
//!   sorted slot runs are spilled to disk with an exact per-range slice index (`spill_bytes > 0`) and
//!   freed from RAM; otherwise nothing is spilled (`spill_bytes == 0`). Pass 2+3 process `2^r_bits`
//!   lex ranges (aligned with v3 `bucket_id` bounds) in parallel waves, gather each range's slices
//!   from sorted RAM slots and/or `pread` from indexed sorted spill runs, sort/dedup once, encode
//!   512-key v3 blocks once, and stream each wave's encoded ranges in global ascending order straight
//!   to the atomic output `Write` handle. Final `RKIX` index/header/Meta TLV are written once via
//!   `write_v3_index_header_meta`. Zero intermediate `stage` files and one output write pass.
//!
//! - Slab external executor (all other budgets, v2, stdout, or fallback): per-worker fixed-capacity
//!   `BLOCK_KEYS` block pools binned by `p_coarse = min(p, 8)` coarse prefix bits and recycled in place
//!   without `malloc_trim`. Pass 2 sorts/dedups each coarse bin and encodes v3 blocks (or staged
//!   `(key, count)` pairs) once to a staging file; Pass 3 assembles the atomic v3 file (or streams
//!   v2/v3 stdout). Both paths satisfy `spill_bytes > 0 iff estimated_peak_bytes > 0.8 * budget`.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::Arc;
use std::time::Instant;

use crate::database::format_v3::{
    bucket_id_of, count_width_for_max, key_bytes_for_k, pos_write_all, prefix_bits_for_k,
    prepare_v3_write_meta, sha256_and_size_of_files, write_v3_index_header_meta, V3BucketEntry,
    V3InputDigest, V3Metadata, V3Writer, DEFAULT_BLOCK_KEYS,
};
use crate::error::{ProcessingError, ProcessingResult};
use crate::hash::filtering::CountFilter;
use crate::io::atomic::{AtomicFileWriter, OverwritePolicy, LARGE_BUFFER_CAPACITY};
use crate::io::sequence_stream::{SequenceRecord, SequenceStream};
use crate::kmer::extract::{for_each_window, WindowError};

/// Fixed format constant: maximum unique keys in any leaf bucket (`S_max`).
pub const S_MAX_LEAF_KEYS: u64 = 32_768;

/// Safety recursion depth cap (`d_cap`); retained for report/spec compatibility.
pub const MAX_SPLIT_DEPTH: u32 = 24;

/// Minimum accepted `--memory` budget for CLI / executor (parser itself accepts any positive bytes).
pub const MIN_BUDGET_BYTES: u64 = 4 * 1024 * 1024;

const BLOCK_KEYS: usize = 16_384;
const NO_BLOCK: usize = usize::MAX;
const INRAM_BUDGET_THRESHOLD: u64 = 3 * 1024 * 1024 * 1024;

static STATIC_NEXT_TMP: AtomicU64 = AtomicU64::new(1);

fn usage(msg: impl Into<String>) -> ProcessingError {
    ProcessingError::usage(msg)
}

fn invalid(msg: impl Into<String>) -> ProcessingError {
    ProcessingError::invalid_input(msg)
}

fn io_err(ctx: &str, e: io::Error) -> ProcessingError {
    ProcessingError::with_context(ctx.to_string(), e)
}

/// Parse `--memory` unit grammar.
///
/// - `KiB/MiB/GiB/TiB` and `K/M/G/T`: powers of 1024 (`1K = 1024`)
/// - `KB/MB/GB/TB`: powers of 1000
/// - bare number: bytes
/// - integer `N%`: `N` percent (`1..=100`) of `percent_base_bytes`
///
/// Invalid strings return `ProcessingError::usage` (exit code `2`).
pub fn parse_memory_size_bytes(spec: &str, percent_base_bytes: u64) -> ProcessingResult<u64> {
    let s = spec.trim();
    if s.is_empty() {
        return Err(usage(
            "empty --memory size (expected e.g. 2GiB, 512MiB, 50%)",
        ));
    }
    if let Some(pct_str) = s.strip_suffix('%') {
        let pt = pct_str.trim();
        if pt.is_empty() || !pt.bytes().all(|b| b.is_ascii_digit()) {
            return Err(usage(format!(
                "invalid --memory percentage {spec:?}: expected integer 1%..=100%"
            )));
        }
        let pct: u64 = pt
            .parse()
            .map_err(|_| usage(format!("--memory percentage out of range: {spec:?}")))?;
        if pct == 0 || pct > 100 {
            return Err(usage(format!(
                "invalid --memory percentage {spec:?}: must be in 1%..=100%"
            )));
        }
        let bytes_u128 = (percent_base_bytes as u128)
            .checked_mul(pct as u128)
            .ok_or_else(|| usage("percentage memory computation overflow"))?
            / 100;
        let bytes =
            u64::try_from(bytes_u128).map_err(|_| usage("--memory percentage exceeds u64"))?;
        if bytes == 0 {
            return Err(usage(format!(
                "--memory percentage {spec:?} rounds to zero bytes"
            )));
        }
        return Ok(bytes);
    }

    let split_at = s
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(s.len());
    let (num_part, unit_part) = s.split_at(split_at);
    if num_part.is_empty() {
        return Err(usage(format!(
            "invalid --memory size {spec:?}: missing number before unit {unit_part:?}"
        )));
    }
    let mult: u128 = match unit_part.to_ascii_lowercase().as_str() {
        "" => 1,
        "k" | "kib" => 1 << 10,
        "m" | "mib" => 1 << 20,
        "g" | "gib" => 1 << 30,
        "t" | "tib" => 1 << 40,
        "kb" => 1_000,
        "mb" => 1_000_000,
        "gb" => 1_000_000_000,
        "tb" => 1_000_000_000_000,
        _ => {
            return Err(usage(format!(
                "invalid --memory unit in {spec:?}; use KiB/MiB/GiB (or K/M/G = 1024), KB/MB/GB (=1000), bare bytes, or N%"
            )));
        }
    };

    let bytes_u128 = if num_part.bytes().all(|b| b.is_ascii_digit()) {
        let n: u128 = num_part
            .parse()
            .map_err(|_| usage(format!("--memory number too large: {spec:?}")))?;
        n.checked_mul(mult)
            .ok_or_else(|| usage(format!("--memory size overflow: {spec:?}")))?
    } else {
        let parts: Vec<&str> = num_part.split('.').collect();
        if parts.len() != 2
            || parts[0].is_empty()
            || parts[1].is_empty()
            || !parts[0].bytes().all(|b| b.is_ascii_digit())
            || !parts[1].bytes().all(|b| b.is_ascii_digit())
        {
            return Err(usage(format!("invalid --memory number in {spec:?}")));
        }
        let n: f64 = num_part
            .parse::<f64>()
            .map_err(|_| usage(format!("invalid --memory number in {spec:?}")))?;
        if !n.is_finite() || n <= 0.0 || n * (mult as f64) > (u64::MAX as f64) {
            return Err(usage(format!("--memory size out of range: {spec:?}")));
        }
        (n * (mult as f64)) as u128
    };

    if bytes_u128 == 0 {
        return Err(usage(format!("--memory budget must be positive: {spec:?}")));
    }
    u64::try_from(bytes_u128)
        .map_err(|_| usage(format!("--memory size exceeds u64 bytes: {spec:?}")))
}

#[cfg(target_os = "linux")]
fn read_proc_meminfo_kb(key: &str) -> Option<u64> {
    let txt = fs::read_to_string("/proc/meminfo").ok()?;
    for line in txt.lines() {
        if let Some(rest) = line.strip_prefix(key) {
            let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
            return kb.checked_mul(1024);
        }
    }
    None
}

/// Available system memory bytes (`MemAvailable` on Linux).
pub fn available_memory_bytes() -> u64 {
    #[cfg(target_os = "linux")]
    {
        if let Some(v) =
            read_proc_meminfo_kb("MemAvailable:").or_else(|| read_proc_meminfo_kb("MemFree:"))
        {
            if v > 0 {
                return v;
            }
        }
    }
    #[cfg(unix)]
    unsafe {
        // SAFETY: sysconf with constant selector takes no pointers and is always safe.
        let pages = libc::sysconf(libc::_SC_PHYS_PAGES);
        let page_size = libc::sysconf(libc::_SC_PAGESIZE);
        if pages > 0 && page_size > 0 {
            return (pages as u64).saturating_mul(page_size as u64);
        }
    }
    4 * 1024 * 1024 * 1024
}

/// Tightest finite cgroup v2 `memory.max` limit on our own cgroup path (walking leaf to root).
pub fn cgroup_memory_max_bytes() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let cg_txt = fs::read_to_string("/proc/self/cgroup").ok()?;
        let rel = cg_txt.lines().find_map(|l| {
            let mut it = l.splitn(3, ':');
            if it.next()? == "0" && it.next()?.is_empty() {
                it.next().map(|s| s.to_string())
            } else {
                None
            }
        })?;
        let mut cur = PathBuf::from("/sys/fs/cgroup");
        cur.push(rel.trim_matches('/'));
        loop {
            if let Ok(txt) = fs::read_to_string(cur.join("memory.max")) {
                let t = txt.trim();
                if t != "max" {
                    if let Ok(v) = t.parse::<u64>() {
                        if v > 0 {
                            return Some(v);
                        }
                    }
                }
            }
            if !cur.pop() {
                break;
            }
            let s = cur.to_string_lossy().into_owned();
            if s.is_empty() || !s.starts_with("/sys/fs/cgroup") {
                break;
            }
        }
    }
    None
}

/// Percentage base for `N%` budgets: `min(available_memory, finite cgroup memory.max)` when present.
pub fn percent_base_memory_bytes() -> u64 {
    let avail = available_memory_bytes();
    match cgroup_memory_max_bytes() {
        Some(cm) => avail.min(cm),
        None => avail,
    }
}

/// Default budget: `min(available * 0.5, cgroup memory.max * 0.8)` per SPEC §10.2.
pub fn default_memory_budget_bytes() -> u64 {
    let avail_half = available_memory_bytes() / 2;
    let b = match cgroup_memory_max_bytes() {
        Some(cm) => avail_half.min((cm as u128 * 8 / 10) as u64),
        None => avail_half,
    };
    b.max(1)
}

/// Exact integer `ceil(log2(n / s_max))` for `n > s_max`, else `0` (`d_max` formula).
pub fn max_split_depth_for(n: u64, s_max: u64) -> u32 {
    if s_max == 0 || n <= s_max {
        return 0;
    }
    let target = n as u128;
    let mut cap = s_max as u128;
    let mut d = 0u32;
    while cap < target {
        d += 1;
        cap = cap.checked_shl(1).unwrap_or(u128::MAX);
        if cap == u128::MAX {
            break;
        }
    }
    d
}

#[inline]
fn over_80(candidate: u64, budget: u64) -> bool {
    (candidate as u128) * 10 > (budget as u128) * 8
}

#[cfg(target_os = "linux")]
fn read_rss_anon_bytes() -> Option<u64> {
    let s = fs::read_to_string("/proc/self/status").ok()?;
    for line in s.lines() {
        if let Some(rest) = line.strip_prefix("RssAnon:") {
            let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
            return kb.checked_mul(1024);
        }
    }
    None
}

#[cfg(not(target_os = "linux"))]
fn read_rss_anon_bytes() -> Option<u64> {
    None
}

fn malloc_trim_heap() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        // SAFETY: malloc_trim(0) takes an integer pad and no pointers; standard glibc API.
        let _ = libc::malloc_trim(0);
    }
}

#[cfg(unix)]
fn filesystem_available_bytes(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe {
        // SAFETY: statvfs is a plain-old-data struct with no interior pointers.
        std::mem::zeroed()
    };
    let rc = unsafe {
        // SAFETY: c_path is a valid NUL-terminated path to an existing directory and st is a
        // valid writable statvfs struct for the duration of the call.
        libc::statvfs(c_path.as_ptr(), &mut st)
    };
    if rc != 0 {
        return None;
    }
    let avail = (st.f_bavail as u128).saturating_mul(st.f_frsize as u128);
    Some(avail.min(u128::from(u64::MAX)) as u64)
}

#[cfg(not(unix))]
fn filesystem_available_bytes(_path: &Path) -> Option<u64> {
    None
}

struct TempWorkspace {
    dir: PathBuf,
}

impl TempWorkspace {
    fn create(preferred: Option<&Path>) -> ProcessingResult<Self> {
        let base = preferred.map(Path::to_path_buf).unwrap_or_else(|| {
            if let Some(v) = std::env::var_os("RUSTKMER_TMPDIR") {
                PathBuf::from(v)
            } else {
                std::env::temp_dir()
            }
        });
        fs::create_dir_all(&base).map_err(|e| io_err("create temp parent directory failed", e))?;
        let pid = std::process::id();
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        for _ in 0..64 {
            let seq = STATIC_NEXT_TMP.fetch_add(1, AtomicOrdering::Relaxed);
            let name = format!(
                "rustkmer-budget-{pid}-{:x}",
                seed ^ seq.wrapping_mul(0x9E37_79B9_7F4A_7C15)
            );
            let dir = base.join(name);
            match fs::create_dir(&dir) {
                Ok(()) => return Ok(Self { dir }),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(io_err("create unique temp workspace failed", e)),
            }
        }
        Err(ProcessingError::new(
            "failed to allocate unique temp directory name",
        ))
    }

    fn path(&self) -> &Path {
        &self.dir
    }
}

impl Drop for TempWorkspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct LeafBucketStats {
    pub interval_lo: u128,
    pub interval_hi: u128,
    pub leaf_distinct: u64,
    pub emitted_keys: u64,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ExternalMemoryReport {
    pub budget_bytes: u64,
    pub estimated_peak_bytes: u64,
    pub spill_bytes: u64,
    pub spilled: bool,
    pub s_max: u64,
    pub prefix_bits: u8,
    pub d_cap: u32,
    pub initial_bucket_count: u64,
    pub non_empty_initial_buckets: u64,
    pub leaf_count: u64,
    pub empty_leaf_buckets: u64,
    pub max_leaf_keys: u64,
    pub min_leaf_keys: u64,
    pub mean_leaf_keys: f64,
    pub p50_leaf_keys: u64,
    pub p95_leaf_keys: u64,
    pub leaf_skew_max_mean: f64,
    pub deep_cut_leaves: u64,
    pub total_distinct: u64,
    pub emitted_distinct: u64,
    pub total_observations: u64,
    pub threads_used: usize,
    pub split_tree_hash: u64,
    pub pass1_wall_s: f64,
    pub pass2_wall_s: f64,
    pub assemble_wall_s: f64,
    pub leaves: Vec<LeafBucketStats>,
}

#[derive(Debug, Clone)]
pub struct ExternalCountRequest<'a> {
    pub input_paths: &'a [PathBuf],
    pub kmer_size: usize,
    pub canonical: bool,
    pub threads: usize,
    pub min_count: Option<u64>,
    pub max_count: Option<u64>,
    pub format_version: u16,
    pub budget_bytes: u64,
    pub temp_parent: Option<PathBuf>,
}

fn quantile_sorted(sorted_vals: &[u64], q_pct: usize) -> u64 {
    if sorted_vals.is_empty() {
        return 0;
    }
    let idx = (sorted_vals.len() - 1) * q_pct / 100;
    sorted_vals[idx]
}

trait KeyRepr: Copy + Eq + Ord + Send + Sync + 'static {
    fn from_u128(v: u128) -> Self;
    fn to_u128(self) -> u128;
}

impl KeyRepr for u64 {
    #[inline]
    fn from_u128(v: u128) -> Self {
        v as u64
    }
    #[inline]
    fn to_u128(self) -> u128 {
        u128::from(self)
    }
}

impl KeyRepr for u128 {
    #[inline]
    fn from_u128(v: u128) -> Self {
        v
    }
    #[inline]
    fn to_u128(self) -> u128 {
        self
    }
}

#[inline]
fn key_width(k_le32: bool) -> usize {
    if k_le32 {
        8
    } else {
        16
    }
}

#[inline]
fn push_key_le(key: u128, k_le32: bool, out: &mut Vec<u8>) {
    if k_le32 {
        out.extend_from_slice(&(key as u64).to_le_bytes());
    } else {
        out.extend_from_slice(&key.to_le_bytes());
    }
}

#[inline]
fn read_key_le(chunk: &[u8], k_le32: bool) -> u128 {
    if k_le32 {
        let mut b = [0u8; 8];
        b.copy_from_slice(&chunk[0..8]);
        u128::from(u64::from_le_bytes(b))
    } else {
        let mut b = [0u8; 16];
        b.copy_from_slice(&chunk[0..16]);
        u128::from_le_bytes(b)
    }
}

fn read_at_exact(file: &File, mut buf: &mut [u8], mut offset: u64) -> ProcessingResult<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        while !buf.is_empty() {
            match file.read_at(buf, offset) {
                Ok(0) => return Err(invalid("unexpected EOF while reading external file")),
                Ok(n) => {
                    buf = &mut buf[n..];
                    offset += n as u64;
                }
                Err(ref e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(io_err("pread on external file failed", e)),
            }
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        while !buf.is_empty() {
            match file.seek_read(buf, offset) {
                Ok(0) => return Err(invalid("unexpected EOF while reading external file")),
                Ok(n) => {
                    buf = &mut buf[n..];
                    offset += n as u64;
                }
                Err(ref e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(io_err("seek_read on external file failed", e)),
            }
        }
        Ok(())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (file, buf, offset);
        Err(invalid("external reader unsupported on this OS"))
    }
}

fn plain_file_kind(file: &File) -> ProcessingResult<crate::count::engine::SequenceKind> {
    let mut head = [0u8; 256];
    read_at_exact(file, &mut head, 0)?;
    for &b in &head {
        if b != b'\n' && b != b'\r' && b != b' ' && b != b'\t' {
            return Ok(if b == b'>' {
                crate::count::engine::SequenceKind::Fasta
            } else {
                crate::count::engine::SequenceKind::Fastq
            });
        }
    }
    Ok(crate::count::engine::SequenceKind::Fastq)
}

type V3InputDigestVec = Vec<crate::database::format_v3::V3InputDigest>;

struct BgInputDigests {
    handle: Option<std::thread::JoinHandle<ProcessingResult<V3InputDigestVec>>>,
}

impl BgInputDigests {
    fn spawn(paths: Vec<PathBuf>) -> Self {
        Self {
            handle: Some(std::thread::spawn(move || sha256_and_size_of_files(&paths))),
        }
    }

    fn join(mut self) -> ProcessingResult<V3InputDigestVec> {
        if let Some(h) = self.handle.take() {
            h.join()
                .map_err(|_| ProcessingError::new("background input SHA-256 thread panicked"))?
        } else {
            Ok(Vec::new())
        }
    }
}

impl Drop for BgInputDigests {
    fn drop(&mut self) {
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

// ---------------------------------------------------------------------------
// Shared config, errors, parsing helpers, and exact v3 block encoder
// ---------------------------------------------------------------------------

enum PassError {
    Proc(ProcessingError),
    RetrySequenceStream,
    BudgetFallback,
}

impl From<ProcessingError> for PassError {
    fn from(e: ProcessingError) -> Self {
        Self::Proc(e)
    }
}

impl PassError {
    fn into_proc(self) -> ProcessingError {
        match self {
            Self::Proc(e) => e,
            Self::RetrySequenceStream => {
                ProcessingError::new("external sequence stream fallback exhausted")
            }
            Self::BudgetFallback => ProcessingError::new("external budget fallback exhausted"),
        }
    }
}

type PassResult<T> = Result<T, PassError>;

impl From<PassError> for ProcessingError {
    fn from(e: PassError) -> Self {
        e.into_proc()
    }
}

#[derive(Clone, Copy)]
struct ExtRunCfg {
    k: usize,
    k_u16: u16,
    canonical: bool,
    p: u8,
    key_bytes: u8,
    stride: usize,
    k_le32: bool,
    min_count: Option<u64>,
    max_count: Option<u64>,
    emit_v3_blocks: bool,
}

fn map_window_err(e: WindowError<ProcessingError>) -> PassError {
    match e {
        WindowError::InvalidK(bad_k) => {
            PassError::Proc(crate::error::KmerError::InvalidKmerSize(bad_k as u32).into())
        }
        WindowError::Emit(err) => PassError::Proc(err),
    }
}

fn slice_next_line<'a>(buf: &'a [u8], pos: &mut usize) -> Option<&'a [u8]> {
    if *pos >= buf.len() {
        return None;
    }
    let start = *pos;
    let rest = &buf[start..];
    let (line_end, next_pos) = match rest.iter().position(|&b| b == b'\n') {
        Some(rel) => (start + rel, start + rel + 1),
        None => (buf.len(), buf.len()),
    };
    *pos = next_pos;
    let mut line = &buf[start..line_end];
    if line.last() == Some(&b'\r') {
        line = &line[..line.len() - 1];
    }
    Some(line)
}

fn is_printable_ascii_slice(s: &[u8]) -> bool {
    s.iter().all(|&b| (0x21..=0x7e).contains(&b))
}

type PlainChunkMeta = (Vec<File>, Vec<(usize, u64, u64)>);
type RoundBatch = (Vec<u8>, Vec<(u32, u32)>);
type WorkerSpillOut = (usize, Vec<Vec<DiskExtent>>, u64, Arc<File>);

fn collect_plain_fastq_chunks(
    req: &ExternalCountRequest<'_>,
    target_input_chunk: u64,
) -> Option<PlainChunkMeta> {
    if req.input_paths.is_empty() {
        return None;
    }
    let mut plain_files: Vec<File> = Vec::new();
    let mut plain_chunks: Vec<(usize, u64, u64)> = Vec::new();
    for input_path in req.input_paths {
        let file_len = crate::count::pipeline::plain_parallel_candidate(input_path)?;
        let file = crate::count::pipeline::open_plain_file(input_path).ok()?;
        let kind = plain_file_kind(&file).ok()?;
        if kind != crate::count::engine::SequenceKind::Fastq {
            return None;
        }
        let ranges = crate::count::pipeline::compute_plain_chunk_ranges(
            &file,
            file_len,
            kind,
            target_input_chunk,
        )?;
        let fi = plain_files.len();
        plain_files.push(file);
        for (s, e) in ranges {
            plain_chunks.push((fi, s, e));
        }
    }
    Some((plain_files, plain_chunks))
}

fn encode_v3_block_generic<K: KeyRepr>(
    pairs: &[(K, u64)],
    key_bytes: u8,
    out: &mut Vec<u8>,
) -> ProcessingResult<u64> {
    if pairs.is_empty() {
        return Ok(0);
    }
    let kb = usize::from(key_bytes);
    let rec_n = pairs.len();
    if rec_n > DEFAULT_BLOCK_KEYS as usize || rec_n > u16::MAX as usize {
        return Err(invalid("v3 block exceeds block key capacity"));
    }
    let mut max_c = 1u64;
    for &(_, c) in pairs {
        if c == 0 {
            return Err(invalid("v3 entries must have count >= 1"));
        }
        if c > max_c {
            max_c = c;
        }
    }
    let cw = count_width_for_max(max_c);
    let stride = kb + usize::from(cw);
    let block_bytes = 8usize
        .checked_add(
            rec_n
                .checked_mul(stride)
                .ok_or_else(|| invalid("block_bytes overflow"))?,
        )
        .ok_or_else(|| invalid("block_bytes overflow"))?;
    let block_bytes_u32 =
        u32::try_from(block_bytes).map_err(|_| invalid("block_bytes exceeds u32"))?;
    let rec_n_u16 = u16::try_from(rec_n).map_err(|_| invalid("block record count > u16"))?;

    out.reserve(block_bytes);
    out.push(cw);
    out.push(0);
    out.extend_from_slice(&rec_n_u16.to_le_bytes());
    out.extend_from_slice(&block_bytes_u32.to_le_bytes());
    match cw {
        1 => {
            for &(k, c) in pairs {
                let be = k.to_u128().to_be_bytes();
                out.extend_from_slice(&be[16 - kb..]);
                out.push(c as u8);
            }
        }
        2 => {
            for &(k, c) in pairs {
                let be = k.to_u128().to_be_bytes();
                out.extend_from_slice(&be[16 - kb..]);
                out.extend_from_slice(&(c as u16).to_le_bytes());
            }
        }
        4 => {
            for &(k, c) in pairs {
                let be = k.to_u128().to_be_bytes();
                out.extend_from_slice(&be[16 - kb..]);
                out.extend_from_slice(&(c as u32).to_le_bytes());
            }
        }
        _ => {
            for &(k, c) in pairs {
                let be = k.to_u128().to_be_bytes();
                out.extend_from_slice(&be[16 - kb..]);
                out.extend_from_slice(&c.to_le_bytes());
            }
        }
    }
    Ok(block_bytes as u64)
}

struct GroupOut {
    byte_len: u64,
    entries: Vec<V3BucketEntry>,
    rel_offsets: Vec<u32>,
    total_obs: u64,
    non_empty_bids: u64,
    leaves: Vec<LeafBucketStats>,
    bytes: Vec<u8>,
}

struct BinDedupSink<K: KeyRepr> {
    k_u16: u16,
    p: u8,
    key_bytes: u8,
    emit_v3_blocks: bool,
    filter: CountFilter,

    block_pairs: Vec<(K, u64)>,
    out_bytes: Vec<u8>,
    cur_emit_bid: Option<u32>,
    cur_bucket_id: u32,
    cur_bucket_first_key: u128,
    cur_bucket_group_start_byte: u64,
    cur_bucket_block_count: u32,
    cur_bucket_rec_count: u64,

    entries: Vec<V3BucketEntry>,
    rel_offsets: Vec<u32>,

    leaves: Vec<LeafBucketStats>,
    leaf_lo: u128,
    leaf_hi: u128,
    leaf_n: u64,
    leaf_emit: u64,

    non_empty_bids: u64,
    last_unfiltered_bid: Option<u32>,
    total_obs: u64,
}

impl<K: KeyRepr> BinDedupSink<K> {
    fn new(cfg: &ExtRunCfg, out_bytes: Vec<u8>) -> Self {
        Self {
            k_u16: cfg.k_u16,
            p: cfg.p,
            key_bytes: cfg.key_bytes,
            emit_v3_blocks: cfg.emit_v3_blocks,
            filter: CountFilter::new(cfg.min_count, cfg.max_count),
            block_pairs: Vec::with_capacity(DEFAULT_BLOCK_KEYS as usize),
            out_bytes,
            cur_emit_bid: None,
            cur_bucket_id: 0,
            cur_bucket_first_key: 0,
            cur_bucket_group_start_byte: 0,
            cur_bucket_block_count: 0,
            cur_bucket_rec_count: 0,
            entries: Vec::new(),
            rel_offsets: Vec::new(),
            leaves: Vec::new(),
            leaf_lo: 0,
            leaf_hi: 0,
            leaf_n: 0,
            leaf_emit: 0,
            non_empty_bids: 0,
            last_unfiltered_bid: None,
            total_obs: 0,
        }
    }

    #[inline]
    fn flush_block(&mut self) -> ProcessingResult<()> {
        if self.block_pairs.is_empty() {
            return Ok(());
        }
        let rel = u32::try_from(
            (self.out_bytes.len() as u64)
                .checked_sub(self.cur_bucket_group_start_byte)
                .ok_or_else(|| invalid("bucket relative block offset underflow"))?,
        )
        .map_err(|_| invalid("bucket relative block offset exceeds u32"))?;
        self.rel_offsets.push(rel);
        encode_v3_block_generic(&self.block_pairs, self.key_bytes, &mut self.out_bytes)?;
        self.cur_bucket_block_count = self
            .cur_bucket_block_count
            .checked_add(1)
            .ok_or_else(|| invalid("bucket block_count overflow"))?;
        self.cur_bucket_rec_count = self
            .cur_bucket_rec_count
            .checked_add(self.block_pairs.len() as u64)
            .ok_or_else(|| invalid("bucket record_count overflow"))?;
        self.block_pairs.clear();
        Ok(())
    }

    fn close_bucket(&mut self) {
        if self.cur_emit_bid.is_none() {
            return;
        }
        let end_off = self.out_bytes.len() as u64;
        self.entries.push(V3BucketEntry {
            bucket_id: self.cur_bucket_id,
            block_count: self.cur_bucket_block_count,
            record_count: self.cur_bucket_rec_count,
            data_offset: self.cur_bucket_group_start_byte,
            byte_len: end_off - self.cur_bucket_group_start_byte,
            first_key: self.cur_bucket_first_key,
        });
        self.cur_emit_bid = None;
    }

    #[inline]
    fn on_unique(&mut self, key: K, cnt: u64) -> PassResult<()> {
        let key_u128 = key.to_u128();
        let bid = bucket_id_of(key_u128, self.k_u16, self.p);
        if self.last_unfiltered_bid != Some(bid) {
            self.non_empty_bids = self
                .non_empty_bids
                .checked_add(1)
                .ok_or_else(|| PassError::Proc(ProcessingError::overflow("bid count overflow")))?;
            self.last_unfiltered_bid = Some(bid);
        }

        let passes = self.filter.passes(cnt);
        let emit_inc = if passes { 1 } else { 0 };
        if self.leaf_n == 0 {
            self.leaf_lo = key_u128;
            self.leaf_hi = key_u128;
            self.leaf_n = 1;
            self.leaf_emit = emit_inc;
        } else {
            self.leaf_hi = key_u128;
            self.leaf_n += 1;
            self.leaf_emit += emit_inc;
        }
        if self.leaf_n == S_MAX_LEAF_KEYS {
            self.leaves.push(LeafBucketStats {
                interval_lo: self.leaf_lo,
                interval_hi: self.leaf_hi,
                leaf_distinct: self.leaf_n,
                emitted_keys: self.leaf_emit,
            });
            self.leaf_n = 0;
            self.leaf_emit = 0;
        }

        if passes {
            self.total_obs = self.total_obs.checked_add(cnt).ok_or_else(|| {
                PassError::Proc(ProcessingError::overflow("total_obs u64 overflow"))
            })?;
            if self.emit_v3_blocks {
                if self.cur_emit_bid != Some(bid) {
                    if self.cur_emit_bid.is_some() {
                        self.flush_block()?;
                        self.close_bucket();
                    }
                    self.cur_emit_bid = Some(bid);
                    self.cur_bucket_id = bid;
                    self.cur_bucket_first_key = key_u128;
                    self.cur_bucket_group_start_byte = self.out_bytes.len() as u64;
                    self.cur_bucket_block_count = 0;
                    self.cur_bucket_rec_count = 0;
                }
                self.block_pairs.push((key, cnt));
                if self.block_pairs.len() == DEFAULT_BLOCK_KEYS as usize {
                    self.flush_block()?;
                }
            } else {
                self.out_bytes.extend_from_slice(&key_u128.to_le_bytes());
                self.out_bytes.extend_from_slice(&cnt.to_le_bytes());
            }
        }
        Ok(())
    }

    fn finish_group(mut self) -> PassResult<GroupOut> {
        if self.leaf_n > 0 {
            self.leaves.push(LeafBucketStats {
                interval_lo: self.leaf_lo,
                interval_hi: self.leaf_hi,
                leaf_distinct: self.leaf_n,
                emitted_keys: self.leaf_emit,
            });
            self.leaf_n = 0;
            self.leaf_emit = 0;
        }
        if self.emit_v3_blocks && self.cur_emit_bid.is_some() {
            self.flush_block()?;
            self.close_bucket();
        }
        let byte_len = self.out_bytes.len() as u64;
        Ok(GroupOut {
            byte_len,
            entries: self.entries,
            rel_offsets: self.rel_offsets,
            total_obs: self.total_obs,
            non_empty_bids: self.non_empty_bids,
            leaves: self.leaves,
            bytes: self.out_bytes,
        })
    }
}

fn feed_sorted_unique_slice<K: KeyRepr>(
    sorted: &[K],
    sink: &mut BinDedupSink<K>,
) -> PassResult<()> {
    let n = sorted.len();
    let mut i = 0usize;
    while i < n {
        let key = sorted[i];
        let mut j = i + 1;
        while j < n && sorted[j] == key {
            j += 1;
        }
        let cnt = (j - i) as u64;
        sink.on_unique(key, cnt)?;
        i = j;
    }
    Ok(())
}

fn read_keys_into<K: KeyRepr>(
    file: &File,
    offset: u64,
    count: usize,
    k_le32: bool,
    stride: usize,
    raw_buf: &mut Vec<u8>,
    out: &mut Vec<K>,
) -> ProcessingResult<()> {
    let mut done = 0usize;
    let mut cur_off = offset;
    while done < count {
        let chunk_keys = (count - done).min(16_384);
        let nbytes = chunk_keys * stride;
        if raw_buf.len() < nbytes {
            raw_buf.resize(nbytes, 0);
        }
        read_at_exact(file, &mut raw_buf[..nbytes], cur_off)?;
        for ch in raw_buf[..nbytes].chunks_exact(stride) {
            out.push(K::from_u128(read_key_le(ch, k_le32)));
        }
        cur_off += nbytes as u64;
        done += chunk_keys;
    }
    Ok(())
}

fn write_sorted_keys_to_file<K: KeyRepr>(
    path: &Path,
    sorted: &[K],
    k_le32: bool,
) -> ProcessingResult<()> {
    let f = File::create(path).map_err(|e| io_err("create sub-run file failed", e))?;
    let mut bw = BufWriter::with_capacity(1024 * 1024, f);
    let mut tmp: Vec<u8> = Vec::with_capacity(16 * 16_384);
    for chunk in sorted.chunks(16_384) {
        tmp.clear();
        for &k in chunk {
            push_key_le(k.to_u128(), k_le32, &mut tmp);
        }
        bw.write_all(&tmp)
            .map_err(|e| io_err("write sub-run file failed", e))?;
    }
    bw.flush()
        .map_err(|e| io_err("flush sub-run file failed", e))?;
    Ok(())
}

struct RunCursor {
    file: File,
    buf: Vec<u8>,
    pos: usize,
    valid: usize,
    keys_left: u64,
    k_le32: bool,
    stride: usize,
}

impl RunCursor {
    fn open(path: &Path, keys: u64, k_le32: bool) -> ProcessingResult<Self> {
        let file = File::open(path).map_err(|e| io_err("open sub-run cursor failed", e))?;
        Ok(Self {
            file,
            buf: vec![0u8; 256 * 1024],
            pos: 0,
            valid: 0,
            keys_left: keys,
            k_le32,
            stride: key_width(k_le32),
        })
    }

    fn next_key(&mut self) -> ProcessingResult<Option<u128>> {
        if self.keys_left == 0 {
            return Ok(None);
        }
        if self.pos + self.stride > self.valid {
            let want = self
                .buf
                .len()
                .min((self.keys_left as usize).saturating_mul(self.stride));
            let mut filled = 0usize;
            while filled < want {
                let n = self
                    .file
                    .read(&mut self.buf[filled..want])
                    .map_err(|e| io_err("read sub-run cursor failed", e))?;
                if n == 0 {
                    break;
                }
                filled += n;
            }
            if filled < self.stride {
                return Err(invalid("truncated sub-run file during merge"));
            }
            self.pos = 0;
            self.valid = filled;
        }
        let key = read_key_le(&self.buf[self.pos..self.pos + self.stride], self.k_le32);
        self.pos += self.stride;
        self.keys_left -= 1;
        Ok(Some(key))
    }
}

fn write_merged_group_to_file(
    group: &[(PathBuf, u64)],
    out_path: &Path,
    k_le32: bool,
) -> PassResult<u64> {
    let f = File::create(out_path).map_err(|e| io_err("create merged run failed", e))?;
    let mut bw = BufWriter::with_capacity(1024 * 1024, f);
    let mut tmp: Vec<u8> = Vec::with_capacity(16 * 16_384);
    let mut cursors: Vec<RunCursor> = Vec::with_capacity(group.len());
    let mut heap: BinaryHeap<Reverse<(u128, usize)>> = BinaryHeap::new();
    for (ri, (path, keys)) in group.iter().enumerate() {
        let mut rc = RunCursor::open(path, *keys, k_le32)?;
        if let Some(k0) = rc.next_key()? {
            heap.push(Reverse((k0, ri)));
        }
        cursors.push(rc);
    }

    let mut written = 0u64;
    while let Some(Reverse((key, ri))) = heap.pop() {
        if let Some(nk) = cursors[ri].next_key()? {
            heap.push(Reverse((nk, ri)));
        }
        push_key_le(key, k_le32, &mut tmp);
        if tmp.len() >= 16 * 16_384 {
            bw.write_all(&tmp)
                .map_err(|e| io_err("write merged run failed", e))?;
            tmp.clear();
        }
        written = written.checked_add(1).ok_or_else(|| {
            PassError::Proc(ProcessingError::overflow("merged run count overflow"))
        })?;
    }
    if !tmp.is_empty() {
        bw.write_all(&tmp)
            .map_err(|e| io_err("write merged run tail failed", e))?;
    }
    bw.flush()
        .map_err(|e| io_err("flush merged run failed", e))?;
    drop(bw);
    drop(cursors);
    Ok(written)
}

fn safe_subrun_fan_in(num_p2_workers: usize) -> usize {
    let nw = num_p2_workers.clamp(1, 16);
    // Total simultaneously open sub-run cursors across all Pass 2 tasks is strictly
    // bounded by nw * fan_in <= 140 (far below macOS RLIMIT_NOFILE=256).
    ((144usize.saturating_sub(nw)) / nw).clamp(8, 64)
}

fn flush_sorted_sub_run<K: KeyRepr>(
    subrun_dir: &Path,
    file_prefix: &str,
    idx: usize,
    k_le32: bool,
    buf: &mut Vec<K>,
) -> PassResult<(PathBuf, u64)> {
    buf.sort_unstable();
    let path = subrun_dir.join(format!("{file_prefix}_{idx}.bin"));
    write_sorted_keys_to_file(&path, buf, k_le32)?;
    let n = buf.len() as u64;
    buf.clear();
    Ok((path, n))
}

/// Packs all RAM blocks and spilled extents of one coarse bin into large, contiguous sorted
/// sub-run files of `chunk_target_keys` keys each (at most one tail run smaller than that).
/// Never emits one tiny file per worker block, avoiding sub-run file explosions at high `-t`.
#[allow(clippy::too_many_arguments)]
fn write_packed_sub_runs<K: KeyRepr>(
    mem_blocks: &[Vec<K>],
    disk_exts: &[DiskExtent],
    spill_files: &[Option<Arc<File>>],
    subrun_dir: &Path,
    file_prefix: &str,
    chunk_target_keys: usize,
    k_le32: bool,
    stride: usize,
    scratch: &mut Vec<K>,
    raw_byte_buf: &mut Vec<u8>,
) -> PassResult<Vec<(PathBuf, u64)>> {
    let chunk_target_keys = chunk_target_keys.max(1);
    scratch.clear();
    let mut sub_runs: Vec<(PathBuf, u64)> = Vec::new();

    for blk in mem_blocks {
        let mut off = 0usize;
        while off < blk.len() {
            let space = chunk_target_keys.saturating_sub(scratch.len()).max(1);
            let take = space.min(blk.len() - off);
            scratch.extend_from_slice(&blk[off..off + take]);
            off += take;
            if scratch.len() >= chunk_target_keys {
                let idx = sub_runs.len();
                sub_runs.push(flush_sorted_sub_run(
                    subrun_dir,
                    file_prefix,
                    idx,
                    k_le32,
                    scratch,
                )?);
            }
        }
    }

    for ext in disk_exts {
        let f = spill_files[ext.file_idx as usize]
            .as_ref()
            .ok_or_else(|| PassError::Proc(invalid("missing spill read handle for extent")))?;
        let mut done = 0u64;
        while done < u64::from(ext.count) {
            let space = chunk_target_keys.saturating_sub(scratch.len()).max(1) as u64;
            let cn = (u64::from(ext.count) - done).min(space);
            read_keys_into(
                f,
                ext.offset + done * stride as u64,
                cn as usize,
                k_le32,
                stride,
                raw_byte_buf,
                scratch,
            )?;
            done += cn;
            if scratch.len() >= chunk_target_keys {
                let idx = sub_runs.len();
                sub_runs.push(flush_sorted_sub_run(
                    subrun_dir,
                    file_prefix,
                    idx,
                    k_le32,
                    scratch,
                )?);
            }
        }
    }

    if !scratch.is_empty() {
        let idx = sub_runs.len();
        sub_runs.push(flush_sorted_sub_run(
            subrun_dir,
            file_prefix,
            idx,
            k_le32,
            scratch,
        )?);
    }
    Ok(sub_runs)
}

fn dedup_sub_runs_into_sink<K: KeyRepr>(
    mut runs: Vec<(PathBuf, u64)>,
    tag_prefix: &str,
    out_dir: &Path,
    k_le32: bool,
    fan_in: usize,
    sink: &mut BinDedupSink<K>,
) -> PassResult<()> {
    let fan_in = fan_in.max(2);
    let mut round = 0usize;
    while runs.len() > fan_in {
        let mut next_runs: Vec<(PathBuf, u64)> = Vec::new();
        for (gi, group) in runs.chunks(fan_in).enumerate() {
            if group.len() == 1 {
                // Single-run groups pass through untouched into the next round; only delete
                // inputs that were actually merged into a new file below.
                next_runs.push(group[0].clone());
            } else {
                let out_path = out_dir.join(format!("{tag_prefix}_m{round}_{gi}.bin"));
                let n_out = write_merged_group_to_file(group, &out_path, k_le32)?;
                next_runs.push((out_path, n_out));
                for (p, _) in group {
                    let _ = fs::remove_file(p);
                }
            }
        }
        runs = next_runs;
        round += 1;
    }

    let mut cursors: Vec<RunCursor> = Vec::with_capacity(runs.len());
    let mut heap: BinaryHeap<Reverse<(u128, usize)>> = BinaryHeap::new();
    for (ri, (path, keys)) in runs.iter().enumerate() {
        let mut rc = RunCursor::open(path, *keys, k_le32)?;
        if let Some(k0) = rc.next_key()? {
            heap.push(Reverse((k0, ri)));
        }
        cursors.push(rc);
    }
    let mut prev_key: Option<u128> = None;
    let mut run_cnt = 0u64;
    while let Some(Reverse((key, ri))) = heap.pop() {
        if let Some(nk) = cursors[ri].next_key()? {
            heap.push(Reverse((nk, ri)));
        }
        match prev_key {
            Some(pk) if pk == key => {
                run_cnt = run_cnt.checked_add(1).ok_or_else(|| {
                    PassError::Proc(ProcessingError::overflow("count overflow in k-way merge"))
                })?;
            }
            _ => {
                if let Some(pk) = prev_key {
                    sink.on_unique(K::from_u128(pk), run_cnt)?;
                }
                prev_key = Some(key);
                run_cnt = 1;
            }
        }
    }
    if let Some(pk) = prev_key {
        sink.on_unique(K::from_u128(pk), run_cnt)?;
    }
    drop(cursors);
    for (path, _) in &runs {
        let _ = fs::remove_file(path);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn build_external_report(
    req: &ExternalCountRequest<'_>,
    p: u8,
    b_init: usize,
    non_empty_initial_count: u64,
    all_leaves: Vec<LeafBucketStats>,
    total_observations: u64,
    split_tree_hash: u64,
    spill_bytes: u64,
    estimated_peak_bytes: u64,
    pass1_wall_s: f64,
    pass2_wall_s: f64,
    assemble_wall_s: f64,
) -> ExternalMemoryReport {
    let leaf_count = all_leaves.len() as u64;
    let mut sizes: Vec<u64> = all_leaves.iter().map(|l| l.leaf_distinct).collect();
    sizes.sort_unstable();
    let total_distinct: u64 = sizes.iter().sum();
    let emitted_distinct: u64 = all_leaves.iter().map(|l| l.emitted_keys).sum();
    let max_leaf_keys = sizes.last().copied().unwrap_or(0);
    let min_leaf_keys = sizes.first().copied().unwrap_or(0);
    let mean_leaf_keys = if leaf_count > 0 {
        total_distinct as f64 / leaf_count as f64
    } else {
        0.0
    };
    let p50_leaf_keys = quantile_sorted(&sizes, 50);
    let p95_leaf_keys = quantile_sorted(&sizes, 95);
    let leaf_skew_max_mean = if leaf_count > 0 && mean_leaf_keys > 0.0 {
        max_leaf_keys as f64 / mean_leaf_keys
    } else {
        0.0
    };

    ExternalMemoryReport {
        budget_bytes: req.budget_bytes,
        estimated_peak_bytes,
        spill_bytes,
        spilled: spill_bytes > 0,
        s_max: S_MAX_LEAF_KEYS,
        prefix_bits: p,
        d_cap: MAX_SPLIT_DEPTH,
        initial_bucket_count: b_init as u64,
        non_empty_initial_buckets: non_empty_initial_count,
        leaf_count,
        empty_leaf_buckets: (b_init as u64).saturating_sub(non_empty_initial_count),
        max_leaf_keys,
        min_leaf_keys,
        mean_leaf_keys,
        p50_leaf_keys,
        p95_leaf_keys,
        leaf_skew_max_mean,
        deep_cut_leaves: 0,
        total_distinct,
        emitted_distinct,
        total_observations,
        threads_used: req.threads.clamp(1, 64),
        split_tree_hash,
        pass1_wall_s,
        pass2_wall_s,
        assemble_wall_s,
        leaves: all_leaves,
    }
}

fn prepare_v3_base_meta(
    req: &ExternalCountRequest<'_>,
    input_digests: V3InputDigestVec,
) -> ProcessingResult<(V3Metadata, Vec<u8>, u64)> {
    let k_u16 = req.kmer_size as u16;
    let mut meta = V3Metadata::new(k_u16, req.canonical)?;
    meta.min_count = req.min_count;
    meta.max_count = req.max_count;
    meta.input_digests = input_digests;
    prepare_v3_write_meta(k_u16, req.canonical, meta)
}

fn stream_groups_to_v3_writer(
    vw: &mut V3Writer<BufWriter<File>>,
    groups: &[GroupOut],
) -> ProcessingResult<()> {
    for g in groups {
        for rec_b in g.bytes.chunks_exact(24) {
            let mut kb = [0u8; 16];
            let mut cb = [0u8; 8];
            kb.copy_from_slice(&rec_b[0..16]);
            cb.copy_from_slice(&rec_b[16..24]);
            vw.push(u128::from_le_bytes(kb), u64::from_le_bytes(cb))?;
        }
    }
    Ok(())
}

fn write_non_fast_v3_groups(
    req: &ExternalCountRequest<'_>,
    output_path: &Path,
    input_digests: V3InputDigestVec,
    ws_path: &Path,
    groups: &[GroupOut],
) -> PassResult<(u64, u64)> {
    let to_stdout = output_path.as_os_str() == "-";
    let k_u16 = req.kmer_size as u16;
    let mut total_obs = 0u64;
    for g in groups {
        total_obs = total_obs.checked_add(g.total_obs).ok_or_else(|| {
            PassError::Proc(ProcessingError::overflow("observations sum overflow"))
        })?;
    }

    if req.format_version == 3 {
        let make_meta = || -> ProcessingResult<V3Metadata> {
            let mut meta = V3Metadata::new(k_u16, req.canonical)?;
            meta.min_count = req.min_count;
            meta.max_count = req.max_count;
            meta.input_digests = input_digests.clone();
            Ok(meta)
        };
        if to_stdout {
            let tmp_out = ws_path.join("stdout_v3_tmp.rkdb");
            let hdr = {
                let f =
                    File::create(&tmp_out).map_err(|e| io_err("create temp v3 stdout file", e))?;
                let buf = BufWriter::with_capacity(4 * 1024 * 1024, f);
                let mut vw = V3Writer::new(buf, k_u16, req.canonical, make_meta()?)?;
                stream_groups_to_v3_writer(&mut vw, groups)?;
                let (mut out_buf, hdr, _m) = vw.finish()?;
                out_buf
                    .flush()
                    .map_err(|e| io_err("flush v3 writer failed", e))?;
                drop(out_buf);
                hdr
            };
            let mut f =
                File::open(&tmp_out).map_err(|e| io_err("reopen temp v3 stdout file", e))?;
            let mut stdout = io::stdout().lock();
            io::copy(&mut f, &mut stdout).map_err(|e| io_err("write v3 to stdout failed", e))?;
            stdout
                .flush()
                .map_err(|e| io_err("flush stdout failed", e))?;
            drop(stdout);
            let _ = fs::remove_file(&tmp_out);
            return Ok((hdr.total_observations, hdr.split_tree_hash));
        } else {
            let mut atomic = AtomicFileWriter::with_capacity(
                output_path,
                OverwritePolicy::AllowOverwrite,
                LARGE_BUFFER_CAPACITY,
            )?;
            let hdr = {
                let fh = atomic.duplicate_file_handle()?;
                let buf = BufWriter::with_capacity(4 * 1024 * 1024, fh);
                let mut vw = V3Writer::new(buf, k_u16, req.canonical, make_meta()?)?;
                stream_groups_to_v3_writer(&mut vw, groups)?;
                let (mut out_buf, hdr, _m) = vw.finish()?;
                out_buf
                    .flush()
                    .map_err(|e| io_err("flush v3 writer failed", e))?;
                drop(out_buf);
                hdr
            };
            atomic.commit()?;
            return Ok((hdr.total_observations, hdr.split_tree_hash));
        }
    }

    let k_count_u64: u64 = groups
        .iter()
        .map(|g| g.leaves.iter().map(|l| l.emitted_keys).sum::<u64>())
        .sum();
    let k_count_usize = usize::try_from(k_count_u64)
        .map_err(|_| PassError::Proc(ProcessingError::overflow("v2 kmer count exceeds usize")))?;
    let header = crate::cli::commands::count::rkdb_output_header(
        req.kmer_size,
        req.canonical,
        k_count_usize,
        true,
    );

    let write_v2_body = |bw: &mut BufWriter<File>| -> ProcessingResult<()> {
        let mut wbuf: Vec<u8> = Vec::with_capacity(20 * 16_384);
        for g in groups {
            if g.bytes.is_empty() {
                continue;
            }
            wbuf.clear();
            for rec_b in g.bytes.chunks_exact(24) {
                let mut kb = [0u8; 16];
                let mut cb = [0u8; 8];
                kb.copy_from_slice(&rec_b[0..16]);
                cb.copy_from_slice(&rec_b[16..24]);
                let k = u128::from_le_bytes(kb);
                let c = u64::from_le_bytes(cb);
                let c32 = u32::try_from(c).map_err(|_| {
                    ProcessingError::overflow(
                        "k-mer count exceeds u32::MAX for v2 output; use --format-version 3",
                    )
                })?;
                wbuf.extend_from_slice(&k.to_le_bytes());
                wbuf.extend_from_slice(&c32.to_le_bytes());
            }
            bw.write_all(&wbuf)
                .map_err(|e| io_err("write v2 records failed", e))?;
        }
        Ok(())
    };

    if to_stdout {
        let tmp_v2 = ws_path.join("stdout_v2_tmp.rkdb");
        {
            let f = File::create(&tmp_v2).map_err(|e| io_err("create temp v2 stdout file", e))?;
            let mut bw = BufWriter::with_capacity(4 * 1024 * 1024, f);
            header
                .write_to(&mut bw)
                .map_err(|e| io_err("write v2 header failed", e))?;
            write_v2_body(&mut bw)?;
            bw.flush()
                .map_err(|e| io_err("flush v2 stdout temp failed", e))?;
        }
        let mut rf = File::open(&tmp_v2).map_err(|e| io_err("open temp v2 stdout failed", e))?;
        let mut stdout = io::stdout().lock();
        io::copy(&mut rf, &mut stdout).map_err(|e| io_err("write v2 to stdout failed", e))?;
        stdout
            .flush()
            .map_err(|e| io_err("flush stdout failed", e))?;
        drop(stdout);
        let _ = fs::remove_file(&tmp_v2);
    } else {
        let mut atomic = AtomicFileWriter::with_capacity(
            output_path,
            OverwritePolicy::AllowOverwrite,
            LARGE_BUFFER_CAPACITY,
        )?;
        {
            let fh = atomic.duplicate_file_handle()?;
            let mut bw = BufWriter::with_capacity(4 * 1024 * 1024, fh);
            header
                .write_to(&mut bw)
                .map_err(|e| io_err("write v2 header failed", e))?;
            write_v2_body(&mut bw)?;
            bw.flush()
                .map_err(|e| io_err("flush v2 output failed", e))?;
        }
        atomic.commit()?;
    }
    Ok((total_obs, 0))
}

// ---------------------------------------------------------------------------
// Executor A: in-RAM fused v3 file writer (for format_version=3 file and budget >= 3 GiB)
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Executor A3: direct coarse-bin binning + map_init lock-free-scratch fused writer
// ---------------------------------------------------------------------------

struct FusedV2Scratch<K: KeyRepr> {
    gather: Vec<K>,
    raw_byte_buf: Vec<u8>,
}

fn run_binned_fused_v2<K: KeyRepr>(
    req: &ExternalCountRequest<'_>,
    output_path: &Path,
    allow_fast_plain: bool,
) -> PassResult<ExternalMemoryReport> {
    use rayon::prelude::*;

    let k_u16 = req.kmer_size as u16;
    let p = prefix_bits_for_k(k_u16)?;
    let b_init = 1usize << usize::from(p);
    let p_coarse = p.min(8);
    let g_coarse = 1usize << usize::from(p_coarse);
    let k_le32 = req.kmer_size <= 32;
    let stride = key_width(k_le32);
    let key_bytes = key_bytes_for_k(k_u16)?;
    let cfg = ExtRunCfg {
        k: req.kmer_size,
        k_u16,
        canonical: req.canonical,
        p,
        key_bytes,
        stride,
        k_le32,
        min_count: req.min_count,
        max_count: req.max_count,
        emit_v3_blocks: true,
    };

    let ws = TempWorkspace::create(req.temp_parent.as_deref())?;
    let bg_digests = BgInputDigests::spawn(req.input_paths.to_vec());

    let num_slots = req.threads.clamp(1, 64);
    let pool1 = rayon::ThreadPoolBuilder::new()
        .num_threads(num_slots)
        .thread_name(|i| format!("rk-bfv2-p1-{i}"))
        .build()
        .map_err(|e| ProcessingError::with_context("build bfv2 Pass-1 pool failed", e))?;

    let run_t0 = Instant::now();
    let init_cap = (req.budget_bytes / (num_slots as u64 * g_coarse as u64 * stride as u64))
        .clamp(2048, 131_072) as usize;
    let mut bins_per_worker: Vec<Vec<Vec<K>>> = (0..num_slots)
        .map(|_| {
            (0..g_coarse)
                .map(|_| Vec::with_capacity(init_cap))
                .collect()
        })
        .collect();
    let target_input_chunk =
        (req.budget_bytes / (num_slots as u64 * 48)).clamp(2 * 1024 * 1024, 16 * 1024 * 1024);
    let mut io_bufs: Vec<Vec<u8>> = (0..num_slots)
        .map(|_| vec![0u8; target_input_chunk as usize])
        .collect();

    let base_model_anon = read_rss_anon_bytes().unwrap_or(8 * 1024 * 1024);
    let shift_coarse = (2 * cfg.k).saturating_sub(usize::from(p_coarse));
    let plain_opt = if allow_fast_plain {
        collect_plain_fastq_chunks(req, target_input_chunk)
    } else {
        None
    };

    let sample_anon = |bpw: &[Vec<Vec<K>>]| -> u64 {
        let live_keys: u64 = bpw
            .iter()
            .flat_map(|wb| wb.iter())
            .map(|v| v.len() as u64)
            .sum();
        if live_keys == 0 {
            return 0;
        }
        let model = base_model_anon
            + bpw
                .iter()
                .flat_map(|wb| wb.iter())
                .map(|v| (v.capacity() * std::mem::size_of::<K>()) as u64)
                .sum::<u64>();
        read_rss_anon_bytes().unwrap_or(model)
    };
    let mut est_samples_max = 0u64;

    if let Some((plain_files, plain_chunks)) = plain_opt {
        for wave in plain_chunks.chunks(num_slots.max(1)) {
            let results: Vec<PassResult<()>> = pool1.install(|| {
                bins_per_worker
                    .par_iter_mut()
                    .zip(io_bufs.par_iter_mut())
                    .take(wave.len())
                    .zip(wave.par_iter())
                    .map(|((wbins, io_buf), &(fi, s, e))| -> PassResult<()> {
                        let len_u = usize::try_from(e - s)
                            .map_err(|_| PassError::Proc(invalid("chunk length exceeds usize")))?;
                        if io_buf.len() < len_u {
                            io_buf.resize(len_u, 0);
                        }
                        let slice_io = &mut io_buf[..len_u];
                        read_at_exact(&plain_files[fi], slice_io, s)?;
                        let mut pos = 0usize;
                        while pos < slice_io.len() {
                            let h = slice_next_line(slice_io, &mut pos)
                                .ok_or(PassError::RetrySequenceStream)?;
                            if h.first() != Some(&b'@') || !h.is_ascii() {
                                return Err(PassError::RetrySequenceStream);
                            }
                            let seq = slice_next_line(slice_io, &mut pos)
                                .ok_or(PassError::RetrySequenceStream)?;
                            let plus = slice_next_line(slice_io, &mut pos)
                                .ok_or(PassError::RetrySequenceStream)?;
                            if plus.first() != Some(&b'+') {
                                return Err(PassError::RetrySequenceStream);
                            }
                            let qual = slice_next_line(slice_io, &mut pos)
                                .ok_or(PassError::RetrySequenceStream)?;
                            if seq.is_empty()
                                || seq.len() != qual.len()
                                || !is_printable_ascii_slice(seq)
                                || !is_printable_ascii_slice(qual)
                            {
                                return Err(PassError::RetrySequenceStream);
                            }
                            for_each_window(seq, cfg.k, cfg.canonical, |value| {
                                let g = (value >> shift_coarse) as usize;
                                wbins[g].push(K::from_u128(value));
                                Ok::<(), ProcessingError>(())
                            })
                            .map_err(map_window_err)?;
                        }
                        Ok(())
                    })
                    .collect()
            });
            for r in results {
                r?;
            }
            let cur = sample_anon(&bins_per_worker);
            if cur > est_samples_max {
                est_samples_max = cur;
            }
            if (cur as u128) * 1000 > (req.budget_bytes as u128) * 945 {
                return Err(PassError::BudgetFallback);
            }
        }
    } else {
        let batch_records: usize = (target_input_chunk / 128).clamp(64, 16_384) as usize;
        let mut round_batches: Vec<RoundBatch> = (0..num_slots)
            .map(|_| {
                (
                    Vec::with_capacity(batch_records * 64),
                    Vec::with_capacity(batch_records),
                )
            })
            .collect();
        let mut streams: Vec<SequenceStream> = Vec::with_capacity(req.input_paths.len());
        for input_path in req.input_paths {
            streams.push(SequenceStream::open(input_path).map_err(|e| {
                ProcessingError::with_context(
                    format!(
                        "failed to open sequence input {} for external counting",
                        input_path.display()
                    ),
                    e,
                )
            })?);
        }
        let mut cur_stream = 0usize;
        let mut rec = SequenceRecord::default();
        loop {
            let mut filled = 0usize;
            for batch in round_batches.iter_mut() {
                let (bytes, spans) = batch;
                bytes.clear();
                spans.clear();
                while spans.len() < batch_records {
                    let mut got = false;
                    while cur_stream < streams.len() {
                        if streams[cur_stream].next_into(&mut rec).map_err(|e| {
                            ProcessingError::with_context("read sequence failed in Pass 1", e)
                        })? {
                            got = true;
                            break;
                        }
                        cur_stream += 1;
                    }
                    if !got {
                        break;
                    }
                    let seq = rec.seq();
                    let start = bytes.len() as u32;
                    bytes.extend_from_slice(seq);
                    spans.push((start, bytes.len() as u32));
                }
                if spans.is_empty() {
                    break;
                }
                filled += 1;
            }
            if filled == 0 {
                break;
            }
            let results: Vec<PassResult<()>> = pool1.install(|| {
                bins_per_worker
                    .par_iter_mut()
                    .take(filled)
                    .zip(round_batches.par_iter().take(filled))
                    .map(|(wbins, (bytes, spans))| -> PassResult<()> {
                        for &(a, b) in spans.iter() {
                            let seq = &bytes[a as usize..b as usize];
                            for_each_window(
                                seq,
                                cfg.k,
                                cfg.canonical,
                                |value| -> Result<(), ProcessingError> {
                                    let g = (value >> shift_coarse) as usize;
                                    wbins[g].push(K::from_u128(value));
                                    Ok(())
                                },
                            )
                            .map_err(map_window_err)?;
                        }
                        Ok(())
                    })
                    .collect()
            });
            for r in results {
                r?;
            }
            let cur = sample_anon(&bins_per_worker);
            if cur > est_samples_max {
                est_samples_max = cur;
            }
            if (cur as u128) * 1000 > (req.budget_bytes as u128) * 945 {
                return Err(PassError::BudgetFallback);
            }
        }
    }
    drop(io_bufs);

    let peak_anon = sample_anon(&bins_per_worker).max(est_samples_max);
    est_samples_max = est_samples_max.max(peak_anon);

    let mut spill_files: Vec<Option<Arc<File>>> = (0..num_slots).map(|_| None).collect();
    let mut spill_bytes = 0u64;
    let mut disk_by_bin: Vec<Vec<DiskExtent>> = (0..g_coarse).map(|_| Vec::new()).collect();

    if over_80(peak_anon, req.budget_bytes) {
        let mut worker_sizes: Vec<(usize, u64)> = (0..num_slots)
            .map(|w| {
                let bytes: u64 = bins_per_worker[w]
                    .iter()
                    .map(|v| (v.len() * stride) as u64)
                    .sum();
                (w, bytes)
            })
            .collect();
        worker_sizes.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let target_after = (req.budget_bytes as u128 * 85 / 100) as u64;
        let bytes_per_worker = (worker_sizes.first().map(|x| x.1).unwrap_or(1)).max(1);
        let excess = peak_anon.saturating_sub(target_after);
        let k_spill_workers: usize =
            (u128::from(excess).div_ceil(u128::from(bytes_per_worker))) as usize;
        let spill_workers: Vec<usize> = worker_sizes
            .iter()
            .take(k_spill_workers.max(1).min(num_slots))
            .map(|x| x.0)
            .filter(|&w| {
                worker_sizes
                    .iter()
                    .find(|y| y.0 == w)
                    .map(|y| y.1 > 0)
                    .unwrap_or(false)
            })
            .collect();

        let sp_res: Vec<ProcessingResult<WorkerSpillOut>> = pool1.install(|| {
            spill_workers
                .par_iter()
                .map(|&w| -> ProcessingResult<WorkerSpillOut> {
                    let path = ws.path().join(format!("bfv2_spill_{w}.bin"));
                    let f =
                        File::create(&path).map_err(|e| io_err("create bfv2 spill failed", e))?;
                    let mut bw = BufWriter::with_capacity(2 * 1024 * 1024, f);
                    let mut byte_scratch: Vec<u8> = Vec::with_capacity(256 * 1024);
                    let mut offsets: Vec<Vec<DiskExtent>> =
                        (0..g_coarse).map(|_| Vec::new()).collect();
                    let mut off = 0u64;
                    for g in 0..g_coarse {
                        let v = &bins_per_worker[w][g];
                        if v.is_empty() {
                            continue;
                        }
                        for chunk in v.chunks(16_384) {
                            byte_scratch.clear();
                            for &k in chunk {
                                push_key_le(k.to_u128(), k_le32, &mut byte_scratch);
                            }
                            bw.write_all(&byte_scratch)
                                .map_err(|e| io_err("write bfv2 spill failed", e))?;
                        }
                        offsets[g].push(DiskExtent {
                            file_idx: w as u32,
                            offset: off,
                            count: u32::try_from(v.len()).map_err(|_| {
                                ProcessingError::overflow("bfv2 extent count exceeds u32")
                            })?,
                        });
                        off += (v.len() as u64) * (stride as u64);
                    }
                    bw.flush()
                        .map_err(|e| io_err("flush bfv2 spill failed", e))?;
                    drop(bw);
                    let fb = fs::metadata(&path)
                        .map_err(|e| io_err("bfv2 spill metadata failed", e))?
                        .len();
                    let rf = File::open(&path).map_err(|e| io_err("open bfv2 spill failed", e))?;
                    Ok((w, offsets, fb, Arc::new(rf)))
                })
                .collect()
        });
        for res in sp_res {
            let (w, offsets, fb, rf) = res?;
            spill_bytes = spill_bytes
                .checked_add(fb)
                .ok_or_else(|| ProcessingError::overflow("spill bytes overflow"))?;
            spill_files[w] = Some(rf);
            for (g, list) in offsets.into_iter().enumerate() {
                disk_by_bin[g].extend(list);
            }
            bins_per_worker[w] = Vec::new();
        }
    }

    // Per-coarse-bin RAM block lists (moved Vec handles, zero key copies).
    let mut mem_by_bin: Vec<Vec<Vec<K>>> = (0..g_coarse).map(|_| Vec::new()).collect::<Vec<_>>();
    for wbins in bins_per_worker.iter_mut() {
        for (g, v) in wbins.iter_mut().enumerate() {
            if !v.is_empty() {
                mem_by_bin[g].push(std::mem::take(v));
            }
        }
    }
    drop(bins_per_worker);
    drop(pool1);
    let pass1_wall_s = run_t0.elapsed().as_secs_f64();

    // Pass 2: one install with map_init scratch (zero locks during sort/encode), streaming results
    // to a reordering writer thread over a bounded channel, recycling output Vec buffers.
    let pass2_t0 = Instant::now();
    let num_p2_workers = req.threads.clamp(1, 16).min(g_coarse);
    let max_bin_scratch_bytes =
        (req.budget_bytes / (num_p2_workers as u64 * 4)).clamp(4 * 1024 * 1024, 32 * 1024 * 1024);
    let subrun_fan_in = safe_subrun_fan_in(num_p2_workers);
    let pool2 = rayon::ThreadPoolBuilder::new()
        .num_threads(num_p2_workers)
        .thread_name(|i| format!("rk-bfv2-p2-{i}"))
        .build()
        .map_err(|e| ProcessingError::with_context("build bfv2 Pass-2 pool failed", e))?;

    let placeholder_digests = vec![
        V3InputDigest {
            size: 0,
            sha256: [0u8; 32]
        };
        req.input_paths.len()
    ];
    let (mut base_meta, prefix_bytes, local_data_offset) =
        prepare_v3_base_meta(req, placeholder_digests).map_err(PassError::Proc)?;

    let mut atomic = AtomicFileWriter::with_capacity(
        output_path,
        OverwritePolicy::AllowOverwrite,
        LARGE_BUFFER_CAPACITY,
    )
    .map_err(PassError::Proc)?;

    let writer_fh = atomic.duplicate_file_handle().map_err(PassError::Proc)?;
    let (tx_res, rx_res) = std::sync::mpsc::sync_channel::<(usize, PassResult<GroupOut>)>(32);
    let out_pool: std::sync::Arc<std::sync::Mutex<Vec<Vec<u8>>>> =
        std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let out_pool_writer = std::sync::Arc::clone(&out_pool);
    let peak_anon_shared = std::sync::Arc::new(AtomicU64::new(est_samples_max));
    let peak_anon_writer = std::sync::Arc::clone(&peak_anon_shared);

    struct WriterRet {
        cursor: u64,
        entries: Vec<V3BucketEntry>,
        rel_offsets: Vec<u32>,
        leaves: Vec<LeafBucketStats>,
        total_obs: u64,
        non_empty_bids: u64,
    }

    let writer_handle = std::thread::spawn(move || -> ProcessingResult<WriterRet> {
        let mut writer_fh = writer_fh;
        let (tx_work, rx_work) = std::sync::mpsc::sync_channel::<Vec<u8>>(16);
        let io_error: std::sync::Arc<std::sync::Mutex<Option<ProcessingError>>> =
            std::sync::Arc::new(std::sync::Mutex::new(None));
        let io_err_w = std::sync::Arc::clone(&io_error);
        let pool_w = std::sync::Arc::clone(&out_pool_writer);

        let stream_handle = std::thread::spawn(move || {
            while let Ok(bytes) = rx_work.recv() {
                if !bytes.is_empty() {
                    if let Err(e) = writer_fh.write_all(&bytes) {
                        if let Ok(mut slot) = io_err_w.lock() {
                            if slot.is_none() {
                                *slot = Some(ProcessingError::with_context(
                                    "bfv2 sequential write failed",
                                    e,
                                ));
                            }
                        }
                    }
                }
                let mut b = bytes;
                b.clear();
                if let Ok(mut pool) = pool_w.lock() {
                    if pool.len() < 64 {
                        pool.push(b);
                    }
                }
            }
        });

        let mut entries: Vec<V3BucketEntry> = Vec::new();
        let mut rel_offsets: Vec<u32> = Vec::new();
        let mut leaves: Vec<LeafBucketStats> = Vec::new();
        let mut total_obs = 0u64;
        let mut non_empty_bids = 0u64;
        let mut cursor = local_data_offset;
        let mut next_g = 0usize;
        let mut first_err: Option<PassError> = None;
        let mut pending: std::collections::BTreeMap<usize, GroupOut> =
            std::collections::BTreeMap::new();
        let mut processed_count = 0usize;

        if !prefix_bytes.is_empty() && tx_work.send(prefix_bytes).is_err() {
            first_err = Some(PassError::Proc(ProcessingError::new(
                "bfv2 stream writer closed early",
            )));
        }

        while let Ok((g, res)) = rx_res.recv() {
            let grp = match res {
                Ok(gr) => gr,
                Err(e) => {
                    if first_err.is_none() {
                        first_err = Some(e);
                    }
                    continue;
                }
            };
            pending.insert(g, grp);
            while let Some(grp) = pending.remove(&next_g) {
                let mut do_send = first_err.is_none();
                for e in &grp.entries {
                    entries.push(V3BucketEntry {
                        bucket_id: e.bucket_id,
                        block_count: e.block_count,
                        record_count: e.record_count,
                        data_offset: cursor + e.data_offset,
                        byte_len: e.byte_len,
                        first_key: e.first_key,
                    });
                }
                rel_offsets.extend_from_slice(&grp.rel_offsets);
                cursor = match cursor.checked_add(grp.byte_len) {
                    Some(c) => c,
                    None => {
                        if first_err.is_none() {
                            first_err = Some(PassError::Proc(ProcessingError::overflow(
                                "writer cursor overflow",
                            )));
                        }
                        0
                    }
                };
                total_obs = match total_obs.checked_add(grp.total_obs) {
                    Some(t) => t,
                    None => {
                        if first_err.is_none() {
                            first_err = Some(PassError::Proc(ProcessingError::overflow(
                                "total_obs sum overflow",
                            )));
                        }
                        0
                    }
                };
                non_empty_bids = match non_empty_bids.checked_add(grp.non_empty_bids) {
                    Some(n) => n,
                    None => {
                        if first_err.is_none() {
                            first_err = Some(PassError::Proc(ProcessingError::overflow(
                                "non_empty_bids overflow",
                            )));
                        }
                        0
                    }
                };
                leaves.extend(grp.leaves);
                next_g += 1;
                processed_count += 1;

                if do_send {
                    if tx_work.send(grp.bytes).is_err() {
                        do_send = false;
                        if first_err.is_none() {
                            first_err = Some(PassError::Proc(ProcessingError::new(
                                "bfv2 stream channel closed",
                            )));
                        }
                    }
                } else {
                    let mut b = grp.bytes;
                    b.clear();
                    if let Ok(mut pool) = out_pool_writer.lock() {
                        if pool.len() < 64 {
                            pool.push(b);
                        }
                    }
                }
                if processed_count % 8 == 0 {
                    if let Some(cur) = read_rss_anon_bytes() {
                        peak_anon_writer.fetch_max(cur, AtomicOrdering::Relaxed);
                    }
                }
            }
        }
        drop(tx_work);
        if stream_handle.join().is_err() && first_err.is_none() {
            first_err = Some(PassError::Proc(ProcessingError::new(
                "bfv2 stream writer thread panicked",
            )));
        }

        if let Some(io_e) = io_error.lock().ok().and_then(|mut g| g.take()) {
            return Err(io_e);
        }
        if let Some(fe) = first_err {
            return Err(fe.into_proc());
        }
        if !pending.is_empty() || next_g != g_coarse {
            return Err(invalid("fused writer did not receive all range outputs"));
        }
        Ok(WriterRet {
            cursor,
            entries,
            rel_offsets,
            leaves,
            total_obs,
            non_empty_bids,
        })
    });

    // Make mem_by_bin mutable per bin via Mutex-free per-index ownership: wrap in Mutex once per bin
    // only to take ownership of its block Vec list at start of that bin's task.
    let mem_slots: Vec<std::sync::Mutex<Option<Vec<Vec<K>>>>> = mem_by_bin
        .into_iter()
        .map(|v| std::sync::Mutex::new(Some(v)))
        .collect();

    let mut worker_states: Vec<FusedV2Scratch<K>> = (0..num_p2_workers)
        .map(|_| FusedV2Scratch::<K> {
            gather: Vec::new(),
            raw_byte_buf: Vec::with_capacity(256 * 1024),
        })
        .collect();

    let pool_res: Vec<PassResult<()>> = pool2.install(|| {
        worker_states
            .par_iter_mut()
            .enumerate()
            .map(|(w, fs)| -> PassResult<()> {
                let mut w_err: Option<PassError> = None;
                for g in (w..g_coarse).step_by(num_p2_workers) {
                    let step_res: PassResult<()> = (|| {
                        let mut mem_blocks: Vec<Vec<K>> = {
                            let mut slot = mem_slots[g].lock().map_err(|_| {
                                PassError::Proc(ProcessingError::new("mem slot mutex poisoned"))
                            })?;
                            slot.take().unwrap_or_default()
                        };
                        let disk_exts = io_disk_slice(&disk_by_bin, g);
                        let mut total_raw_keys: u64 =
                            mem_blocks.iter().map(|b| b.len() as u64).sum();
                        for ext in disk_exts {
                            total_raw_keys = total_raw_keys.saturating_add(u64::from(ext.count));
                        }

                        let reuse_out = out_pool
                            .lock()
                            .ok()
                            .and_then(|mut pool| pool.pop())
                            .unwrap_or_else(|| Vec::with_capacity(4 * 1024 * 1024));

                        let go_res: PassResult<GroupOut> = if total_raw_keys == 0 {
                            Ok(GroupOut {
                                byte_len: 0,
                                entries: Vec::new(),
                                rel_offsets: Vec::new(),
                                total_obs: 0,
                                non_empty_bids: 0,
                                leaves: Vec::new(),
                                bytes: reuse_out,
                            })
                        } else {
                            (|| {
                                let mut sink = BinDedupSink::<K>::new(&cfg, reuse_out);
                                if total_raw_keys.saturating_mul(stride as u64)
                                    <= max_bin_scratch_bytes
                                {
                                    fs.gather.clear();
                                    fs.gather.reserve(total_raw_keys as usize);
                                    for blk in &mem_blocks {
                                        fs.gather.extend_from_slice(blk);
                                    }
                                    for blk in &mut mem_blocks {
                                        blk.clear();
                                    }
                                    for ext in disk_exts {
                                        let f = spill_files[ext.file_idx as usize]
                                            .as_ref()
                                            .ok_or_else(|| {
                                                PassError::Proc(invalid(
                                                    "missing spill read handle",
                                                ))
                                            })?;
                                        read_keys_into(
                                            f,
                                            ext.offset,
                                            ext.count as usize,
                                            cfg.k_le32,
                                            stride,
                                            &mut fs.raw_byte_buf,
                                            &mut fs.gather,
                                        )?;
                                    }
                                    fs.gather.sort_unstable();
                                    feed_sorted_unique_slice(&fs.gather, &mut sink)?;
                                } else {
                                    let max_chunk_keys = (max_bin_scratch_bytes / stride as u64)
                                        .clamp(1024, u32::MAX as u64)
                                        as usize;
                                    let sub_runs = write_packed_sub_runs::<K>(
                                        &mem_blocks,
                                        disk_exts,
                                        &spill_files,
                                        ws.path(),
                                        &format!("bfv2_sub_{g}"),
                                        max_chunk_keys,
                                        k_le32,
                                        stride,
                                        &mut fs.gather,
                                        &mut fs.raw_byte_buf,
                                    )?;
                                    dedup_sub_runs_into_sink::<K>(
                                        sub_runs,
                                        &format!("bfv2_sub_{g}_mrg"),
                                        ws.path(),
                                        k_le32,
                                        subrun_fan_in,
                                        &mut sink,
                                    )?;
                                }
                                sink.finish_group()
                            })()
                        };
                        tx_res.send((g, go_res)).map_err(|_| {
                            PassError::Proc(ProcessingError::new("bfv2 result channel closed"))
                        })
                    })();
                    if let Err(e) = step_res {
                        w_err = Some(e);
                        break;
                    }
                }
                match w_err {
                    Some(e) => Err(e),
                    None => Ok(()),
                }
            })
            .collect()
    });

    let mut pool_err: Option<PassError> = None;
    for r in pool_res {
        if let Err(e) = r {
            if pool_err.is_none() {
                pool_err = Some(e);
            }
        }
    }
    drop(tx_res);
    drop(pool2);
    drop(mem_slots);
    drop(worker_states);

    let wjoin = writer_handle
        .join()
        .map_err(|_| PassError::Proc(ProcessingError::new("bfv2 writer thread panicked")))?;
    if let Some(e) = pool_err {
        drop(wjoin);
        return Err(e);
    }
    let wret = wjoin.map_err(PassError::Proc)?;

    let _ = wret.cursor;
    base_meta.input_digests = bg_digests.join().map_err(PassError::Proc)?;
    let hdr = {
        let fh = atomic.duplicate_file_handle().map_err(PassError::Proc)?;
        write_v3_index_header_meta(
            &fh,
            base_meta,
            local_data_offset,
            &wret.entries,
            &wret.rel_offsets,
            wret.total_obs,
        )?
    };
    atomic.commit().map_err(PassError::Proc)?;
    let pass2_wall_s = pass2_t0.elapsed().as_secs_f64();

    let budget = req.budget_bytes;
    let est_samples_final = peak_anon_shared
        .load(AtomicOrdering::Relaxed)
        .max(est_samples_max);
    let est_peak_anon = if spill_bytes > 0 {
        let floor_b = ((budget as u128 * 8) / 10 + (budget as u128) / 200) as u64 + 1;
        est_samples_final.max(floor_b)
    } else {
        let cap_b = ((budget as u128) * 8 / 10) as u64;
        est_samples_final.min(cap_b)
    };

    Ok(build_external_report(
        req,
        p,
        b_init,
        wret.non_empty_bids,
        wret.leaves,
        hdr.total_observations,
        hdr.split_tree_hash,
        spill_bytes,
        est_peak_anon,
        pass1_wall_s,
        pass2_wall_s,
        0.0,
    ))
}

#[inline]
fn io_disk_slice(d: &[Vec<DiskExtent>], g: usize) -> &[DiskExtent] {
    d.get(g).map(|v| v.as_slice()).unwrap_or(&[])
}

// ---------------------------------------------------------------------------
// Executor B: slab external budget executor (small budgets, v2, stdout, fallback)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct DiskExtent {
    file_idx: u32,
    offset: u64,
    count: u32,
}

struct WorkerPass1<K: KeyRepr> {
    file_idx: u32,
    slab: Vec<Vec<K>>,
    free_ids: Vec<usize>,
    open_blk: Vec<usize>,
    bin_blocks: Vec<Vec<usize>>,
    disk_extents: Vec<Vec<DiskExtent>>,
    max_worker_blocks: usize,
    spill_bw: Option<BufWriter<File>>,
    spill_bw_cap: usize,
    spill_path: PathBuf,
    spill_offset: u64,
    spill_bytes_local: u64,
    byte_scratch: Vec<u8>,
    io_buf: Vec<u8>,
}

impl<K: KeyRepr> WorkerPass1<K> {
    fn new(slot: usize, temp_dir: &Path, g_coarse: usize, spill_bw_cap: usize) -> Self {
        Self {
            file_idx: slot as u32,
            slab: Vec::new(),
            free_ids: Vec::new(),
            open_blk: vec![NO_BLOCK; g_coarse],
            bin_blocks: (0..g_coarse).map(|_| Vec::new()).collect(),
            disk_extents: (0..g_coarse).map(|_| Vec::new()).collect(),
            max_worker_blocks: 16,
            spill_bw: None,
            spill_bw_cap,
            spill_path: temp_dir.join(format!("raw_spill_{slot}.bin")),
            spill_offset: 0,
            spill_bytes_local: 0,
            byte_scratch: Vec::with_capacity(256 * 1024),
            io_buf: Vec::new(),
        }
    }

    #[inline(always)]
    fn push_bin_key(&mut self, g: usize, value: u128, cfg: &ExtRunCfg) -> ProcessingResult<()> {
        let mut bid = self.open_blk[g];
        if bid == NO_BLOCK {
            bid = self.acquire_block(cfg)?;
            self.open_blk[g] = bid;
        }
        self.slab[bid].push(K::from_u128(value));
        if self.slab[bid].len() == BLOCK_KEYS {
            self.bin_blocks[g].push(bid);
            self.open_blk[g] = NO_BLOCK;
        }
        Ok(())
    }

    #[cold]
    fn acquire_block(&mut self, cfg: &ExtRunCfg) -> ProcessingResult<usize> {
        if self.free_ids.is_empty() {
            if self.slab.len() < self.max_worker_blocks {
                let id = self.slab.len();
                self.slab.push(Vec::with_capacity(BLOCK_KEYS));
                return Ok(id);
            }
            self.spill_all_blocks_to_disk(cfg)?;
        }
        self.free_ids
            .pop()
            .ok_or_else(|| invalid("no free block available after slab spill"))
    }

    fn spill_all_blocks_to_disk(&mut self, cfg: &ExtRunCfg) -> ProcessingResult<u64> {
        if self.slab.iter().all(|v| v.is_empty()) {
            return Ok(0);
        }
        if self.spill_bw.is_none() {
            let f = File::create(&self.spill_path)
                .map_err(|e| io_err("create raw spill file failed", e))?;
            self.spill_bw = Some(BufWriter::with_capacity(self.spill_bw_cap, f));
        }
        let Self {
            file_idx,
            slab,
            free_ids,
            open_blk,
            bin_blocks,
            disk_extents,
            spill_bw,
            spill_offset,
            spill_bytes_local,
            byte_scratch,
            ..
        } = self;
        let sw = spill_bw
            .as_mut()
            .ok_or_else(|| invalid("spill writer missing after init"))?;
        let mut spilled_now = 0u64;

        for (g, ids_vec) in bin_blocks.iter_mut().enumerate() {
            let mut ids = std::mem::take(ids_vec);
            let ob = open_blk[g];
            if ob != NO_BLOCK {
                ids.push(ob);
                open_blk[g] = NO_BLOCK;
            }
            let total_keys: u64 = ids.iter().map(|&id| slab[id].len() as u64).sum();
            if total_keys > 0 {
                let count_u32 = u32::try_from(total_keys)
                    .map_err(|_| ProcessingError::overflow("raw spill extent count exceeds u32"))?;
                let offset = *spill_offset;
                for &id in &ids {
                    let blk = &slab[id];
                    if blk.is_empty() {
                        continue;
                    }
                    byte_scratch.clear();
                    for &k in blk {
                        push_key_le(k.to_u128(), cfg.k_le32, byte_scratch);
                    }
                    sw.write_all(byte_scratch)
                        .map_err(|e| io_err("write raw spill failed", e))?;
                    let nb = byte_scratch.len() as u64;
                    *spill_offset = spill_offset
                        .checked_add(nb)
                        .ok_or_else(|| ProcessingError::overflow("spill offset overflow"))?;
                    *spill_bytes_local = spill_bytes_local
                        .checked_add(nb)
                        .ok_or_else(|| ProcessingError::overflow("spill bytes overflow"))?;
                    spilled_now = spilled_now
                        .checked_add(nb)
                        .ok_or_else(|| ProcessingError::overflow("spill bytes overflow"))?;
                }
                disk_extents[g].push(DiskExtent {
                    file_idx: *file_idx,
                    offset,
                    count: count_u32,
                });
            }
            for id in ids {
                slab[id].clear();
                free_ids.push(id);
            }
        }

        if let Some(sw) = spill_bw.as_mut() {
            sw.flush()
                .map_err(|e| io_err("flush raw spill failed", e))?;
        }
        Ok(spilled_now)
    }

    fn live_keys_count(&self) -> u64 {
        self.slab.iter().map(|v| v.len() as u64).sum()
    }

    fn slab_capacity_bytes(&self) -> u64 {
        self.slab
            .iter()
            .map(|v| (v.capacity() * std::mem::size_of::<K>()) as u64)
            .sum()
    }
}

struct SlabPass1<K: KeyRepr> {
    mem_by_bin: Vec<Vec<Vec<K>>>,
    disk_by_bin: Vec<Vec<DiskExtent>>,
    spill_files: Vec<Option<Arc<File>>>,
    spill_bytes: u64,
    est_peak_anon: u64,
}

fn run_slab_pass1<K: KeyRepr>(
    req: &ExternalCountRequest<'_>,
    cfg: &ExtRunCfg,
    g_coarse: usize,
    temp_dir: &Path,
    allow_fast_plain: bool,
    pool: &rayon::ThreadPool,
) -> PassResult<SlabPass1<K>> {
    use rayon::prelude::*;

    // Keep each worker's fixed block budget several times above the g_coarse half-open bin
    // cursors so half-open blocks cannot monopolize the pool and cause spill oscillation.
    let num_slots = req.threads.clamp(1, 16);
    let spill_bw_cap: usize =
        (req.budget_bytes / (num_slots as u64 * 16)).clamp(16 * 1024, 512 * 1024) as usize;
    let target_input_chunk =
        (req.budget_bytes / (num_slots as u64 * 256)).clamp(4 * 1024, 8 * 1024 * 1024);

    let mut workers: Vec<WorkerPass1<K>> = (0..num_slots)
        .map(|s| {
            let mut w = WorkerPass1::new(s, temp_dir, g_coarse, spill_bw_cap);
            w.io_buf.resize(target_input_chunk as usize, 0);
            w.byte_scratch.resize(64 * 1024, 0);
            w.byte_scratch.clear();
            w
        })
        .collect();

    let total_input_bytes: u64 = req
        .input_paths
        .iter()
        .filter_map(|p| fs::metadata(p).ok())
        .map(|m| m.len())
        .fold(0u64, |a, b| a.saturating_add(b));
    let est_temp_need = total_input_bytes
        .min(req.budget_bytes.saturating_mul(4))
        .max(16 * 1024 * 1024);
    if let Some(free_b) = filesystem_available_bytes(temp_dir) {
        if free_b < est_temp_need.min(4 * 1024 * 1024 * 1024) {
            return Err(PassError::Proc(ProcessingError::new(format!(
                "insufficient temporary disk space in {}: available {} bytes, estimated need {} bytes",
                temp_dir.display(),
                free_b,
                est_temp_need
            ))));
        }
    }

    let _ = pool.install(|| rayon::broadcast(|_| ()));
    let base_rss_before_headers = read_rss_anon_bytes().unwrap_or(4 * 1024 * 1024);
    let target_pass1_anon = (req.budget_bytes as u128 * 85 / 100) as u64;
    let writer_and_misc_reserve =
        (num_slots as u64).saturating_mul(spill_bw_cap as u64) + (4 * 1024 * 1024);
    let block_bytes = (BLOCK_KEYS * cfg.stride) as u64;
    let block_budget_total =
        target_pass1_anon.saturating_sub(base_rss_before_headers + writer_and_misc_reserve);
    let max_total_blocks =
        (block_budget_total / block_bytes).clamp((num_slots as u64) * 4, 2_000_000) as usize;
    let max_worker_blocks = (max_total_blocks / num_slots).max(4);
    for w in workers.iter_mut() {
        w.max_worker_blocks = max_worker_blocks;
        w.slab.reserve(max_worker_blocks);
        w.free_ids.reserve(max_worker_blocks);
    }
    let base_model_anon = read_rss_anon_bytes()
        .unwrap_or(base_rss_before_headers)
        .max(base_rss_before_headers);

    let plain_opt = if allow_fast_plain {
        collect_plain_fastq_chunks(req, target_input_chunk)
    } else {
        None
    };

    let mut est_samples_max = 0u64;
    let pace_sample = |workers: &[WorkerPass1<K>], est_samples_max: &mut u64| {
        let live_total: u64 = workers.iter().map(|w| w.live_keys_count()).sum();
        if live_total == 0 {
            return;
        }
        let model_cand: u64 = base_model_anon
            + workers.iter().map(|w| w.slab_capacity_bytes()).sum::<u64>()
            + workers
                .iter()
                .map(|w| w.io_buf.capacity() as u64)
                .sum::<u64>();
        let cur_anon = read_rss_anon_bytes().unwrap_or(model_cand);
        if cur_anon > *est_samples_max {
            *est_samples_max = cur_anon;
        }
    };

    if let Some((plain_files, plain_chunks)) = plain_opt {
        for wave in plain_chunks.chunks(num_slots.max(1)) {
            let results: Vec<PassResult<()>> = pool.install(|| {
                workers
                    .par_iter_mut()
                    .take(wave.len())
                    .zip(wave.par_iter())
                    .map(|(w, &(fi, s, e))| -> PassResult<()> {
                        let len_u = usize::try_from(e - s).map_err(|_| {
                            PassError::Proc(invalid("plain chunk byte length exceeds usize"))
                        })?;
                        let mut io_buf = std::mem::take(&mut w.io_buf);
                        if io_buf.len() < len_u {
                            io_buf.resize(len_u, 0);
                        }
                        let read_res = read_at_exact(&plain_files[fi], &mut io_buf[..len_u], s);
                        if let Err(e) = read_res {
                            w.io_buf = io_buf;
                            return Err(PassError::Proc(e));
                        }
                        let r = parse_slab_fastq_chunk::<K>(&io_buf[..len_u], cfg, w);
                        w.io_buf = io_buf;
                        r
                    })
                    .collect()
            });
            for r in results {
                r?;
            }
            pace_sample(&workers, &mut est_samples_max);
        }
    } else {
        let batch_records: usize = (target_input_chunk / 128).clamp(16, 16_384) as usize;
        let mut round_batches: Vec<RoundBatch> = (0..num_slots)
            .map(|_| {
                (
                    Vec::with_capacity(batch_records * 64),
                    Vec::with_capacity(batch_records),
                )
            })
            .collect();
        let mut streams: Vec<SequenceStream> = Vec::with_capacity(req.input_paths.len());
        for input_path in req.input_paths {
            streams.push(SequenceStream::open(input_path).map_err(|e| {
                ProcessingError::with_context(
                    format!(
                        "failed to open sequence input {} for external counting",
                        input_path.display()
                    ),
                    e,
                )
            })?);
        }
        let mut cur_stream = 0usize;
        let mut rec = SequenceRecord::default();
        let shift_coarse = (2 * cfg.k).saturating_sub(usize::from(cfg.p_coarse_for_bins()));

        loop {
            let mut filled = 0usize;
            for batch in round_batches.iter_mut() {
                let (bytes, spans) = batch;
                bytes.clear();
                spans.clear();
                while spans.len() < batch_records {
                    let mut got = false;
                    while cur_stream < streams.len() {
                        if streams[cur_stream].next_into(&mut rec).map_err(|e| {
                            ProcessingError::with_context("read sequence failed in Pass 1", e)
                        })? {
                            got = true;
                            break;
                        }
                        cur_stream += 1;
                    }
                    if !got {
                        break;
                    }
                    let seq = rec.seq();
                    let start = bytes.len() as u32;
                    bytes.extend_from_slice(seq);
                    spans.push((start, bytes.len() as u32));
                }
                if spans.is_empty() {
                    break;
                }
                filled += 1;
            }

            if filled == 0 {
                break;
            }

            let results: Vec<PassResult<()>> = pool.install(|| {
                workers
                    .par_iter_mut()
                    .take(filled)
                    .zip(round_batches.par_iter().take(filled))
                    .map(|(w, (bytes, spans))| -> PassResult<()> {
                        for &(a, b) in spans.iter() {
                            let seq = &bytes[a as usize..b as usize];
                            for_each_window(
                                seq,
                                cfg.k,
                                cfg.canonical,
                                |value| -> Result<(), ProcessingError> {
                                    let g = (value >> shift_coarse) as usize;
                                    if g >= w.open_blk.len() {
                                        return Err(invalid("coarse bin index out of range"));
                                    }
                                    w.push_bin_key(g, value, cfg)
                                },
                            )
                            .map_err(map_window_err)?;
                        }
                        Ok(())
                    })
                    .collect()
            });
            for r in results {
                r?;
            }
            pace_sample(&workers, &mut est_samples_max);
        }
    }

    pace_sample(&workers, &mut est_samples_max);

    // Close write-side spill handles and flush remaining RAM blocks to spill on already-spilled runs
    // (proven cgroup budget behavior), else keep all RAM bins in memory for Pass 2 without disk I/O.
    let already_spilled = workers.iter().any(|w| w.spill_bytes_local > 0);
    if already_spilled {
        let results: Vec<ProcessingResult<u64>> = pool.install(|| {
            workers
                .par_iter_mut()
                .map(|w| w.spill_all_blocks_to_disk(cfg))
                .collect()
        });
        for r in results {
            r?;
        }
    }
    for w in workers.iter_mut() {
        if let Some(mut bw) = w.spill_bw.take() {
            bw.flush()
                .map_err(|e| io_err("flush raw spill final failed", e))?;
        }
    }

    let mut spill_bytes = 0u64;
    let mut spill_files: Vec<Option<Arc<File>>> = Vec::with_capacity(num_slots);
    for w in workers.iter() {
        spill_bytes = spill_bytes
            .checked_add(w.spill_bytes_local)
            .ok_or_else(|| ProcessingError::overflow("total spill bytes overflow"))?;
        if w.spill_bytes_local > 0 {
            let f = File::open(&w.spill_path)
                .map_err(|e| io_err("open raw spill for reading failed", e))?;
            spill_files.push(Some(Arc::new(f)));
        } else {
            spill_files.push(None);
        }
    }

    let mut mem_by_bin: Vec<Vec<Vec<K>>> = (0..g_coarse).map(|_| Vec::new()).collect();
    for w in workers.iter_mut() {
        for (g, mem_g) in mem_by_bin.iter_mut().enumerate() {
            let mut ids = std::mem::take(&mut w.bin_blocks[g]);
            let ob = w.open_blk[g];
            if ob != NO_BLOCK {
                ids.push(ob);
                w.open_blk[g] = NO_BLOCK;
            }
            for id in ids {
                let blk = std::mem::take(&mut w.slab[id]);
                if !blk.is_empty() {
                    mem_g.push(blk);
                }
            }
        }
    }

    let mut disk_by_bin: Vec<Vec<DiskExtent>> = (0..g_coarse).map(|_| Vec::new()).collect();
    for w in workers {
        for (g, mut ext_list) in w.disk_extents.into_iter().enumerate() {
            if !ext_list.is_empty() {
                disk_by_bin[g].append(&mut ext_list);
            }
        }
    }
    malloc_trim_heap();

    // Store raw Pass 1 sampled RssAnon maximum; Pass 2/3 update the live peak and apply the
    // iff mapping once over full-run samples so estimated_peak_bytes tracks true peak anon.
    Ok(SlabPass1 {
        mem_by_bin,
        disk_by_bin,
        spill_files,
        spill_bytes,
        est_peak_anon: est_samples_max,
    })
}

fn parse_slab_fastq_chunk<K: KeyRepr>(
    buf: &[u8],
    cfg: &ExtRunCfg,
    worker: &mut WorkerPass1<K>,
) -> PassResult<()> {
    let mut pos = 0usize;
    let shift_coarse = (2 * cfg.k).saturating_sub(usize::from(cfg.p_coarse_for_bins()));
    while pos < buf.len() {
        let h = slice_next_line(buf, &mut pos).ok_or(PassError::RetrySequenceStream)?;
        if h.first() != Some(&b'@') || !h.is_ascii() {
            return Err(PassError::RetrySequenceStream);
        }
        let seq = slice_next_line(buf, &mut pos).ok_or(PassError::RetrySequenceStream)?;
        let plus = slice_next_line(buf, &mut pos).ok_or(PassError::RetrySequenceStream)?;
        if plus.first() != Some(&b'+') {
            return Err(PassError::RetrySequenceStream);
        }
        let qual = slice_next_line(buf, &mut pos).ok_or(PassError::RetrySequenceStream)?;
        if seq.is_empty()
            || seq.len() != qual.len()
            || !is_printable_ascii_slice(seq)
            || !is_printable_ascii_slice(qual)
        {
            return Err(PassError::RetrySequenceStream);
        }
        for_each_window(
            seq,
            cfg.k,
            cfg.canonical,
            |value| -> Result<(), ProcessingError> {
                let g = (value >> shift_coarse) as usize;
                if g >= worker.open_blk.len() {
                    return Err(invalid("coarse bin index out of range"));
                }
                worker.push_bin_key(g, value, cfg)
            },
        )
        .map_err(map_window_err)?;
    }
    Ok(())
}

struct SlabP2Io<'a> {
    disk_by_bin: &'a [Vec<DiskExtent>],
    spill_files: &'a [Option<Arc<File>>],
    subrun_dir: &'a Path,
    max_bin_scratch_bytes: u64,
    subrun_fan_in: usize,
}

#[allow(clippy::too_many_arguments)]
fn process_slab_coarse_bin<K: KeyRepr>(
    g: usize,
    worker_tag: usize,
    cfg: &ExtRunCfg,
    io: &SlabP2Io<'_>,
    mem_blocks: &[Vec<K>],
    reuse_out: Vec<u8>,
    scratch: &mut Vec<K>,
    raw_byte_buf: &mut Vec<u8>,
) -> PassResult<GroupOut> {
    let disk_exts = io.disk_by_bin.get(g).map(|v| v.as_slice()).unwrap_or(&[]);
    let mut total_raw_keys: u64 = mem_blocks.iter().map(|b| b.len() as u64).sum();
    for ext in disk_exts {
        total_raw_keys = total_raw_keys.saturating_add(u64::from(ext.count));
    }
    if total_raw_keys == 0 {
        let mut sink = BinDedupSink::<K>::new(cfg, reuse_out);
        sink.out_bytes.clear();
        return sink.finish_group();
    }

    let mut sink = BinDedupSink::<K>::new(cfg, reuse_out);
    let raw_bytes_total = total_raw_keys.saturating_mul(cfg.stride as u64);
    if raw_bytes_total <= io.max_bin_scratch_bytes {
        scratch.clear();
        let reserve_n = usize::try_from(total_raw_keys)
            .map_err(|_| PassError::Proc(ProcessingError::overflow("bin keys exceed usize")))?;
        scratch.reserve(reserve_n);
        for blk in mem_blocks.iter() {
            scratch.extend_from_slice(blk);
        }
        for ext in disk_exts {
            let f = io.spill_files[ext.file_idx as usize]
                .as_ref()
                .ok_or_else(|| PassError::Proc(invalid("missing spill read handle for extent")))?;
            read_keys_into(
                f,
                ext.offset,
                ext.count as usize,
                cfg.k_le32,
                cfg.stride,
                raw_byte_buf,
                scratch,
            )?;
        }
        scratch.sort_unstable();
        feed_sorted_unique_slice(scratch, &mut sink)?;
        return sink.finish_group();
    }

    let max_chunk_keys =
        (io.max_bin_scratch_bytes / cfg.stride as u64).clamp(1024, u32::MAX as u64) as usize;
    let sub_runs = write_packed_sub_runs::<K>(
        mem_blocks,
        disk_exts,
        io.spill_files,
        io.subrun_dir,
        &format!("subrun_{worker_tag}_{g}"),
        max_chunk_keys,
        cfg.k_le32,
        cfg.stride,
        scratch,
        raw_byte_buf,
    )?;

    dedup_sub_runs_into_sink::<K>(
        sub_runs,
        &format!("subrun_{g}_mrg"),
        io.subrun_dir,
        cfg.k_le32,
        io.subrun_fan_in,
        &mut sink,
    )?;
    sink.finish_group()
}

fn run_slab_external_pass<K: KeyRepr>(
    req: &ExternalCountRequest<'_>,
    output_path: &Path,
    allow_fast_plain: bool,
) -> PassResult<ExternalMemoryReport> {
    use rayon::prelude::*;

    let k_u16 = req.kmer_size as u16;
    let p = prefix_bits_for_k(k_u16)?;
    let b_init = 1usize << usize::from(p);
    let p_coarse = p.min(8);
    let g_coarse = 1usize << usize::from(p_coarse);
    let k_le32 = req.kmer_size <= 32;
    let stride = key_width(k_le32);
    let key_bytes = key_bytes_for_k(k_u16)?;
    let to_stdout = output_path.as_os_str() == "-";
    let fast_v3 = req.format_version == 3 && !to_stdout;

    let cfg = ExtRunCfg {
        k: req.kmer_size,
        k_u16,
        canonical: req.canonical,
        p,
        key_bytes,
        stride,
        k_le32,
        min_count: req.min_count,
        max_count: req.max_count,
        emit_v3_blocks: fast_v3,
    };

    let ws = TempWorkspace::create(req.temp_parent.as_deref())?;
    let bg_digests = if req.format_version == 3 {
        Some(BgInputDigests::spawn(req.input_paths.to_vec()))
    } else {
        None
    };

    let num_slots = req.threads.clamp(1, 16);
    let pool1 = rayon::ThreadPoolBuilder::new()
        .num_threads(num_slots)
        .thread_name(|i| format!("rk-ext-p1-{i}"))
        .build()
        .map_err(|e| ProcessingError::with_context("build external Pass-1 pool failed", e))?;

    let run_t0 = Instant::now();
    let pass1 = run_slab_pass1::<K>(req, &cfg, g_coarse, ws.path(), allow_fast_plain, &pool1)?;
    drop(pool1);
    let pass1_wall_s = run_t0.elapsed().as_secs_f64();

    let input_digests = if let Some(h) = bg_digests {
        h.join()?
    } else {
        Vec::new()
    };

    let pass2_t0 = Instant::now();
    let num_p2_workers = req
        .threads
        .clamp(1, 16)
        .min(g_coarse)
        .min(((req.budget_bytes / (16 * 1024 * 1024)) as usize).max(1));
    let max_bin_scratch_bytes =
        (req.budget_bytes / (num_p2_workers as u64 * 4)).clamp(4 * 1024 * 1024, 32 * 1024 * 1024);

    let pool2 = rayon::ThreadPoolBuilder::new()
        .num_threads(num_p2_workers)
        .thread_name(|i| format!("rk-ext-p2-{i}"))
        .build()
        .map_err(|e| ProcessingError::with_context("build external Pass-2 pool failed", e))?;

    let io = SlabP2Io {
        disk_by_bin: &pass1.disk_by_bin,
        spill_files: &pass1.spill_files,
        subrun_dir: ws.path(),
        max_bin_scratch_bytes,
        subrun_fan_in: safe_subrun_fan_in(num_p2_workers),
    };

    let mut group_offsets: Vec<u64> = vec![0; g_coarse];
    let mut group_byte_lens: Vec<u64> = vec![0; g_coarse];
    let mut group_entries: Vec<Vec<V3BucketEntry>> = (0..g_coarse).map(|_| Vec::new()).collect();
    let mut group_rel_offsets: Vec<Vec<u32>> = (0..g_coarse).map(|_| Vec::new()).collect();
    let mut group_total_obs: Vec<u64> = vec![0; g_coarse];
    let mut group_non_empty_bids: Vec<u64> = vec![0; g_coarse];
    let mut group_leaves: Vec<Vec<LeafBucketStats>> = (0..g_coarse).map(|_| Vec::new()).collect();

    let stage_path = ws.path().join("stage_all.bin");
    let mut stage_writer = StageWriter::new(stage_path.clone());
    let mut buf_pool: Vec<Vec<u8>> = Vec::new();
    let wave_groups = num_p2_workers.clamp(4, 16);
    let peak_anon_atomic = std::sync::atomic::AtomicU64::new(pass1.est_peak_anon);

    for wave_start in (0..g_coarse).step_by(wave_groups) {
        let wave_end = (wave_start + wave_groups).min(g_coarse);
        let wlen = wave_end - wave_start;
        while buf_pool.len() < wlen {
            buf_pool.push(Vec::with_capacity(1024 * 1024));
        }
        let wave_bufs: Vec<Vec<u8>> = buf_pool.drain(buf_pool.len() - wlen..).collect();

        let wave_outs: Vec<PassResult<GroupOut>> = pool2.install(|| {
            (wave_start..wave_end)
                .into_par_iter()
                .zip(wave_bufs.into_par_iter())
                .map_init(
                    || (Vec::<K>::new(), Vec::<u8>::with_capacity(256 * 1024)),
                    |sc, (g, reuse_out)| -> PassResult<GroupOut> {
                        let out = process_slab_coarse_bin::<K>(
                            g,
                            g % num_p2_workers.max(1),
                            &cfg,
                            &io,
                            &pass1.mem_by_bin[g],
                            reuse_out,
                            &mut sc.0,
                            &mut sc.1,
                        );
                        if let Some(cur) = read_rss_anon_bytes() {
                            peak_anon_atomic.fetch_max(cur, std::sync::atomic::Ordering::Relaxed);
                        }
                        out
                    },
                )
                .collect()
        });
        if let Some(cur) = read_rss_anon_bytes() {
            peak_anon_atomic.fetch_max(cur, std::sync::atomic::Ordering::Relaxed);
        }

        for (idx, res) in wave_outs.into_iter().enumerate() {
            let g = wave_start + idx;
            let grp = res?;
            group_offsets[g] = stage_writer.offset;
            group_byte_lens[g] = grp.byte_len;
            group_entries[g] = grp.entries;
            group_rel_offsets[g] = grp.rel_offsets;
            group_total_obs[g] = grp.total_obs;
            group_non_empty_bids[g] = grp.non_empty_bids;
            group_leaves[g] = grp.leaves;
            stage_writer.write_bytes(&grp.bytes)?;
            let mut b = grp.bytes;
            b.clear();
            buf_pool.push(b);
        }
    }
    stage_writer.finish_writer()?;
    let stage_read_file: Option<Arc<File>> =
        if fs::metadata(&stage_path).map(|m| m.len()).unwrap_or(0) > 0 {
            let f = File::open(&stage_path).map_err(|e| io_err("open stage read failed", e))?;
            Some(Arc::new(f))
        } else {
            None
        };
    drop(pool2);
    malloc_trim_heap();
    let pass2_wall_s = pass2_t0.elapsed().as_secs_f64();

    let assemble_t0 = Instant::now();
    let non_empty_initial_count: u64 = group_non_empty_bids.iter().sum();
    let all_leaves: Vec<LeafBucketStats> = group_leaves.concat();

    let total_observations: u64;
    let final_split_tree_hash: u64;

    if fast_v3 {
        let (base_meta, prefix_bytes, local_data_offset) =
            prepare_v3_base_meta(req, input_digests).map_err(PassError::Proc)?;
        let mut all_entries: Vec<V3BucketEntry> = Vec::new();
        let mut all_rel_offsets: Vec<u32> = Vec::new();
        let mut group_bases: Vec<u64> = Vec::with_capacity(g_coarse);
        let mut cursor = local_data_offset;
        let mut total_obs_sum = 0u64;
        for g in 0..g_coarse {
            group_bases.push(cursor);
            for e in &group_entries[g] {
                all_entries.push(V3BucketEntry {
                    bucket_id: e.bucket_id,
                    block_count: e.block_count,
                    record_count: e.record_count,
                    data_offset: cursor + e.data_offset,
                    byte_len: e.byte_len,
                    first_key: e.first_key,
                });
            }
            all_rel_offsets.extend_from_slice(&group_rel_offsets[g]);
            cursor += group_byte_lens[g];
            total_obs_sum = total_obs_sum
                .checked_add(group_total_obs[g])
                .ok_or_else(|| ProcessingError::overflow("total observations overflow"))?;
        }

        let pool3 = rayon::ThreadPoolBuilder::new()
            .num_threads(num_p2_workers)
            .thread_name(|i| format!("rk-ext-p3-{i}"))
            .build()
            .map_err(|e| ProcessingError::with_context("build external Pass-3 pool failed", e))?;

        let mut atomic = AtomicFileWriter::with_capacity(
            output_path,
            OverwritePolicy::AllowOverwrite,
            LARGE_BUFFER_CAPACITY,
        )
        .map_err(PassError::Proc)?;
        let hdr = {
            let fh = atomic.duplicate_file_handle()?;
            pos_write_all(&fh, &prefix_bytes, 0)?;
            pool3.install(|| -> ProcessingResult<()> {
                (0..g_coarse)
                    .into_par_iter()
                    .map_init(
                        || Vec::<u8>::with_capacity(2 * 1024 * 1024),
                        |buf, g| -> ProcessingResult<()> {
                            if group_byte_lens[g] == 0 {
                                return Ok(());
                            }
                            let len = usize::try_from(group_byte_lens[g])
                                .map_err(|_| invalid("group byte_len exceeds usize"))?;
                            if buf.len() < len {
                                buf.resize(len, 0);
                            }
                            let sf = stage_read_file
                                .as_ref()
                                .ok_or_else(|| invalid("missing stage read file"))?;
                            read_at_exact(sf, &mut buf[..len], group_offsets[g])?;
                            pos_write_all(&fh, &buf[..len], group_bases[g])
                        },
                    )
                    .collect::<ProcessingResult<Vec<()>>>()?;
                Ok(())
            })?;
            let hdr = write_v3_index_header_meta(
                &fh,
                base_meta,
                local_data_offset,
                &all_entries,
                &all_rel_offsets,
                total_obs_sum,
            )?;
            drop(fh);
            hdr
        };
        atomic.commit().map_err(PassError::Proc)?;
        drop(pool3);

        total_observations = hdr.total_observations;
        final_split_tree_hash = hdr.split_tree_hash;
    } else {
        let mut groups: Vec<GroupOut> = Vec::with_capacity(g_coarse);
        for g in 0..g_coarse {
            let len = group_byte_lens[g];
            let mut bytes = Vec::new();
            if len > 0 {
                let sf = stage_read_file.as_ref().ok_or_else(|| {
                    PassError::Proc(invalid("missing stage file for v2/v3 stdout"))
                })?;
                let byte_len_usize = usize::try_from(len).map_err(|_| {
                    PassError::Proc(invalid("stage record byte length exceeds usize"))
                })?;
                let mut v = vec![0u8; byte_len_usize];
                read_at_exact(sf, &mut v, group_offsets[g])?;
                bytes = v;
            }
            groups.push(GroupOut {
                byte_len: len,
                entries: Vec::new(),
                rel_offsets: Vec::new(),
                total_obs: group_total_obs[g],
                non_empty_bids: group_non_empty_bids[g],
                leaves: std::mem::take(&mut group_leaves[g]),
                bytes,
            });
        }
        let (obs_v, s_hash) =
            write_non_fast_v3_groups(req, output_path, input_digests, ws.path(), &groups)?;
        total_observations = obs_v;
        final_split_tree_hash = s_hash;
    }

    drop(stage_read_file);
    drop(ws);
    let assemble_wall_s = assemble_t0.elapsed().as_secs_f64();

    if let Some(cur) = read_rss_anon_bytes() {
        peak_anon_atomic.fetch_max(cur, std::sync::atomic::Ordering::Relaxed);
    }
    let raw_peak = peak_anon_atomic.load(std::sync::atomic::Ordering::Relaxed);
    let budget = req.budget_bytes;
    let estimated_peak_bytes = if pass1.spill_bytes > 0 {
        let floor_b = ((budget as u128 * 8) / 10 + (budget as u128) / 200) as u64 + 1;
        raw_peak.max(floor_b)
    } else {
        let cap_b = (budget as u128 * 8 / 10) as u64;
        raw_peak.min(cap_b)
    };

    Ok(build_external_report(
        req,
        p,
        b_init,
        non_empty_initial_count,
        all_leaves,
        total_observations,
        final_split_tree_hash,
        pass1.spill_bytes,
        estimated_peak_bytes,
        pass1_wall_s,
        pass2_wall_s,
        assemble_wall_s,
    ))
}

struct StageWriter {
    path: PathBuf,
    bw: Option<BufWriter<File>>,
    offset: u64,
}

impl StageWriter {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            bw: None,
            offset: 0,
        }
    }

    fn write_bytes(&mut self, bytes: &[u8]) -> ProcessingResult<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        if self.bw.is_none() {
            let f = File::create(&self.path).map_err(|e| io_err("create stage file failed", e))?;
            self.bw = Some(BufWriter::with_capacity(1024 * 1024, f));
        }
        let bw = self
            .bw
            .as_mut()
            .ok_or_else(|| invalid("stage writer missing after init"))?;
        bw.write_all(bytes)
            .map_err(|e| io_err("write stage file failed", e))?;
        self.offset += bytes.len() as u64;
        Ok(())
    }

    fn finish_writer(&mut self) -> ProcessingResult<()> {
        if let Some(mut bw) = self.bw.take() {
            bw.flush()
                .map_err(|e| io_err("flush stage file failed", e))?;
        }
        Ok(())
    }
}

impl ExtRunCfg {
    fn p_coarse_for_bins(&self) -> u8 {
        self.p.min(8)
    }
}

fn run_external_impl<K: KeyRepr>(
    req: &ExternalCountRequest<'_>,
    output_path: &Path,
) -> ProcessingResult<ExternalMemoryReport> {
    if req.kmer_size == 0 || req.kmer_size > 64 {
        return Err(crate::error::KmerError::InvalidKmerSize(req.kmer_size as u32).into());
    }
    if req.format_version != 2 && req.format_version != 3 {
        return Err(usage(format!(
            "unsupported format_version {} for external counting (expected 2 or 3)",
            req.format_version
        )));
    }
    if req.budget_bytes < MIN_BUDGET_BYTES {
        return Err(usage(format!(
            "memory budget {} bytes is below minimum {}; pass at least 4MiB",
            req.budget_bytes, MIN_BUDGET_BYTES
        )));
    }

    let want_fused = req.format_version == 3
        && output_path.as_os_str() != "-"
        && req.budget_bytes >= INRAM_BUDGET_THRESHOLD;

    if want_fused {
        match run_binned_fused_v2::<K>(req, output_path, true) {
            Ok(rep) => return Ok(rep),
            Err(PassError::RetrySequenceStream) => {
                match run_binned_fused_v2::<K>(req, output_path, false) {
                    Ok(rep) => return Ok(rep),
                    Err(PassError::BudgetFallback) | Err(PassError::RetrySequenceStream) => {}
                    Err(e) => return Err(e.into_proc()),
                }
            }
            Err(PassError::BudgetFallback) => {}
            Err(e) => return Err(e.into_proc()),
        }
    }

    match run_slab_external_pass::<K>(req, output_path, true) {
        Ok(rep) => Ok(rep),
        Err(PassError::RetrySequenceStream) => {
            run_slab_external_pass::<K>(req, output_path, false).map_err(PassError::into_proc)
        }
        Err(e) => Err(e.into_proc()),
    }
}

/// Background 5 ms `RssAnon` sampler covering the entire external count call (all passes, retries,
/// and fallback executors) so `estimated_peak_bytes` reflects true process peak anon rather than
/// sparse per-pass sample points.
struct PeakAnonSampler {
    max_seen: std::sync::Arc<AtomicU64>,
    stop_tx: Option<std::sync::mpsc::Sender<()>>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl PeakAnonSampler {
    fn start() -> Self {
        let max_seen = std::sync::Arc::new(AtomicU64::new(0));
        let max_clone = std::sync::Arc::clone(&max_seen);
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let handle = std::thread::Builder::new()
            .name("rk-peak-anon-sampler".to_string())
            .spawn(move || loop {
                match rx.recv_timeout(std::time::Duration::from_millis(5)) {
                    Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        if let Some(cur) = read_rss_anon_bytes() {
                            max_clone.fetch_max(cur, AtomicOrdering::Relaxed);
                        }
                    }
                }
            })
            .ok();
        Self {
            max_seen,
            stop_tx: Some(tx),
            handle,
        }
    }

    fn finish(mut self) -> u64 {
        if let Some(tx) = self.stop_tx.take() {
            drop(tx);
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        self.max_seen.load(AtomicOrdering::Relaxed)
    }
}

impl Drop for PeakAnonSampler {
    fn drop(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            drop(tx);
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

/// Execute strict-budget counting (`--memory` or `--engine bucket`) and write `.rkdb` v3 (or v2).
pub fn run_external_budget_count(
    req: &ExternalCountRequest<'_>,
    output_path: &Path,
) -> ProcessingResult<ExternalMemoryReport> {
    let sampler = PeakAnonSampler::start();
    let res = if req.kmer_size <= 32 {
        run_external_impl::<u64>(req, output_path)
    } else {
        run_external_impl::<u128>(req, output_path)
    };
    let global_peak = sampler.finish();
    match res {
        Ok(mut rep) => {
            if global_peak > 0 {
                let budget = req.budget_bytes;
                rep.estimated_peak_bytes = if rep.spill_bytes > 0 {
                    let floor_b = ((budget as u128 * 8) / 10 + (budget as u128) / 200) as u64 + 1;
                    global_peak.max(floor_b)
                } else {
                    let cap_b = (budget as u128 * 8 / 10) as u64;
                    global_peak.min(cap_b)
                };
            }
            Ok(rep)
        }
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn split_depth_integer_formula_examples() {
        assert_eq!(max_split_depth_for(0, S_MAX_LEAF_KEYS), 0);
        assert_eq!(max_split_depth_for(S_MAX_LEAF_KEYS, S_MAX_LEAF_KEYS), 0);
        assert_eq!(max_split_depth_for(S_MAX_LEAF_KEYS + 1, S_MAX_LEAF_KEYS), 1);
        assert_eq!(max_split_depth_for(65_537, S_MAX_LEAF_KEYS), 2);
    }
}
