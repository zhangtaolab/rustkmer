---
last_mapped_commit: acd9989c42efcd49e9e60cbcc2325f60bdb6247b
last_mapped_at: 2026-12-20
---
# Codebase Structure

**Analysis Date:** 2026-12-20

## Directory Layout

```text
rustkmer/
├── Cargo.toml                  # Root `rustkmer` library/binary package
├── Cargo.lock                  # Root dependency lockfile
├── .cargo/config.toml          # Cargo configuration
├── .github/workflows/          # CI workflow definitions
├── .gsd/                       # GSD tooling configuration
├── .opencode/                  # OpenCode tooling configuration
├── .planning/                  # GSD plans, state, and generated codebase maps
├── .tmp/                       # Scratch/backup material; not implementation source
├── src/
│   ├── main.rs                 # CLI parse/log/dispatch entry point
│   ├── lib.rs                  # Native public module surface and key re-exports
│   ├── error.rs                # General counting/storage/I/O error types
│   ├── cli/
│   │   ├── args.rs             # Clap grammar and typed command arguments
│   │   └── commands/
│   │       ├── mod.rs          # Compiled command-module registry
│   │       ├── args.rs         # Convenience re-export of the main CLI arguments
│   │       ├── count.rs        # FASTA/FASTQ → counter → text/RKDB
│   │       ├── query.rs        # Exact query modes and validation
│   │       ├── stats.rs        # Database statistics command
│   │       ├── dump.rs         # Database export command
│   │       ├── fuzzy.rs        # Single/batch fuzzy-query commands
│   │       ├── prefix.rs       # Prefix-query command
│   │       ├── merge.rs        # Merge configuration and output command
│   │       ├── histogram.rs    # RKDB → two-column histogram
│   │       ├── fastq_stats.rs  # Streaming FASTQ audit
│   │       ├── lineage_audit.rs# FASTQ/RKDB/histogram consistency audit
│   │       ├── profile.rs      # Histogram → profile analysis/report
│   │       ├── smudgeplot.rs   # RKDB/SMU → Smudgeplot analysis/report
│   │       └── benchmark.rs    # Not declared by `commands/mod.rs`; not wired
│   ├── kmer/
│   │   ├── mod.rs              # `Kmer` value and module exports
│   │   ├── encoding.rs         # Two-bit encode/decode/reverse complement
│   │   ├── canonical.rs        # Canonical representative selection
│   │   ├── operations.rs       # K-mer operations
│   │   └── validation.rs       # Base and k-mer validation
│   ├── io/
│   │   ├── discovery.rs        # Input file discovery
│   │   ├── fasta.rs            # FASTA reader and convenience operations
│   │   ├── fastq.rs            # FASTQ reader and compression abstraction
│   │   └── mmap.rs             # General memory-mapped file wrapper
│   ├── hash/
│   │   ├── table.rs            # Dense/wide concurrent `KmerCounter`
│   │   ├── filtering.rs        # Count filters and filtering results
│   │   ├── matrix.rs           # Count matrix support
│   │   └── overflow.rs         # Overflow support
│   ├── database/
│   │   ├── mod.rs              # Storage/query public exports
│   │   ├── format.rs           # RKDB v2 wire types, eager DB, merge dispatch
│   │   ├── query.rs            # Preloaded/seek-based exact queries
│   │   ├── index.rs            # Database index implementation
│   │   ├── prefix_query.rs     # Prefix lookup
│   │   ├── prefix_query_optimized.rs # Optimized/hybrid prefix lookup
│   │   ├── suffix_query.rs     # Suffix lookup
│   │   ├── stats.rs            # Database statistics
│   │   ├── memory.rs           # Database memory accounting/helpers
│   │   ├── merge_config.rs     # Merge configuration/stats/strategy types
│   │   ├── merge_error.rs      # Merge-specific errors
│   │   ├── merge_tests.rs      # Not declared by `database/mod.rs`; inactive test module
│   │   ├── streaming_merge.rs  # External sorted-run and k-way merge machinery
│   │   ├── prefix_cache_merge.rs # Prefix-bucket merge route
│   │   └── temp_lifecycle.rs   # Temporary directory ownership and cleanup
│   ├── fuzzy/
│   │   ├── query.rs            # Fuzzy-query execution
│   │   ├── expansion.rs        # Query expansion
│   │   ├── mutation.rs         # Mutation generation
│   │   ├── normalization.rs    # Input normalization
│   │   ├── wildcard.rs         # Wildcard behavior
│   │   ├── performance.rs      # Fuzzy performance helpers
│   │   ├── constants.rs        # Fuzzy limits/constants
│   │   └── error.rs            # Fuzzy-specific errors
│   ├── profile/
│   │   ├── mod.rs              # Supported public analysis facade
│   │   ├── histogram.rs        # Two-column histogram value/parser/statistics
│   │   ├── distribution.rs     # Log-gamma/negative-binomial functions
│   │   ├── partitions.rs       # Integer partitions and topology catalog
│   │   ├── model.rs            # Mixture model, coefficients, predictions
│   │   ├── optimize.rs         # Levenberg–Marquardt and linear solver
│   │   ├── fit.rs              # Deterministic multi-start model fitting
│   │   ├── analysis.rs         # Uncertainty, estimates, diagnostics, selection
│   │   └── error.rs            # `ProfileError` and domain `Result`
│   ├── smudgeplot/
│   │   ├── mod.rs              # Supported public analysis facade
│   │   ├── smu.rs              # Checked sparse SMU rows/table and parsing
│   │   ├── pairs.rs            # RKDB/entry Hamming-1 pair extraction
│   │   ├── aggregate.rs        # Local peaks, fishnets, structures, summaries
│   │   ├── inference.rs        # Lambda grid and complete smudge analysis
│   │   └── error.rs            # `SmudgeplotError` and domain result
│   ├── report/
│   │   ├── mod.rs              # JSON finite values, SHA-256, atomic publication
│   │   ├── svg.rs              # Shared SVG scales/primitives/escaping
│   │   ├── profile.rs          # Genome-profile artifact renderer
│   │   ├── smudgeplot.rs       # Smudgeplot artifact renderer
│   │   └── smudgeplot/
│   │       └── heatmap.rs      # Smudgeplot heatmap SVG rendering
│   ├── config/manager.rs       # File/environment/operation configuration objects
│   ├── core/
│   │   ├── database/           # Secondary metadata-aware persistence API
│   │   ├── metadata.rs         # Metadata schemas and validation
│   │   └── monitoring.rs       # Feature-gated global metrics/timers
│   ├── memory/efficiency.rs    # Memory reports, paging, and thresholds
│   └── output/
│       ├── binary.rs           # Secondary binary output serializer
│       └── text.rs             # Secondary text output serializer
├── pyo3/
│   ├── Cargo.toml              # Separate `rustkmer-pyo3` cdylib package
│   ├── pyproject.toml          # Python build/package configuration
│   ├── build.rs                # PyO3 build configuration
│   ├── src/lib.rs              # `pyrustkmer` module/class registry
│   ├── src/counter.rs          # Python counting adapter
│   ├── src/database.rs         # Python database/query/merge adapter
│   ├── src/fuzzy_query.rs      # Python fuzzy adapter
│   ├── src/prefix_query.rs     # Python prefix adapter
│   ├── src/formatter.rs        # Python formatting adapter
│   ├── src/errors.rs           # Python error translation
│   └── tests/                  # Python binding tests
├── tests/
│   ├── common/                 # Shared integration-test helpers
│   ├── fixtures/               # RKDB, FASTA, profile, SMU, oracle fixtures
│   ├── unit/                   # Grouped unit-style integration tests
│   ├── integration/            # Grouped cross-module tests
│   ├── contract/               # Contract tests
│   ├── consistency/            # Consistency tests
│   ├── property/               # Property tests
│   ├── performance/            # Performance-oriented tests
│   ├── converted/              # Converted test suites
│   ├── 007-api-compatibility/  # API compatibility suite
│   ├── *_cli.rs                # Root-level CLI integration tests
│   ├── *_hermes_acceptance.rs  # Root-level acceptance tests
│   └── merge_*_tests.rs        # Merge routing/parity/cleanup tests
├── test_data/                  # General sequence/k-mer data and generators
├── data/                       # Local biological run data; no tracked files
├── docs/                       # User/developer documentation and guides
├── examples/                   # Bash/Python/application examples
├── scripts/                    # Test, benchmark, build, version shell scripts
├── tools/                      # Auxiliary Cargo package manifest
└── target/                     # Root Cargo build output
```

## Directory Purposes

**`src/cli/`:**
- Purpose: Own the command-line contract and orchestration, not reusable scientific mathematics.
- Contains: Clap definitions, one compiled handler per subcommand, command-specific validation and presentation.
- Key files: `src/cli/args.rs`, `src/cli/commands/mod.rs`, `src/main.rs`.
- Rule: Register every handler in `src/cli/commands/mod.rs` and dispatch it in `src/main.rs`; a file on disk is not a live command without both steps.

**`src/kmer/`, `src/hash/`, and `src/io/`:**
- Purpose: Form the reusable sequence-to-count foundation.
- Contains: Packed-key operations, canonicalization, concurrent tables, filtering, FASTA/FASTQ parsing, file discovery, and compression.
- Key files: `src/kmer/encoding.rs`, `src/kmer/canonical.rs`, `src/hash/table.rs`, `src/io/fastq.rs`.
- Rule: Put DNA/key semantics in `src/kmer/`, mutable count behavior in `src/hash/`, and record/file concerns in `src/io/`.

**`src/database/`:**
- Purpose: Own RKDB persistence, retrieval, database statistics, merge strategies, and database temp resources.
- Contains: Wire codecs, eager and seekable query types, prefix/suffix engines, external sorting, prefix-cache merging, and cleanup.
- Key files: `src/database/format.rs`, `src/database/query.rs`, `src/database/streaming_merge.rs`, `src/database/prefix_cache_merge.rs`.
- Rule: Reuse `DatabaseHeader` and `KmerEntry` for all RKDB I/O; do not create another byte-layout implementation in a command.

**`src/profile/`:**
- Purpose: Implement genome-profile parsing, models, fitting, uncertainty, and candidate selection as a native library.
- Contains: Private numerical modules plus a public facade and public histogram module.
- Key files: `src/profile/mod.rs`, `src/profile/analysis.rs`, `src/profile/fit.rs`, `src/profile/model.rs`.
- Rule: Depend on the facade from commands and reports. Add exports deliberately in `src/profile/mod.rs`; do not make every internal module public.

**`src/smudgeplot/`:**
- Purpose: Implement coverage-pair data structures, pair extraction, local aggregation, lambda inference, and smudge summaries.
- Contains: Public algorithm modules and a private typed error module re-exported by the facade.
- Key files: `src/smudgeplot/smu.rs`, `src/smudgeplot/pairs.rs`, `src/smudgeplot/aggregate.rs`, `src/smudgeplot/inference.rs`.
- Rule: Keep RKDB adaptation in `pairs.rs`, sparse-table validation in `smu.rs`, spatial/structural aggregation in `aggregate.rs`, and lambda orchestration in `inference.rs`.

**`src/report/`:**
- Purpose: Convert completed analysis values into artifact contents and publish report directories.
- Contains: Shared JSON/hash/filesystem helpers, SVG primitives, one renderer per analysis domain, and the Smudgeplot heatmap submodule.
- Key files: `src/report/mod.rs`, `src/report/profile.rs`, `src/report/smudgeplot.rs`, `src/report/svg.rs`.
- Rule: Rendering functions return file maps; `write_output_directory` owns final directory side effects. Keep fitting and inference out of renderers.

**`src/fuzzy/`:**
- Purpose: Own approximate matching, expansion, mutation, normalization, wildcard behavior, and related performance helpers.
- Contains: Fuzzy domain implementation and errors.
- Key files: `src/fuzzy/query.rs`, `src/fuzzy/expansion.rs`, `src/fuzzy/mutation.rs`.
- Rule: Keep the CLI adapter in `src/cli/commands/fuzzy.rs`; keep reusable approximate-matching rules here.

**`src/config/`, `src/core/`, `src/memory/`, and `src/output/`:**
- Purpose: Provide public secondary configuration, metadata/persistence, monitoring, memory, and generic output APIs.
- Contains: Support modules that are not mandatory dependencies of every primary CLI flow.
- Key files: `src/config/manager.rs`, `src/core/metadata.rs`, `src/core/monitoring.rs`, `src/memory/efficiency.rs`, `src/output/text.rs`.
- Rule: Do not reroute primary commands through these modules merely for symmetry; introduce them only when their actual abstraction is required.

**`pyo3/`:**
- Purpose: Build the separate Python extension around the root `rustkmer` library.
- Contains: Rust `#[pyclass]` adapters, Python packaging/build files, and Python tests.
- Key files: `pyo3/src/lib.rs`, `pyo3/src/database.rs`, `pyo3/Cargo.toml`, `pyo3/pyproject.toml`.
- Rule: Put native algorithms in root `src/`; use `pyo3/src/` only for Python types, conversion, GIL-aware adaptation, and registration. `database_backup.rs`, `database_new_approaches.rs`, and `*.stage1_fix_backup` files are not declared by `pyo3/src/lib.rs`; do not treat them as live implementation paths.

**`tests/`:**
- Purpose: Test public native APIs, command behavior, storage compatibility, merge routes, numerical correctness, and acceptance workflows.
- Contains: Inline-adjacent public integration tests, grouped suites, shared helpers, and fixtures/oracles.
- Key files: `tests/common/mod.rs`, `tests/profile_cli.rs`, `tests/smudgeplot_cli.rs`, `tests/merge_route_parity_tests.rs`, `tests/golden_sha256_tests.rs`.
- Rule: Put external-crate integration tests at `tests/*.rs`; reserve nested suite directories for suites that have explicit harness wiring.

**`docs/`, `examples/`, `scripts/`, and `test_data/`:**
- Purpose: Hold user/developer prose, runnable examples, operational shell scripts, and reusable biological test data respectively.
- Contains: Markdown guides, MkDocs assets/configuration, Python/Bash examples, test/build shell scripts, FASTA/k-mer data and generators.
- Key files: `docs/guides/`, `docs/implementation/`, `examples/README.md`, `scripts/test_current.sh`, `test_data/README.md`.
- Rule: Do not place production Rust modules or acceptance assertions in these directories.

## Key File Locations

**Entry Points:**
- `src/main.rs`: Root binary; argument parsing, logging initialization, query prevalidation, and command dispatch.
- `src/lib.rs`: Root `rlib`; declares `cli`, `database`, `hash`, `io`, `kmer`, `profile`, `report`, `smudgeplot`, and support modules.
- `src/cli/args.rs`: Complete live subcommand grammar, including `Histogram`, `FastqStats`, `LineageAudit`, `Profile`, and `Smudgeplot`.
- `pyo3/src/lib.rs`: `#[pymodule]` registration for the Python extension.
- `Cargo.toml`: Root package targets and dependency/features/release configuration.
- `pyo3/Cargo.toml`: Separate `cdylib` crate named `pyrustkmer` and its path dependency on `..`.

**Configuration:**
- `Cargo.toml`: Root crate metadata, dependencies, `profiling`/`disable-zstd` features, and release profile.
- `Cargo.lock`: Root resolved dependency graph.
- `.cargo/config.toml`: Repository Cargo behavior.
- `pyo3/Cargo.toml` and `pyo3/Cargo.lock`: Python extension dependencies and lock graph.
- `pyo3/pyproject.toml`: Python packaging/build settings.
- `pyo3/build.rs`: Python extension build script.
- `.pre-commit-config.yaml`: Pre-commit hooks.
- `.github/workflows/`: CI automation.
- `mkdocs.yml` and `docs/mkdocs.yml`: Documentation-site configuration files.

**Core Logic:**
- `src/cli/commands/count.rs`: Primary count orchestration and its text/RKDB writers.
- `src/hash/table.rs`: Dense/wide counter representation and atomic increment/merge logic.
- `src/kmer/encoding.rs`: Low-bit `u128` encode/decode and reverse complement.
- `src/kmer/canonical.rs`: Canonical k-mer transformation.
- `src/database/format.rs`: RKDB v2 format and merge route dispatcher.
- `src/database/query.rs`: Exact preloaded/disk query implementation.
- `src/profile/analysis.rs`: Complete profile candidate and genome-estimate pipeline.
- `src/profile/fit.rs`: Deterministic multi-start fitting and profiled linear length.
- `src/smudgeplot/pairs.rs`: Canonicalization, oriented Hamming-1 pairing, degree filtering, and pair frequencies.
- `src/smudgeplot/inference.rs`: Three-stage lambda inference and analysis assembly.
- `src/report/mod.rs`: Shared report publication and provenance helpers.

**Testing:**
- `tests/histogram_cli.rs`: RKDB→histogram command behavior and validation.
- `tests/fastq_stats_cli.rs`: FASTQ statistics command behavior.
- `tests/lineage_audit_cli.rs`: Cross-artifact consistency behavior.
- `tests/profile_analysis.rs`, `tests/profile_fit.rs`, `tests/profile_combinatorics.rs`: Profile public API and numerical/combinatorial behavior.
- `tests/smudgeplot_pairs.rs`, `tests/smudgeplot_inference.rs`, `tests/smudgeplot_smu.rs`: Smudgeplot public API behavior.
- `tests/profile_cli.rs`, `tests/smudgeplot_cli.rs`: Analysis command and report-artifact behavior.
- `tests/*_hermes_acceptance.rs`: End-to-end acceptance workflows for the native analysis/audit commands.
- `tests/golden_sha256_tests.rs`: RKDB byte-level golden verification.
- `tests/merge_routing_tests.rs`, `tests/merge_route_parity_tests.rs`, `tests/merge_cleanup_tests.rs`: Merge admission, route parity, and resource lifecycle.
- `tests/fixtures/profile/`: Histogram fixture, Python oracle generator, and expected GenomeScope values.
- `tests/fixtures/smudgeplot/`: SMU/pair fixtures and oracle generator.
- `pyo3/tests/`: Python-facing extension behavior.

## Naming Conventions

**Files:**
- Use `snake_case.rs` for modules and commands: `fastq_stats.rs`, `lineage_audit.rs`, `prefix_cache_merge.rs`.
- Name a command file after its subcommand concept: `profile.rs` implements `Profile`, `smudgeplot.rs` implements `Smudgeplot`.
- Use `mod.rs` as the module facade/registry: `src/profile/mod.rs`, `src/smudgeplot/mod.rs`, `src/cli/commands/mod.rs`.
- Use focused suffixes for implementation roles: `_query.rs`, `_merge.rs`, `_config.rs`, `_error.rs`, `_lifecycle.rs`.
- Name root integration tests `<domain>_<topic>.rs`, CLI tests `<command>_cli.rs`, and acceptance tests `<workflow>_hermes_acceptance.rs`.
- Prefix byte-stable fixtures with `golden_` and compatibility fixtures with `legacy_`, matching `tests/fixtures/golden_k21_canon_sorted.rkdb` and `tests/fixtures/legacy_v2_offset42.rkdb`.
- Do not use backup/approach suffixes for active code; files such as `pyo3/src/database_backup.rs` and `pyo3/src/formatter.rs.stage1_fix_backup` are not registered modules.

**Directories:**
- Use singular names for native domains: `src/profile/`, `src/smudgeplot/`, `src/database/`, `src/kmer/`.
- Use plural names for collections of tests, examples, scripts, fixtures, workflows, and guides.
- Nest a renderer submodule only when it has a cohesive multi-file implementation, as in `src/report/smudgeplot/heatmap.rs`.
- Keep command files flat under `src/cli/commands/`; introduce a child directory only when a command has substantial private supporting code.

**Public interfaces:**
- Use UpperCamelCase for types and Clap variants (`AnalysisOptions`, `SmuTable`, `FastqStats`) and `snake_case` for functions/modules (`analyze_histogram`, `hetmer_histogram_from_rkdb`).
- Let Clap derive kebab-case command names from variants; keep Rust filenames in snake_case.
- Re-export supported domain types from the nearest `mod.rs`; avoid deep imports into private profile modules.

## Where to Add New Code

**New CLI subcommand:**
- Argument contract: `src/cli/args.rs` (typed args struct plus a `Commands` variant).
- Primary code: `src/cli/commands/<command>.rs` for validation/orchestration only.
- Registration: `src/cli/commands/mod.rs`.
- Dispatch: `src/main.rs`.
- Reusable domain logic: an appropriate native module under `src/`, not the command handler.
- Tests: `tests/<command>_cli.rs`, plus `tests/<workflow>_hermes_acceptance.rs` when end-to-end artifact behavior is a requirement.
- Fixtures: `tests/fixtures/<domain>/`.

Follow the complete wiring pattern used by `histogram`:

```rust
// `src/cli/commands/mod.rs`
pub mod histogram;

// `src/main.rs`
rustkmer::cli::args::Commands::Histogram(args) => {
    rustkmer::cli::commands::histogram::execute_histogram(args)?;
}
```

**New native domain module:**
- Implementation: `src/<domain>/mod.rs` plus focused sibling files such as `error.rs` and `<operation>.rs`.
- Public export: add `pub mod <domain>;` to `src/lib.rs`; re-export only supported types/functions from `src/<domain>/mod.rs`.
- CLI integration: a thin handler in `src/cli/commands/` only if a command surface is required.
- Unit tests: `#[cfg(test)]` inside the implementation file for private invariants.
- Public API tests: `tests/<domain>_<topic>.rs`.

Use the existing stage boundaries rather than constructing a monolithic handler:

```rust
// Pattern from `src/cli/commands/profile.rs`.
let histogram = Histogram::parse(&input)?;
let result = analyze_histogram(&histogram, &options)?;
let files = profile_report::build_files(/* values, not files */)?;
report::write_output_directory(&args.output_dir, &files)?;
```

**New profile mathematics or estimate:**
- Distribution primitives: `src/profile/distribution.rs`.
- Integer partitions/topologies: `src/profile/partitions.rs`.
- Mixture coefficients/predictions: `src/profile/model.rs`.
- Optimizer: `src/profile/optimize.rs`.
- Multi-start fitting: `src/profile/fit.rs`.
- Uncertainty, genome estimates, scoring, candidate diagnostics/selection: `src/profile/analysis.rs`.
- Public exports: `src/profile/mod.rs`.
- Report-only fields/artifacts: `src/report/profile.rs`, not the numerical modules.
- Tests: the matching `tests/profile_*.rs` file; oracle inputs and expected values go in `tests/fixtures/profile/`.

**New Smudgeplot behavior:**
- SMU validation/parsing/serialization: `src/smudgeplot/smu.rs`.
- K-mer pair enumeration/filtering: `src/smudgeplot/pairs.rs`.
- Local peaks, structures, fishnets, summaries: `src/smudgeplot/aggregate.rs`.
- Lambda search and top-level analysis assembly: `src/smudgeplot/inference.rs`.
- Rendering: `src/report/smudgeplot.rs`; heatmap-specific drawing goes in `src/report/smudgeplot/heatmap.rs`.
- Shared SVG primitives: `src/report/svg.rs`.
- Tests: `tests/smudgeplot_pairs.rs`, `tests/smudgeplot_inference.rs`, `tests/smudgeplot_smu.rs`, or `tests/smudgeplot_cli.rs` according to the boundary changed.

**New RKDB/storage feature:**
- Wire metadata or record layout: `src/database/format.rs`; preserve v2 compatibility and update golden/legacy coverage.
- Exact lookup behavior: `src/database/query.rs`.
- Prefix/suffix lookup: the corresponding `src/database/prefix_query*.rs` or `src/database/suffix_query.rs` file.
- External sorted-run behavior: `src/database/streaming_merge.rs`.
- Prefix-bucket route: `src/database/prefix_cache_merge.rs`.
- Route options/statistics: `src/database/merge_config.rs`.
- Temp ownership/retention/sweeping: `src/database/temp_lifecycle.rs`.
- Public exports: `src/database/mod.rs` when the type is part of the supported flat database API.
- Tests: `tests/legacy_readback_tests.rs`, `tests/golden_sha256_tests.rs`, or the relevant `tests/merge_*_tests.rs` file.

**New sequence input capability:**
- Compression opener shared by FASTA/FASTQ: `src/io/fastq.rs` (`CompressedFileReader` and `DefaultCompressedFileReader`).
- FASTA-specific record behavior: `src/io/fasta.rs`.
- FASTQ-specific record behavior: `src/io/fastq.rs`.
- File selection: `src/io/discovery.rs`.
- Count integration: `src/cli/commands/count.rs` only after native reader support exists.
- Tests: use small FASTA/FASTQ fixtures under `tests/fixtures/` and command/API tests at `tests/`.

**New report artifact:**
- Domain renderer: `src/report/profile.rs` or `src/report/smudgeplot.rs`.
- Shared JSON/provenance/publication helper: `src/report/mod.rs` only when multiple domains need it.
- Shared drawing helper: `src/report/svg.rs` only when multiple renderers need it.
- Tests: extend the corresponding CLI test to assert exact filename, contents/schema, and no-clobber behavior; do not test rendering solely through SVG snapshots.

**New Python binding:**
- Native implementation: root `src/<domain>/` first.
- Adapter: an existing focused `pyo3/src/*.rs` module or a new focused sibling for a distinct Python class family.
- Registration: declare the module and add classes in `pyo3/src/lib.rs`.
- Error conversion: `pyo3/src/errors.rs` plus adapter-local `PyResult` mapping.
- Packaging changes: `pyo3/Cargo.toml` and, when Python metadata changes, `pyo3/pyproject.toml`.
- Tests: `pyo3/tests/test_<feature>.py`.
- Do not place profile/Smudgeplot mathematics in `pyo3/src/`; expose native functions through a thin adapter if Python support is required.

**Utilities:**
- Domain-only helpers: keep private functions in the consuming module or a focused sibling within that domain.
- Shared analysis-report helpers: `src/report/mod.rs`; shared SVG helpers: `src/report/svg.rs`.
- General sequence helpers: `src/kmer/` or `src/io/` according to whether they operate on packed keys or records/files.
- Python-only conversion helpers: `pyo3/src/utils.rs`.
- Avoid creating a catch-all root `src/utils.rs`; the live tree organizes helpers by domain.

**Tests and fixtures:**
- Private algorithm invariant: inline `#[cfg(test)]` beside the implementation.
- Public Rust API: `tests/<domain>_<topic>.rs`.
- CLI contract: `tests/<command>_cli.rs`.
- Cross-artifact acceptance: `tests/<workflow>_hermes_acceptance.rs`.
- Shared Rust test setup: `tests/common/`; import only through the suite's established module wiring.
- Golden binary data: `tests/fixtures/` with a manifest/checksum test when byte identity matters.
- Numerical oracle generator and expected values: `tests/fixtures/<domain>/` beside a README that explains regeneration.
- General biological sample data: `test_data/`; keep large/local run data in `data/` out of test assumptions.

## Special Directories

**`target/`:**
- Purpose: Root Cargo compilation artifacts.
- Generated: Yes.
- Committed: No; ignored by `.gitignore` and contains no tracked files.

**`pyo3/target/`, `pyo3/.pytest_cache/`, `pyo3/.ruff_cache/`, and `pyo3/.coverage`:**
- Purpose: Python-extension build and local test/lint/coverage artifacts.
- Generated: Yes.
- Committed: No; do not inspect or edit these for implementation mapping.

**`.planning/`:**
- Purpose: GSD project planning and generated codebase maps, including this document and `ARCHITECTURE.md`.
- Generated: Yes, by GSD workflows; the directory also contains project planning inputs.
- Committed: Yes for tracked planning files; generated map ownership remains with the orchestrator.

**`.tmp/`:**
- Purpose: Scratch and backup material, including outline-only map backups.
- Generated: Yes.
- Committed: No tracked files; never use it as implementation authority.

**`data/`:**
- Purpose: Local biological datasets/run products, organized under `data/SRR3265401/`.
- Generated: Dataset-dependent; treat as external input/run data.
- Committed: No tracked files; tests must not require this local tree.

**`test_data/` and `tests/fixtures/`:**
- Purpose: Reusable biological inputs, binary compatibility/golden data, and numerical oracle inputs/outputs.
- Generated: Some files have generators; preserve the generator and expected outputs together.
- Committed: `test_data/` and the golden/legacy fixture set are tracked; add each analysis fixture intentionally rather than assuming every working-tree fixture is tracked.

---

*Structure analysis: 2026-12-20*
