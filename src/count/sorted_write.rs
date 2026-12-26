//! Phase 19 low-memory parallel sorted `.rkdb` v2 writer.
//!
//! Eliminates the global 16-byte `(u64, u32)` / 32-byte `(u128, u32)` pair Vec peak:
//! - Each partition's dense table is compacted in place into reused `keys: Vec<u64>` and
//!   `counts: Vec<u16>` arrays (`10 B/entry`, no allocation for keys).
//! - Runs are sorted in parallel with an LSD radix sort on `u32` indices followed by an
//!   in-place cycle permutation of `(keys, counts)` (zero auxiliary pair arrays beyond one
//!   transient `u32` index array per worker thread).
//! - Disjoint output key ranges are bounded by exact `partition_point` offsets in every sorted
//!   run, giving exact byte offsets in the output file (`42 + 20 * prefix_count`).
//! - Ranges are merged in parallel with a fixed-array k-way binary min-heap and written straight
//!   to disjoint file offsets via positional `pwrite` (`write_all_at` on Unix, `seek_write` on
//!   Windows) in 4 MiB staging chunks. All handles are dropped before the caller's atomic rename.

use std::fs::File;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use rayon::prelude::*;

use crate::database::format::{DatabaseHeader, DATABASE_MAGIC, DATABASE_VERSION};
use crate::error::{ProcessingError, ProcessingResult};
use crate::hash::filtering::CountFilter;
use crate::hash::local::LocalKmerCounts;

static COMPACT_NS: AtomicU64 = AtomicU64::new(0);
static SORT_NS: AtomicU64 = AtomicU64::new(0);
static MERGE_PWRITE_NS: AtomicU64 = AtomicU64::new(0);
static BOUNDS_NS: AtomicU64 = AtomicU64::new(0);
static META_HASH_NS: AtomicU64 = AtomicU64::new(0);
static RSS_AFTER_COMPACT_KIB: AtomicU64 = AtomicU64::new(0);
static RSS_AFTER_SORT_KIB: AtomicU64 = AtomicU64::new(0);

pub(crate) fn record_v3_stage_times(compact_ns: u64, sort_ns: u64, merge_ns: u64) {
    COMPACT_NS.store(compact_ns, Ordering::Relaxed);
    SORT_NS.store(sort_ns, Ordering::Relaxed);
    MERGE_PWRITE_NS.store(merge_ns, Ordering::Relaxed);
    RSS_AFTER_COMPACT_KIB.store(crate::count::pipeline::current_rss_kib(), Ordering::Relaxed);
}

pub(crate) fn record_meta_hash_s(sec: f64) {
    META_HASH_NS.store((sec * 1e9) as u64, Ordering::Relaxed);
}

/// Stage timing snapshot for `RUSTKMER_TIMING_JSON` benchmarks.
pub fn stage_stats_json() -> serde_json::Value {
    serde_json::json!({
        "compact_s": COMPACT_NS.load(Ordering::Relaxed) as f64 / 1e9,
        "sort_s": SORT_NS.load(Ordering::Relaxed) as f64 / 1e9,
        "merge_pwrite_s": MERGE_PWRITE_NS.load(Ordering::Relaxed) as f64 / 1e9,
        "bounds_s": BOUNDS_NS.load(Ordering::Relaxed) as f64 / 1e9,
        "meta_hash_s": META_HASH_NS.load(Ordering::Relaxed) as f64 / 1e9,
        "rss_after_compact_kib": RSS_AFTER_COMPACT_KIB.load(Ordering::Relaxed),
        "rss_after_sort_kib": RSS_AFTER_SORT_KIB.load(Ordering::Relaxed),
    })
}

/// Batch staging size per writer thread (`4 MiB` -> few `pwrite` syscalls, bounded RSS).
const STAGE_BYTES: usize = 4 * 1024 * 1024;

#[inline]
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
                    "positional seek_write returned zero bytes",
                ));
            }
            data = &data[n..];
            offset += n as u64;
        }
        Ok(())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (file, data, offset);
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "positional write unsupported on this target",
        ))
    }
}

trait SortCount: Copy + Send + Sync {
    fn to_u32(self) -> u32;
    fn from_u32(v: u32) -> Self;
}
impl SortCount for u16 {
    #[inline]
    fn to_u32(self) -> u32 {
        self as u32
    }
    #[inline]
    fn from_u32(v: u32) -> Self {
        v as u16
    }
}
impl SortCount for u32 {
    #[inline]
    fn to_u32(self) -> u32 {
        self
    }
    #[inline]
    fn from_u32(v: u32) -> Self {
        v
    }
}

/// Sort parallel `(keys, vals)` runs in place into compact arrays using packed `u128`
/// `(key << 32) | count` primitive sort and reusing one temporary buffer per outer group.
/// Bounded group count (`<= 10` concurrent groups) caps simultaneous temporary buffers.
fn sort_runs_parallel<V: SortCount>(runs: &mut [(Vec<u64>, Vec<V>)], threads: usize) {
    if runs.is_empty() {
        return;
    }
    // Budget concurrent u128 temporary buffers by bytes (`512 MiB` total), not just group count,
    // since per-shard runs can be ~13M keys (~209 MB as u128). Prevents multi-GB sort temp peaks.
    const MAX_SORT_TEMP_BYTES: usize = 512 * 1024 * 1024;
    let max_shard_n = runs.iter().map(|r| r.0.len()).max().unwrap_or(0).max(1);
    let per_group_bytes = max_shard_n
        .saturating_mul(std::mem::size_of::<u128>())
        .max(1);
    let budget_groups = (MAX_SORT_TEMP_BYTES / per_group_bytes).max(1);
    let max_groups = threads
        .clamp(1, 10)
        .min(budget_groups)
        .min(runs.len())
        .max(1);
    let chunk_len = runs.len().div_ceil(max_groups).max(1);
    rayon::scope(|s| {
        for group in runs.chunks_mut(chunk_len) {
            s.spawn(move |_| {
                let max_n = group.iter().map(|r| r.0.len()).max().unwrap_or(0);
                let mut packed: Vec<u128> = Vec::with_capacity(max_n);
                for (keys, vals) in group.iter_mut() {
                    if keys.len() < 2 {
                        continue;
                    }
                    packed.clear();
                    packed.reserve(keys.len());
                    for i in 0..keys.len() {
                        packed.push(((keys[i] as u128) << 32) | (vals[i].to_u32() as u128));
                    }
                    packed.par_sort_unstable();
                    for (i, &pk) in packed.iter().enumerate() {
                        keys[i] = (pk >> 32) as u64;
                        vals[i] = V::from_u32(pk as u32);
                    }
                }
            });
        }
    });
}

struct KWayMerger<'a, V: Copy> {
    slices: Vec<(&'a [u64], &'a [V])>,
    heap: Vec<(u64, u32, usize)>,
}

impl<'a, V: Copy + Into<u32>> KWayMerger<'a, V> {
    fn new(slices: Vec<(&'a [u64], &'a [V])>) -> Self {
        let mut m = Self {
            slices,
            heap: Vec::with_capacity(128),
        };
        for (sid, &(keys, _)) in m.slices.iter().enumerate() {
            if !keys.is_empty() {
                m.heap.push((keys[0], sid as u32, 0));
            }
        }
        for i in (0..m.heap.len() / 2).rev() {
            m.sift_down(i);
        }
        m
    }

    #[inline]
    fn sift_down(&mut self, mut i: usize) {
        let n = self.heap.len();
        while i < n {
            let l = 2 * i + 1;
            if l >= n {
                break;
            }
            let r = l + 1;
            let mut smallest = l;
            if r < n && self.heap[r] < self.heap[l] {
                smallest = r;
            }
            if self.heap[i] <= self.heap[smallest] {
                break;
            }
            self.heap.swap(i, smallest);
            i = smallest;
        }
    }

    #[inline]
    fn next_item(&mut self) -> Option<(u64, u32)> {
        if self.heap.is_empty() {
            return None;
        }
        let (key, sid, p) = self.heap[0];
        let c: u32 = self.slices[sid as usize].1[p].into();
        let np = p + 1;
        if np < self.slices[sid as usize].0.len() {
            self.heap[0] = (self.slices[sid as usize].0[np], sid, np);
            self.sift_down(0);
        } else {
            let last = self.heap.pop().expect("heap non-empty");
            if !self.heap.is_empty() {
                self.heap[0] = last;
                self.sift_down(0);
            }
        }
        Some((key, c))
    }
}

/// Non-blocking asynchronous writeback hint for just-written file pages on Linux
/// (`SYNC_FILE_RANGE_WRITE` without WAIT flags): spreads NVMe writeback across the merge
/// phase so final `sync_data()` in atomic commit has almost no dirty backlog to flush.
#[inline]
fn kick_async_writeback(file: &File, offset: u64, len: u64) {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::io::AsRawFd;
        const PAGE: u64 = 4096;
        let aligned_off = offset & !(PAGE - 1);
        let end = (offset + len + PAGE - 1) & !(PAGE - 1);
        let aligned_len = end.saturating_sub(aligned_off);
        if aligned_len > 0 {
            // SAFETY: `file` owns a valid open fd for the duration of this borrow; `sync_file_range`
            // with only `SYNC_FILE_RANGE_WRITE` is non-blocking, touches no user pointers, and
            // returns an int status we intentionally ignore (best-effort writeback hint).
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

fn write_segment_pos<V: Copy + Into<u32>>(
    file: &File,
    offset_start: u64,
    slices: Vec<(&[u64], &[V])>,
) -> ProcessingResult<u64> {
    let mut merger = KWayMerger::new(slices);
    let mut staging = Vec::with_capacity(STAGE_BYTES + 32);
    let mut off = offset_start;
    while let Some((k, c)) = merger.next_item() {
        staging.extend_from_slice(&(k as u128).to_le_bytes());
        staging.extend_from_slice(&c.to_le_bytes());
        if staging.len() >= STAGE_BYTES {
            let written = staging.len() as u64;
            write_all_at_pos(file, &staging, off).map_err(|e| {
                ProcessingError::with_context("Failed to pwrite sorted k-mer segment", e)
            })?;
            kick_async_writeback(file, off, written);
            off += written;
            staging.clear();
        }
    }
    if !staging.is_empty() {
        write_all_at_pos(file, &staging, off).map_err(|e| {
            ProcessingError::with_context("Failed to pwrite final sorted k-mer segment", e)
        })?;
        off += staging.len() as u64;
    }
    Ok(off)
}

fn write_runs_sorted_v2<V>(
    file: &File,
    kmer_length: usize,
    canonical: bool,
    mut runs: Vec<(Vec<u64>, Vec<V>)>,
    threads: usize,
) -> ProcessingResult<u64>
where
    V: SortCount + Into<u32>,
{
    // Build merge pool first; sort uses a dedicated scope pool of bounded threads so at most
    // `max_groups` temporary u128 buffers exist at once (low peak RSS).
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads.max(1))
        .build()
        .map_err(|e| ProcessingError::with_context("Failed to build sort thread pool", e))?;

    let ts0 = Instant::now();
    sort_pool_run(threads, || sort_runs_parallel(&mut runs, threads));
    SORT_NS.store(ts0.elapsed().as_nanos() as u64, Ordering::Relaxed);
    RSS_AFTER_SORT_KIB.store(crate::count::pipeline::current_rss_kib(), Ordering::Relaxed);

    let total_keys: usize = runs.iter().map(|r| r.0.len()).sum();
    let header = DatabaseHeader {
        magic: *DATABASE_MAGIC,
        version: DATABASE_VERSION,
        kmer_size: kmer_length as u8,
        total_kmers: total_keys as u64,
        sorted: true,
        data_offset: 42,
        index_offset: 0,
        canonical,
        unique_kmers: total_keys as u64,
        file_size: 0,
    };
    let mut header_buf = Vec::with_capacity(42);
    header
        .write_to(&mut header_buf)
        .map_err(|e| ProcessingError::with_context("Failed to serialize RKDB v2 header", e))?;
    write_all_at_pos(file, &header_buf, 0)
        .map_err(|e| ProcessingError::with_context("Failed to write RKDB v2 header", e))?;

    if total_keys == 0 {
        return Ok(header_buf.len() as u64);
    }

    let r_ranges = (threads.max(1) * 8).clamp(1, 256);
    // Build candidate split keys from even quantiles of each run.
    let mut cand = Vec::with_capacity(r_ranges * runs.len().max(1));
    for (keys, _) in &runs {
        if keys.is_empty() {
            continue;
        }
        for r in 0..r_ranges {
            cand.push(keys[(r * (keys.len() - 1)) / r_ranges.max(1)]);
        }
    }
    if cand.is_empty() {
        return Ok(header_buf.len() as u64);
    }
    cand.sort_unstable();
    cand.dedup();

    let mut splits: Vec<u64> = Vec::with_capacity(r_ranges.saturating_sub(1));
    for r in 1..r_ranges {
        let pos = (r * (cand.len() - 1)) / r_ranges;
        splits.push(cand[pos]);
    }

    // Exact disjoint half-open key intervals: [lo, hi).
    let tb0 = Instant::now();
    let mut prefix_count = 0u64;
    let mut bounds: Vec<(Option<u64>, Option<u64>, u64, u64)> = Vec::with_capacity(r_ranges);
    for r in 0..r_ranges {
        let lo = if r == 0 { None } else { Some(splits[r - 1]) };
        let hi = if r + 1 == r_ranges {
            None
        } else {
            Some(splits[r])
        };
        let mut cnt = 0u64;
        for (keys, _) in &runs {
            let a = match lo {
                Some(v) => keys.partition_point(|&k| k < v),
                None => 0,
            };
            let b = match hi {
                Some(v) => keys.partition_point(|&k| k < v),
                None => keys.len(),
            };
            if b > a {
                cnt += (b - a) as u64;
            }
        }
        let byte_off = 42 + 20 * prefix_count;
        prefix_count += cnt;
        bounds.push((lo, hi, cnt, byte_off));
    }
    debug_assert_eq!(prefix_count, total_keys as u64);
    BOUNDS_NS.store(tb0.elapsed().as_nanos() as u64, Ordering::Relaxed);

    let tm0 = Instant::now();
    let merge_result: ProcessingResult<Vec<()>> = pool.install(|| {
        bounds
            .par_iter()
            .map(|&(lo, hi, _cnt, byte_off)| -> ProcessingResult<()> {
                let mut slices: Vec<(&[u64], &[V])> = Vec::with_capacity(runs.len());
                for (keys, vals) in &runs {
                    let a = match lo {
                        Some(v) => keys.partition_point(|&k| k < v),
                        None => 0,
                    };
                    let b = match hi {
                        Some(v) => keys.partition_point(|&k| k < v),
                        None => keys.len(),
                    };
                    if a < b {
                        slices.push((&keys[a..b], &vals[a..b]));
                    }
                }
                write_segment_pos(file, byte_off, slices).map(|_| ())
            })
            .collect()
    });
    merge_result?;
    MERGE_PWRITE_NS.store(tm0.elapsed().as_nanos() as u64, Ordering::Relaxed);

    Ok(42 + 20 * prefix_count)
}

/// Run `f` on a dedicated rayon pool sized for bounded parallel sort groups.
fn sort_pool_run<F: FnOnce() -> R + Send, R: Send>(threads: usize, f: F) -> R {
    // `par_chunks` inside a scope already bounds concurrency; running on a dedicated small pool
    // keeps at most `threads` workers inside sort_runs_parallel's group spawns.
    let n = threads.clamp(1, 10);
    if let Ok(pool) = rayon::ThreadPoolBuilder::new().num_threads(n).build() {
        pool.install(f)
    } else {
        f()
    }
}

/// Sort and write all dense partition tables as canonical v2 sorted `.rkdb` bytes to `file`
/// (a staging file handle from `AtomicFileWriter::duplicate_file_handle`).
///
/// Returns total file bytes written (`42 + 20 * kept_keys`).
pub fn write_sorted_dense_v2(
    file: &File,
    kmer_length: usize,
    canonical: bool,
    tables: Vec<LocalKmerCounts>,
    filter: &Option<CountFilter>,
    threads: usize,
) -> ProcessingResult<u64> {
    sort_pool_run(threads, move || {
        let tc0 = Instant::now();
        // Parallel compaction across partition tables (each worker compacts its own table arrays).
        let compacted_opts: Vec<_> = tables
            .into_par_iter()
            .map(|t| t.into_compacted_dense())
            .collect();
        if compacted_opts.iter().any(|c| c.is_none()) {
            return Err(ProcessingError::new(
                "write_sorted_dense_v2 called with wide table".to_string(),
            ));
        }
        let dense_compacted: Vec<_> = compacted_opts.into_iter().flatten().collect();
        COMPACT_NS.store(tc0.elapsed().as_nanos() as u64, Ordering::Relaxed);
        RSS_AFTER_COMPACT_KIB.store(crate::count::pipeline::current_rss_kib(), Ordering::Relaxed);
        let all_clean_u16 = dense_compacted
            .iter()
            .all(|c| c.overflow.is_empty() && c.extra.is_empty());

        if all_clean_u16 {
            let runs: Vec<(Vec<u64>, Vec<u16>)> = dense_compacted
                .into_par_iter()
                .map(|mut c| {
                    if let Some(f) = filter {
                        if f.min_count.is_some() || f.max_count.is_some() {
                            let mut w = 0usize;
                            for r in 0..c.keys.len() {
                                let cnt = c.counts[r] as u32;
                                if f.passes(cnt as u64) {
                                    c.keys[w] = c.keys[r];
                                    c.counts[w] = c.counts[r];
                                    w += 1;
                                }
                            }
                            c.keys.truncate(w);
                            c.counts.truncate(w);
                        }
                    }
                    (c.keys, c.counts)
                })
                .collect();
            return write_runs_sorted_v2(file, kmer_length, canonical, runs, threads);
        }

        // Overflow / extra side-map present: widen each compacted run's counts to exact `u32`.
        let runs_u32: Vec<(Vec<u64>, Vec<u32>)> = dense_compacted
            .into_par_iter()
            .map(|mut c| {
                let mut keys = Vec::with_capacity(c.len());
                let mut vals: Vec<u32> = Vec::with_capacity(c.len());
                for i in 0..c.keys.len() {
                    let v = c.count_at(i);
                    if filter.as_ref().map(|f| f.passes(v as u64)).unwrap_or(true) {
                        keys.push(c.keys[i]);
                        vals.push(v);
                    }
                }
                for (k, v) in c.extra.drain(..) {
                    if filter.as_ref().map(|f| f.passes(v as u64)).unwrap_or(true) {
                        keys.push(k);
                        vals.push(v);
                    }
                }
                c.keys.clear();
                (keys, vals)
            })
            .collect();
        write_runs_sorted_v2(file, kmer_length, canonical, runs_u32, threads)
    })
}

/// Write dense partition tables (`k <= 32`) as canonical RKDB v3 into `file` without a global
/// pair Vec, returning total file bytes (`header.file_size`).
pub fn write_sorted_dense_v3(
    file: &File,
    tables: Vec<LocalKmerCounts>,
    filter: &Option<CountFilter>,
    threads: usize,
    meta: crate::database::format_v3::V3Metadata,
) -> ProcessingResult<u64> {
    sort_pool_run(threads, move || {
        let tc0 = Instant::now();
        let compacted_opts: Vec<_> = tables
            .into_par_iter()
            .map(|t| t.into_compacted_dense())
            .collect();
        if compacted_opts.iter().any(|c| c.is_none()) {
            return Err(ProcessingError::new(
                "write_sorted_dense_v3 called with wide table".to_string(),
            ));
        }
        let dense_compacted: Vec<_> = compacted_opts.into_iter().flatten().collect();
        let compact_ns = tc0.elapsed().as_nanos() as u64;
        let kmer_length = meta.kmer_size;
        let canonical = meta.canonical;
        let all_clean_u16 = dense_compacted
            .iter()
            .all(|c| c.overflow.is_empty() && c.extra.is_empty());

        if all_clean_u16 {
            let mut runs: Vec<(Vec<u64>, Vec<u16>)> = dense_compacted
                .into_par_iter()
                .map(|mut c| {
                    if let Some(f) = filter {
                        if f.min_count.is_some() || f.max_count.is_some() {
                            let mut w = 0usize;
                            for r in 0..c.keys.len() {
                                let cnt = c.counts[r] as u32;
                                if f.passes(cnt as u64) {
                                    c.keys[w] = c.keys[r];
                                    c.counts[w] = c.counts[r];
                                    w += 1;
                                }
                            }
                            c.keys.truncate(w);
                            c.counts.truncate(w);
                        }
                    }
                    (c.keys, c.counts)
                })
                .collect();
            let ts0 = Instant::now();
            sort_pool_run(threads, || sort_runs_parallel(&mut runs, threads));
            let sort_ns = ts0.elapsed().as_nanos() as u64;
            let tm0 = Instant::now();
            let hdr = crate::database::format_v3::write_sorted_u64_runs_v3_to_file(
                file,
                kmer_length,
                canonical,
                meta,
                &runs,
                threads,
            )?;
            let merge_ns = tm0.elapsed().as_nanos() as u64;
            record_v3_stage_times(compact_ns, sort_ns, merge_ns);
            return Ok(hdr.file_size);
        }

        let mut runs_u32: Vec<(Vec<u64>, Vec<u32>)> = dense_compacted
            .into_par_iter()
            .map(|mut c| {
                let mut keys = Vec::with_capacity(c.len());
                let mut vals: Vec<u32> = Vec::with_capacity(c.len());
                for i in 0..c.keys.len() {
                    let v = c.count_at(i);
                    if filter.as_ref().map(|f| f.passes(v as u64)).unwrap_or(true) {
                        keys.push(c.keys[i]);
                        vals.push(v);
                    }
                }
                for (k, v) in c.extra.drain(..) {
                    if filter.as_ref().map(|f| f.passes(v as u64)).unwrap_or(true) {
                        keys.push(k);
                        vals.push(v);
                    }
                }
                c.keys.clear();
                (keys, vals)
            })
            .collect();
        let ts0 = Instant::now();
        sort_pool_run(threads, || sort_runs_parallel(&mut runs_u32, threads));
        let sort_ns = ts0.elapsed().as_nanos() as u64;
        let tm0 = Instant::now();
        let hdr = crate::database::format_v3::write_sorted_u64_runs_v3_to_file(
            file,
            kmer_length,
            canonical,
            meta,
            &runs_u32,
            threads,
        )?;
        let merge_ns = tm0.elapsed().as_nanos() as u64;
        record_v3_stage_times(compact_ns, sort_ns, merge_ns);
        Ok(hdr.file_size)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::OpenOptions;

    #[test]
    fn dense_v3_streaming_writer_matches_pair_reference() {
        // LocalKmerCounts partition tables hold disjoint key sets by construction.
        let mut t1 = LocalKmerCounts::new(31, true);
        let mut t2 = LocalKmerCounts::new(31, true);
        for i in 0..5_000u64 {
            let key = i.wrapping_mul(97_531) & ((1u64 << 62) - 1);
            if i % 2 == 0 {
                t1.increment(u128::from(key)).unwrap();
                if i % 10 == 0 {
                    t1.increment(u128::from(key)).unwrap();
                }
            } else {
                t2.add_count(u128::from(key), 70_000u32 + i as u32).unwrap();
            }
        }
        let mut expected_pairs: Vec<(u128, u64)> = Vec::new();
        for t in [&t1, &t2] {
            for (k, c) in t.iter() {
                expected_pairs.push((k, u64::from(c)));
            }
        }
        expected_pairs.sort_by_key(|p| p.0);
        let mut merged: Vec<(u128, u64)> = Vec::new();
        for (k, c) in expected_pairs {
            if let Some(last) = merged.last_mut() {
                if last.0 == k {
                    last.1 += c;
                    continue;
                }
            }
            merged.push((k, c));
        }

        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("out.rkdb");
        let f = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&p)
            .unwrap();
        let filter = Some(CountFilter::new(Some(2), None));
        let meta = crate::database::format_v3::V3Metadata::new(31, true).unwrap();
        let n_bytes = write_sorted_dense_v3(&f, vec![t1, t2], &filter, 4, meta.clone()).unwrap();
        drop(f);
        let filtered: Vec<(u128, u64)> = merged.into_iter().filter(|(_, c)| *c >= 2).collect();
        let expected =
            crate::database::format_v3::v3_bytes_from_sorted_pairs(31, true, meta, filtered)
                .unwrap();
        let actual = std::fs::read(&p).unwrap();
        assert_eq!(n_bytes as usize, expected.len());
        assert_eq!(actual, expected);
    }

    fn naive_sorted_bytes(
        k: usize,
        canonical: bool,
        mut pairs: Vec<(u64, u32)>,
        filter: &Option<CountFilter>,
    ) -> Vec<u8> {
        if let Some(f) = filter {
            pairs.retain(|(_, c)| f.passes(*c as u64));
        }
        pairs.sort_by_key(|p| p.0);
        let header = DatabaseHeader {
            magic: *DATABASE_MAGIC,
            version: DATABASE_VERSION,
            kmer_size: k as u8,
            total_kmers: pairs.len() as u64,
            sorted: true,
            data_offset: 42,
            index_offset: 0,
            canonical,
            unique_kmers: pairs.len() as u64,
            file_size: 0,
        };
        let mut out = Vec::with_capacity(42 + pairs.len() * 20);
        header.write_to(&mut out).unwrap();
        for (k, c) in pairs {
            out.extend_from_slice(&(k as u128).to_le_bytes());
            out.extend_from_slice(&c.to_le_bytes());
        }
        out
    }

    fn temp_file() -> (tempfile::TempDir, File, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.rkdb");
        let f = OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        (dir, f, path)
    }

    #[test]
    fn sort_runs_parallel_matches_expected_order() {
        let mut s = 12345u64;
        let mut runs: Vec<(Vec<u64>, Vec<u16>)> = Vec::new();
        for &n in &[0usize, 1, 2, 3, 7, 16, 63, 128, 511, 1000, 4097] {
            let mut keys: Vec<u64> = Vec::with_capacity(n);
            for _ in 0..n {
                s = s.wrapping_mul(6364136223846793005).wrapping_add(1);
                keys.push(s & ((1u64 << 62) - 1));
            }
            let vals: Vec<u16> = (0..n).map(|i| ((i * 37) % 1000) as u16).collect();
            runs.push((keys, vals));
        }
        sort_runs_parallel(&mut runs, 8);
        for (k, v) in &runs {
            for w in 1..k.len() {
                assert!(k[w - 1] < k[w], "run not strictly sorted by key");
            }
            assert_eq!(v.len(), k.len());
        }
        // Verify pairs preserved (count values matched to keys; distinct keys unambiguous).
        let mut one = vec![(vec![50u64, 10, 30, 20], vec![5u16, 1, 3, 2])];
        sort_runs_parallel(&mut one, 2);
        assert_eq!(one[0].0, vec![10, 20, 30, 50]);
        assert_eq!(one[0].1, vec![1, 2, 3, 5]);
    }

    #[test]
    fn sorted_write_matches_naive_bytes_random_and_filters() {
        for trial in 0..10usize {
            let k = [5usize, 21, 31, 32][trial % 4];
            let canonical = trial % 2 == 0;
            let threads = [1usize, 2, 5, 20][trial % 4];
            for filter in [
                None,
                Some(CountFilter {
                    min_count: Some(2),
                    max_count: None,
                }),
                Some(CountFilter {
                    min_count: None,
                    max_count: Some(5),
                }),
            ] {
                let mut tables: Vec<LocalKmerCounts> = (0..16)
                    .map(|_| LocalKmerCounts::new(k, canonical))
                    .collect();
                let min_seed = filter.as_ref().and_then(|f| f.min_count).unwrap_or(0);
                let mut s = (trial as u64 + 11) * 1234577 + min_seed;
                let key_mask = if k == 32 {
                    u64::MAX
                } else {
                    (1u64 << (2 * k)) - 1
                };
                for _ in 0..40_000u64 {
                    s = s
                        .wrapping_mul(6364136223846793005)
                        .wrapping_add(1442695040888963407);
                    let key = (s >> 5) & key_mask;
                    let p = crate::count::partition::partition_of(key as u128, tables.len());
                    tables[p].increment(key as u128).unwrap();
                }
                if trial % 3 == 0 {
                    let p = crate::count::partition::partition_of(999_999u128, tables.len());
                    tables[p].seed_count(999_999, 100_000);
                }
                let mut map = std::collections::HashMap::new();
                for t in &tables {
                    for (kk, cc) in t.iter() {
                        map.insert(kk, cc);
                    }
                }
                let oracle_pairs: Vec<(u64, u32)> =
                    map.into_iter().map(|(kk, cc)| (kk as u64, cc)).collect();
                let (_dir, file, path) = temp_file();
                let written =
                    write_sorted_dense_v2(&file, k, canonical, tables, &filter, threads).unwrap();
                drop(file);
                let got = std::fs::read(&path).unwrap();
                let want = naive_sorted_bytes(k, canonical, oracle_pairs, &filter);
                assert_eq!(written as usize, want.len(), "len mismatch trial {trial}");
                if got != want {
                    let pos = got
                        .iter()
                        .zip(want.iter())
                        .position(|(a, b)| a != b)
                        .unwrap_or(0);
                    let rec = pos.saturating_sub(42) / 20;
                    let off = 42 + rec * 20;
                    let gk = u128::from_le_bytes(got[off..off + 16].try_into().unwrap());
                    let gc = u32::from_le_bytes(got[off + 16..off + 20].try_into().unwrap());
                    let wk = u128::from_le_bytes(want[off..off + 16].try_into().unwrap());
                    let wc = u32::from_le_bytes(want[off + 16..off + 20].try_into().unwrap());
                    let prev_gk = if rec > 0 {
                        u128::from_le_bytes(got[off - 20..off - 4].try_into().unwrap())
                    } else {
                        0
                    };
                    panic!(
                        "byte mismatch trial {trial} filter {filter:?}: first diff byte {pos} (rec {rec}): got (key={gk}, count={gc}) prev_got_key={prev_gk} vs want (key={wk}, count={wc}); got_len={} want_len={}",
                        got.len(),
                        want.len()
                    );
                }
            }
        }
    }
}
