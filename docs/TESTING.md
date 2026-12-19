---
title: Testing
---
<!-- generated-by: gsd-doc-writer -->

# Testing

This page describes how tests are organized and run in RustKmer, which frameworks and helpers are in use, how to add new tests, the coverage requirements, and how tests run in CI. The repository has two test suites: the Rust suite (library and CLI) driven by Cargo, and the Python suite for the optional PyO3 bindings under `pyo3/` driven by pytest.

## Test framework and setup

**Rust.** Tests use the built-in `#[test]` harness and run with `cargo test`. No external test runner is required. Relevant entries in the root `Cargo.toml` `[dev-dependencies]` are:

| Crate | Version | Role |
| --- | --- | --- |
| `proptest` | `1.5` | Property-based tests (`proptest!` blocks, e.g. `tests/dense_proptest_tests.rs`). |
| `criterion` | `0.5` (`html_reports`) | Benchmarking; configured but no `[[bench]]` target is enabled. |
| `syn` | `2.0` | Source parsing for the CJK string-literal lint in `tests/cjk_check.rs`. |
| `proc-macro2` | `1.0` | Support for the source-lint test. |
| `rand` / `rand_chacha` | `0.8` / `0.3` | Synthetic binary data in temp-file helpers. |

`tempfile` (`3.12`) is a regular production dependency declared under `[dependencies]` in the root `Cargo.toml`, inherited by tests for temporary files and directories. `sha2` (`0.10`) is a regular dependency reused by the golden tests to verify sha256 hashes of committed `.rkdb` fixtures. Assertions use the standard `assert!` / `assert_eq!` macros (with a descriptive trailing message), `prop_assert!` / `prop_assert_eq!` inside `proptest!` blocks, and `anyhow::Result<()>` in test bodies that need `?` propagation. There is no mocking framework — tests exercise real implementations, real files, and committed fixtures.

**Python (PyO3 bindings).** Tests use `pytest` with `pytest-cov` for coverage, configured in `pyo3/pyproject.toml` under `[tool.pytest.ini_options]`. `pytest-benchmark` is available through the `dev` extra. The bindings require **Python >= 3.11** and **maturin >= 1.0, < 2.0**; the extension must be built before pytest can import it.

**Prerequisites:** Rust 1.80+ stable with Cargo (via [rustup](https://rustup.rs)) for the Rust suite; for the Python suite, Python >= 3.11 and maturin in an active virtual environment.

## Running tests

All commands run from the repository root unless noted otherwise.

**Rust suite:**

```bash
cargo test                                  # all Rust tests (the CI gate)
cargo test --test golden_tests              # a single integration target
cargo test legacy_offset42                  # filter tests by name substring
cargo test -- --ignored                     # run ignored tests (one-shot generators)
```

Two `#[ignore]`d tests are one-shot fixture/baseline generators — `cargo test --test golden_generate -- --ignored` and `cargo test --test parallel_count_tests -- --ignored capture_parallel_count_baseline`. They write committed artifacts and should only be run when intentionally re-baselining; their output is treated as ground truth.

Style checks that accompany the test gate locally:

```bash
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
```

**Python bindings suite:**

```bash
cd pyo3
python3 -m pip install 'maturin>=1.0,<2.0' pytest pytest-cov
maturin develop --release                   # build the extension first
pytest tests/ -v                            # full suite; coverage config applies
pytest tests/test_counter.py -v             # a single file
pytest tests/ -v -m "not slow"              # deselect slow-marked tests
```

Run pytest from the `pyo3/` directory so that `pyproject.toml` is picked up as the rootdir and its coverage settings apply. Legacy pytest configs exist at `tests/converted/pytest.ini` and `tests/007-api-compatibility/pytest.ini`, but those directories contain no test files.

## Writing new tests

**Where tests live.** There are three tiers:

1. **In-source unit tests** — a `#[cfg(test)] mod tests { use super::*; ... }` block at the bottom of the module under test. Use these for pure functions, validation, encoding/canonical round-trips, and per-module error paths.
2. **Top-level integration targets** — every `.rs` file directly under `tests/` is compiled as its own Cargo test crate. Use these for cross-module behavior, real file I/O, format round-trips, and CLI handling.
3. **Nested suites** — files under `tests/unit/`, `tests/integration/`, `tests/property/`, `tests/consistency/`, and `tests/contract/` compile only when a parent `mod.rs` declares them.

**Wiring rule.** Cargo auto-discovers only `.rs` files directly under `tests/`. A file in a subdirectory that no parent declares is never compiled and never runs. When adding tests under `tests/<suite>/`, declare the module in `tests/<suite>/mod.rs`.

**Naming.** Rust tests use `test_<subject>_<condition>` (for example `test_streaming_stats_processor_empty`); regression tests tied to a documented decision use outcome names (for example `golden_k32_canon_sorted_matches_manifest`). Python tests use `test_<behavior>` inside `Test<Class>` classes.

**Conventions.** Keep one assertion theme per test so failures localize; put each matrix cell in its own `#[test]`. Give assertions a message explaining the contract. Integration test bodies use `anyhow::Result<()>` with `?` and a terminal `Ok(())`:

```rust
#[test]
fn legacy_offset42_loads_post_refactor() -> anyhow::Result<()> {
    let db = RKDatabase::from_file_path(std::path::Path::new(LEGACY_PATH))?;
    let kmers = db.all_kmers()?;
    assert!(!kmers.is_empty(), "legacy fixture must contain nonzero k-mers");
    Ok(())
}
```

Property tests use `proptest!` with `prop_assert_eq!` (the active example is `tests/dense_proptest_tests.rs`, which sets its own case count with `#![proptest_config(ProptestConfig::with_cases(...))]`). One-shot generators are marked `#[ignore = "..."]` with run instructions in the doc comment.

**Shared helpers and fixtures.** Import the database factories in `tests/common/mod.rs` with `mod common; use common::*;`. Use the RAII temp-file helpers in `tests/common/temp_files.rs` (`TempFileManager`, `temp_file!`, `temp_fasta!`) for on-disk round-trips. Committed golden data lives in `tests/fixtures/` (the 12 `.rkdb` files plus `golden_manifest.sha256`, the legacy `legacy_v2_offset42.rkdb`, and the `parallel_count_baseline/` JSON files). CLI-level tests that call `Command::new("./target/debug/rustkmer")` require a prior `cargo build`.

**Python tests.** Class-based pytest suites live in `pyo3/tests/`. Fixtures in `pyo3/tests/conftest.py` skip rather than mock when prerequisites (the built module or test databases) are missing; shared helpers are in `pyo3/tests/utils.py`. Expected errors are asserted with `pytest.raises(..., match=...)`.

## Coverage requirements

| Suite | Tool | Threshold |
| --- | --- | --- |
| Rust | None configured | No coverage threshold configured |
| Python (`pyrustkmer`) | `pytest-cov` | 80% |

**Rust.** No coverage threshold is configured or enforced; CI runs `cargo test` only. There is no `cargo-llvm-cov` or `cargo-tarpaulin` configuration in the repository.

**Python.** `pyo3/pyproject.toml` sets `--cov-fail-under=80` for `pyrustkmer`, with `term-missing`, `html`, and `xml` reports. The threshold applies when pytest resolves its rootdir to `pyo3/`, so run it from that directory. To view coverage locally:

```bash
cd pyo3 && pytest tests/ --cov=pyrustkmer --cov-report=term-missing
```

## CI integration

The primary merge gate is the `CI` workflow in `.github/workflows/ci.yml`. It triggers on pull requests and direct pushes to `dev` and `main`; every gate step must pass (no `continue-on-error` and no `|| true`). Test jobs run on both `ubuntu-latest` and `macos-latest`:

| Job | Command | Purpose |
| --- | --- | --- |
| `fmt` | `cargo fmt --all --check` | Formatting gate. |
| `clippy (root)` | `cargo clippy --all-targets -- -D warnings` | Lint gate. |
| `test (root)` | `cargo test` | Full Rust test suite. |
| `pyo3 clippy + wheel` | `cargo clippy --all-targets -- -D warnings` and `maturin build` in `pyo3/` | Binding lint and wheel build (Python 3.11); this job does **not** run pytest. |

Note that the Python test suite is not executed by CI — run `pytest` locally from `pyo3/` before submitting binding changes.

A separate `.github/workflows/performance-regression.yml` workflow runs on pushes to `main`, `develop`, and a named branch, on pull requests, and on a daily schedule. It contains Criterion benchmark and memory-profiling jobs, but the benchmark steps are guarded: the `python_cli_comparison` bench target is commented out in `Cargo.toml`, so those jobs skip with a warning. It is not a merge gate for the test suite.
