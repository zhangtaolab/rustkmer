---
last_mapped_commit: 7703aabaf15fbd85fdb013af583fd5c8f3743ec5
last_mapped_at: 2026-12-30
---
# Testing Patterns

**Analysis Date:** 2026-12-30

> **Source-of-truth rule:** Test inventories below were measured directly from `Cargo.toml`, `pyo3/Cargo.toml`, `cargo metadata --no-deps`, source `#[test]` attributes, Python ASTs, and `.github/workflows/*.yml` on HEAD. **No builds or tests were executed to produce these counts.** Older docs are stale: `docs/guides/testing.md` claims 29 integration targets, 11 pytest files / 204 methods, `pytest-cov` 80% in `pyo3-pytest`, and `proptest` 1.5; `CONTRIBUTING.md` claims Rust 1.82 and `pytest-cov` in CI. Current reality is 86 auto-discovered Cargo test targets, 14 pytest files, `proptest` 1.12, LLVM source coverage for `pyo3/src` >= 80%, and a hard zero-skip JUnit gate.

## Test Framework

**Runner:**
- **Rust core & integration tests:** Cargo's built-in test harness (`libtest`), `edition = "2021"`, `rust-version = "1.87"` (`Cargo.toml`).
  - `#[test]` attributes in code on disk: `391` inside `src/**/*.rs` (unit tests in inline `#[cfg(test)]` modules, plus binary tests in `src/main.rs` `mod tests`); `1` inside `pyo3/src/lib.rs` (`panic_unwind_tests`); `467` directly in top-level `tests/*.rs` files plus `64` in nested `tests/**/*.rs` files (of which only `20` are reachable by `mod` declarations — see wiring caveats below).
  - `cargo metadata --no-deps` reports **86 test targets**, one for each of the 86 `.rs` files directly under `tests/` — including target `mod` from `tests/mod.rs`. Cargo's default test harness is used (no custom `harness = false` test targets).
- **Property-based testing:** `proptest = "1.12"` in `[dev-dependencies]` (`Cargo.toml`). Three top-level integration binaries invoke `proptest!`: `tests/dense_proptest_tests.rs`, `tests/count_engine_tests.rs`, and `tests/output_differential_matrix_tests.rs`. (`tests/property/stats_properties.rs` also contains `proptest!`, but is unreachable — see nested-test caveat.) No `proptest!` blocks run inside `src/`.
- **PyO3 Rust unit tests:** Same crate-root `cdylib` compiled as `rlib` for tests via `cd pyo3 && cargo test --locked --lib` (CI job `pyo3-build`). Its key unit test verifies Rust panics unwind into Python `PanicException` without aborting the interpreter (`pyo3/src/lib.rs:60-101`).
- **PyO3 Python binding tests:** `pytest` (`pytest>=7.0` installed by CI, `numpy` installed for runtime needs). Configured in `pyo3/pyproject.toml` `[tool.pytest.ini_options]`:
  - `testpaths = ["tests"]`, `python_files = ["test_*.py"]`, `python_classes = ["Test*"]`, `python_functions = ["test_*"]`.
  - `addopts = ["-v"]` — verbosity only. Coverage flags are deliberately absent (`pytest-cov` only traces Python bytecode, not Rust lines).
  - Markers declared: `slow`, `performance`, `integration` — currently **unused** in `pyo3/tests/` (0 `pytest.mark.slow/performance/integration` usages; 28 `pytest.mark.parametrize` decorators are used).
  - `filterwarnings` ignores `DeprecationWarning` and `PendingDeprecationWarning`.
  - Python requirement in `pyo3/pyproject.toml` is `requires-python = ">=3.10"`, runtime dep `numpy>=1.21`; CI pins `python-version: '3.11'`.
  - Current suite: **14 `test_*.py` files** (`pyo3/tests/test_core.py`, `test_counter.py`, `test_counter_concurrency.py`, `test_counter_simple.py`, `test_database_merge.py`, `test_export.py`, `test_import.py`, `test_p17_contract.py`, `test_public_api.py`, `test_pyo3_simple.py`, `test_save_database_byte_identity.py`, `test_v3_algebra_gil.py`, `test_v3_database_reader.py`, `test_version.py`), containing **234** AST-counted `test_*` function/method definitions and **47** `Test*` classes. There are **zero** `pytest.skip(...)` calls, `skipif` markers, or `importorskip` calls anywhere in `pyo3/tests/` — the suite is designed to run with zero skips.
- **Python stdlib `unittest` gate suites (no pytest required):**
  - `scripts/audit_gate/tests/` — 1 module (`test_run_gate.py`), 16 `test_` methods; CI runs `python3 -m unittest discover -s scripts/audit_gate/tests -v`.
  - `scripts/ci/tests/` — 7 `test_*.py` modules, 38 `test_` methods (zero-C metadata evaluation, mutation anchors, version/metadata checks, release/conda packaging helpers); CI runs `python3 -m unittest discover -s scripts/ci/tests -v`.
  - `scripts/bench/tests/` — 36 `test_*.py` modules, ~884 `test_` methods using stdlib `unittest` only ("no pytest, no conftest"); CI runs `python3 -m unittest discover -s scripts/bench/tests -t .` (the `-t .` keeps repo root importable for `scripts.bench.*`).
  - `tests/test_v3_contract.py` — pure stdlib `unittest` script run directly by `scripts/audit_gate/run_gate.py` with custom flags `--binary`, `--debug-binary`, `--report-json` (its `parse_args` strips its own flags from `sys.argv` before `unittest` sees them). Gate requires `rc == 0`, `ok == true`, `skipped == 0`, and `tests_run >= 6` (`scripts/audit_gate/run_gate.py:626-633`).
  - Script-style integration tests invoked directly by path (not `unittest discover`): `scripts/ci/test_alias_upgrade.py` (4-scenario wheel upgrade matrix in CI job `pyo3-alias-wheel`) and `scripts/ci/test_conda_channel_install.py`.

**Assertion Library:**
- Rust: built-in `assert!`, `assert_eq!`, `assert_ne!`, `matches!`, `.expect("context")`, `Result::expect_err`, and `anyhow::ensure!` in tests returning `anyhow::Result<()>` (`tests/rkdb_v2_byte_identity_tests.rs` uses `anyhow::{anyhow, bail, Context, Result}`). Always attach a diagnostic message explaining which contract or oracle cell failed (`"golden sha256 mismatch for {}: committed bytes drifted from baseline"` in `tests/golden_sha256_tests.rs`).
- Python (`pytest`): plain `assert` (including tuple equality and chained comparisons), `assert not [...]` surface checks, and `pytest.raises(ValueError)` / `pytest.raises(TypeError)` context managers (`pyo3/tests/test_p17_contract.py`).
- Python (`unittest`): `self.assertEqual`, `self.assertNotEqual`, `self.assertIn`, and `self.assertRaises(RuntimeError)` (`scripts/ci/tests/test_pyo3_mutation_gate.py`).

**Dependencies actually present (verify before writing tests):**

| Dependency | Kind in `Cargo.toml` | Version / features | Notes for tests |
|---|---|---|---|
| `tempfile` | **normal `[dependencies]`** | `3.12` | Promoted from dev-deps for production `src/database/temp_lifecycle.rs`; tests inherit it. Use `tempfile::tempdir()` / `TempDir` freely. |
| `sha2` | normal `[dependencies]` | `0.10` | Used by golden hash and byte-identity tests (`sha2::{Digest, Sha256}`). |
| `proptest` | dev-dependency | `1.12` | Property strategies and `proptest!`. |
| `syn` | dev-dependency | `2.0`, features `full`, `extra-traits`, `visit`, `parsing` | Source-tree AST introspection (`tests/cjk_check.rs`). |
| `proc-macro2` | dev-dependency | `1.0` | Macro token-tree literal traversal in `tests/cjk_check.rs`. |
| `rand` | dev-dependency | `0.10` | Declared dev-dep, but deterministic byte-fixture generators mostly use custom fixed-seed PRNGs (LCG, `SplitMix64`). |

**Not present — do not import or propose without deliberately changing `Cargo.toml`:** `assert_cmd`, `predicates`, `mockall`, `mockito`, `wiremock`, `criterion` (the `[[bench]]` block is commented out and no `criterion` package is in `Cargo.lock`), `tokio`, or any async test runtime. CLI subprocess tests use `std::process::Command` with `env!("CARGO_BIN_EXE_rustkmer")` (or `env!("CARGO_BIN_EXE_rustkmer")` path helpers).

**Run Commands:**
```bash
# CI canonical gates (exact commands from .github/workflows/ci.yml)
cargo fmt --all --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked

cd pyo3
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --lib

# Maintainer local milestone precheck alignment (AGENTS.md manual section; CI workflow itself uses stable)
cargo +1.101.0 test --offline --locked --no-fail-fast   # --no-fail-fast belongs BEFORE '--' (or omit '--')
cargo +1.101.0 clippy --offline --locked --target aarch64-unknown-linux-gnu --all-targets -- -D warnings
cargo +1.101.0 clippy --offline --locked --target x86_64-unknown-linux-gnu --all-targets -- -D warnings
cargo +1.101.0 clippy --offline --locked --target x86_64-pc-windows-msvc --all-targets -- -D warnings
cargo +1.101.0 clippy --offline --locked --target x86_64-apple-darwin --all-targets -- -D warnings
(cd pyo3 && cargo +1.101.0 clippy --offline --locked --all-targets -- -D warnings)
python3 scripts/ci/check_zero_c.py

# Targeted Rust runs (do not run full suite just to debug one binary)
cargo +1.101.0 test --offline --locked --test <target_name>             # e.g. exit_codes_and_atomic_output_tests
cargo +1.101.0 test --offline --locked --test <target_name> <fn_filter> # filter by test function name
cargo +1.101.0 test --offline --locked --lib <module_or_fn_filter>      # unit tests only

# PyO3 pytest — match CI's clean wheel + clean venv route (build release CLI first if tests invoke it)
cargo build --release --locked --bin rustkmer
python3 -m venv /tmp/rk-pyo3-venv
source /tmp/rk-pyo3-venv/bin/activate   # Windows: .venv-pytest/Scripts/activate
python -m pip install 'maturin>=1.0,<2.0' 'pytest>=7.0' numpy
rm -rf pyo3/target/wheels
(cd pyo3 && maturin build --release)
python -m pip install --no-index --no-deps --force-reinstall pyo3/target/wheels/rustkmer-*.whl
python -c "import pathlib, sys, pyrustkmer; assert pathlib.Path(sys.prefix).resolve() in pathlib.Path(pyrustkmer.__file__).resolve().parents"
(cd pyo3 && python -m pytest tests/ --junitxml=pytest_junit.xml)
```

## Test File Organization

**Location:**
- **Rust unit tests** live in `#[cfg(test)] mod tests` (or `mod unit_tests`, e.g. `src/count/external_memory.rs:3435`) at the bottom of the module file under `src/`. They can call private functions directly — extract a pure helper (`resolve_thread_count_from` in `src/cli/commands/count.rs`, `classify_error` in `src/main.rs`) so unit tests never need to mutate process env vars or spawn threads just to test logic. `src/main.rs` unit tests test `classify_error` directly on `anyhow::Error` values.
- **Rust integration tests** go in top-level `tests/<feature>_tests.rs` files. Each such file compiles as a **separate crate** linked against `rustkmer` (`use rustkmer::...`), so private crate internals are intentionally inaccessible — integration tests observe public library APIs or the real `CARGO_BIN_EXE_rustkmer` binary.
- **Shared test helper modules** live in `tests/common/` (`factories.rs`, `memory.rs`, `performance.rs`, `temp_files.rs`) and `tests/consistency/` (`generators.rs`, `utils.rs`). Never add a new top-level `.rs` helper file to `tests/` thinking it won't become a test target — it **will** be auto-discovered as its own test binary. Put shared helpers in a subdirectory and include them via `mod`.
- **PyO3 Python binding tests** go in `pyo3/tests/test_<feature>.py` and run from `pyo3/` (so `testpaths = ["tests"]` resolves). Do not put new binding tests in the legacy `tests/007-api-compatibility/`, `tests/converted/`, or `tests/performance/` trees — CI runs none of them, and `tests/performance/test_fuzzy_query_performance.py` imports a nonexistent root `rustkmer` Python package.
- **Gate/checker unit tests** live next to their script domain in `scripts/ci/tests/test_<checker>.py`, `scripts/audit_gate/tests/test_<checker>.py`, or `scripts/bench/tests/test_<module>.py` using stdlib `unittest`. When you add a `scripts/ci/tests/test_*.py` file, `unittest discover -s scripts/ci/tests` picks it up automatically in `audit-gate` (and `scripts/audit_gate/tests` likewise). Tests directly in `scripts/ci/*.py` are NOT picked up by that discover command — put unittest modules inside `scripts/ci/tests/`.

**Naming:**
- Rust integration binaries: prefer `*_tests.rs` (65/86 top-level files); existing descriptive exceptions (`fastq_stats_cli.rs`, `cjk_check.rs`, `golden_generate.rs`) are established and must keep their `--test <stem>` names if referenced in docs/scripts.
- Rust unit/integration functions: descriptive `snake_case` stating condition and expected result (`count_produces_exact_database_atomically_without_temp_residue`, `pool_size_matches_requested_threads`).
- Python files/classes/functions: `test_*.py`, `Test*`, `test_*` (enforced by `pyo3/pyproject.toml` and `unittest` discovery conventions).

**Structure and reachability caveats:**
```text
Cargo.toml                     # auto-discovers tests/*.rs (86 targets); [dev-dependencies]: proptest, syn, proc-macro2, rand
src/<module>.rs                # inline #[cfg(test)] mod tests { ... } — 391 #[test] fns across src/
src/main.rs                    # inline unit tests for classify_error
tests/
├── mod.rs                     # auto-discovered target `mod`; declares common, integration, property, unit
├── common/                    # mod common; or #[path = "common/factories.rs"] mod common; (NOT auto-discovered targets)
├── consistency/               # linked only via tests/consistency_tests.rs (`mod consistency;`)
├── contract/                  # NOT linked by any target (no mod.rs, no includer) — do NOT add tests here
├── integration/               # mod.rs leaf pub mod lines are commented out; queryx_tests.rs, stats_integration.rs are uncompiled
├── unit/                      # mod.rs leaf mod lines commented out; stats_tests.rs and database/*.rs uncompiled
├── property/                  # mod.rs leaf mod lines commented out; stats_properties.rs uncompiled
├── fixtures/                  # read-only committed goldens, interop fixtures, compressed cases (never write test outputs here)
└── <name>_tests.rs            # separate Cargo test crate (86 top-level .rs files total, incl. mod.rs)
pyo3/
├── src/lib.rs                 # #[cfg(test)] mod panic_unwind_tests (run via `cargo test --locked --lib`)
└── tests/
    ├── conftest.py            # self-contained session fixtures generated by PyCounter in tmp_path_factory
    ├── utils.py               # helper functions for binding tests
    └── test_*.py              # 14 pytest modules (run from pyo3/)
scripts/
├── ci/tests/                  # stdlib unittest modules discovered by CI audit-gate
├── audit_gate/tests/          # stdlib unittest modules discovered by CI audit-gate
└── bench/tests/               # stdlib unittest modules discovered by Benchmark workflow (-s ... -t .)
tests/test_v3_contract.py      # stdlib unittest script run by scripts/audit_gate/run_gate.py (0-skip JSON check)
```

**Critical nested-test wiring facts (verified against `mod` declarations):**
- Cargo only compiles a `tests/` subdirectory file into a test binary if a compiled top-level binary reaches it through `mod` (or `#[path = "..."] mod`).
- `tests/mod.rs` declares `pub mod integration; pub mod property; pub mod unit;`, but the leaf module declarations inside `tests/integration/mod.rs`, `tests/property/mod.rs`, and `tests/unit/mod.rs` are all commented out (they name old files never committed). `tests/contract/` has neither a `mod.rs` nor any includer.
- Result: **9 nested `.rs` files are never compiled into any test target**, containing **44 dead `#[test]` functions**:
  - `tests/integration/queryx_tests.rs` (12 `#[test]`), `tests/integration/stats_integration.rs` (8), `tests/integration/common.rs` (0)
  - `tests/property/stats_properties.rs` (4)
  - `tests/unit/stats_tests.rs` (5), `tests/unit/database/canonical_handling_tests.rs` (9), `tests/unit/database/query_canonical_tests.rs` (3)
  - `tests/contract/basic_query_test.rs` (1), `tests/contract/query_consistency.rs` (2)
- Do **not** add tests to any of those files assuming `cargo test` will run them. Put new integration coverage in a top-level `tests/<feature>_tests.rs` file (auto-discovered), or explicitly wire a `pub mod` chain from a compiled target when deliberately extending `tests/consistency/` or `tests/common/`. Real CLI contract tests live in top-level targets such as `tests/p18_cli_contract_tests.rs`, `tests/exit_codes_and_atomic_output_tests.rs`, `tests/sequence_and_query_contract_tests.rs`, and `tests/migration_table_contract_tests.rs`.

## Test Structure

**Suite Organization:**

Top-level Rust CLI integration test pattern (modeled on `tests/exit_codes_and_atomic_output_tests.rs` and `tests/rkdb_v2_byte_identity_tests.rs`):
```rust
//! OUT-02 — short header citing requirement/contract ID, exact observation strategy,
//! and which invariants are proven vs not proven.

use std::fs;
use std::process::{Command, Output};

use rustkmer::database::format::RKDatabase;
use tempfile::TempDir;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rustkmer")
}

fn run_cli(args: &[&str]) -> Output {
    Command::new(bin())
        .args(args)
        .output()
        .expect("run rustkmer")
}

#[test]
fn merge_u32_overflow_returns_5_without_partial_output() {
    let dir = tempfile::tempdir().expect("tempdir");
    let out = dir.path().join("merged.rkdb");
    let output = run_cli(&["merge", "-i", "a.rkdb", "-o", out.to_str().unwrap()]);
    assert_eq!(
        output.status.code(),
        Some(5),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!out.exists(), "failed merge must not publish partial output");
}
```
- Use `anyhow::Result<()>` as test return type when writing multiple `?` / `anyhow::ensure!` steps (`tests/golden_sha256_tests.rs` returns `Result<()>` from helpers and tests). Use plain `#[test] fn ...()` with `.expect("...")` when asserting exit codes directly on `std::process::Output`.
- On Windows, append `.exe` when constructing explicit release binary paths in cross-platform code (`"rustkmer.exe" if cfg!(windows) else "rustkmer"` — `pyo3/tests/test_save_database_byte_identity.py` uses `sys.platform == "win32"`). `env!("CARGO_BIN_EXE_rustkmer")` handles `.exe` automatically for Cargo-run integration tests.

Unit test pattern inside `src/cli/commands/count.rs` (pure argument injection instead of env mutation):
```rust
#[test]
fn test_args_threads_wins() {
    assert_eq!(
        resolve_thread_count_from(Some(4), Some(8), Some(6), 12),
        4,
        "--threads must take precedence over env vars and num_cpus"
    );
}
```

Pytest module pattern (`pyo3/tests/test_p17_contract.py`):
```python
import pytest
import pyrustkmer

MODES = [
    pyrustkmer.LoadMode.Preload,
    pyrustkmer.LoadMode.MemoryMapped,
    pyrustkmer.LoadMode.Lazy,
]

@pytest.fixture(scope="module")
def known_db_path(tmp_path_factory):
    d = tmp_path_factory.mktemp("known_p17")
    # Build real fixture databases with PyCounter in tmp_path_factory — never external paths.
    ...

@pytest.mark.parametrize("mode", MODES)
def test_all_modes_unified_exact_batch_prefix_dump_and_stats(known_db_path, mode):
    db = pyrustkmer.PyDatabase(known_db_path, mode)
    assert db.query_exact("AACTG").count == 7
    with pytest.raises(ValueError):
        db.query_exact("AACNG")
```

**Patterns:**
- **Header and provenance comments:** New Rust integration test files open with `//!` naming the requirement/contract ID (`DENSE-02`, `OUT-02`, `PROF-02`, `FOUND-04`) and the exact observation strategy, plus what the test does *not* prove. `tests/golden_sha256_tests.rs:1-36` is the gold-standard example of documenting why a static fixture hash test alone is insufficient and adding a write-path differential.
- **Setup and teardown:** Use `tempfile::tempdir()` / `tempfile::TempDir` (RAII cleanup) in Rust and `tmp_path` / `tmp_path_factory` in pytest. Every test writes only into its own temp dir; concurrent test threads and parallel Cargo test binaries must never share fixed scratch filenames.
- **Teardown on Windows:** Close all files, memory maps (where applicable), and duplicated `File` handles before dropping temp dirs or renaming outputs; `tests/common/temp_files.rs` uses a `TempFileManager` with `Drop` cleanup and explicit handle discipline. `AtomicFileWriter` tests drop writer scopes before inspecting directory entries (`src/io/atomic.rs:205-215`).
- **Parallel safety (critical):**
  - `cargo test` runs tests within a binary on parallel threads and runs different test binaries concurrently (subject to Cargo's jobserver). Never call `std::env::set_var` / `remove_var` or `std::env::set_current_dir` in-process in parallel tests. Instead set `.env("RUSTKMER_DISABLE_BINNED_V3", "1")` or `.current_dir(dir.path())` on a `Command` child process, or test a pure helper taking explicit env parameters.
  - `rayon` global pool is once-per-process (first call wins). Do not test two global pool sizes in the same process — spawn independent CLI child processes (`tests/thread_pool_size_tests.rs`) or fresh Python interpreters (`pyo3/tests/test_save_database_byte_identity.py` `PYTHON_ARM_SCRIPT`).
  - Never write to `tests/fixtures/` or `test_data/` in tests. `tests/rkdb_v2_byte_identity_tests.rs` explicitly checks that every write path lands in `TempDir` and outside `tests/fixtures/`.
- **Timeouts and child reaping:** Use `recv_timeout(Duration::from_secs(N))` for engine/pipeline thread tests so hangs become assertion failures (`engine_drop_joins_workers` in `src/count/engine.rs:2238` uses a 10s watchdog and then joins the worker). Python gate scripts use `subprocess.run(..., timeout=...)` (mutation builds 600s, pytest 300s in `scripts/ci/pyo3_mutation_gate.py`) and reap children in `try/finally` (`tests/thread_pool_size_tests.rs` docstring notes `.planning/research/profiling/verify_threads.py` terminates and reaps the count child in `try/finally`).
- **Exactness and non-empty assertions:** Assert exact expected maps/counts/exit codes, never just `assert!(result.is_ok())` or non-empty vectors for functional correctness. Differential tests compare complete canonical maps (`HashMap<String, u32>` decoded to DNA strings, never comparing raw integer keys across `u64` vs `u128` encoders — rule D-04 in `tests/dense_proptest_tests.rs:13-15`). Benchmark harness scripts assert `distinct_kmers > 0` so silent zero-count runs fail.

## Mocking

**Framework:**
- Rust: none (`mockall`/`mockito`/`wiremock` are absent). Tests use real implementations and subprocesses.
- Python: stdlib `unittest.mock` for offline gate scripts (`scripts/ci/tests/test_zenodo_post_release.py` explicitly documents `"all HTTP mocked, zero network"` and uses `from unittest.mock import patch`; `scripts/ci/tests/test_release_helpers.py` also uses patching for release helper boundaries). PyO3 binding tests do not mock the extension — they construct real `PyCounter`/`PyDatabase` objects.

**Patterns:**
```python
# scripts/ci/tests/test_zenodo_post_release.py — mock external HTTP only, run real orchestration logic
from unittest.mock import patch
```
For pure policy checkers, prefer plain data inputs over monkeypatching: `scripts/ci/check_zero_c.py` exposes `evaluate_metadata(metadata: dict, label: str) -> list[str]`, and `scripts/ci/tests/test_check_zero_c.py` feeds synthetic `cargo metadata` dictionaries (fake `links` fields and synthetic `dep_kinds` build edges) directly into `evaluate_metadata` — no subprocess or mocking needed.

**What to Mock:**
- External HTTP APIs (Zenodo, GitHub release API) and network upload steps in `scripts/ci/` or `scripts/bench/` unit tests — CI gate unit tests must run offline and deterministically (`cargo test` and gate unittests must not depend on internet access).
- Pure input documents (metadata JSON/dicts, benchmark result JSON schemas) by constructing minimal fixtures in test code.

**What NOT to Mock:**
- Do not mock `DatabaseReader`/`RKDatabase`, file formats, compression codecs, k-mer encoders, rayon pools, or PyO3 methods in tests whose purpose is contract, byte-identity, or integration behavior. Use real `.rkdb` bytes written to a `TempDir` or committed fixtures.
- Do not mock the oracle with the same production helper you are testing. Write an independent brute-force oracle (`oracle_counts(seqs, k, canonical)` in `tests/test_v3_contract.py:74-85`, eager `BTreeMap` algebra evaluator in `tests/algebra_random_ast_tests.rs`, pure string-slicing k-mer maps in Python/Rust).
- Do not mock or skip external tool checks when the contract requires a real oracle — in `audit-gate` Jellyfish is installed and required (`find_jellyfish` raises `GateSetupError` if not found; `scripts/audit_gate/run_gate.py:450-461`).

## Fixtures and Factories

**Test Data:**
- **Shared Rust factories (`tests/common/`):**
  - `tests/common/mod.rs` sets `#![allow(dead_code)]` deliberately: each `tests/*.rs` binary compiles its own copy of the helper module and uses a different subset of helpers, so `dead_code` under `-D warnings` would fire per binary otherwise. It re-exports `pub use factories::*;` (`create_test_database`, `create_database_from_kmers`, `encode_test_kmer`, `databases_have_same_kmers`, plus self-tests).
  - Two inclusion patterns are idiomatic (`tests/common/mod.rs:8-15` docstring):
    ```rust
    mod common; // compiles all helpers + common self-tests into this test binary
    // OR, when you only want factories and no helper self-tests:
    #[path = "common/factories.rs"]
    mod common;
    ```
    Examples using the factory-only `#[path]` form: `tests/merge_routing_tests.rs` and `tests/merge_cleanup_tests.rs`.
  - Small helpers used by only one binary (or requiring binary-specific semantics like `sha256_hex` or `load_golden_manifest` in `tests/golden_sha256_tests.rs:95-125`) are intentionally duplicated inside the test binary rather than shared — `tests/golden_sha256_tests.rs` docstring explains each test binary is a separate crate. Prefer local small helpers over bloating `tests/common/`.
- **Python pytest fixtures (`pyo3/tests/conftest.py`):**
  - `pyo3_test_data_dir` (session-scoped, built in `tmp_path_factory.mktemp("pyo3_test_databases")`) and `pyo3_test_databases` (metadata dict) are generated **on demand** with real `pyrustkmer.PyCounter` objects — never read from untracked hardcoded repo paths:
    - `tiny_test.rkdb` — k=7 non-canonical, 600 distinct keys (>=120 with `AAA` prefix for prefix queries), known exact counts.
    - `small_test.rkdb` — k=7 non-canonical, 5,000 distinct keys (supports `limit=1000` export tests).
    - `small_test_k33_C.rkdb` — k=33 canonical, 60 distinct canonical keys (crosses the 32→33 encoding boundary).
    - `canonical_test.rkdb` — k=7 canonical with known keys and self-reverse-complement cases.
    - `empty_test.rkdb` — hand-constructed valid 42-byte v2 header with `total_kmers = 0` and empty body (`PyCounter.save_database` intentionally rejects saving an empty counter, so conftest writes header bytes directly from the tiny DB header).
  - Individual test modules also define local module-scoped fixtures with `tmp_path_factory` when they need specific counts (e.g. `pyo3/tests/test_p17_contract.py` `known_db_path` has exactly `AACTG=7`, `AACTT=5`, `CGTTA=3` non-canonical sorted 5-mers, reused to pin exact query results and mutation kills).

**Location:**
- `tests/fixtures/` (read-only ground truth, committed):
  - 12 v2 golden files `golden_k{21,32,64}_{canon,noncanon}_{sorted,unsorted}.rkdb` + `golden_manifest.sha256` (`<filename> <sha256-hex>` lines), plus pinned manifest SHA-256 `f010e42a213de6786ac67e2a6f9227485320e7ddfca4c6521cf019880786f25f` in `tests/rkdb_v2_byte_identity_tests.rs`.
  - v3 reference trio `golden_v3_reference.rkdb`, `.hex`, `.sha256` (`tests/rkdb_v3_golden_tests.rs`).
  - Algebra goldens `tests/fixtures/algebra/p21a_meryl_golden.json` and `p21d_label_golden.json`.
  - Interop fixtures `tests/fixtures/interop/`: `.jf` (`.jf`), KMC pairs (`.kmc_pre` + `.kmc_suf`), KFF (`.kff`), and matching `.truth.tsv` ground-truth files for k=21/31, canonical/non-canonical, KMC1/2, count-value variants.
  - Compression fixtures `tests/fixtures/compressed/` (`.gz`, `.bz2`, CRC32/CRC64/none/SHA256 `.xz`, multi-member/multi-stream cases) with `expected_plaintext.sha256` and length manifest; `tests/fixtures/input_formats/` (`manifest.json`, magic-sniffed disguised extensions like `bz2_disguised_as_gz.gz`, `skippable.zst`, `truncated.zst`, `trailing_garbage.zst`, single/multi stream cases) tested by `tests/input_extensions_tests.rs` and `tests/pure_rust_compression_tests.rs`.
- `test_data/` at repo root holds larger shared `.rkdb` databases, sequences, and generators (`test_data/generate_test_data.py`, `verify_git_tracking.py`); `tests/` Python tests use committed `tests/fixtures/` or generated temp data instead.
- `.gitattributes` guarantees byte-stable fixtures and audit scripts across Windows/macOS/Linux checkouts: `golden_manifest.sha256`, `golden_v3_reference.hex`, `.sha256` have `text eol=lf`; `.rkdb`, `.gz`, `.bz2`, `.xz` fixtures are marked `binary`; `scripts/audit_gate/**` has `text eol=lf` so SHA-256 pins never break on CRLF. Keep `eol=lf`/`binary` attributes whenever adding hash-pinned files.

**Deterministic synthetic generation (strong convention):**
- Never seed committed byte-golden corpora from OS randomness or wall-clock time. Use fixed hardcoded sequences (`GOLDEN_INPUT` 6-sequence array — must stay identical across `tests/golden_generate.rs`, `tests/rkdb_v2_byte_identity_tests.rs`, `tests/output_pipeline_tests.rs`, and `pyo3/tests/test_save_database_byte_identity.py`) or explicit deterministic PRNGs:
  - Inline LCG with fixed seed (`state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407)`, seed `0x5EED` in `tests/thread_pool_size_tests.rs`).
  - Named seed constant (`CONSUMER_SEED: u64 = 0x005E_ED00_0008_0201` in `tests/rkdb_v2_byte_identity_tests.rs`).
  - Local `struct SplitMix64(u64)` PRNG in `tests/algebra_random_ast_tests.rs` for reproducible random ASTs.
- `proptest` strategies define constrained alphabets and size ranges (`dna_string()` in `tests/dense_proptest_tests.rs` generates `ACGT` byte vectors of length `1..=400` via `proptest::collection::vec(prop::sample::select(vec![b'A', b'C', b'G', b'T']), 1usize..=400)`). `proptest` supplies its own deterministic-on-seed shrinking/cases; avoid mixing `proptest` with external mutable global state.

## Coverage

**Requirements:**
- **Root crate (`src/`):** No line-coverage percentage gate in CI. Enforcement is exactness tests, byte-identity/golden tests, audit ratchet + P17 all-green gates, property tests, and clippy `-D warnings` across all targets.
- **PyO3 Rust code (`pyo3/src/*.rs`):** Aggregate Rust LLVM source line coverage **>= 80%**, enforced by CI job `pyo3-rust-coverage` running:
  ```bash
  bash scripts/ci/pyo3_rust_coverage.sh --work-dir "${{ runner.temp }}/rk_cov" --threshold 80
  ```
  on `ubuntu-latest` after `rustup component add llvm-tools-preview`.
- **PyO3 Python tests zero-skip/fail/error gate:** Both `pyo3-pytest` and `pyo3-rust-coverage` assert `skipped == 0`, `failures == 0`, and `errors == 0` from JUnit XML (in addition to pytest exit code). The audit gate also requires `tests/test_v3_contract.py` to report `skipped == 0` and `tests_run >= 6`. Never add `pytest.mark.skip`, `pytest.skip()`, or module-level import guards that skip when the wheel isn't built — `pyo3/tests/conftest.py` and `test_save_database_byte_identity.py` explicitly follow the **fail, never skip** rule.

**View Coverage (how the gate works and local reproduction):**
- `scripts/ci/pyo3_rust_coverage.sh` (LLVM source-based coverage, replacing any `pytest-cov` shim):
  1. Builds normal uninstrumented release CLI first (`cargo build --release --locked --bin rustkmer`) **before** exporting coverage `RUSTFLAGS` — prevents stale cached CLI binaries missing new flags and keeps CLI uninstrumented.
  2. Sets `RUSTFLAGS="-C instrument-coverage"`, `CARGO_PROFILE_RELEASE_LTO=false`, `CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16`, `CARGO_PROFILE_RELEASE_STRIP=none` (overriding slow LTO for instrumentation builds) and builds the wheel via maturin into clean `pyo3/target/cov_wheels`.
  3. Installs the wheel into an isolated venv and verifies the loaded native extension `.so` belongs to that venv.
  4. Runs `pytest tests/ -q --tb=short --junitxml=...` with `LLVM_PROFILE_FILE` set so fresh Python subprocesses (spawned for thread-pool byte-identity arms) also write `.profraw` profiles.
  5. Asserts JUnit XML `skipped == 0`, `failures == 0`, `errors == 0` and pytest return code `0` **before** computing coverage — tests that skipped or failed cannot launder a coverage pass.
  6. Merges profiles with `llvm-profdata merge -sparse` (found under `rustc --print sysroot` host target bin dir, with PATH fallback) and uses `llvm-cov report` + `llvm-cov export -format=text` to compute aggregate line coverage for `pyo3/src/*.rs` against `--threshold` (default 80).
  7. CI uploads `llvm_cov_report.txt` and `pytest_junit.xml` with `if: always()` so failed runs still leave diagnostic evidence.
- Do not run `pytest --cov=pyrustkmer` and treat its percentage as the project coverage gate — it measures Python bytecode of maturin's stub/shim, not the Rust extension (`pyo3/pyproject.toml` comment explains this explicitly).

## Test Types

**Unit Tests:**
- Inline `src/**` tests (391 `#[test]` fns): private helpers, arithmetic bounds, overflow fail-closed behavior, thread resolution precedence (`resolve_thread_count_from`), exit-code classification (`src/main.rs` `mod tests`), atomic writer unit behaviors (`src/io/atomic.rs` tests verify exact bytes, overwrite-after-commit only, no temp residue).
- PyO3 Rust unit test (`pyo3/src/lib.rs` `panic_unwind_tests`, 1 `#[test]`): runs `cargo test --locked --lib` (not full `pyo3` integration targets). Uses `pyo3::Python::initialize()`, `Python::attach(|py| ...)`, `PyModule::new`, registers a `#[test]`-scoped `#[pyfunction]` that panics, and executes Python bytecode via `py.run(c"...", ...)` catching `BaseException` and verifying `_caught_type == "PanicException"` and the interpreter still evaluates `6 * 7 == 42`.
- Pure gate unit tests (`unittest`): `scripts/ci/tests/test_check_zero_c.py` (synthetic metadata rules), `scripts/ci/tests/test_pyo3_mutation_gate.py` (anchor uniqueness/rejection), `scripts/audit_gate/tests/test_run_gate.py` (ratchet state machine transitions on synthetic JSON reports).
- Doc tests: `cargo test` runs rustdoc examples — runnable examples live in `src/database/format.rs:763` and `src/fuzzy/mod.rs:15`; `src/lib.rs`'s crate example is `rust,ignore` because it needs a real genome FASTA. Keep new doctests self-contained or explicitly marked `ignore`.

**Integration Tests (Rust and Python surfaces):**
- **CLI end-to-end via subprocess:** Drive `env!("CARGO_BIN_EXE_rustkmer")` with `std::process::Command`. Examples: `tests/p18_cli_contract_tests.rs`, `tests/exit_codes_and_atomic_output_tests.rs` (rc 3, 141 broken pipe, atomic `.rkdb` temp cleanup, merge overflow rc 5 across routes), `tests/count_cli_params_tests.rs`, `tests/input_extensions_tests.rs`, `tests/lineage_audit_cli.rs`.
- **Differential and property tests:**
  - Fixed-shape differentials: `u64` dense storage vs `u128` path (`tests/dense_differential_tests.rs`), rolling encoder vs per-window reference (`tests/kmer_rolling_differential_tests.rs` — also has a release-only timing gate), skip-N window extraction vs reference (`tests/window_extract_differential_tests.rs`), 1-vs-N thread-count parity (`tests/parallel_count_tests.rs`, `tests/output_differential_matrix_tests.rs`).
  - Property-based `proptest`: `tests/dense_proptest_tests.rs` compares dense and wide pipelines **plus an independent pure slice-window reference map with no `KmerCounter` involved**; `tests/count_engine_tests.rs` and `tests/output_differential_matrix_tests.rs` combine strategies with exact oracles. Compare decoded canonical string maps across widths, never raw integer encodings.
  - Algebra differential: `tests/algebra_spec_contract_tests.rs` and `tests/algebra_random_ast_tests.rs` compare production streaming k-way merge over real `.rkdb` v2/v3 files and text AST parsing against an independent eager `BTreeMap` oracle implementing `docs/algebra-semantics-spec.md`, driven by deterministic `SplitMix64`.
  - Note: 1-vs-N count equality proves determinism/commutativity of results, **not** pool sizing (`tests/thread_pool_size_tests.rs` header explicitly warns the v1.0 1-vs-N differential passed for a year while `--threads` did nothing). Pool sizing is proven only by `tests/thread_pool_size_tests.rs`.
- **GIL and concurrency tests:** `pyo3/tests/test_counter_concurrency.py` and `pyo3/tests/test_v3_algebra_gil.py` verify thread-safe shared access and GIL release. `_assert_releases_gil` in `pyo3/tests/test_v3_algebra_gil.py` sets `sys.setswitchinterval(0.0002)`, starts a Python busy-loop thread incrementing `box[0]`, repeatedly calls the Rust method in `min_window_s` windows, and asserts `after > before`, restoring the switch interval in `finally`.
- **E2E Tests:**
  - Python tests executing the real release CLI binary (`target/release/rustkmer` or `rustkmer.exe` built before pytest in CI) alongside the freshly installed PyO3 wheel: `pyo3/tests/test_save_database_byte_identity.py` and others. In CI `pyo3-pytest`, root `target/release` is prepended to `PATH` via `$GITHUB_PATH` (`echo "$GITHUB_WORKSPACE/target/release" >> "$GITHUB_PATH"`), and `pyo3_rust_coverage.sh` rebuilds `cargo build --release --locked --bin rustkmer` unconditionally so cached `target/release` artifacts cannot go stale.
  - Cross-surface v3 invariant suite `tests/test_v3_contract.py` runs real unwrapped release + debug binaries and real PyO3 in the audit venv.

### Golden, Byte-Identity, and Cross-Surface Equality Tests (critical convention)

- **Golden baselines are ground truth — never regenerate to make CI pass.** `tests/golden_sha256_tests.rs:31-36` states: *"the fix is to revert the drift — never to re-capture."*
- Distinguish three kinds of golden/byte tests (all present in `tests/`):
  1. **Committed fixture integrity (static):** Hash committed `.rkdb` fixture files against `tests/fixtures/golden_manifest.sha256` (`tests/golden_tests.rs`, `tests/golden_sha256_tests.rs`). These catch hand-edited or corrupted fixture files but **cannot** detect a write-path code change by themselves because they never call the writer.
  2. **Write-path vs independent bytes (differential byte identity):** `tests/golden_sha256_tests.rs` and `tests/rkdb_v2_byte_identity_tests.rs` run the real CLI `count` (including `-t 1` and `-t 4`) and compare produced bytes against:
     - committed pre-refactor fixture bytes,
     - frozen independent writer arms (`RKDatabase::from_kmer_pairs` / `to_file_path`), and
     - a **hand-built** record section (`16-byte LE u128 key + 4-byte LE u32 count`, pinned `RKDB_V2_HEADER_BYTES = 42`, `RKDB_V2_RECORD_BYTES = 20`) with no production serializer in between. Sorted cells must be pairwise sha256-equal; unsorted cells (`--no-sort`, header sorted flag false) assert only record multiset and total counts — never byte order.
  3. **Cross-surface and cross-parameter identity:**
     - Python `PyCounter.save_database` (v2 and `threads=1`, `threads=None` default) must hash to `GOLDEN_SHA = "a5da813e2977157afc4b8c395dc6fbc721516024c52cb257208490e29b796af7"` and equal both `golden_k21_canon_sorted.rkdb` and CLI `count --threads 1/4/default` (`pyo3/tests/test_save_database_byte_identity.py`). Each thread-count arm runs in a fresh Python subprocess.
     - Default v3 `count` output (`--format-version 3` default vs explicit v3) is byte-identical, and input permutations via `-i`, comma lists, `@list`, or `--file-list` (including stdin `-`) produce byte-identical v3 files because `input_digests` store sorted `(size, sha256)` with no paths (`docs/cli-contract.md` §5, `tests/rkdb_v3_provenance_tests.rs`, `tests/binned_v3_fast_path_tests.rs` fast-path vs standard-path byte parity with `RUSTKMER_DISABLE_BINNED_V3=1` differential escape hatch).
     - `histogram --approximate` output is byte-identical across thread counts (`docs/cli-contract.md` §6).
     - `profile` `rc=6` vs `rc=8` (`--write-low-confidence`) report bundles must be **byte-identical** (`docs/cli-contract.md` §2).
- **Golden generators and baseline captures are `#[ignore]`d and one-shot:** Never wire them into CI or routine runs (see Ignored Tests below).

### External Tool Oracle Tests (Jellyfish, KMC, KFF, Meryl)

- **Offline committed oracle fixtures (always run in `cargo test` on all 3 OSes, no external binary needed):**
  - `tests/interop_jf_kmc_tests.rs` reads committed `.jf` and `.kmc_pre`/`.kmc_suf` files plus `.truth.tsv` from `tests/fixtures/interop/` and `manifest.json`. It tests format sniffing (`--db-format auto`), header/pairs parsing (`read_kmc_header`, `read_kmc_pairs`), convert round-trips (`kmc -> rkdb`, `kmc -> jf`, `jf -> rkdb`), direct database reader index lookups, rustkmer count parity against JF and KMC on the same reads (`rustkmer_count_matches_jf_and_kmc_on_same_reads`), and truncated-input refusal (`cut` loop slicing files at every truncation point and asserting `is_err()`, never partial success — audit `D10`/`C5` protection).
  - `tests/kff_interop_tests.rs` tests KFF v1 reading and conversion against `kff_k*.kff` + `.truth.tsv` fixtures.
- **Live Jellyfish oracle in Rust integration test:**
  - `tests/interop_jf_kmc_tests.rs::rust_written_jf_accepted_by_real_jellyfish_if_installed` (line 653) is an opt-in live cross-check. It returns early (printing why on stderr, counting as a normal `ok` pass — Rust has no pytest-style JUnit skip counter here) unless **both** `RUSTKMER_LIVE_JF_CHECK=1` is set in env and a runnable `jellyfish` binary is on `PATH`.
  - When enabled, it converts rustkmer `.rkdb` output to `.jf` and runs real `jellyfish dump -c -t`, `jellyfish histo`, and `jellyfish query` (verifying exact key-count maps, exact histogram bins, and exact query answer order). Run locally with:
    `RUSTKMER_LIVE_JF_CHECK=1 cargo test --offline --locked --test interop_jf_kmc_tests` (with `jellyfish` installed).
- **Live Jellyfish oracle in CI (`audit-gate`):**
  - `.github/workflows/ci.yml` `audit-gate` runs `sudo apt-get install -y --no-install-recommends jellyfish` and passes `--jellyfish "$(command -v jellyfish)"` to `scripts/audit_gate/run_gate.py`.
  - `run_gate.py` resolves Jellyfish with `find_jellyfish` (fails with `GateSetupError` if missing — never skips), and passes `--jellyfish <path>` into the SHA-256-pinned upstream audit script `scripts/audit_gate/upstream/reproduce_audit.py` (`run_gate.py:550`). Release preflight in `.github/workflows/release.yml` also installs Jellyfish via apt and runs ratchet + P17.
- **Other external scientific/algebra oracles and truth gates:**
  - Benchmark harness gates test external-tool equivalence where tools are available on the harness host: `scripts/bench/tests/test_p21a_meryl_golden.py` (meryl golden), `tests/algebra_meryl_golden_tests.rs` and `tests/fixtures/algebra/p21a_meryl_golden.json` (committed meryl golden), `scripts/bench/tests/test_p21b_random_ast_oracle.py` (random AST oracle), and `scripts/bench/tests/test_p21c_meryl_jf_merge_gate.py` (meryl/JF merge gate). KMC `kmc`/`kmc_tools` compatibility of KFF output is documented as verified via official KMC tools (`docs/cli-contract.md` notes KMC 3.2.4 frontend limitation with `-fkff`).
  - CI job `profile-truth-gate` builds release CLI (`cargo build --release --locked --bin rustkmer`) and runs `python3 scripts/verify_profile_truth_gate.py --binary target/release/rustkmer --suite pr --work-dir ...` — scientific truth and CLI contract checks with **zero `--lambda` tuning** (never tune expected profile parameters to hide a model regression).

## Common Patterns

**Async Testing:**
- **Not used / not applicable:** There is no async runtime in the project (`tokio` and `async-std` are absent from manifests and lockfiles, and no `async fn` exists in `src/` or `pyo3/src/`). Do not introduce `#[tokio::test]` or an async runtime for tests.
- Concurrency behavior is tested with real threads, channels with timeouts, or subprocesses:
  ```rust
  // Pattern from src/count/engine.rs engine_drop_joins_workers:
  let (sender, receiver) = channel();
  let worker = std::thread::spawn(move || {
      let engine = CountEngine::new(config).expect("parallel engine must construct");
      drop(engine);
      let _ = sender.send(());
  });
  receiver
      .recv_timeout(Duration::from_secs(10))
      .expect("Drop must join every worker without hanging");
  worker.join().expect("drop test thread must finish");
  ```
- Python concurrency uses `threading.Thread` (GIL progress assertion in `pyo3/tests/test_v3_algebra_gil.py`) or `subprocess.run` in fresh interpreters/processes (thread-count identity and pool-size observation).

**Error Testing:**
- **Exit code + machine code + stderr + filesystem side effects together.** Asserting only `!status.success()` is insufficient for contract tests. Pin exact numeric exit code, optional `error_code: <CODE>` line on stderr, absence of error text on broken pipe, and absence of partial/staging output files:
  - Pattern in `tests/exit_codes_and_atomic_output_tests.rs`: run CLI on an existing target, assert `output.status.code() == Some(3)`, stderr contains `error_code: OUTPUT_EXISTS`, pre-existing destination bytes are unchanged, and directory entries contain no leftover `*.tmp.*` staging files. Unit tests in `src/main.rs` pin `classify_error` tuples directly (`assert_eq!(classify_error(&e1), (3, Some("OUTPUT_EXISTS"), false))`).
  - Broken pipe (`#[cfg(unix)]` test `closed_stdout_pipe_exits_141_silently` in `tests/exit_codes_and_atomic_output_tests.rs`): close stdout pipe reader early and assert exit `141` and empty stderr (no `Error:` block). Mirror `ErrorKind::BrokenPipe` handling in `src/main.rs`.
  - Overflow (`rc=5`): seed k-mer count near `u32::MAX` and merge duplicate keys so sum overflows; assert rc `5` (`OVERFLOW`) across all merge routes with no partial output, and `u32::MAX` exact sum succeeds (`tests/exit_codes_and_atomic_output_tests.rs`). Internal overflow tests may seed table state directly (e.g. `seed_count(overflow_key, u32::MAX)` in `src/count/engine.rs:2202`) to avoid billions of increments.
  - Reliability / model codes (`rc=6` vs `rc=8`): test `profile`/`smudgeplot` low-grade or failed-fit fixtures produce `rc=6` by default and `rc=8` with `--write-low-confidence`, and that both still atomically write complete byte-identical diagnostic report bundles (`tests/profile_reliability_guardrail_tests.rs` per `docs/cli-contract.md`).
- **Corrupt/truncated input tests:** Slice or mutate committed fixture bytes into temp files (`for cut in ... { fs::write(...); assert!(read_kmc_header(&prefix).is_err()); }` in `tests/interop_jf_kmc_tests.rs:600-627`) and assert `rc=4` (`INPUT_INVALID`) for CLI operations. Never allow silent wrong answers on truncated databases.
- **Rust `Result` unit tests:** Use `.expect_err("...")` plus message substring checks for domain errors (`assert!(error.contains("K-mer count overflow reached maximum value 4294967295"))` in `src/count/engine.rs:2231`) or `anyhow::ensure!` for chain context.
- **PyO3 exception tests:** Use `pytest.raises(ValueError)` for invalid DNA/length/input values and `pytest.raises(TypeError)` for wrong Python argument types (`pyo3/tests/test_p17_contract.py:114-121`), across all `LoadMode` variants via `@pytest.mark.parametrize("mode", MODES)` where behavior must be mode-independent (`Preload`, `MemoryMapped`, `Lazy` must not diverge — the C7A/C7B/C7C audit defects guard exactly this parity).

## Ignored Tests and One-Shot Tools

Only a small set of tests are marked `#[ignore]`; none of them run in default `cargo test` or CI `test-root`. Never remove `#[ignore]` on generators/baseline captures to run them in CI:

| Location | Why ignored | Only invocation when intentionally operating on baselines/gates |
|---|---|---|
| `tests/golden_generate.rs:169` | One-shot D-10 producer of committed golden `.rkdb` v2 baselines — running it overwrites `tests/fixtures/` ground truth | `cargo test --test golden_generate -- --ignored --nocapture` (**do not run to fix a failing golden test**) |
| `tests/parallel_count_tests.rs:231` | One-shot pre-refactor baseline JSON capture (`parallel_count_baseline/`) — regenerating destroys the reference | Never in regression runs; only deliberate baseline re-capture decision with explicit review |
| `tests/kmer_rolling_differential_tests.rs:759` | Release-build timing gate (debug timings are meaningless) | `cargo test --release --locked --test kmer_rolling_differential_tests -- --ignored` |
| `tests/p19_micro_gate_tests.rs:62` | Performance micro-gate meant for release on a benchmark machine (noisy CI timing) | `cargo test --release --locked --test p19_micro_gate_tests -- --ignored` on benchmark hardware |
| `src/hash/soa_table.rs:1385` | Micro-benchmark embedded as unit test (`micro_insert_throughput_vs_hashbrown`) | `cargo test --lib micro_insert_throughput_vs_hashbrown -- --ignored` |

Rule: golden failure = fix code drift, never re-run the generator. Formatting-only changes must not touch fixture bytes.

## CI Jobs and Merge Gates

### Merge-gate discipline (`.github/workflows/ci.yml`)

- Triggered on PRs targeting `dev`/`main` and pushes to `dev`/`main` (never `pull_request_target` — untrusted PR code never receives base-repo secrets). `permissions: contents: read`. Concurrency cancels superseded runs on the same ref.
- **Non-bypass rule (stated in `ci.yml` header):** Gate steps have **no `continue-on-error`**, **no `|| true`**, and **no `if`-guarded skip** to soften a failing gate. Exit codes and gate scripts own the verdict.
- **Matrix policy:** `clippy-root`, `test-root`, `pyo3-build`, and `pyo3-pytest` use `matrix.os: [ubuntu-latest, macos-latest, windows-latest]` with `fail-fast: false`; `fmt`, `audit-gate`, `pyo3-rust-coverage`, `pyo3-mutation-red`, `pyo3-alias-wheel`, and `profile-truth-gate` run on `ubuntu-latest`. All workflow jobs use `dtolnay/rust-toolchain@stable` (CI is not pinned to `1.101.0` — local milestone prechecks use `+1.101.0` to align with known clippy before pushing).
- **Cargo cache namespace isolation (CR-04 convention):** Each job that compiles into `target/` or `pyo3/target` has its own `actions/cache@v4` key namespace (`cargo-clippy-`, `cargo-test-`, `cargo-audit-gate-`, `cargo-pyo3-build-`, `cargo-pyo3-test-v2-`, `cargo-pyo3-cov-`, `cargo-pyo3-mut-`, `cargo-alias-wheel-`, `cargo-profile-truth-`). Parallel jobs never share one cache key, preventing last-finisher-wins corruption of Cargo's single-writer `target/` state. Give any new CI job its own unique cache key prefix.

### `ci.yml` jobs inventory (all 10 jobs)

| Job key | Runner(s) | Exact gates run |
|---|---|---|
| `fmt` (`rustfmt`) | `ubuntu-latest` (stable + rustfmt) | `cargo fmt --all --check` |
| `clippy-root` (`clippy (root)`) | 3 OS matrix (stable + clippy) | `cargo clippy --locked --all-targets -- -D warnings` |
| `test-root` (`test (root)`) | 3 OS matrix (stable) | `cargo test --locked` (note: CI uses neither `--offline` nor `--no-fail-fast`; local Mac Studio precheck adds both) |
| `audit-gate` (`audit contract ratchet`) | `ubuntu-latest` (Python 3.11, `maturin>=1.0,<2.0`) | 1. `python3 -m unittest discover -s scripts/audit_gate/tests -v` and `... -s scripts/ci/tests -v`<br>2. `python3 scripts/ci/check_version_sync.py --allow-missing-tag` and `python3 scripts/ci/check_manifest_metadata.py`<br>3. `python3 scripts/ci/check_zero_c.py`<br>4. Clean `pyo3/target/wheels` + `cd pyo3 && maturin build`<br>5. apt install `jellyfish` and verify `jellyfish --version`<br>6. `python3 scripts/audit_gate/run_gate.py --phase ratchet --pyo3-wheel-dir pyo3/target/wheels --py-bin ... --jellyfish ... --report-json audit_gate_report.json`<br>7. `python3 scripts/audit_gate/run_gate.py --phase P17 --work-dir ... --pyo3-wheel-dir pyo3/target/wheels ... --report-json audit_gate_p17_report.json` |
| `pyo3-build` (`pyo3 clippy + wheel`) | 3 OS matrix (Python 3.11, maturin) | In `pyo3`: `cargo clippy --locked --all-targets -- -D warnings`; `cargo test --locked --lib` (panic-unwind test); `maturin build`; upload `wheel-<os>` sdist/wheel artifacts |
| `pyo3-pytest` (`pyo3 pytest`) | 3 OS matrix (Python 3.11) | `cargo build --release --locked --bin rustkmer`; clean `maturin build --release`; add root `target/release` to `PATH`; fresh venv `.venv-pytest` installing `pytest>=7.0` numpy; force-reinstall wheel with `--no-index --no-deps`; assert `pyrustkmer.__file__` is inside venv `sys.prefix`; `(cd pyo3 && python -m pytest tests/ --junitxml=pytest_junit.xml)`; parse XML asserting `skipped == 0 and failures == 0 and errors == 0` |
| `pyo3-rust-coverage` (`pyo3 Rust LLVM coverage >=80%`) | `ubuntu-latest` + `llvm-tools-preview` | `bash scripts/ci/pyo3_rust_coverage.sh --work-dir ... --threshold 80` (includes zero-skip/fail/error JUnit assertion and >=80% `pyo3/src` line coverage); uploads coverage artifacts with `if: always()` |
| `pyo3-mutation-red` (`pyo3 mutation-RED (3 mutants killed)`) | `ubuntu-latest` (Python 3.11, maturin) | `python3 scripts/ci/pyo3_mutation_gate.py --work-dir ... --no-offline` (all 3 mutants must compile, install, and make `test_p17_contract.py` fail); followed by `git diff --exit-code -- pyo3/src/` proving byte-identical restore |
| `pyo3-alias-wheel` (`pyrustkmer alias wheel (4 scenarios, RECORD disjoint)`) | `ubuntu-latest` | Release `maturin build --release`; `scripts/ci/build_pyrustkmer_alias.py`; `python3 scripts/ci/test_alias_upgrade.py --rustkmer-wheel ...` (4 upgrade scenarios, `RECORD` disjointness, offline); upload reports with `if-no-files-found: error` |
| `profile-truth-gate` (`profile 02-F2 truth gate`) | `ubuntu-latest` | `cargo build --release --locked --bin rustkmer`; `python3 scripts/verify_profile_truth_gate.py --binary target/release/rustkmer --suite pr --work-dir ...` |

### Audit ratchet and P17 gates (`scripts/audit_gate/`)

Understand these before touching CLI/PyO3 behavior they lock:

- **Pinned upstream scripts:** `scripts/audit_gate/upstream/reproduce_audit.py` and `reproduce_addendum_bugs.py` are upstream audit reproductions run **without modifying upstream assertions**. Their SHA-256 hashes plus `c11_dna_decode.patch` are pinned in `scripts/audit_gate/manifest.json` and verified on every run (`.gitattributes` forces LF on `scripts/audit_gate/**`). The only registered patch, `c11_dna_decode.patch`, adds a 2-line DNA passthrough to `hex_to_dna` so correct DNA strings (`AACTG`) from `PyDatabase.dump()` don't crash `int(h, 16)` — hex output still takes the original path.
- **Check counts and controls:**
  - `reproduce_audit.py`: always exits `0` (verdict is in JSON `reproduction_results.json`, never exit code). Exactly `19` checks = `16` `kind="defect"` (`D01..D16` IDs listed in `manifest.json`) + `3` `kind="control"` (`S01_count_exactness`, `S02_count_gz_bz2_xz`, `D14_prefix_query_verified_behavior`).
  - `reproduce_addendum_bugs.py` (patched): healthy run has exactly `28` checks = `8` `POS_*` positive controls + `20` defect checks. If the PyO3 probe fails early (`PYO3_PROBE_EXECUTED` missing), total drops to `22` — the ratchet rejects that and requires full probe execution plus `artifacts.pyo3_probe_rc == 0` and exit-code/JSON consistency. In `--mode expected`, rc must be `0 iff failed == 0 else 1`; `--mode buggy` expects original buggy behavior checks to pass.
- **`ratchet` phase (default in `run_gate.py`):** Enforces exact check counts (19 and 28), full PyO3 probe execution, all positive controls passing in every mode, exit-code/JSON consistency, every ID in `manifest.json` `ratchet.locked_fixed_audit_ids` and `locked_fixed_addendum_ids` staying fixed, and at least `min_audit_fixed` / `min_addendum_fixed` defects fixed.
  - Current `manifest.json` values on HEAD are `min_audit_fixed: 16`, `min_addendum_fixed: 20` with all 16 audit and all 20 addendum IDs in `locked_fixed_*` — i.e., the ratchet is currently locked at **all 36 defects fixed**.
  - When a future change fixes a previously open defect in another branch, update `manifest.json` by adding the ID to `locked_fixed_*` and bumping `min_*_fixed` (`scripts/audit_gate/README.md`). **Never remove an ID from `locked_fixed_*` or lower a threshold to make CI pass** — fix the code regression instead.
- **`P17` phase (`all_green`):** `manifest.json` sets `"P17": { "all_green": true }`. `--phase P17` (equivalent to `--require-all-green` per `run_gate.py:469`) requires all 16 audit defects fixed and all 20 addendum defects fixed — `expected` mode 28/28 passing and `buggy` mode 8/28 passing (only the 8 `POS_*` positive controls pass).
- **v2 compatibility wrappers + native v3 invariant suite (`scripts/audit_gate/run_gate.py`):**
  - Upstream scripts hardcode v2 layout (`42` byte header, `20` byte records). By default `run_gate.py` (`--inject-format-version 2`) builds POSIX `sh` wrappers (`gate_bin_v2`, `gate_bin_v2_dbg`) around the real release/debug binaries that append `--format-version 2` only to `count`/`merge` commands lacking an explicit `--format-version` flag and `exec` everything else unchanged. `run_gate.py` self-verifies wrapper passthrough on the real binary. Use `--inject-format-version none` for pure passthrough.
  - Because upstream scripts run on the v2 track, `run_gate.py` separately executes `tests/test_v3_contract.py` using the isolated venv Python against the **real, unwrapped** release and debug binaries and fresh PyO3 wheel. It requires `rc == 0`, JSON `ok`, `skipped == 0`, and `tests_run >= 6`.
  - `tests/test_v3_contract.py` also enforces import provenance in strict mode: `pyrustkmer.__file__` must resolve under `sys.prefix` (never accidentally importing a stale global `pyrustkmer` installation outside the isolated venv — `tests/test_v3_contract.py:52-63`). CI `pyo3-pytest` performs the same provenance check before running pytest.
- **Release preflight reuse:** `.github/workflows/release.yml` `preflight` runs the same five-source version check (with `--tag ... --require-tag` on tag pushes), manifest metadata check, both unittest discover suites, zero-C gate, release `maturin build --release`, `run_gate.py` ratchet and P17, `scripts/ci/check_ci_green.py` (verifies required GitHub CI checks are green on the release commit), `cargo package --list --locked` boundary assertions, `cargo package --locked` and `cargo publish --dry-run --locked`, and the 4-scenario offline alias test.

### Other CI workflows (also merge/release gates)

- **`.github/workflows/benchmark.yml`** (same PR/push triggers on `dev`/`main`):
  - Matrix on `ubuntu-latest` (`flavor: linux`) and `macos-latest` (`flavor: darwin`), `fail-fast: false`. Uses its own `bench-<os>-cargo-` cache namespace.
  - Always builds **release** binary (`cargo build --locked --release` — never time a debug build) and runs `python3 -m unittest discover -s scripts/bench/tests -t .`.
  - Synthetic benchmark gate: `scripts/bench/compare.py` against `scripts/bench/baselines/bench_baseline.<linux|darwin>.json` with `--wall-threshold 0.25 --rss-threshold 0.15 --wall-advisory`. Peak RSS 15% is the hard regression axis; wall time is advisory (macOS CI wall time was too noisy across identical code). Committed per-platform baselines are changed only by deliberate human baseline decisions — never auto-recaptured on red.
  - Python-surface benchmark (`scripts/bench/python_bench.py`) is built, run, and uploaded as an artifact **without** a compare gate (no CI-class Python baseline).
  - Standing thread-scaling gate (`PROF-02`): `scripts/bench/thread_scaling.py --measure-only` → upload evidence with `if: always()` → final verdict `python3 scripts/bench/thread_scaling.py --current thread_scaling.json`, requiring both `t4` and `t16` speedups to reach `--min-speedup` default `1.3`. A red verdict is never softened or recaptured away.
  - Evidence-retention convention: artifact upload steps are the **only** conditional steps (`if: always()` with `if-no-files-found: warn`) so failed measurements still leave artifacts; uploads never change gate verdicts.
  - `report-sync` job: runs `python3 -m unittest scripts.bench.tests.test_multi_tool scripts.bench.tests.test_render_report_v19 scripts.bench.tests.test_p19_per_core_gate -v`, runs `python3 scripts/bench/render_report.py`, and asserts `git diff --exit-code docs/benchmark-report.md` (generated report must match committed doc). If you change report rendering, regenerate and commit `docs/benchmark-report.md`.
- **`.github/workflows/docs.yml`:** `mkdocs build -f mkdocs.docs.yml --strict` on docs-related changes and `main`/tags (strict link/page validation).

## PyO3 Mutation Gate and Source Anchors

This is a hard CI gate where **refactoring anchored Rust code breaks CI unless you update the gate in the same commit.** Both `scripts/ci/pyo3_mutation_gate.py` and `.github/workflows/ci.yml` were inspected directly for these details.

### What the gate does (`scripts/ci/pyo3_mutation_gate.py`)

- Target file is fixed: `DB_RS = ROOT / "pyo3" / "src" / "database.rs"`.
- `MUTANTS` is a list of 3 frozen `Mutant(name, anchor, replacement)` dataclass instances. `apply_mutation(source, mutant)` computes `occurrences = source.count(mutant.anchor)` and raises `RuntimeError` unless `occurrences == 1`. Matching is a **literal substring match** including exact indentation and newline placement — not AST matching.
- `run_gate` snapshots `original_bytes` and SHA-256 of `pyo3/src/database.rs`, then for each mutant:
  1. Writes the mutated source to `pyo3/src/database.rs`.
  2. Builds a release wheel via `maturin build --release --out <work_dir>/wheels_<mutant>` in `pyo3/` with overrides `CARGO_PROFILE_RELEASE_LTO=false` and `CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16` (and `CARGO_NET_OFFLINE=true` unless `--no-offline`). **If the mutant fails to compile, `run_gate` raises `RuntimeError("failed to compile (invalid mutant)")` and the gate fails** — a non-compiling mutant is not a kill.
  3. Installs the wheel into an isolated venv with `pip install --force-reinstall --no-deps --no-index <wheel>` (or offline `uv pip` fallback).
  4. Runs **only** `pytest tests/test_p17_contract.py -q --tb=short` in `pyo3/` with a 300s timeout. A mutant is **KILLED iff pytest exits non-zero** (`killed = pytest_proc.returncode != 0`); if `rc == 0` the mutant `SURVIVED` and fails the gate (`killed_count != len(MUTANTS)`).
  5. Records JSON results with per-mutant `elapsed_s` and stdout tail.
- Restoration safety: the loop runs inside `try/finally` that writes back `original_bytes` and verifies restored SHA-256 equality. CI job `pyo3-mutation-red` runs it with `--no-offline` (allowing cargo to fetch if needed) and then runs `git diff --exit-code -- pyo3/src/` as an independent cleanliness check. Never run `pyo3_mutation_gate.py` concurrently with other edits to `pyo3/src/database.rs` in the same working tree — it writes directly to that tracked file in place.

### Exact anchors and locations at HEAD

| Mutant `name` | Current location in `pyo3/src/database.rs` | Exact `anchor` (must appear exactly once) | `replacement` |
|---|---|---|---|
| `query_exact_count_plus_one` | Line 553, inside private `query_result_inner` (line 552; called by `query_exact` at line 879) | `let count = reader.query_kmer(kmer).map_err(|e| e.to_string())?.unwrap_or(0);` | `let count = reader.query_kmer(kmer).map_err(|e| e.to_string())?.unwrap_or(0) + 1;` |
| `query_prefix_always_empty` | Lines 906–909, inside `PyDatabase::query_prefix` (line 907) | See 4-line block below | See 6-line block below |
| `dump_constant_string` | Line 651, inside `dump_list` (starts line 629; invoked via `dump`) | `kmer: decode_kmer_u128(kmer, k),` | `kmer: "AAAAA".to_string(),` |

`query_prefix_always_empty` exact anchor (4 lines, 8-space leading indentation):
```rust
        let reader = self.reader.clone();
        let p = prefix.to_owned();
        py.detach(move || Self::prefix_result_inner(&reader, &p))
            .map_err(py_invalid_str)
```
Its exact replacement (returning an empty typed `PyPrefixQueryResult` stub):
```rust
        let _ = (prefix, py);
        Ok(PyPrefixQueryResult {
            matches: HashMap::new(), start_index: 0, end_index: 0, block_size: 0,
            is_sorted: true, total_matches: 0, query_time_ms: 0,
        })
```
Note the replacement also assumes `HashMap` and `PyPrefixQueryResult` remain in scope in `pyo3/src/database.rs` and `PyPrefixQueryResult` field names (`matches`, `start_index`, `end_index`, `block_size`, `is_sorted`, `total_matches`, `query_time_ms`) remain unchanged. If you rename any of those struct fields or remove the `HashMap` import, mutant #2 stops compiling and the gate fails with an invalid-mutant error.

### Two-tier enforcement (why anchor drift fails fast)

1. **Fast offline unit gate in `audit-gate`:** `scripts/ci/tests/test_pyo3_mutation_gate.py` runs in `audit-gate` via `python3 -m unittest discover -s scripts/ci/tests -v` **before** the wheel build. It asserts:
   - `len(gate.MUTANTS) == 3` and exact mutant name set `{query_exact_count_plus_one, query_prefix_always_empty, dump_constant_string}`;
   - for each mutant, `gate.apply_mutation(source, m)` succeeds (proving the anchor occurs **exactly once**) and `m.replacement in mutated`;
   - `apply_mutation` rejects both missing anchors and ambiguous (twice-occurring) anchors with `RuntimeError`.
2. **Full rebuild-and-kill gate in `pyo3-mutation-red`:** Rebuilds three release wheels and verifies `tests/test_p17_contract.py` actually detects each behavioral corruption.

### Rules when refactoring anchored code

- Anchored functions/blocks are `query_result_inner` (count line), `query_prefix` (the 4-line reader/prefix detach block), `dump_list` (the `kmer: decode_kmer_u128(kmer, k),` record field), plus `PyPrefixQueryResult` field names and `HashMap` import scope.
- When editing formatting, line wrapping, variable names, indentation, `py.detach` chains, or `decode_kmer_u128` calls in those spots:
  1. Run the offline anchor unit check locally right away:
     `python3 -m unittest discover -s scripts/ci/tests -v` (or targeted `python3 -m unittest scripts.ci.tests.test_pyo3_mutation_gate -v` from repo root with `scripts/ci` importable — note the test file itself inserts `scripts/ci` into `sys.path`, so `python3 -m unittest discover -s scripts/ci/tests -p 'test_pyo3_mutation_gate.py'` works cleanly).
  2. If you intentionally move or reshape an anchored statement, update the corresponding `anchor` string in `scripts/ci/pyo3_mutation_gate.py` to an exact substring that occurs **exactly once** in `pyo3/src/database.rs`, and adjust `replacement` so it compiles cleanly and injects the **same semantic bug** (count+1, always-empty prefix result, constant `"AAAAA"` dump key).
  3. Never "fix" a surviving mutant by deleting or weakening assertions in `pyo3/tests/test_p17_contract.py`. The correct fix for a survivor is strengthening/adding contract assertions in `test_p17_contract.py` that pin the real behavior. Conversely, never delete a mutant just to make the gate pass — `test_pyo3_mutation_gate.py` pins `len == 3` and exact names, and changing them requires deliberate review.
  4. Ensure after refactoring you still kill each mutant against `tests/test_p17_contract.py` (the only pytest file the gate runs — adding a mutant-killing test to another pytest file will not kill a mutant in this gate; put or update the relevant assertion inside `pyo3/tests/test_p17_contract.py`).

## Special Baseline and Environment Notes

### Thread-pool live observation test and macOS debug baseline

`tests/thread_pool_size_tests.rs` has two tests and strict platform contracts:

- **`pool_size_characterization_records_requested_pool`:** Spawns one fresh debug CLI child at `--threads 1` and asserts exact `2` OS threads (main + 1 rayon worker).
- **`pool_size_matches_requested_threads` (standing default gate):** Spawns fresh debug CLI children for `--threads 1, 4, 16` and asserts `expected_total(n) = 2` for `n == 1` and `2*n + 1` for `n > 1` (`2, 9, 33` threads).
  - Generates a deterministic inline LCG (`0x5EED`) FASTQ of `100_000` reads × `150` ACGT bases in a temp dir (`write_fastq_fixture`) so the debug binary lives long enough to sample.
  - Invokes `python3 .planning/research/profiling/verify_threads.py --binary <CARGO_BIN_EXE_rustkmer> --input <fastq> --json <json> --build-profile debug --threads 1 4 16`.
  - Reads JSON records **regardless** of helper exit code (`read_records`) — a measured mismatch (`rc=1`) still writes JSON records, whereas `rc=2` writes no JSON and is reported as infrastructure failure with the helper's stderr.
  - Runs per-`N` equality assertions **before** asserting helper exit code so failure logs always contain the greppable literal pattern `requested=<N> observed=<M>` (e.g. `requested=4 observed=13`).
  - On Windows, both tests return early with an explicit message (`cfg!(windows)` branch) because neither macOS `sample` nor Linux `/proc/<pid>/task` exists; the helper itself exits `2` on unsupported platforms rather than emitting a false PASS.

**How `.planning/research/profiling/verify_threads.py` measures (read directly; do not edit this file):**
- Git-tracked file inside `.planning/` (`git ls-files` confirms it is committed despite `.planning/` generally being local workflow state). It is shared with `scripts/bench/tests/test_verify_threads.py` and benchmark thread-scaling gates.
- Linux backend: counts entries of `/proc/<pid>/task` (`sampler="proc-task"`) — an instantaneous OS thread count.
- macOS backend: runs `sample <pid> 1` (1-second sample window, `sampler="sample"`, handling `"written to file <path>"` redirect output) and deduplicates thread IDs matching `^\s*\d+\s+Thread_(\d+)` with `THREAD_ID_RE` (because `sample` prints thread headers twice). Because it counts unique thread IDs appearing during a **1-second sampling window**, short-lived threads that appear and exit in different phases of the window are all counted in that window's union.
- Helper exit codes: `0` when every record has `observed == expected_total(requested)`; `1` for a measured mismatch (also tracks the highest observed count when a child exits below expectation after being observed); `2` for invalid input, unsupported platform, child dying before any observation, or timeout without verdict (`EXIT_INVALID` — never a pass).

**Known macOS baseline rule from `AGENTS.md` manual section (mandatory for Mac Studio prechecks):**
- `tests/thread_pool_size_tests.rs` `pool_size_matches_requested_threads` stably fails on macOS in **debug** `cargo test` — both on GitHub macOS VMs and physical Mac Studio — reporting `requested=4 observed=13` (a release single-test run commonly observes `9`, matching `2*4+1`).
- Mechanism: cross-stage/overlapping short-lived threads get counted together inside macOS `sample`'s 1-second unique-TID window, inflating observed unique IDs above the instantaneous `2N+1` pool model.
- **Accuracy caveat on `AGENTS.md` attribution vs current code:** `AGENTS.md` attributes the transient threads to local rayon pools created by `normalize_dense_tables` and `sorted_write`. At current HEAD, `normalize_dense_tables` (`src/count/engine.rs:1976`) and `sort_runs_parallel` in `src/count/sorted_write.rs:135` actually run via `rayon::scope` on the existing global pool (their comments explicitly say they avoid private OS-thread pools). Private local rayon pools and extra writer threads do still exist in other specialized code paths (`src/database/format_v3.rs:3060`, `src/count/external_memory.rs`, `src/profile/analysis.rs:827`), and `AGENTS.md`'s parenthetical attribution predates those `rayon::scope` changes. **Regardless of attribution, keep the binding operational rule unchanged:**
  - Do **not** edit `.planning/research/profiling/verify_threads.py`, any other `.planning/` file, or `tests/thread_pool_size_tests.rs` to relax equality or skip macOS.
  - Do **not** loosen the test to `>=` or rely on self-reported pool sizes.
  - On Mac Studio macOS prechecks, treat this specific `requested=4 observed=13` debug mismatch as the known baseline and verify that **all other suites and test targets are green**. Use targeted runs (or review `--no-fail-fast` output across all other targets) to confirm nothing else failed.

### Ignored legacy Python trees and non-CI tests

- `tests/007-api-compatibility/` and `tests/converted/` contain `pytest.ini` and README/reports but **no** `test_*.py` modules. CI does not run pytest on them.
- `tests/performance/test_fuzzy_query_performance.py` is uncollected legacy scaffolding importing a nonexistent `rustkmer` Python package and an absent `tests/test_data/` path. Never run `pytest tests/` from repo root expecting binding coverage — CI runs pytest from `pyo3/` (`tests/`), with an explicit wheel installed into an isolated venv.
- Root-level `fresh_test.py`, `precise_analysis.py`, and `examples/python/test_pyo3_api.py` are ad-hoc/manual scripts, not part of any CI test target. New automated Python coverage belongs in `pyo3/tests/` (bindings) or `scripts/{ci,audit_gate,bench}/tests/` (stdlib `unittest` harnesses).

## Local-First and Cross-Platform Precheck Workflow

Derived from `AGENTS.md` `<!-- MANUAL ADDITIONS START -->` (authoritative maintainer workflow). Use these exact conventions for milestone readiness before pushing to trigger GitHub CI.

### Local-first discipline

1. Run builds, unit/integration tests, clippy/fmt, `check_zero_c.py`, and truth/oracle checks **locally first** (`cargo test --offline`, `python3 -m unittest ...`, etc.).
2. Never use GitHub CI as an iterative debugging loop (no pushing broken commits repeatedly to discover compile errors). Push at milestone boundaries only after local and precheck gates pass.

### Toolchain alignment (`1.101.0`) and four-target cross clippy

- Local dev host is `aarch64` Linux, whereas GitHub `ubuntu-latest` / `windows-latest` are `x86_64` and `dtolnay/rust-toolchain@stable` can be newer than local default. Before milestone push, verify clippy with `cargo +1.101.0 clippy` and cross-target clippy on all four CI-relevant target triples:
  - `aarch64-unknown-linux-gnu` (native host arch)
  - `x86_64-unknown-linux-gnu` (covers `#[cfg(target_arch = "x86_64")]` SIMD branches that native aarch64 clippy never checks)
  - `x86_64-pc-windows-msvc` (catches Windows `cfg` errors, missing `/proc` code guards, Windows `libc` absence)
  - `x86_64-apple-darwin` (catches macOS `cfg` errors, `libc::posix_fadvise` absence on macOS)
- Command template (works locally because `clippy` / `cargo check` emits metadata and does **not** link target-platform executables):
  ```bash
  cargo +1.101.0 clippy --offline --locked --target <triple> --all-targets -- -D warnings
  ```
- If cross-target `std` components are missing locally, `AGENTS.md` records that Tsinghua's mirror works reliably when official endpoints 504:
  ```bash
  RUSTUP_DIST_SERVER=https://mirrors.tuna.tsinghua.edu.cn/rustup \
    rustup target add --toolchain 1.101.0 x86_64-pc-windows-msvc x86_64-apple-darwin
  ```
- Also run pyo3 clippy (`cargo +1.101.0 clippy --offline --locked --manifest-path pyo3/Cargo.toml --all-targets -- -D warnings`, or `cd pyo3` without `--manifest-path`) when touching bindings — cross-target clippy on root `Cargo.toml` alone does not lint `pyo3/src/`.

### Mac Studio real-hardware precheck (before pushing milestones touching code or tests)

Run on the LAN machine over passwordless SSH `macstudio` (`forrest@192.168.130.19`, Apple Silicon `arm64` macOS). It catches real macOS filesystem/fd-limit and `arm64` issues that GitHub macOS runners hide (notably default user `ulimit -n = 256` leading to `EMFILE` — e.g. compact overflow open-file handles — and `libc` differences).

1. **Toolchain path (NOT rustup proxies):** `1.101.0` (including clippy and rustfmt) is installed at an independent prefix `/Users/forrest/.local/rust-1.101.0/bin`. Prepend it to `PATH` inside every remote shell invocation:
   ```bash
   ssh macstudio 'export PATH="$HOME/.local/rust-1.101.0/bin:$PATH" && cargo --version && rustc --version'
   ```
   Confirm `rustc` reports `1.101.0`. Avoid downloading toolchains directly on the Mac Studio (`static.rust-lang.org` is very slow from there, Tsinghua lacked 1.101.0 at setup time, rsproxy intermittently 504s); if a toolchain upgrade is ever needed, download on the fast Linux host, `scp` a bundle over, and install with `install.sh --prefix=/Users/forrest/.local/rust-1.101.0`.
2. **Never touch the primary Mac Studio checkout or its `.planning/`:**
   - Do not build, `git checkout`, clean, or edit inside `/Users/forrest/GitHub/rustkmer` (it may hold uncommitted work and local `.planning/` state).
   - Fetch `origin` and create a **sibling** isolated worktree with its own independent `target/` dir:
     ```bash
     ssh macstudio 'git -C /Users/forrest/GitHub/rustkmer fetch origin'
     ssh macstudio 'git -C /Users/forrest/GitHub/rustkmer worktree add /Users/forrest/GitHub/rustkmer-macos-ci/<branch> <commit-or-branch>'
     ```
   - Clean up after testing with `git -C /Users/forrest/GitHub/rustkmer worktree remove --force /Users/forrest/GitHub/rustkmer-macos-ci/<branch>` (remove only your worktree, never someone else's).
3. **Commands to run inside the isolated worktree** (with `PATH` prefix above):
   - Format: `cargo +1.101.0 fmt --all --check` (or `cargo fmt --all --check` since `PATH` already pins `1.101.0`).
   - Clippy: `cargo +1.101.0 clippy --offline --locked --all-targets -- -D warnings` and, for `pyo3` changes, `(cd pyo3 && cargo +1.101.0 clippy --offline --locked --all-targets -- -D warnings)` (fetch crates once without `--offline` if `Cargo.lock` dependencies were newly added and not yet cached).
   - Tests: `cargo +1.101.0 test --offline --locked --no-fail-fast` (`--no-fail-fast` must come **before** `--`; placing it after `--` passes it to the test binary and errors). Using `--no-fail-fast` ensures one failing suite doesn't abort compilation/execution of remaining test targets and hide other macOS-specific failures.
4. **Evaluating Mac Studio results:**
   - Apply the documented `thread_pool_size_tests.rs` debug macOS baseline rule above (`pool_size_matches_requested_threads` expected `requested=4 observed=13` baseline; do not modify `.planning/` or that test). Confirm every other test target, unit test, and PyO3 check passes.
   - Run PyO3 wheel/pytest verification on Mac Studio for PyO3 changes as well (maturin wheel build + clean venv pytest with zero skips), since PyO3 symbol/GIL/linking behavior differs on macOS arm64 from Linux.

---

*Testing analysis: 2026-12-30*
