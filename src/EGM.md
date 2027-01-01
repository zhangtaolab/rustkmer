# RustKmer Core Library (`src/`) Blueprint

## System Overview

`src/` is the pure-Rust core library and CLI of rustkmer, a k-mer counting, querying, and genome-profiling toolkit (no C/C++ linking). `lib.rs` exposes 19 public modules shared by the `rustkmer` binary (`main.rs`) and the PyO3 extension (`pyo3/`, outside this tree). Data flows: genomic input (`io`) → 2-bit k-mer encoding (`kmer`, `largek`) → concurrent counting storage (`hash`, `count`) → native/external database containers (`database`, `core/database`, `output`) → querying (`database`, `fuzzy`) and set algebra (`algebra`) → analysis (`profile`, `smudgeplot`) → deterministic reporting (`report`). `cli` is the clap contract and per-command dispatch; `config`, `memory`, `core`, `lineage`, `pan_matrix`, and `error` provide cross-cutting services.

## Local Interface & Invariants

Direct source files in `src/` (not in subdirectories):

- `[src/lib.rs]` declares `pub mod` algebra/cli/config/core/count/database/error/fuzzy/hash/io/kmer/largek/lineage/memory/output/pan_matrix/profile/report/smudgeplot; re-exports `KmerCounter` (from `hash`) and `KmerError`/`ProcessingError`/`ProcessingResult` (from `error`).
- `[src/error.rs:KmerError]`, `[src/error.rs:ProcessingError]`, `[src/error.rs:RustKmerError]` error enums/struct; `ProcessingResult<T>` alias. `ProcessingError` constructors fix the exit-code contract: `usage`→2 `USAGE_ERROR`, `output_exists`→3 `OUTPUT_EXISTS`, `invalid_input`→4 `INPUT_INVALID`, `overflow`→5 `OVERFLOW`, `low_confidence`→6 `LOW_CONFIDENCE`, `partial_failure`→7 `PARTIAL_FAILURE`, `diagnostic_report`→8 `DIAGNOSTIC_REPORT`; `exit_code()` `None` falls back to 1.
- `[src/main.rs:main]` CLI entry: `Args::parse` → `apply_preset` → `execute_command`; `[src/main.rs:classify_error]` maps `BrokenPipe`→silent exit 141, prints `Error: {:?}` and `error_code: <CODE>` to stderr.
- `[src/lineage.rs:KmvSampler]` KMV distinct-key sampling (`KMV_SAMPLE_CAPACITY=10_000`, `KMV_HASH_SEED`, `MIN_POWER_SAMPLE_N=30`); `[src/lineage.rs:kmv_hash]`, `[src/lineage.rs:wilson_lower_95]`, `[src/lineage.rs:evaluate_content_sample]`/`ContentCheckOutcome` for provenance/content audits.
- `[src/pan_matrix.rs:compute_matrix]` pairwise shared/Jaccard/weighted-Jaccard/containment matrix over `KeyCollection`s (`MatrixMetric`, `PairStats`, `ComputedMatrix`); `[src/pan_matrix.rs:cluster_hierarchical]` average/complete/single linkage → Newick (`LinkageMethod`, `MergeStep`, `ClusteringResult`); `[src/pan_matrix.rs:write_matrix_tsv]`/`matrix_to_json`/`sanitize_newick_label`.

Invariants:
- `panic=unwind` is required: `[src/lib.rs]` `compile_error!` under `cfg(panic="abort")` (atomic cleanup + PyO3 exception safety).
- Library code denies `clippy::print_stdout`/`print_stderr`/`dbg_macro` (`[src/lib.rs]` crate-level `#![deny]`); diagnostics belong to the CLI/report layers, not library `println!`.
- Exit codes are centralized in `ProcessingError` (`[src/error.rs]`); commands must not invent ad-hoc codes. `[src/main.rs:classify_error]` adds the Unix broken-pipe 141 path and maps `KmerError` variants to the same centralized values (`FileNotFound`/`FileFormatError`→4, `InvalidKmerSize`/`InvalidArgument`/`InvalidParameters`→2).
- `compute_matrix` is symmetric with diagonal `n_i` (shared) or `1.0` (ratio metrics); pair stats computed in parallel via rayon but assembled deterministically (`[src/pan_matrix.rs:compute_matrix]`). `cluster_hierarchical` returns `";"` for n=0 and a single sanitized leaf for n=1 (`[src/pan_matrix.rs:cluster_hierarchical]`).

Side Effects:
- `main.rs` calls `std::process::exit` and writes stderr (`[src/main.rs:main]`).
- `pan_matrix` uses the global rayon pool for parallel pair stats (`[src/pan_matrix.rs:compute_matrix]` `par_iter`).
- `lineage` hashing is pure computation (no IO); IO happens in callers (`[src/lineage.rs]`).

## Subdirectories & System Boundaries

- `algebra`: [./algebra/EGM.md](./algebra/EGM.md) — Set algebra/threshold/arithmetic over RKDB streams; frozen SPEC `rustkmer-algebra-semantics-v1`; layers `expr` (AST/codec/parser), `kernel` (single-key kernels + exact rational similarity), `exec` (streaming k-way merge, atomic v2/v3 output).
- `cli`: [./cli/EGM.md](./cli/EGM.md) — Clap `Args`/`Commands` contract, shared k-mer-size parsers, dispatch; child [./cli/commands/EGM.md](./cli/commands/EGM.md) holds the 22 per-subcommand `execute_*` implementations.
- `config`: [./config/EGM.md](./config/EGM.md) — File/env/override configuration; `ConfigManager` over a thread-shared TOML-serializable `GlobalConfig`.
- `core`: [./core/EGM.md](./core/EGM.md) — Shared services: `DatabaseMetadata` JSON schema/persistence, feature-gated monitoring; child [./core/database/EGM.md](./core/database/EGM.md) is the hybrid on-disk database directory persistence.
- `count`: [./count/EGM.md](./count/EGM.md) — Shared k≤64 counting engine (partitioned local tables, bounded worker queues), record-aligned parallel pipelines, prefix-binned v3 fast path, sorted writers, strict `--memory` budget external executors; byte-identical across thread counts.
- `database`: [./database/EGM.md](./database/EGM.md) — Native RKDB v2/v3/zlib-blocks formats and readers/writers, external `.jf`/`.kmc`/`.kff` adapters, unified reader, query/batch/prefix/pattern engines, sorted-slice probing.
- `fuzzy`: [./fuzzy/EGM.md](./fuzzy/EGM.md) — Approximate querying: N-wildcard expansion, global/position-group Hamming mutation tolerance, length normalization.
- `hash`: [./hash/EGM.md](./hash/EGM.md) — Concurrent counting storage: sharded-DashMap `KmerCounter`, lock-free GF(2) matrix-hash `CompactTable` (k≤32), cuckoo SoA dense table, per-worker `LocalKmerCounts`, count filtering, disk overflow, hardware-accelerated `FastSha256`.
- `io`: [./io/EGM.md](./io/EGM.md) — Compression-aware `SequenceStream` (FASTA/FASTQ/SAM/BAM), magic sniffing, pure-Rust gz/bz2/xz/zstd decoders, input-spec expansion.
- `kmer`: [./kmer/EGM.md](./kmer/EGM.md) — 2-bit k-mer encoding/decoding/canonicalization/window extraction for k∈1..=64.
- `largek`: [./largek/EGM.md](./largek/EGM.md) — Native large-k path (k=65..=256), `BigKmer` keys, self-describing `RKDBK1` container.
- `memory`: [./memory/EGM.md](./memory/EGM.md) — Size-thresholded mmap with bookkeeping, configurable memory budget, efficiency reporting.
- `output`: [./output/EGM.md](./output/EGM.md) — Writer-based result serializers: `RSK1` binary, TSV text, streaming JSON.
- `profile`: [./profile/EGM.md](./profile/EGM.md) — Independent Rust GenomeScope 2.0 core math: histogram parsing, integer partitions, polyploid mixture model, bounded LM optimizer, deterministic multi-start fit, G1–G8 reliability grading, ntCard estimation.
- `report`: [./report/EGM.md](./report/EGM.md) — Deterministic text/JSON/SVG reporting; atomic report-directory publication (temp sibling + rename), input hashing, JSON sanitization; child [./report/smudgeplot/EGM.md](./report/smudgeplot/EGM.md) is the private heatmap renderer.
- `smudgeplot`: [./smudgeplot/EGM.md](./smudgeplot/EGM.md) — Hetmer coverage-pair histograms and deterministic Smudgeplot inference (pairs/smu/aggregate/inference/ploidy_summary); `cutoff` provides official-compatible L/legacy U heuristics.

## Global Invariants

- k range split: `u128`-encoded subsystems accept k∈1..=64; k=65..=256 dispatches to the large-k `RKDBK1` path and never enters v3 (`[src/kmer]`, `[src/largek]`, `[src/database/format_v3.rs]`).
- Deterministic output: counting, algebra, and report bytes are independent of thread count (`[src/count/partition.rs:partition_of]`, `[src/report/mod.rs]` `BTreeMap` bundles).
- Zero-C: all compression/codecs are pure Rust (`flate2` zlib-rs, `bzip2`, `lzma-rust2`, `ruzstd`); no C/C++ algorithm libraries linked.
- Atomic publication: report directories (`[src/report/mod.rs]`) and the native `src/database` writers stage to a temporary sibling location and rename on success. The hybrid `core/database` persistence layer writes directly into the destination directory (no staging/rename), so a crashed save can leave a partial directory (`[src/core/database/persistence.rs]`).
- Checked arithmetic fail-closed: count/aggregation overflow never wraps. The binned-v3 path raises `OVERFLOW` (rc=5) via `ProcessingError::overflow` (`[src/count/binned_v3.rs]`); the shared-engine reduction (`[src/count/engine.rs:checked_sum]`) and per-key counter overflow (`[src/hash/compact.rs]`) use `ProcessingError::new`, which maps to rc=1 `RUNTIME_ERROR` (still a non-zero failure).

## Global Side Effects

- Disk writes: `.rkdb`/`RKDBK1` containers, report bundles, and `core/database` directories (`metadata.json` + `data.rkdb(.gz)` + `checksums.txt`) (`[src/database]`, `[src/report/mod.rs]`, `[src/core/database/persistence.rs]`).
- mmap / pread / disk reads for database point lookup and streaming (`[src/database/reader.rs]`, `[src/memory]`).
- RAII temp files: hash disk overflow (12-byte records), external-budget count spill, streaming merge temp; cleaned on drop even on error (`[src/hash/overflow.rs]`, `[src/count/external_memory.rs]`).
- Global rayon pool built once (`[src/cli/commands/count.rs:execute_count]` `build_global`).
- SHA-256 provenance hashing, runtime-selected ARMv8 hardware or software backend (`[src/hash/sha256_fast.rs]`, `[src/lineage.rs]`).
- Environment knobs: `RUSTKMER_THREADS`, `RAYON_NUM_THREADS`, `RUSTKMER_COMPACT_HASH_SEED`, `RUSTKMER_DISABLE_BINNED_V3`.

## System Verification

- Run: `cargo test --offline --locked`
