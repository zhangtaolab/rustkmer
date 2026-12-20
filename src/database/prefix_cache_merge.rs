//! True external sort merge implementation for large k-mer database merging

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use rayon::current_num_threads;
use rayon::prelude::*;

use crate::database::format::{KmerEntry, RKDatabase};
use crate::database::temp_lifecycle::create_merge_temp_subdir;
use crate::error::ProcessingResult;
use crate::kmer::canonical::canonical_kmer_u128;

/// On-disk size of one `KmerEntry` record: `u128` k-mer (16 B) + `u32` count
/// (4 B), little-endian — the `.rkdb` v2 layout written by
/// `KmerEntry::write_to` (`format.rs`).
///
/// Every `try_into().unwrap()` byte-slice conversion below reads exactly this
/// many bytes, so the assumption is stated once here instead of being spelled
/// as a bare `20` at eight separate call sites (`.planning/codebase/CONCERNS.md`
/// "Fragile Area: prefix_cache_merge.rs").
const RECORD_SIZE: usize = 20;

/// Decode the `(kmer, count)` record starting at `offset` in `buf`.
///
/// `buf[offset..offset + RECORD_SIZE]` is split by field width, not by a bare
/// literal, so `RECORD_SIZE` above is the single source of truth for the layout.
fn read_record_at(buf: &[u8], offset: usize) -> (u128, u32) {
    debug_assert!(offset + RECORD_SIZE <= buf.len());
    let kmer = u128::from_le_bytes(buf[offset..offset + 16].try_into().unwrap());
    let count = u32::from_le_bytes(buf[offset + 16..offset + RECORD_SIZE].try_into().unwrap());
    (kmer, count)
}

/// WR-04: the ONE place that decides whether a bucket's input shards are
/// released after its merge. The D-06 peak-disk optimization (release shards
/// as soon as a bucket succeeds) and the WR-04 recovery path (a FAILED
/// bucket's shards are the only copy of k-mers about to be lost, so they must
/// survive) are deliberately decided here together, so a future edit cannot
/// silently re-merge them the way the old "runs on the failure path too"
/// comment did.
fn should_remove_shards(result: &Result<(), anyhow::Error>, keep_intermediate: bool) -> bool {
    !keep_intermediate && result.is_ok()
}

pub struct ExternalSortMerger {
    pub prefix_bits: usize,
    pub num_buckets: usize,
    pub merge_buffer_mb: usize,
    /// Parent directory the merge temp subdir is created under.
    pub temp_dir: PathBuf,
    pub input_files: Vec<PathBuf>,
    pub kmer_size: usize,
    pub canonical: bool,
    pub total_kmers: u64,
    pub estimated_kmers_per_file: u64,
    pub num_threads: usize,
    pub merge_mode: String,
    pub keep_intermediate: bool,
    /// CR-03 (plan 03-14): set when `merge_prefix_buckets` returns `Err`
    /// (error_count > 0). `Drop` consults it so the failed buckets' shards —
    /// the recovery data the preservation log and the Err text promise —
    /// survive the merge's exit on the DEFAULT public path, not only under
    /// `--keep-intermediate`. Scoped to bucket failures only: split/
    /// concatenate failures keep the D-06 cleanup, with the startup TTL
    /// sweep as the backstop (see the set-site comment).
    preserve_on_failure: bool,
    /// D-06: the process-unique `rustkmer-merge-<rand>/` directory that owns
    /// every shard this merge writes.
    ///
    /// Holding the `TempDir` is the cleanup *guarantee*: its `Drop` removes the
    /// tree recursively on every unwind path (normal return, early `?` return,
    /// `panic = "unwind"`). `Option` so `Drop` can `take()` it when
    /// `keep_intermediate` asks for the shards to survive.
    merge_temp_subdir: Option<tempfile::TempDir>,
    /// D-06: every shard path this merge created, tracked so `Drop` can remove
    /// them explicitly before the `TempDir` removes the tree.
    shard_paths: Vec<PathBuf>,
    /// WR-04: total records the bucket-phase merge WRITERS emitted, summed
    /// from inside the rayon closure. Never derived from a merged file's
    /// on-disk size — that is the tautology this replaces. Compared against
    /// the records the concatenation actually copied; catches a zero-length
    /// or truncated merged bucket.
    merged_records_recorded: std::sync::atomic::AtomicU64,
    /// WR-04: prefixes the bucket phase declared non-empty and merged,
    /// inserted inside the rayon closure BEFORE any fallible work (so a
    /// bucket that then fails is still recorded). Compared against the
    /// prefixes the concatenation consumed; catches a merged file MISSING
    /// from disk at concatenation time. A `Mutex` because the closure runs
    /// on rayon workers and cannot take `&mut self`.
    non_empty_buckets_recorded: std::sync::Mutex<std::collections::BTreeSet<usize>>,
}

#[allow(dead_code)]
impl ExternalSortMerger {
    pub fn new(
        input_files: Vec<PathBuf>,
        temp_dir: PathBuf,
        merge_buffer_mb: usize,
        num_threads: usize,
        merge_mode: String,
        keep_intermediate: bool,
    ) -> ProcessingResult<Self> {
        let num_buckets = 1 << 8;

        // G2a / threat T-03-31: this constructor used to call
        // `RKDatabase::from_file_path` on the first input AND then on every
        // input again in the loop below — loading every input database twice,
        // and using the first one only for its header. Both now read 42 bytes
        // via `read_header_of`; the body is never touched.
        //
        // Note also that `read_record_at` above was already a plain
        // `u32::from_le_bytes` with no endianness heuristic: the prefix-cache
        // path never carried the `count_le`/`count_be` fallback that plan 03-07
        // deleted from `KmerEntry::read_from`. The reader, not this file, was
        // the outlier.
        let first_header = RKDatabase::read_header_of(&input_files[0])?;
        let kmer_size = first_header.kmer_size as usize;

        let mut canonical_modes = Vec::new();
        let mut kmer_sizes = Vec::new();

        for path in input_files.iter() {
            let header = RKDatabase::read_header_of(path)?;
            canonical_modes.push(header.canonical);
            kmer_sizes.push(header.kmer_size as usize);
        }

        if kmer_sizes.iter().any(|&k| k != kmer_sizes[0]) {
            return Err(crate::error::ProcessingError::new(format!(
                "K-mer size mismatch: found sizes {:?}",
                kmer_sizes
            )));
        }

        let mut has_canonical = false;
        for &mode in &canonical_modes {
            if mode {
                has_canonical = true;
            }
        }

        let final_canonical = has_canonical;
        let total_kmers = first_header.total_kmers;

        // D-06: every shard this merge writes lives under its own
        // `rustkmer-merge-<rand>/` subdir instead of loose in the shared
        // `temp_dir`. Two consequences, both load-bearing:
        //   - the `TempDir` gives RAII cleanup on every unwind path, and
        //   - an orphan left by a SIGKILL / `panic = "abort"` / power loss is
        //     unambiguously identifiable, so the next merge can sweep it.
        // If this fails, the merger is never constructed, so nothing to clean up.
        let merge_temp_subdir = create_merge_temp_subdir(&temp_dir)?;

        Ok(Self {
            prefix_bits: 8,
            num_buckets,
            merge_buffer_mb,
            temp_dir,
            input_files,
            kmer_size,
            canonical: final_canonical,
            total_kmers,
            estimated_kmers_per_file: total_kmers,
            num_threads,
            merge_mode,
            keep_intermediate,
            preserve_on_failure: false,
            merge_temp_subdir: Some(merge_temp_subdir),
            shard_paths: Vec::new(),
            merged_records_recorded: std::sync::atomic::AtomicU64::new(0),
            non_empty_buckets_recorded: std::sync::Mutex::new(std::collections::BTreeSet::new()),
        })
    }

    /// D-06: the directory this merge's shards are written into.
    ///
    /// Falls back to the parent `temp_dir` only in the degenerate state where
    /// the `TempDir` was already taken by `keep_intermediate`, which can only
    /// happen during `Drop` (after the merge has finished).
    fn shard_dir(&self) -> &Path {
        match self.merge_temp_subdir.as_ref() {
            Some(dir) => dir.path(),
            None => self.temp_dir.as_path(),
        }
    }

    /// The process-unique merge temp subdir, or `None` once it has been taken.
    ///
    /// Exposed so tests can observe *where* a merge's shards live without
    /// reaching into private state.
    pub fn merge_temp_subdir_path(&self) -> Option<&Path> {
        self.merge_temp_subdir.as_ref().map(|dir| dir.path())
    }

    pub fn external_sort_merge(&mut self, output_path: &Path) -> ProcessingResult<()> {
        let total_start = Instant::now();

        log::info!("\n🚀 Starting external sort merge");
        log::info!("   Input files: {}", self.input_files.len());
        log::info!("   Total k-mers: {} M", self.total_kmers / 1_000_000);
        log::info!("   Canonical mode: {}", self.canonical);
        log::info!("   Prefix bucket count: {}", self.num_buckets);

        let phase1_start = Instant::now();
        self.split_files_by_prefix()?;
        let phase1_time = phase1_start.elapsed();

        let phase2_start = Instant::now();
        self.merge_prefix_buckets()?;
        let phase2_time = phase2_start.elapsed();

        let phase3_start = Instant::now();
        self.concatenate_final_output(output_path)?;
        let phase3_time = phase3_start.elapsed();

        let total_time = total_start.elapsed();

        log::info!("\n📊 Merge complete!");
        log::info!("   Total time: {:.1}s", total_time.as_secs_f64());
        log::info!("   Phase 1 (bucketing): {:.1}s", phase1_time.as_secs_f64());
        log::info!("   Phase 2 (merge): {:.1}s", phase2_time.as_secs_f64());
        log::info!(
            "   Phase 3 (concatenate): {:.1}s",
            phase3_time.as_secs_f64()
        );
        log::info!("   Output file: {:?}", output_path);

        Ok(())
    }

    fn split_files_by_prefix(&mut self) -> ProcessingResult<()> {
        log::info!("\n📦 Phase 1 - data bucketing (by first 4 bases)");

        let num_files = self.input_files.len();
        log::info!("   Input file count: {}", num_files);

        let num_workers = current_num_threads();
        log::info!(
            "   Using {} worker threads for parallel bucketing",
            num_workers.min(num_files)
        );

        let start_time = Instant::now();

        let temp_files: Vec<Vec<PathBuf>> = (0..num_files)
            .map(|file_idx| {
                (0..self.num_buckets)
                    .map(|prefix| {
                        let dna = Self::prefix_to_dna(prefix);
                        self.shard_dir()
                            .join(format!("ext_sort_{}_file_{:03}.tmp", dna, file_idx))
                    })
                    .collect()
            })
            .collect();

        // D-06: register every path the merge could write so `Drop` can remove
        // it on any exit. Paths that were never created are harmless —
        // `remove_file` on a missing file is a no-op.
        self.shard_paths
            .extend(temp_files.iter().flatten().cloned());

        log::info!("");

        const BATCH_SIZE: usize = 10_000;
        let mut total_kmers = 0u64;

        for (file_idx, input_path) in self.input_files.iter().enumerate() {
            let file_name = input_path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            let mut file_kmers = 0u64;

            let mut bucket_buffers: Vec<Vec<u8>> = vec![Vec::new(); self.num_buckets];
            let stream_iter = crate::database::DatabaseStreamIterator::new(input_path, 500_000)?;

            for chunk_result in stream_iter {
                let chunk = chunk_result?;
                for entry in chunk {
                    // CR-02: when any input is canonical the output header
                    // promises canonical k-mers (format.rs:1799, "Mixed
                    // canonical modes detected - converting all to canonical
                    // mode"). Canonicalize ONCE and use that value for BOTH
                    // the bucket prefix AND the written record. The old code
                    // bucketed by the canonical prefix but WROTE the raw
                    // k-mer, so the two orientations of one k-mer survived
                    // the per-bucket dedup as distinct raw keys — a
                    // mislabeled, double-counted output under canonical=true.
                    // Canonical shards put both orientations in ONE bucket,
                    // where the existing per-bucket dedup collapses them
                    // with summed counts. Pure-raw merges (canonical=false)
                    // are unchanged: raw bucket, raw write.
                    let stored = if self.canonical {
                        canonical_kmer_u128(entry.kmer, self.kmer_size).unwrap_or(entry.kmer)
                    } else {
                        entry.kmer
                    };

                    let prefix = self.get_prefix_4mer(stored);

                    // WR-04: no bounds guard is needed here. get_prefix_4mer
                    // returns `kmer & 0xFF` (0..=255) and num_buckets is
                    // hardcoded `1 << 8` = 256 (prefix_bits: 8), so
                    // `prefix < self.num_buckets` held for EVERY possible
                    // input — an impossible-state guard whose else-less
                    // branch could only ever silently drop records if
                    // num_buckets became configurable. The invariant is
                    // arithmetic, not a trust boundary. If bucket granularity
                    // is ever made configurable (MINIM-03, v2), an
                    // out-of-range prefix MUST return an explicit error,
                    // never a silent drop.
                    bucket_buffers[prefix].extend_from_slice(&stored.to_le_bytes());
                    bucket_buffers[prefix].extend_from_slice(&entry.count.to_le_bytes());
                    file_kmers += 1;

                    if bucket_buffers[prefix].len() >= BATCH_SIZE * RECORD_SIZE {
                        let temp_file_path = &temp_files[file_idx][prefix];
                        Self::write_buffer_sync(temp_file_path, &bucket_buffers[prefix])?;
                        bucket_buffers[prefix].clear();
                    }
                }
            }

            for prefix in 0..self.num_buckets {
                if !bucket_buffers[prefix].is_empty() {
                    let temp_file_path = &temp_files[file_idx][prefix];
                    Self::write_buffer_sync(temp_file_path, &bucket_buffers[prefix])?;
                    bucket_buffers[prefix].clear();
                }
            }

            total_kmers += file_kmers;
            let file_elapsed = start_time.elapsed();
            let speed = if file_elapsed.as_secs_f64() > 0.0 {
                file_kmers as f64 / file_elapsed.as_secs_f64() / 1_000_000.0
            } else {
                0.0
            };

            log::info!(
                "   ✓ {}: {} M k-mers @ {:.1} M/s",
                file_name,
                file_kmers / 1_000_000,
                speed
            );
        }

        let phase_time = start_time.elapsed();
        let speed = if phase_time.as_secs_f64() > 0.0 {
            total_kmers as f64 / phase_time.as_secs_f64() / 1_000_000.0
        } else {
            0.0
        };

        log::info!(
            "   ✅ Bucketing complete: {} M k-mers @ {:.1} M/s (took {:.1}s)",
            total_kmers / 1_000_000,
            speed,
            phase_time.as_secs_f64()
        );

        Ok(())
    }

    fn write_buffer_sync(file_path: &Path, data: &[u8]) -> ProcessingResult<()> {
        use std::fs::OpenOptions;
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(file_path)?;
        file.write_all(data)?;
        Ok(())
    }

    fn merge_prefix_buckets(&mut self) -> ProcessingResult<()> {
        log::info!("\n🔄 Phase 2 - prefix bucket merge");

        let start_time = Instant::now();

        let mut non_empty_prefixes = Vec::new();
        let mut prefix_file_map: std::collections::HashMap<usize, Vec<(PathBuf, u64)>> =
            std::collections::HashMap::new();

        for prefix in 0..self.num_buckets {
            let mut prefix_files = Vec::new();
            for file_idx in 0..self.input_files.len() {
                let dna = Self::prefix_to_dna(prefix);
                let temp_file_path = self
                    .shard_dir()
                    .join(format!("ext_sort_{}_file_{:03}.tmp", dna, file_idx));
                if temp_file_path.exists() {
                    if let Ok(metadata) = std::fs::metadata(&temp_file_path) {
                        if metadata.len() > 0 {
                            prefix_files.push((temp_file_path, metadata.len()));
                        }
                    }
                }
            }
            if !prefix_files.is_empty() {
                non_empty_prefixes.push(prefix);
                prefix_file_map.insert(prefix, prefix_files);
            }
        }

        let non_empty_count = non_empty_prefixes.len();
        log::info!(
            "   Non-empty prefixes: {}/{}",
            non_empty_count,
            self.num_buckets
        );

        let num_workers = rayon::current_num_threads();
        log::info!(
            "   Using {} worker threads for parallel processing",
            num_workers
        );

        let start_parallel = Instant::now();

        // Capture what the rayon closure needs by value. Reading `self` from
        // inside the closure would force `ExternalSortMerger: Sync` and borrow
        // the whole merger across the parallel section.
        let shard_dir = self.shard_dir().to_path_buf();
        let merge_buffer_mb = self.merge_buffer_mb;
        let keep_intermediate = self.keep_intermediate;

        let temp_dir_arc = std::sync::Arc::new(shard_dir);
        let merge_mode_arc = std::sync::Arc::new(self.merge_mode.clone());
        let completed_count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let prefix_file_map_arc = std::sync::Arc::new(prefix_file_map);
        // WR-04: the two integrity signals live on the merger so
        // `concatenate_final_output(&self)` can read them after the fan-out
        // (`non_empty_prefixes` itself is consumed by `into_par_iter()`).
        // Only these two Sync fields are borrowed into the closure — never
        // `self` as a whole, for the reason stated above.
        let merged_records_recorded = &self.merged_records_recorded;
        let non_empty_buckets_recorded = &self.non_empty_buckets_recorded;

        let results: Vec<Result<(), String>> = non_empty_prefixes
            .into_par_iter()
            .map(|prefix| {
                // WR-04: declare this bucket non-empty BEFORE any fallible
                // work, so a bucket whose merge then FAILS is still recorded
                // as "declared non-empty" — that is what lets the set
                // comparison in concatenate_final_output catch a failed or
                // deleted bucket's merged file.
                non_empty_buckets_recorded
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(prefix);
                let completed = completed_count.clone();
                let temp_dir = temp_dir_arc.clone();
                let prefix_files = prefix_file_map_arc
                    .get(&prefix)
                    .expect("Prefix not found in map")
                    .clone();
                let files_to_delete: Vec<PathBuf> =
                    prefix_files.iter().map(|(p, _)| p.clone()).collect();
                let dna = Self::prefix_to_dna(prefix);
                let output_file = temp_dir.join(format!("ext_sort_{}_merged.tmp", dna));
                let merge_mode = merge_mode_arc.as_str();

                let total_size: usize = prefix_files.iter().map(|(_, s)| *s as usize).sum();

                // WR-04: each merge step returns the number of records its
                // WRITER emitted — known without ever reading the output file
                // back, which is what keeps the integrity comparison honest.
                let merge_outcome: Result<u64, anyhow::Error> = if merge_mode == "streaming" {
                    Self::merge_single_prefix_streaming(prefix_files, &output_file)
                } else if merge_mode == "memory" {
                    Self::merge_single_prefix_hashmap(prefix_files, &output_file)
                } else {
                    let threshold = merge_buffer_mb * 1_000_000;
                    if total_size <= threshold {
                        Self::merge_single_prefix_hashmap(prefix_files, &output_file)
                    } else {
                        Self::merge_single_prefix_streaming(prefix_files, &output_file)
                    }
                };
                let emitted_records = match &merge_outcome {
                    Ok(n) => *n,
                    Err(_) => 0,
                };
                merged_records_recorded
                    .fetch_add(emitted_records, std::sync::atomic::Ordering::SeqCst);
                let result: Result<(), anyhow::Error> = merge_outcome.map(|_| ());

                // WR-04 corrected rule (replaces "this is only a peak-disk
                // optimization, so it runs on the failure path too" — that
                // reasoning destroyed the recovery path): a SUCCESSFUL bucket
                // releases its shards to keep peak disk down (the D-06
                // optimization); a FAILED bucket KEEPS them, because they are
                // the only copy of k-mers that are about to be lost and the
                // operator needs them to recover or retry.
                if should_remove_shards(&result, keep_intermediate) {
                    for temp_file in &files_to_delete {
                        let _ = std::fs::remove_file(temp_file);
                    }
                } else if result.is_err() {
                    log::error!(
                        "   ❌ Bucket {} failed: PRESERVING {} shard file(s) for recovery: {}",
                        dna,
                        files_to_delete.len(),
                        files_to_delete
                            .iter()
                            .map(|p| p.display().to_string())
                            .collect::<Vec<_>>()
                            .join(", ")
                    );
                }

                let done = completed.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                if result.is_ok() {
                    log::info!(
                        "   ✅ Processed: {} | {} records | progress: {}/{} ({:.1}%)",
                        dna,
                        emitted_records,
                        done,
                        non_empty_count,
                        done as f64 / non_empty_count as f64 * 100.0
                    );
                } else {
                    log::error!(
                        "   ❌ Processing failed: {} | error: {}",
                        dna,
                        result.as_ref().err().unwrap()
                    );
                }

                if done.is_multiple_of(10) || done == non_empty_count {
                    let elapsed = start_parallel.elapsed();
                    let eta = if done > 0 && elapsed.as_secs_f64() > 0.0 {
                        let per_prefix = elapsed.as_secs_f64() / done as f64;
                        (non_empty_count - done) as f64 * per_prefix
                    } else {
                        0.0
                    };
                    log::info!(
                        "   📊 Summary: {}/{} ({:.1}%) elapsed {:.1}s ETA {:.0}s   \r",
                        done,
                        non_empty_count,
                        done as f64 / non_empty_count as f64 * 100.0,
                        elapsed.as_secs_f64(),
                        eta
                    );
                    let _ = std::io::stdout().flush();
                }

                result.map_err(|e| e.to_string())
            })
            .collect();

        log::info!("");
        let _ = std::io::stdout().flush();

        let phase_time = start_time.elapsed();
        let parallel_time = start_parallel.elapsed();
        let speed_per_prefix = if non_empty_count > 0 {
            parallel_time.as_secs_f64() / non_empty_count as f64
        } else {
            0.0
        };

        let mut error_count = 0;
        for result in results {
            if let Err(e) = result {
                log::error!("   error: {}", e);
                error_count += 1;
            }
        }

        if error_count == 0 {
            log::info!(
                "   ✅ Merge complete: {} prefix buckets (took {:.1}s, {:.2}s per bucket)",
                non_empty_count,
                phase_time.as_secs_f64(),
                speed_per_prefix
            );
        } else {
            log::info!(
                "   ⚠️ Merge complete: {} prefix buckets, {} errors (took {:.1}s)",
                non_empty_count - error_count,
                error_count,
                phase_time.as_secs_f64()
            );
        }

        if error_count > 0 {
            // WR-04 behaviour change: a merge that previously "succeeded"
            // partially now fails loudly, so concatenate_final_output never
            // writes a partial .rkdb whose header reflects only the buckets
            // that happened to succeed. deferred-items.md deferred exactly
            // this decision ("return Err when error_count > 0, after the
            // loop") because it changes merge OUTCOMES — which is why it
            // belongs in this gap-closure plan rather than in 03-02's
            // cleanup-only scope. The failed buckets' shards were preserved
            // above and their paths logged, so the lost k-mers stay
            // recoverable.
            //
            // CR-03 (plan 03-14): make that preservation promise TRUE on the
            // default path. Without this flag, `Drop` deletes every shard
            // and closes the TempDir the moment this Err propagates out of
            // the public to-path route (`?` drops the merger at function
            // exit) — the recovery data the log and the Err text promise
            // would be destroyed one line later. `Drop` now `keep()`-s the
            // subdir when this flag is set, exactly like --keep-intermediate.
            //
            // Scope decision: ONLY the bucket-failure promise sets this flag.
            // Split/concatenate failures keep the D-06 delete-on-exit cleanup
            // (their artifacts are not the promised recovery shards); the
            // startup TTL sweep is the backstop for any leak, and it already
            // bounds the accumulation of kept dirs (threat T-03-05 accepted).
            self.preserve_on_failure = true;
            return Err(crate::error::ProcessingError::new(format!(
                "Prefix bucket merge failed: {} of {} non-empty buckets failed. \
                 Their shard files are preserved under '{}' (paths logged above) \
                 for recovery; no partial .rkdb is written.",
                error_count,
                non_empty_count,
                self.shard_dir().display()
            )));
        }

        Ok(())
    }

    /// Returns the number of records WRITTEN to `output_path` (WR-04: the
    /// bucket-phase integrity counter is fed from the writer's own count,
    /// never from the output file's on-disk size).
    fn merge_single_prefix_hashmap(
        files: Vec<(PathBuf, u64)>,
        output_path: &Path,
    ) -> Result<u64, anyhow::Error> {
        use std::collections::HashMap;
        use std::io::BufReader;

        log::info!("   Using in-memory merge mode");

        // Compute total size
        let total_size: u64 = files.iter().map(|(_, s)| *s).sum();
        let total_kmers = total_size / RECORD_SIZE as u64;

        log::info!("   Input files: {}", files.len());
        log::info!(
            "   Total data: {:.1} MB ({} k-mers)",
            total_size as f64 / 1024.0 / 1024.0,
            total_kmers
        );

        // Check available memory
        if let Ok(mem_info) = sys_info::mem_info() {
            let avail_mem_mb = mem_info.avail as f64 / 1024.0 / 1024.0;
            let required_mem_mb = total_size as f64 / 1024.0 / 1024.0 * 3.0; // account for HashMap overhead

            log::info!("   Available memory: {:.1} MB", avail_mem_mb);
            log::info!("   Estimated required: {:.1} MB", required_mem_mb);

            if required_mem_mb > avail_mem_mb {
                log::warn!("   ⚠️  Warning: estimated memory exceeds available memory!");
                log::warn!("   Suggestion: use --merge-mode streaming");
            }
        }

        let mut kmer_counts: HashMap<u128, u32> = HashMap::new();
        kmer_counts.reserve((total_kmers as usize).min(100_000_000));

        let start_time = std::time::Instant::now();
        let mut processed_kmers = 0u64;

        for (idx, (file_path, file_size)) in files.iter().enumerate() {
            let file_start = std::time::Instant::now();

            // 检查内存使用
            if idx > 0 && idx % 5 == 0 {
                if let Ok(mem_info) = sys_info::mem_info() {
                    log::info!(
                        "   Progress: {}/{} | processed {} M k-mers | available memory: {:.1} MB",
                        idx,
                        files.len(),
                        processed_kmers / 1_000_000,
                        mem_info.avail as f64 / 1024.0 / 1024.0
                    );
                }
            }

            let file = File::open(file_path).map_err(|e| {
                anyhow::anyhow!("Failed to open file {}: {}", file_path.display(), e)
            })?;

            let mut reader = BufReader::with_capacity(1_000_000, file);
            let mut buffer = Vec::new();

            reader.read_to_end(&mut buffer).map_err(|e| {
                anyhow::anyhow!("Failed to read file {}: {}", file_path.display(), e)
            })?;

            let mut offset = 0usize;
            while offset + RECORD_SIZE <= buffer.len() {
                let (kmer, count) = read_record_at(&buffer, offset);
                // IN-05: saturate at u32::MAX, identical to the in-memory
                // route (format.rs:1518), the streaming iterator
                // (streaming_merge.rs:509), and the per-bucket streaming
                // folds (03-12). Plain `+=` panicked in debug / wrapped in
                // release past the ceiling while the other routes saturate.
                let entry = kmer_counts.entry(kmer).or_insert(0);
                *entry = entry.saturating_add(count);
                offset += RECORD_SIZE;
                processed_kmers += 1;
            }

            let file_elapsed = file_start.elapsed();
            let speed = if file_elapsed.as_secs_f64() > 0.0 {
                (*file_size as f64 / 1024.0 / 1024.0) / file_elapsed.as_secs_f64()
            } else {
                0.0
            };

            log::info!(
                "   ✓ file {}: {:.1} MB @ {:.1} MB/s",
                idx + 1,
                *file_size as f64 / 1024.0 / 1024.0,
                speed
            );
        }

        // Check final memory usage
        if let Ok(mem_info) = sys_info::mem_info() {
            log::info!(
                "   Merge complete: {} unique k-mers | available memory: {:.1} MB",
                kmer_counts.len(),
                mem_info.avail as f64 / 1024.0 / 1024.0
            );
        }

        log::info!("   Sorting...");
        let sort_start = std::time::Instant::now();

        let mut sorted_kmers: Vec<(u128, u32)> = kmer_counts.into_iter().collect();
        sorted_kmers.sort_by_key(|(k, _)| *k);

        let sort_time = sort_start.elapsed();
        log::info!("   Sort complete: took {:.1}s", sort_time.as_secs_f64());

        log::info!("   Writing output file...");
        let mut output_file = File::create(output_path).map_err(|e| {
            anyhow::anyhow!(
                "Failed to create output file {}: {}",
                output_path.display(),
                e
            )
        })?;

        for (kmer, count) in &sorted_kmers {
            output_file.write_all(&kmer.to_le_bytes())?;
            output_file.write_all(&count.to_le_bytes())?;
        }
        output_file
            .sync_all()
            .map_err(|e| anyhow::anyhow!("Failed to sync file {}: {}", output_path.display(), e))?;

        let total_time = start_time.elapsed();
        log::info!("   Done: total time {:.1}s", total_time.as_secs_f64());

        Ok(sorted_kmers.len() as u64)
    }

    /// Returns the number of records WRITTEN to `output_path` (WR-04: see
    /// `merge_single_prefix_hashmap`).
    fn merge_single_prefix_streaming(
        files: Vec<(PathBuf, u64)>,
        output_path: &Path,
    ) -> Result<u64, anyhow::Error> {
        use std::cmp::Ordering;
        use std::collections::BinaryHeap;

        #[derive(Debug)]
        struct HeapEntry {
            kmer: u128,
            count: u32,
            file_idx: usize,
        }

        impl PartialEq for HeapEntry {
            fn eq(&self, other: &Self) -> bool {
                self.kmer == other.kmer
            }
        }

        impl Eq for HeapEntry {}

        impl PartialOrd for HeapEntry {
            fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
                Some(self.cmp(other))
            }
        }

        impl Ord for HeapEntry {
            fn cmp(&self, other: &Self) -> Ordering {
                other.kmer.cmp(&self.kmer)
            }
        }

        const BATCH_READ: usize = 100_000;

        let mut file_states: Vec<(std::io::BufReader<File>, Vec<u8>, Vec<KmerEntry>)> = Vec::new();
        let mut heap: BinaryHeap<HeapEntry> = BinaryHeap::new();

        for (idx, (file_path, _)) in files.iter().enumerate() {
            let file = File::open(file_path)?;
            let reader = std::io::BufReader::new(file);
            let data = Vec::with_capacity(BATCH_READ * RECORD_SIZE);
            let entries = Vec::new();
            file_states.push((reader, data, entries));

            let first_entries = Self::read_batch_from_file_sync(&mut file_states[idx])?;
            if let Some(entry) = first_entries.first() {
                heap.push(HeapEntry {
                    kmer: entry.kmer,
                    count: entry.count,
                    file_idx: idx,
                });
                file_states[idx].2 = first_entries;
            }
        }

        let mut output_file = File::create(output_path)?;
        let mut current_kmer: Option<u128> = None;
        let mut current_count = 0u32;
        // WR-04: records this writer emits, counted at the write sites.
        let mut records_emitted = 0u64;

        while let Some(top) = heap.pop() {
            if let Some(kmer) = current_kmer {
                if kmer == top.kmer {
                    // IN-05: saturate at the u32 ceiling exactly like the
                    // in-memory route (format.rs:1518) and the streaming
                    // iterator (streaming_merge.rs:509), so the routes cannot
                    // diverge (debug panic / release wrap) on extreme counts.
                    current_count = current_count.saturating_add(top.count);
                } else {
                    output_file.write_all(&kmer.to_le_bytes())?;
                    output_file.write_all(&current_count.to_le_bytes())?;
                    records_emitted += 1;
                    current_kmer = Some(top.kmer);
                    current_count = top.count;
                }
            } else {
                current_kmer = Some(top.kmer);
                current_count = top.count;
            }

            file_states[top.file_idx].2.remove(0);

            if file_states[top.file_idx].2.is_empty() {
                let new_entries = Self::read_batch_from_file_sync(&mut file_states[top.file_idx])?;
                if !new_entries.is_empty() {
                    file_states[top.file_idx].2 = new_entries;
                    let first_entry = &file_states[top.file_idx].2[0];
                    if current_kmer == Some(first_entry.kmer) {
                        // IN-05: saturating parity with format.rs:1518 /
                        // streaming_merge.rs:509.
                        current_count = current_count.saturating_add(first_entry.count);
                    } else {
                        heap.push(HeapEntry {
                            kmer: first_entry.kmer,
                            count: first_entry.count,
                            file_idx: top.file_idx,
                        });
                    }
                }
            } else {
                let first_entry = &file_states[top.file_idx].2[0];
                if current_kmer == Some(first_entry.kmer) {
                    // IN-05: saturating parity with format.rs:1518 /
                    // streaming_merge.rs:509.
                    current_count = current_count.saturating_add(first_entry.count);
                } else {
                    heap.push(HeapEntry {
                        kmer: first_entry.kmer,
                        count: first_entry.count,
                        file_idx: top.file_idx,
                    });
                }
            }
        }

        if let Some(kmer) = current_kmer {
            output_file.write_all(&kmer.to_le_bytes())?;
            output_file.write_all(&current_count.to_le_bytes())?;
            records_emitted += 1;
        }
        output_file.sync_all()?;

        Ok(records_emitted)
    }

    fn read_entries_from_file_sync(path: impl AsRef<Path>) -> ProcessingResult<Vec<KmerEntry>> {
        let mut file = File::open(path)?;
        let mut data = Vec::new();
        file.read_to_end(&mut data)?;

        let mut entries = Vec::new();
        let mut offset = 0usize;

        while offset + RECORD_SIZE <= data.len() {
            let (kmer, count) = read_record_at(&data, offset);
            entries.push(KmerEntry::new(kmer, count));
            offset += RECORD_SIZE;
        }

        Ok(entries)
    }

    fn read_batch_from_file_sync(
        file_state: &mut (std::io::BufReader<File>, Vec<u8>, Vec<KmerEntry>),
    ) -> ProcessingResult<Vec<KmerEntry>> {
        const BATCH_BYTES: u64 = 4_000_000;
        let (reader, data, _) = &mut *file_state;
        // CR-01 invariant: `data` may already hold a partial-record tail
        // carried from the previous call. Only whole records are drained
        // below, so the BufReader's advanced position and the retained tail
        // stay aligned. The old `data.clear()` discarded the tail while the
        // reader had already advanced past it, desynchronizing every later
        // record — exactly CR-01.

        let mut bytes_read = 0u64;
        let mut hit_eof = false;
        let mut buffer = [0u8; 8192];

        // Budget counts NEW bytes only; a carried tail is not charged again.
        while bytes_read < BATCH_BYTES {
            match reader.read(&mut buffer) {
                Ok(0) => {
                    hit_eof = true;
                    break;
                }
                Ok(n) => {
                    data.extend_from_slice(&buffer[..n]);
                    bytes_read += n as u64;
                }
                // A read failure is damage, not a clean end-of-batch: retry
                // only Interrupted, propagate everything else (the old
                // `Err(_) => break` swallowed it as a short read).
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    return Err(crate::error::ProcessingError::io_error(format!(
                        "Failed to read shard batch: {}",
                        e
                    )));
                }
            }
        }

        // Parse only whole records; the partial tail (0..19 bytes) REMAINS in
        // `data` for the next call.
        let complete = data.len() / RECORD_SIZE * RECORD_SIZE;
        let mut entries = Vec::new();
        let mut offset = 0usize;
        while offset < complete {
            let (kmer, count) = read_record_at(data, offset);
            entries.push(KmerEntry::new(kmer, count));
            offset += RECORD_SIZE;
        }
        data.drain(..complete);

        // Fail closed: a shard that ends mid-record is damage, not a short
        // read. The caller's bucket-failure path (03-11) preserves and names
        // the shard so the operator can recover.
        if hit_eof && !data.is_empty() {
            return Err(crate::error::ProcessingError::new(format!(
                "Shard ended mid-record: {} trailing bytes are not a whole {}-byte record",
                data.len(),
                RECORD_SIZE
            )));
        }

        Ok(entries)
    }

    fn get_prefix_4mer(&self, kmer: u128) -> usize {
        let prefix_bits = kmer & 0xFF;
        prefix_bits as usize
    }

    fn concatenate_final_output(&self, output_path: &Path) -> ProcessingResult<()> {
        use std::io::{BufWriter, Write};

        log::info!("\n📦 Phase 3 - final concatenation (using RKDB standard format)");

        let start_time = Instant::now();

        // Monitor memory usage
        if let Ok(mem_info) = sys_info::mem_info() {
            log::info!(
                "   Current memory usage: {:.1} GB / {:.1} GB (available {:.1} GB)",
                (mem_info.total - mem_info.avail) as f64 / 1024.0 / 1024.0 / 1024.0,
                mem_info.total as f64 / 1024.0 / 1024.0 / 1024.0,
                mem_info.avail as f64 / 1024.0 / 1024.0 / 1024.0
            );
        }

        let temp_data_file = self.shard_dir().join("ext_sort_final_data.tmp");
        let mut temp_file = File::create(&temp_data_file)?;
        let mut data_size = 0u64;
        let mut total_kmers_in_files = 0u64;
        // WR-04: prefixes the concatenation actually consumed. Pushed at the
        // TOP of the bucket loop for every prefix whose merged file exists —
        // including the zero-length ones that are `continue`d below, which is
        // precisely why the set comparison does NOT catch the zero-length
        // case (that is merged_records_recorded's job).
        let mut buckets_seen: std::collections::BTreeSet<usize> = std::collections::BTreeSet::new();
        // WR-08: ONE fixed-size block, reused for every bucket — the same
        // RECORD_SIZE * 100_000 convention as the final write below, so no
        // allocation ever scales with the size of the largest bucket.
        let mut block = vec![0u8; RECORD_SIZE * 100_000];

        for prefix in 0..self.num_buckets {
            let dna = Self::prefix_to_dna(prefix);
            let prefix_file = self
                .shard_dir()
                .join(format!("ext_sort_{}_merged.tmp", dna));

            if prefix_file.exists() {
                buckets_seen.insert(prefix);
                let file_size = std::fs::metadata(&prefix_file)?.len();

                if file_size == 0 {
                    log::warn!("   ⚠️ empty file: {}", dna);
                    let _ = std::fs::remove_file(&prefix_file);
                    continue;
                }

                let kmers_in_file = file_size / RECORD_SIZE as u64;
                total_kmers_in_files += kmers_in_file;

                let mut input_file = File::open(&prefix_file)?;
                // WR-08: copy in fixed-size blocks instead of read_to_end, so
                // peak memory is one block rather than the largest bucket.
                // data_size accumulates the bytes ACTUALLY written — the
                // integrity comparison and the file_size header derive from it.
                loop {
                    match input_file.read(&mut block) {
                        Ok(0) => break,
                        Ok(n) => {
                            temp_file.write_all(&block[..n])?;
                            data_size += n as u64;
                        }
                        Err(e) => {
                            return Err(crate::error::ProcessingError::new(format!(
                                "Failed to read merged bucket {}: {}",
                                prefix_file.display(),
                                e
                            )));
                        }
                    }
                }

                if !self.keep_intermediate {
                    let _ = std::fs::remove_file(&prefix_file);
                }

                // Report progress and memory after each file
                let processed = prefix + 1;
                if processed % 16 == 0 || processed == self.num_buckets {
                    if let Ok(mem_info) = sys_info::mem_info() {
                        log::info!(
                            "   Progress: {}/{} | data: {:.1} MB | k-mers: {} M | available memory: {:.1} MB",
                            processed,
                            self.num_buckets,
                            data_size as f64 / 1024.0 / 1024.0,
                            total_kmers_in_files / 1_000_000,
                            mem_info.avail as f64 / 1024.0 / 1024.0
                        );
                    }
                }
            }
        }
        temp_file.sync_all()?;
        drop(temp_file);

        let total_kmers = data_size / RECORD_SIZE as u64;

        log::info!(
            "   Writing RKDB format, {} M k-mers total...",
            total_kmers / 1_000_000
        );
        log::info!(
            "   Counted from files: {} M k-mers",
            total_kmers_in_files / 1_000_000
        );

        // WR-04: the old `total_kmers != total_kmers_in_files` comparison
        // could NEVER fire — both sides were derived from the SAME merged
        // bucket files (data_size from the bytes copied, total_kmers_in_files
        // from metadata().len() on those same files), and a zero-length
        // bucket was `continue`d before contributing to either side. Do not
        // restore it.
        //
        // These two checks compare the BUCKET PHASE against the
        // CONCATENATION — different phases, so neither side can cancel the
        // other:
        //   - merged_records_recorded counts records the bucket merge
        //     WRITERS emitted (never read back from a merged file). It
        //     catches a ZERO-LENGTH or TRUNCATED merged bucket.
        //   - non_empty_buckets_recorded vs buckets_seen catches a merged
        //     file MISSING from disk at concatenation time. It does NOT
        //     catch the zero-length case: that prefix is pushed into
        //     buckets_seen before the `continue`, so it appears in both sets.
        //
        // This is a CONSERVATION check between the two phases, valid for
        // OVERLAPPING inputs: duplicate k-mers are collapsed per bucket by
        // merge_single_prefix_hashmap's HashMap<u128, u32>, which is correct
        // behaviour, not loss. Do NOT fold the Phase-1 input record total
        // into this comparison — it legitimately exceeds the merged total
        // whenever a k-mer appears in two inputs, so an Err-on-mismatch
        // version would reject every ordinary overlapping merge. The
        // end-to-end input==output claim lives in
        // tests/merge_cleanup_tests.rs::prefix_cache_merge_conserves_the_total_kmer_count,
        // which requires DISJOINT inputs.
        let declared = self
            .non_empty_buckets_recorded
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let recorded = self
            .merged_records_recorded
            .load(std::sync::atomic::Ordering::SeqCst);
        if recorded != total_kmers {
            return Err(crate::error::ProcessingError::new(format!(
                "Merge integrity check failed: bucket writers emitted {} records \
                 but concatenation copied {} ({} buckets). \
                 Possible zero-length or truncated merged bucket.",
                recorded, total_kmers, self.num_buckets
            )));
        }
        if buckets_seen != *declared {
            let missing: Vec<usize> = declared.difference(&buckets_seen).copied().collect();
            return Err(crate::error::ProcessingError::new(format!(
                "Merge integrity check failed: bucket phase merged prefixes {:?} \
                 whose merged files the concatenation never consumed (missing from disk). \
                 Declared {:?}, consumed {:?}.",
                missing, *declared, buckets_seen
            )));
        }

        // Monitor memory usage
        if let Ok(mem_info) = sys_info::mem_info() {
            log::info!(
                "   Current available memory: {:.1} GB",
                mem_info.avail as f64 / 1024.0 / 1024.0 / 1024.0
            );
        }

        // Use streaming rather than loading all data at once
        let mut file = File::open(&temp_data_file)?;

        // Build RKDatabase header (data_offset follows header, typically 42 bytes)
        let header = crate::database::format::DatabaseHeader {
            magic: *b"RKDB",
            version: 2,
            kmer_size: self.kmer_size as u8,
            canonical: self.canonical,
            sorted: true,
            total_kmers,
            unique_kmers: total_kmers,
            data_offset: 42,           // header size
            file_size: 42 + data_size, // header + data
            index_offset: 0,           // no index for now
        };

        // Create output file
        let output = File::create(output_path)?;
        let mut writer = BufWriter::with_capacity(10_000_000, output);

        // Write header
        header.write_to(&mut writer)?;

        // Stream-read and write k-mer data
        let mut buffer = vec![0u8; RECORD_SIZE * 100_000]; // 100k k-mers per batch
        let mut processed_kmers = 0u64;
        let mut last_report = std::time::Instant::now();

        loop {
            match file.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => {
                    let num_kmers = n / RECORD_SIZE;
                    processed_kmers += num_kmers as u64;
                    writer.write_all(&buffer[..n])?;

                    // Report progress every 1 million k-mers
                    if processed_kmers.is_multiple_of(1_000_000)
                        || last_report.elapsed().as_secs() >= 5
                    {
                        if let Ok(mem_info) = sys_info::mem_info() {
                            log::info!(
                                "   Progress: {} M / {} M k-mers | available memory: {:.1} MB",
                                processed_kmers / 1_000_000,
                                total_kmers / 1_000_000,
                                mem_info.avail as f64 / 1024.0 / 1024.0
                            );
                        }
                        last_report = std::time::Instant::now();
                    }
                }
                Err(e) => {
                    return Err(crate::error::ProcessingError::new(format!(
                        "Failed to read data: {}",
                        e
                    )));
                }
            }
        }

        writer.flush()?;
        drop(writer);

        // Write metadata - use the create_metadata helper
        use crate::core::metadata::create_metadata;
        use std::time::SystemTime;

        let now = SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        let mut metadata = create_metadata(
            self.kmer_size,
            self.canonical,
            self.input_files
                .iter()
                .filter_map(|p| p.to_str().map(String::from))
                .collect(),
        );

        // Update statistics
        metadata.total_kmers = total_kmers;
        metadata.unique_kmers = total_kmers;
        metadata.created_at = now;
        metadata.modified_at = now;

        // Write metadata
        let metadata_path = output_path.with_extension("json");
        let metadata_json = serde_json::to_string_pretty(&metadata).map_err(|e| {
            crate::error::ProcessingError::new(format!("Failed to serialize metadata: {}", e))
        })?;
        std::fs::write(&metadata_path, metadata_json).map_err(|e| {
            crate::error::ProcessingError::new(format!("Failed to write metadata: {}", e))
        })?;

        let phase_time = start_time.elapsed();
        log::info!(
            "   ✅ Concatenation complete: {} M k-mers (took {:.1}s)",
            total_kmers / 1_000_000,
            phase_time.as_secs_f64()
        );

        if !self.keep_intermediate {
            let _ = std::fs::remove_file(&temp_data_file);
        }

        Ok(())
    }

    fn prefix_to_dna(prefix: usize) -> String {
        let mut dna = String::with_capacity(4);
        let mut p = prefix;
        for _ in 0..4 {
            match p & 0x03 {
                0 => dna.push('A'),
                1 => dna.push('C'),
                2 => dna.push('G'),
                3 => dna.push('T'),
                _ => {}
            }
            p >>= 2;
        }
        dna.chars().rev().collect()
    }

    fn read_entries_from_file(&self, path: &Path) -> ProcessingResult<Vec<KmerEntry>> {
        let mut file = File::open(path)?;
        let mut data = Vec::new();
        file.read_to_end(&mut data)?;

        let mut entries = Vec::new();
        let mut offset = 0;

        while offset + RECORD_SIZE <= data.len() {
            let (kmer, count) = read_record_at(&data, offset);
            entries.push(KmerEntry::new(kmer, count));
            offset += RECORD_SIZE;
        }

        Ok(entries)
    }
}

/// D-06 / MERGE-03: RAII cleanup for the prefix-cache merge.
///
/// Mirrors `streaming_merge.rs::TempFileManager::Drop`. Before this impl the
/// shards were removed only on the success branch, so every other exit — an
/// early `?` return, a logic-error panic, a dropped future — leaked them.
///
/// Two mechanisms, deliberately layered:
///   1. each tracked shard is `remove_file`d best-effort (belt), then
///   2. the `merge_temp_subdir` [`tempfile::TempDir`] field is dropped, which
///      removes the whole tree recursively (suspenders) and also covers any
///      shard this struct never got to track.
///
/// Rust runs this body *before* dropping fields, so the explicit removals
/// happen first and `TempDir` cleans up whatever is left.
///
/// What this still cannot cover: `panic = "abort"`, SIGKILL, `process::exit`,
/// power loss — `Drop` does not run at all. That is precisely why
/// [`crate::database::temp_lifecycle::sweep_stale_merge_dirs`] exists.
impl Drop for ExternalSortMerger {
    fn drop(&mut self) {
        // CR-03 (plan 03-14): the keep branch fires for --keep-intermediate
        // OR for a failed bucket merge (preserve_on_failure). The delete
        // branch below runs only when NEITHER flag is set, so the shards the
        // preservation log / Err text promise survive the default-path exit.
        if self.keep_intermediate || self.preserve_on_failure {
            // `keep()` disarms the TempDir's cleanup and hands the path back, so
            // the shards survive for inspection. This leak is the documented
            // meaning of `--keep-intermediate`; the next merge's sweep will
            // eventually reclaim it (threat T-03-05). The same mechanism bounds
            // the CR-03 preservation accumulation (threat T-03-56).
            if let Some(dir) = self.merge_temp_subdir.take() {
                let path = dir.keep();
                if self.keep_intermediate {
                    log::info!(
                        "Keeping merge temp dir (--keep-intermediate): {}",
                        path.display()
                    );
                } else {
                    log::info!(
                        "Keeping merge temp dir: failed-bucket shards preserved for recovery: {}",
                        path.display()
                    );
                }
            }
            return;
        }

        for shard in &self.shard_paths {
            let _ = std::fs::remove_file(shard);
        }

        if let Some(dir) = self.merge_temp_subdir.take() {
            // `close()` rather than letting the field drop silently: it reports
            // the removal error instead of swallowing it like `Drop` does.
            if let Err(e) = dir.close() {
                log::warn!(
                    "Failed to remove merge temp dir '{}': {}",
                    self.shard_dir().display(),
                    e
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_external_sort_merger_creation() {
        let temp_dir = tempfile::tempdir().unwrap();
        let input_files = vec![PathBuf::from("test1.rkdb"), PathBuf::from("test2.rkdb")];
        let result = ExternalSortMerger::new(
            input_files,
            temp_dir.path().to_path_buf(),
            1024,
            0,
            "auto".to_string(),
            false,
        );
        assert!(result.is_err());
    }

    #[test]
    fn test_merger_structure() {
        let temp_dir = tempfile::tempdir().unwrap();
        assert!(temp_dir.path().exists());
    }

    #[test]
    fn test_prefix_extraction_values() {
        let kmer_size = 57;
        let kmer: u128 = 0x123456789ABCDEF0;
        let prefix_bits = (kmer >> (2 * (kmer_size - 4))) & 0xFFF;
        let prefix = (prefix_bits >> 4) as usize;
        assert!(prefix < 256);
    }

    /// WR-04 truth table: the D-06 peak-disk optimization and the recovery
    /// path are decided in ONE place.
    #[test]
    fn should_remove_shards_truth_table() {
        let ok: Result<(), anyhow::Error> = Ok(());
        let err: Result<(), anyhow::Error> = Err(anyhow::anyhow!("bucket failed"));
        assert!(should_remove_shards(&ok, false), "Ok + no keep => release");
        assert!(
            !should_remove_shards(&err, false),
            "Err => PRESERVE (the recovery path)"
        );
        assert!(
            !should_remove_shards(&ok, true),
            "keep_intermediate => preserve"
        );
        assert!(
            !should_remove_shards(&err, true),
            "keep_intermediate => preserve"
        );
    }

    /// Write a small valid `.rkdb` for the bucket-failure tests. Values stay
    /// far below `4^21`, and `canonical = false` keeps bucketing a plain
    /// `kmer & 0xFF` so the planted-shard bucket is predictable.
    fn write_unit_test_input(dir: &Path, name: &str, start: u128, n: u128) -> PathBuf {
        let pairs: Vec<(u128, u32)> = (start..start + n).map(|i| (i * 7 + 3, 1)).collect();
        let db = RKDatabase::from_kmer_pairs(pairs, 21, false, true).unwrap();
        let path = dir.join(name);
        db.write_to_file(&path).unwrap();
        path
    }

    /// WR-04 behavioural gate: a failed bucket must abort the merge with an
    /// `Err` naming failed/total, and its shard must survive for recovery.
    /// Lives here (not in an integration binary) because `merge_prefix_buckets`
    /// is private.
    #[test]
    fn failed_bucket_aborts_the_merge_with_err() {
        let parent = tempfile::tempdir().unwrap();
        let input = write_unit_test_input(parent.path(), "input.rkdb", 0, 64);

        let mut merger = ExternalSortMerger::new(
            vec![input],
            parent.path().to_path_buf(),
            1024,
            1,
            "memory".to_string(),
            false,
        )
        .unwrap();
        let subdir = merger.merge_temp_subdir_path().unwrap().to_path_buf();

        // Force bucket 0 ("AAAA") to fail deterministically: a DIRECTORY at
        // the shard path. A directory's metadata().len() is non-zero on ext4,
        // so the bucket is selected as non-empty; File::open(dir) either
        // fails outright or read_to_end fails with EISDIR — either way the
        // bucket returns Err, independent of which the platform takes.
        // A directory is used rather than chmod 000 so the test does not
        // depend on running as a non-root user (a root-run chmod gate would
        // pass vacuously). None of the 64 real k-mers (i*7+3, i < 64) has
        // low byte 0, so bucket 0's only "shard" is this directory and the
        // failed/total count is exactly 1 of 1.
        let shard = subdir.join("ext_sort_AAAA_file_000.tmp");
        std::fs::create_dir(&shard).unwrap();

        let result = merger.merge_prefix_buckets();
        assert!(result.is_err(), "a failed bucket must abort the merge");
        let msg = result.unwrap_err().to_string();
        assert!(
            msg.contains("1 of 1"),
            "error must name how many buckets failed out of how many: {}",
            msg
        );
        assert!(
            shard.exists(),
            "the failed bucket's shard must survive for recovery: {}",
            shard.display()
        );
    }

    /// Complementary case: a successful bucket releases its shards, so the
    /// D-06 peak-disk optimization still works and the two branches of
    /// `should_remove_shards` are distinguishable in behaviour, not just in
    /// the truth table.
    #[test]
    fn successful_bucket_releases_its_shards() {
        let parent = tempfile::tempdir().unwrap();
        let input_a = write_unit_test_input(parent.path(), "a.rkdb", 0, 100);
        let input_b = write_unit_test_input(parent.path(), "b.rkdb", 50, 100);

        let mut merger = ExternalSortMerger::new(
            vec![input_a, input_b],
            parent.path().to_path_buf(),
            1024,
            1,
            "memory".to_string(),
            false,
        )
        .unwrap();
        merger.split_files_by_prefix().unwrap();
        let subdir = merger.merge_temp_subdir_path().unwrap().to_path_buf();
        let shards: Vec<PathBuf> = std::fs::read_dir(&subdir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.starts_with("ext_sort_") && n.ends_with(".tmp"))
                    .unwrap_or(false)
            })
            .collect();
        assert!(!shards.is_empty(), "bucketing must have written shards");

        merger.merge_prefix_buckets().unwrap();

        for shard in &shards {
            assert!(
                !shard.exists(),
                "a successful bucket must release its shards (D-06 peak-disk): {}",
                shard.display()
            );
        }
    }

    /// CR-03 (plan 03-14): post-Drop survival gate. The existing
    /// `failed_bucket_aborts_the_merge_with_err` asserts `shard.exists()`
    /// while the merger is still ALIVE, so it cannot observe the deletion
    /// `impl Drop` performs on the default path (`keep_intermediate: false`).
    /// This test drops the merger FIRST and only then asserts the failed
    /// bucket's shard and its process-unique subdir still exist — the
    /// recovery data the Err text promises must survive the merge's exit.
    /// RED against the pre-fix Drop, which deletes every shard and closes
    /// the TempDir whenever `keep_intermediate` is false.
    #[test]
    fn failed_bucket_shards_survive_drop() {
        let parent = tempfile::tempdir().unwrap();
        let input = write_unit_test_input(parent.path(), "input.rkdb", 0, 64);

        let mut merger = ExternalSortMerger::new(
            vec![input],
            parent.path().to_path_buf(),
            1024,
            1,
            "memory".to_string(),
            false, // the DEFAULT public path — no --keep-intermediate
        )
        .unwrap();
        let subdir = merger.merge_temp_subdir_path().unwrap().to_path_buf();

        // Same deterministic bucket-0 failure as the alive-merger test: a
        // DIRECTORY at the shard path makes bucket "AAAA" fail (directory
        // metadata len > 0 selects it as non-empty; the read fails).
        let shard = subdir.join("ext_sort_AAAA_file_000.tmp");
        std::fs::create_dir(&shard).unwrap();

        let result = merger.merge_prefix_buckets();
        assert!(result.is_err(), "a failed bucket must abort the merge");

        // Capture the paths, then DROP before asserting — the whole point
        // of this regression test.
        drop(merger);

        assert!(
            shard.exists(),
            "the failed bucket's shard must survive the merger's Drop for recovery: {}",
            shard.display()
        );
        assert!(
            subdir.exists(),
            "the merge temp subdir must survive the merger's Drop when a bucket failed: {}",
            subdir.display()
        );
    }

    /// CR-03 success control (plan 03-14): preservation is scoped to bucket
    /// FAILURE. After a successful merge the Drop must still remove the
    /// process-unique subdir (D-06 cleanup intact) — this pins that the fix
    /// does not leak successful merges. GREEN pre-fix; must stay GREEN.
    #[test]
    fn successful_merge_drop_removes_subdir() {
        let parent = tempfile::tempdir().unwrap();
        let input_a = write_unit_test_input(parent.path(), "a.rkdb", 0, 100);
        let input_b = write_unit_test_input(parent.path(), "b.rkdb", 50, 100);

        let mut merger = ExternalSortMerger::new(
            vec![input_a, input_b],
            parent.path().to_path_buf(),
            1024,
            1,
            "memory".to_string(),
            false,
        )
        .unwrap();
        merger.split_files_by_prefix().unwrap();
        let subdir = merger.merge_temp_subdir_path().unwrap().to_path_buf();
        merger.merge_prefix_buckets().unwrap();

        drop(merger);

        assert!(
            !subdir.exists(),
            "a successful merge's Drop must remove the temp subdir (D-06): {}",
            subdir.display()
        );
    }

    /// CR-01 (plan 03-12): the batch reader must carry the partial-record
    /// tail across ~4 MB batches. 250,000 whole records = 5,000,000 bytes,
    /// so the first batch reads 489 x 8192 = 4,005,888 bytes (% 20 = 8) and
    /// MUST retain the 8-byte tail for the next call instead of clearing it.
    /// Pre-fix: `data.clear()` drops the tail while the BufReader has already
    /// advanced past it, every later batch decodes misaligned, and records
    /// are lost — this test is RED against that reader.
    #[test]
    fn batch_reader_carries_partial_tail_across_batches() {
        fn write_shard(path: &Path, pairs: &[(u128, u32)]) {
            let mut writer = std::io::BufWriter::new(File::create(path).unwrap());
            for &(kmer, count) in pairs {
                KmerEntry::new(kmer, count).write_to(&mut writer).unwrap();
            }
            writer.flush().unwrap();
        }

        fn read_all(path: &Path) -> Vec<(u128, u32)> {
            let mut file_state = (
                std::io::BufReader::new(File::open(path).unwrap()),
                Vec::new(),
                Vec::new(),
            );
            let mut out = Vec::new();
            loop {
                let entries =
                    ExternalSortMerger::read_batch_from_file_sync(&mut file_state).unwrap();
                if entries.is_empty() {
                    break;
                }
                out.extend(entries.iter().map(|e| (e.kmer, e.count)));
            }
            out
        }

        let dir = tempfile::tempdir().unwrap();

        // Multi-batch case: 5,000,000 bytes > BATCH_BYTES (4,000,000).
        let n = 250_000usize;
        let pairs: Vec<(u128, u32)> = (0..n)
            .map(|i| ((i as u128) * 7 + 3, (i % 1000 + 1) as u32))
            .collect();
        let big = dir.path().join("multi_batch.shard");
        write_shard(&big, &pairs);
        assert_eq!(std::fs::metadata(&big).unwrap().len(), 5_000_000);
        let got = read_all(&big);
        assert_eq!(
            got.len(),
            n,
            "every input record must survive the batch boundaries (CR-01 tail loss)"
        );
        if let Some(pos) = got.iter().zip(pairs.iter()).position(|(a, b)| a != b) {
            panic!(
                "record {} misaligned across a batch boundary: got {:?}, expected {:?}",
                pos, got[pos], pairs[pos]
            );
        }

        // Single-batch control: the fix must not break the trivial case.
        let small_pairs = vec![(11u128, 1u32), (22, 2), (33, 3)];
        let small = dir.path().join("single_batch.shard");
        write_shard(&small, &small_pairs);
        assert_eq!(read_all(&small), small_pairs);
    }

    /// CR-01 fail-closed half (plan 03-12): a shard that ends mid-record at
    /// EOF must be a loud Err naming the truncation, never a silent short
    /// read. 2 whole records + a 7-byte tail = 47 bytes. Pre-fix the reader
    /// returns Ok(2 entries) then Ok(empty) — the tail vanishes silently;
    /// post-fix the non-empty tail at EOF is rejected. The 47-byte shard fits
    /// in one batch, so the Err may fire on the FIRST call (it already sees
    /// EOF) or on a later one; both shapes are fail-closed.
    #[test]
    fn batch_reader_rejects_shard_truncated_at_eof() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("truncated.shard");
        {
            let mut writer = std::io::BufWriter::new(File::create(&path).unwrap());
            KmerEntry::new(11, 1).write_to(&mut writer).unwrap();
            KmerEntry::new(22, 2).write_to(&mut writer).unwrap();
            writer.write_all(&[0xABu8; 7]).unwrap();
            writer.flush().unwrap();
        }
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 47);

        let mut file_state = (
            std::io::BufReader::new(File::open(&path).unwrap()),
            Vec::new(),
            Vec::new(),
        );
        let err = match ExternalSortMerger::read_batch_from_file_sync(&mut file_state) {
            Err(e) => e,
            Ok(entries) => {
                // EOF landed in a later batch: the whole-record prefix must
                // still decode, and the NEXT call must reject the tail.
                assert_eq!(entries.len(), 2, "the two whole records must decode");
                assert_eq!((entries[0].kmer, entries[0].count), (11, 1));
                assert_eq!((entries[1].kmer, entries[1].count), (22, 2));
                ExternalSortMerger::read_batch_from_file_sync(&mut file_state)
                    .expect_err("a non-empty partial tail at EOF must be a loud Err, not Ok(empty)")
            }
        };
        let msg = err.to_string();
        assert!(
            msg.contains("mid-record"),
            "the error must name the mid-record truncation: {}",
            msg
        );
    }

    /// IN-05 (plan 03-12): the per-bucket streaming count folds must
    /// saturate at u32::MAX exactly like the in-memory route
    /// (format.rs:1518) and the streaming iterator (streaming_merge.rs:509).
    /// Two records for the SAME kmer with counts u32::MAX and 1 sum past the
    /// u32 ceiling: pre-fix `current_count += ...` panics in this debug test
    /// build (and would silently wrap in release), diverging from the other
    /// routes; post-fix `saturating_add` yields ONE record (kmer, u32::MAX).
    #[test]
    fn streaming_per_bucket_count_saturates_like_the_other_routes() {
        let dir = tempfile::tempdir().unwrap();
        let shard = dir.path().join("saturating.shard");
        let kmer = 0x1234_5678_9ABC_DEF0u128;
        {
            let mut writer = std::io::BufWriter::new(File::create(&shard).unwrap());
            KmerEntry::new(kmer, u32::MAX)
                .write_to(&mut writer)
                .unwrap();
            KmerEntry::new(kmer, 1).write_to(&mut writer).unwrap();
            writer.flush().unwrap();
        }
        assert_eq!(std::fs::metadata(&shard).unwrap().len(), 40);

        let out = dir.path().join("saturating.out");
        let emitted =
            ExternalSortMerger::merge_single_prefix_streaming(vec![(shard, 40)], &out).unwrap();
        assert_eq!(emitted, 1, "the duplicate kmer must collapse to ONE record");

        let entries = ExternalSortMerger::read_entries_from_file_sync(&out).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kmer, kmer);
        assert_eq!(
            entries[0].count,
            u32::MAX,
            "counts must saturate at u32::MAX like format.rs:1518 / streaming_merge.rs:509"
        );
    }

    /// IN-05 (plan 03-13): the per-bucket HASHMAP count fold must saturate at
    /// u32::MAX exactly like the in-memory route (format.rs:1518), the
    /// streaming iterator (streaming_merge.rs:509), and the per-bucket
    /// streaming folds fixed in 03-12 — the symmetric pin for the fourth
    /// fold. Two records for the SAME kmer with counts u32::MAX and 1 sum
    /// past the u32 ceiling: pre-fix `*entry += count` panics in this debug
    /// test build (and would silently wrap in release), diverging from the
    /// other routes; post-fix `saturating_add` yields ONE record
    /// (kmer, u32::MAX).
    #[test]
    fn hashmap_per_bucket_count_saturates_like_the_other_routes() {
        let dir = tempfile::tempdir().unwrap();
        let shard = dir.path().join("saturating_hashmap.shard");
        let kmer = 0x1234_5678_9ABC_DEF0u128;
        {
            let mut writer = std::io::BufWriter::new(File::create(&shard).unwrap());
            KmerEntry::new(kmer, u32::MAX)
                .write_to(&mut writer)
                .unwrap();
            KmerEntry::new(kmer, 1).write_to(&mut writer).unwrap();
            writer.flush().unwrap();
        }
        assert_eq!(std::fs::metadata(&shard).unwrap().len(), 40);

        let out = dir.path().join("saturating_hashmap.out");
        let emitted =
            ExternalSortMerger::merge_single_prefix_hashmap(vec![(shard, 40)], &out).unwrap();
        assert_eq!(emitted, 1, "the duplicate kmer must collapse to ONE record");

        let entries = ExternalSortMerger::read_entries_from_file_sync(&out).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kmer, kmer);
        assert_eq!(
            entries[0].count,
            u32::MAX,
            "counts must saturate at u32::MAX like format.rs:1518 / streaming_merge.rs:509"
        );
    }
}
