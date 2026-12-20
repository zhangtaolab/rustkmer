---
last_mapped_commit: acd9989c42efcd49e9e60cbcc2325f60bdb6247b
last_mapped_at: 2026-12-20
---
# Testing Patterns

**Analysis Date:** 2026-12-20

This map reflects the current working tree, including untracked `tests/profile_*`, `tests/smudgeplot_*`, `tests/lineage_audit_*`, and `tests/fastq_stats_cli.rs` targets and their fixtures. Cargo target discovery was checked against the live manifests, not inferred from tracked files alone.

## Testing Philosophy

The active Rust suite favors exact behavioral contracts over implementation mocks:

- Hand-calculated values, overflow boundaries, malformed rows, and non-finite numerical cases in `tests/profile_histogram.rs`, `tests/profile_distribution.rs`, and `tests/profile_combinatorics.rs`.
- Independent brute-force/reference comparisons in `tests/profile_hermes_acceptance.rs` and `tests/smudgeplot_hermes_acceptance.rs`.
- Real subprocess CLI tests with real temporary files in `tests/profile_cli.rs`, `tests/smudgeplot_cli.rs`, `tests/lineage_audit_cli.rs`, and `tests/fastq_stats_cli.rs`.
- Golden files and format-level compatibility checks in `tests/golden_tests.rs`, `tests/legacy_readback_tests.rs`, and `tests/round_trip_tests.rs`.

For new tests, assert the complete contract: exact maps/vectors or explicitly justified numeric tolerances, error variant/message, exit status, output bytes/schema, and whether an existing output was preserved. Do not reduce a regression test to `is_ok()`, `is_some()`, or a nonempty result when the expected value is known.

## Test Types

| Type | Current implementation | Evidence |
|---|---|---|
| Inline Rust unit tests | `#[cfg(test)] mod tests` beside implementation for pure helpers and invariants | `src/profile/distribution.rs`, `src/profile/fit.rs`, `src/smudgeplot/smu.rs`, `src/database/format.rs` |
| Cargo integration tests | Top-level `tests/*.rs`, using the library through `rustkmer::...` | `tests/profile_analysis.rs`, `tests/dense_differential_tests.rs`, `tests/merge_routing_tests.rs` |
| CLI end-to-end tests | `std::process::Command` with `env!("CARGO_BIN_EXE_rustkmer")`, temporary inputs, stdout/stderr and file assertions | `tests/profile_cli.rs`, `tests/smudgeplot_cli.rs`, `tests/lineage_audit_cli.rs` |
| Property/differential tests | `proptest` for encoding/counter invariants; deterministic pseudo-random or exhaustive reference loops for new algorithms | `tests/dense_proptest_tests.rs`, `tests/profile_combinatorics.rs`, `tests/smudgeplot_pairs.rs` |
| Python binding integration | pytest against the compiled `pyrustkmer` module and real temporary FASTA/FASTQ/database files | `pyo3/tests/test_counter.py`, `pyo3/tests/test_database_merge.py`, `pyo3/tests/test_export.py` |
| Source-tree policy test | Rust integration test scans source literals for forbidden CJK text | `tests/cjk_check.rs` |
| Performance/soak utilities | Memory monitors, performance tracking, ignored stress tests, and a separate performance workflow | `tests/common/memory.rs`, `tests/common/performance.rs`, `tests/dense_memory_tests.rs`, `.github/workflows/performance-regression.yml` |

There is no browser/UI E2E suite and no async test runtime in the current manifests or test sources.

## Test Framework

### Rust

Run from the repository root:

```bash
cargo test                         # Root unit + auto-discovered integration tests; CI command
cargo test --release               # Release-mode CI suite
cargo test --lib                   # Inline library unit tests only
cargo test --test mod              # Shared tests wired by tests/mod.rs
cargo test --test profile_cli      # One integration target
cargo test profile_negative_binomial_normalizes  # Substring filter across targets
cargo test --test smudgeplot_hermes_acceptance -- --ignored recursive_pair_search_matches_independent_brute_force
# Watch mode: not configured
# Rust coverage runner/threshold: not configured
```

`Cargo.toml` has no explicit `[[test]]` list, so Cargo auto-discovers each top-level `tests/*.rs` file. `cargo test --all-targets` also attempts configured benchmarks; ordinary verification should use the CI commands above rather than assuming benchmark targets are tests.

### Python binding

Run from `pyo3/` in a virtual environment with the development dependencies installed. Build a current extension before testing so the suite cannot silently exercise a stale installed module:

```bash
cd pyo3
maturin develop --release
pytest tests/
pytest tests/test_database_merge.py
pytest tests/test_counter.py::TestPyCounterBasicCreation::test_create_counter_default_params
pytest tests/ -m "not slow"
# Watch mode: not configured
# Coverage is added automatically by pyproject.toml addopts
```

The build/test configuration is in `pyo3/Cargo.toml` and `pyo3/pyproject.toml`. `maturin develop` requires an active virtual environment. A module-level pytest skip caused by a missing extension or missing fixture is not a passing behavioral test.

Do not use the historical shell wrappers as the default runner: `scripts/test_current.sh`, `scripts/test_all_envs.sh`, and `scripts/test_pyo3_version.sh` contain hard-coded local conda/macOS paths, and the latter imports `rustkmer_pyo3` while the current suite imports `pyrustkmer`.

### Intentional fixture regeneration

These tests write committed fixtures and are `#[ignore]`d during normal runs:

```bash
cargo test --test golden_generate -- --ignored generate_golden_fixtures
cargo test --test parallel_count_tests -- --ignored capture_parallel_count_baseline
```

Review every resulting fixture/manifest diff after regeneration. Do not run the entire ignored suite as a regeneration shortcut; unrelated ignored stress tests are present in `tests/dense_merge_integration_tests.rs`, `tests/merge_route_parity_tests.rs`, and `tests/smudgeplot_hermes_acceptance.rs`.

## Test File Organization

### Active Cargo discovery

- `Cargo.toml` uses standard automatic test discovery. New top-level files such as `tests/profile_cli.rs` and `tests/smudgeplot_pairs.rs` are real Cargo targets even though they are currently untracked.
- `tests/mod.rs` is itself an integration target named `mod`. It includes `common`, `contract`, `integration`, `property`, and `unit` modules, but most of those nested module files contain only placeholders.
- `tests/common/mod.rs` provides shared factories and utilities. Top-level tests that need them declare `mod common;`, for example `tests/golden_tests.rs` and `tests/merge_routing_tests.rs`.
- Inline unit tests live under `src/**` and run through the library target, separate from integration targets.

### Nested files that are not independently discovered

Cargo does not recursively turn arbitrary nested files into test targets. In the current tree:

- `tests/integration/mod.rs` does not declare `queryx_integration` or `stats_integration`, so those two files are dormant.
- `tests/unit/mod.rs` does not declare `database` or `stats`, so those files are dormant.
- `tests/property/mod.rs` does not declare `stats_properties`, so that file is dormant.
- `tests/contract/` has no active root-module wiring; its files are not integration targets.
- `tests/consistency_tests.rs` explicitly declares only its `generators` and `utils` submodules.

Put a new integration test directly at `tests/<descriptive_name>.rs`. If a nested test is intentional, wire it from an active target with `mod` and verify that Cargo lists/runs it; merely adding the file is insufficient.

### Python discovery

`pyo3/pyproject.toml` sets `testpaths = ["tests"]` and `python_files = ["test_*.py"]`. The active suite is under `pyo3/tests/`, with shared fixtures in `pyo3/tests/conftest.py` and reusable helpers in `pyo3/tests/utils.py`.

`tests/performance/test_fuzzy_query_performance.py` is outside that test path and imports `rustkmer`, not `pyrustkmer`; it is a historical/standalone script, not part of the configured binding suite. `pyo3/examples/python/test_pyo3_api.py` is likewise outside `testpaths`.

## Naming Conventions

| Test kind | Pattern | Example |
|---|---|---|
| Rust unit/integration | Behavior-oriented `snake_case`; optional older `test_` prefix | `profile_lm_recovers_simple_nonlinear_parameters` in `tests/profile_fit.rs` |
| Rust CLI | User-visible behavior plus expected outcome | `existing_output_is_preserved_and_no_temporary_report_is_published` in `tests/fastq_stats_cli.rs` |
| Golden/property | Contract or invariant being protected | `golden_manifest_is_well_formed` in `tests/golden_tests.rs`; `slot_layout_is_pinned_for_both_widths` in `tests/dense_memory_tests.rs` |
| Python | `Test<Class><Behavior>` classes with `test_*` methods | `TestPyCounterBasicCreation` in `pyo3/tests/test_counter.py` |
| Fixture | Lowercase domain/format names, with oracle/generator purpose explicit | `tests/fixtures/profile/genomescope_oracle.json`, `tests/fixtures/smudgeplot/current_workflow_oracle.py` |

Use one primary behavior per `#[test]`. Matrix-style loops are appropriate for the same contract across several inputs, as in `tests/profile_histogram.rs` and `tests/smudgeplot_smu.rs`; split independent failure modes when one failure would otherwise hide the rest.

## Test Structure

### Rust library test

Both infallible and fallible test bodies are established:

```rust
#[test]
fn profile_histogram_rejects_malformed_rows() {
    let error = Histogram::parse("bad input").unwrap_err();
    assert!(matches!(error, ProfileError::MalformedRow { .. }));
}
```

For multi-step filesystem workflows, return `anyhow::Result<()>` (or `Result<(), Box<dyn Error>>` in older tests) and use `?`, as in `tests/round_trip_tests.rs` and `tests/merge_routing_tests.rs`. Use `assert_eq!` for exact discrete results and `assert!(matches!(...))` for structured errors.

For floating point, use a local `close` helper with explicit absolute/relative tolerance; examples are `tests/profile_fit.rs`, `tests/profile_combinatorics.rs`, and `tests/smudgeplot_pairs.rs`. Exact repeated-result equality is appropriate when determinism itself is the contract (`tests/profile_fit.rs` and `tests/smudgeplot_pairs.rs`).

### Rust CLI subprocess test

The active pattern uses only the standard process API plus `tempfile`:

1. Create `tempfile::tempdir()` and all input files inside it.
2. Resolve fixtures with `env!("CARGO_MANIFEST_DIR")` when reading committed data.
3. Invoke `env!("CARGO_BIN_EXE_rustkmer")` with `.args([...]).output()`.
4. Assert exit status and meaningful stderr/stdout.
5. Parse JSON with `serde_json` or inspect exact text/binary output.
6. For failure paths, assert that no report was published or that a pre-existing output remains unchanged.

See `tests/profile_cli.rs`, `tests/smudgeplot_cli.rs`, and `tests/lineage_audit_cli.rs`. Prefer this pattern over the dormant `tests/integration/stats_integration.rs`, which assumes a fixed `./target/debug/rustkmer` path. `assert_cmd` is not a dependency.

### Python test

Use plain pytest functions/classes, `tmp_path`, context managers, and `pytest.raises(..., match=...)`; see `pyo3/tests/test_counter.py`. Use `pytest.importorskip` only for genuinely optional compression/runtime modules. Avoid assertions such as `counter.canonical == False` in new Python tests; use direct truth-value assertions where appropriate, while retaining exact API behavior checks.

## Fixtures and Factories

| Mechanism | Use | Evidence |
|---|---|---|
| `tempfile::tempdir()` | Default Rust isolation for generated FASTQ/FASTA, JSON, `.rkdb`, `.smu`, and reports | `tests/fastq_stats_cli.rs`, `tests/profile_cli.rs`, `tests/smudgeplot_cli.rs` |
| `tests/common/mod.rs` | `create_test_database`, `create_test_fasta`, `create_test_fastq`, counting helpers | Reused by `tests/golden_tests.rs`, `tests/round_trip_tests.rs`, and `tests/merge_routing_tests.rs` |
| `tests/common/temp_files.rs` | Higher-level `TempFileManager` and convenience file factories | `tests/common/temp_files.rs`, `tests/mod.rs` |
| `tests/common/memory.rs`, `tests/common/performance.rs` | Memory snapshots, constraints, and performance records | `tests/dense_memory_tests.rs`, `tests/mod.rs` |
| Golden binary corpus | Twelve canonical/noncanonical, sorted/unsorted `.rkdb` files plus SHA-256 manifest | `tests/fixtures/golden_manifest.sha256`, `tests/golden_tests.rs`, `tests/golden_generate.rs` |
| Legacy/binary baselines | Compatibility and parallel-count byte layout | `tests/fixtures/legacy_v2_offset42.rkdb`, `tests/fixtures/parallel_count/`, `tests/parallel_count_tests.rs` |
| Profile real-data/oracle fixtures | Arabidopsis histogram and independently generated GenomeScope oracle | `tests/fixtures/profile/ara_F1_21.hist`, `tests/fixtures/profile/genomescope_oracle.json`, `tests/fixtures/profile/generate_oracle.py` |
| Smudgeplot real-data/oracle fixtures | Three-column pair list, normalized `.smu`, and reference implementation | `tests/fixtures/smudgeplot/fmlo.pairs`, `tests/fixtures/smudgeplot/fmlo.smu`, `tests/fixtures/smudgeplot/current_workflow_oracle.py` |
| pytest `tmp_path` | Per-test Python temporary files, including gzip/bz2/xz inputs | `pyo3/tests/test_counter.py`, `pyo3/tests/test_database_merge.py` |

For committed text fixtures, `include_str!("fixtures/...")` is used by `tests/profile_analysis.rs` and `tests/smudgeplot_hermes_acceptance.rs`; for runtime paths, use `Path::new(env!("CARGO_MANIFEST_DIR")).join(...)` as in `tests/profile_cli.rs`. This avoids depending on the caller's current directory.

The fixture paths in `pyo3/tests/conftest.py` point to `python/tests/test_data/`, which is absent in the current tree. Its `pytest.fixture` wrappers skip dependent tests when those paths are missing. New Python tests should generate self-contained inputs under `tmp_path` unless a real committed fixture is deliberately added and its path corrected.

## Mocking

No Rust mocking framework, `mockall`, `assert_cmd`, or `serial_test` dependency is configured in `Cargo.toml` or `pyo3/Cargo.toml`. The active tests use real parsers, real temporary filesystem objects, real Rayon pools, and real CLI processes.

Python tests also avoid `unittest.mock`. The observed monkeypatch use is environment setup for environment-variable precedence in `pyo3/tests/test_database_merge.py`; restore/patch environment only through pytest's fixture, not ad hoc process-global edits.

Do not introduce mocks for local file formats or the CLI. Reserve a test-only seam for a genuinely external/nondeterministic dependency; none is required by the current profile/smudgeplot/lineage workflows.

## Async Testing

Not applicable. No `async fn` tests, `tokio::test`, `async_std::test`, or pytest-asyncio usage is present in the current source/test tree. Concurrency tests use scoped threads and Rayon instead; see `tests/parallel_count_tests.rs` and `src/cli/commands/count.rs`.

## Coverage

- **Rust:** no coverage command, configuration file, threshold, or CI report is configured in `Cargo.toml` or `.github/workflows/`.
- **Python:** `pyo3/pyproject.toml` adds `--cov=pyrustkmer`, `--cov-report=term-missing`, HTML and XML reports, and `--cov-fail-under=80` to every configured pytest run. This measures the importable Python package, not Rust source-line coverage.
- **CI reality:** `.github/workflows/ci.yml` builds and lints the PyO3 crate and builds a wheel but does not invoke pytest. Therefore the 80% Python threshold is a local/configuration gate, not a current GitHub Actions gate. `.github/workflows/performance-regression.yml` installs pytest but does not run it.

When diagnosing a Python failure, retain the coverage setting long enough to see whether import/collection failed; do not report skipped binding tests or a missing module as coverage-backed verification.

## Common Patterns

### Exact numerical and differential checks

- Test known values at boundaries and limits (`tests/profile_distribution.rs`, `tests/profile_combinatorics.rs`).
- Compare against an independent brute-force implementation (`tests/profile_hermes_acceptance.rs`, `tests/smudgeplot_hermes_acceptance.rs`).
- Use seeded deterministic generators when randomized coverage is needed without adding a framework (`tests/smudgeplot_pairs.rs`).
- Use `proptest` for invariant-heavy legacy encoding/counting behavior (`tests/dense_proptest_tests.rs`).

### Error and publication contracts

For malformed CLI input, assert failure, a diagnostic containing the relevant contract, and output absence/preservation. Strong examples are `tests/fastq_stats_cli.rs`, `tests/lineage_audit_cli.rs`, and `tests/smudgeplot_cli.rs`. Library tests should additionally match the error enum where one exists (`tests/profile_histogram.rs`, `tests/smudgeplot_smu.rs`).

### Temporary-file and concurrency isolation

Use a fresh RAII temp directory per test and explicit local thread pools. Do not copy `tests/consistency_tests.rs`'s fixed repository-root `.rkdb` paths into new tests; those names can collide and leave artifacts. `tests/parallel_count_tests.rs` also demonstrates why tests must not mutate `RAYON_NUM_THREADS` or the global Rayon pool: the process-wide environment/pool is shared across the parallel test runner.

### Markers and ignored tests

Python `slow` and `performance` markers are declared in `pyo3/pyproject.toml`. Rust stress, memory-threshold, and fixture-generation tests use `#[ignore = "reason"]`; run them by explicit target/name with `--ignored`, and state the resource or regeneration reason when adding one.

### Performance workflow caveat

`Cargo.toml` configures Criterion and a `fuzzy_benchmark` bench, but the actual `cargo bench` step in `.github/workflows/performance-regression.yml` is commented out. That workflow currently performs functional CLI correctness checks and heuristic timing/throughput reporting; it is not a passing Criterion regression suite.

---

*Testing analysis: 2026-12-20*
