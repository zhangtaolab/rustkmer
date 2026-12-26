//! Phase 20c strict `--memory` budget external counting engine.
//!
//! Implements the frozen topology from `docs/rkdb-v3-spec.md` §10 and master plan §3.2-B:
//! - Pass 1 accumulates encoded k-mers directly into `lex` prefix-interval tables
//!   (`bid = bucket_id_of(key, kmer_size, prefix_bits)` with `prefix_bits = min(14, 2*k)`),
//!   never hash-temp-buckets followed by a second shuffle.
//! - Per-bucket tables spill to disk as sorted pre-aggregated runs only when measured working
//!   memory crosses the budget threshold (`0.8 * budget` before first spill; hysteresis
//!   afterwards). Spill runs are appended to a small number of contiguous-range group files
//!   and indexed by exact byte offsets in an in-memory manifest (bounded FDs, no 16K open files).
//! - Pass 2 processes initial intervals with LPT (biggest first) scheduling on budget-derived
//!   workers, merges runs with exact `u64` `checked_add`, and performs exact median recursion
//!   at fixed `S_max = 32,768` (`pivot = ukeys[n / 2]`, `< pivot` vs `>= pivot`, depth cap `24`
//!   with unique-key chunk fallback). Results are assembled in strictly ascending interval
//!   order through the exact same `V3Metadata` + `V3Writer` (or sorted v2) writer used by the
//!   in-memory engine, giving byte-identical output across engines, budgets and thread counts.

use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use crate::database::format::DatabaseHeader;
use crate::database::format_v3::{
    bucket_id_of, prefix_bits_for_k, sha256_and_size_of_files, V3Metadata, V3Writer,
};
use crate::error::{ProcessingError, ProcessingResult};
use crate::hash::filtering::CountFilter;
use crate::io::atomic::{AtomicFileWriter, OverwritePolicy, LARGE_BUFFER_CAPACITY};
use crate::io::sequence_stream::{SequenceRecord, SequenceStream};
use crate::kmer::extract::{for_each_window, WindowError};

/// Fixed format constant: maximum unique keys in any leaf bucket (`S_max`).
pub const S_MAX_LEAF_KEYS: u64 = 32_768;

/// Safety recursion depth cap (`d_cap`); fallback still slices into `<= S_max` leaves.
pub const MAX_SPLIT_DEPTH: u32 = 24;

/// Minimum accepted `--memory` budget for CLI / executor (parser itself accepts any positive bytes).
pub const MIN_BUDGET_BYTES: u64 = 4 * 1024 * 1024;

type GroupRunEncoded = (usize, Vec<u8>, Vec<(usize, u64, u64)>);
type BatchBuffer = (Vec<u8>, Vec<(u32, u32)>);

const MAX_FANIN: usize = 128;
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

trait KeyRepr: Copy + Eq + std::hash::Hash + Ord + Send + 'static {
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

#[inline]
fn rec_size(k_le32: bool) -> usize {
    if k_le32 {
        16
    } else {
        24
    }
}

#[inline]
fn encode_pair(key: u128, count: u64, k_le32: bool, out: &mut Vec<u8>) {
    if k_le32 {
        out.extend_from_slice(&(key as u64).to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
    } else {
        out.extend_from_slice(&key.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
    }
}

#[inline]
fn decode_pair(chunk: &[u8], k_le32: bool) -> ProcessingResult<(u128, u64)> {
    if k_le32 {
        if chunk.len() < 16 {
            return Err(invalid("truncated 16-byte spill pair record"));
        }
        let mut kb = [0u8; 8];
        kb.copy_from_slice(&chunk[0..8]);
        let mut cb = [0u8; 8];
        cb.copy_from_slice(&chunk[8..16]);
        Ok((u128::from(u64::from_le_bytes(kb)), u64::from_le_bytes(cb)))
    } else {
        if chunk.len() < 24 {
            return Err(invalid("truncated 24-byte spill pair record"));
        }
        let mut kb = [0u8; 16];
        kb.copy_from_slice(&chunk[0..16]);
        let mut cb = [0u8; 8];
        cb.copy_from_slice(&chunk[16..24]);
        Ok((u128::from_le_bytes(kb), u64::from_le_bytes(cb)))
    }
}

fn decode_key_only(chunk: &[u8], k_le32: bool) -> ProcessingResult<u128> {
    decode_pair(chunk, k_le32).map(|(k, _)| k)
}

fn read_at_exact(file: &File, mut buf: &mut [u8], mut offset: u64) -> ProcessingResult<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        while !buf.is_empty() {
            match file.read_at(buf, offset) {
                Ok(0) => return Err(invalid("unexpected EOF while reading spill segment")),
                Ok(n) => {
                    buf = &mut buf[n..];
                    offset += n as u64;
                }
                Err(ref e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(io_err("pread on spill file failed", e)),
            }
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        while !buf.is_empty() {
            match file.seek_read(buf, offset) {
                Ok(0) => return Err(invalid("unexpected EOF while reading spill segment")),
                Ok(n) => {
                    buf = &mut buf[n..];
                    offset += n as u64;
                }
                Err(ref e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(io_err("seek_read on spill file failed", e)),
            }
        }
        Ok(())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (file, buf, offset);
        Err(invalid("external spill reader unsupported on this OS"))
    }
}

#[cfg(target_os = "linux")]
fn fadvise_dontneed(file: &File) {
    use std::os::unix::io::AsRawFd;
    let fd = file.as_raw_fd();
    unsafe {
        // SAFETY: fd is a valid open descriptor; POSIX_FADV_DONTNEED is purely advisory and
        // never modifies file contents (callers flush before invoking it).
        let _ = libc::posix_fadvise(fd, 0, 0, libc::POSIX_FADV_DONTNEED);
    }
}

#[cfg(not(target_os = "linux"))]
fn fadvise_dontneed(_file: &File) {}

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

    fn subdir(&self, name: &str) -> ProcessingResult<PathBuf> {
        let p = self.dir.join(name);
        fs::create_dir(&p).map_err(|e| io_err("create worker temp subdir failed", e))?;
        Ok(p)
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

#[derive(Debug, Clone, Copy)]
struct ManifestRun {
    group: u16,
    offset: u64,
    len: u64,
    records: u64,
}

#[derive(Debug, Clone)]
enum RunSpec {
    File {
        file: Arc<File>,
        offset: u64,
        len: u64,
        records: u64,
    },
    Memory {
        pairs: Arc<Vec<(u128, u64)>>,
    },
}

impl RunSpec {
    fn records(&self) -> u64 {
        match self {
            RunSpec::File { records, .. } => *records,
            RunSpec::Memory { pairs } => pairs.len() as u64,
        }
    }
}

enum RunCursor {
    File {
        file: Arc<File>,
        next_offset: u64,
        remaining_bytes: u64,
        k_le32: bool,
        buf: Vec<u8>,
        pos: usize,
        valid_bytes: usize,
    },
    Memory {
        pairs: Arc<Vec<(u128, u64)>>,
        pos: usize,
    },
}

impl RunCursor {
    fn new(spec: &RunSpec, k_le32: bool) -> Self {
        match spec {
            RunSpec::File {
                file,
                offset,
                len,
                records,
            } => {
                let rs = rec_size(k_le32);
                let buf_cap_recs = (*records).clamp(1, 512) as usize;
                RunCursor::File {
                    file: Arc::clone(file),
                    next_offset: *offset,
                    remaining_bytes: *len,
                    k_le32,
                    buf: vec![0u8; rs * buf_cap_recs],
                    pos: 0,
                    valid_bytes: 0,
                }
            }
            RunSpec::Memory { pairs } => RunCursor::Memory {
                pairs: Arc::clone(pairs),
                pos: 0,
            },
        }
    }

    fn next_record(&mut self) -> ProcessingResult<Option<(u128, u64)>> {
        match self {
            RunCursor::Memory { pairs, pos } => {
                if *pos >= pairs.len() {
                    return Ok(None);
                }
                let v = pairs[*pos];
                *pos += 1;
                Ok(Some(v))
            }
            RunCursor::File {
                file,
                next_offset,
                remaining_bytes,
                k_le32,
                buf,
                pos,
                valid_bytes,
            } => {
                let rs = rec_size(*k_le32);
                if *pos >= *valid_bytes {
                    if *remaining_bytes == 0 {
                        return Ok(None);
                    }
                    let want = (*remaining_bytes).min(buf.len() as u64) as usize;
                    let want_aligned = (want / rs) * rs;
                    if want_aligned == 0 {
                        return Err(invalid(
                            "spill segment byte length is not a multiple of record size",
                        ));
                    }
                    read_at_exact(file, &mut buf[..want_aligned], *next_offset)?;
                    *next_offset += want_aligned as u64;
                    *remaining_bytes -= want_aligned as u64;
                    *pos = 0;
                    *valid_bytes = want_aligned;
                }
                let (k, c) = decode_pair(&buf[*pos..*pos + rs], *k_le32)?;
                *pos += rs;
                Ok(Some((k, c)))
            }
        }
    }
}

#[derive(Clone, Copy)]
struct HeapItem {
    key: u128,
    count: u64,
    run_idx: u32,
}

impl PartialEq for HeapItem {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key && self.run_idx == other.run_idx
    }
}
impl Eq for HeapItem {}
impl PartialOrd for HeapItem {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for HeapItem {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .key
            .cmp(&self.key)
            .then_with(|| other.run_idx.cmp(&self.run_idx))
    }
}

fn merge_runs_into_vec(runs: &[RunSpec], k_le32: bool) -> ProcessingResult<Vec<(u128, u64)>> {
    let mut out = Vec::new();
    merge_runs_with(runs, k_le32, |k, c| {
        out.push((k, c));
        Ok(())
    })?;
    Ok(out)
}

fn merge_runs_with<F>(runs: &[RunSpec], k_le32: bool, mut emit: F) -> ProcessingResult<u64>
where
    F: FnMut(u128, u64) -> ProcessingResult<()>,
{
    if runs.is_empty() {
        return Ok(0);
    }
    if runs.len() > MAX_FANIN {
        return Err(invalid("internal k-way merge fan-in exceeds cap"));
    }
    let mut cursors: Vec<RunCursor> = runs.iter().map(|r| RunCursor::new(r, k_le32)).collect();
    let mut heap = BinaryHeap::with_capacity(runs.len());
    for (idx, cur) in cursors.iter_mut().enumerate() {
        if let Some((k, c)) = cur.next_record()? {
            heap.push(HeapItem {
                key: k,
                count: c,
                run_idx: idx as u32,
            });
        }
    }

    let mut n_unique = 0u64;
    while let Some(first) = heap.pop() {
        let key = first.key;
        let mut sum = first.count;
        let i0 = first.run_idx as usize;
        if let Some((nk, nc)) = cursors[i0].next_record()? {
            heap.push(HeapItem {
                key: nk,
                count: nc,
                run_idx: first.run_idx,
            });
        }
        while heap.peek().map(|h| h.key == key).unwrap_or(false) {
            let item = heap
                .pop()
                .ok_or_else(|| invalid("heap peek/pop mismatch"))?;
            sum = sum.checked_add(item.count).ok_or_else(|| {
                ProcessingError::overflow("u64 k-mer count overflow during external merge")
            })?;
            let ii = item.run_idx as usize;
            if let Some((nk, nc)) = cursors[ii].next_record()? {
                heap.push(HeapItem {
                    key: nk,
                    count: nc,
                    run_idx: item.run_idx,
                });
            }
        }
        emit(key, sum)?;
        n_unique = n_unique
            .checked_add(1)
            .ok_or_else(|| ProcessingError::overflow("unique key counter overflow"))?;
    }
    Ok(n_unique)
}

fn open_rw_file(path: &Path, create_new_truncate: bool) -> ProcessingResult<File> {
    let mut oo = OpenOptions::new();
    oo.read(true).write(true);
    if create_new_truncate {
        oo.create(true).truncate(true);
    }
    oo.open(path)
        .map_err(|e| io_err("open temp run file read+write failed", e))
}

fn reduce_fanin(
    runs: Vec<RunSpec>,
    k_le32: bool,
    worker_dir: &Path,
    tag: &str,
) -> ProcessingResult<Vec<RunSpec>> {
    let mut cur: Vec<RunSpec> = runs.into_iter().filter(|r| r.records() > 0).collect();
    let mut round = 0usize;
    while cur.len() > MAX_FANIN {
        let mut next_runs = Vec::with_capacity(cur.len() / MAX_FANIN + 1);
        for (gi, group) in cur.chunks(MAX_FANIN).enumerate() {
            let p = worker_dir.join(format!("fanin_{tag}_{round}_{gi}.bin"));
            let mut f = open_rw_file(&p, true)?;
            let n = {
                let mut bw = BufWriter::with_capacity(256 * 1024, &mut f);
                let mut raw = Vec::with_capacity(64 * 1024);
                let n_res = merge_runs_with(group, k_le32, |k, c| {
                    encode_pair(k, c, k_le32, &mut raw);
                    if raw.len() >= 64 * 1024 {
                        bw.write_all(&raw)
                            .map_err(|e| io_err("write fanin merge chunk failed", e))?;
                        raw.clear();
                    }
                    Ok(())
                })?;
                if !raw.is_empty() {
                    bw.write_all(&raw)
                        .map_err(|e| io_err("write fanin final chunk failed", e))?;
                }
                bw.flush()
                    .map_err(|e| io_err("flush fanin merge file failed", e))?;
                n_res
            };
            fadvise_dontneed(&f);
            let len = n * rec_size(k_le32) as u64;
            next_runs.push(RunSpec::File {
                file: Arc::new(f),
                offset: 0,
                len,
                records: n,
            });
        }
        cur = next_runs;
        round += 1;
    }
    Ok(cur)
}

fn initial_interval_bounds(bid: usize, p: u8, k: usize) -> (u128, u128) {
    let shift = (2 * k).saturating_sub(usize::from(p));
    if shift == 0 {
        let v = bid as u128;
        return (v, v);
    }
    let lo = (bid as u128) << shift;
    let hi = if bid + 1 >= (1usize << usize::from(p)) {
        max_key_for_k(k)
    } else {
        (((bid + 1) as u128) << shift) - 1
    };
    (lo, hi)
}

fn max_key_for_k(k: usize) -> u128 {
    let bits = 2 * k;
    if bits >= 128 {
        u128::MAX
    } else {
        (1u128 << bits) - 1
    }
}

/// Per-worker single staging file with exact logical byte offsets per emitted initial interval.
struct WorkerSegSink {
    bw: BufWriter<File>,
    logical_offset: u64,
    raw_buf: Vec<u8>,
    k_le32: bool,
}

impl WorkerSegSink {
    fn create(path: &Path, k_le32: bool) -> ProcessingResult<Self> {
        let f = File::create(path).map_err(|e| io_err("create worker staging file failed", e))?;
        Ok(Self {
            bw: BufWriter::with_capacity(512 * 1024, f),
            logical_offset: 0,
            raw_buf: Vec::with_capacity(256 * 1024),
            k_le32,
        })
    }

    fn emit_pair(&mut self, key: u128, count: u64) -> ProcessingResult<()> {
        encode_pair(key, count, self.k_le32, &mut self.raw_buf);
        if self.raw_buf.len() >= 256 * 1024 {
            self.bw
                .write_all(&self.raw_buf)
                .map_err(|e| io_err("write worker staging segment failed", e))?;
            self.logical_offset += self.raw_buf.len() as u64;
            self.raw_buf.clear();
        }
        Ok(())
    }

    /// Exact logical byte position including bytes currently buffered in `raw_buf`.
    fn logical_pos(&self) -> u64 {
        self.logical_offset + self.raw_buf.len() as u64
    }

    fn flush_pending(&mut self) -> ProcessingResult<()> {
        if !self.raw_buf.is_empty() {
            self.bw
                .write_all(&self.raw_buf)
                .map_err(|e| io_err("write pending worker staging bytes failed", e))?;
            self.logical_offset += self.raw_buf.len() as u64;
            self.raw_buf.clear();
        }
        self.bw
            .flush()
            .map_err(|e| io_err("flush worker staging segment failed", e))?;
        Ok(())
    }
}

struct BucketOut {
    leaves: Vec<LeafBucketStats>,
    emitted_distinct: u64,
    deep_cut_leaves: u64,
    worker_idx: usize,
    seg_offset: u64,
    seg_byte_len: u64,
}

#[allow(clippy::too_many_arguments)]
fn split_slice_ram(
    node: &[(u128, u64)],
    lo: u128,
    hi: u128,
    depth: u32,
    s_max: u64,
    d_cap: u32,
    filter: &CountFilter,
    seg: &mut WorkerSegSink,
    stats: &mut Vec<LeafBucketStats>,
    deep_cut_leaves: &mut u64,
    emitted_distinct: &mut u64,
) -> ProcessingResult<()> {
    let n = node.len() as u64;
    if n == 0 {
        return Ok(());
    }
    if n <= s_max {
        let mut emitted_here = 0u64;
        for &(k, c) in node {
            if filter.passes(c) {
                seg.emit_pair(k, c)?;
                emitted_here += 1;
            }
        }
        *emitted_distinct = emitted_distinct
            .checked_add(emitted_here)
            .ok_or_else(|| ProcessingError::overflow("emitted distinct overflow"))?;
        stats.push(LeafBucketStats {
            interval_lo: lo,
            interval_hi: hi,
            leaf_distinct: n,
            emitted_keys: emitted_here,
        });
        return Ok(());
    }
    if depth >= d_cap {
        // Guard fallback: consecutive unique-key slices of size <= s_max (all bounds exact).
        let chunk_sz = s_max as usize;
        for chunk in node.chunks(chunk_sz) {
            let cn = chunk.len() as u64;
            let mut emitted_here = 0u64;
            for &(k, c) in chunk {
                if filter.passes(c) {
                    seg.emit_pair(k, c)?;
                    emitted_here += 1;
                }
            }
            *emitted_distinct = emitted_distinct
                .checked_add(emitted_here)
                .ok_or_else(|| ProcessingError::overflow("emitted distinct overflow"))?;
            *deep_cut_leaves = deep_cut_leaves
                .checked_add(1)
                .ok_or_else(|| ProcessingError::overflow("deep_cut_leaves overflow"))?;
            stats.push(LeafBucketStats {
                interval_lo: chunk[0].0,
                interval_hi: chunk[chunk.len() - 1].0,
                leaf_distinct: cn,
                emitted_keys: emitted_here,
            });
        }
        return Ok(());
    }

    let mid = node.len() / 2;
    let pivot = node[mid].0;
    if pivot <= lo {
        return Err(invalid(
            "median pivot must exceed left interval lower bound",
        ));
    }
    let left = &node[..mid];
    let right = &node[mid..];
    split_slice_ram(
        left,
        lo,
        pivot - 1,
        depth + 1,
        s_max,
        d_cap,
        filter,
        seg,
        stats,
        deep_cut_leaves,
        emitted_distinct,
    )?;
    split_slice_ram(
        right,
        pivot,
        hi,
        depth + 1,
        s_max,
        d_cap,
        filter,
        seg,
        stats,
        deep_cut_leaves,
        emitted_distinct,
    )?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn split_view_file(
    file: &Arc<File>,
    off: u64,
    n: u64,
    lo: u128,
    hi: u128,
    depth: u32,
    s_max: u64,
    d_cap: u32,
    k_le32: bool,
    filter: &CountFilter,
    seg: &mut WorkerSegSink,
    stats: &mut Vec<LeafBucketStats>,
    deep_cut_leaves: &mut u64,
    emitted_distinct: &mut u64,
) -> ProcessingResult<()> {
    if n == 0 {
        return Ok(());
    }
    let rs = rec_size(k_le32);
    if n <= s_max || depth >= d_cap {
        let cap_recs = (s_max as usize).clamp(1, 32_768);
        let mut buf = vec![0u8; cap_recs * rs];
        let mut done = 0u64;
        while done < n {
            let take = (n - done).min(cap_recs as u64) as usize;
            read_at_exact(file, &mut buf[..take * rs], off + done * rs as u64)?;
            let chunk_n = take as u64;
            let first_k = if take > 0 {
                decode_key_only(&buf[..rs], k_le32)?
            } else {
                lo
            };
            let last_k = if take > 0 {
                decode_key_only(&buf[(take - 1) * rs..take * rs], k_le32)?
            } else {
                hi
            };
            let mut emitted_here = 0u64;
            for i in 0..take {
                let (k, c) = decode_pair(&buf[i * rs..(i + 1) * rs], k_le32)?;
                if filter.passes(c) {
                    seg.emit_pair(k, c)?;
                    emitted_here += 1;
                }
            }
            *emitted_distinct = emitted_distinct
                .checked_add(emitted_here)
                .ok_or_else(|| ProcessingError::overflow("emitted distinct overflow"))?;
            let (ilo, ihi, ln, is_deep) = if n <= s_max {
                (lo, hi, n, false)
            } else {
                (first_k, last_k, chunk_n, true)
            };
            if is_deep {
                *deep_cut_leaves = deep_cut_leaves
                    .checked_add(1)
                    .ok_or_else(|| ProcessingError::overflow("deep_cut_leaves overflow"))?;
            }
            stats.push(LeafBucketStats {
                interval_lo: ilo,
                interval_hi: ihi,
                leaf_distinct: ln,
                emitted_keys: emitted_here,
            });
            done += chunk_n;
        }
        return Ok(());
    }

    let mid = n / 2;
    let mut pbuf = vec![0u8; rs];
    read_at_exact(file, &mut pbuf, off + mid * rs as u64)?;
    let pivot = decode_key_only(&pbuf, k_le32)?;
    if pivot <= lo {
        return Err(invalid(
            "file median pivot must exceed left interval lower bound",
        ));
    }
    let left_n = mid;
    let right_n = n - mid;
    let left_len = left_n * rs as u64;
    split_view_file(
        file,
        off,
        left_n,
        lo,
        pivot - 1,
        depth + 1,
        s_max,
        d_cap,
        k_le32,
        filter,
        seg,
        stats,
        deep_cut_leaves,
        emitted_distinct,
    )?;
    split_view_file(
        file,
        off + left_len,
        right_n,
        pivot,
        hi,
        depth + 1,
        s_max,
        d_cap,
        k_le32,
        filter,
        seg,
        stats,
        deep_cut_leaves,
        emitted_distinct,
    )?;
    Ok(())
}

struct GroupWriter {
    path: PathBuf,
    bw: BufWriter<File>,
    written: u64,
}

struct Pass1Outcome {
    live_runs: Vec<Arc<Vec<(u128, u64)>>>,
    manifest: Vec<Vec<ManifestRun>>,
    group_files: Vec<Option<Arc<File>>>,
    spill_bytes: u64,
    estimated_peak_bytes: u64,
}

fn sort_flat_to_unique_pairs<K: KeyRepr>(mut flat: Vec<K>) -> Vec<(u128, u64)> {
    if flat.is_empty() {
        return Vec::new();
    }
    flat.sort_unstable();
    let mut out: Vec<(u128, u64)> = Vec::with_capacity(flat.len() / 2 + 1);
    let mut i = 0usize;
    while i < flat.len() {
        let k = flat[i];
        let mut j = i + 1;
        while j < flat.len() && flat[j] == k {
            j += 1;
        }
        out.push((k.to_u128(), (j - i) as u64));
        i = j;
    }
    out
}

/// Sort `flat` in place and encode sorted unique `(key, count)` records plus per-`bid` spans
/// in one linear pass (no intermediate `Vec<(u128, u64)>` allocation).
fn sort_flat_encode_group_run<K: KeyRepr>(
    mut flat: Vec<K>,
    group_bid_lo: usize,
    group_bid_hi: usize,
    k_u16: u16,
    p: u8,
    k_le32: bool,
) -> (Vec<u8>, Vec<(usize, u64, u64)>) {
    if flat.is_empty() {
        return (Vec::new(), Vec::new());
    }
    flat.sort_unstable();
    let rs = rec_size(k_le32);
    let mut raw = Vec::with_capacity(flat.len() * rs / 2);
    let mut spans: Vec<(usize, u64, u64)> = Vec::new();
    let mut cur_bid = usize::MAX;
    let mut span_start = 0u64;
    let mut rec_idx = 0u64;
    let mut i = 0usize;
    while i < flat.len() {
        let k = flat[i];
        let mut j = i + 1;
        while j < flat.len() && flat[j] == k {
            j += 1;
        }
        let key_u128 = k.to_u128();
        let b = bucket_id_of(key_u128, k_u16, p) as usize;
        if b != cur_bid {
            if cur_bid != usize::MAX {
                spans.push((cur_bid, span_start, rec_idx - span_start));
            }
            debug_assert!(b >= group_bid_lo && b < group_bid_hi);
            cur_bid = b;
            span_start = rec_idx;
        }
        encode_pair(key_u128, (j - i) as u64, k_le32, &mut raw);
        rec_idx += 1;
        i = j;
    }
    if cur_bid != usize::MAX {
        spans.push((cur_bid, span_start, rec_idx - span_start));
    }
    debug_assert_eq!((raw.len() as u64) % (rs as u64), 0);
    (raw, spans)
}

fn malloc_trim_heap() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        // SAFETY: malloc_trim(0) takes an integer pad and no pointers; standard glibc API.
        let _ = libc::malloc_trim(0);
    }
}

/// 1 ms Linux `RssAnon` high-watermark sampler covering transient Pass-2 / writer peaks.
/// RAII `Drop` stops and joins the thread even on early error returns.
#[cfg(target_os = "linux")]
struct RssPeakSampler {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    peak: std::sync::Arc<AtomicU64>,
    handle: Option<std::thread::JoinHandle<()>>,
}

#[cfg(target_os = "linux")]
impl RssPeakSampler {
    fn start(initial_peak: u64) -> Self {
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let peak = std::sync::Arc::new(AtomicU64::new(initial_peak));
        let s_stop = std::sync::Arc::clone(&stop);
        let s_peak = std::sync::Arc::clone(&peak);
        let handle = std::thread::Builder::new()
            .name("rss-peak-sampler".into())
            .spawn(move || {
                while !s_stop.load(AtomicOrdering::Relaxed) {
                    if let Some(r) = read_rss_anon_bytes() {
                        s_peak.fetch_max(r, AtomicOrdering::Relaxed);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            })
            .ok();
        Self { stop, peak, handle }
    }

    fn finish(mut self) -> u64 {
        self.stop.store(true, AtomicOrdering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        self.peak.load(AtomicOrdering::Relaxed)
    }
}

#[cfg(target_os = "linux")]
impl Drop for RssPeakSampler {
    fn drop(&mut self) {
        self.stop.store(true, AtomicOrdering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

struct BudgetTracker {
    estimated_peak: u64,
    pass1_spilled: bool,
    spill_bytes: u64,
}

fn run_pass1<K: KeyRepr>(
    req: &ExternalCountRequest<'_>,
    temp_dir: &Path,
    k_le32: bool,
    p: u8,
) -> ProcessingResult<Pass1Outcome> {
    use rayon::prelude::*;

    let k_u16 = req.kmer_size as u16;
    let b_init = 1usize << usize::from(p);
    let num_groups = if req.budget_bytes >= 256 * 1024 * 1024 {
        256usize
    } else if req.budget_bytes >= 32 * 1024 * 1024 {
        64usize
    } else {
        16usize
    }
    .min(b_init);
    let group_of_bid: Vec<usize> = (0..b_init).map(|b| (b * num_groups) / b_init).collect();
    let group_bid_bounds: Vec<(usize, usize)> = (0..num_groups)
        .map(|g| (g * b_init / num_groups, (g + 1) * b_init / num_groups))
        .collect();

    let num_slots = req.threads.clamp(1, 64).max(1);
    let mut worker_bufs: Vec<Vec<Vec<K>>> = (0..num_slots)
        .map(|_| (0..num_groups).map(|_| Vec::new()).collect())
        .collect();
    let mut manifest: Vec<Vec<ManifestRun>> = (0..b_init).map(|_| Vec::new()).collect();
    let mut group_writers: Vec<Option<GroupWriter>> = (0..num_groups).map(|_| None).collect();

    let mut total_input_bytes: u64 = 0;
    for ip in req.input_paths {
        if let Ok(m) = fs::metadata(ip) {
            total_input_bytes = total_input_bytes.saturating_add(m.len());
        }
    }
    let est_temp_need = total_input_bytes
        .min(req.budget_bytes.saturating_mul(2))
        .max(16 * 1024 * 1024);
    if let Some(free_b) = filesystem_available_bytes(temp_dir) {
        if free_b < est_temp_need.min(4 * 1024 * 1024 * 1024) {
            return Err(ProcessingError::new(format!(
                "insufficient temporary disk space in {}: available {} bytes, estimated need {} bytes",
                temp_dir.display(),
                free_b,
                est_temp_need
            )));
        }
    }

    #[cfg(target_os = "linux")]
    let base_rss_anon = read_rss_anon_bytes().unwrap_or(16 * 1024 * 1024);
    #[cfg(not(target_os = "linux"))]
    let base_rss_anon: u64 = 16 * 1024 * 1024;
    let mut tracker = BudgetTracker {
        estimated_peak: 0,
        pass1_spilled: false,
        spill_bytes: 0,
    };

    // Spill all currently buffered keys as per-coarse-group sorted runs sliced into exact
    // per-`bid` manifest byte ranges. Parallel group sort/encode; sequential group file append.
    let wave_groups = 8usize;
    let spill_all_groups = |worker_bufs: &mut Vec<Vec<Vec<K>>>,
                            manifest: &mut Vec<Vec<ManifestRun>>,
                            group_writers: &mut Vec<Option<GroupWriter>>,
                            tracker: &mut BudgetTracker|
     -> ProcessingResult<()> {
        for wave_start in (0..num_groups).step_by(wave_groups) {
            let wave_end = (wave_start + wave_groups).min(num_groups);
            // Move `Vec` ownership out of worker slots per group (zero data copy, worker slots
            // left with fresh empty Vecs) and release each group's heap as soon as its wave completes.
            let taken: Vec<(usize, Vec<Vec<K>>)> = (wave_start..wave_end)
                .map(|g| {
                    let slots: Vec<Vec<K>> = worker_bufs
                        .iter_mut()
                        .map(|slot_bufs| std::mem::take(&mut slot_bufs[g]))
                        .collect();
                    (g, slots)
                })
                .collect();

            let built: Vec<GroupRunEncoded> = taken
                .into_par_iter()
                .map(|(g, slots)| {
                    let total_len: usize = slots.iter().map(|v| v.len()).sum();
                    let mut flat: Vec<K> = Vec::with_capacity(total_len);
                    for mut vb in slots {
                        flat.append(&mut vb);
                    }
                    let (lo, hi) = group_bid_bounds[g];
                    let (raw, spans) = sort_flat_encode_group_run(flat, lo, hi, k_u16, p, k_le32);
                    (g, raw, spans)
                })
                .collect();

            let rs = rec_size(k_le32) as u64;
            for (g, raw, spans) in built {
                if spans.is_empty() {
                    continue;
                }
                if group_writers[g].is_none() {
                    let path = temp_dir.join(format!("group_{g:03}.bin"));
                    let f = OpenOptions::new()
                        .create(true)
                        .write(true)
                        .truncate(true)
                        .open(&path)
                        .map_err(|e| io_err("create group spill file failed", e))?;
                    group_writers[g] = Some(GroupWriter {
                        path,
                        bw: BufWriter::with_capacity(256 * 1024, f),
                        written: 0,
                    });
                }
                let gw = group_writers[g]
                    .as_mut()
                    .ok_or_else(|| invalid("group writer missing after init"))?;
                let run_off = gw.written;
                gw.bw
                    .write_all(&raw)
                    .map_err(|e| io_err("write coarse group run failed", e))?;
                let raw_len = raw.len() as u64;
                debug_assert_eq!(spans.iter().map(|s| s.2).sum::<u64>() * rs, raw_len);
                for &(bid, start_rec, n_recs) in &spans {
                    manifest[bid].push(ManifestRun {
                        group: g as u16,
                        offset: run_off + start_rec * rs,
                        len: n_recs * rs,
                        records: n_recs,
                    });
                }
                gw.written += raw_len;
                tracker.spill_bytes = tracker
                    .spill_bytes
                    .checked_add(raw_len)
                    .ok_or_else(|| ProcessingError::overflow("spill_bytes overflow"))?;
            }
        }

        malloc_trim_heap();
        tracker.pass1_spilled = true;
        #[cfg(target_os = "linux")]
        {
            let post_rss = read_rss_anon_bytes().unwrap_or(base_rss_anon);
            tracker.estimated_peak = tracker.estimated_peak.max(post_rss);
        }
        Ok(())
    };

    let check_budget = |worker_bufs: &mut Vec<Vec<Vec<K>>>,
                        manifest: &mut Vec<Vec<ManifestRun>>,
                        group_writers: &mut Vec<Option<GroupWriter>>,
                        tracker: &mut BudgetTracker|
     -> ProcessingResult<()> {
        let mut live_keys = 0u64;
        for slot_bufs in worker_bufs.iter() {
            for buf in slot_bufs.iter() {
                live_keys = live_keys.saturating_add(buf.len() as u64);
            }
        }
        let has_live = live_keys > 0;
        let model_cand = {
            let mut alloc_b = 0u64;
            for slot_bufs in worker_bufs.iter() {
                for buf in slot_bufs.iter() {
                    alloc_b =
                        alloc_b.saturating_add((buf.capacity() * std::mem::size_of::<K>()) as u64);
                }
            }
            alloc_b.saturating_add(base_rss_anon)
        };
        #[cfg(target_os = "linux")]
        let cand = read_rss_anon_bytes().unwrap_or(model_cand);
        #[cfg(not(target_os = "linux"))]
        let cand = model_cand;

        if (tracker.pass1_spilled || has_live) && tracker.estimated_peak < cand {
            tracker.estimated_peak = cand;
        }
        let trigger = if tracker.pass1_spilled {
            has_live && (cand as u128).saturating_mul(100) > (req.budget_bytes as u128) * 65
        } else {
            has_live && over_80(cand, req.budget_bytes)
        };
        if trigger {
            spill_all_groups(worker_bufs, manifest, group_writers, tracker)?;
        }
        Ok(())
    };

    let batch_records: usize =
        ((req.budget_bytes / 16_384).max(64) / num_slots as u64).clamp(64, 8_192) as usize;
    let mut round_batches: Vec<BatchBuffer> = (0..num_slots)
        .map(|_| {
            (
                Vec::with_capacity(batch_records * 128),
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

        std::thread::scope(|s| -> ProcessingResult<()> {
            let mut handles = Vec::with_capacity(filled);
            let group_of_bid_ref: &[usize] = group_of_bid.as_slice();
            for (slot_bufs, (bytes, spans)) in worker_bufs
                .iter_mut()
                .take(filled)
                .zip(round_batches.iter().take(filled))
            {
                let bytes: &[u8] = bytes.as_slice();
                let spans: &[(u32, u32)] = spans.as_slice();
                let k = req.kmer_size;
                let canonical = req.canonical;
                handles.push(s.spawn(move || -> ProcessingResult<()> {
                    for &(a, b) in spans.iter() {
                        let seq = &bytes[a as usize..b as usize];
                        let r = for_each_window(seq, k, canonical, |key| {
                            let bid = bucket_id_of(key, k as u16, p) as usize;
                            slot_bufs[group_of_bid_ref[bid]].push(K::from_u128(key));
                            Ok::<(), ProcessingError>(())
                        });
                        match r {
                            Ok(_) => {}
                            Err(WindowError::InvalidK(bad_k)) => {
                                return Err(
                                    crate::error::KmerError::InvalidKmerSize(bad_k as u32).into()
                                );
                            }
                            Err(WindowError::Emit(e)) => return Err(e),
                        }
                    }
                    Ok(())
                }));
            }
            for h in handles {
                h.join()
                    .map_err(|_| ProcessingError::new("Pass-1 worker thread panicked"))??;
            }
            Ok(())
        })?;

        check_budget(
            &mut worker_bufs,
            &mut manifest,
            &mut group_writers,
            &mut tracker,
        )?;
    }

    check_budget(
        &mut worker_bufs,
        &mut manifest,
        &mut group_writers,
        &mut tracker,
    )?;

    // Convert remaining unspilled buffers into in-memory sorted unique runs per `bid`
    // (no disk write, so `spill_bytes` and the spill/budget equivalence are unchanged).
    let leftover_groups: Vec<(usize, Vec<(u128, u64)>)> = {
        let mut grouped: Vec<Vec<K>> = (0..num_groups).map(|_| Vec::new()).collect();
        for slot_bufs in worker_bufs.iter_mut() {
            for (g, buf) in slot_bufs.iter_mut().enumerate() {
                grouped[g].append(buf);
            }
        }
        grouped
            .into_par_iter()
            .enumerate()
            .map(|(g, flat)| (g, sort_flat_to_unique_pairs(flat)))
            .collect()
    };
    let mut live_slots: Vec<Vec<(u128, u64)>> = (0..b_init).map(|_| Vec::new()).collect();
    for (_, pairs) in leftover_groups {
        let mut cur_bid = usize::MAX;
        let mut start_idx = 0usize;
        for idx in 0..=pairs.len() {
            let b = if idx < pairs.len() {
                bucket_id_of(pairs[idx].0, k_u16, p) as usize
            } else {
                usize::MAX
            };
            if b != cur_bid {
                if cur_bid != usize::MAX {
                    live_slots[cur_bid].extend_from_slice(&pairs[start_idx..idx]);
                }
                cur_bid = b;
                start_idx = idx;
            }
        }
    }
    let live_runs: Vec<Arc<Vec<(u128, u64)>>> = live_slots.into_iter().map(Arc::new).collect();
    drop(worker_bufs);

    let mut group_files: Vec<Option<Arc<File>>> = (0..num_groups).map(|_| None).collect();
    for (g, gw_opt) in group_writers.into_iter().enumerate() {
        if let Some(gw) = gw_opt {
            let GroupWriter { path, bw, written } = gw;
            let f = bw
                .into_inner()
                .map_err(|e| io_err("flush group writer into_inner failed", e.into_error()))?;
            f.sync_data()
                .map_err(|e| io_err("sync group spill file failed", e))?;
            fadvise_dontneed(&f);
            drop(f);
            if written == 0 {
                let _ = fs::remove_file(&path);
            } else {
                group_files[g] = Some(open_read_arc(&path)?);
            }
        }
    }

    Ok(Pass1Outcome {
        live_runs,
        manifest,
        group_files,
        spill_bytes: tracker.spill_bytes,
        estimated_peak_bytes: tracker.estimated_peak,
    })
}

fn open_read_arc(path: &Path) -> ProcessingResult<Arc<File>> {
    let f = File::open(path).map_err(|e| io_err("open spill file for reading failed", e))?;
    Ok(Arc::new(f))
}

#[allow(clippy::too_many_arguments)]
fn process_one_initial_bucket(
    bid: usize,
    manifest_b: &[ManifestRun],
    live_pairs: &Arc<Vec<(u128, u64)>>,
    group_files: &[Option<Arc<File>>],
    worker_dir: &Path,
    seg: &mut WorkerSegSink,
    k_le32: bool,
    kmer_size: usize,
    p: u8,
    filter: &CountFilter,
    in_ram_merge_cap: usize,
) -> ProcessingResult<BucketOut> {
    let mut runs: Vec<RunSpec> = Vec::with_capacity(manifest_b.len() + 1);
    for mr in manifest_b {
        if mr.records == 0 {
            continue;
        }
        let gf = group_files
            .get(usize::from(mr.group))
            .and_then(|o| o.as_ref())
            .ok_or_else(|| invalid("manifest references missing group spill file"))?;
        runs.push(RunSpec::File {
            file: Arc::clone(gf),
            offset: mr.offset,
            len: mr.len,
            records: mr.records,
        });
    }

    let (lo, hi) = initial_interval_bounds(bid, p, kmer_size);
    let seg_start = seg.logical_pos();
    let mut leaves: Vec<LeafBucketStats> = Vec::new();
    let mut deep_cut_leaves = 0u64;
    let mut emitted_distinct = 0u64;

    if !live_pairs.is_empty() {
        runs.push(RunSpec::Memory {
            pairs: Arc::clone(live_pairs),
        });
    }

    let runs = reduce_fanin(runs, k_le32, worker_dir, &format!("b{bid}"))?;
    let total_run_records: u64 = runs.iter().map(|r| r.records()).sum();

    if total_run_records > in_ram_merge_cap as u64 {
        let u_path = worker_dir.join(format!("ukeys_{bid}.bin"));
        let mut f = open_rw_file(&u_path, true)?;
        let n_ukeys;
        {
            let mut bw = BufWriter::with_capacity(256 * 1024, &mut f);
            let mut raw = Vec::with_capacity(64 * 1024);
            n_ukeys = merge_runs_with(&runs, k_le32, |k, c| {
                encode_pair(k, c, k_le32, &mut raw);
                if raw.len() >= 64 * 1024 {
                    bw.write_all(&raw)
                        .map_err(|e| io_err("write ukeys merge chunk failed", e))?;
                    raw.clear();
                }
                Ok(())
            })?;
            if !raw.is_empty() {
                bw.write_all(&raw)
                    .map_err(|e| io_err("write ukeys final chunk failed", e))?;
            }
            bw.flush()
                .map_err(|e| io_err("flush ukeys merge file failed", e))?;
        }
        let u_arc = Arc::new(f);
        fadvise_dontneed(&u_arc);
        split_view_file(
            &u_arc,
            0,
            n_ukeys,
            lo,
            hi,
            0,
            S_MAX_LEAF_KEYS,
            MAX_SPLIT_DEPTH,
            k_le32,
            filter,
            seg,
            &mut leaves,
            &mut deep_cut_leaves,
            &mut emitted_distinct,
        )?;
        drop(u_arc);
        let _ = fs::remove_file(&u_path);
    } else {
        let pairs = merge_runs_into_vec(&runs, k_le32)?;
        split_slice_ram(
            &pairs,
            lo,
            hi,
            0,
            S_MAX_LEAF_KEYS,
            MAX_SPLIT_DEPTH,
            filter,
            seg,
            &mut leaves,
            &mut deep_cut_leaves,
            &mut emitted_distinct,
        )?;
    }

    Ok(BucketOut {
        leaves,
        emitted_distinct,
        deep_cut_leaves,
        worker_idx: 0,
        seg_offset: seg_start,
        seg_byte_len: seg.logical_pos() - seg_start,
    })
}

fn quantile_sorted(sorted_vals: &[u64], q_pct: usize) -> u64 {
    if sorted_vals.is_empty() {
        return 0;
    }
    let idx = (sorted_vals.len() - 1) * q_pct / 100;
    sorted_vals[idx]
}

fn stream_range_pairs<F>(
    file: &File,
    mut offset: u64,
    mut remaining: u64,
    k_le32: bool,
    buf: &mut [u8],
    mut emit: F,
) -> ProcessingResult<()>
where
    F: FnMut(u128, u64) -> ProcessingResult<()>,
{
    let rs = rec_size(k_le32);
    let chunk_bytes = (buf.len() / rs) * rs;
    if chunk_bytes == 0 || !offset.is_multiple_of(rs as u64) || !remaining.is_multiple_of(rs as u64)
    {
        return Err(invalid("misaligned staging segment byte range"));
    }
    while remaining > 0 {
        let want = (remaining as usize).min(chunk_bytes);
        let want_aligned = (want / rs) * rs;
        read_at_exact(file, &mut buf[..want_aligned], offset)?;
        let n_recs = want_aligned / rs;
        for i in 0..n_recs {
            let (k, c) = decode_pair(&buf[i * rs..(i + 1) * rs], k_le32)?;
            emit(k, c)?;
        }
        offset += want_aligned as u64;
        remaining -= want_aligned as u64;
    }
    Ok(())
}

fn stream_ordered_chunks<F>(
    worker_files: &[Option<Arc<File>>],
    chunks: &[(usize, u64, u64)],
    k_le32: bool,
    buf: &mut [u8],
    mut emit: F,
) -> ProcessingResult<()>
where
    F: FnMut(u128, u64) -> ProcessingResult<()>,
{
    for &(widx, off, len) in chunks {
        if len == 0 {
            continue;
        }
        let f = worker_files
            .get(widx)
            .and_then(|o| o.as_ref())
            .ok_or_else(|| invalid("staging chunk references missing worker segment file"))?;
        stream_range_pairs(f, off, len, k_le32, buf, &mut emit)?;
    }
    Ok(())
}

fn write_v2_stream<W: Write>(
    writer: &mut W,
    header: &DatabaseHeader,
    worker_files: &[Option<Arc<File>>],
    chunks: &[(usize, u64, u64)],
    k_le32: bool,
) -> ProcessingResult<u64> {
    header
        .write_to(writer)
        .map_err(|e| io_err("write v2 header failed", e))?;
    let mut obs = 0u64;
    let mut wbuf = Vec::with_capacity(20 * 65_536);
    let mut rbuf = vec![0u8; 4 * 1024 * 1024];
    stream_ordered_chunks(worker_files, chunks, k_le32, &mut rbuf, |key, count| {
        let c32 = u32::try_from(count).map_err(|_| {
            ProcessingError::overflow(
                "k-mer count exceeds u32::MAX for v2 output; use --format-version 3",
            )
        })?;
        wbuf.extend_from_slice(&key.to_le_bytes());
        wbuf.extend_from_slice(&c32.to_le_bytes());
        if wbuf.len() >= 20 * 65_536 {
            writer
                .write_all(&wbuf)
                .map_err(|e| io_err("write v2 records failed", e))?;
            wbuf.clear();
        }
        obs = obs
            .checked_add(count)
            .ok_or_else(|| ProcessingError::overflow("observations sum overflow"))?;
        Ok(())
    })?;
    if !wbuf.is_empty() {
        writer
            .write_all(&wbuf)
            .map_err(|e| io_err("write final v2 records failed", e))?;
    }
    Ok(obs)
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

    let k_le32 = req.kmer_size <= 32;
    let k_u16 = req.kmer_size as u16;
    let p = prefix_bits_for_k(k_u16)?;
    let b_init = 1usize << usize::from(p);

    let ws = TempWorkspace::create(req.temp_parent.as_deref())?;
    let max_worker_threads = req.threads.clamp(1, 64);

    let run_t0 = Instant::now();
    #[cfg(target_os = "linux")]
    let rss_sampler = RssPeakSampler::start(0);
    let pass1 = run_pass1::<K>(req, ws.path(), k_le32, p)?;
    let pass1_wall_s = run_t0.elapsed().as_secs_f64();
    let pass2_t0 = Instant::now();

    let mut non_empty_bids: Vec<usize> = Vec::new();
    let mut work_sizes: Vec<u64> = vec![0u64; b_init];
    for b in 0..b_init {
        let manifest_bytes: u64 = pass1.manifest[b].iter().map(|m| m.len).sum();
        let table_len = pass1.live_runs[b].len() as u64;
        let ws_b = manifest_bytes.saturating_add(table_len.saturating_mul(16));
        work_sizes[b] = ws_b;
        if ws_b > 0 {
            non_empty_bids.push(b);
        }
    }
    let non_empty_initial_count = non_empty_bids.len() as u64;
    non_empty_bids.sort_by(|&a, &b| work_sizes[b].cmp(&work_sizes[a]).then_with(|| a.cmp(&b)));

    let budget_workers_cap = ((req.budget_bytes / (16 * 1024 * 1024)) as usize).max(1);
    let num_workers = req
        .threads
        .max(1)
        .min(budget_workers_cap)
        .min(max_worker_threads)
        .min(non_empty_bids.len().max(1));

    let per_worker_ram = req.budget_bytes / (num_workers as u64).max(1);
    let in_ram_merge_cap: usize =
        ((per_worker_ram.saturating_mul(4) / 10) / 32).clamp(4_096, S_MAX_LEAF_KEYS * 4) as usize;

    let filter = CountFilter::new(req.min_count, req.max_count);
    let next_work = AtomicUsize::new(0);
    let error_slot: Mutex<Option<ProcessingError>> = Mutex::new(None);
    let result_slots: Vec<OnceLock<BucketOut>> = (0..b_init).map(|_| OnceLock::new()).collect();
    let worker_dirs: Vec<PathBuf> = (0..num_workers)
        .map(|w| ws.subdir(&format!("worker_{w}")))
        .collect::<ProcessingResult<Vec<_>>>()?;
    let worker_seg_paths: Vec<PathBuf> = (0..num_workers)
        .map(|w| worker_dirs[w].join("worker_staging.bin"))
        .collect();

    std::thread::scope(|scope| {
        for w in 0..num_workers {
            let lpt_ref = &non_empty_bids;
            let next_ref = &next_work;
            let err_ref = &error_slot;
            let res_ref = &result_slots;
            let tabs_ref = &pass1.live_runs;
            let man_ref = &pass1.manifest;
            let gfiles_ref = &pass1.group_files;
            let filter_ref = &filter;
            let wdir = &worker_dirs[w];
            let wseg_path = &worker_seg_paths[w];
            scope.spawn(move || {
                let mut seg = match WorkerSegSink::create(wseg_path, k_le32) {
                    Ok(s) => s,
                    Err(e) => {
                        if let Ok(mut slot) = err_ref.lock() {
                            if slot.is_none() {
                                *slot = Some(e);
                            }
                        }
                        return;
                    }
                };
                loop {
                    if err_ref.lock().map(|g| g.is_some()).unwrap_or(true) {
                        break;
                    }
                    let idx = next_ref.fetch_add(1, AtomicOrdering::Relaxed);
                    if idx >= lpt_ref.len() {
                        break;
                    }
                    let bid = lpt_ref[idx];
                    let r = process_one_initial_bucket(
                        bid,
                        &man_ref[bid],
                        &tabs_ref[bid],
                        gfiles_ref,
                        wdir,
                        &mut seg,
                        k_le32,
                        req.kmer_size,
                        p,
                        filter_ref,
                        in_ram_merge_cap,
                    );
                    match r {
                        Ok(mut out) => {
                            out.worker_idx = w;
                            let _ = res_ref[bid].set(out);
                        }
                        Err(e) => {
                            if let Ok(mut slot) = err_ref.lock() {
                                if slot.is_none() {
                                    *slot = Some(e);
                                }
                            }
                            break;
                        }
                    }
                }
                if let Err(e) = seg.flush_pending() {
                    if let Ok(mut slot) = err_ref.lock() {
                        if slot.is_none() {
                            *slot = Some(e);
                        }
                    }
                }
            });
        }
    });

    if let Some(e) = error_slot
        .into_inner()
        .map_err(|_| ProcessingError::new("error mutex poisoned"))?
    {
        return Err(e);
    }

    let pass2_wall_s = pass2_t0.elapsed().as_secs_f64();
    let assemble_t0 = Instant::now();
    // Open per-worker staging files once (read-only handles), iterate result_slots in bid order.
    let mut worker_files: Vec<Option<Arc<File>>> = Vec::with_capacity(num_workers);
    for p in &worker_seg_paths {
        if p.exists() {
            worker_files.push(Some(open_read_arc(p)?));
        } else {
            worker_files.push(None);
        }
    }

    let mut all_leaves: Vec<LeafBucketStats> = Vec::new();
    let mut emitted_distinct = 0u64;
    let mut deep_cut_leaves = 0u64;
    let mut chunks: Vec<(usize, u64, u64)> = Vec::with_capacity(non_empty_bids.len());
    for slot in result_slots {
        if let Some(out) = slot.into_inner() {
            all_leaves.extend_from_slice(&out.leaves);
            emitted_distinct = emitted_distinct
                .checked_add(out.emitted_distinct)
                .ok_or_else(|| ProcessingError::overflow("emitted_distinct sum overflow"))?;
            deep_cut_leaves += out.deep_cut_leaves;
            chunks.push((out.worker_idx, out.seg_offset, out.seg_byte_len));
        }
    }

    let total_observations: u64;
    let mut final_split_tree_hash = 0u64;

    if req.format_version == 3 {
        let mut meta = V3Metadata::new(k_u16, req.canonical)?;
        meta.min_count = req.min_count;
        meta.max_count = req.max_count;
        meta.input_digests = sha256_and_size_of_files(req.input_paths)?;
        let mut rbuf = vec![0u8; 4 * 1024 * 1024];

        if output_path.as_os_str() == "-" {
            let tmp_out = ws.path().join("stdout_v3_tmp.rkdb");
            {
                let f =
                    File::create(&tmp_out).map_err(|e| io_err("create temp v3 stdout file", e))?;
                let buf = BufWriter::with_capacity(4 * 1024 * 1024, f);
                let mut vw = V3Writer::new(buf, k_u16, req.canonical, meta)?;
                stream_ordered_chunks(&worker_files, &chunks, k_le32, &mut rbuf, |key, count| {
                    vw.push(key, count)?;
                    Ok(())
                })?;
                let (mut out_buf, hdr, _m) = vw.finish()?;
                out_buf
                    .flush()
                    .map_err(|e| io_err("flush v3 writer failed", e))?;
                drop(out_buf);
                final_split_tree_hash = hdr.split_tree_hash;
                total_observations = hdr.total_observations;
            }
            let mut f =
                File::open(&tmp_out).map_err(|e| io_err("reopen temp v3 stdout file", e))?;
            let mut stdout = io::stdout().lock();
            io::copy(&mut f, &mut stdout).map_err(|e| io_err("write v3 to stdout failed", e))?;
            stdout
                .flush()
                .map_err(|e| io_err("flush stdout failed", e))?;
            let _ = fs::remove_file(&tmp_out);
        } else if req.kmer_size <= 32 && !chunks.is_empty() {
            let mut atomic = AtomicFileWriter::with_capacity(
                output_path,
                OverwritePolicy::AllowOverwrite,
                LARGE_BUFFER_CAPACITY,
            )?;
            let hdr = {
                let fh = atomic.duplicate_file_handle()?;
                // Partition contiguous `bid`-ordered chunks into ~128 balanced ranges by record count.
                let total_recs: u64 = chunks
                    .iter()
                    .map(|&(_, _, blen)| blen / (rec_size(k_le32) as u64))
                    .sum();
                let target_ranges = 128usize.min(chunks.len());
                let mut chunk_ranges: Vec<(usize, usize)> = Vec::with_capacity(target_ranges);
                let mut start_idx = 0usize;
                let mut acc_recs = 0u64;
                for r in 0..target_ranges {
                    if start_idx >= chunks.len() {
                        break;
                    }
                    let remaining_ranges = (target_ranges - r) as u64;
                    let remaining_recs = total_recs.saturating_sub(acc_recs);
                    let target_recs = if remaining_ranges == 1 {
                        remaining_recs
                    } else {
                        remaining_recs / remaining_ranges
                    };
                    let mut end_idx = start_idx;
                    let mut cur_recs = 0u64;
                    while end_idx < chunks.len()
                        && (cur_recs < target_recs || end_idx < start_idx + 1)
                    {
                        let (_, _, blen) = chunks[end_idx];
                        cur_recs += blen / (rec_size(k_le32) as u64);
                        end_idx += 1;
                        if end_idx - start_idx >= chunks.len() / target_ranges + 2
                            && cur_recs >= target_recs
                        {
                            break;
                        }
                    }
                    let max_end = if remaining_ranges > 1 {
                        chunks.len().saturating_sub((remaining_ranges - 1) as usize)
                    } else {
                        chunks.len()
                    };
                    let end_idx = end_idx.clamp(start_idx + 1, max_end.max(start_idx + 1));
                    chunk_ranges.push((start_idx, end_idx));
                    for ch in chunks.iter().take(end_idx).skip(start_idx) {
                        acc_recs += ch.2 / (rec_size(k_le32) as u64);
                    }
                    start_idx = end_idx;
                }
                let n_ranges = chunk_ranges.len();
                let rs_u64 = rec_size(k_le32) as u64;
                let factory = |ri: usize| -> ProcessingResult<Vec<(u64, u64)>> {
                    let (c_lo, c_hi) = chunk_ranges[ri];
                    let total_b = chunks[c_lo..c_hi].iter().map(|c| c.2).sum::<u64>();
                    let mut out: Vec<(u64, u64)> = Vec::with_capacity((total_b / rs_u64) as usize);
                    let mut buf = vec![0u8; 4 * 1024 * 1024];
                    for &(widx, mut off, mut rem) in &chunks[c_lo..c_hi] {
                        let wf = worker_files
                            .get(widx)
                            .and_then(|o| o.as_ref())
                            .ok_or_else(|| invalid("missing worker staging file for chunk"))?;
                        while rem > 0 {
                            let take = rem.min(buf.len() as u64) as usize;
                            let take_aligned = (take / (rs_u64 as usize)) * rs_u64 as usize;
                            if take_aligned == 0 {
                                return Err(invalid("misaligned chunk staging segment"));
                            }
                            read_at_exact(wf, &mut buf[..take_aligned], off)?;
                            let mut p = 0usize;
                            while p < take_aligned {
                                let (k, c) = decode_pair(&buf[p..p + rec_size(k_le32)], k_le32)?;
                                out.push((k as u64, c));
                                p += rec_size(k_le32);
                            }
                            off += take_aligned as u64;
                            rem -= take_aligned as u64;
                        }
                    }
                    Ok(out)
                };
                let hdr = crate::database::format_v3::write_v3_parallel_from_sorted_ranges(
                    &fh,
                    k_u16,
                    req.canonical,
                    meta,
                    n_ranges,
                    factory,
                    req.threads,
                )?;
                drop(fh);
                hdr
            };
            atomic.commit()?;
            final_split_tree_hash = hdr.split_tree_hash;
            total_observations = hdr.total_observations;
        } else {
            let mut atomic = AtomicFileWriter::with_capacity(
                output_path,
                OverwritePolicy::AllowOverwrite,
                LARGE_BUFFER_CAPACITY,
            )?;
            let hdr = {
                let fh = atomic.duplicate_file_handle()?;
                let buf = BufWriter::with_capacity(4 * 1024 * 1024, fh);
                let mut vw = V3Writer::new(buf, k_u16, req.canonical, meta)?;
                stream_ordered_chunks(&worker_files, &chunks, k_le32, &mut rbuf, |key, count| {
                    vw.push(key, count)?;
                    Ok(())
                })?;
                let (mut out_buf, hdr, _m) = vw.finish()?;
                out_buf
                    .flush()
                    .map_err(|e| io_err("flush v3 writer failed", e))?;
                drop(out_buf);
                hdr
            };
            atomic.commit()?;
            final_split_tree_hash = hdr.split_tree_hash;
            total_observations = hdr.total_observations;
        }
    } else {
        let k_count = usize::try_from(emitted_distinct)
            .map_err(|_| ProcessingError::overflow("v2 kmer count exceeds usize"))?;
        let header = crate::cli::commands::count::rkdb_output_header(
            req.kmer_size,
            req.canonical,
            k_count,
            true,
        );
        if output_path.as_os_str() == "-" {
            let stdout = io::stdout();
            let mut bw = BufWriter::with_capacity(4 * 1024 * 1024, stdout.lock());
            total_observations = write_v2_stream(&mut bw, &header, &worker_files, &chunks, k_le32)?;
            bw.flush()
                .map_err(|e| io_err("flush v2 stdout failed", e))?;
        } else {
            let mut atomic = AtomicFileWriter::with_capacity(
                output_path,
                OverwritePolicy::AllowOverwrite,
                LARGE_BUFFER_CAPACITY,
            )?;
            {
                let fh = atomic.duplicate_file_handle()?;
                let mut bw = BufWriter::with_capacity(4 * 1024 * 1024, fh);
                total_observations =
                    write_v2_stream(&mut bw, &header, &worker_files, &chunks, k_le32)?;
                bw.flush()
                    .map_err(|e| io_err("flush v2 output failed", e))?;
            }
            atomic.commit()?;
        }
    }

    // Drop file handles before deleting spill/staging files (Windows-safe unlink semantics).
    let spill_bytes = pass1.spill_bytes;
    let estimated_peak_bytes = pass1.estimated_peak_bytes;
    #[cfg(target_os = "linux")]
    let estimated_peak_bytes = if spill_bytes > 0 {
        estimated_peak_bytes.max(rss_sampler.finish())
    } else {
        drop(rss_sampler);
        estimated_peak_bytes
    };
    drop(worker_files);
    drop(pass1);

    for entry in fs::read_dir(ws.path()).into_iter().flatten().flatten() {
        let p = entry.path();
        if p.is_file() {
            let _ = fs::remove_file(&p);
        } else if p.is_dir() {
            let _ = fs::remove_dir_all(&p);
        }
    }

    let leaf_count = all_leaves.len() as u64;
    let mut sizes: Vec<u64> = all_leaves.iter().map(|l| l.leaf_distinct).collect();
    sizes.sort_unstable();
    let total_distinct: u64 = sizes.iter().sum();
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

    let assemble_wall_s = assemble_t0.elapsed().as_secs_f64();
    Ok(ExternalMemoryReport {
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
        deep_cut_leaves,
        total_distinct,
        emitted_distinct,
        total_observations,
        threads_used: num_workers,
        split_tree_hash: final_split_tree_hash,
        pass1_wall_s,
        pass2_wall_s,
        assemble_wall_s,
        leaves: all_leaves,
    })
}

/// Execute strict-budget counting (`--memory` or `--engine bucket`) and write `.rkdb` v3 (or v2).
pub fn run_external_budget_count(
    req: &ExternalCountRequest<'_>,
    output_path: &Path,
) -> ProcessingResult<ExternalMemoryReport> {
    if req.kmer_size <= 32 {
        run_external_impl::<u64>(req, output_path)
    } else {
        run_external_impl::<u128>(req, output_path)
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

    #[test]
    fn median_split_d_cap_guard_keeps_leaves_bounded_and_ordered() {
        // Directly exercise guard fallback with small s_max and d_cap so depth cap is hit.
        let dir = tempfile::tempdir().unwrap();
        let seg_path = dir.path().join("seg.bin");
        let mut seg = WorkerSegSink::create(&seg_path, true).unwrap();
        let pairs: Vec<(u128, u64)> = (1u128..=1000)
            .map(|k| (k * 3, ((k % 5) + 1) as u64))
            .collect();
        let filter = CountFilter::new(None, None);
        let mut stats = Vec::new();
        let mut deep = 0u64;
        let mut emitted = 0u64;
        split_slice_ram(
            &pairs,
            1,
            4000,
            3,
            16,
            3,
            &filter,
            &mut seg,
            &mut stats,
            &mut deep,
            &mut emitted,
        )
        .unwrap();
        seg.flush_pending().unwrap();
        assert!(deep > 0, "guard must record deep_cut_leaves");
        for l in &stats {
            assert!(l.leaf_distinct <= 16);
        }
        assert_eq!(stats.iter().map(|l| l.leaf_distinct).sum::<u64>(), 1000);
        for w in stats.windows(2) {
            assert!(w[0].interval_hi < w[1].interval_lo);
        }
    }
}
