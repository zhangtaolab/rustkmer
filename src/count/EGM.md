# count — Shared Counting Engine & Budget Executors

## Overview

The counting subsystem for `k` in `1..=64`, consumed by the CLI and
(structurally) the PyO3 bindings. One producer extracts each window through the
single shared extractor `crate::kmer::extract::for_each_window` (see
`../kmer/EGM.md`) and routes every key through `partition_of` into exactly one
disjoint hash-range partition table (`LocalKmerCounts`, owned by `src/hash`).
`threads == 1` counts on the caller thread with no queue and no worker;
`threads > 1` runs N persistent OS workers over unbounded batch channels throttled by a shared in-flight-key budget (`MAX_IN_FLIGHT_KEYS`), with bounded depth-1 ack channels.
Around this core sit: record-aligned parallel byte-chunk pipelines (S1
partition shuffle / S2 local pre-aggregation) for uncompressed plain files, a
prefix-binned exact RKDB v3 fast path (`binned_v3`), low-RSS parallel sorted
writers (`sorted_write`), and the strict `--memory` budget external executors
(`external_memory`: in-RAM fused v3 writer and slab spill executor). Counting
results are exact and thread-count-independent; sorted `.rkdb` output bytes
are identical across thread counts and executors.

## Interface

- Crate re-exports: `CountBatch`, `WorkerStat`, `CountEngine`, `CountResult`,
  `EngineConfig`, `EngineStats`, `FileStats`, `SequenceKind`,
  `DEFAULT_KEYS_PER_BATCH`, `DEFAULT_QUEUE_BATCHES`,
  `DEFAULT_RECORDS_PER_WARNING_BATCH`, `mix64`, `partition_of`,
  `PartitionLayout`, `MAX_PARTITIONS`, `MIN_PARTITIONS`; `EngineDiagnostics` /
  `WorkerDiagnostics` only under the `profiling` feature — [src/count/mod.rs]
- `EngineConfig::new(k, canonical, threads, initial_capacity)` (defaults:
  4096 keys/batch, 8 queue batches, 4096 records/warning batch) —
  [src/count/engine.rs:EngineConfig]
- `CountEngine`: `new`, `worker_count` (0 on sequential), `count_file(path,
  kind)`, `flush`, `stats`, `finish` — [src/count/engine.rs:CountEngine]
- `CountResult`: `kmer_length`, `canonical_mode`, `stats`, `stage_stats`,
  `get_count`, `for_each_count`, `into_pairs`, `into_filtered_pairs`,
  `filtered_pairs`, `filtering_stats`, `into_dense_tables`,
  `into_dense_pairs_u64`, `merge_into` (PyO3 bridge into `KmerCounter`);
  `diagnostics` under `profiling` — [src/count/engine.rs:CountResult]
- Worker protocol: `CountBatch { Dense, Wide, DenseAdd, WideAdd, Reserve,
  Flush { token } }`, `WorkerStat::Flush { token, total, unique }` —
  [src/count/batch.rs:CountBatch]
- Routing: `MIN_PARTITIONS = 64`, `MAX_PARTITIONS = 256`, `mix64` (splitmix64
  finalizer), `partition_of(key, partitions)`, `PartitionLayout::new`,
  `partitions`, `workers`, `owner_of`, `worker_range` —
  [src/count/partition.rs:partition_of]
- Pipeline constants (public): `PARALLEL_CHUNK_BYTES` (8 MiB),
  `S2_PULL_CHUNK_BYTES` (2 MiB), `MIN_PARALLEL_FILE_BYTES` (4 MiB),
  `MAX_IN_FLIGHT_KEYS` (6 Mi keys), `S2_LOCAL_AGG_CAP` (65,536),
  `PRE_SIZE_KEYS_PER_BYTE` (0.178), `S2_ADAPTIVE_REPEAT_THRESHOLD` (2.5),
  `current_rss_kib` — [src/count/pipeline.rs:PARALLEL_CHUNK_BYTES]
- Pipeline internals (`pub(crate)`): `BatchVecPool`, `InFlightLimiter`,
  `QueuedBatch`, `send_tracked`, `read_exact_at_pos`,
  `compute_plain_chunk_ranges`, `plain_parallel_candidate`, `open_plain_file`,
  `run_s1_on_ranges`, `run_s2_on_ranges`, `estimate_local_repeat`,
  `select_adaptive_strategy`, `StageShared` —
  [src/count/pipeline.rs:compute_plain_chunk_ranges]
- Binned v3 fast path (`pub(crate)` module): `try_binned_v3_into_file`,
  `BinnedV3Stats`, `BinnedAttemptError { Fallback, Proc }` —
  [src/count/binned_v3.rs:try_binned_v3_into_file]
- Sorted writers: `write_sorted_dense_v2`, `write_sorted_dense_v3`,
  `stage_stats_json` — [src/count/sorted_write.rs:write_sorted_dense_v2]
- External budget engine: `run_external_budget_count(req, output_path)`,
  `ExternalCountRequest`, `ExternalMemoryReport`, `LeafBucketStats`,
  `parse_memory_size_bytes`, `available_memory_bytes`,
  `cgroup_memory_max_bytes`, `percent_base_memory_bytes`,
  `default_memory_budget_bytes`, `max_split_depth_for`, `S_MAX_LEAF_KEYS`
  (32,768), `MAX_SPLIT_DEPTH` (24), `MIN_BUDGET_BYTES` (4 MiB) —
  [src/count/external_memory.rs:run_external_budget_count]

## Invariants

- Routing depends only on `(key, partitions)`: XOR-fold the u128 key, mix with
  `mix64`, multiply-shift range-map (`(h * partitions) >> 64`, no division).
  Counts never depend on thread count; sorted output is deterministic —
  [src/count/partition.rs:partition_of]
- `PartitionLayout::new`: `P = min(256, max(64, workers))`, workers clamped to
  `>= 1`; the parallel engine instead uses one exclusive table per worker
  (`P = workers` via `with_partition_count`). Worker ranges are disjoint,
  cover `0..partitions` exactly once, and `owner_of` is the exact inverse of
  the ceil-division `worker_range` —
  [src/count/partition.rs:PartitionLayout::worker_range]
- Each key has exactly one owning partition; no shared table, lock, or
  per-window atomic is touched while counting —
  [src/count/engine.rs:CountEngine]
- `CountEngine::new` rejects `k` outside `1..=64`
  (`KmerError::InvalidKmerSize`) — [src/count/engine.rs:CountEngine::new]
- Flush protocol: each worker has one FIFO batch channel; `CountBatch::Flush`
  is answered with `WorkerStat::Flush` only after every previously sent batch
  is counted; the echoed token is verified (stale tokens are an error); acks
  are reduced with checked sums —
  [src/count/engine.rs:ParallelState::flush_pipeline]
- Every aggregate summation uses `checked_add` and fails loud with verbatim
  messages ("Total k-mer count overflow during local reduction", "Unique k-mer
  count overflow during local reduction", "Skipped window count overflow
  during local reduction"); per-key overflow behavior is inherited from
  `LocalKmerCounts::increment`, never reimplemented —
  [src/count/engine.rs:checked_sum]
- Error/shutdown contract: a failed send/ack or worker error stops production,
  drops every sender, joins every worker, and returns the first worker error;
  `join_workers` is idempotent and `Drop for CountEngine` joins survivors so no
  worker thread leaks — [src/count/engine.rs:CountEngine::join_workers]
- Workers never print, never call rayon, never `unwrap`; batches for a
  partition outside a worker's owned range are rejected —
  [src/count/engine.rs:run_worker]
- Plain-file parallel chunking: ranges are aligned to provably complete record
  boundaries (FASTA `>` at line start; FASTQ verified by 8 aligned 4-line
  records spanning the boundary), cover `[0, file_len)` contiguously, and
  return `None` BEFORE any batch is sent when alignment fails, the file is
  under 4 MiB, compressed (gzip/bzip2/xz/zstd magic), BAM/SAM, or yields fewer
  than 2 chunks — [src/count/pipeline.rs:compute_plain_chunk_ranges]
- Adaptive strategy: `local_repeat >= 2.5` selects S2 local pre-aggregation,
  else S1 partition shuffle; `RUSTKMER_INTERNAL_COUNT_STRATEGY` (`s1`/`s2`) is
  a benchmark-only override — [src/count/pipeline.rs:select_adaptive_strategy]
- Backpressure: in-flight encoded keys are bounded by `MAX_IN_FLIGHT_KEYS`
  through RAII `InFlightPermit`s; S2 flushes local tables at `S2_LOCAL_AGG_CAP`
  and at every pull-chunk boundary — [src/count/pipeline.rs:InFlightLimiter]
- `try_binned_v3_into_file` applies only to `k` in `1..=32` plain 4-line FASTQ
  inputs; `BinnedAttemptError::Fallback` guarantees no output bytes were
  committed (caller reruns the standard pipeline); on success output bytes are
  identical to the sequential v3 writer. Coarse bins use
  `p_coarse = min(prefix_bits_for_k(k), 8)` so every v3 bucket lies wholly
  inside one coarse bin; counting is exact sort-then-run-length with checked
  u64 counts — [src/count/binned_v3.rs:try_binned_v3_into_file]
- Binned live-key budget: 96 Mi raw u64 keys total across workers
  (`LIVE_KEY_BUDGET_TOTAL`), per-worker flush floor 2 Mi keys; bounded pass-2
  lookahead (`max(2*N, 8)` bins) caps unwritten bin buffers in RAM —
  [src/count/binned_v3.rs:LIVE_KEY_BUDGET_TOTAL]
- `write_sorted_dense_v2`/`v3` reject wide (non-dense) tables; v2 output is a
  42-byte header plus 20 bytes per kept key at exact `partition_point`-bounded
  disjoint offsets; sort temporary u128 buffers are budgeted at 512 MiB total —
  [src/count/sorted_write.rs:write_runs_sorted_v2]
- External engine admission: `k` in `1..=64`, `format_version` in `{2, 3}`,
  `budget_bytes >= MIN_BUDGET_BYTES` (4 MiB); the fused in-RAM executor runs
  only for v3 file output with budget `>= 3 GiB`, falling back to the slab
  executor on `BudgetFallback`/parse retry; both executors produce
  byte-identical v3 output — [src/count/external_memory.rs:run_external_impl]
- Leaf bucket invariant `S_max = 32,768` unique keys; spill decision
  `spill_bytes > 0 iff estimated_peak_bytes > 0.8 * budget`; fused pass-1
  aborts to the slab path when sampled RssAnon exceeds `0.945 * budget` —
  [src/count/external_memory.rs:S_MAX_LEAF_KEYS]
- `--memory` grammar: `K/M/G/T` and `KiB/MiB/GiB/TiB` are powers of 1024,
  `KB/MB/GB/TB` powers of 1000, bare numbers are bytes, integer `N%` in
  `1..=100` of the percent base; invalid specs are usage errors —
  [src/count/external_memory.rs:parse_memory_size_bytes]
- Default budget = `min(available * 0.5, cgroup memory.max * 0.8)`; percent
  base = `min(MemAvailable, finite cgroup memory.max)` —
  [src/count/external_memory.rs:default_memory_budget_bytes]
- v2 output counts must fit `u32` (overflow directs to `--format-version 3`);
  v3 blocks hold at most `DEFAULT_BLOCK_KEYS` records with counts `>= 1`;
  sub-run merge fan-in keeps simultaneously open cursors `<= ~140` —
  [src/count/external_memory.rs:safe_subrun_fan_in]

## Side Effects

- `CountEngine::new` (parallel path) spawns exactly N named OS threads
  `rustkmer-count-{i}` with unbounded batch channels (throttled by the in-flight-key budget) and bounded depth-1 ack channels; spawn failure joins
  already-spawned workers before returning; `Drop` joins any survivors —
  [src/count/engine.rs:CountEngine::spawn_parallel]
- `count_file` opens inputs through `SequenceStream` (gzip/bzip2/xz
  decompression) and reads plain chunks with positional `read_at`/`seek_read`;
  large compressed inputs run scoped parser threads
  (`count_stream_parallel_parsers`) — [src/count/engine.rs:CountEngine::count_file]
- `try_count_plain_parallel` reads `RUSTKMER_INTERNAL_COUNT_STRATEGY` once
  (cached `LazyLock`) and pre-sizes worker tables via `CountBatch::Reserve` —
  [src/count/engine.rs:CountEngine::try_count_plain_parallel]
- `current_rss_kib` reads `/proc/self/status` (`VmRSS`) on Linux —
  [src/count/pipeline.rs:current_rss_kib]
- `sorted_write` keeps process-global atomic stage timers exposed through
  `stage_stats_json`, writes sorted segments with positional `pwrite` in 4 MiB
  staging chunks, and issues Linux `sync_file_range(SYNC_FILE_RANGE_WRITE)`
  writeback hints; sorting runs on the global rayon pool —
  [src/count/sorted_write.rs:kick_async_writeback]
- `binned_v3` creates a `tempfile` scratch dir (`.rk-binned-`), spills raw key
  runs to scratch files unlinked immediately on Unix (inode reclaimed on last
  close), writes encoded bins at disjoint positional offsets into the caller's
  atomic staging handle, and spawns exactly N scoped OS threads for
  `threads > 1` — [src/count/binned_v3.rs:flush_worker_bins]
- `external_memory` creates a `TempWorkspace` under `RUSTKMER_TMPDIR` or the
  system temp dir (removed on `Drop`); reads `/proc/meminfo`,
  `/proc/self/status` (`RssAnon`), `/proc/self/cgroup` and
  `/sys/fs/cgroup/**/memory.max`; calls `statvfs` for free-space checks and
  glibc `malloc_trim(0)`; builds named rayon pools (`rk-bfv2-p1/p2`,
  `rk-ext-p1/p2/p3`), a background SHA-256 input-digest thread, and a 5 ms
  `rk-peak-anon-sampler` thread; writes spill/sub-run/stage files, commits the
  output through `AtomicFileWriter`, and copies temp files to stdout for `-o -`
  — [src/count/external_memory.rs:TempWorkspace]
- `CountResult::merge_into` merges partition tables into a `KmerCounter`
  (`src/hash`) via rayon `par_iter`, reusing its checked per-key overflow
  contract — [src/count/engine.rs:CountResult::merge_into]

## Verification

- Run: `cargo test --offline --locked`