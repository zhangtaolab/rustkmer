//! Prefix-binned exact parallel count + streaming RKDB v3 writer.
//!
//! Plain 4-line FASTQ chunks are parsed in parallel and raw `u64` keys are appended into
//! `2^p_coarse` coarse prefix bins (`p_coarse <= prefix_bits_for_k(k)` so every v3 bucket lies
//! wholly inside one coarse bin). Worker bin buffers spill raw `u64` runs to positional scratch
//! files when a worker's live buffer budget is exceeded, bounding peak RSS independently of input
//! size without touching process thread count beyond `N` scoped engine workers.
//!
//! Counting is exact sort-then-run-length-count per coarse bin: each bin gathers its in-RAM key
//! slices and positional scratch extents, sorts `u64` keys in place with pdqsort, counts equal
//! keys with checked `u64` run lengths, applies the optional count filter, and encodes canonical
//! v3 blocks via `encode_v3_pairs_into_buffer`. Bounded waves write encoded bin bytes at disjoint
//! positional offsets (`pwrite`) with async writeback hints, then main writes `RKIX`, header and
//! Meta TLV via `write_v3_index_header_meta` and atomically commits. Output bytes are identical
//! to the sequential `V3Writer` / `CountEngine` dense v3 writer.
//!
//! Thread contract: for `threads > 1` exactly `N` scoped OS threads run the compute+write waves
//! while main joins them, keeping live OS thread count at `main + N rayon + N workers = 2N + 1`.
//! For `threads == 1` no OS threads are spawned (`main + 1 rayon = 2`).

use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Barrier, Mutex, OnceLock};

use crate::database::format_v3::{
    bucket_id_of, encode_v3_block_pairs, key_bytes_for_k, pos_write_all, prefix_bits_for_k,
    prepare_v3_write_meta, write_v3_index_header_meta, V3BucketEntry, V3Metadata,
    DEFAULT_BLOCK_KEYS,
};
use crate::error::{ProcessingError, ProcessingResult};
use crate::hash::filtering::CountFilter;
use crate::kmer::extract::for_each_window;

use super::engine::SequenceKind;
use super::pipeline::{
    compute_plain_chunk_ranges, open_plain_file, plain_parallel_candidate, PARALLEL_CHUNK_BYTES,
};

const P_COARSE_MAX: u8 = 8;
/// Live raw `u64` keys budgeted across all workers before spilling full bins to scratch.
const LIVE_KEY_BUDGET_TOTAL: usize = 96 * 1024 * 1024;
const MIN_WORKER_FLUSH_KEYS: usize = 2 * 1024 * 1024;
const BINNED_CHUNK_BYTES: u64 = PARALLEL_CHUNK_BYTES;

#[derive(Debug)]
pub struct BinnedV3Stats {
    /// Sum of all counts before count filtering (matches `EngineStats::total_kmers`).
    pub total_kmers: u64,
    /// Distinct key count before count filtering (matches `EngineStats::unique_kmers`).
    pub unique_kmers: u64,
    /// Distinct keys emitted after count filtering.
    pub kept_after: u64,
    /// Per-input-file skip warning batches in chunk order.
    pub skipped_batches: Vec<Vec<u64>>,
    pub skipped_windows: u64,
    pub pass1_wall_s: f64,
    pub sort_wall_s: f64,
    pub encode_write_wall_s: f64,
    pub pass1_rss_kib: u64,
}

/// `Fallback` signals the caller to run the standard `CountEngine` pipeline from scratch
/// (no output bytes have been committed). `Proc` is a hard failure returned to the user.
#[derive(Debug)]
pub enum BinnedAttemptError {
    Fallback,
    Proc(ProcessingError),
}

impl From<ProcessingError> for BinnedAttemptError {
    fn from(e: ProcessingError) -> Self {
        Self::Proc(e)
    }
}

#[derive(Clone, Copy, Debug)]
struct DiskSeg {
    offset: u64,
    count: u32,
}

struct WorkerPass1Out {
    bins: Mutex<Vec<Vec<u64>>>,
    extents: Vec<Vec<DiskSeg>>,
    spill_file: Option<File>,
    skipped: u64,
    warn_batches: Vec<(usize, Vec<u64>)>,
}

struct GroupOut {
    bytes: Vec<u8>,
    entries: Vec<V3BucketEntry>,
    rel_offsets: Vec<u32>,
    emitted_obs: u64,
}

struct WriterMetaOut {
    entries: Vec<V3BucketEntry>,
    rel_offsets: Vec<u32>,
    total_obs: u64,
}

struct BlockEncoder {
    k_u16: u16,
    p: u8,
    kb: u8,
    block: Vec<(u64, u64)>,
    bytes: Vec<u8>,
    entries: Vec<V3BucketEntry>,
    rel_offsets: Vec<u32>,
    cur_bid: Option<u32>,
    cur_group_start: u64,
    cur_block_count: u32,
    cur_rec_count: u64,
    cur_first_key: u128,
    obs_after: u64,
}

impl BlockEncoder {
    fn new(k_u16: u16, p: u8, kb: u8, mut bytes: Vec<u8>) -> Self {
        bytes.clear();
        Self {
            k_u16,
            p,
            kb,
            block: Vec::with_capacity(DEFAULT_BLOCK_KEYS as usize),
            bytes,
            entries: Vec::with_capacity(256),
            rel_offsets: Vec::with_capacity(4096),
            cur_bid: None,
            cur_group_start: 0,
            cur_block_count: 0,
            cur_rec_count: 0,
            cur_first_key: 0,
            obs_after: 0,
        }
    }

    #[inline]
    fn flush_block(&mut self) -> ProcessingResult<()> {
        if self.block.is_empty() {
            return Ok(());
        }
        let rel = u32::try_from(self.bytes.len() as u64 - self.cur_group_start).map_err(|_| {
            ProcessingError::overflow("binned bucket block relative offset exceeds u32")
        })?;
        self.rel_offsets.push(rel);
        encode_v3_block_pairs(&self.block, self.kb, &mut self.bytes)?;
        self.cur_block_count = self
            .cur_block_count
            .checked_add(1)
            .ok_or_else(|| ProcessingError::overflow("bucket block_count overflow"))?;
        self.cur_rec_count = self
            .cur_rec_count
            .checked_add(self.block.len() as u64)
            .ok_or_else(|| ProcessingError::overflow("bucket record_count overflow"))?;
        self.block.clear();
        Ok(())
    }

    fn close_bucket(&mut self) {
        if let Some(bid) = self.cur_bid.take() {
            self.entries.push(V3BucketEntry {
                bucket_id: bid,
                block_count: self.cur_block_count,
                record_count: self.cur_rec_count,
                data_offset: self.cur_group_start,
                byte_len: self.bytes.len() as u64 - self.cur_group_start,
                first_key: self.cur_first_key,
            });
        }
    }

    #[inline]
    fn push_unique(&mut self, key: u64, cnt: u64) -> ProcessingResult<()> {
        let bid = bucket_id_of(u128::from(key), self.k_u16, self.p);
        if self.cur_bid != Some(bid) {
            if self.cur_bid.is_some() {
                self.flush_block()?;
                self.close_bucket();
            }
            self.cur_bid = Some(bid);
            self.cur_group_start = self.bytes.len() as u64;
            self.cur_block_count = 0;
            self.cur_rec_count = 0;
            self.cur_first_key = u128::from(key);
        }
        self.obs_after = self
            .obs_after
            .checked_add(cnt)
            .ok_or_else(|| ProcessingError::overflow("v3 total_observations overflow"))?;
        self.block.push((key, cnt));
        if self.block.len() == DEFAULT_BLOCK_KEYS as usize {
            self.flush_block()?;
        }
        Ok(())
    }

    fn finish(mut self) -> ProcessingResult<GroupOut> {
        self.flush_block()?;
        self.close_bucket();
        Ok(GroupOut {
            bytes: self.bytes,
            entries: self.entries,
            rel_offsets: self.rel_offsets,
            emitted_obs: self.obs_after,
        })
    }
}

struct SharedBinned<'a> {
    files: &'a [File],
    ranges: &'a [(usize, u64, u64)],
    k: usize,
    k_u16: u16,
    p: u8,
    kb: u8,
    canonical: bool,
    shift_coarse: u32,
    g_coarse: usize,
    local_flush_keys: usize,
    filter: CountFilter,
    out_file: &'a File,
    prepared_meta: OnceLock<(V3Metadata, u64)>,

    next_chunk: AtomicUsize,
    pass1_out: Vec<OnceLock<WorkerPass1Out>>,
    pass1_error: Mutex<Option<BinnedAttemptError>>,

    next_bin: AtomicUsize,
    next_write_g: AtomicUsize,
    max_lookahead_bins: usize,
    group_slots: Vec<Mutex<Option<GroupOut>>>,
    writer_meta: OnceLock<WriterMetaOut>,
    out_buf_pool: Mutex<Vec<Vec<u8>>>,
    pass2_error: Mutex<Option<ProcessingError>>,
    prefilter_obs: AtomicU64,
    prefilter_distinct: AtomicU64,
    pass2_sort_ns: AtomicU64,
    pass1_ns: AtomicU64,
    pass1_rss_kib: AtomicU64,
    barrier: Barrier,
}

fn set_once_err<T>(slot: &Mutex<Option<T>>, val: T) {
    if let Ok(mut guard) = slot.lock() {
        if guard.is_none() {
            *guard = Some(val);
        }
    }
}

fn has_err(slot: &Mutex<Option<impl Sized>>) -> bool {
    slot.lock().map(|g| g.is_some()).unwrap_or(true)
}

#[derive(Default)]
struct WarnAcc {
    records: usize,
    skips: u64,
    batches: Vec<u64>,
}

impl WarnAcc {
    #[inline]
    fn record(&mut self, skipped: u64, per_batch: usize) {
        self.skips = self.skips.saturating_add(skipped);
        self.records += 1;
        if self.records >= per_batch.max(1) {
            self.close();
        }
    }

    #[inline]
    fn close(&mut self) {
        if self.records > 0 && self.skips > 0 {
            self.batches.push(self.skips);
        }
        self.records = 0;
        self.skips = 0;
    }

    fn finish(mut self) -> Vec<u64> {
        self.close();
        self.batches
    }
}

#[inline]
fn slice_next_line<'a>(buf: &'a [u8], pos: &mut usize) -> Option<&'a [u8]> {
    if *pos >= buf.len() {
        return None;
    }
    let start = *pos;
    let rest = &buf[start..];
    let line_end = match rest.iter().position(|&b| b == b'\n') {
        Some(rel) => start + rel,
        None => buf.len(),
    };
    *pos = if line_end < buf.len() {
        line_end + 1
    } else {
        line_end
    };
    let mut line = &buf[start..line_end];
    if line.last() == Some(&b'\r') {
        line = &line[..line.len() - 1];
    }
    Some(line)
}

#[inline]
fn is_printable_ascii_slice(s: &[u8]) -> bool {
    s.iter().all(|&b| (0x21..=0x7e).contains(&b))
}

fn read_at_exact(file: &File, mut buf: &mut [u8], mut offset: u64) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        while !buf.is_empty() {
            let n = file.read_at(buf, offset)?;
            if n == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "short positional read",
                ));
            }
            buf = &mut buf[n..];
            offset += n as u64;
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        while !buf.is_empty() {
            let n = file.seek_read(buf, offset)?;
            if n == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "short positional read",
                ));
            }
            buf = &mut buf[n..];
            offset += n as u64;
        }
        Ok(())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (file, &mut buf, offset);
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "positional read unsupported on this target",
        ))
    }
}

fn write_all_at_pos(file: &File, mut data: &[u8], mut offset: u64) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        while !data.is_empty() {
            let n = file.write_at(data, offset)?;
            if n == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WriteZero,
                    "positional write returned zero bytes",
                ));
            }
            data = &data[n..];
            offset += n as u64;
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        while !data.is_empty() {
            let n = file.seek_write(data, offset)?;
            if n == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WriteZero,
                    "positional write returned zero bytes",
                ));
            }
            data = &data[n..];
            offset += n as u64;
        }
        Ok(())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (file, &mut data, offset);
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "positional write unsupported on this target",
        ))
    }
}

#[inline]
fn u64s_as_bytes(v: &[u64]) -> &[u8] {
    // SAFETY: u64 has no invalid bit patterns and alignment 8; the byte view has identical size
    // and lifetime and is only written to/read from our own scratch file on this machine.
    unsafe { std::slice::from_raw_parts(v.as_ptr() as *const u8, std::mem::size_of_val(v)) }
}

fn u64s_as_mut_bytes(v: &mut [u64]) -> &mut [u8] {
    // SAFETY: same layout guarantee as `u64s_as_bytes`; caller initializes every byte via
    // `read_at_exact` before treating the elements as valid u64 values (every bit pattern is a
    // valid u64, and `read_at_exact` fills the entire slice or returns Err).
    unsafe { std::slice::from_raw_parts_mut(v.as_mut_ptr() as *mut u8, std::mem::size_of_val(v)) }
}

fn kick_async_writeback(file: &File, offset: u64, len: u64) {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::io::AsRawFd;
        const PAGE: u64 = 4096;
        let aligned_off = offset & !(PAGE - 1);
        let end = (offset + len + PAGE - 1) & !(PAGE - 1);
        let aligned_len = end.saturating_sub(aligned_off);
        if aligned_len > 0 {
            // SAFETY: valid fd owned by `file`; non-blocking best-effort writeback hint only.
            unsafe {
                libc::sync_file_range(
                    file.as_raw_fd(),
                    aligned_off as libc::off_t,
                    aligned_len as libc::off_t,
                    libc::SYNC_FILE_RANGE_WRITE,
                );
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (file, offset, len);
    }
}

fn flush_worker_bins(
    worker: usize,
    ws_dir: &Path,
    bins: &mut [Vec<u64>],
    extents: &mut [Vec<DiskSeg>],
    spill_file: &mut Option<File>,
    spill_off: &mut u64,
) -> Result<(), ProcessingError> {
    if !bins.iter().any(|v| !v.is_empty()) {
        return Ok(());
    }
    if spill_file.is_none() {
        let path = ws_dir.join(format!("binned_w{worker}.bin"));
        let f = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)
            .map_err(|e| {
                ProcessingError::with_context("Failed to create binned scratch file", e)
            })?;
        #[cfg(unix)]
        {
            // Unlink immediately on Unix: inode is reclaimed by the kernel when the last handle
            // closes, even on abnormal process exit. Pass 2 reads via the open handle.
            let _ = fs::remove_file(&path);
        }
        *spill_file = Some(f);
    }
    let f = spill_file
        .as_ref()
        .ok_or_else(|| ProcessingError::new("binned spill file missing after open"))?;
    for (g, bin) in bins.iter_mut().enumerate() {
        if bin.is_empty() {
            continue;
        }
        let bytes = u64s_as_bytes(bin);
        write_all_at_pos(f, bytes, *spill_off)
            .map_err(|e| ProcessingError::with_context("Failed to write binned scratch run", e))?;
        let cnt = u32::try_from(bin.len())
            .map_err(|_| ProcessingError::overflow("binned scratch segment count exceeds u32"))?;
        extents[g].push(DiskSeg {
            offset: *spill_off,
            count: cnt,
        });
        *spill_off = spill_off.saturating_add(bytes.len() as u64);
        let reuse_cap = bin.len().clamp(4096, 131_072);
        *bin = Vec::with_capacity(reuse_cap);
    }
    Ok(())
}

fn run_pass1_worker(worker: usize, ws_dir: &Path, ctx: &SharedBinned<'_>) {
    let mut bins: Vec<Vec<u64>> = (0..ctx.g_coarse)
        .map(|_| Vec::with_capacity((ctx.local_flush_keys / ctx.g_coarse).clamp(2048, 131_072)))
        .collect();
    let mut extents: Vec<Vec<DiskSeg>> = (0..ctx.g_coarse).map(|_| Vec::new()).collect();
    let mut spill_file: Option<File> = None;
    let mut spill_off = 0u64;
    let mut local_live_keys = 0usize;
    let mut io_buf: Vec<u8> = Vec::new();
    let mut skipped_total = 0u64;
    let mut all_warns: Vec<(usize, Vec<u64>)> = Vec::new();
    let per_warn = super::engine::DEFAULT_RECORDS_PER_WARNING_BATCH;

    loop {
        if has_err(&ctx.pass1_error) {
            break;
        }
        let idx = ctx.next_chunk.fetch_add(1, Ordering::Relaxed);
        if idx >= ctx.ranges.len() {
            break;
        }
        let (fi, start, end) = ctx.ranges[idx];
        let len = (end - start) as usize;
        io_buf.resize(len, 0);
        if let Err(e) = read_at_exact(&ctx.files[fi], &mut io_buf, start) {
            set_once_err(
                &ctx.pass1_error,
                BinnedAttemptError::Proc(ProcessingError::with_context(
                    "Failed to pread plain FASTQ chunk",
                    e,
                )),
            );
            break;
        }
        // Per-chunk 4096-record skip warning batches (matches S1 chunk reset behavior).
        let mut chunk_warn = WarnAcc::default();
        let mut pos = 0usize;
        let mut chunk_skipped = 0u64;
        let mut chunk_emitted = 0u64;
        let mut parse_failed = false;

        while pos < io_buf.len() {
            let Some(h) = slice_next_line(&io_buf, &mut pos) else {
                parse_failed = true;
                break;
            };
            let Some(seq) = slice_next_line(&io_buf, &mut pos) else {
                parse_failed = true;
                break;
            };
            let Some(plus) = slice_next_line(&io_buf, &mut pos) else {
                parse_failed = true;
                break;
            };
            let Some(qual) = slice_next_line(&io_buf, &mut pos) else {
                parse_failed = true;
                break;
            };
            if h.first() != Some(&b'@')
                || !h.is_ascii()
                || plus.first() != Some(&b'+')
                || seq.is_empty()
                || seq.len() != qual.len()
                || !is_printable_ascii_slice(seq)
                || !is_printable_ascii_slice(qual)
            {
                parse_failed = true;
                break;
            }
            match for_each_window(seq, ctx.k, ctx.canonical, |value| {
                let val = value as u64;
                let g = (val >> ctx.shift_coarse) as usize;
                bins[g].push(val);
                Ok::<(), ProcessingError>(())
            }) {
                Ok(summary) => {
                    chunk_emitted = chunk_emitted.saturating_add(summary.emitted);
                    chunk_skipped = chunk_skipped.saturating_add(summary.skipped);
                    chunk_warn.record(summary.skipped, per_warn);
                }
                Err(_) => {
                    parse_failed = true;
                    break;
                }
            }
        }

        if parse_failed {
            set_once_err(&ctx.pass1_error, BinnedAttemptError::Fallback);
            break;
        }

        skipped_total = skipped_total.saturating_add(chunk_skipped);
        let finished = chunk_warn.finish();
        if !finished.is_empty() {
            all_warns.push((idx, finished));
        }
        local_live_keys += chunk_emitted as usize;

        if local_live_keys >= ctx.local_flush_keys {
            if let Err(e) = flush_worker_bins(
                worker,
                ws_dir,
                &mut bins,
                &mut extents,
                &mut spill_file,
                &mut spill_off,
            ) {
                set_once_err(&ctx.pass1_error, BinnedAttemptError::Proc(e));
                break;
            }
            local_live_keys = 0;
        }
    }

    ctx.pass1_out[worker]
        .set(WorkerPass1Out {
            bins: Mutex::new(bins),
            extents,
            spill_file,
            skipped: skipped_total,
            warn_batches: all_warns,
        })
        .ok();
}

fn process_one_bin(
    g: usize,
    ctx: &SharedBinned<'_>,
    gather: &mut Vec<u64>,
) -> Result<(GroupOut, u64, u64), ProcessingError> {
    let mut ram_keys = 0usize;
    let mut disk_keys = 0usize;
    for out_cell in &ctx.pass1_out {
        let out = out_cell
            .get()
            .ok_or_else(|| ProcessingError::new("binned pass 1 output missing"))?;
        {
            let bins = out
                .bins
                .lock()
                .map_err(|_| ProcessingError::new("binned bins mutex poisoned"))?;
            ram_keys += bins[g].len();
        }
        for seg in &out.extents[g] {
            disk_keys += seg.count as usize;
        }
    }
    gather.clear();
    let total = ram_keys
        .checked_add(disk_keys)
        .ok_or_else(|| ProcessingError::overflow("binned gather key count overflow"))?;
    gather.reserve(total);
    for out_cell in &ctx.pass1_out {
        let out = out_cell
            .get()
            .ok_or_else(|| ProcessingError::new("binned pass 1 output missing"))?;
        {
            let mut bins = out
                .bins
                .lock()
                .map_err(|_| ProcessingError::new("binned bins mutex poisoned"))?;
            let taken = std::mem::take(&mut bins[g]);
            gather.extend_from_slice(&taken);
            drop(taken);
        }
    }
    let old_len = gather.len();
    let new_len = old_len
        .checked_add(disk_keys)
        .ok_or_else(|| ProcessingError::overflow("binned gather length overflow"))?;
    gather.resize(new_len, 0);
    let mut cursor = ram_keys;
    for out_cell in &ctx.pass1_out {
        let out = out_cell
            .get()
            .ok_or_else(|| ProcessingError::new("binned pass 1 output missing"))?;
        if let Some(f) = out.spill_file.as_ref() {
            for seg in &out.extents[g] {
                let cnt = seg.count as usize;
                let bytes = u64s_as_mut_bytes(&mut gather[cursor..cursor + cnt]);
                read_at_exact(f, bytes, seg.offset).map_err(|e| {
                    ProcessingError::with_context("Failed to pread binned scratch extent", e)
                })?;
                cursor += cnt;
            }
        }
    }
    let t_sort0 = std::time::Instant::now();
    gather.sort_unstable();
    let sort_ns = t_sort0.elapsed().as_nanos() as u64;
    ctx.pass2_sort_ns.fetch_add(sort_ns, Ordering::Relaxed);

    let mut bytes = ctx
        .out_buf_pool
        .lock()
        .ok()
        .and_then(|mut p| p.pop())
        .unwrap_or_default();
    bytes.reserve((total.saturating_mul(4)).min(32 * 1024 * 1024));
    let mut enc = BlockEncoder::new(ctx.k_u16, ctx.p, ctx.kb, bytes);
    let n = gather.len();
    let mut i = 0usize;
    let mut obs_before = 0u64;
    let mut distinct_before = 0u64;
    while i < n {
        let key = gather[i];
        let mut j = i + 1;
        while j < n && gather[j] == key {
            j += 1;
        }
        let cnt = (j - i) as u64;
        obs_before = obs_before.checked_add(cnt).ok_or_else(|| {
            ProcessingError::overflow("Total k-mer count overflow during binned reduction")
        })?;
        distinct_before = distinct_before.checked_add(1).ok_or_else(|| {
            ProcessingError::overflow("Unique k-mer count overflow during binned reduction")
        })?;
        if ctx.filter.passes(cnt) {
            enc.push_unique(key, cnt)?;
        }
        i = j;
    }
    let go = enc.finish()?;
    Ok((go, obs_before, distinct_before))
}

fn write_group_to_output(
    ctx: &SharedBinned<'_>,
    grp: &mut GroupOut,
    cursor: &mut u64,
) -> Result<(), ProcessingError> {
    let byte_len = grp.bytes.len() as u64;
    for e in &mut grp.entries {
        e.data_offset += *cursor;
    }
    pos_write_all(ctx.out_file, &grp.bytes, *cursor)?;
    kick_async_writeback(ctx.out_file, *cursor, byte_len);
    *cursor = cursor.saturating_add(byte_len);
    Ok(())
}

fn write_group_into_meta(
    ctx: &SharedBinned<'_>,
    mut grp: GroupOut,
    cursor: &mut u64,
    all_entries: &mut Vec<V3BucketEntry>,
    all_rel_offsets: &mut Vec<u32>,
    total_obs: &mut u64,
) -> Result<(), ProcessingError> {
    write_group_to_output(ctx, &mut grp, cursor)?;
    *total_obs = total_obs
        .checked_add(grp.emitted_obs)
        .ok_or_else(|| ProcessingError::overflow("v3 total_observations u64 overflow"))?;
    all_entries.append(&mut grp.entries);
    all_rel_offsets.append(&mut grp.rel_offsets);
    if let Ok(mut pool) = ctx.out_buf_pool.lock() {
        if pool.len() < ctx.pass1_out.len().max(4) {
            pool.push(grp.bytes);
        }
    }
    Ok(())
}

fn run_binned_worker(worker: usize, ws_dir: &Path, ctx: &SharedBinned<'_>) {
    let nworkers = ctx.pass1_out.len().max(1);
    let t_p1 = std::time::Instant::now();
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run_pass1_worker(worker, ws_dir, ctx);
    }))
    .is_err()
    {
        set_once_err(&ctx.pass1_error, BinnedAttemptError::Fallback);
    }
    ctx.barrier.wait();
    if worker == 0 {
        ctx.pass1_ns
            .store(t_p1.elapsed().as_nanos() as u64, Ordering::Relaxed);
        ctx.pass1_rss_kib
            .store(super::pipeline::current_rss_kib(), Ordering::Relaxed);
    }

    let aborted = || has_err(&ctx.pass1_error) || has_err(&ctx.pass2_error);

    if nworkers == 1 {
        if !aborted() {
            while ctx.prepared_meta.get().is_none() && !aborted() {
                std::thread::yield_now();
            }
            let data_offset = ctx.prepared_meta.get().map(|(_, o)| *o).unwrap_or(0);
            let mut gather: Vec<u64> = Vec::new();
            let mut cursor = data_offset;
            let mut all_entries = Vec::new();
            let mut all_rel_offsets = Vec::new();
            let mut total_obs = 0u64;
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                for g in 0..ctx.g_coarse {
                    if aborted() {
                        break;
                    }
                    match process_one_bin(g, ctx, &mut gather) {
                        Ok((go, obs_before, distinct_before)) => {
                            ctx.prefilter_obs.fetch_add(obs_before, Ordering::Relaxed);
                            ctx.prefilter_distinct
                                .fetch_add(distinct_before, Ordering::Relaxed);
                            if let Err(e) = write_group_into_meta(
                                ctx,
                                go,
                                &mut cursor,
                                &mut all_entries,
                                &mut all_rel_offsets,
                                &mut total_obs,
                            ) {
                                set_once_err(&ctx.pass2_error, e);
                                break;
                            }
                        }
                        Err(e) => {
                            set_once_err(&ctx.pass2_error, e);
                            break;
                        }
                    }
                }
            }));
            if r.is_err() {
                set_once_err(
                    &ctx.pass2_error,
                    ProcessingError::new("binned sequential worker panicked"),
                );
            }
            if !aborted() {
                let _ = ctx.writer_meta.set(WriterMetaOut {
                    entries: all_entries,
                    rel_offsets: all_rel_offsets,
                    total_obs,
                });
            }
        }
        ctx.barrier.wait();
        return;
    }

    // Parallel Pass 2: worker 0 is the single sequential stream writer; workers 1..N compute bins.
    if worker == 0 {
        let wres = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            while ctx.prepared_meta.get().is_none() && !aborted() {
                std::thread::yield_now();
            }
            let mut cursor = ctx.prepared_meta.get().map(|(_, o)| *o).unwrap_or(0);
            let mut all_entries: Vec<V3BucketEntry> = Vec::new();
            let mut all_rel_offsets: Vec<u32> = Vec::new();
            let mut total_obs = 0u64;
            for g in 0..ctx.g_coarse {
                if aborted() {
                    break;
                }
                let grp_opt = loop {
                    if aborted() {
                        break None;
                    }
                    match ctx.group_slots[g].lock() {
                        Ok(mut slot) => {
                            if let Some(go) = slot.take() {
                                break Some(go);
                            }
                        }
                        Err(_) => {
                            set_once_err(
                                &ctx.pass2_error,
                                ProcessingError::new("binned group slot mutex poisoned"),
                            );
                            break None;
                        }
                    }
                    std::thread::yield_now();
                };
                let Some(go) = grp_opt else { break };
                if let Err(e) = write_group_into_meta(
                    ctx,
                    go,
                    &mut cursor,
                    &mut all_entries,
                    &mut all_rel_offsets,
                    &mut total_obs,
                ) {
                    set_once_err(&ctx.pass2_error, e);
                    break;
                }
                ctx.next_write_g.store(g + 1, Ordering::Release);
            }
            ctx.next_write_g.store(ctx.g_coarse, Ordering::Release);
            WriterMetaOut {
                entries: all_entries,
                rel_offsets: all_rel_offsets,
                total_obs,
            }
        }));
        match wres {
            Ok(wmeta) => {
                if !aborted() {
                    let _ = ctx.writer_meta.set(wmeta);
                }
            }
            Err(_) => set_once_err(
                &ctx.pass2_error,
                ProcessingError::new("binned sequential writer panicked"),
            ),
        }
    } else {
        let mut gather: Vec<u64> = Vec::new();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            loop {
                if aborted() {
                    break;
                }
                // Bounded lookahead throttles unwritten bins (and their byte buffers) in RAM.
                let cur_next = ctx.next_bin.load(Ordering::Relaxed);
                let written = ctx.next_write_g.load(Ordering::Acquire);
                if cur_next.saturating_sub(written) >= ctx.max_lookahead_bins {
                    std::thread::yield_now();
                    continue;
                }
                let g = ctx.next_bin.fetch_add(1, Ordering::Relaxed);
                if g >= ctx.g_coarse {
                    break;
                }
                match process_one_bin(g, ctx, &mut gather) {
                    Ok((go, obs_before, distinct_before)) => {
                        ctx.prefilter_obs.fetch_add(obs_before, Ordering::Relaxed);
                        ctx.prefilter_distinct
                            .fetch_add(distinct_before, Ordering::Relaxed);
                        match ctx.group_slots[g].lock() {
                            Ok(mut slot) => {
                                *slot = Some(go);
                            }
                            Err(_) => {
                                set_once_err(
                                    &ctx.pass2_error,
                                    ProcessingError::new("binned group slot mutex poisoned"),
                                );
                                break;
                            }
                        }
                    }
                    Err(e) => {
                        set_once_err(&ctx.pass2_error, e);
                        break;
                    }
                }
            }
        }));
        if r.is_err() {
            set_once_err(
                &ctx.pass2_error,
                ProcessingError::new("binned compute worker panicked"),
            );
        }
    }
    ctx.barrier.wait();
}

/// Attempt the plain FASTQ prefix-binned exact v3 count into an already-created atomic writer's
/// duplicated staging file handle. Caller commits `writer` only on `Ok`. `meta_rx` supplies the
/// fully-populated `V3Metadata` (including input digests) and is awaited on main while worker
/// threads run Pass 1 so digest hashing overlaps extraction.
pub fn try_binned_v3_into_file(
    output_file: &File,
    k: usize,
    canonical: bool,
    threads: usize,
    input_paths: &[PathBuf],
    filter: &Option<CountFilter>,
    meta_rx: std::sync::mpsc::Receiver<ProcessingResult<V3Metadata>>,
) -> Result<BinnedV3Stats, BinnedAttemptError> {
    if k == 0 || k > 32 || input_paths.is_empty() {
        return Err(BinnedAttemptError::Fallback);
    }
    let mut files: Vec<File> = Vec::with_capacity(input_paths.len());
    let mut ranges: Vec<(usize, u64, u64)> = Vec::new();
    for (fi, path) in input_paths.iter().enumerate() {
        let Some(file_len) = plain_parallel_candidate(path) else {
            return Err(BinnedAttemptError::Fallback);
        };
        let file = open_plain_file(path)?;
        let Some(r) =
            compute_plain_chunk_ranges(&file, file_len, SequenceKind::Fastq, BINNED_CHUNK_BYTES)
        else {
            return Err(BinnedAttemptError::Fallback);
        };
        for (s, e) in r {
            ranges.push((fi, s, e));
        }
        files.push(file);
    }
    if ranges.is_empty() {
        return Err(BinnedAttemptError::Fallback);
    }

    let k_u16 = k as u16;
    let p = prefix_bits_for_k(k_u16)?;
    let p_coarse = p.min(P_COARSE_MAX);
    let g_coarse = 1usize << usize::from(p_coarse);
    let shift_coarse = (2 * k) as u32 - u32::from(p_coarse);
    let nworkers = threads.max(1);
    let local_flush_keys = (LIVE_KEY_BUDGET_TOTAL / nworkers).max(MIN_WORKER_FLUSH_KEYS);
    let kb = key_bytes_for_k(k_u16)?;
    let max_lookahead_bins = (2 * nworkers).max(8);

    let ws_dir = tempfile::Builder::new()
        .prefix(".rk-binned-")
        .tempdir()
        .map_err(|e| ProcessingError::with_context("Failed to create binned scratch dir", e))?;

    {
        let ctx = SharedBinned {
            files: &files,
            ranges: &ranges,
            k,
            k_u16,
            p,
            kb,
            canonical,
            shift_coarse,
            g_coarse,
            local_flush_keys,
            filter: filter.clone().unwrap_or_default(),
            out_file: output_file,
            prepared_meta: OnceLock::new(),
            next_chunk: AtomicUsize::new(0),
            pass1_out: (0..nworkers).map(|_| OnceLock::new()).collect(),
            pass1_error: Mutex::new(None),
            next_bin: AtomicUsize::new(0),
            next_write_g: AtomicUsize::new(0),
            max_lookahead_bins,
            group_slots: (0..g_coarse).map(|_| Mutex::new(None)).collect(),
            writer_meta: OnceLock::new(),
            out_buf_pool: Mutex::new(Vec::new()),
            pass2_error: Mutex::new(None),
            prefilter_obs: AtomicU64::new(0),
            prefilter_distinct: AtomicU64::new(0),
            pass2_sort_ns: AtomicU64::new(0),
            pass1_ns: AtomicU64::new(0),
            pass1_rss_kib: AtomicU64::new(0),
            barrier: Barrier::new(nworkers),
        };

        let total_t0 = std::time::Instant::now();
        if nworkers == 1 {
            let meta = meta_rx
                .recv()
                .map_err(|_| ProcessingError::new("v3 metadata digest task dropped sender"))??;
            let (base_meta, prefix_bytes, local_data_offset) =
                prepare_v3_write_meta(k_u16, canonical, meta)?;
            pos_write_all(output_file, &prefix_bytes, 0)?;
            ctx.prepared_meta
                .set((base_meta, local_data_offset))
                .map_err(|_| ProcessingError::new("prepared meta set twice"))?;
            run_binned_worker(0, ws_dir.path(), &ctx);
        } else {
            // Spawn exactly N scoped OS threads for all compute barriers so live OS threads
            // during counting/waves are main + N scoped + N rayon = 2N + 1. Main prepares the
            // header/meta once digests arrive and joins the workers.
            std::thread::scope(|s| {
                let mut handles = Vec::with_capacity(nworkers);
                for w in 0..nworkers {
                    let ctx_ref = &ctx;
                    let ws_path = ws_dir.path();
                    handles.push(s.spawn(move || {
                        run_binned_worker(w, ws_path, ctx_ref);
                    }));
                }
                let meta_prep = meta_rx
                    .recv()
                    .map_err(|_| ProcessingError::new("v3 metadata digest task dropped sender"))
                    .and_then(|m| m)
                    .and_then(|m2| prepare_v3_write_meta(k_u16, canonical, m2))
                    .and_then(|(bm, pb, ldo)| {
                        pos_write_all(output_file, &pb, 0).map(|_| (bm, ldo))
                    });
                match meta_prep {
                    Ok((base_meta, local_data_offset)) => {
                        let _ = ctx.prepared_meta.set((base_meta, local_data_offset));
                    }
                    Err(e) => {
                        set_once_err(&ctx.pass1_error, BinnedAttemptError::Proc(e));
                    }
                }
                for h in handles {
                    let _ = h.join();
                }
            });
        }

        match ctx.pass2_error.lock() {
            Ok(mut g) => {
                if let Some(e) = g.take() {
                    return Err(BinnedAttemptError::Proc(e));
                }
            }
            Err(_) => {
                return Err(BinnedAttemptError::Proc(ProcessingError::new(
                    "binned pass2 error mutex poisoned",
                )));
            }
        }
        match ctx.pass1_error.lock() {
            Ok(mut g) => {
                if let Some(pe) = g.take() {
                    return Err(match pe {
                        BinnedAttemptError::Fallback => BinnedAttemptError::Fallback,
                        BinnedAttemptError::Proc(e) => BinnedAttemptError::Proc(e),
                    });
                }
            }
            Err(_) => {
                return Err(BinnedAttemptError::Proc(ProcessingError::new(
                    "binned pass1 error mutex poisoned",
                )));
            }
        }
        // Check pass1 outputs exist (if a worker failed before setting its OnceLock, fall back).
        if ctx.pass1_out.iter().any(|c| c.get().is_none()) {
            return Err(BinnedAttemptError::Fallback);
        }

        let pass1_wall_s = ctx.pass1_ns.load(Ordering::Relaxed) as f64 / 1e9_f64;
        let sort_wall_s = ctx.pass2_sort_ns.load(Ordering::Relaxed) as f64 / 1e9;
        let total_kmers = ctx.prefilter_obs.load(Ordering::Relaxed);
        let unique_kmers = ctx.prefilter_distinct.load(Ordering::Relaxed);

        let Some(wmeta) = ctx.writer_meta.get() else {
            return Err(BinnedAttemptError::Fallback);
        };
        let total_observations = wmeta.total_obs;

        let mut skipped_total = 0u64;
        let mut skipped_per_file = vec![Vec::new(); input_paths.len()];
        let mut per_chunk_batches: Vec<(usize, usize, Vec<u64>)> = Vec::new();
        for out_cell in &ctx.pass1_out {
            if let Some(out) = out_cell.get() {
                skipped_total = skipped_total.saturating_add(out.skipped);
                for (chunk_idx, warns) in &out.warn_batches {
                    let fi = ranges.get(*chunk_idx).map(|r| r.0).unwrap_or(0);
                    per_chunk_batches.push((fi, *chunk_idx, warns.clone()));
                }
            }
        }
        per_chunk_batches.sort_by_key(|&(fi, ci, _)| (fi, ci));
        for (fi, _ci, warns) in per_chunk_batches {
            if let Some(dst) = skipped_per_file.get_mut(fi) {
                dst.extend(warns);
            }
        }

        let (base_meta, local_data_offset) = ctx
            .prepared_meta
            .get()
            .ok_or_else(|| {
                BinnedAttemptError::Proc(ProcessingError::new("prepared v3 meta missing"))
            })?
            .clone();
        let hdr = write_v3_index_header_meta(
            output_file,
            base_meta,
            local_data_offset,
            &wmeta.entries,
            &wmeta.rel_offsets,
            total_observations,
        )?;
        let total_wall_s = total_t0.elapsed().as_secs_f64();
        Ok(BinnedV3Stats {
            total_kmers,
            unique_kmers,
            kept_after: hdr.total_distinct,
            skipped_batches: skipped_per_file,
            skipped_windows: skipped_total,
            pass1_wall_s,
            sort_wall_s,
            encode_write_wall_s: (total_wall_s - pass1_wall_s).max(0.0),
            pass1_rss_kib: ctx.pass1_rss_kib.load(Ordering::Relaxed),
        })
    }
}
