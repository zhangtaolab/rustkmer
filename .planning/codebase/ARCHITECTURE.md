---
last_mapped_commit: 7703aabaf15fbd85fdb013af583fd5c8f3743ec5
last_mapped_at: 2026-12-30
---
<!-- refreshed: 2026-12-30 -->
# Architecture

**Analysis Date:** 2026-12-30

## System Overview

`rustkmer` is a pure-Rust (zero-C-compiled) k-mer counting, querying, set-algebra, and genome-profiling toolkit. It ships three surfaces over one library crate (`src/lib.rs`, crate name `rustkmer`):
- A CLI binary `rustkmer` (`src/main.rs`) driven by `clap` (`src/cli/args.rs`, `src/cli/commands/`).
- A CPython extension module `pyrustkmer` (`pyo3/src/lib.rs`, crate `rustkmer-pyo3` in `pyo3/Cargo.toml`, built by maturin per `pyo3/pyproject.toml`; PyPI distribution name `rustkmer`).
- A Rust library API (`src/lib.rs` re-exporting `hash::KmerCounter`, `count`, `database`, `algebra`, `profile`, `largek`, etc.).

Keys `k = 1..=64` use right-aligned 2-bit `u128` integers (`k <= 32` also fits `u64`) and `.rkdb` v2/v3 containers. Large k-mers `k = 65..=256` run on a separate `BigKmer([u64; 8])` engine and `RKDBK1` container (`src/largek/`).

```text
┌─────────────────────────────────────────────────────────────────────────────┐
│ Entry Surfaces                                                              │
│  CLI: `src/main.rs` (`Args::parse` → `apply_preset` → `execute_command`)     │
│  Python: `pyo3/src/lib.rs` (`pyrustkmer` pymodule, `py.detach` GIL release)  │
│  Rust lib: `src/lib.rs`                                                     │
└──────────────────────┬──────────────────────────────┬───────────────────────┘
                       │                              │
                       ▼                              ▼
┌────────────────────────────────────────┐  ┌──────────────────────────────────┐
│ Command Handlers `src/cli/commands/`   │  │ PyO3 Wrappers `pyo3/src/`        │
│ count, query, dump, merge, algebra,    │  │ `PyCounter` (`counter.rs`)       │
│ convert, filter, filter_reads, fuzzy,  │  │ `PyDatabase` (`database.rs`)     │
│ prefix, histogram, profile, smudgeplot │  │ `algebra_py`, `fuzzy_query`, ... │
└───────┬───────────────────────┬────────┘  └──────────┬───────────┬───────────┘
        │                       │                      │           │
        ▼                       ▼                      ▼           ▼
┌─────────────────────────────────────────────────────────────────────────────┐
│ Counting Engines `src/count/` (+ `src/largek/`, `src/hash/`)                 │
│ - `CountEngine` (`engine.rs` + `pipeline.rs` S1/S2 + `partition.rs`)         │
│ - Prefix-binned v3 sort-count fast path (`binned_v3.rs`, plain FASTQ → v3)   │
│ - External budget / bucket executor (`external_memory.rs`, `--memory`/`bucket`)│
│ - Compact backend (`src/cli/commands/count_compact.rs` + `compact_counter.rs`)│
│ - Large-k P-bucket suffix sort (`src/largek/count.rs`, `BigKmer`)            │
│ - In-memory concurrent counter `KmerCounter` (`src/hash/table.rs`, PyO3)     │
└───────┬─────────────────────────────────────────────────────────────────────┘
        │ sorted (key, count) pairs
        ▼
┌─────────────────────────────────────────────────────────────────────────────┐
│ Database / Storage Layer `src/database/`                                    │
│ - RKDB v3 codec+index+writer/mmap reader `format_v3.rs` (codecs 0, 1, 2)      │
│ - RKDB v2 format `format.rs` + `DatabaseQuery` (`query.rs`)                  │
│ - Unified readers: `reader.rs` (`DatabaseReader` mmap/pread/preload) &       │
│   `query.rs` (`UnifiedQueryReader` cross-format enum)                       │
│ - External interop: `jf_format.rs`, `kmc_format.rs`, `kff_format.rs`,        │
│   `external_index.rs` (`.jf` mmap index); text: `text_reader.rs`             │
│ - Merge/algebra streams: `streaming_merge.rs`, `prefix_cache_merge.rs`,      │
│   `src/algebra/exec.rs`; Large-k store: `src/largek/store.rs` (`RKDBK1`)     │
└───────┬─────────────────────────────────────────────────────────────────────┘
        ▼
┌─────────────────────────────────────────────────────────────────────────────┐
│ Domain & IO Services                                                        │
│ - `src/kmer/` 2-bit encode/decode, canonical, `for_each_window`, SIMD        │
│ - `src/io/` `SequenceStream` (FASTA/FASTQ/BAM/SAM, gzip/bz2/xz/zstd),        │
│   `bam.rs` BGZF, `zstd.rs`, `input_specs.rs`, `atomic.rs` AtomicFileWriter   │
│ - `src/profile/` GenomeScope 2.0 fit + `ntcard.rs` approximate spectrum     │
│ - `src/smudgeplot/` + `src/report/`; `src/fuzzy/`; `src/core/` metadata     │
└─────────────────────────────────────────────────────────────────────────────┘
```

## Component Responsibilities

| Component | Responsibility | File |
|-----------|----------------|------|
| CLI entry & exit codes | Parse `Args`, apply presets, dispatch subcommands, map error chains to exit codes / machine error codes / silent 141 on EPIPE | `src/main.rs` |
| Library root | Declare public modules, forbid `print_stdout`/`print_stderr`/`dbg!` by default, enforce `panic=unwind` at compile time, re-export `KmerCounter` | `src/lib.rs` |
| CLI schema & presets | `clap` `Commands` enum, `EngineArg` (`countengine`/`compact`/`bucket`), `PresetArg` (`kmc`/`jf`), `apply_preset()` | `src/cli/args.rs` |
| Count command orchestration | Preflight flag validation, route large-k / compact / external-memory / bucket / binned-v3 / `CountEngine` paths | `src/cli/commands/count.rs` |
| Shared counting engine | `CountEngine` sequential + persistent-worker partition pipelines, flush barriers, checked stats, `CountResult` | `src/count/engine.rs` |
| Parallel chunk pipelines | 8 MiB record-aligned plain FASTA/FASTQ chunk splitting (`read_at` probes), S1 parser→owner-worker push and S2 pull/local-preagg pipelines | `src/count/pipeline.rs` |
| Prefix-binned v3 fast path | Direct prefix-binned sort-count from plain 4-line FASTQ into canonical RKDB v3 blocks, scratch spill, positional `pwrite` wave commits | `src/count/binned_v3.rs` |
| External budget engine | Strict `--memory` budget counting: in-RAM fused v3 executor (≥3 GiB) with RSS-adaptive slot spilling and slab external executor (`S_max = 32768`) | `src/count/external_memory.rs` |
| Compact counting backend | Lock-free compact table counting (`CompactKmerCounter`) with `--size` floor fallback to DashMap, v2-only prefix-bucketed output | `src/cli/commands/count_compact.rs`, `src/hash/compact_counter.rs` |
| Hash tables & local counts | `KmerCounter` (sharded `DashMap` dense `u64` / wide `u128`), per-worker `LocalKmerCounts` (single-writer hashbrown tables) | `src/hash/table.rs`, `src/hash/local.rs` |
| k-mer primitives | Right-aligned 2-bit encode/decode (`u64` ≤32, `u128` ≤64), reverse complement, canonicalization, single window extractor `for_each_window`, `SimdKmerEncoder` | `src/kmer/encoding.rs`, `src/kmer/canonical.rs`, `src/kmer/extract.rs`, `src/kmer/simd_encode.rs` |
| Large-k engine & store | `BigKmer([u64;8])` rolling scanners, P-bucket suffix-sort counter (`SufW<W>`), `RKDBK1` writer and mmap `LargeKReader` | `src/largek/kmer.rs`, `src/largek/count.rs`, `src/largek/store.rs` |
| RKDB v3 format & codecs | 64B `V3Header`, Meta TLV, `RKIX` index, `V3Writer`, `V3FileReader` mmap validator/prober, codecs 0 (`none`), 1 (`gzip`), 2 (`zlib-blocks`) | `src/database/format_v3.rs` |
| RKDB v2 format & query | 42-byte fixed header `DatabaseHeader`, `KmerEntry`, `RKDatabase`, legacy `DatabaseQuery` (`BufReader` or preloaded `Vec<KmerEntry>`) | `src/database/format.rs`, `src/database/query.rs` |
| Unified point query enum | `UnifiedQueryReader` dispatch across v2/v3/text/`.jf`/`.kmc`/`.kff`/`RKDBK1` | `src/database/query.rs` |
| Reader load-mode abstraction | `DatabaseReader` with `ReaderLoadMode::{Preload, MemoryMapped, Lazy, Pread}`, prefix/fuzzy/pattern query and pair export | `src/database/reader.rs` |
| Cross-format file sniffing | `resolve_db_kind` / `detect_database_file_kind` → `DatabaseFileKind` (`Binary`, `BinaryV3`, `Text`, `Jellyfish`, `Kmc`, `Kff`, `LargeK`) | `src/database/text_reader.rs` |
| External DB interop | Jellyfish `.jf` read/write + mmap `JfIndexReader`; KMC `.kmc_pre/.kmc_suf` read (`read_kmc_pairs`); KFF v1 `.kff` read/write | `src/database/jf_format.rs`, `src/database/external_index.rs`, `src/database/kmc_format.rs`, `src/database/kff_format.rs` |
| Pair streaming & merge | Format-agnostic pair loaders `read_db_pairs_u64*`, external streaming merge, prefix-cache merge, `TempFileManager` | `src/database/pairs_io.rs`, `src/database/streaming_merge.rs`, `src/database/prefix_cache_merge.rs` |
| Set algebra | AST/parser (`expr.rs`), pure per-key operator kernels (`kernel.rs`), streaming k-way merge executor (`exec.rs`) | `src/algebra/expr.rs`, `src/algebra/kernel.rs`, `src/algebra/exec.rs` |
| Sequence & alignment IO | `SequenceStream` over FASTA/FASTQ/SAM/BAM, compression magic sniffing, pure-Rust zstd multi-frame, BAM BGZF decoder, input lists/stdin spooling | `src/io/sequence_stream.rs`, `src/io/zstd.rs`, `src/io/bam.rs`, `src/io/input_specs.rs` |
| Atomic file output | `AtomicFileWriter` staging + rename + `OverwritePolicy` (no-clobber), cleanup on Drop/panic unwind | `src/io/atomic.rs`, `src/database/temp_lifecycle.rs` |
| Filter/trim/mask reads | `filter-reads` command (KMC-like drop, `--trim` `-t`, `--hard-mask` `-hm`) using reference DB keys and `SequenceStream` | `src/cli/commands/filter_reads.rs` |
| Genome profiling & ntCard | GenomeScope 2.0 integer-partition / negative-binomial fitting (`fit`, `analysis`), exact/approximate histogram (`histogram`, `ntcard`) | `src/profile/fit.rs`, `src/profile/analysis.rs`, `src/profile/histogram.rs`, `src/profile/ntcard.rs` |
| Smudgeplot | Coverage-pair counting (`pairs`), SMU I/O (`smu`), fishnet aggregation (`aggregate`), lambda/smudge inference (`inference`), SVG heatmaps | `src/smudgeplot/`, `src/report/smudgeplot.rs`, `src/report/smudgeplot/heatmap.rs` |
| Fuzzy & pattern query | Hamming mutation generation, `N` wildcard expansion, length normalization, parallel fuzzy query; pattern/prefix/suffix queries in `database` | `src/fuzzy/`, `src/database/pattern.rs`, `src/database/prefix_query.rs` |
| PyO3 bindings | `pyrustkmer` module registration, `PyCounter` (wraps `KmerCounter` + `CountEngine`), `PyDatabase` (wraps `Arc<DatabaseReader>`), GIL-free closures | `pyo3/src/lib.rs`, `pyo3/src/counter.rs`, `pyo3/src/database.rs` |

## Pattern Overview

**Overall:** Layered pipeline architecture with content-sniffed storage backends, strategy-dispatched counting engines, and a single canonical block-sorted container (`.rkdb` v3) as the fixed-point interchange format.

**Key Characteristics:**
- **One canonical byte output per format:** All counting paths (sequential `CountEngine`, parallel S1/S2, `--threads 1` vs `--threads N`, `--memory` external engine, and eligible `binned_v3`) target byte-identical sorted RKDB v3 output. Sorting happens before serialization; output bytes never depend on thread scheduling.
- **Content-based format detection, never extension-only:** Both sequence inputs (`SequenceStream` checks decompressed magic and first non-blank byte `>`/`@`; BAM/SAM via BGZF `BC` magic/extension/SAM header sniffing) and databases (`resolve_db_kind` checks `RKDB` version bytes, `RKDBK1\0\0`, `KMCP`, `KFF`, 9-digit `.jf` header, or `# rustkmer-text v1`) are sniffed from content.
- **Width-specialized key types without public key enums:** `k <= 32` uses `u64` dense paths, `k = 33..=64` uses right-aligned `u128`, and `k = 65..=256` uses `BigKmer([u64; 8])` on a clean isolated path so wide-key alignment cost is never imposed on small-k counting.
- **Pure-Rust codecs only (zero C/C++ compiled):** `flate2` with `zlib-rs` (`default-features = false`), `bzip2` (`libbz2-rs-sys`), `lzma-rust2` (xz/LZMA2), `ruzstd` (zstd), and `libc` only for pure FFI declarations (no C build scripts). Enforced by `scripts/ci/check_zero_c.py` (CI job in `.github/workflows/ci.yml`).
- **Streaming k-way merge for set operations:** Algebra (`src/algebra/exec.rs`), merge (`src/database/streaming_merge.rs`), and large-k merge (`src/largek/count.rs`) consume sorted `(key, count)` iterators with `BinaryHeap` k-way merging rather than loading whole databases into hash maps when streaming applies.

## Layers

**1. Entry & Interface Layer:**
- Purpose: Argument parsing, preset expansion, GIL release, error-to-exit-code / Python-exception translation.
- Location: `src/main.rs`, `src/lib.rs`, `src/cli/args.rs`, `src/cli/common_args.rs`, `pyo3/src/lib.rs`.
- Contains: `clap` derive structs, `Commands` enum, `#[pymodule]` and `#[pyclass]` bindings, `classify_error`.
- Depends on: `src/cli/commands/`, `src/error.rs`, `pyo3/src/*` wrappers.
- Used by: End users invoking `rustkmer ...` or `import pyrustkmer`.

**2. Command / Application Layer:**
- Purpose: Validate cross-flag invariants, expand/discover input files, pick concrete counting/query/merge strategy, manage atomic output and reports.
- Location: `src/cli/commands/` (`count.rs`, `count_compact.rs`, `query.rs`, `dump.rs`, `merge.rs`, `algebra.rs`, `convert.rs`, `filter.rs`, `filter_reads.rs`, `fuzzy.rs`, `prefix.rs`, `histogram.rs`, `info.rs`, `stats.rs`, `profile.rs`, `smudgeplot.rs`, `fastq_stats.rs`, `lineage_audit.rs`).
- Contains: `execute_*` functions returning `ProcessingResult<()>` or `anyhow::Result<()>` (wrapped into `anyhow` in `main.rs`).
- Depends on: `src/count/`, `src/database/`, `src/largek/`, `src/algebra/`, `src/profile/`, `src/smudgeplot/`, `src/io/`, `src/report/`, `src/lineage.rs`.
- Used by: `src/main.rs` exclusively (plus tests invoking `execute_*` directly).

**3. Counting Engine Layer:**
- Purpose: Extract k-mer windows and reduce them to exact counts under thread-count and memory-budget contracts.
- Location: `src/count/` (`engine.rs`, `pipeline.rs`, `binned_v3.rs`, `external_memory.rs`, `partition.rs`, `batch.rs`, `sorted_write.rs`), `src/hash/` (`local.rs`, `table.rs`, `compact_counter.rs`, `filtering.rs`), `src/largek/count.rs`.
- Depends on: `src/kmer/extract.rs` (`for_each_window`), `src/kmer/simd_encode.rs`, `src/io/sequence_stream.rs`, `src/database/format_v3.rs` (for direct v3 streaming writers), `src/io/atomic.rs`.
- Used by: CLI `count` and PyO3 `PyCounter` file-loading (`pyo3/src/counter.rs`).

**4. Database / Storage Abstraction Layer:**
- Purpose: Serialize, validate, mmap/pread/preload, and query sorted k-mer databases; abstract over internal RKDB versions and external formats.
- Location: `src/database/` (`format_v3.rs`, `format.rs`, `reader.rs`, `query.rs`, `external_index.rs`, `jf_format.rs`, `kmc_format.rs`, `kff_format.rs`, `text_reader.rs`, `pairs_io.rs`, `probe.rs`, `index.rs`, `streaming_merge.rs`, `prefix_cache_merge.rs`), `src/largek/store.rs`.
- Contains: Format codecs, bucket directory structures, reader backends (`ReaderBackend`), external index readers, merge iterators.
- Depends on: `memmap2`, `byteorder`, `flate2`, `sha2`, `src/kmer/`, `src/fuzzy/`, `src/io/atomic.rs`.
- Used by: Query/dump/stats/info/merge/algebra/convert/filter commands and PyO3 `PyDatabase`.

**5. Domain Computation Layer:**
- Purpose: Format-agnostic domain math and algorithms (algebra AST/kernels, GenomeScope fitting, ntCard sampling, smudgeplot statistics, fuzzy mutation generation).
- Location: `src/algebra/` (`expr.rs`, `kernel.rs`), `src/profile/` (`model.rs`, `distribution.rs`, `partitions.rs`, `fit.rs`, `optimize.rs`, `analysis.rs`, `ntcard.rs`), `src/smudgeplot/`, `src/fuzzy/` (`mutation.rs`, `wildcard.rs`, `normalization.rs`).
- Depends on: Standard Rust + `serde`/`serde_json` (AST JSON), `rayon` (where parallel).
- Used by: Command handlers, report renderers (`src/report/`), and storage readers (`reader.rs` fuzzy methods).

**6. IO & Platform Infrastructure Layer:**
- Purpose: Streaming decompression/record parsing, atomic file replacement, temp dir lifecycle, system resource probing, logging/monitoring.
- Location: `src/io/` (`sequence_stream.rs`, `bam.rs`, `fasta.rs`, `fastq.rs`, `zstd.rs`, `input_specs.rs`, `atomic.rs`, `discovery.rs`, `mmap.rs`, `system_info.rs`), `src/memory/`, `src/core/monitoring.rs`, `src/config/`.
- Depends on: `flate2` (`zlib-rs`), `bzip2`, `lzma-rust2`, `ruzstd`, `libc` (e.g. `posix_fadvise` hints on Linux, cfg-gated), `sysinfo`, `tempfile`.
- Used by: All upper layers.

## Data Flow

### Counting Path Dispatch (`rustkmer count -k K -i ... -o OUT`)

`execute_count` (`src/cli/commands/count.rs:43`) routes in a fixed priority order after `apply_preset()` (`src/cli/args.rs:804`):

1. **Large-k (`k > 64`):** Immediately delegates to `crate::largek::execute_largek_count(args)` before v2/v3 preflight. See Large-k flow below.
2. **Preflight validation (v2/v3/compact/memory rules):** `--compress-blocks` implies `format_version = 3` and requires a file output (not `-`); rejects `format_version == Some(2)`, `--engine compact`, `--no-sort` on v3/external, text output on v3/external. `--engine compact` defaults `format_version` to 2 and rejects `--memory` / v3.
3. **Compact engine (`--engine compact`):** Delegates to `crate::cli::commands::count_compact::execute_count_compact` (`src/cli/commands/count_compact.rs`). Uses `CompactKmerCounter` (`src/hash/compact_counter.rs`) when `k <= 32` and `--size` meets `lsize >= 2k - 32` (`minimal_size_for_compact_floor`); otherwise falls back to sharded DashMap with a stderr warning (or fails when `--strict-engine` is passed). Writes RKDB v2 via prefix-bucketed output.
4. **External budget / bucket (`--memory SPEC` or `--engine bucket`):** Calls `run_external_budget_count` (`src/count/external_memory.rs`, request builder in `src/cli/commands/count.rs:1345`).
   - Budget grammar parsed by `parse_memory_size_bytes` (`KiB/MiB/GiB`, `K/M/G` = 1024-based, `KB/MB` = 1000-based, bare bytes, or `N%` of system RAM; minimum `MIN_BUDGET_BYTES = 4 MiB`).
   - **In-RAM fused v3 executor** (`format_version == 3` file output and `budget >= 3 GiB`): Pass 1 extracts into per-slot `Vec` arrays and sorts in parallel; if `RssAnon > 0.8 * budget`, whole sorted slot runs spill to disk with exact per-range slice indexes. Pass 2/3 processes `2^r_bits` lex ranges in parallel waves, gathers RAM slices and `pread` spill extents, dedups, encodes 512-key v3 blocks, and writes waves in global ascending order straight to the atomic output `Write` handle. Zero intermediate stage files when no spill is needed.
   - **Slab external executor** (other budgets, v2, stdout, or RAM overflow fallback): Recycles fixed `BLOCK_KEYS = 16384` block pools binned by `p_coarse = min(p, 8)` coarse prefix bits. Pass 2 sorts/dedups each coarse bin and stages v3 blocks (or `(key, count)` pairs); Pass 3 assembles the atomic v3 file (or streams v2/v3 stdout). Recursive median split keeps every leaf bucket `<= S_MAX_LEAF_KEYS = 32768` unique keys (`MAX_SPLIT_DEPTH = 24` cap).
5. **Prefix-binned v3 fast path (`binned_v3`):** For `EngineArg::Countengine`, `format_version == 3` file output, and eligible plain uncompressed 4-line FASTQ inputs, `try_execute_binned_v3_count` (`src/cli/commands/count.rs:690`) calls `try_binned_v3_into_file` (`src/count/binned_v3.rs`).
   - Pass 1 parses record-aligned 8 MiB chunks in `N` scoped OS threads, routing raw `u64` keys into `2^p_coarse` coarse prefix bins (`p_coarse <= 8`, `p_coarse <= prefix_bits_for_k(k)` so each v3 bucket lies wholly inside one coarse bin). Live raw `u64` buffers are budgeted (`LIVE_KEY_BUDGET_TOTAL = 96 * 1024 * 1024` keys); exceeding budget spills positional `u64` runs to scratch files.
   - Pass 2 sorts each coarse bin in place (pdqsort-style), run-length counts equal keys with checked `u64`, applies `CountFilter`, and encodes canonical v3 blocks via `encode_v3_block_pairs`.
   - Bounded waves `pwrite` encoded bin bytes to disjoint file offsets, then worker 0 (main thread) writes `RKIX` index, `V3Header`, and Meta TLV via `write_v3_index_header_meta` and atomically commits.
   - On ineligibility or pre-commit input surprise, returns `BinnedAttemptError::Fallback` → `try_execute_binned_v3_count` returns `Ok(false)` with **zero committed output bytes**, and `count.rs` falls through to `CountEngine` from scratch. Non-fallback errors return `BinnedAttemptError::Proc` (hard failure).
6. **Shared `CountEngine` (default fallback for all `k <= 64` in-memory counting):**
   - Producer reads records via `SequenceStream` (`src/io/sequence_stream.rs`), sniffs format via `detect_sequence_kind` (`src/cli/commands/count.rs:31`).
   - For uncompressed plain FASTA/FASTQ ≥ 4 MiB (`MIN_PARALLEL_FILE_BYTES`), `src/count/pipeline.rs` attempts record-boundary-aligned byte chunking (`PARALLEL_CHUNK_BYTES = 8 MiB`, `S2_PULL_CHUNK_BYTES = 2 MiB` for S2 pull):
     - **S1:** Multiple parser threads extract keys with `SimdKmerEncoder` (`k <= 32`) or `u128` `for_each_window` (`k = 33..=64`) and push partition-tagged batches into bounded queues owned by single-writer partition workers (`LocalKmerCounts` hashbrown tables). Backpressure via `InFlightLimiter` (`MAX_IN_FLIGHT_KEYS = 6 * 1024 * 1024`) and `BatchVecPool` recycling.
     - **S2:** Workers pull atomic chunk indices, pre-aggregate locally in L2-sized `hashbrown` maps (`S2_LOCAL_AGG_CAP = 65536`), and send partition delta batches (`CountBatch::DenseAdd` / `WideAdd`) to owning workers — no CAS contention on shared tables.
     - If boundary alignment fails (multiline FASTQ or oversized record), `pipeline.rs` returns `Ok(None)` **before sending any batch**, falling back cleanly to sequential `SequenceStream` record streaming on persistent workers.
   - `threads == 1` (`src/count/engine.rs`): Caller thread increments directly into `LocalKmerCounts` partition tables (`partition_of(key, layout)` in `src/count/partition.rs` guarantees each key maps to exactly one partition and one worker). No channels, no workers, no locks.
   - `threads > 1`: Exactly `N` named OS threads `rustkmer-count-{i}` (never rayon tasks for blocking `recv`) own disjoint partition ranges and bounded `sync_channel` queues (`DEFAULT_QUEUE_BATCHES = 8` batches of `DEFAULT_KEYS_PER_BATCH = 4096` keys). At file boundaries, producer flushes non-empty buffers and sends `CountBatch::Flush { token }`; FIFO ordering guarantees the matching `WorkerStat::Flush` ack reflects all prior batches for exact `FileStats`.
   - Output reduction: `CountResult::into_dense_tables` / `into_dense_pairs_u64` sorts keys and writes via `src/count/sorted_write.rs` (`write_sorted_dense_v3` / `write_sorted_dense_v2`) or streams v3 blocks directly, atomically committed through `AtomicFileWriter`.

### Large-k (`k = 65..=256`) P-Bucket Suffix-Sort Flow

1. `src/largek/count.rs::execute_largek_count` rejects unsupported combinations with `ProcessingError::usage` (exit 2): `-o -` stdout, `--engine compact`, `--engine bucket` / `--memory`, `--format-version 2`, `--compress-blocks`.
2. `count_largek_paths` → `count_binned_dispatch`:
   - Chooses `p_bits` via `choose_prefix_bits` (default target `DEFAULT_PREFIX_BITS = 14`, scaled by input byte volume so bucket suffix arrays fit cache/RAM budgets).
   - Scans records via `RollingBigKmerScanner` (`src/largek/kmer.rs`) into `2^p_bits` prefix buckets, storing only the compact suffix `SufW<W>` (`[u64; W]` where `W = ceil((2*k - p_bits)/64)` dispatched const-generically for `W = 2..=8`, minimum `W = 2`) — avoids storing full 64-byte `BigKmer` keys per occurrence.
   - Partitions buckets across `threads` workers; each bucket sorts its `SufW<W>` suffix array and run-length counts equal suffixes, reconstructing full `BigKmer` via `key_from_suffix`.
   - Emits concatenated sorted unique `(BigKmer, u64)` records after `CountFilter`.
3. Serialization (`src/largek/store.rs`): Writes `RKDBK1` (`LARGEK_MAGIC = *b"RKDBK1\0\0"`, `LARGEK_HEADER_LEN = 24`) atomically via `write_largek_db` / `write_largek_db_bodies`.
   - Header byte 12 stores `count_width` chosen adaptively by `count_width_for_max(max_count)` (`1`, `2`, `4`, or `8` bytes LE; header byte `0` is interpreted as legacy `8`).
   - Each fixed-stride record is `kb = ceil(2k/8)` big-endian key bytes followed by `count_width` little-endian count bytes, sorted strictly ascending by key.
4. Merge of large-k DBs goes through `merge_largek_databases` (invoked from `src/cli/commands/merge.rs:187`), doing multi-way `BinaryHeap` merge over `LargeKReader::for_each` streams.

### Query Paths (`mmap` / `pread` / `preload`)

There are **two** high-level reader types in `src/database/` — pick deliberately (see Anti-Patterns):

**A. `UnifiedQueryReader` (`src/database/query.rs:314`) — cross-format point-query facade (CLI query/filter):**

1. Calls `resolve_db_kind(p, db_format)` (`src/database/text_reader.rs`) to classify content into `DatabaseFileKind`.
2. Variant selection in `UnifiedQueryReader::open_with_format`:
   - `Binary` (RKDB v2): `UnifiedQueryReader::Binary(DatabaseQuery::open(p, preload)?)` (`src/database/query.rs:18`). `preload == true` reads all `KmerEntry` into `cached_entries: Vec<KmerEntry>` for in-memory binary search; `preload == false` seeks/reads through `BufReader<File>` per query (binary search via seek offsets). Neither v2 `DatabaseQuery` path uses mmap — mmap for v2 lives in `DatabaseReader`.
   - `BinaryV3` (RKDB v3): `UnifiedQueryReader::BinaryV3(Box<V3FileReader::open(p)?)`. `V3FileReader` memory-maps the whole file read-only, validates header/TLV/bucket directory/block offsets at open (`parse_v3_structure` / `validate_v3_slice`), and answers point queries via bucket `RKIX`/prefix lookup + `probe_str` binary search inside decoded blocks. Only uncompressed `codec = 0` (`CODEC_NONE`) is mmap-queryable; `codec = 1` (`CODEC_GZIP`) is rejected with exit code 4 and message telling the user to run `rustkmer convert --decompress` (`src/database/format_v3.rs:904`). `codec = 2` (`CODEC_ZLIB_BLOCKS`) is accepted by `V3FileReader` and decompresses the selected 512-key block on demand (never decompressing the whole file).
   - `Text`: `TextDbReader::from_file` (`src/database/text_reader.rs`) → `UnifiedQueryReader::Text`.
   - `LargeK`: `LargeKReader::open` (`src/largek/store.rs`) → `UnifiedQueryReader::LargeK` — mmap'd `RKDBK1` with a 12-bit prefix lookup table (`PREFIX_LUT_BITS = 12`, 4096 entries) bounding binary search to the key's prefix slice (`query_key`).
   - `Jellyfish` (`.jf`): **mmap index first, full decode fallback**:
     1. Tries `JfIndexReader::open(p)` (`src/database/external_index.rs`). On success returns `UnifiedQueryReader::ExternalIndex(ExternalIndexReader::Jf(r))` — **zero full-file load**. It memory-maps the `.jf` file and binary-searches `pos = matrix1.times(key) & (size - 1)` over `(pos, key)` sorted records, scanning only the short equal-`pos` run. `open` validates `(pos, key)` monotonicity on a uniform sample and returns `Err` if `matrix1`/`size` are missing or order is non-monotonic.
     2. On `JfIndexReader::open` failure, falls back to `jf_format::read_jf_pairs(p)` (full sequential decode into `Vec<(u128, u64)>`) wrapped as `UnifiedQueryReader::SortedExternal { info, pairs }` and binary-searched per query.
   - `Kmc` (`.kmc_pre` / `.kmc_suf`): **parallel mmap decode to sorted Vec, then binary search** (not the LUT mmap index — note `external_index.rs` module doc mentions KMC LUT indexing, but `ExternalIndexReader` at `src/database/external_index.rs:254` currently only has the `Jf` variant):
     1. `UnifiedQueryReader` calls `kmc_format::read_kmc_pairs(p)` directly.
     2. `read_kmc_pairs` (`src/database/kmc_format.rs:301`) reads the prefix LUT from `.kmc_pre` via positional read (`read_exact_at` at byte offset `12`), then **memory-maps `.kmc_suf`** (`MmapOptions::new().map(&suf_file)`) and walks fixed-size `rec_size = suf_size + counter_size` records as contiguous byte slices with zero per-record `read()` syscalls (replacing per-record 10–20 byte reads).
     3. It combines `lut_prefix_len` prefix bits from the LUT cursor with suffix bytes (`suf_bits`) into right-aligned `u128` internal keys, filters by header `min_count`/`max_count` and `cnt != 0`, then runs rayon `pairs.par_sort_unstable_by_key(|p| p.0)` plus in-place adjacent compaction summing duplicate counts with `checked_add` (KMC LUT buckets are non-overlapping and sorted within buckets, but this pass canonicalizes KMC1/unsorted layouts to strictly ascending unique keys).
     4. Wraps `(pairs, info)` as `UnifiedQueryReader::SortedExternal` and answers `query_kmer` via `binary_search_by_key` (canonicalizing query key first if `info.canonical`).
   - `Kff` (`.kff`): `kff_format::read_kff_pairs(p)` decodes KFF `'r'` blocks (using rayon `par_sort_unstable_by_key` for parallel-sorted KFF sections) into `SortedExternal { info, pairs }` binary search.
   - Batch queries (`query_multiple`): `BinaryV3` (`probe_str` loop, missing → `0`), `ExternalIndex`, `Text` use dedicated per-reader loops; others loop `query_kmer` mapping `None` to `0` in the `Vec<(String, u64)>` return (contrast `DatabaseReader`/`query_kmer` which distinguishes `None`).

**B. `DatabaseReader` (`src/database/reader.rs:92`) — explicit-load-mode reader for RKDB v2/v3 (and pair-loaded `.jf`/`.kmc`/`.kff`) with rich prefix/fuzzy/pattern queries (PyO3):**

- Supported inputs for `DatabaseReader::open_with_mode` (`src/database/reader.rs:234`): `BinaryV3` (`open_v3`), `Binary` (`open_v2`), and external `Jellyfish`/`Kmc`/`Kff` — the latter three decode all pairs via `read_jf_pairs`/`read_kmc_pairs`/`read_kff_pairs` into `ReaderBackend::SortedPairs(Vec<(u128, u64)>)` (sorted in-memory binary search, no mmap on the external container). `DatabaseFileKind::Text` is rejected with a hint to use `TextDbReader`; `DatabaseFileKind::LargeK` is rejected with `usage` pointing to `UnifiedQueryReader`.
- `ReaderLoadMode` variants (`src/database/reader.rs:51`):
  - `Preload`: Copies the v3 data section (`data_offset..index_offset`) into `preloaded_bytes: Vec<u8>` (or all v2 records into memory for v2); queries read byte slices from RAM with no page faults or mmap lookups at query time.
  - `MemoryMapped` / `Lazy`: Serves queries from the read-only `Mmap` pages of `V3FileReader` / v2 mmap (`ReaderBackend::V3Mmap` or v2 `ReaderBackend` with `mmap: Some(Mmap)`). `Lazy` and `MemoryMapped` share the mmap byte-supply path (lowest upfront copy; OS demand-paging governs residency).
  - `Pread`: For uncompressed `codec=0` v3, **drops the `Mmap` handle entirely** (`drop(mmap)` in `open_v3`, `src/database/reader.rs:299`) and uses `ReaderBackend::V3Pread { file, meta: V3PreadMeta }` with positional `read_at` (`std::os::unix::fs::FileExt`) / `seek_read` (Windows `FileExt`) to read only the target block header/key/count byte spans — zero mmap VMA reservation, safe for huge DBs or concurrent multi-process random probes without mapping pressure. For `codec=2` (`CODEC_ZLIB_BLOCKS`) or v2, `Pread` falls through to the mmap path (guard at `src/database/reader.rs:283`).
- Provides richer query surface than `UnifiedQueryReader`: `query_encoded(u128)`, `query_kmer`, `query_prefix` / `query_prefix_stream`, `query_pattern` (`src/database/pattern.rs`), `fuzzy_query` (`src/fuzzy/`), `for_each_entry`, `for_each_entry_range`, `for_each_page`, `dump_pairs`, plus atomic `IndexStatsAtomic` probe statistics.
- PyO3 `PyDatabase` (`pyo3/src/database.rs:524`) holds `Arc<DatabaseReader>` (opened inside `py.detach`), maps Python `LoadMode` onto `ReaderLoadMode`, and releases the GIL (`py.detach`) on point, batch, prefix, fuzzy, merge, and export operations.

### RKDB v3 Codecs and Block Layout (`src/database/format_v3.rs`)

- Physical layout: fixed 64-byte `V3Header` (magic `RKDB`, version `3` LE at bytes `4..6`, `codec` byte at offset `10`) → Meta TLV block (`V3Metadata`: creation parameters, input SHA-256 digests via `V3InputDigest`, tool version/provenance, input file hashes) → 512-key default blocks (`DEFAULT_BLOCK_KEYS = 512`) organized into prefix buckets (`V3BucketEntry`, bucket prefix bits via `prefix_bits_for_k(k)` and `bucket_id_of`) → `RKIX` bucket/block index (`index_offset`) at tail. Keys inside blocks are lexicographically sorted and prefix/delta encoded; counts use adaptive `count_width` (1/2/4/8 bytes) or varint encoding depending on codec.
- Codec `0` (`CODEC_NONE`): Uncompressed blocks. Canonical fixed-point format: any thread count, budget executor, or `convert --decompress` produces byte-identical `codec=0` files. Directly mmap-queryable.
- Codec `1` (`CODEC_GZIP`): Whole-file gzip archive of a complete `codec=0` v3 byte stream (`write_gzip_archive_from_file`), outer header records uncompressed size and SHA-256 so `decompress_gzip_archive_to_file` / `decompress_gzip_archive_to_memory` verify integrity and restore byte-identical `codec=0` files. Treated as an archival transport format only — point query/dump/stats/mmap open reject it with exit code 4 until decompressed via `rustkmer convert --decompress`.
- Codec `2` (`CODEC_ZLIB_BLOCKS`): Per-block compression (`V3CompressedBlockWriter`, `--compress-blocks` or `convert --compress-blocks`). Each 512-key block body is independently prefix-delta + count varint/LE encoded and zlib-deflated (`flate2` `zlib-rs`, level 3), with `block_rel_offsets` indexing physical block spans. Directly point-queryable (`probe_str` decompresses only the probed block) without full-file decompression. Note: `DatabaseReader` with `ReaderLoadMode::Pread` uses the mmap backend for codec 2.

### Database Conversion & Merge (`convert`, `merge`)

- `convert` (`src/cli/commands/convert.rs`):
  - Reads source pairs/info via `src/database/pairs_io.rs` (`read_db_pairs_u64_with_format`, `read_db_summary_info_with_format`) supporting RKDB v2/v3, text, `.jf`, `.kmc`, and `.kff` (via `resolve_db_kind` / `DbFormatArg`).
  - Converts between RKDB v2 (`--format-version 2`), canonical RKDB v3 (default / `--format-version 3`, via `write_v3_sorted_to_file*`), gzip v3 archive (`--compress`), decompressed v3 (`--decompress` via `decompress_gzip_archive_to_file`), per-block compressed v3 (`--compress-blocks`), Jellyfish `.jf` (`write_jf_file`), and KFF `.kff` (`write_kff_file`). KMC output is intentionally **not** written by rustkmer 1.0.0 (`src/database/kmc_format.rs:9` doc: users export `.rkdb`/text/KFF and convert with official `kmc_tools`).
- `merge` (`src/cli/commands/merge.rs`):
  - Routes `k > 64` databases to `merge_largek_databases` (`src/largek/count.rs`).
  - For `k <= 64`, supports external streaming merge (`src/database/streaming_merge.rs` `ExternalMerger` / `StreamingMergeIterator` / `DatabaseStreamIterator`, `BinaryHeap` k-way merge of sorted runs) and external sort/prefix-cache merge (`src/database/prefix_cache_merge.rs` `ExternalSortMerger`) configured by `MergeStrategy` / `MergeConfig` (`src/database/merge_config.rs`).
  - Temp directories use process-unique `tempfile::TempDir` under `rustkmer-merge-*` managed by `src/database/temp_lifecycle.rs` for RAII cleanup even on error/panic unwind.

### Set Algebra Flow (`src/algebra/`)

1. `src/cli/commands/algebra.rs` parses expression strings (`parse_expr`, `parse_filter_expr` in `src/algebra/expr.rs`) or JSON (`Expr::from_json_str`) into an `Expr` tree (`NaryOp`: union/intersection/difference/etc., `UnaryOp` with count threshold/scale/clamp params, `LabelOp` for multi-label sets, `SimilarityMetric` for Jaccard/etc.). Static validation enforces `MAX_AST_DEPTH`, `MAX_NARY_INPUTS`, `MAX_LABEL_SAMPLES`, non-negative/non-zero parameter rules (`Expr::validate_static`).
2. `src/algebra/exec.rs` (`execute_to_path`, `evaluate_to_sorted_vec`, `evaluate_with_loader`, `compute_similarity`) evaluates AST nodes by **streaming sorted merge joins** over leaf database streams (opened through `pairs_io` / `DatabaseStreamIterator`, reusing `UnifiedQueryReader`/`DatabaseReader` where label sampling requires random probes), combining sorted runs with `BinaryHeap` k-way cursors. Pure single-key math is isolated in `src/algebra/kernel.rs` (`eval_unary`, `eval_nary`, `eval_label_nary_bits`, `SimilarityStats`), so adding an operator means adding AST variant + parser name + pure kernel + k-way stream branch, with golden tests in `tests/algebra_*_tests.rs` and spec `docs/algebra-semantics-spec.md`.
3. Output streams to an atomic RKDB v2/v3 or text file via `OutputConfig`; label evaluation produces `LabelEvalResult`. Semantics frozen by `rustkmer-algebra-semantics-v1` (`docs/algebra-semantics-spec.md`).

### Filter-Reads, Fuzzy, and Smudgeplot Flows

- **`filter-reads` (`src/cli/commands/filter_reads.rs`)**: No `src/filter_reads.rs` exists — implementation lives entirely in the command module (unit tests in `tests/bam_sam_and_filter_reads_tests.rs`).
  - Loads reference keys from `.rkdb` (v2/v3), `.jf`, `.kmc`, or `.kff` into `RefKeys` (`src/cli/commands/filter_reads.rs:160`) using foldhash sets (`foldhash::fast::RandomState`) filtered by `--db-min-count`/`--db-max-count`. Inherits default `k` and `canonical` from reference DB header unless overridden by `-k` / `-C` / `--no-canonical`.
  - Streams input reads via `SequenceStream` (supporting FASTA/FASTQ, `.gz`/`.bz2`/`.xz`/`.zst` compressed, `.bam`, `.sam`). Only `ACGT` windows count as valid.
  - Three mutually exclusive modes: default drop (`--min-kmers` / `--max-kmers` as fraction `<1.0` of `floor(n_windows * cutoff)` or absolute count `>=1`), `--trim` (KMC `-t`: truncate to `first_invalid + k - 1`, drop zero-valid-stub reads), and `--hard-mask` (KMC `-hm`: set bases covered by invalid windows to `N`, preserve quality, keep all reads).
  - Writes atomically via `AtomicFileWriter` (with `GzEncoder` wrapper when output ends in `.gz`), honoring `--no-clobber` (exit 3).
- **Fuzzy query:** `src/fuzzy/` builds mutation/wildcard expansions (`mutation.rs` Hamming-distance substitutions bounded by `max_mutations`, `wildcard.rs` `N` expansion bounded by `max_variants`, `normalization.rs` query length normalization). Execution runs either against a file via `FuzzyQueryEngine` (`src/fuzzy/query.rs`, `src/fuzzy/expansion.rs`, `src/fuzzy/performance.rs` batching/parallelism) or directly against an open `DatabaseReader` via `DatabaseReader::fuzzy_query` (`src/database/reader.rs:1281`). Surfaces: CLI `fuzzy` and `fuzzy-query-batch` (`src/cli/commands/fuzzy.rs`, note `main.rs` converts inline `Commands::FuzzyQuery`/`FuzzyQueryBatch` enum fields into `FuzzyQueryArgs`/`FuzzyQueryBatchArgs`), PyO3 `PyFuzzyQuery` (`pyo3/src/fuzzy_query.rs`).
- **Smudgeplot:** `src/smudgeplot/pairs.rs` extracts coverage pairs from RKDB or sequence inputs; `src/smudgeplot/smu.rs` reads/writes 3-column `.smu` tables; `src/smudgeplot/aggregate.rs` builds the fishnet grid and local aggregation/reannotation; `src/smudgeplot/inference.rs` estimates lambda and calls smudges. CLI `src/cli/commands/smudgeplot.rs` renders SVG heatmaps/reports through `src/report/smudgeplot.rs`, `src/report/smudgeplot/heatmap.rs`, and `src/report/svg.rs`.

### BAM / SAM Input Flow (`src/io/`)

- `SequenceStream::open` (`src/io/sequence_stream.rs:240+`) checks extension (`.bam`, `.sam`) and magic bytes (`has_bgzf_bc_magic` — gzip FEXTRA with `BC` subfield — for BAM; SAM `@` header / alignment column pattern for SAM) before choosing a backend:
  - **BAM:** `BamReader` (`src/io/bam.rs`) wraps `flate2::read::MultiGzDecoder` (pure-Rust `zlib-rs` backend) to stream BGZF members without loading decompressed BAM into memory. Validates `BAM\x01` magic, reads reference dictionary, and iterates `block_size`-prefixed records. Skips unmapped/secondary/supplementary flags (`(flag & 0x0900) != 0` plus unmapped check — see `src/io/bam.rs:282`), decodes packed 4-bit SEQ nibbles (`=ACMGRSVTWYHKDBN`), reverse-complements bases for reverse-strand alignments (`flag & 0x10`, `src/io/bam.rs:318`) to emit forward reference-strand sequences consistent with KMC `-fbam`. Currently extracts full `SEQ` (CIGAR bounds validated at `src/io/bam.rs:272` rather than CIGAR-clipping bases; aligned-section counting therefore follows KMC `-fbam` record inclusion semantics verified against KMC 3.2.4).
  - **SAM:** Handled in `src/io/sequence_stream.rs` — skips `@` header lines, parses tab-separated alignment fields, applies equivalent flag filtering and reverse-strand reverse-complementing, reuses `bam_scratch` buffers to avoid per-record allocation.
- Compression detection for FASTA/FASTQ uses magic bytes via `CompressionType` (`src/io/fastq.rs`) and pure-Rust decoders: gzip (`flate2`), bzip2 (`bzip2`), xz/LZMA (`lzma-rust2`), zstd (`src/io/zstd.rs` over `ruzstd` supporting multi-frame, skippable frames, and trailing garbage checks). Filenames/extensions may lie (tested by `tests/fixtures/input_formats/` disguised-extension fixtures).
- Input expansion (`src/io/input_specs.rs::expand_inputs`) resolves `-i` tokens, `--file-list` files (whitespace/newline separated, `#` comment lines ignored), and `-` stdin (at most one `-` across all inputs; stdin spooled into a `tempfile::TempDir` whose `stdin_guard` must stay alive until counting finishes).

### PyO3 Call Flow (`pyo3/src/`)

1. `pyrustkmer` module init (`pyo3/src/lib.rs`) registers classes and functions `algebra`, `algebra_similarity`, `filter_expr` (in `pyo3/src/algebra_py.rs`), plus `__version__` (deliberately added via `m.add` so maturin shim star-import exports it; `pyo3/tests/test_version.py` uses it to detect stale `.so` builds).
2. `PyCounter` (`pyo3/src/counter.rs`) wraps `rustkmer::KmerCounter` (`src/hash/table.rs`).
   - File ingestion (`add_from_fasta` / `add_from_fastq`) converts Python args to owned `String`/`usize` before calling `py.detach(move || count_file_into_counter(...))` which drives the **shared `CountEngine`** (`src/count/engine.rs`) and merges results into the counter. GIL is never held while rayon or worker threads run (rayon workers have no GIL access).
   - Single-kmer `increment` and short-string `add_sequence` deliberately keep the GIL (sub-millisecond; `py.detach` overhead would dominate — documented in `pyo3/src/counter.rs:246,300`).
   - `save_database` sorts and writes v2/v3 inside `py.detach`; `pyo3/tests/test_save_database_byte_identity.py` pins Python-saved DB byte identity with CLI output.
3. `PyDatabase` (`pyo3/src/database.rs`) wraps `Arc<DatabaseReader>` (no divergent private `BTreeMap` copy), so Python queries share the exact `DatabaseReader` semantics and concurrency. All read-heavy or write-heavy methods release the GIL with `py.detach`. `pyo3/tests/test_v3_algebra_gil.py` and `test_counter_concurrency.py` enforce multi-threaded GIL behavior.
4. Both `src/lib.rs` and `pyo3/src/lib.rs` emit `compile_error!` when built with `panic = "abort"`, and `[profile.release]` in `Cargo.toml` sets `overflow-checks = true` and leaves panic strategy as `unwind` so Rust panics become catchable `pyo3_runtime.PanicException` and atomic writers clean up staging files on unwind.

## Key Abstractions

**`CountEngine` / `EngineConfig` / `CountResult`:**
- Purpose: Uniform counting pipeline contract over record streams independent of thread count.
- Examples: `src/count/engine.rs`, `src/count/batch.rs` (`CountBatch`), `src/count/partition.rs` (`PartitionLayout`, `partition_of`, `mix64`).
- Pattern: Single producer + single-owner hash-partition tables (partitioned actor model). `PartitionLayout` maps hash partitions to `0..N` workers via `worker_range`.

**`SequenceStream` / `SequenceRecord`:**
- Purpose: Unified streaming record iterator across FASTA, FASTQ, BAM, SAM and all supported compressions without materializing files.
- Examples: `src/io/sequence_stream.rs` (`SequenceFormat::{Fasta, Fastq}`, `SequenceRecord`), `src/io/bam.rs` (`BamReader`).
- Pattern: Pull-based iterator (`next_record` style) with scratch buffer reuse and checked window-skipping stats.

**`for_each_window` (single window extractor):**
- Purpose: One canonical sliding-window implementation that skips ambiguous (non-ACGT) bases and canonicalizes (`min(fwd, rc)`) identically across engines.
- Examples: `src/kmer/extract.rs` (`for_each_window`, `WindowSummary`, `WindowError`), `src/kmer/simd_encode.rs` (`SimdKmerEncoder` for dense ASCII code mapping at `k <= 32`).
- Pattern: Callback/closure emission (`F: FnMut(...) -> ...`) avoiding intermediate `Vec` allocation of windows; summary counts skipped windows/ambiguous bases for `FileStats`.

**`V3FileReader` / `V3Writer` / `V3CompressedBlockWriter`:**
- Purpose: Validated read-only mmap handle (`V3FileReader`) and canonical serializers (`V3Writer`, `V3CompressedBlockWriter`) for RKDB v3.
- Examples: `src/database/format_v3.rs`.
- Pattern: Fail-fast structural validation at open (all offsets, lengths, magic, codec byte validated once); point queries then run unchecked-by-allocation but slice-bounds-checked over immutable mmap.

**`DatabaseReader` (`ReaderLoadMode`) vs `UnifiedQueryReader`:**
- Purpose: `DatabaseReader` abstracts *byte supply strategy* (`ReaderBackend::{V2, V3Mmap, V3Pread, SortedPairs}` backed by preload / mmap / pread) with rich prefix/fuzzy/pattern query methods; `UnifiedQueryReader` abstracts *file format/container family* (RKDB, text, JF mmap index or sorted pairs, KMC/KFF sorted pairs, RKDBK1).
- Examples: `src/database/reader.rs`, `src/database/query.rs`.
- Pattern: Strategy enum inside backend struct (`ReaderBackend`) for `DatabaseReader`; sum-type enum dispatch for `UnifiedQueryReader`.

**`BigKmer` and `SufW<W>`:**
- Purpose: `BigKmer([u64; 8])` represents `k <= 256` keys with 2-bit limbs; `SufW<W>` stores only non-prefix suffix limbs inside a P-bucket during sort-count to reduce working set.
- Examples: `src/largek/kmer.rs` (`BigKmer`, `RollingBigKmerScanner`), `src/largek/count.rs` (`top_prefix`, `extract_suffix`, `SufW`).
- Pattern: Const-generic limb-width specialization (`count_binned_buckets::<W>` macro dispatch for `W = 2..=8`) eliminating per-comparison branch overhead on limb count.

**`Expr` AST + pure `kernel` + streaming `exec`:**
- Purpose: Separates operator semantics (pure functions over one key's counts) from data movement (k-way sorted streaming merge).
- Examples: `src/algebra/expr.rs` (`Expr`), `src/algebra/kernel.rs`, `src/algebra/exec.rs`.
- Pattern: Interpreter over a self-validating AST (string and JSON parsers both funnel into `Expr::validate_static`).

**`AtomicFileWriter` and `tempfile::TempDir`:**
- Purpose: Guarantee no partial/corrupt database file is ever visible at the target path, even on panic unwind or I/O error, and support `--no-clobber` (exit code 3).
- Examples: `src/io/atomic.rs` (`AtomicFileWriter`, `OverwritePolicy`), `src/database/temp_lifecycle.rs`, `src/database/streaming_merge.rs` (`TempFileManager`).
- Pattern: Write-to-unique-sibling-staging-file → flush/sync → atomic `rename` on explicit commit; Drop cleans up staging files if not committed.

## Entry Points

**CLI Binary:**
- Location: `src/main.rs` (`fn main()`, `fn execute_command(args: Args)`).
- Triggers: `cargo build --release --bin rustkmer` (defined in `Cargo.toml` `[[bin]]`), direct CLI invocation, conda/bioconda packages (`packaging/bioconda/`, `scripts/ci/`).
- Responsibilities: `Args::parse()` (`clap`), `args.command.apply_preset()` (`PresetArg::Kmc` sets `canonical = true` and `min_count = 2` with exact u64 semantics; `PresetArg::Jf` aligns with Jellyfish `canonical = false` unless `-C` and `min_count = 1` — non-destructive so explicit user flags win), pre-validation of query args via `validate_query_args` (`src/cli/commands/query.rs`), dispatching `Commands::*` to `execute_*`, error classification (`classify_error`), `env_logger` init (`RUST_LOG`, default `info`).

**Rust Library Crate:**
- Location: `src/lib.rs`.
- Triggers: Dependent Rust crates or integration tests (`tests/*.rs` import `rustkmer::...`).
- Responsibilities: Public module tree, `KmerCounter` convenience re-export, error type re-exports (`KmerError`, `ProcessingError`, `ProcessingResult`), compile-time `panic=unwind` guard.

**PyO3 Extension Module:**
- Location: `pyo3/src/lib.rs` (`#[pymodule] fn pyrustkmer(m: &Bound<'_, PyModule>) -> PyResult<()>`).
- Triggers: `maturin develop` / `maturin build` inside `pyo3/` (`pyo3/pyproject.toml` sets `module-name = "pyrustkmer"` and `features = ["pyo3/extension-module"]`), Python `import pyrustkmer` (or alias shim `pyrustkmer` from `rustkmer` package per `scripts/ci/build_pyrustkmer_alias.py`).
- Responsibilities: Register `#[pyclass]` wrappers and `#[pyfunction]` algebra entry points; map Rust errors to `RustKmerError` (`pyo3/src/errors.rs`); set `__version__` from `env!("CARGO_PKG_VERSION")`.

## Architectural Constraints

- **Threading:**
  - `CountEngine` persistent workers are **dedicated OS threads** (`thread::Builder::new().name(format!("rustkmer-count-{i}"))`), never rayon tasks. Blocking `recv` inside rayon would starve the rayon pool (`src/count/engine.rs:18`).
  - `binned_v3` uses scoped OS threads (`std::thread::scope`) for Pass 1 / Pass 2 waves and keeps main thread as the sole sequential index/header writer (live thread budget documented as `main + N rayon + N workers` — do not add extra unbounded thread pools inside per-bin work).
  - `rayon` global pool is used for CPU-bound batch sorting/encoding (`par_sort_unstable`, `par_iter` over bins/sections in `format_v3.rs`, `external_memory.rs`, `kff_format.rs`, `kmc_format.rs`). Never perform blocking channel `recv` or file `read` loops inside global rayon tasks without bounding them.
  - GIL rule for PyO3: convert all Python borrows (`&str`, `Py<...>`) to owned `Send` Rust values **before** entering `py.detach(...)`; never capture Python references inside the detach closure (`Ungil` bound).
- **Global / shared mutable state:**
  - Minimal module-level mutable state. Uses `std::sync::LazyLock` / `OnceLock` for immutable lookups (e.g. `src/count/engine.rs` imports `LazyLock`, `src/count/binned_v3.rs` uses `OnceLock` for shared read-only config and `AtomicU64`/`AtomicUsize` for work counters and spill sequence IDs).
  - `external_memory.rs` uses `static STATIC_NEXT_TMP: AtomicU64` for unique temp file naming (monotonic counter, not cryptographic).
  - `CountEngine` intentionally avoids global/shared hash tables during counting: workers own disjoint `Vec<LocalKmerCounts>` exclusively.
- **Endianness & bit layout contract:**
  - Internal `u64`/`u128` keys are **right-aligned** (low `2*k` bits, `A=0b00, C=0b01, G=0b10, T=0b11`) matching Jellyfish `kv` and KMC reconstructed keys.
  - `.rkdb` v2/v3 fixed integers are little-endian (via `byteorder`); `BigKmer` limbs are `u64` native with big-endian compact byte serialization (`to_be_bytes_compact`) in `RKDBK1` records; KFF v1 multi-byte integers are big-endian; Jellyfish key/count bytes are little-endian.
- **Panic & overflow discipline:**
  - `Cargo.toml` `[profile.release]` sets `overflow-checks = true` — unchecked `+`/`*` overflow panics in release. Use `checked_add`/`checked_mul` explicitly for counts and byte offsets and return `ProcessingError::overflow` / `invalid_input` with context rather than panicking.
  - Never build with `panic = "abort"` (`compile_error!` in `src/lib.rs` and `pyo3/src/lib.rs`).
- **Zero-C dependency constraint:** Do not add crates that compile C/C++ (e.g. `zstd`/`lzma-sys`/`bzip2-sys` C backends, `htslib` bindings). Compression must use pure-Rust backends (`zlib-rs`, `libbz2-rs-sys`, `lzma-rust2`, `ruzstd`). `scripts/ci/check_zero_c.py` enforces this in CI.
- **Cross-platform filesystem/syscall guards:** Linux-only hints such as `libc::posix_fadvise` and `/proc` RSS (`RssAnon` in `external_memory.rs`) and `/proc` thread counting must be `#[cfg(target_os = "linux")]` (or `unix`) gated. macOS has no `posix_fadvise`; Windows has neither `/proc` nor `posix_fadvise`, and uses `seek_read`/`seek_write` (`std::os::windows::fs::FileExt`) instead of `read_at`/`write_at`. Pre-push cross-target clippy requirements are documented in `AGENTS.md`.
- **Circular dependencies:** Module graph is layered (`io`/`kmer` → `hash`/`database`/`count` → `cli`/`pyo3`), with a few intentional cross-links: `database` uses `fuzzy` types (`DatabaseReader::fuzzy_query` takes `src/fuzzy/` `FuzzyQuery`), `count` calls `database::format_v3` encoders directly to stream v3 blocks, and `largek` reuses `cli::args`/`cli::commands::merge::MergeArgs` types (so `largek` is not purely independent of `cli` — be aware when refactoring `MergeArgs` fields).

## Anti-Patterns

### Adding a second window-extraction or canonicalization implementation

**What happens:** Writing a custom `for seq in ...` bit-shift loop inside a new engine or command instead of calling `for_each_window` / `RollingKmerEncoder`.
**Why it's wrong:** Window skipping on ambiguous bases (`N`), overlapping window reset rules, canonical tie-breaking (`min(fwd, rc)`), and `skipped_windows` accounting diverge subtly across engines, breaking exact differential tests (`tests/window_extract_differential_tests.rs`, `tests/count_engine_tests.rs`) and byte-identical DB guarantees.
**Do this instead:** Call `crate::kmer::extract::for_each_window` (`src/kmer/extract.rs`) for `u128`/`k<=64` extraction (the same entry point `CountEngine` and `binned_v3` use), `RollingBigKmerScanner` (`src/largek/kmer.rs`) for `k > 64`, and `canonical_kmer_u128` (`src/kmer/canonical.rs`) for point-query canonicalization.

### Blocking `recv` on rayon worker threads

**What happens:** Implementing a new producer/consumer pipeline with `rayon::spawn` or `par_iter` workers blocking on `std::sync::mpsc::Receiver::recv()`.
**Why it's wrong:** All rayon workers can block simultaneously waiting for producer batches that a parser task queued on the same pool cannot run → pool starvation deadlock (explicitly documented in `src/count/engine.rs:18-21`).
**Do this instead:** Spawn named dedicated OS threads via `std::thread::Builder` (like `CountEngine`'s `rustkmer-count-{i}` workers) or scoped threads (`std::thread::scope` like `binned_v3.rs`), keep rayon exclusively for non-blocking CPU-parallel sort/encode phases, and use bounded `sync_channel` queues with `InFlightLimiter` backpressure (`src/count/pipeline.rs`).

### Committing partial output before a fast path's eligibility check completes

**What happens:** Opening/truncating the final output file early in a fast-path attempt and then returning an error or fallback signal when input turns out to be multiline or unsuitable.
**Why it's wrong:** Fallback paths (`binned_v3` `Fallback` → `CountEngine`, `pipeline` chunk alignment `None` → sequential producer) restart from scratch. A partially written final output corrupts results or clobbers existing user files.
**Do this instead:** Write into staging buffers/temporary files or hold encoded waves uncommitted until the commit phase; signal fallback via `BinnedAttemptError::Fallback` / `Ok(None)` *before* writing header commit bytes (`src/count/binned_v3.rs` commits `RKIX`/header/Meta only at the end; `pipeline.rs` verifies boundary alignment before sending any batch); publish via `AtomicFileWriter` (`src/io/atomic.rs`) or `write_v3_index_header_meta` on an uncommitted staging handle.

### Extending `external_index.rs` assumptions from its module doc comment

**What happens:** Assuming `.kmc` point queries use an mmap LUT index because `external_index.rs` doc comment mentions KMC `.kmc_pre` LUTs.
**Why it's wrong:** At HEAD `7703aab`, `ExternalIndexReader` (`src/database/external_index.rs:254`) has only `Jf(JfIndexReader)`. `UnifiedQueryReader` routes `.kmc` through `read_kmc_pairs` (full mmap scan + parallel sort → `SortedExternal`). Editing `.jf` mmap logic assuming a matching KMC mmap reader exists, or "optimizing" `UnifiedQueryReader` KMC without measuring `.kmc` decode cost, leads to wrong design assumptions.
**Do this instead:** Read the actual `open_with_format` match arms in `src/database/query.rs:334-374` and enum variants in `src/database/external_index.rs`. If adding a KMC mmap index variant, add it explicitly to `ExternalIndexReader` and wire `UnifiedQueryReader::open_with_format` with a fallback to `read_kmc_pairs`.

### Using `UnifiedQueryReader` when `DatabaseReader` features or preload/mmap/pread modes are needed (or vice versa)

**What happens:** Adding prefix, pattern, or fuzzy queries to `UnifiedQueryReader`, or assuming `DatabaseReader` gives zero-load mmap/pread access to `.jf`/`.kmc`/`.kff` or supports text/`RKDBK1` files.
**Why it's wrong:** `DatabaseReader` (`src/database/reader.rs:234`) handles RKDB v2/v3 via mmap/preload/pread, but for `.jf`/`.kmc`/`.kff` it loads all pairs into `ReaderBackend::SortedPairs(Vec<(u128, u64)>)` (full decode + binary search, ignoring `ReaderLoadMode::Pread` benefits on the container). It rejects `Text` and `LargeK` outright. Conversely `UnifiedQueryReader` lacks `ReaderLoadMode` selection and streaming prefix/pattern/fuzzy methods, and for v2 delegates to `DatabaseQuery` (`BufReader` seek/preload, not mmap).
**Do this instead:** Use `DatabaseReader::open_with_mode(path, mode)` (`src/database/reader.rs:234`) for RKDB mmap/pread/preload and prefix/fuzzy/pattern queries (and PyO3 `PyDatabase`). Use `UnifiedQueryReader::open_with_format` (`src/database/query.rs:334`) for zero-load `.jf` mmap point queries (`JfIndexReader`), text (`TextDbReader`), and `LargeK` (`LargeKReader`). For bulk pair export or algebra leaves, use `src/database/pairs_io.rs` or `for_each_entry` streaming instead of repeated point probes.

### Reading `.env`/secrets or adding non-atomic direct file writers

*(Storage/IO safety anti-pattern specific to this repo)* **What happens:** Writing output directly to the user-requested `Path` with `File::create` in a new command or format writer.
**Why it's wrong:** An interrupted write or validation failure overwrites an existing good database with a truncated half-file and leaves partial files behind on `--no-clobber` races.
**Do this instead:** Wrap all database, text dump, BAM/filter output, and report file creation in `AtomicFileWriter` (`src/io/atomic.rs`) with explicit `OverwritePolicy` (`--no-clobber` → `ProcessingError::output_exists` → exit 3), or `write_v3_sorted_to_file_with_policy` / `write_jf_file` / `write_kff_file` helpers which already use it internally.

## Error Handling

**Strategy:** Typed error enums with `thiserror` inside library code, aggregated into `anyhow::Error` at the CLI boundary, with structured exit-code classification in `src/main.rs` and exception conversion in PyO3.

**Patterns:**
- **Core error types (`src/error.rs`):**
  - `KmerError`: domain-level errors (`FileNotFound`, `FileFormatError { file, reason }`, `InvalidKmerSize`, `InvalidArgument`, `InvalidParameters`, `ProcessingError`, `Io`, etc.).
  - `ProcessingError` (`ProcessingResult<T> = Result<T, ProcessingError>`): the standard return type of `execute_*`, `CountEngine`, `format_v3`, `DatabaseReader`, and `largek`. Construct via helpers `ProcessingError::usage(...)`, `invalid_input(...)`, `output_exists(...)`, `overflow(...)`, `with_context(...)`. Carries `exit_code()` and `error_code()` (`USAGE_ERROR` = 2, `OUTPUT_EXISTS` = 3, `INPUT_INVALID` = 4, `OVERFLOW` = 5).
- **CLI error classification (`src/main.rs::classify_error`):**
  - Walks `err.chain()` downcasts rather than matching top-level `anyhow` string text.
  - Broken pipe (`ErrorKind::BrokenPipe` or canonical `"broken pipe"` / `"os error 32"` message from legacy string-wrapped errors): exits **silently with code 141** (`128 + SIGPIPE`), never printing `Error: Broken pipe` on `rustkmer dump ... | head`.
  - `ProcessingError` with a mapped code: exits with `code` and prints `error_code: <CODE>` on stderr after `Error: {:?}`.
  - `KmerError` fallback mapping: `FileNotFound`/`FileFormatError` → `(4, "INPUT_INVALID")`; `InvalidKmerSize`/`InvalidArgument`/`InvalidParameters` → `(2, "USAGE_ERROR")`; unclassified → `(1, None, false)` with exit 1.
  - `clap` itself exits 0 on `--help`/`--version` and 2 on CLI syntax/usage errors before `execute_command` runs.
- **Library fail-loud vs fallback contract:**
  - Hard corruption/truncation/unsupported codec or overflow → return `Err(ProcessingError...)` immediately with descriptive context (never clamp, wrap, or silently guess offsets — e.g. `data_offset != 42` on v2 is a hard error in `src/database/query.rs`).
  - Soft engine fast-path ineligibility (e.g. `binned_v3` input is not plain single-line 4-line FASTQ, `pipeline` chunk alignment fails) → typed non-error signal (`BinnedAttemptError::Fallback` / `Ok(None)`) that restarts cleanly on the general path.
  - Per-record ambiguous bases / skipped windows → counted in `WindowSummary`/`FileStats`, optionally summarized via `log` warnings (bounded by `DEFAULT_RECORDS_PER_WARNING_BATCH = 4096`), never panicking.
- **PyO3 error mapping:** Library errors map to Python exceptions via `pyo3/src/errors.rs` (`RustKmerError` registered in the module). Rust panics unwind and surface as `pyo3_runtime.PanicException` (verified by `pyo3/src/lib.rs` `panic_unwind_tests`).

## Cross-Cutting Concerns

**Logging:**
- `log` facade macros (`info!`, `warn!`, `debug!`, `trace!`) with `env_logger` initialized in `src/main.rs` (`default_filter_or("info")`, controlled by `RUST_LOG`). PyO3 module uses `log` crate (`pyo3/Cargo.toml` includes `log = "0.4"`) — Python host configures logging.
- Clippy `print_stdout`/`print_stderr`/`dbg_macro` are denied crate-wide (`src/lib.rs:1`, `pyo3/src/lib.rs:1`). CLI presentation modules opt back in locally: `src/cli/mod.rs:1` and `src/main.rs` (`#![allow(...)]`) and `src/largek/count.rs:3` (`#[allow(clippy::print_stderr)]` for progress/diagnostic notes). Keep diagnostic/progress output on **stderr** (`eprintln!`) so stdout remains clean for piped data (`-o -` binary/text output or `dump` TSV); stdout writes go through `src/output/text.rs` / `src/output/binary.rs` buffered writers.

**Validation:**
- `clap` value parsers in `src/cli/common_args.rs` (`parse_k_1_256`, `parse_k_1_64`, `is_valid_k`) reject out-of-range `k` at parse time (exit 2).
- Container readers perform structural self-validation at open: header length/magic/version/codec checks, file length vs `total_kmers * record_size` checks (`src/database/query.rs:52`), `V3Header::validate` (`src/database/format_v3.rs`), bucket/block offset monotonicity and block header `count_width` checks (`src/database/reader.rs`), large-k `count_width_from_header` byte validation (`src/largek/store.rs`).
- External interoperability verified against golden and truth fixtures in `tests/fixtures/` and integration tests (`tests/interop_jf_kmc_tests.rs`, `tests/kff_interop_tests.rs`, `tests/external_mmap_index_tests.rs`, `tests/bam_sam_and_filter_reads_tests.rs`).

**Authentication:**
- Not applicable. `rustkmer` is a local CLI/library/native Python extension with no network server, user accounts, or credentials. Provenance integrity is provided by SHA-256 input digests in v3 Meta TLV (`V3InputDigest`, `sha2`) and optional database sidecar metadata in `src/core/metadata.rs` (JSON metadata with SHA-256 checksums via `src/core/database/persistence.rs`). Do not confuse `src/core/database/persistence.rs` (legacy gzip-compressed `HashMap<String, u32>` persistence with JSON sidecars used by older APIs) with the canonical RKDB v2/v3 containers in `src/database/format*.rs` — new CLI/PyO3 database I/O uses `src/database/`, never `src/core/database/persistence.rs`.

**Atomicity & Temp Lifecycle:**
- `src/io/atomic.rs::AtomicFileWriter` and `src/database/temp_lifecycle.rs` ensure staging files live on the same filesystem as the destination (for atomic `rename`) and temp dirs use `tempfile::TempDir` RAII so normal drops and panic unwinds remove scratch files.

---

*Architecture analysis: 2026-12-30*
