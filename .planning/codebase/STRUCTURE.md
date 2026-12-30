---
last_mapped_commit: 7703aabaf15fbd85fdb013af583fd5c8f3743ec5
last_mapped_at: 2026-12-30
---
# Codebase Structure

**Analysis Date:** 2026-12-30

## Directory Layout

```text
rustkmer/
├── Cargo.toml                # Main crate `rustkmer` (v1.0.0, edition 2021, rust-version 1.87): lib + `rustkmer` bin, pure-Rust deps, `profiling` feature
├── Cargo.lock                # Main lockfile
├── .cargo/config.toml        # Target-specific rustflags (Windows MSVC `/STACK:33554432` main stack reserve, macOS/Linux linker placeholders)
├── src/                      # Rust library + CLI implementation (~18 top-level modules, ~79k lines of Rust in src/pyo3)
│   ├── main.rs               # `rustkmer` CLI binary entry: clap parse, preset apply, command dispatch, exit-code/EPIPE classification
│   ├── lib.rs                # `rustkmer` library root: module declarations, clippy print/dbg deny, `panic=unwind` compile_error guard, re-exports
│   ├── error.rs              # `KmerError`, `ProcessingError` (`ProcessingResult`), exit_code/error_code mapping
│   ├── lineage.rs            # Three-layer lineage audit (FASTQ / RKDB / histogram consistency, KMV sampling, SHA-256)
│   ├── cli/                  # CLI schema and all subcommand handlers
│   │   ├── args.rs           # `Args`, `Commands` subcommand enum, `EngineArg`, `PresetArg`, `apply_preset()`
│   │   ├── common_args.rs    # Shared `clap` value parsers (`parse_k_1_256`, `parse_k_1_64`, `is_valid_k`)
│   │   └── commands/         # One `execute_*` handler module per user subcommand (18 files)
│   ├── count/                # Shared counting engines and parallel chunk pipelines
│   │   ├── engine.rs         # `CountEngine`, `EngineConfig`, `CountResult`, persistent OS worker loop
│   │   ├── pipeline.rs       # Record-aligned byte-chunk parallel S1/S2 pipelines (`pub(crate)`)
│   │   ├── binned_v3.rs      # Prefix-binned sort-count fast path for plain FASTQ → RKDB v3 (`pub(crate)`)
│   │   ├── external_memory.rs# Strict `--memory` budget / `--engine bucket` external counting executors
│   │   ├── partition.rs      # Hash partitioning (`partition_of`, `mix64`, `PartitionLayout`, `MIN_PARTITIONS = 64`, `MAX_PARTITIONS = 256`)
│   │   ├── batch.rs          # `CountBatch`, `WorkerStat` worker message protocol
│   │   ├── sorted_write.rs   # Sorted dense `(key, count)` → v2/v3 atomic file writers
│   │   └── mod.rs            # Re-exports `CountEngine`, `EngineConfig`, etc.
│   ├── database/             # Storage formats, readers, indexes, external interop, merge (26 files)
│   │   ├── format_v3.rs      # RKDB v3 header/TLV/RKIX/blocks, codecs 0/1/2, `V3Writer`, `V3FileReader`, compression fns (largest file, ~4600 lines)
│   │   ├── format.rs         # RKDB v2 `DatabaseHeader` (offset 42), `KmerEntry`, `RKDatabase`
│   │   ├── reader.rs         # Unified RKDB v2/v3 `DatabaseReader` + `ReaderLoadMode` (`Preload`/`MemoryMapped`/`Lazy`/`Pread`)
│   │   ├── query.rs          # `DatabaseQuery` (v2 BufReader/preload) and cross-format `UnifiedQueryReader`
│   │   ├── query_service.rs   # `QueryService` formatting/policy layer (`QueryFormat`, `InvalidKeyPolicy`)
│   │   ├── probe.rs          # Shared `probe_sorted_slice` binary-probe primitive (`KeyByteOrder`)
│   │   ├── text_reader.rs    # `TextDbReader`, `resolve_db_kind`/`detect_database_file_kind`, `DatabaseFileKind`, `DbFormatArg`
│   │   ├── external_index.rs # Mmap random-access external index: `JfIndexReader`, `ExternalIndexReader` (Jf variant only)
│   │   ├── jf_format.rs      # Jellyfish `.jf` (`binary/sorted`) clean-room reader & writer
│   │   ├── kmc_format.rs     # KMC `.kmc_pre`/`.kmc_suf` reader (`read_kmc_pairs`, mmap `.kmc_suf` + rayon sort/dedup; no writer)
│   │   ├── kff_format.rs     # KFF v1 `.kff` reader & writer (big-endian `'v'`/`'r'`/`'i'` sections)
│   │   ├── pairs_io.rs       # Format-agnostic `read_db_pairs_u64*` / `read_db_summary_info*` helpers
│   │   ├── streaming_merge.rs# External `BinaryHeap` k-way streaming merge iterators (`ExternalMerger`, `TempFileManager`)
│   │   ├── prefix_cache_merge.rs # Prefix-binned external sort merger (`ExternalSortMerger`)
│   │   ├── merge_config.rs / merge_error.rs # Merge options/strategy/stats and merge-specific errors (`merge_tests.rs` on disk is NOT declared in `mod.rs` — orphaned legacy test file)
│   │   ├── temp_lifecycle.rs # Process-unique temp dir guard helpers (`tempfile::TempDir` RAII)
│   │   ├── index.rs          # Legacy `DatabaseIndex` helpers
│   │   ├── memory.rs         # In-memory database structures
│   │   ├── pattern.rs        # Compiled wildcard/pattern query matching
│   │   ├── prefix_query.rs / prefix_query_optimized.rs / suffix_query.rs # Prefix/suffix query engines and caches
│   │   └── stats.rs          # Database statistics helpers
│   ├── kmer/                 # 2-bit k-mer encoding, canonicalization, extraction, SIMD
│   │   ├── encoding.rs       # `u64` (`k<=32`) and `u128` (`k<=64`) encode/decode, `RollingEncoder`, `RollingKmerEncoder`
│   │   ├── canonical.rs      # `canonical_kmer`, `canonical_kmer_u128`, orientation helpers
│   │   ├── extract.rs        # Single `for_each_window` sliding-window extractor + `WindowSummary`
│   │   ├── simd_encode.rs    # `SimdKmerEncoder` runtime-dispatched ASCII→2-bit SIMD lookup for `k <= 32`
│   │   ├── operations.rs / validation.rs # Sequence/k-mer operations and validation helpers
│   │   └── mod.rs
│   ├── largek/               # Native `k = 65..=256` engine (clean separate path from `u128`)
│   │   ├── kmer.rs           # `BigKmer(pub [u64; 8])`, `RollingBigKmerScanner`, `BigKmerScanner`, `BigKNtCardSampler`
│   │   ├── count.rs          # P-bucket suffix-sort parallel counter (`SufW<W>`), large-k CLI count and merge executors
│   │   └── store.rs          # `RKDBK1\0\0` container writer and mmap binary-search `LargeKReader` (adaptive `count_width`)
│   ├── hash/                 # Concurrent/in-memory hash tables and count filters
│   │   ├── table.rs          # `KmerCounter` (dense `u64` / wide `u128` `DashMap`), `KmerCounterBuilder`, `CounterStats`
│   │   ├── local.rs          # Single-writer per-worker `LocalKmerCounts` hashbrown tables (`increment`, batch add)
│   │   ├── compact.rs / compact_counter.rs # Lock-free compact SoA/table backend (`CompactKmerCounter`) & DashMap fallback logic
│   │   ├── soa_table.rs      # SoA tag-linear dense count table experiments/structures
│   │   ├── filtering.rs      # `CountFilter` (`min_count`/`max_count`) and `FilteringResult`
│   │   ├── matrix.rs / overflow.rs # Hash matrix helpers and legacy overflow storage
│   │   └── sha256_fast.rs    # Fast SHA-256 batching helper used by v3 provenance hashing (`pub(crate)`)
│   ├── algebra/              # Set/count algebra (`rustkmer-algebra-semantics-v1`)
│   │   ├── expr.rs           # `Expr` AST, `NaryOp`/`UnaryOp`/`LabelOp`/`SimilarityMetric`, string & JSON parsers
│   │   ├── kernel.rs         # Pure per-key operator functions (`eval_unary`, `eval_nary`, `SimilarityStats`)
│   │   └── exec.rs           # Streaming k-way sorted merge evaluator (`execute_to_path`, `compute_similarity`, etc.)
│   ├── profile/              # GenomeScope 2.0 mathematics and k-mer spectrum estimation
│   │   ├── histogram.rs      # `Histogram`, histogram parsing, exact streaming histogram from sequences/DB
│   │   ├── ntcard.rs         # Fixed-memory ntCard approximate spectrum estimator (`NtCardEstimator`, `NtCardChunkSampler`)
│   │   ├── model.rs / distribution.rs / partitions.rs # Polyploid mixture model, negative-binomial pmf, integer partitions & alpha coefficients
│   │   ├── fit.rs / optimize.rs # Histogram nonlinear fitting and optimizer
│   │   ├── analysis.rs / reliability.rs # `analyze_histogram`/`analyze_fit`, bootstrap CIs, multi-start basin & G1-G8 reliability guardrails
│   │   └── error.rs          # `ProfileError` / `Result` (module-private error type distinct from `ProcessingError`)
│   ├── smudgeplot/           # Smudgeplot domain pipeline
│   │   ├── pairs.rs          # Coverage-pair generation
│   │   ├── smu.rs            # `.smu` three-column table reader/writer
│   │   ├── aggregate.rs      # Fishnet grid, local aggregation, reannotation, copy-number fractions
│   │   └── inference.rs      # Lambda grid inference/refinement and smudge analysis
│   ├── report/               # Report & SVG renderers
│   │   ├── profile.rs        # GenomeScope profile text/JSON/HTML/SVG report output
│   │   ├── smudgeplot.rs + smudgeplot/heatmap.rs # Smudgeplot report and heatmap SVG rendering
│   │   └── svg.rs            # Shared SVG plotting primitives
│   ├── fuzzy/                # Fuzzy/approximate k-mer search (mutations, wildcards, normalization, parallel engine)
│   │   ├── query.rs / expansion.rs / mutation.rs / wildcard.rs / normalization.rs / performance.rs
│   ├── io/                   # Input parsing, decompression, discovery, and atomic file output
│   │   ├── sequence_stream.rs# Unified `SequenceStream` (FASTA/FASTQ/SAM/BAM + compression sniffing)
│   │   ├── bam.rs            # Pure-Rust BAM/BGZF streaming reader (`BamReader`, `has_bgzf_bc_magic`)
│   │   ├── zstd.rs           # Pure-Rust `ruzstd` multi-frame/single-frame zstd decoder wrapper
│   │   ├── input_specs.rs    # `-i` / `--file-list` / `-` stdin expansion and spooling (`expand_inputs`)
│   │   ├── atomic.rs         # `AtomicFileWriter` staging+rename commit and `OverwritePolicy` no-clobber
│   │   ├── fastq.rs / fasta.rs / discovery.rs / mmap.rs / system_info.rs # Per-format parsers, `FileDiscovery`, mmap helpers, RAM/CPU probing
│   ├── config/               # Runtime configuration manager (`manager.rs` — TOML/JSON/env config files)
│   ├── core/                 # Legacy/support metadata, monitoring metrics, and sidecar persistence (`metadata.rs`, `monitoring.rs`, `database/persistence.rs`)
│   ├── memory/               # Memory efficiency tracking helpers (`efficiency.rs`)
│   └── output/               # CLI output writers (`binary.rs`, `text.rs`)
├── pyo3/                     # Independent PyO3 crate (`rustkmer-pyo3` v1.0.0, own `Cargo.toml`/`Cargo.lock`/`target`)
│   ├── Cargo.toml            # `cdylib` crate `pyrustkmer`, `pyo3 = "0.30.1"`, path dep `rustkmer = { path = ".." }`
│   ├── pyproject.toml        # maturin backend, PyPI project `name = "rustkmer"`, `[tool.maturin] module-name = "pyrustkmer"`, pytest config
│   ├── build.rs / build_with_python.sh
│   ├── src/
│   │   ├── lib.rs            # `#[pymodule] fn pyrustkmer` class/function registration + panic-unwind test
│   │   ├── counter.rs        # `PyCounter` wrapping `KmerCounter`, file counting via `CountEngine` inside `py.detach`
│   │   ├── database.rs       # `PyDatabase` wrapping `Arc<DatabaseReader>`, `LoadMode`, merge/export (`py.detach`)
│   │   ├── algebra_py.rs     # `algebra`, `algebra_similarity`, `filter_expr` `#[pyfunction]`s
│   │   ├── fuzzy_query.rs    # `PyFuzzyQuery`, `PyFuzzyResult`, `PyFuzzyMatch`
│   │   ├── prefix_query.rs   # `PyPrefixQuery`, `PyExtendedPrefixQuery`, `PyPrefixQueryMetrics`
│   │   ├── formatter.rs / errors.rs / utils.rs # `PyFormatter`, `RustKmerError` exception, Python conversion helpers
│   └── tests/                # Python `pytest` suite (`test_*.py`, `conftest.py`, `utils.py`)
├── tests/                    # Cargo integration/contract/golden tests + Python contract test + fixtures
│   ├── *.rs                  # ~90 top-level integration test targets (auto-discovered by Cargo as separate test binaries)
│   ├── common/               # Shared test helpers (`mod.rs`, `factories.rs`, `temp_files.rs`, `memory.rs`, `performance.rs`) included via `mod common;`
│   ├── fixtures/             # Binary golden `.rkdb` files, SHA-256 manifests, interop `.jf`/`.kmc`/`.kff`/`.bam`/`.sam` fixtures, truth TSVs
│   ├── unit/                 # Unit-style tests compiled as an integration target (`mod.rs`, `database/`, `stats_tests.rs`)
│   ├── integration/          # Legacy/integration groupings (`mod.rs`, `common.rs`, `queryx_tests.rs`, `stats_integration.rs`)
│   ├── contract/             # Query consistency contract tests (`basic_query_test.rs`, `query_consistency.rs`) — note Cargo only auto-builds top-level `.rs`, subdirs are linked via parent `mod` or root files
│   ├── consistency/          # Property/consistency generators and utils (`generators.rs`, `utils.rs`, `mod.rs`)
│   ├── property/             # `proptest` property suites (`mod.rs`, `stats_properties.rs`)
│   ├── performance/          # Python performance script (`test_fuzzy_query_performance.py`)
│   ├── 007-api-compatibility/# Historical pytest API-compatibility harness (README, pytest.ini, test_data, test_reports)
│   ├── converted/            # Converted test placeholder dir (README, pytest.ini)
│   └── test_v3_contract.py   # Python CLI contract test executed against built `rustkmer` binary
├── scripts/                  # Audit gates, CI packaging/lint gates, benchmarks, fixtures, environment test runners
│   ├── audit_gate/           # Independent correctness audit gate (`run_gate.py`, `manifest.json`, `README.md`, patch fixtures)
│   ├── ci/                   # Zero-C check (`check_zero_c.py`), version sync, conda/wheel build & verify, PyO3 llvm-cov coverage gate
│   ├── bench/                # Phase-tagged benchmark and correctness gate scripts (`bench.py`, `p19_*`, `p20_*`, `p21_*`, `p22_*`, etc.)
│   ├── fixtures/             # Synthetic truth generators (`gen_truth_diploid.py`)
│   └── *.sh / *.py           # Top-level test runners (`test_current.sh`, `test_all_envs.sh`, `verify_profile_truth_gate.py`)
├── docs/                     # MkDocs documentation source (`mkdocs.yml` and `mkdocs.docs.yml` at repo root)
│   ├── architecture/         # `overview.md` architecture doc
│   ├── implementation/       # Design/spec plans (e.g. `phase-22-interop-release-plan.md`, `streaming-merge-design.md`)
│   ├── api-reference/        # `rust/` and `python/` API docs
│   ├── guides/ user-guide/ getting-started/ tutorials/ installation.md index.md README.md
│   ├── dev-guide/ performance/ troubleshooting/ examples/
│   ├── algebra-semantics-spec.md # Frozen algebra semantics spec (`rustkmer-algebra-semantics-v1`)
│   ├── cli-contract.md       # Frozen CLI flag/exit-code contract
│   └── stylesheets/ javascripts/ # MkDocs theme assets
├── .github/workflows/        # GitHub Actions CI
│   ├── ci.yml                # Rust fmt/clippy/test matrix, zero-C gate, PyO3 wheels & llvm-cov coverage, cross-target checks
│   ├── release.yml           # Tag-triggered binary/wheel/conda release pipeline
│   ├── docs.yml              # MkDocs build and deployment
│   └── benchmark.yml         # Benchmark workflow
├── examples/                 # Workflow and language examples (`bash/`, `nextflow/`, `snakemake/`, `python/`, `application/`, `utils/`, `engine_probe.rs`)
├── modules/local/            # Local Nextflow modules (`rustkmer_count`, `rustkmer_histogram`, `rustkmer_query_per_read` with `main.nf` + `meta.yml`)
├── packaging/bioconda/       # Bioconda recipe templates
├── tools/                    # Contains ONLY `Cargo.toml` (`rustkmer-debug-tools`): declares bins `debug_canonical_trace.rs`, `analyze_database.rs`, `verify_canonical.rs`, but those `.rs` files are ABSENT on disk (crate not buildable as-is; not a workspace member)
├── data/                     # Local sample dataset directory (`SRR3265401/`)
├── test_data/                # Legacy test input data
├── .planning/                # GSD planning artifacts (`PROJECT.md`, `ROADMAP.md`, `STATE.md`, `codebase/`, `milestones/`, `phases/`, `quick/`, `research/`)
└── .opencode/ .gsd/          # GSD agent runtime configuration and references
```

## Directory Purposes

**`src/cli/`:**
- Purpose: All `clap` argument schema and subcommand execution logic. `src/main.rs` is intentionally thin (parsing, preset call, match dispatch, error classification) so handlers are directly callable from integration tests.
- Contains: `args.rs` (all top-level `Commands` variants and their inline field definitions), `common_args.rs` (shared value parsers and `k` validators), `commands/args.rs` (additional shared command arg structs), and per-command files in `commands/`.
- Key files: `src/cli/args.rs`, `src/cli/commands/mod.rs`, `src/cli/commands/count.rs`, `src/cli/commands/query.rs`.
- Note: `commands/mod.rs` declares modules for `count_compact` (invoked from `count.rs` rather than its own `Commands` variant) and all user-visible subcommands.

**`src/count/`:**
- Purpose: Counting engines shared by CLI and PyO3 file counting, all producing deterministic sorted `(key, count)` output.
- Key files: `src/count/engine.rs` (`CountEngine`), `src/count/pipeline.rs` (S1/S2 byte-chunk parallelism), `src/count/binned_v3.rs` (plain FASTQ prefix-binned fast path), `src/count/external_memory.rs` (`--memory` budget executors), `src/count/sorted_write.rs` (dense sorted v2/v3 writers).
- Visibility note: `binned_v3` and `pipeline` are `pub(crate)` in `src/count/mod.rs`; external callers use `CountEngine` or CLI `execute_count`.

**`src/database/`:**
- Purpose: On-disk container formats (`.rkdb` v2/v3, `.jf`, `.kmc` read-only, `.kff`), text tables, mmap/pread/preload readers, indexes, merges, and query helpers.
- Key files: `src/database/format_v3.rs`, `src/database/reader.rs` (`DatabaseReader`), `src/database/query.rs` (`UnifiedQueryReader`), `src/database/text_reader.rs` (`resolve_db_kind`), `src/database/pairs_io.rs` (bulk pair extraction).
- Important boundary: Legacy `src/core/database/persistence.rs` is a separate older `HashMap` serialization path with JSON metadata sidecars — new container work belongs in `src/database/`.

**`src/largek/`:**
- Purpose: Complete native path for `k = 65..=256` (`BigKmer`, counting, `RKDBK1` store), deliberately isolated from `u128`-centric v2/v3 logic.
- Key files: `src/largek/kmer.rs`, `src/largek/count.rs`, `src/largek/store.rs`. Re-exported via `src/largek/mod.rs` (which is tiny — keep module wiring in `mod.rs` and implementation in `kmer.rs`/`count.rs`/`store.rs`).

**`pyo3/`:**
- Purpose: Separate Cargo package (`rustkmer-pyo3`) that depends on the root crate via `path = ".."`, producing the `pyrustkmer` CPython extension.
- Build system: maturin (`pyo3/pyproject.toml`), **not** a Cargo workspace member of root `Cargo.toml` (root has no `[workspace]` section — build/test PyO3 with `--manifest-path pyo3/Cargo.toml` or `cd pyo3`). Its `target/` directory is separate (`pyo3/target/`).

**`tests/`:**
- Cargo automatically compiles **every top-level `tests/*.rs` file as an independent integration test binary** linked against `rustkmer` as an external crate (`use rustkmer::...`). Subdirectories of `tests/` are **not** auto-built unless declared via `#[path]`/`mod` inside a top-level test file or `[[test]]` in `Cargo.toml` (root `Cargo.toml` has no explicit `[[test]]` entries — every integration suite is a top-level `tests/<name>_tests.rs` file).
- Shared test-only helpers live in `tests/common/mod.rs` (plus `factories.rs`, `temp_files.rs`, `memory.rs`, `performance.rs`) and are included from root test files with `mod common;`.
- Binary/golden fixtures live in `tests/fixtures/` (`golden_*.rkdb`, `golden_manifest.sha256`, `golden_v3_reference.*`, `interop/`, `input_formats/`, `algebra/`, `profile/`, `smudgeplot/`).

**`scripts/`, `docs/`, `.github/workflows/`, `.planning/`:**
- `scripts/audit_gate/`: Independent truth/audit gate runner (`run_gate.py` + `manifest.json`).
- `scripts/ci/`: Static release gates — `check_zero_c.py` (pure-Rust dependency policy), `check_version_sync.py` (Cargo.toml / pyo3 / docs version sync), `pyo3_rust_coverage.sh` (llvm-cov ≥80% gate on `pyo3/src`), conda/wheel packaging.
- `scripts/bench/`: Phase-specific performance and correctness gate scripts (`p19_*` parallel count, `p20_*` v3/external memory, `p21_*` algebra, `p22_*` interop).
- `docs/`: MkDocs sources; `docs/algebra-semantics-spec.md`, `docs/cli-contract.md`, and `docs/implementation/phase-22-interop-release-plan.md` are treated as frozen specs referenced by code comments and contract tests.
- `.github/workflows/`: `ci.yml`, `release.yml`, `docs.yml`, `benchmark.yml`.
- `.planning/`: GSD project state, roadmaps, phases, codebase maps (`.planning/codebase/`). Never edit `STATE.md` or `research/` from mapper tasks.

## Key File Locations

**Entry Points:**
- `src/main.rs`: CLI binary entry (`main`, `execute_command`, `classify_error`).
- `src/lib.rs`: Library root (`pub mod ...` declarations, `pub use hash::KmerCounter`).
- `pyo3/src/lib.rs`: Python extension module entry (`#[pymodule] fn pyrustkmer`).

**Configuration:**
- `Cargo.toml`: Root crate metadata, dependencies (pure-Rust codecs only), `[profile.release]` (`lto = true`, `codegen-units = 1`, `overflow-checks = true`), `[features]` (`profiling`, `disable-zstd`, `default = []`).
- `pyo3/Cargo.toml` and `pyo3/pyproject.toml`: PyO3 crate and maturin build configuration (`pyo3` 0.30.1 in Cargo.toml — ignore stale doc comments mentioning 0.27.2).
- `.cargo/config.toml`: Target rustflags (Windows main-thread stack reserve).
- `mkdocs.yml` and `mkdocs.docs.yml`: Documentation site configuration.
- `.pre-commit-config.yaml` and `.pydocstylerc`: Pre-commit and Python docstring lint settings.
- `src/cli/common_args.rs`: Shared CLI value parser configuration (not a file config, but where CLI parsing rules live).

**Core Logic:**
- Counting dispatch: `src/cli/commands/count.rs` (`execute_count`).
- Counting engine core: `src/count/engine.rs`, `src/count/pipeline.rs`, `src/count/binned_v3.rs`, `src/count/external_memory.rs`.
- Compact counting: `src/cli/commands/count_compact.rs`, `src/hash/compact_counter.rs`.
- RKDB v3 codec & I/O: `src/database/format_v3.rs`.
- Unified readers: `src/database/reader.rs` (`DatabaseReader`), `src/database/query.rs` (`UnifiedQueryReader`), `src/database/text_reader.rs` (`resolve_db_kind`).
- k-mer encoding: `src/kmer/encoding.rs`, `src/kmer/canonical.rs`, `src/kmer/extract.rs`, `src/kmer/simd_encode.rs`.
- Large-k (`k = 65..=256`): `src/largek/kmer.rs`, `src/largek/count.rs`, `src/largek/store.rs`.
- Sequence/BAM/SAM/zstd input: `src/io/sequence_stream.rs`, `src/io/bam.rs`, `src/io/zstd.rs`, `src/io/input_specs.rs`.
- Atomic output & exit codes: `src/io/atomic.rs`, `src/error.rs`, `src/main.rs`.
- Set algebra: `src/algebra/expr.rs`, `src/algebra/kernel.rs`, `src/algebra/exec.rs`.
- Profiling & ntCard: `src/profile/fit.rs`, `src/profile/analysis.rs`, `src/profile/histogram.rs`, `src/profile/ntcard.rs`.
- Smudgeplot: `src/smudgeplot/pairs.rs`, `src/smudgeplot/aggregate.rs`, `src/smudgeplot/inference.rs`, `src/smudgeplot/smu.rs`.
- Filter-reads (note: **not** `src/filter_reads.rs`): `src/cli/commands/filter_reads.rs`.
- Fuzzy query: `src/fuzzy/query.rs`, `src/fuzzy/mutation.rs`, `src/fuzzy/wildcard.rs`.

**Testing:**
- Rust integration/contract tests: top-level `tests/*_tests.rs` (e.g. `tests/rkdb_v3_contract_tests.rs`, `tests/count_engine_tests.rs`, `tests/binned_v3_fast_path_tests.rs`, `tests/p26_largek_binned_tests.rs`) plus topic-named tests like `tests/large_k_tests.rs`, `tests/smudgeplot_cli.rs`, `tests/profile_cli.rs`.
- Shared test helpers: `tests/common/mod.rs`.
- Fixtures: `tests/fixtures/` (and `tests/fixtures/interop/`, `tests/fixtures/input_formats/` for binary container/compression inputs).
- In-module unit tests: `#[cfg(test)] mod tests { ... }` inside `src/*.rs` (and `#[cfg(test)] mod ...;` declarations in parent `mod.rs` — note `src/database/merge_tests.rs` currently has no `mod merge_tests;` declaration anywhere in `src/` and references legacy `super::memory::{MemoryMonitor, constraints}` paths, so it is an uncompiled orphan file; do not pattern-match new tests after it).
- PyO3 tests: `pyo3/tests/test_*.py` (`conftest.py` manages building/importing `pyrustkmer`).
- Source-tree lints as tests: `tests/cjk_check.rs` (uses `syn` to parse Rust source AST and enforce CJK string-literal lint policy from plan 01-04) and `tests/exit_codes_and_atomic_output_tests.rs` — run `cargo test` after changing CLI messages or literals.

## Module Organization and Naming Conventions

**Rust Modules & Files:**
- `snake_case.rs` for files and modules; directories are `snake_case` (`src/count/`, `src/largek/`, `src/smudgeplot/`). No kebab-case Rust filenames.
- Each domain subdirectory has a `mod.rs` that declares submodules and selectively re-exports the public API (`pub use ...`) so callers write `rustkmer::count::CountEngine` or `rustkmer::largek::BigKmer` rather than deep paths — though `cli` submodules are reached via `crate::cli::commands::<name>::...`.
- Visibility discipline:
  - Public library types/functions use `pub` and are re-exported in `mod.rs` only when intended for external crate consumers.
  - Internal helpers used across submodules of one domain use `pub(crate)` or `pub(super)` (e.g. `pub(crate) mod binned_v3;`, `pub(crate) mod pipeline;` in `src/count/mod.rs`, `pub(crate) mod sha256_fast;` in `src/hash/mod.rs`, `BatchVecPool` as `pub(crate)`).
  - Format-private constants/structs stay private (`const BLOCK_KEYS: usize = 16_384;` in `external_memory.rs`, `struct SufW<const W: usize>(...)` in `largek/count.rs`).
- Binary entry points: Single binary `rustkmer` configured via `[[bin]] name = "rustkmer" path = "src/main.rs"` in `Cargo.toml`. There is **no `src/bin/` directory** — do not create `src/bin/*.rs` for product subcommands; add a `Commands` variant and handler in `src/cli/commands/` instead.

**Types, Functions, Constants:**
- Types/traits/enums: `CamelCase` (`CountEngine`, `EngineConfig`, `V3FileReader`, `UnifiedQueryReader`, `BigKmer`, `DatabaseReader`, `ReaderLoadMode`, `BinnedAttemptError`).
- PyO3 wrapper types are prefixed with `Py` (`PyCounter`, `PyDatabase`, `PyFuzzyQuery`) and stats/result structs are named `Py<Name>Stats` / `Py<Name>Result` (`PyCounterStats`, `PyQueryResult`), exported from `pyo3/src/lib.rs` via `pub use`.
- Functions/methods: `snake_case`, verb-first (`execute_count`, `run_external_budget_count`, `try_binned_v3_into_file`, `write_largek_db`, `read_kmc_pairs`, `read_db_pairs_u64`, `probe_str`, `query_kmer`). Command handlers are named `execute_<command>` (`execute_filter_reads`, `execute_smudgeplot`, `execute_profile`).
- Constants: `SCREAMING_SNAKE_CASE` with unit/meaning encoded in name where ambiguous (`DEFAULT_KEYS_PER_BATCH`, `S_MAX_LEAF_KEYS`, `MIN_BUDGET_BYTES`, `LARGEK_MAGIC`, `CODEC_ZLIB_BLOCKS`, `PARALLEL_CHUNK_BYTES`).
- Error types: `<Domain>Error` implementing `thiserror::Error` (`KmerError`, `ProcessingError`, `ProfileError`, `SmudgeplotError`, `PersistenceError`); constructors named by category (`ProcessingError::usage`, `ProcessingError::invalid_input`, `ProcessingError::output_exists`, `ProcessingError::overflow`).

**Comments & Documentation:**
- Module-level inner doc comments (`//!`) are extensive and explain invariants, on-disk layout byte offsets, thread contracts, and why fallbacks exist — preserve and update them when changing behavior (but code at HEAD wins when stale).
- `#![deny(clippy::print_stdout, clippy::print_stderr, clippy::dbg_macro)]` at crate roots; modules allowed to print user-facing output opt out with an explicit module-level `#![allow(...)]` (e.g. `src/cli/mod.rs`) rather than scattering local allows.

## Where to Add New Code

**New CLI Subcommand:**
1. Add a `Commands::NewCmd(NewCmdArgs)` variant (or inline fields for simple commands, matching neighbors) in `src/cli/args.rs`. If `k` is involved, use `value_parser = crate::cli::common_args::parse_k_1_256` (or `parse_k_1_64`) and `src/cli/common_args.rs` validators. If it needs a preset transformation, wire it into `Commands::apply_preset` in `src/cli/args.rs`.
2. Create `src/cli/commands/new_cmd.rs` containing `#[derive(clap::Args)] pub struct NewCmdArgs` (if struct-style) and `pub fn execute_new_cmd(args: &NewCmdArgs) -> ProcessingResult<()>`; declare `pub mod new_cmd;` in `src/cli/commands/mod.rs`.
3. Add the match arm in `execute_command` in `src/main.rs` calling `rustkmer::cli::commands::new_cmd::execute_new_cmd(...)?`. Use `AtomicFileWriter` for file outputs and never print diagnostics to stdout unless intentional.
4. If PyO3 also needs it, add a thin wrapper in `pyo3/src/` (new file + `mod` + class/function registration in `pyo3/src/lib.rs`) that calls the same library core, not shelling out to the CLI.
5. Tests: add `tests/new_cmd_cli.rs` (or extend `tests/<domain>_tests.rs`) invoking the binary via `env!("CARGO_BIN_EXE_rustkmer")` (pattern used across `tests/*_cli.rs`) and asserting exit codes / stderr `error_code:` lines. If user-visible flags/exit codes change, update `docs/cli-contract.md` and `README.md`/`USER_GUIDE.md` as required by contract tests (e.g. `tests/migration_table_contract_tests.rs`).

**New Counting Strategy or Engine Optimization:**
- If `k <= 64` and produces RKDB: add a module under `src/count/` (declare in `src/count/mod.rs`, prefer `pub(crate)` unless public API), reuse `for_each_window` (`src/kmer/extract.rs`), `CountFilter` (`src/hash/filtering.rs`), and `format_v3` encoders (`src/database/format_v3.rs`), and hook its eligibility/dispatch branch into `execute_count` in `src/cli/commands/count.rs` (or `CountEngine` in `src/count/engine.rs` if it is a producer/worker scheduling variant). Ensure fallback to `CountEngine` happens **before** any output bytes commit.
- If `k > 64`: extend `src/largek/count.rs` / `src/largek/kmer.rs` / `src/largek/store.rs` — do **not** force large-k into `u128` containers.
- Dense concurrent hash table primitives go in `src/hash/` and are declared in `src/hash/mod.rs`.
- Tests: `tests/<feature>_tests.rs` with thread-count differential assertions (`threads=1` vs `threads=N` byte-identical `.rkdb` SHA-256, modeled on `tests/rkdb_v2_byte_identity_tests.rs` and `tests/binned_v3_fast_path_tests.rs`).

**New Database Format or Compression Codec:**
- RKDB v3 block codec: extend `src/database/format_v3.rs` (`V3Header::validate` accepted codec list, `parse_v3_structure`, block encode/decode helpers, `V3FileReader` query support, writer struct) and expose user flags through `src/cli/commands/count.rs` preflight and `src/cli/commands/convert.rs` (`ConvertArgs`). Update `DatabaseReader::open_v3` pread eligibility (`src/database/reader.rs`) if random `pread` block decode is supported; otherwise keep mmap decode. Add golden/roundtrip tests in `tests/rkdb_v3_*` and codec-specific file.
- External container reader/writer (e.g. `.kmc` writer — currently deliberately absent): create `src/database/<fmt>_format.rs`, declare `pub mod <fmt>_format;` in `src/database/mod.rs`, add `DatabaseFileKind` variant and content magic sniff in `src/database/text_reader.rs` (`detect_database_file_kind` and `DbFormatArg` if user-selectable), wire into `UnifiedQueryReader::open_with_format` (`src/database/query.rs`) and `src/database/pairs_io.rs` (`read_db_pairs_u64_with_format`, `read_db_summary_info_with_format`) so `convert`/`merge`/`info`/`dump` work automatically. For point-query mmap acceleration without full load, add a variant to `ExternalIndexReader` in `src/database/external_index.rs` with a full-decode fallback.

**New Algebra Operator:**
- Add AST variant/name in `src/algebra/expr.rs` (`NaryOp`/`UnaryOp`/`LabelOp`, `from_name`, `as_str`, `validate_static`, JSON/string parser rules), pure per-key math in `src/algebra/kernel.rs`, and streaming merge combination in `src/algebra/exec.rs`. Update frozen spec `docs/algebra-semantics-spec.md` and golden/AST tests (`tests/algebra_spec_contract_tests.rs`, `tests/algebra_meryl_golden_tests.rs`) and PyO3 `pyo3/src/algebra_py.rs` if exposed to Python.

**New Input Compression or Sequence Format:**
- Add pure-Rust decoder support in `src/io/` (like `src/io/zstd.rs`) and hook magic-byte detection and `Read` wrapping inside `src/io/sequence_stream.rs` (`CompressionType` in `src/io/fastq.rs` if a new magic/compression enum variant). Never match compression by extension alone. Verify `scripts/ci/check_zero_c.py` still passes.
- Put binary/compressed fixtures in `tests/fixtures/input_formats/` (add `manifest.json` entry and disguised-extension case like the existing `gz_disguised_as.fa` / `bz2_disguised_as_gz.gz` fixtures) and cover in `tests/input_extensions_tests.rs` or `tests/bam_sam_and_filter_reads_tests.rs`.

**New Profiling or Smudgeplot Feature:**
- GenomeScope math/model/fit/reliability: `src/profile/` (`mod.rs` uses private `mod fit;` with `pub use` re-exports — follow that pattern for internal modules, and `pub mod` only for `histogram`, `ntcard`, `reliability`). CLI handler wiring in `src/cli/commands/profile.rs` or `src/cli/commands/histogram.rs`; renderers in `src/report/profile.rs` or `src/report/svg.rs`.
- Smudgeplot statistics: `src/smudgeplot/` (`pairs.rs`, `aggregate.rs`, `inference.rs`, `smu.rs`); SVG/plots in `src/report/smudgeplot.rs` and `src/report/smudgeplot/heatmap.rs`; CLI in `src/cli/commands/smudgeplot.rs`. Tests in `tests/profile_*` and `tests/smudgeplot_*`.

**Utilities and Shared Helpers:**
- Shared CLI flag parsers: `src/cli/common_args.rs` (never duplicate `k` or `--memory` string parsers — `--memory` parsing lives in `src/count/external_memory.rs::parse_memory_size_bytes`).
- Shared k-mer encoding/canonicalization helpers: `src/kmer/encoding.rs` and `src/kmer/canonical.rs`.
- Atomic file writes: `src/io/atomic.rs` (never hand-roll `File::create` + rename in a new module).

## Recent Feature Placement Patterns (Where Files Were Added Lately)

Recent commits on `dev` (`2026-12-25` through `2026-12-30`, HEAD `7703aab`) show a consistent convention: **one self-contained domain module per capability, wired into existing `mod.rs` + `Commands` + `count`/`query`/`convert` dispatch, plus a dedicated top-level `tests/` integration test target and binary fixtures under `tests/fixtures/`**:

- **2026-12-30 (P26 perf/presets):**
  - `src/count/binned_v3.rs` (fast path, `pub(crate)` in `src/count/mod.rs`) and `src/hash/sha256_fast.rs` (`pub(crate)` in `src/hash/mod.rs`) + `tests/binned_v3_fast_path_tests.rs`.
  - Large-k prefix-binned counter expanded in `src/largek/count.rs` + `tests/p26_largek_binned_tests.rs`.
  - `--preset kmc|jf` added in `src/cli/args.rs` (`PresetArg`) + `tests/p26_presets_tests.rs`; foldhash/KFF perf work in `src/cli/commands/filter_reads.rs` and `src/database/kff_format.rs` + `tests/p26_filter_kff_perf_tests.rs`.
- **2026-12-29 (BAM/SAM, filter-reads, large-k, KFF, mmap JF, v3 block codec, ntCard, PyO3 algebra):**
  - `src/io/bam.rs` + `src/cli/commands/filter_reads.rs` (subcommand handler, **not** `src/filter_reads.rs`) + `tests/bam_sam_and_filter_reads_tests.rs` and BAM/SAM fixtures in `tests/fixtures/interop/` (`sample_reads.bam`, `sample_reads.sam`, `make_bam_fixture.py`, truth FASTA/FASTQ). Wired via `Commands::FilterReads` in `src/cli/args.rs` and arm in `src/main.rs`.
  - Entire `src/largek/` module (`mod.rs`, `kmer.rs`, `count.rs`, `store.rs`) + `pub mod largek;` in `src/lib.rs` + `tests/large_k_tests.rs`. Dispatch via early branch in `execute_count` (`k > 64`) and `execute_merge`, plus `LargeK` variant in `DatabaseFileKind` (`src/database/text_reader.rs`) and `UnifiedQueryReader` (`src/database/query.rs`).
  - `src/database/kff_format.rs` + `tests/kff_interop_tests.rs` + KFF fixtures `tests/fixtures/interop/kff_k*.{kff,truth.tsv}`.
  - `src/database/external_index.rs` + `tests/external_mmap_index_tests.rs`, wired as `UnifiedQueryReader::ExternalIndex` in `src/database/query.rs`.
  - Per-block zlib codec in `src/database/format_v3.rs` + `tests/rkdb_v3_zlib_blocks_tests.rs` and `tests/v3_default_and_compress_blocks_cli.rs`; CLI `--compress-blocks` added in `src/cli/args.rs` and `src/cli/commands/convert.rs`.
  - `src/profile/ntcard.rs` (`pub mod ntcard;` in `src/profile/mod.rs`) + `--approximate` flags in `src/cli/args.rs` and parallel ntCard path in `src/cli/commands/histogram.rs` + `tests/approx_histogram_tests.rs`.
  - `pyo3/src/algebra_py.rs` (`mod algebra_py;` + `wrap_pyfunction!` in `pyo3/src/lib.rs`) + `pyo3/tests/test_v3_algebra_gil.py` and `pyo3/tests/test_save_database_byte_identity.py`.
  - `src/io/input_specs.rs` and `src/io/zstd.rs` (P22b zstd multi-frame and list/stdin inputs) + fixtures `tests/fixtures/input_formats/` + `tests/input_extensions_tests.rs`.
- **2026-12-28 (external interop & algebra):**
  - `src/database/jf_format.rs` and `src/database/kmc_format.rs` + `tests/interop_jf_kmc_tests.rs` + `--db-format` (`DbFormatArg` in `src/database/text_reader.rs`) on query/dump/info/convert commands.
  - New domain directory `src/algebra/` (`mod.rs`, `expr.rs`, `kernel.rs`, `exec.rs`) + command handlers `src/cli/commands/algebra.rs` and `src/cli/commands/filter.rs` + `Commands::Algebra` / `Commands::Filter` in `src/cli/args.rs` and arms in `src/main.rs` + `tests/algebra_*_tests.rs` suite. Spec in `docs/algebra-semantics-spec.md` and design plan in `docs/implementation/phase-21-set-algebra-plan.md`.
- **2026-12-25 / 2026-12-26 (storage, PyO3 reader unification, external memory, parallel pipelines):**
  - `src/database/format_v3.rs`, `src/cli/commands/convert.rs`, `src/cli/commands/info.rs`, `src/database/pairs_io.rs` (P20a frozen v3 codec & convert/info).
  - `src/database/probe.rs` (P20b single probe primitive), `src/database/reader.rs` (P17 unified `DatabaseReader` that PyO3 `pyo3/src/database.rs` now wraps in `Arc<DatabaseReader>`).
  - `src/count/external_memory.rs` (P20c strict `--memory` executor) and `src/cli/commands/count_compact.rs` + `src/hash/compact.rs` + `src/hash/compact_counter.rs` (`--engine compact` dual-engine backend).
  - `src/count/pipeline.rs`, `src/count/sorted_write.rs`, `src/kmer/simd_encode.rs` (P19 parallel S1/S2 and SIMD encode) and `src/hash/soa_table.rs`.
  - `src/io/atomic.rs` (P15 atomic writer and structured exit codes in `src/main.rs`), `src/io/sequence_stream.rs` (P16 replacement of external `bio` crate reader with in-house `SequenceStream` and `src/database/query_service.rs`).

Takeaway for placement: prefer adding a focused module to the existing domain directory (`src/<domain>/<feature>.rs`), register it in that directory's `mod.rs` (keeping `pub(crate)` for internal fast paths), and expose it through existing dispatch points (`src/cli/args.rs`, `src/cli/commands/mod.rs`, `src/main.rs` or inside `count.rs`/`query.rs` dispatchers) rather than creating parallel top-level trees or new binary crates. Put regression tests in a new top-level `tests/<capability>_tests.rs` so Cargo auto-discovers them, and keep binary truth fixtures under `tests/fixtures/<group>/`.

## Special Directories

**`target/` and `pyo3/target/` (and `.pytest_cache/`, `.ruff_cache/`):**
- Purpose: Cargo and Python test/build artifacts. Root binary/tests compile into `target/`; PyO3 extension builds into `pyo3/target/` unless `CARGO_TARGET_DIR` is set.
- Generated: Yes
- Committed: No (gitignored — see `.gitignore`).

**`tests/fixtures/`:**
- Purpose: Checked-in golden `.rkdb` containers, `golden_manifest.sha256`, `golden_v3_reference.hex`/`.sha256`, interop `.jf`/`.kmc`/`.kff`/`.bam`/`.sam` and truth TSVs, disguised-extension compressed inputs, profile/smudgeplot truth tables.
- Generated: No (hand-built or produced by fixture generator scripts such as `tests/fixtures/interop/make_bam_fixture.py` and `tests/golden_generate.rs`, then committed).
- Committed: Yes — golden byte-identity tests (`tests/golden_sha256_tests.rs`, `tests/rkdb_v3_golden_tests.rs`) compare against these exact bytes; do not regenerate casually.

**`.planning/`:**
- Purpose: GSD planning state, roadmaps (`ROADMAP.md`, `MILESTONES.md`), phase plans (`phases/`, `milestones/v2.1-phases/` etc.), quick-task records (`quick/`, `quick-batches/`), research (`research/`), and codebase maps (`codebase/`).
- Generated: Partially (authored by GSD workflows/agents).
- Committed: Yes (project-tracked).

**Root `.693950/`, `.LRtgKq/`, `.tmp/`, `.pytest_cache/`, `*.profraw`, stray `mer_counts_merged.jf`:**
- Purpose: Ephemeral local run/spill/profiling leftovers in the working tree (e.g. LLVM coverage `.profraw` files at repo root, merge temp dot-dirs).
- Generated: Yes
- Committed: No — never read them as source-of-truth or place new code there; prefer `tempfile::TempDir` in tests instead of repo-root scratch files.

**`.github/workflows/` and `packaging/bioconda/`:**
- Purpose: CI/release automation and Bioconda package recipes (`scripts/ci/build_conda_binary_package.py`, `render_bioconda_recipe.py` support conda release packaging without compiled C libs).
- Generated: No
- Committed: Yes

---

*Structure analysis: 2026-12-30*
