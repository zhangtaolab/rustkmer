//! Phase 19 parallel byte-chunk source, record-boundary alignment, and S1/S2 parallel pipelines.
//!
//! - Uncompressed plain FASTA / single-line 4-line FASTQ files are split into `8 MiB` byte
//!   ranges aligned to **provably complete record boundaries** via concurrent positional
//!   `read_at`/`seek_read` probes (no `mmap`, no `unsafe`, no full-file pre-scan).
//! - Each chunk is parsed by the P16 [`SequenceStream`] (same ASCII / quality / record rules)
//!   and encoded by runtime-dispatched [`SimdKmerEncoder`] (`k <= 32`) or the `u128` window
//!   extractor (`33..=64`).
//! - **S1**: multiple parser threads + partition-tagged buffered batches handed to single-writer
//!   partition workers (bounded in-flight key budget for backpressure, recycled batch Vecs).
//! - **S2**: workers pull atomic chunk indices -> local `hashbrown` pre-aggregation -> periodic
//!   partition delta merges (`CountBatch::DenseAdd`/`WideAdd`) with no shared CAS on tables.
//! - Boundary alignment fails (`Ok(None)`) **before** any batch is sent when a file has
//!   multiline FASTQ records or oversized single records; caller then uses the sequential
//!   `SequenceStream` producer on persistent workers so exactness is unconditional.

use std::fs::File;
use std::io::{BufReader, Cursor};
use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc::Sender, Arc};
use std::time::Duration;

use crate::error::{ProcessingError, ProcessingResult};
use crate::io::fastq::CompressionType;
use crate::io::sequence_stream::{SequenceFormat, SequenceRecord, SequenceStream};
use crate::kmer::encoding::MAX_KMER_SIZE_IN_U64;
use crate::kmer::extract::for_each_window;
use crate::kmer::simd_encode::SimdKmerEncoder;

use super::batch::CountBatch;
use super::engine::SequenceKind;
use super::partition::{partition_of, PartitionLayout};

/// Parallel chunk byte target (`8 MiB`, per §3.2-A-3 spec `8–16 MiB`).
pub const PARALLEL_CHUNK_BYTES: u64 = 8 * 1024 * 1024;
/// S2 pull-chunk size: smaller 2 MiB record-aligned chunks keep all S2 workers pulling work
/// concurrently and bound per-chunk local working set to L2-resident key counts.
pub const S2_PULL_CHUNK_BYTES: u64 = 2 * 1024 * 1024;
/// Minimum uncompressed file size to consider parallel chunk execution.
pub const MIN_PARALLEL_FILE_BYTES: u64 = 4 * 1024 * 1024;
/// Max in-flight encoded keys buffered in worker queues before parsers pause (`256 MiB` at u64).
pub const MAX_IN_FLIGHT_KEYS: usize = 6 * 1024 * 1024;
/// S2 local pre-aggregation capacity before flushing to owning workers (~2 MiB hashbrown per worker
/// at 65K entries — sized to stay L2-resident; also flushed at every pull-chunk boundary).
pub const S2_LOCAL_AGG_CAP: usize = 65_536;

/// Bounded recycling pool for S1 key batch `Vec`s and S2 delta `Vec`s.
///
/// Parsers take empty cleared `Vec`s from the pool; workers return them after insertion.
/// Pool stacks are capped so idle buffers never retain unbounded heap memory.
#[derive(Debug, Default)]
pub(crate) struct BatchVecPool {
    u64_vecs: std::sync::Mutex<Vec<Vec<u64>>>,
    u128_vecs: std::sync::Mutex<Vec<Vec<u128>>>,
    pair_vecs: std::sync::Mutex<Vec<Vec<(u64, u32)>>>,
}

impl BatchVecPool {
    const MAX_IDLE_VECS: usize = 512;

    pub fn take_u64(&self, cap: usize) -> Vec<u64> {
        if let Some(mut v) = self.u64_vecs.lock().ok().and_then(|mut p| p.pop()) {
            v.clear();
            if v.capacity() < cap {
                v.reserve_exact(cap - v.capacity());
            }
            return v;
        }
        Vec::with_capacity(cap)
    }

    pub fn put_u64(&self, mut v: Vec<u64>) {
        v.clear();
        if let Ok(mut p) = self.u64_vecs.lock() {
            if p.len() < Self::MAX_IDLE_VECS {
                p.push(v);
            }
        }
    }

    pub fn take_u128(&self, cap: usize) -> Vec<u128> {
        if let Some(mut v) = self.u128_vecs.lock().ok().and_then(|mut p| p.pop()) {
            v.clear();
            if v.capacity() < cap {
                v.reserve_exact(cap - v.capacity());
            }
            return v;
        }
        Vec::with_capacity(cap)
    }

    pub fn put_u128(&self, mut v: Vec<u128>) {
        v.clear();
        if let Ok(mut p) = self.u128_vecs.lock() {
            if p.len() < Self::MAX_IDLE_VECS {
                p.push(v);
            }
        }
    }

    pub fn take_pair(&self, cap: usize) -> Vec<(u64, u32)> {
        if let Some(mut v) = self.pair_vecs.lock().ok().and_then(|mut p| p.pop()) {
            v.clear();
            if v.capacity() < cap {
                v.reserve_exact(cap - v.capacity());
            }
            return v;
        }
        Vec::with_capacity(cap)
    }

    pub fn put_pair(&self, mut v: Vec<(u64, u32)>) {
        v.clear();
        if let Ok(mut p) = self.pair_vecs.lock() {
            if p.len() < Self::MAX_IDLE_VECS {
                p.push(v);
            }
        }
    }
}

/// Pre-size capacity estimate ratio (`estimated keys per input byte` heuristic for pre-sizing).
pub const PRE_SIZE_KEYS_PER_BYTE: f64 = 0.178;

/// S1 vs S2 internal parallel strategy (`--engine` is unchanged and user-invisible).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ParallelStrategy {
    S1PartitionShuffle,
    S2LocalPreAgg,
}

/// Bounded in-flight key limiter shared by parser and worker threads (RAII permit per batch).
#[derive(Debug)]
pub(crate) struct InFlightLimiter {
    in_flight: AtomicUsize,
    max_keys: usize,
}

impl InFlightLimiter {
    pub(crate) fn new(max_keys: usize) -> Self {
        Self {
            in_flight: AtomicUsize::new(0),
            max_keys: max_keys.max(1024),
        }
    }

    fn acquire(self: &Arc<Self>, n: usize) -> InFlightPermit {
        let n = n.max(1);
        let prev = self.in_flight.fetch_add(n, Ordering::Relaxed);
        if prev + n > self.max_keys {
            while self.in_flight.load(Ordering::Acquire) > self.max_keys {
                std::thread::sleep(Duration::from_micros(50));
            }
        }
        InFlightPermit {
            limiter: Arc::clone(self),
            keys: n,
        }
    }
}

#[derive(Debug)]
pub(crate) struct InFlightPermit {
    limiter: Arc<InFlightLimiter>,
    keys: usize,
}

impl Drop for InFlightPermit {
    fn drop(&mut self) {
        self.limiter
            .in_flight
            .fetch_sub(self.keys, Ordering::Release);
    }
}

/// Internal worker queue item carrying a `CountBatch` and its optional backpressure permit.
#[derive(Debug)]
pub(crate) struct QueuedBatch {
    pub batch: CountBatch,
    pub permit: Option<InFlightPermit>,
}

/// Send a `CountBatch` with backpressure permit; permit drops automatically if send fails.
pub(crate) fn send_tracked(
    sender: &Sender<QueuedBatch>,
    limiter: &Arc<InFlightLimiter>,
    msg: CountBatch,
    weight: usize,
) -> ProcessingResult<()> {
    let permit = limiter.acquire(weight);
    sender
        .send(QueuedBatch {
            batch: msg,
            permit: Some(permit),
        })
        .map_err(|_| ProcessingError::new("Counting worker disconnected while receiving a batch"))
}

/// Cross-platform positional exact read (Unix `read_at`, Windows `seek_read`).
pub(crate) fn read_exact_at_pos(
    file: &File,
    mut buf: &mut [u8],
    mut offset: u64,
) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        while !buf.is_empty() {
            let n = file.read_at(buf, offset)?;
            if n == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "unexpected end of file during positional read",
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
                    "unexpected end of file during positional seek_read",
                ));
            }
            buf = &mut buf[n..];
            offset += n as u64;
        }
        Ok(())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (file, buf, offset);
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "positional read unsupported on this target",
        ))
    }
}

/// Read a byte window `[start, min(file_len, start + cap))` into a Vec.
fn read_window(file: &File, start: u64, cap: u64, file_len: u64) -> Option<Vec<u8>> {
    if start >= file_len {
        return None;
    }
    let end = file_len.min(start.saturating_add(cap));
    let mut buf = vec![0u8; (end - start) as usize];
    read_exact_at_pos(file, &mut buf, start).ok()?;
    Some(buf)
}

fn strip_cr(line: &[u8]) -> &[u8] {
    line.strip_suffix(b"\r").unwrap_or(line)
}

/// Compute byte offsets of line starts inside `buf` (first line at `0`).
fn line_offsets(buf: &[u8]) -> Vec<usize> {
    let mut v = Vec::with_capacity(buf.len() / 64 + 2);
    v.push(0usize);
    for (i, &b) in buf.iter().enumerate() {
        if b == b'\n' && i + 1 < buf.len() {
            v.push(i + 1);
        }
    }
    v
}

/// Check that 4 consecutive 4-line FASTQ records starting at line index `li` are well-formed
/// (`@` header, `+` separator, equal non-empty seq and quality lengths).
fn fastq_4lines_ok(lines: &[&[u8]], li: usize) -> bool {
    if li + 16 > lines.len() {
        return false;
    }
    for r in 0..4 {
        let h = lines[li + 4 * r];
        let s = lines[li + 4 * r + 1];
        let p = lines[li + 4 * r + 2];
        let q = lines[li + 4 * r + 3];
        if h.first() != Some(&b'@')
            || p.first() != Some(&b'+')
            || s.is_empty()
            || s.len() != q.len()
        {
            return false;
        }
    }
    true
}

/// Find FASTA record boundary (`>` at line start) at or after `tick`.
fn find_fasta_boundary(file: &File, tick: u64, file_len: u64) -> Option<u64> {
    let window = read_window(file, tick, 256 * 1024, file_len)?;
    for (i, &b) in window.iter().enumerate() {
        if i == 0 && b == b'>' && (tick == 0) {
            return Some(tick);
        }
        if b == b'\n' && i + 1 < window.len() && window[i + 1] == b'>' {
            return Some(tick + i as u64 + 1);
        }
    }
    None
}

/// Find FASTQ record boundary at or after `tick` verified by 4 well-formed 4-line records
/// ending at `p` and 4 well-formed 4-line records starting at `p` (8 aligned records spanning
/// the boundary). Rejects multiline FASTQ ambiguity via `None` fallback.
fn find_fastq_boundary(file: &File, tick: u64, file_len: u64) -> Option<u64> {
    let probe_start = tick.saturating_sub(32 * 1024);
    let window = read_window(file, probe_start, 160 * 1024, file_len)?;
    let raw_lines = line_offsets(&window);
    let mut line_slices: Vec<&[u8]> = Vec::with_capacity(raw_lines.len());
    let mut abs_offsets: Vec<u64> = Vec::with_capacity(raw_lines.len());
    for (idx, &rel) in raw_lines.iter().enumerate() {
        let end = if idx + 1 < raw_lines.len() {
            raw_lines[idx + 1] - 1 // exclude '\n'
        } else {
            window.len()
        };
        line_slices.push(strip_cr(&window[rel..end]));
        abs_offsets.push(probe_start + rel as u64);
    }

    for (li, &abs_off) in abs_offsets.iter().enumerate() {
        if li < 16 || li + 16 > line_slices.len() {
            continue;
        }
        if abs_off < tick || abs_off >= file_len {
            continue;
        }
        if fastq_4lines_ok(&line_slices, li - 16) && fastq_4lines_ok(&line_slices, li) {
            return Some(abs_off);
        }
    }
    None
}

/// Compute record-aligned byte ranges `[start, end)` covering `[0, file_len)` completely.
/// Returns `None` (fallback before any send) if alignment fails for any tick.
pub(crate) fn compute_plain_chunk_ranges(
    file: &File,
    file_len: u64,
    kind: SequenceKind,
    target_chunk: u64,
) -> Option<Vec<(u64, u64)>> {
    if file_len == 0 {
        return None;
    }
    let target = target_chunk.max(1024);
    let mut boundaries: Vec<u64> = vec![0];
    let mut tick = target;
    while tick < file_len {
        let b = match kind {
            SequenceKind::Fasta => find_fasta_boundary(file, tick, file_len)?,
            SequenceKind::Fastq => find_fastq_boundary(file, tick, file_len)?,
        };
        let last = *boundaries.last().unwrap_or(&0);
        if b > last && b < file_len {
            boundaries.push(b);
        }
        tick = tick.saturating_add(target);
    }
    boundaries.push(file_len);
    if boundaries.len() < 3 {
        // Fewer than 2 chunks -> no parallelism benefit; use classic producer.
        return None;
    }
    let mut ranges = Vec::with_capacity(boundaries.len() - 1);
    for w in boundaries.windows(2) {
        if w[1] > w[0] {
            ranges.push((w[0], w[1]));
        }
    }
    debug_assert_eq!(ranges.first().map(|r| r.0), Some(0));
    debug_assert_eq!(ranges.last().map(|r| r.1), Some(file_len));
    for w in ranges.windows(2) {
        debug_assert_eq!(w[0].1, w[1].0);
    }
    Some(ranges)
}

/// Return `Some(file_len)` when `path` is an uncompressed plain regular file large enough for
/// parallel chunking (`>= MIN_PARALLEL_FILE_BYTES`), else `None` (compressed -> SequenceStream).
pub(crate) fn plain_parallel_candidate(path: &Path) -> Option<u64> {
    // BAM (BGZF) and SAM (tab-separated text) are not raw FASTA/FASTQ chunk sources;
    // route them through SequenceStream so records and inclusion rules stay exact.
    if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("bam") || ext.eq_ignore_ascii_case("sam"))
    {
        return None;
    }
    let file = File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() < MIN_PARALLEL_FILE_BYTES {
        return None;
    }
    let len = meta.len();
    let mut head = [0u8; 6];
    if read_exact_at_pos(&file, &mut head, 0).is_err() {
        return None;
    }
    // gzip 1f 8b, bzip2 BZh, xz fd 37 7a, zstd 28 b5 2f fd (and zstd skippable frame 5x 2a 4d 18)
    if head[0] == 0x1F && head[1] == 0x8B
        || &head[0..3] == b"BZh"
        || head[0] == 0xFD && head[1] == b'7'
        || (head[0] == 0x28 && head[1] == 0xB5 && head[2] == 0x2F && head[3] == 0xFD)
        || ((0x50..=0x5F).contains(&head[0])
            && head[1] == 0x2A
            && head[2] == 0x4D
            && head[3] == 0x18)
    {
        return None;
    }
    Some(len)
}

/// Open positional reader for a plain input file.
pub(crate) fn open_plain_file(path: &Path) -> ProcessingResult<File> {
    File::open(path).map_err(|e| {
        ProcessingError::with_context(
            format!(
                "Failed to open plain sequence file for parallel counting: {}",
                path.display()
            ),
            e,
        )
    })
}

/// Parameters shared by S1 and S2 runs on record-aligned plain byte ranges.
/// Stage timing & RSS counters (updated once per batch/chunk, not per key).
#[derive(Debug, Default)]
pub(crate) struct StageShared {
    pub worker_incr_ns: AtomicU64,
    pub peak_rss_kib: AtomicU64,
}

impl StageShared {
    pub fn reset(&self) {
        self.worker_incr_ns.store(0, Ordering::Relaxed);
        self.peak_rss_kib.store(0, Ordering::Relaxed);
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "worker_incr_s": self.worker_incr_ns.load(Ordering::Relaxed) as f64 / 1e9,
            "counting_peak_rss_kib": self.peak_rss_kib.load(Ordering::Relaxed),
        })
    }
}

/// Read current `VmRSS` in KiB from `/proc/self/status` (0 on non-Linux).
pub fn current_rss_kib() -> u64 {
    #[cfg(target_os = "linux")]
    {
        if let Ok(s) = std::fs::read_to_string("/proc/self/status") {
            for line in s.lines() {
                if let Some(rest) = line.strip_prefix("VmRSS:") {
                    if let Some(tok) = rest.split_whitespace().next() {
                        return tok.parse::<u64>().unwrap_or(0);
                    }
                }
            }
        }
    }
    0
}

pub(crate) struct PlainRunContext<'a> {
    pub stage: &'a StageShared,
    pub ranges: &'a [(u64, u64)],
    pub file: &'a File,
    pub kind: SequenceKind,
    pub k: usize,
    pub canonical: bool,
    pub layout: PartitionLayout,
    pub keys_per_batch: usize,
    pub records_per_warning_batch: usize,
    pub senders: &'a [Sender<QueuedBatch>],
    pub limiter: &'a Arc<InFlightLimiter>,
    pub pool: &'a BatchVecPool,
}

fn seq_hint(kind: SequenceKind) -> SequenceFormat {
    match kind {
        SequenceKind::Fasta => SequenceFormat::Fasta,
        SequenceKind::Fastq => SequenceFormat::Fastq,
    }
}

/// Open a `SequenceStream` over an in-memory chunk starting at a record boundary.
fn chunk_stream(buf: Vec<u8>, kind: SequenceKind) -> ProcessingResult<SequenceStream> {
    SequenceStream::from_reader_with_hint(
        Box::new(BufReader::with_capacity(256 * 1024, Cursor::new(buf))),
        CompressionType::None,
        seq_hint(kind),
    )
    .map_err(|e| ProcessingError::with_context("Failed to initialize chunk sequence parser", e))
}

/// Read one byte range `[start, end)` from `file` exactly.
fn read_range(file: &File, start: u64, end: u64) -> ProcessingResult<Vec<u8>> {
    let len = end
        .checked_sub(start)
        .filter(|l| *l > 0)
        .ok_or_else(|| ProcessingError::new("Invalid empty/inverted parallel chunk range"))?;
    let mut buf = vec![0u8; len as usize];
    read_exact_at_pos(file, &mut buf, start).map_err(|e| {
        ProcessingError::with_context(
            format!("Failed to pread parallel chunk at offset {start}"),
            e,
        )
    })?;
    Ok(buf)
}

/// Per-parser skip warning accumulator (4096-record default batches preserved per chunk).
#[derive(Default)]
struct WarnAcc {
    records: usize,
    skips: u64,
    batches: Vec<u64>,
}

impl WarnAcc {
    fn record(&mut self, skipped: u64, per_batch: usize) -> ProcessingResult<()> {
        self.skips = self
            .skips
            .checked_add(skipped)
            .ok_or_else(|| ProcessingError::new("Skipped window count overflow"))?;
        self.records += 1;
        if self.records >= per_batch.max(1) {
            self.close();
        }
        Ok(())
    }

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

/// Run S1: rayon-pool parser tasks + partition single-writer buffered batches.
///
/// Tasks run on the global rayon pool (sized to `--threads` by the CLI) rather than on freshly
/// spawned OS threads, so during counting the live OS thread count is exactly
/// `main + N rayon workers + N engine workers = 2N + 1` for the whole window (not only transiently
/// before parser threads start), matching both Linux `/proc` and macOS `sample` observation.
pub(crate) fn run_s1_on_ranges(ctx: &PlainRunContext<'_>) -> ProcessingResult<(u64, Vec<u64>)> {
    let n_parsers = ctx.layout.workers().clamp(2, 8);
    let ranges = ctx.ranges;
    let next_idx = AtomicUsize::new(0);
    let k = ctx.k;
    let canonical = ctx.canonical;
    let partitions = ctx.layout.partitions();
    let layout = ctx.layout;
    let batch_cap = ctx.keys_per_batch.max(1);
    let rec_per_batch = ctx.records_per_warning_batch.max(1);

    let mut total_skipped = 0u64;
    let mut ordered_chunks: Vec<(usize, Vec<u64>)> = Vec::new();
    let mut first_error: Option<ProcessingError> = None;

    type ParserOutput = ProcessingResult<(u64, Vec<(usize, Vec<u64>)>)>;
    let task_results: Vec<std::sync::OnceLock<ParserOutput>> =
        (0..n_parsers).map(|_| std::sync::OnceLock::new()).collect();
    rayon::scope(|s| {
        for slot in task_results.iter() {
            let next_idx = &next_idx;
            s.spawn(move |_| {
                let f = move || -> ParserOutput {
                    let mut rec = SequenceRecord::default();
                    let mut encoder = if k <= MAX_KMER_SIZE_IN_U64 {
                        Some(SimdKmerEncoder::new(k, canonical).map_err(|e| {
                            ProcessingError::with_context("Failed to create SIMD k-mer encoder", e)
                        })?)
                    } else {
                        None
                    };
                    let mut win_buf: Vec<u64> = Vec::with_capacity(batch_cap * 2);
                    let mut dense_routing: Vec<Vec<u64>> = if k <= MAX_KMER_SIZE_IN_U64 {
                        (0..partitions)
                            .map(|_| Vec::with_capacity(batch_cap))
                            .collect()
                    } else {
                        Vec::new()
                    };
                    let mut wide_routing: Vec<Vec<u128>> = if k > MAX_KMER_SIZE_IN_U64 {
                        (0..partitions)
                            .map(|_| Vec::with_capacity(batch_cap))
                            .collect()
                    } else {
                        Vec::new()
                    };

                    let mut thread_skipped = 0u64;
                    let mut chunk_warns: Vec<(usize, Vec<u64>)> = Vec::new();

                    loop {
                        let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                        if idx >= ranges.len() {
                            break;
                        }
                        let (start, end) = ranges[idx];
                        let buf = read_range(ctx.file, start, end)?;
                        let mut stream = chunk_stream(buf, ctx.kind)?;
                        let mut warn = WarnAcc::default();
                        ctx.stage
                            .peak_rss_kib
                            .fetch_max(current_rss_kib(), Ordering::Relaxed);

                        loop {
                            let has = stream.next_into(&mut rec).map_err(|e| {
                                ProcessingError::with_context(
                                    "Error reading sequence record in parallel chunk",
                                    e,
                                )
                            })?;
                            if !has {
                                break;
                            }
                            let seq = rec.seq();
                            if k <= MAX_KMER_SIZE_IN_U64 {
                                win_buf.clear();
                                if let Some(enc) = encoder.as_mut() {
                                    let skipped = enc.encode_into(seq, &mut win_buf);
                                    thread_skipped =
                                        thread_skipped.checked_add(skipped).ok_or_else(|| {
                                            ProcessingError::new("Skipped window overflow")
                                        })?;
                                    warn.record(skipped, rec_per_batch)?;
                                }
                                for &kv in &win_buf {
                                    let p = partition_of(kv as u128, partitions);
                                    let b = &mut dense_routing[p];
                                    b.push(kv);
                                    if b.len() >= batch_cap {
                                        let keys =
                                            std::mem::replace(b, ctx.pool.take_u64(batch_cap));
                                        let worker = layout.owner_of(p);
                                        send_tracked(
                                            &ctx.senders[worker],
                                            ctx.limiter,
                                            CountBatch::Dense {
                                                partition: p as u32,
                                                keys,
                                            },
                                            batch_cap,
                                        )?;
                                    }
                                }
                            } else {
                                let summary = for_each_window(seq, k, canonical, |value| {
                                    let p = partition_of(value, partitions);
                                    let b = &mut wide_routing[p];
                                    b.push(value);
                                    Ok::<(), ProcessingError>(())
                                })
                                .map_err(|e| match e {
                                    crate::kmer::extract::WindowError::InvalidK(ik) => {
                                        ProcessingError::new(format!("Invalid k-mer size {ik}"))
                                    }
                                    crate::kmer::extract::WindowError::Emit(err) => err,
                                })?;
                                thread_skipped =
                                    thread_skipped.checked_add(summary.skipped).ok_or_else(
                                        || ProcessingError::new("Skipped window overflow"),
                                    )?;
                                warn.record(summary.skipped, rec_per_batch)?;
                                // Flush full wide buffers periodically after read.
                                for (p, buf) in wide_routing.iter_mut().enumerate() {
                                    if buf.len() >= batch_cap {
                                        let keys =
                                            std::mem::replace(buf, ctx.pool.take_u128(batch_cap));
                                        let worker = layout.owner_of(p);
                                        send_tracked(
                                            &ctx.senders[worker],
                                            ctx.limiter,
                                            CountBatch::Wide {
                                                partition: p as u32,
                                                keys,
                                            },
                                            batch_cap,
                                        )?;
                                    }
                                }
                            }
                        }
                        chunk_warns.push((idx, warn.finish()));
                    }

                    // Flush remaining partial partition buffers from this parser.
                    for p in 0..partitions {
                        if k <= MAX_KMER_SIZE_IN_U64 && !dense_routing[p].is_empty() {
                            let keys = std::mem::take(&mut dense_routing[p]);
                            let w = layout.owner_of(p);
                            send_tracked(
                                &ctx.senders[w],
                                ctx.limiter,
                                CountBatch::Dense {
                                    partition: p as u32,
                                    keys,
                                },
                                batch_cap,
                            )?;
                        } else if k > MAX_KMER_SIZE_IN_U64 && !wide_routing[p].is_empty() {
                            let keys = std::mem::take(&mut wide_routing[p]);
                            let w = layout.owner_of(p);
                            send_tracked(
                                &ctx.senders[w],
                                ctx.limiter,
                                CountBatch::Wide {
                                    partition: p as u32,
                                    keys,
                                },
                                batch_cap,
                            )?;
                        }
                    }

                    Ok((thread_skipped, chunk_warns))
                };
                let out = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
                    Ok(r) => r,
                    Err(_) => Err(ProcessingError::new("Parallel parser thread panicked")),
                };
                let _ = slot.set(out);
            });
        }
    });

    for cell in task_results {
        let res = cell.into_inner().unwrap_or_else(|| {
            Err(ProcessingError::new(
                "Parallel parser task did not complete",
            ))
        });
        match res {
            Ok((sk, warns)) => {
                match total_skipped.checked_add(sk) {
                    Some(next) => total_skipped = next,
                    None if first_error.is_none() => {
                        first_error = Some(ProcessingError::new("Skipped window count overflow"));
                    }
                    None => {}
                }
                ordered_chunks.extend(warns);
            }
            Err(e) => {
                if first_error.is_none() {
                    first_error = Some(e);
                }
            }
        }
    }

    if let Some(err) = first_error {
        return Err(err);
    }
    ordered_chunks.sort_by_key(|(idx, _)| *idx);
    Ok((
        total_skipped,
        ordered_chunks.into_iter().flat_map(|(_, v)| v).collect(),
    ))
}

/// Run S2: rayon-pool atomic chunk pull -> local hashbrown pre-aggregation -> partition delta merge.
///
/// Like S1, parser tasks run on the existing global rayon pool so the live OS thread count stays
/// `2N + 1` continuously across the counting window without extra `std::thread` spawns.
pub(crate) fn run_s2_on_ranges(ctx: &PlainRunContext<'_>) -> ProcessingResult<(u64, Vec<u64>)> {
    let n_workers = ctx.layout.workers().max(1);
    let ranges = ctx.ranges;
    let next_idx = AtomicUsize::new(0);
    let k = ctx.k;
    let canonical = ctx.canonical;
    let partitions = ctx.layout.partitions();
    let layout = ctx.layout;
    let rec_per_batch = ctx.records_per_warning_batch.max(1);

    type S2TaskResult = ProcessingResult<(u64, Vec<u64>)>;
    type S2TaskSlot = std::sync::OnceLock<S2TaskResult>;
    let task_results: Vec<S2TaskSlot> = (0..n_workers).map(|_| S2TaskSlot::new()).collect();

    rayon::scope(|s| {
        for slot in task_results.iter() {
            let next_idx = &next_idx;
            s.spawn(move |_| {
                let f = move || -> ProcessingResult<(u64, Vec<u64>)> {
                    let mut rec = SequenceRecord::default();
                    let mut encoder = if k <= MAX_KMER_SIZE_IN_U64 {
                        Some(SimdKmerEncoder::new(k, canonical).map_err(|e| {
                            ProcessingError::with_context("Failed to create SIMD k-mer encoder", e)
                        })?)
                    } else {
                        None
                    };
                    let mut local_u64: hashbrown::HashMap<u64, u32, ahash::RandomState> =
                        hashbrown::HashMap::with_capacity_and_hasher(
                            65_536,
                            ahash::RandomState::new(),
                        );
                    let mut local_u128: hashbrown::HashMap<u128, u32, ahash::RandomState> =
                        hashbrown::HashMap::with_capacity_and_hasher(
                            4096,
                            ahash::RandomState::new(),
                        );

                    let mut thread_skipped = 0u64;
                    let mut warns = WarnAcc::default();

                    let flush_local_u64 = |map: &mut hashbrown::HashMap<
                        u64,
                        u32,
                        ahash::RandomState,
                    >|
                     -> ProcessingResult<()> {
                        if map.is_empty() {
                            return Ok(());
                        }
                        let est_per_part = map.len() / partitions + 64;
                        let mut part_vecs: Vec<Vec<(u64, u32)>> = (0..partitions)
                            .map(|_| ctx.pool.take_pair(est_per_part))
                            .collect();
                        let mut part_raw_obs: Vec<u64> = vec![0; partitions];
                        for (&key, &cnt) in map.iter() {
                            let p = partition_of(key as u128, partitions);
                            part_vecs[p].push((key, cnt));
                            part_raw_obs[p] = part_raw_obs[p].saturating_add(u64::from(cnt));
                        }
                        map.clear();
                        for (p, pairs) in part_vecs.into_iter().enumerate() {
                            if !pairs.is_empty() {
                                let w = layout.owner_of(p);
                                // Weight backpressure by RAW observations represented (capped at u32 for
                                // limiter API) so dedup does not let producers oversubscribe CPU cores.
                                let weight = usize::try_from(part_raw_obs[p])
                                    .unwrap_or(usize::MAX)
                                    .min(16 * 1024 * 1024)
                                    .max(pairs.len());
                                send_tracked(
                                    ctx.senders.get(w).ok_or_else(|| {
                                        ProcessingError::new("Worker queue index out of range")
                                    })?,
                                    ctx.limiter,
                                    CountBatch::DenseAdd {
                                        partition: p as u32,
                                        pairs,
                                    },
                                    weight,
                                )?;
                            }
                        }
                        Ok(())
                    };

                    let flush_local_u128 = |map: &mut hashbrown::HashMap<
                        u128,
                        u32,
                        ahash::RandomState,
                    >|
                     -> ProcessingResult<()> {
                        if map.is_empty() {
                            return Ok(());
                        }
                        let mut part_vecs: Vec<Vec<(u128, u32)>> =
                            (0..partitions).map(|_| Vec::new()).collect();
                        for (&key, &cnt) in map.iter() {
                            let p = partition_of(key, partitions);
                            part_vecs[p].push((key, cnt));
                        }
                        map.clear();
                        for (p, pairs) in part_vecs.into_iter().enumerate() {
                            if !pairs.is_empty() {
                                let w = layout.owner_of(p);
                                let weight = pairs.len().max(1);
                                send_tracked(
                                    ctx.senders.get(w).ok_or_else(|| {
                                        ProcessingError::new("Worker queue index out of range")
                                    })?,
                                    ctx.limiter,
                                    CountBatch::WideAdd {
                                        partition: p as u32,
                                        pairs,
                                    },
                                    weight,
                                )?;
                            }
                        }
                        Ok(())
                    };

                    loop {
                        let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                        if idx >= ranges.len() {
                            break;
                        }
                        let (start, end) = ranges[idx];
                        let buf = read_range(ctx.file, start, end)?;
                        let mut stream = chunk_stream(buf, ctx.kind)?;
                        loop {
                            let has = stream.next_into(&mut rec).map_err(|e| {
                                ProcessingError::with_context(
                                    "Error reading sequence record in parallel chunk",
                                    e,
                                )
                            })?;
                            if !has {
                                break;
                            }
                            let seq = rec.seq();
                            if k <= MAX_KMER_SIZE_IN_U64 {
                                if let Some(enc) = encoder.as_mut() {
                                    let sk = enc.try_for_each(
                                        seq,
                                        |val| -> Result<(), ProcessingError> {
                                            match local_u64.entry(val) {
                                                hashbrown::hash_map::Entry::Occupied(e) => {
                                                    let next = e.get().checked_add(1).ok_or_else(
                                                        || {
                                                            ProcessingError::new(
                                                                "K-mer count overflow",
                                                            )
                                                        },
                                                    )?;
                                                    *e.into_mut() = next;
                                                }
                                                hashbrown::hash_map::Entry::Vacant(e) => {
                                                    e.insert(1);
                                                }
                                            }
                                            Ok(())
                                        },
                                    )?;
                                    thread_skipped =
                                        thread_skipped.checked_add(sk).ok_or_else(|| {
                                            ProcessingError::new("Skipped window overflow")
                                        })?;
                                    warns.record(sk, rec_per_batch)?;
                                }
                                if local_u64.len() >= S2_LOCAL_AGG_CAP {
                                    flush_local_u64(&mut local_u64)?;
                                }
                            } else {
                                let summary = for_each_window(seq, k, canonical, |val| {
                                    match local_u128.get_mut(&val) {
                                        Some(c) => {
                                            *c = c.checked_add(1).ok_or_else(|| {
                                                crate::error::ProcessingError::new(
                                                    "K-mer count overflow",
                                                )
                                            })?;
                                        }
                                        None => {
                                            local_u128.insert(val, 1);
                                        }
                                    }
                                    Ok(())
                                })
                                .map_err(|e| match e {
                                    crate::kmer::extract::WindowError::InvalidK(ik) => {
                                        ProcessingError::new(format!("Invalid k-mer size {ik}"))
                                    }
                                    crate::kmer::extract::WindowError::Emit(err) => err,
                                })?;
                                thread_skipped =
                                    thread_skipped.checked_add(summary.skipped).ok_or_else(
                                        || ProcessingError::new("Skipped window overflow"),
                                    )?;
                                warns.record(summary.skipped, rec_per_batch)?;
                                if local_u128.len() >= S2_LOCAL_AGG_CAP {
                                    flush_local_u128(&mut local_u128)?;
                                }
                            }
                        }
                        // Flush local pre-aggregation at each pull-chunk boundary so the local table
                        // stays small/L2-hot and each chunk's deduplicated deltas are sent promptly.
                        flush_local_u64(&mut local_u64)?;
                        flush_local_u128(&mut local_u128)?;
                    }
                    flush_local_u64(&mut local_u64)?;
                    flush_local_u128(&mut local_u128)?;
                    Ok((thread_skipped, warns.finish()))
                };
                let out = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
                    Ok(r) => r,
                    Err(_) => Err(ProcessingError::new("S2 worker thread panicked")),
                };
                let _ = slot.set(out);
            });
        }
    });

    let results: Vec<ProcessingResult<(u64, Vec<u64>)>> = task_results
        .into_iter()
        .map(|cell| {
            cell.into_inner()
                .unwrap_or_else(|| Err(ProcessingError::new("S2 worker task did not complete")))
        })
        .collect();

    let mut total_skipped = 0u64;
    let mut all_warns = Vec::new();
    for r in results {
        let (sk, w) = r?;
        total_skipped = total_skipped
            .checked_add(sk)
            .ok_or_else(|| ProcessingError::new("Skipped window count overflow"))?;
        all_warns.extend(w);
    }
    Ok((total_skipped, all_warns))
}

/// Estimate local repeat factor (`obs / distinct` over up to 200,000 windows from the first 4 MiB
/// of the uncompressed file) for adaptive S1 vs S2 selection. Never exposed to users as a knob.
pub(crate) fn estimate_local_repeat(
    file: &File,
    kind: SequenceKind,
    k: usize,
    canonical: bool,
) -> f64 {
    let file_len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let sample_len = file_len.min(4 * 1024 * 1024);
    let mut bytes = vec![0u8; sample_len as usize];
    if sample_len == 0 || read_exact_at_pos(file, &mut bytes, 0).is_err() {
        return 1.0;
    }
    // Trim to last newline to avoid a partial trailing line causing a parse error in estimate.
    let trim = bytes
        .iter()
        .rposition(|&b| b == b'\n')
        .map(|p| p + 1)
        .unwrap_or(bytes.len());
    bytes.truncate(trim);
    let mut stream = match chunk_stream(bytes, kind) {
        Ok(s) => s,
        Err(_) => return 1.0,
    };
    let mut rec = SequenceRecord::default();
    let mut seen: hashbrown::HashSet<u128, ahash::RandomState> =
        hashbrown::HashSet::with_capacity_and_hasher(65_536, ahash::RandomState::new());
    let mut obs = 0u64;
    let mut distinct = 0u64;

    if k <= MAX_KMER_SIZE_IN_U64 {
        let mut enc = match SimdKmerEncoder::new(k, canonical) {
            Ok(e) => e,
            Err(_) => return 1.0,
        };
        while obs < 200_000 {
            match stream.next_into(&mut rec) {
                Ok(true) => {
                    let sk = enc
                        .try_for_each(rec.seq(), |v| {
                            let key = v as u128;
                            if seen.insert(key) {
                                distinct += 1;
                            }
                            obs += 1;
                            Ok::<(), ()>(())
                        })
                        .unwrap_or(0);
                    let _ = sk;
                    if obs >= 200_000 {
                        break;
                    }
                }
                _ => break,
            }
        }
    } else {
        while obs < 200_000 {
            match stream.next_into(&mut rec) {
                Ok(true) => {
                    let _ = for_each_window(rec.seq(), k, canonical, |v| {
                        if seen.insert(v) {
                            distinct += 1;
                        }
                        obs += 1;
                        Ok::<(), ()>(())
                    });
                    if obs >= 200_000 {
                        break;
                    }
                }
                _ => break,
            }
        }
    }
    if distinct == 0 {
        1.0
    } else {
        obs as f64 / distinct as f64
    }
}

/// Adaptive S1 vs S2 choice by local repeat factor (pre-registered crossover constant).
/// Frozen after Phase 19 S1/S2 spike: S2 wins when local pre-aggregation merge factor is high.
pub const S2_ADAPTIVE_REPEAT_THRESHOLD: f64 = 2.5;

pub(crate) fn select_adaptive_strategy(local_repeat: f64) -> ParallelStrategy {
    if local_repeat >= S2_ADAPTIVE_REPEAT_THRESHOLD {
        ParallelStrategy::S2LocalPreAgg
    } else {
        ParallelStrategy::S1PartitionShuffle
    }
}
