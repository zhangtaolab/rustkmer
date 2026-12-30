---
last_mapped_commit: 7703aabaf15fbd85fdb013af583fd5c8f3743ec5
last_mapped_at: 2026-12-30
---
# Coding Conventions

**Analysis Date:** 2026-12-30

> **Source-of-truth rule:** Follow the code, `Cargo.toml`, `pyo3/Cargo.toml`, `.github/workflows/*.yml`, and the `<!-- MANUAL ADDITIONS START -->` section of `AGENTS.md` on this checkout. Older generated prose in `CONTRIBUTING.md`, `CLAUDE.md`, `AGENTS.md` (top half), and `docs/guides/testing.md` still says Rust 1.82, `proptest` 1.5, `criterion`, `pytest-cov` 80%, or 29 test targets; those claims are stale. Current manifests declare `edition = "2021"`, `rust-version = "1.87"` (`Cargo.toml`, `pyo3/Cargo.toml`), CI uses `dtolnay/rust-toolchain@stable` (`.github/workflows/ci.yml`), and maintainer milestone prechecks align locally with toolchain `1.101.0` (`AGENTS.md` manual section). Never copy numbers or tool choices from stale docs without checking `Cargo.toml` and CI.

## Naming Patterns

**Files:**
- Use `snake_case.rs` for Rust modules and `snake_case` directory names (`src/database/format_v3.rs`, `src/cli/commands/count.rs`, `src/io/atomic.rs`). Directory modules pair with `mod.rs` (`src/database/mod.rs`, `src/cli/commands/mod.rs`); small domains may be a single file (`src/lineage.rs`).
- Name new top-level integration test files `tests/<feature>_tests.rs` (65 of the 86 top-level test files follow `*_tests.rs`). Existing exceptions are mostly domain or CLI binaries (`tests/cjk_check.rs`, `tests/fastq_stats_cli.rs`, `tests/golden_generate.rs`, `tests/profile_cli.rs`). Remember `tests/*.rs` files are auto-discovered without editing `Cargo.toml`; nested files are not (see `.planning/codebase/TESTING.md`).
- Name PyO3 source files after their domain (`pyo3/src/database.rs`, `pyo3/src/counter.rs`, `pyo3/src/algebra_py.rs`) and Python tests `test_*.py` (`pyo3/tests/test_p17_contract.py`), matching `python_files = ["test_*.py"]` in `pyo3/pyproject.toml`.

**Functions:**
- Use `snake_case` everywhere, including `#[pyfunction]` and `#[pymethods]` methods (`query_exact`, `add_from_fasta`, `save_database`).
- Name CLI subcommand entry points `execute_<subcommand>` taking the parsed args struct: `pub fn execute_count(args: &Args) -> ProcessingResult<()>` in `src/cli/commands/count.rs`, `pub fn execute_convert(args: &ConvertArgs) -> ProcessingResult<()>` in `src/cli/commands/convert.rs`.
- Use Rust standard method prefixes: `new` / `with_capacity` constructors, `with_exit_code` fluent modifier returning `Self`, `is_valid_k` predicates, `parse_k_1_64` / `parse_k_1_256` parsers.
- In PyO3 bindings, keep exported methods as thin wrappers and name the GIL-detached worker body `*_inner` (for example `query_result_inner` and `prefix_result_inner` in `pyo3/src/database.rs`). These return `Send` results such as `Result<PyQueryResult, String>` rather than touching Python objects.
- Prefer behavior-describing test names over `test_*` prefixes in new Rust code (`pool_size_matches_requested_threads` in `tests/thread_pool_size_tests.rs`, `merge_u32_overflow_returns_5_across_all_routes_without_partial_output` in `tests/exit_codes_and_atomic_output_tests.rs`). Older helpers use `test_create_test_database` (`tests/common/mod.rs`); either is fine, descriptiveness is the rule.

**Variables:**
- Use `snake_case` for bindings and fields, and include units or semantics in names where the unit is non-obvious: `budget_bytes`, `buffer_capacity`, `kmer_length`, `min_count`, `resolved_threads`.
- Use `is_*` / `no_*` / `allow_*` booleans consistent with field semantics; clap boolean flags become snake_case field names (`no_clobber`, `write_low_confidence`, `no_canonical` in `src/cli/args.rs`).
- Use `(tx, rx)` for channel endpoints and `*_handle` for `JoinHandle`s (`writer_handle`, `v3_digest_handle` in `src/cli/commands/count.rs` and `src/count/external_memory.rs`).
- Name constants and statics `SCREAMING_SNAKE_CASE` and define shared contract values once (`MIN_K`, `MAX_K`, `COMPACT_MAX_K`, `LARGE_MAX_K`, `K_RANGE_DISPLAY` in `src/cli/common_args.rs`; `MERGE_TEMP_PREFIX` in `src/database/temp_lifecycle.rs`). Reuse these constants in help text, value parsers, and error strings instead of repeating literal ranges.

**Types:**
- Use `CamelCase` with domain acronyms capitalized compactly in Rust names: `RKDatabase`, `KmerCounter`, `KmerError`, `PyCounter`, `PyDatabase`, `PyQueryResult` (`src/lib.rs`, `pyo3/src/lib.rs`).
- Name error enums `*Error` and give each a typed enum variant per failure mode with `thiserror::Error` (`KmerError` in `src/error.rs`, `ProfileError` in `src/profile/error.rs`, `MergeError` in `src/database/merge_error.rs`, `SmudgeplotError` in `src/smudgeplot/error.rs`).
- Distinguish the three similarly named types — do not merge or confuse them:
  - `ProcessingError`: struct carrying message, `anyhow` source chain, optional exit code, and machine `error_code` (`src/error.rs:66`).
  - `RustKmerError` in `src/error.rs`: legacy/queryx error enum with string variants.
  - `RustKmerError` in `pyo3/src/errors.rs`: Python-visible `#[pyclass]` exception-like carrier with `message` and `error_type` getters.
- Name Rust result aliases `<Domain>Result<T>` (`pub type ProcessingResult<T> = Result<T, ProcessingError>;` in `src/error.rs:61`); local modules may also define `pub type Result<T> = std::result::Result<T, ProfileError>` (`src/profile/error.rs:36`) or use `anyhow::Result<T>` at command boundaries.
- Prefix Python-bound wrapper types with `Py` (`PyDatabase`, `PyCounterStats`, `PyPrefixQueryResult`); expose clean Python names for enum variants via `#[pyo3(name = "Preload")]` (`LoadMode` in `pyo3/src/database.rs:23`) rather than leaking Rust variant abbreviations or `*_impl`/`test_method` symbols (`pyo3/tests/test_p17_contract.py` asserts those are absent).

## Code Style

**Formatting:**
- Use default `rustfmt` with 4-space indentation and trailing commas on multiline calls/structs. There is **no** `rustfmt.toml` or `.rustfmt.toml` and **no** `clippy.toml` anywhere in the repo; never add tool-specific overrides for one file.
- Verify formatting with `cargo fmt --all --check` (CI `fmt` job in `.github/workflows/ci.yml`; on local milestone prechecks use toolchain `1.101.0`).
- Both crates use Rust edition `2021` and MSRV `rust-version = "1.87"` (`Cargo.toml`, `pyo3/Cargo.toml`). Modern idioms already in use include `let ... else` (`src/cli/args.rs:807`), `is_some_and` (`src/cli/commands/count.rs:390`), `io::Error::other` (`src/io/atomic.rs:174`), `.div_ceil(...)` (`src/count/engine.rs:1989`), and C-string literals `c"..."` (`pyo3/src/lib.rs:86`).
- Use PyO3 `0.30.1` APIs (`pyo3/Cargo.toml`): `py: Python<'_>` tokens, `py.detach(...)` (not deprecated `py.allow_threads`), `Python::attach(...)` in Rust tests (not `Python::with_gil`), `&Bound<'_, PyModule>` parameters in `#[pymodule]` (`pyo3/src/lib.rs:35`), and `PyModule::new(py, ...)` bound objects.
- Preserve unwind profiles and overflow checks. Neither `Cargo.toml` nor `pyo3/Cargo.toml` sets `panic = "abort"`; both set `overflow-checks = true` in `[profile.release]`, and both crate roots reject abort builds at compile time:
  ```rust
  // src/lib.rs and pyo3/src/lib.rs
  #[cfg(panic = "abort")]
  compile_error!("rustkmer requires panic=unwind for atomic cleanup and PyO3 exception safety");
  ```
  Never add `panic = "abort"` or disable `overflow-checks` — `AtomicFileWriter` staging cleanup relies on `Drop` during unwinding, and PyO3 converts unwinding Rust panics into catchable Python `PanicException` (`pyo3/src/lib.rs:60-101`).
- Keep `.cargo/config.toml` Windows MSVC stack reserve flags (`/STACK:33554432` for `x86_64-pc-windows-msvc` and `aarch64-pc-windows-msvc`). Do not spawn wrapper threads with enlarged stacks just to dodge main-thread stack overflow on Windows.
- Keep `pyo3` default features empty (`default = []` in `pyo3/Cargo.toml`). Only maturin enables `pyo3/extension-module` (`pyo3/pyproject.toml` `[tool.maturin]` and `[package.metadata.maturin]`). Adding `extension-module` to default features breaks `cargo test --locked --lib` linking because test executables must resolve Python symbols.

**Linting:**
- Both crate roots put this attribute on line 1, before `//!` docs:
  ```rust
  #![deny(clippy::print_stdout, clippy::print_stderr, clippy::dbg_macro)]
  ```
  (`src/lib.rs:1`, `pyo3/src/lib.rs:1`). Even when clippy runs without `-D warnings`, `println!`, `eprintln!`, and `dbg!` are hard errors in library code outside explicit allow scopes.
- CI runs clippy across three OSes (`ubuntu-latest`, `macos-latest`, `windows-latest`) with `fail-fast: false` and warnings as errors:
  - Root: `cargo clippy --locked --all-targets -- -D warnings` (job `clippy-root`).
  - Bindings: `cd pyo3 && cargo clippy --locked --all-targets -- -D warnings` (job `pyo3-build`).
- `--all-targets` lints `#[cfg(test)]` code and every integration test binary. Gate platform-specific imports and test functions with matching `#[cfg(...)]` (`#[cfg(target_os = "linux")]` for cgroup, `/proc`, and Linux-only `libc` calls in `tests/dense_memory_tests.rs:54-81` and `tests/rkdb_v3_memory_contract_tests.rs:14-20`; `#[cfg(unix)]` for pipe-signal tests in `tests/exit_codes_and_atomic_output_tests.rs`). Otherwise non-Linux `-D warnings` fails on unused imports.

**Scoped lint allow annotations (current inventory and policy):**
- Print/dbg crate-deny exceptions are deliberate and narrow:
  - `src/cli/mod.rs:1` has `#![allow(clippy::print_stdout, clippy::print_stderr, clippy::dbg_macro)]`, which covers all `src/cli/**` submodules. CLI human diagnostics, warnings, and banners belong on **stderr** via `eprintln!` inside `src/cli/`; stdout remains reserved for result data per `docs/cli-contract.md` §1. Even in `src/cli/`, never use `dbg!` in committed code.
  - `src/largek/count.rs:3` has module-level `#![allow(clippy::print_stderr)]`.
  - `src/cli/args.rs:803` puts `#[allow(clippy::print_stderr)]` on `Commands::apply_preset` for its stderr preset banner.
  - `tests/golden_generate.rs:18` allows `print_stdout, print_stderr` for the one-shot fixture generator.
  - Outside these locations, do **not** add `#[allow(clippy::print_*)]` just to print debug output; remove `println!`/`eprintln!` or convert to `log::*!` in library modules.
- Non-print clippy allows in production/binding code are rare and function-scoped (plus two legacy module allows):
  - `#[allow(clippy::too_many_arguments)]` — 15 occurrences in `src/` + `pyo3/src/`: `src/cli/commands/filter_reads.rs` (3), `src/count/external_memory.rs` (3), `src/report/svg.rs` (3), `src/profile/analysis.rs` (2), `src/report/smudgeplot.rs` (2), `src/cli/commands/fuzzy.rs` (1), `pyo3/src/algebra_py.rs` (1). One more occurs in `tests/p26_filter_kff_perf_tests.rs:89`.
  - `#[allow(clippy::type_complexity)]` on a field/signature at `src/database/format_v3.rs:2521`; `#[allow(clippy::only_used_in_recursion)]` at `src/fuzzy/wildcard.rs:239`; module `#![allow(clippy::redundant_field_names)]` at `src/database/stats.rs:14`.
- Apply this policy to new allows:
  - Put the `#[allow(...)]` on the **smallest** item (function or parameter list), never crate-wide, and write a nearby comment explaining why the signature or expression cannot be simplified without breaking FFI/format contracts.
  - Prefer parameter structs for new internal Rust APIs instead of reaching for `too_many_arguments` — use `EngineConfig`, `BinnedCliParams`, or `MergeConfig` (`src/database/merge_config.rs`) as models. Use targeted allows mainly at fixed-boundary callback/FFI signatures like `pyo3/src/algebra_py.rs:91`.
  - Use `#![allow(dead_code)]` only in shared test-helper modules (`tests/common/mod.rs`, `tests/common/temp_files.rs`) where each test binary compiles the helpers and uses a subset. Never slap `allow(dead_code)` onto production code to silence `-D warnings`; delete dead code or wire it.

**Cross-platform `cfg` conventions:**
- `cfg` gates belong on `use` statements **and** the items using them (`#[cfg(target_os = "linux")] use libc::...;` plus `#[cfg(target_os = "linux")]` functions).
- Prefer pure `std` cross-platform APIs over OS-specific crates (`std::thread::available_parallelism()` instead of adding a `num_cpus` dependency, per `pyo3/src/counter.rs:185-189`).
- Windows rename/replace cannot replace an open file. Close handles and drop duplicated handles before rename; handle `std::fs::rename` differences with `#[cfg(unix)]` / `#[cfg(windows)]` helpers (`src/io/atomic.rs:155-163`).

## Zero-C and Pure-Rust Dependency Conventions

`rustkmer` enforces a pure-Rust build policy via `scripts/ci/check_zero_c.py` (CI job `audit-gate` step `Zero-C/C++ dependency gate`, and release preflight in `.github/workflows/release.yml`). Run it locally with `python3 scripts/ci/check_zero_c.py` — it shells out to `cargo metadata --format-version 1 --filter-platform <host>` and never compiles C itself.

- **Only use the pure-Rust backends already selected in `Cargo.toml`:**
  - gzip/zlib: `flate2` with `default-features = false`, `features = ["zlib-rs", "runtime_detection"]` (pure-Rust `zlib-rs`, never `libz-sys`).
  - bzip2: `bzip2 = "0.6"` (default `libbz2-rs-sys` pure-Rust backend, never `bzip2-sys`).
  - xz/LZMA: `lzma-rust2 = "0.27"` (never `xz2`/`lzma-sys`; `lzma-rs` is also policy-banned as unmaintained).
  - zstd: `ruzstd = "0.9.1"` (pure-Rust decoder; never `zstd-sys`). Legacy `disable-zstd` feature remains declared in `Cargo.toml`.
  - System info: `sysinfo = "0.40"` (replaced C-compiling `sys-info`).
  - `libc = "0.2"` is permitted solely for pure-Rust FFI declarations against symbols already in the OS C runtime — not for compiling C code.
- **`scripts/ci/check_zero_c.py` exact rules** (mirror these when editing `Cargo.toml` or `pyo3/Cargo.toml`):
  - Traverses normal and build dependency edges from workspace roots and **excludes dev-only edges**. A new dependency's normal/build subtree must satisfy the rules below.
  - `ALLOWED_LINKS` allowlist (`scripts/ci/check_zero_c.py:28-34`):
    ```python
    ALLOWED_LINKS: dict[str, set[str]] = {
        "libc": {"c"},
        "rayon-core": {"rayon-core"},
        "pyo3": {"pyo3-python"},
        "pyo3-ffi": {"python"},
        "pyo3-build-config": {"pyo3-build-config"},
    }
    ```
    Any other package with a `links` key fails.
  - `BUILD_DRIVER_BANS` build-dependency edges are forbidden: `cc`, `cmake`, `cxx`, `cxx-build`, `autotools`, `bindgen`. (Host-filtered graph only: `walkdir` has a DragonFly-only `cc` build edge that does not resolve on host Linux/macOS/Windows.)
  - `NATIVE_OR_POLICY_CRATE_BANS` package names are forbidden in the non-dev graph **and** anywhere in both lockfiles (`Cargo.lock` and `pyo3/Cargo.lock`):
    `libz-sys`, `libz-ng-sys`, `bzip2-sys`, `lzma-sys`, `zstd-sys`, `libdeflate-sys`, `libdeflater`, `openssl-sys`, `ring`, `jemalloc-sys`, `tikv-jemalloc-sys`, `libmimalloc-sys`, `sys-info`, plus policy (non-C) bans `bincode` (archived upstream), `lzma-rs` (unmaintained), and `xz2` (C wrapper).
- **Lockfiles and offline milestone checks:** Both `Cargo.lock` and `pyo3/Cargo.lock` are git-tracked. Use `--locked` on Cargo commands and `--offline` on local prechecks (`AGENTS.md` manual section). Any dependency addition must pass `cargo metadata` lock resolution plus `python3 scripts/ci/check_zero_c.py`.
- **Version and package boundaries:** Keep versions aligned across root `Cargo.toml`, `pyo3/Cargo.toml`, `pyo3/pyproject.toml` (dynamic via maturin from `pyo3/Cargo.toml`), `packaging/bioconda/meta.yaml`, and release tags — checked by `python3 scripts/ci/check_version_sync.py --allow-missing-tag` and `check_manifest_metadata.py` in CI. Root `Cargo.toml` `include` whitelists `/src/**`, `/tests/**`, `/Cargo.toml`, `/Cargo.lock`, `/README.md`, `/LICENSE`; `.github/workflows/release.yml` also asserts packaged files never include `.planning/`, `.opencode/`, `.github/`, or `pyo3/`. Do not make packaged library code depend on files outside the published crate `include` set (dev-only integration tests that intentionally live in this repo, such as `tests/thread_pool_size_tests.rs` invoking a git-tracked script, are not part of `cargo check` during package verify).

**CJK source string-literal convention:**
- `tests/cjk_check.rs` is an integration test gate using `syn::parse_file`, `Visit::visit_lit`, and `Visit::visit_macro` token-tree recursion. It rejects Han, Hiragana, Katakana, and Hangul in string literals inside macro arguments as well as bare string literals (`tests/cjk_check.rs:25-100`).
- Exact scope: all `src/**/*.rs` **except `src/cli/`**, and `pyo3/src/**/*.rs` except filenames containing `database_backup`, `database_new_approaches`, or `stage1_fix_backup` (legacy backup filename patterns; not compiled modules). `#[doc = "..."]` doc comments and regular code comments are skipped; emoji and Latin characters are allowed.
- Keep new user-facing messages, logs, and error strings outside `src/cli/` in English (non-CJK). Do not use CJK inside `format!`, `log::*!`, or string literals to bypass translation hygiene.
- Note scanner mechanics so you neither false-positive nor rely on loopholes: `#[error("...")]` attribute token strings are not visited as `Lit::Str` or macro tokens — e.g. `src/profile/error.rs:38` currently contains Chinese inside `#[error(...)]` and escapes detection. That is an accidental blind spot, not a convention to copy: write English runtime messages in new domain error enums. Comments (including Chinese comments) are naturally discarded by `syn` and are out of scope.

## Import Organization

**Order:**
1. `std` (and `core`/`alloc` if ever needed) imports.
2. Blank line, then third-party crates (`anyhow`, `clap`, `pyo3`, `serde`, `rayon`, `tempfile`, etc.).
3. Blank line, then local crate imports: `crate::...` inside `src/`, `rustkmer::...` inside `tests/` and `pyo3/`, and `super::`/`crate::` for intra-module items.

Example from `src/io/atomic.rs` (grouping with no third-party imports):
```rust
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::ProcessingError;
```
Example from `tests/rkdb_v2_byte_identity_tests.rs:41-54` (abbreviated middle `rustkmer` lines omitted with comment):
```rust
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use anyhow::{anyhow, bail, Context, Result};
use rustkmer::database::format::{DatabaseHeader, RKDatabase};
// ... remaining rustkmer:: and sha2:: imports in the same third-party/local block ...
use sha2::{Digest, Sha256};
use tempfile::TempDir;
```
- Default `rustfmt` sorts imports within contiguous blocks (`reorder_imports = true`) but does not regroup blank-line-separated `std` and external blocks. Some older files (`pyo3/src/database.rs`) list external imports before `std`; when touching a file, normalize to `std` → external → local grouping and run `cargo fmt`.
- Prefer grouped `use rustkmer::kmer::encoding::{decode_kmer_u128, encode_kmer_bytes_u128};` over long chains of single-item lines, and import traits you call methods from (`use std::io::Write;`, `use std::fmt::Write as _;` to avoid `Write` name collision as in `tests/thread_pool_size_tests.rs:38`).

**Path Aliases:**
- No Cargo path aliases or custom `rustfmt` module path settings exist. The library crate is named `rustkmer` (`[lib] name = "rustkmer" crate-type = ["rlib"]` in `Cargo.toml`); `pyo3/Cargo.toml` depends on it via `rustkmer = { path = "..", version = "1.0.0" }` and builds `cdylib` crate `pyrustkmer`.
- Use `rustkmer::...` in integration tests and PyO3 code, `crate::...` in library modules, and avoid `extern crate` or relative `use super::super::...` chains where `crate::` is clearer.

## Error Handling

**Patterns:**

### Error taxonomy and when to use `anyhow` vs `ProcessingResult`

| Type / alias | Where defined | Use for |
|---|---|---|
| `KmerError` (`thiserror::Error` enum) | `src/error.rs:7` | Low-level typed k-mer/encoding/format/I/O causes (`InvalidKmerSize`, `SequenceTooShort`, `FileFormatError`, `FileNotFound`, `Io(#[from] io::Error)`, `InvalidArgument`, `InvalidParameters`). |
| `ProcessingError` (struct) + `ProcessingResult<T>` | `src/error.rs:61-135` | CLI-visible failures that need contextual message chaining **and/or** a specific exit code and `error_code` string. Prefer this for new library/command failures. |
| `anyhow::Result<T>` (`anyhow` 1.0) | `src/main.rs:85`, `src/cli/commands/*.rs` | Top-level command dispatch (`execute_command`) and multi-cause orchestration (`algebra.rs`, `filter.rs`, `histogram.rs`, `stats.rs`) or test functions. Keep `ProcessingError` inside the chain via `.into()` / `anyhow::anyhow!(pe)` so exit codes survive. |
| Domain error enums (`ProfileError`, `MergeError`, `SmudgeplotError`) | `src/profile/error.rs`, `src/database/merge_error.rs`, `src/smudgeplot/error.rs` | Internal domain modules; convert to `ProcessingError` with the right constructor at the CLI boundary (`src/cli/commands/profile.rs`). |

- **Rule: never convert a contract failure to a bare `anyhow!("...")`.** `src/main.rs::classify_error` falls back to exit code `1` when no typed error appears in `err.chain()`. Construct `ProcessingError::usage(...)`, `invalid_input(...)`, etc., and let `?` or `anyhow::anyhow!(...)` wrap them:
  ```rust
  // src/cli/commands/profile.rs pattern
  let usage_err = |msg: String| -> anyhow::Error { anyhow::anyhow!(ProcessingError::usage(msg)) };
  ```
- Use `ProcessingError::with_context("human action context", err)` to preserve an underlying error in the source chain (`src/error.rs:80`). `ProcessingError` implements `Display` (`message: source`) and `std::error::Error::source()` forwarding to `anyhow::Error` (`src/error.rs:135-150`), so `anyhow` chain walking and `Error: {:?}` formatting both retain causes.
- Prefer `KmerError` only for specific domain variants that `classify_error` maps (`FileNotFound`, `FileFormatError`, `InvalidKmerSize`, `InvalidArgument`, `InvalidParameters`). **Trap:** `KmerError::ProcessingError(String)` and `KmerError::Io` are not in `classify_error`'s explicit KmerError match arms — wrapping `KmerError::ProcessingError("Invalid input parameters")` in `count.rs` relies on fallback/chain inspection and yields fallback rc `1` when unclassified. Use `ProcessingError::usage` / `invalid_input` for contract exit codes 2/4.
- Similarly, `ProcessingError::new`, `with_context`, `io_error`, `database_error`, and `query_error` set `exit_code: None` (field default label `"RUNTIME_ERROR"` is internal only): `classify_error` only emits `error_code:` when `pe.exit_code()` returns `Some(code)`. An exit-`None` `ProcessingError` exits `1` **without** an `error_code:` line.

### Exit code and `error_code` contract (`docs/cli-contract.md` §2, `src/error.rs`, `src/main.rs`)

| `rc` | `error_code` on stderr | Constructor / source in code | Meaning |
|---|---|---|---|
| `0` | — | normal return / clap `--help` or `--version` | Success. |
| `1` | — (omitted) | `ProcessingError::new` / `with_context` (`exit_code = None`), unclassified `anyhow`, or fallback `(1, None, false)` in `classify_error` | Unclassified runtime failure. |
| `2` | `USAGE_ERROR` | `ProcessingError::usage`, `KmerError::{InvalidKmerSize, InvalidArgument, InvalidParameters}` | CLI usage/argument error. clap itself also exits `2` on unknown/missing/conflicting flags (`src/main.rs:11-13`). |
| `3` | `OUTPUT_EXISTS` | `ProcessingError::output_exists` | Output anti-overwrite refusal (see atomic output rules below). |
| `4` | `INPUT_INVALID` | `ProcessingError::invalid_input`, `KmerError::{FileNotFound, FileFormatError}` | Missing/corrupt/truncated input DB, invalid compressed sequence data, incompatible settings, unmet strict engine floor. |
| `5` | `OVERFLOW` | `ProcessingError::overflow` | Fail-closed numeric overflow (e.g. `u32` count overflow in merge/counting). Never saturate silently. |
| `6` | `LOW_CONFIDENCE` | `ProcessingError::low_confidence` | `profile` / `smudgeplot` model grade `low`/`degenerate` or unusable lambda; full diagnostic report is still atomically written (`src/cli/commands/profile.rs:91-93`, `src/cli/commands/smudgeplot.rs:187`). |
| `7` | `PARTIAL_FAILURE` | `ProcessingError::partial_failure` (`src/cli/commands/fuzzy.rs:401`) | Partial batch failure with complete diagnostics written (e.g. fuzzy batch without `--allow-partial`). |
| `8` | `DIAGNOSTIC_REPORT` | `ProcessingError::diagnostic_report` | Low-confidence diagnostic bundle written with `--write-low-confidence` (byte-identical bundle to `rc=6` report). |
| `141` | — (omitted, silent) | `std::io::Error` with `ErrorKind::BrokenPipe`, or chain text containing `"broken pipe"` / `"os error 32"` (`src/main.rs:40-52`) | Broken stdout pipe (`dump | head`); no error block printed on stderr. |

- **How `src/main.rs` classifies errors** (preserve this behavior when adding error types):
  1. Walk `err.chain()` for `std::io::Error` `ErrorKind::BrokenPipe` or case-insensitive `"broken pipe"` / `"os error 32"` text → return `(141, None, true)` and exit silently without `eprintln!`.
  2. Walk `err.chain()` for `ProcessingError` with `exit_code() == Some(code)` → exit `code`, print `Error: {:?}` and `error_code: <CODE>` on stderr.
  3. Walk `err.chain()` for mapped `KmerError` variants → `4` or `2` above.
  4. Fallback `(1, None, false)` → `Error: {:?}` on stderr, exit `1`.
- **stdout vs stderr contract** (`docs/cli-contract.md` §1): stdout carries result data only; warnings, progress, memory-budget summaries (`RUSTKMER_MEMORY_JSON={...}`), and errors go to stderr.

### Fail-closed arithmetic and unwrap discipline

- Because `[profile.release]` sets `overflow-checks = true`, unchecked `+` in release panics instead of wrapping. Use `checked_add`/`checked_mul`/`saturating_*` deliberately for bounds computation, and use `ProcessingError::overflow` (`rc=5`) for count overflow — never `u32` saturation (`D11`/`C6` audit defects remain locked fixed; `tests/exit_codes_and_atomic_output_tests.rs` asserts `merge_u32_overflow_returns_5_across_all_routes_without_partial_output` and `merge_exact_u32_max_sum_succeeds`).
- Propagate I/O and parse failures with `?` or `.map_err` context rather than panicking. Reserve `.expect("specific invariant")` for provable internal invariants (for example `"inner writer present before commit"` in `src/io/atomic.rs:122` or `"writing to a String is infallible"` in `tests/thread_pool_size_tests.rs:76`). Tests use `.unwrap()` / `.expect(...)` freely with descriptive context.

### PyO3 error mapping (`pyo3/src/database.rs`, `pyo3/src/counter.rs`)

- Inside `py.detach(move || ...)`, you do **not** hold the GIL and must not construct `PyErr` or Python objects (`pyo3/src/counter.rs:711-717`). Return `Result<T, String>` or a private `Send` error enum (`SaveDatabaseError` in `pyo3/src/counter.rs:719` derives `Display` with all-`String` payloads).
- Convert to Python exceptions **after** `py.detach` returns, via small mapper helpers (`pyo3/src/database.rs:353-359`, `463-469`):
  - `py_invalid(ProcessingError)` → `PyValueError` with `e.to_string()`.
  - `py_invalid_str(String)` → `PyValueError`.
  - `py_export_str(msg)` → `PyPermissionError` when message starts with `"OPEN:"` (strips prefix), otherwise `PyRuntimeError`.
  - Constructor validation maps `ProcessingError` to `PyValueError` (`pyo3/src/counter.rs:220`); wrong Python argument types raise `PyTypeError` via PyO3 extraction or explicit checks (`pyo3/tests/test_p17_contract.py` asserts both `ValueError` and `TypeError` on exact cases).
- Tests that pin Python exception messages should match exact text or a stable substring (`pytest.raises(ValueError)` / `match=` where specified); changing `Display` strings on `SaveDatabaseError` variants can break existing callers that match messages.

## Atomic File Output and Overwrite Conventions

Never write published single-file outputs directly with `File::create(dest)` or write half a multi-file report into a destination directory. Partial files on failure or pre-existing-target clobbering are tested regressions (`tests/exit_codes_and_atomic_output_tests.rs`, `tests/p18_cli_contract_tests.rs`).

### Single files: `AtomicFileWriter` (`src/io/atomic.rs`)

Use `AtomicFileWriter` (implements `std::io::Write`) with `OverwritePolicy`:

```rust
use rustkmer::io::atomic::{AtomicFileWriter, OverwritePolicy};

let mut w = AtomicFileWriter::new(dest_path, OverwritePolicy::NoClobber)?; // or with_capacity(..., LARGE_BUFFER_CAPACITY)
w.write_all(&bytes)?; // or writer.write_u32::<LittleEndian>(count)? / BufWriter-style streaming
w.commit()?;          // consumes self; flush + sync_data + close + publish
```

- **Staging location and name:** Creates a hidden sibling file `.{base_name}.tmp.{pid}.{seq}` in `dest_path.parent()` (or `.` for bare relative filenames) via `OpenOptions::create_new(true)`, retrying up to 128 `seq` values from an `AtomicU64` counter. Always stage on the **same filesystem** as `dest_path` — never stage in `/tmp` and rename across mounts.
- **Buffering:** Default `BufWriter` capacity is `64 KiB` (`BUFFER_CAPACITY`); large database streaming writers pass `LARGE_BUFFER_CAPACITY` (`16 MiB`) via `with_capacity` (`src/io/atomic.rs:28-30`). `with_capacity` clamps buffer capacity to at least 1 byte.
- **Constructor errors:**
  - Missing parent directory returns `ProcessingError::invalid_input` → `rc=4` (`INPUT_INVALID`). Create required output parents before calling `new` (report-directory writer creates `parent` with `create_dir_all`).
  - `OverwritePolicy::NoClobber` with existing `dest_path` fails immediately with `ProcessingError::output_exists` → `rc=3` (`OUTPUT_EXISTS`), leaving destination untouched.
- **Positional / `pwrite` writers:** Call `duplicate_file_handle()` after writing prefix data if you write through positional file handles. It flushes the `BufWriter` and returns a `try_clone()` file descriptor. **Drop every duplicated handle before `commit()`** — `commit` closes its own handle, and Windows cannot rename a file that still has open handles (`src/io/atomic.rs:101-119`).
- **`commit(mut self)` sequence** (`src/io/atomic.rs:121-151`):
  1. `flush()`, then `sync_data()` on the underlying file, then `drop(writer.into_inner())` to close the OS handle (Windows requirement).
  2. For `NoClobber`, publish via `fs::hard_link(&tmp_path, &dest_path)` (atomic fail-if-exists; maps `io::ErrorKind::AlreadyExists` — including a race where a competitor created `dest_path` after construction — to `ProcessingError::output_exists` / `rc=3`) followed by `fs::remove_file(&tmp_path)`. Never emulate no-clobber with check-then-rename (TOCTOU race).
  3. For `AllowOverwrite`, publish via `rename_overwrite`: Unix `fs::rename` (atomic replace); Windows removes existing `to` then renames (handles must be closed).
  4. Sets `committed = true`.
- **Uncommitted drop / error / panic unwind:** `Drop` removes the staging temp file whenever `committed == false` (`src/io/atomic.rs:188-196`). Never `std::mem::forget` or `TempDir::keep` an uncommitted writer, and never print success or return `Ok(())` before `commit()` returns.
- **Multi-file atomic publication and directory overwrite policy:** Existing users of `AtomicFileWriter` include `src/database/format.rs`, `src/database/format_v3.rs`, `src/database/jf_format.rs`, `src/database/kff_format.rs`, `src/count/sorted_write.rs`, `src/count/external_memory.rs`, `src/cli/commands/convert.rs`, `src/cli/commands/dump.rs`, and `src/algebra/exec.rs`.

### Report directories: `write_output_directory_with_policy` (`src/report/mod.rs`)

- Use `src/report/mod.rs::write_output_directory` / `write_output_directory_with_policy` for multi-file report bundles (`profile`, `smudgeplot`). It validates destination policy up front (`validate_output_directory`: missing dir created, existing empty dir reusable, non-empty dir rejected with `rc=3` unless `overwrite`), renders all files into a sibling `tempfile` directory `.rustkmer-report-*` with `sync_all` per file, `keep()`s the staging path, moves an old directory aside to a sibling `.rustkmer-report-backup-*` with rollback if publishing fails, and renames the staging dir into place.
- Low-confidence (`rc=6`) and `--write-low-confidence` (`rc=8`) report paths **also** publish complete bundles atomically through this mechanism (`docs/cli-contract.md` §2–§3, `src/cli/commands/profile.rs:85-117`). Never write partial diagnostics directly into `output` before returning `Err`.

### Per-command CLI overwrite matrix (`docs/cli-contract.md` §3)

`--overwrite` and `--no-clobber` are **not** global flags. Accepting one on a subcommand that does not define it must fail with clap `rc=2` — never add a global clap arg to make handling "easier". Match the table:

| Target / command | Default on existing target | Supported override |
|---|---|---|
| `count -o <db>`, `query -o <file>`, `algebra` | Overwrites (`AllowOverwrite`, `rc=0`) | `algebra --no-clobber` → `rc=3` |
| `convert -o <file>` | Overwrites (`rc=0`) | `convert --no-clobber` → `rc=3` |
| `histogram -o <file>` | Rejects with `rc=3` `OUTPUT_EXISTS`, original untouched | None (`--overwrite` gives clap `rc=2`) |
| `fastq-stats -o`, `lineage-audit -o` | Rejects with `rc=3` | `--overwrite` → atomic replace `rc=0` |
| `profile -o <dir>`, `smudgeplot -o <dir>` | Missing created; existing empty reusable; non-empty `rc=3` preserving files | `--overwrite` → atomic sibling-dir replacement |

Also note Python API defaults can differ from CLI defaults: Python `algebra(..., overwrite=False)` defaults to **not** overwriting even though `algebra` CLI defaults to overwriting (`docs/cli-contract.md` §6). Preserve these tested differences; verify changes against `tests/exit_codes_and_atomic_output_tests.rs` and `tests/p18_cli_contract_tests.rs`.

## Concurrency and GIL Conventions

### Rayon global pool lifecycle

- The global rayon pool initializes **once per process**; the first `rayon` query or `build_global` wins. After that, `build_global()` returns `Err` (it does not panic and does not resize the pool).
- Initialize the global pool explicitly from resolved thread settings before parallel work:
  - CLI (`src/cli/commands/count.rs:213-218`):
    ```rust
    let resolved_threads = resolve_thread_count(*threads);
    let _ = rayon::ThreadPoolBuilder::new()
        .num_threads(resolved_threads)
        .build_global();
    ```
    Deliberately discard the `Result` with `let _ =` — never `.unwrap()`, `.expect()`, or `?` on `build_global`, because tests, embedded use, or earlier commands in the same process may already have initialized it.
  - PyO3 (`PyCounter::new` in `pyo3/src/counter.rs:196-218`): attempts `build_global` and on `Err(e)` emits `log::warn!("could not configure global rayon pool (threads={}): {}", resolved_threads, e)` so restrictive cgroup/ulimit failures remain observable under `RUST_LOG=warn` without breaking the non-panicking constructor contract.
- **Thread count resolution precedence:** CLI `count` uses `--threads` > `RUSTKMER_THREADS` > `RAYON_NUM_THREADS` > `std::thread::available_parallelism()` via `resolve_thread_count` / pure helper `resolve_thread_count_from` (`src/cli/commands/count.rs:1630-1662`). `0` means auto where documented; keep values `< 1` filtered out of env parsing. Compute CPU fallback lazily with `std::thread::available_parallelism()` — **never** call `rayon::current_num_threads()` or run a rayon parallel op before `build_global`, because querying rayon eagerly initializes the default pool and silently makes `--threads` a no-op.
- **Tests of pool sizing or thread-dependent behavior must run in fresh processes.** Sequential `PyCounter(threads=1)` then `PyCounter(threads=4)` in one Python process share the first global pool; `pyo3/tests/test_save_database_byte_identity.py` launches `sys.executable -c ...` per arm, and `tests/thread_pool_size_tests.rs` spawns one `CARGO_BIN_EXE_rustkmer` child per `--threads` value. Pure precedence helpers are tested in-process via pure `resolve_thread_count_from` arguments instead of mutating process env vars.

### OS thread budget — avoid new threads in hot paths

- `tests/thread_pool_size_tests.rs` and `.planning/research/profiling/verify_threads.py` enforce exact live OS thread totals for default `rustkmer count --threads N`:
  - `N = 1` → `2` OS threads total (main thread + 1 global rayon worker; sequential counting path spawns no counting threads). Hashing overlap must also run synchronously at `N <= 1` (`src/cli/commands/count.rs:396-409`).
  - `N > 1` → `2N + 1` OS threads total: main/producer (`1`) + N persistent `CountEngine` worker threads (`std::thread::Builder` named `rustkmer-count-{worker_index}` in `src/count/engine.rs:779-781`) + N global rayon workers.
  - Both `count --threads 1` characterization (`observed == 2`) and `--threads {1, 4, 16}` standing gate (`observed == 2, 9, 33`) use **hard equality**, never `>=`. Extra OS threads, private rayon pools, or detached background threads in the default counting path can push the observed count above budget and fail the standing gate.
- **Prefer work on existing pool workers over `std::thread::spawn`:**
  - Use `rayon::par_iter`, `rayon::scope` (`normalize_dense_tables` in `src/count/engine.rs:1976` and `sort_runs_parallel` in `src/count/sorted_write.rs:135` both explicitly use `rayon::scope` on the existing global pool instead of spawning a private pool of fresh OS threads), or `rayon::spawn` for non-blocking background overlap on existing workers (input SHA-256 digest overlap in `src/cli/commands/count.rs:406` uses `rayon::spawn` + `std::sync::mpsc` and discards send errors safely with `let _ =`).
  - Keep scoped `rayon` closures non-escaping; do not spawn unbounded rayon tasks per record. Bound concurrency by worker count and buffer memory (`InFlightLimiter`, `MAX_IN_FLIGHT_KEYS`, byte budgets in `src/count/pipeline.rs` and `src/count/sorted_write.rs`).
- **Existing specialized thread/pool code is not a license to add more:**
  - `CountEngine` persistent worker pool (`src/count/engine.rs:775-812`): when spawning engine-owned threads, give them names, channel-backed error propagation, join every handle on `Drop`, and on partial spawn failure drop senders and join already-spawned workers before returning `Err` (tested by `engine_drop_joins_workers` using a `recv_timeout` watchdog so deadlock hangs fail rather than hang forever).
  - Local private rayon pools (`rayon::ThreadPoolBuilder::new().num_threads(...).build()` inside functions rather than `build_global`) exist in specialized/external-memory code (`src/count/external_memory.rs` `run_binned_fused_v2` and `run_slab_external_pass`; `src/profile/analysis.rs:827` `analyze_histogram`; `src/database/format_v3.rs:3060` `write_v3_parallel_from_sorted_ranges`, currently called by its own unit test). External budget counting also uses dedicated writer/stream OS threads (`src/count/external_memory.rs:1978-1986`). Do not route default `count` through extra private pools without checking the exact thread-count gate.
  - Always close file descriptors and bound open shard handles (`ulimit -n` defaults to `256` for real macOS users — a failure GitHub runners can mask; see Mac Studio precheck in `.planning/codebase/TESTING.md`).

### PyO3 GIL release (`py.detach`) rules

- Wrap CPU-heavy or file-I/O methods in `py.detach(move || ...)` so concurrent Python threads can run (`pyo3/src/database.rs:876-880` `query_exact`, `query_exact_batch`, `query_fuzzy`, `query_prefix`, merge, and `pyo3/src/counter.rs:399,452,518` counting/saving methods, plus `pyo3/src/algebra_py.rs:108,140`).
- Only move `Send` data into the detached closure: clone cheap handles before entering (`let reader = self.reader.clone();`), convert borrowed Python `&str` to owned `String` first (`let kmer_owned = kmer.to_owned(); let p = prefix.to_owned();`), and capture `Arc<RustPyCounter>` clones.
- Keep Python object creation (`PyDict`, `PyList`, `Py<PyAny>` dict/list insertion) on the GIL-holding thread after `py.detach` returns. Pattern: detached inner helper produces plain Rust `HashMap`/`Vec`/domain structs or `Result<_, String>`, outer wrapper builds Python objects under `py` or returns `#[pyclass]` values (`pyo3/src/database.rs:885-895` builds `HashMap<String, u64>` detached and returns it directly via PyO3 conversion).
- Do not detach trivial nanosecond/microsecond operations blindly: `pyo3/src/counter.rs:247` and `:301` note GIL release/reacquire overhead is unnecessary for sub-millisecond `add_kmer`-scale operations where keeping the GIL is simpler. Measure or follow existing per-method precedent; heavy methods should be tested with `_assert_releases_gil` (`pyo3/tests/test_v3_algebra_gil.py:38-79`), which runs a pure-Python busy-loop thread and asserts its bytecode counter advances while the Rust call runs.

## Logging

**Framework:** `log = "0.4"` with `env_logger = "0.11"` (initialized in `src/main.rs:86` via `env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init()`); `indicatif = "0.18"` for progress bars in `Cargo.toml`.

**Patterns:**
- Use `log::error!`, `log::warn!`, `log::info!`, `log::debug!` in core library modules and PyO3 background/config code (for example `pyo3/src/counter.rs:213` logs rayon pool `build_global` failure at `warn`). Never use `println!` or `dbg!` for logging.
- Inside `src/cli/` (covered by the module print allow), human progress and diagnostic messages use `eprintln!` (for example discovered-file summaries in `src/cli/commands/count.rs:375-383`). Never write diagnostics to stdout.
- Progress bars from `indicatif` must write to stderr and stay hidden or concise when quiet/non-interactive flags require it — never interleave bar drawing with result rows on stdout.
- Logging from parallel rayon workers is allowed for summary diagnostics (`merge_prefix_buckets` logs from workers; `tests/consistency_tests.rs` has a backstop test ensuring parallel `log::info!`/`warn!`/`error!` do not corrupt merged k-mer counts). Keep per-k-mer hot-loop logging out of inner loops (batch warnings by 4096 records as `DEFAULT_RECORDS_PER_WARNING_BATCH` in `src/count/engine.rs` does).
- Remember `tests/cjk_check.rs` recursively scans `log::*!` macro token trees outside `src/cli/` — write log format strings in English (non-CJK) there.

## Comments

**When to Comment:**
- Start every module with a `//!` doc block stating its responsibility and key invariants; include requirement/decision IDs when they explain non-obvious constraints (`//! Covers **MERGE-03** ... decision **D-06**` in `src/database/temp_lifecycle.rs:1-8`, `//! DENSE-02 ...` in `tests/rkdb_v2_byte_identity_tests.rs:1`).
- Explain **why**, not what the next line obviously does: first-call-wins global rayon pitfalls, Windows handle-close-before-rename constraints, hard-link atomic no-clobber semantics, cross-platform filesystem quirks, and fixture non-regeneration rules (`tests/golden_sha256_tests.rs:1-45`).
- Reference paired files when duplicating a fixed contract literal — e.g. `GOLDEN_INPUT` comments state `MUST match tests/golden_generate.rs` in `tests/rkdb_v2_byte_identity_tests.rs` and `pyo3/tests/test_save_database_byte_identity.py`, and `MERGE_TEMP_PREFIX` docs state the startup sweep's selector depends on it (`src/database/temp_lifecycle.rs:44-50`).
- Every new `unsafe { ... }` block must carry an adjacent `// SAFETY:` comment stating the exact pointer/alignment/aliasing/lifetime invariants. `src/` and `pyo3/src/` currently have 38 `unsafe {` blocks and 27 `// SAFETY:` comments — close that gap on code you touch rather than adding more unjustified unsafe.
- Write comments in clear technical English (CJK in code comments is ignored by `tests/cjk_check.rs` but English is the codebase norm). Never leave stale comments contradicting code — fix the comment in the same edit when changing behavior. Example of staleness to fix rather than imitate: `src/database/temp_lifecycle.rs:20` still states release sets `panic = "abort"`, whereas current `Cargo.toml` keeps `panic = "unwind"` and `src/lib.rs` has `compile_error!` on abort.

**JSDoc/TSDoc (Rustdoc / PyO3 docstrings):**
- Use `///` rustdoc on public structs, enums, functions, and methods, with standard section headers used in this repo: `# Arguments`, `# Returns`, `# Errors`, `# Examples` (and `# Raises` on PyO3 methods so Python `help()` lists `ValueError`/`TypeError` — see `pyo3/src/counter.rs:228-236`). `CONTRIBUTING.md` states public items should carry `///` docs, though no `#![warn(missing_docs)]` lint enforces it mechanically — follow it for all new public items.
- Rustdoc links to sibling items use intra-doc link brackets with backticked labels — e.g. ``[`Self::commit`]`` and ``[`create_merge_temp_subdir`]`` — rather than bare function names where links help navigation.
- Keep doctests compiling. Two runnable examples currently exist (`src/database/format.rs:763` and `src/fuzzy/mod.rs:15`); mark examples needing external files with fence attribute `rust,ignore` (`src/lib.rs` header example is `rust,ignore`). Doctests run under `cargo test`.

## Function Design

**Size:**
- New functions should do one cohesive job and stay small enough to unit-test without a full pipeline. Legacy files contain very large functions (`src/cli/commands/count.rs`, `src/count/external_memory.rs`, `src/database/format_v3.rs` are multi-thousand-line modules) — extract new branches into named helpers instead of appending another 200-line block to an existing function.
- Separate pure logic from I/O and side effects so tests can exercise it in-process without subprocesses or environment mutation: `resolve_thread_count_from` vs `resolve_thread_count` (`src/cli/commands/count.rs`), `evaluate_metadata` vs `run_for_manifest` (`scripts/ci/check_zero_c.py`), and `query_result_inner` vs `PyDatabase::query_exact` (`pyo3/src/database.rs:552` vs `:875`). Pure helpers also prevent parallel-test races on process-global env vars.

**Parameters:**
- Pass `&Path` / `&[u8]` / `&str` by reference in library code rather than `String`/`Vec` where ownership is not transferred; format paths with `path.display()` in error messages (`src/io/atomic.rs:56`).
- Use `impl Into<String>` for message/error constructors (`ProcessingError::new`, `usage`, `output_exists` in `src/error.rs`) so both `&str` and `String` callers compile without allocation friction at the signature level.
- Avoid `&mut self` on chainable configuration when returning `Self` by value is clearer (`ProcessingError::with_exit_code(mut self, ...) -> Self`); use `&mut self` for stateful writers (`AtomicFileWriter::duplicate_file_handle`, `std::io::Write`).
- For PyO3 optional/defaulted arguments, use explicit `#[pyo3(signature = (limit=None, offset=0))]` or `#[pyo3(signature = (pattern, max_mutations=0))]` (`pyo3/src/database.rs:870,921`) so Python keyword defaults match documented API signatures.
- Define clap flags once in the appropriate args module (`src/cli/args.rs` `Args`/`Commands` and `src/cli/commands/args.rs` subcommand structs) and share value parsers/constants from `src/cli/common_args.rs`. Keep short-option collisions in mind (`docs/cli-contract.md` §7: `-L`, `-t`, `-p`, `-i`, `-s`, `-b`, `-f` mean different things across subcommands — never "harmonize" them blindly; tests pin per-subcommand short flags). Presets (`--preset`) apply after parsing and before dispatch, filling only unset fields (`Commands::apply_preset` in `src/cli/args.rs`); explicit flags always win.

**Return Values:**
- Return `ProcessingResult<T>` (`Result<T, ProcessingError>`) or a domain-specific `Result<T, DomainError>` for fallible library functions — never return magic negative integers or `0`/`-1` codes in library APIs. Attach process exit codes only through `ProcessingError`.
- Use `Option<T>` for genuinely absent optional values (e.g. `pe.exit_code() -> Option<i32>`) and `Result` for failures.
- Return sorted vectors or canonical key types where output determinism is part of the API; document sorting and key/count semantics explicitly (example: `tests/rkdb_v2_byte_identity_tests.rs` pins that v2 header `total_kmers` is the record count, not sum of counts).

## Module Design

**Exports:**
- `src/lib.rs` declares public domain modules (`pub mod algebra; pub mod cli; ...`) and selectively re-exports the top-level convenience surface only:
  ```rust
  pub use error::{KmerError, ProcessingError, ProcessingResult};
  pub use hash::KmerCounter;
  ```
- Keep domain types reachable via module paths (`rustkmer::io::atomic::{AtomicFileWriter, OverwritePolicy}`, `rustkmer::database::MergeConfig`) without re-exporting every internal helper at crate root. Add a root `pub use` only for core public API types you intend to commit to.
- Prefer `pub(crate)` for cross-module helpers used inside the crate but not part of the external library API (`pub(crate) fn resolve_thread_count` in `src/cli/commands/count.rs`, `pub(crate) fn build_merge_op_expr` in `src/cli/commands/algebra.rs`), and plain private `fn` for module-internal helpers.

**Barrel Files:**
- `src/cli/commands/mod.rs` is a clean barrel: doc comment plus explicit `pub mod ...;` declarations for each subcommand module, with implementations in their own files (`count.rs`, `convert.rs`, etc.). Do not put command logic inside `mod.rs`.
- Re-export curated names from `mod.rs` when a submodule's items form one coherent public module (`tests/common/mod.rs` uses `mod factories; pub use factories::*;`). Avoid wide `pub use crate::...::*;` re-exports in production code — the one existing production glob bridge is `src/cli/commands/args.rs:5` (`pub use crate::cli::args::*;`), kept for argument type compatibility; add new exports explicitly instead of adding more globs.
- **PyO3 module registration (`pyo3/src/lib.rs`):** `pyo3/src` modules are private `mod ...;` declarations with curated `pub use` of exported `Py*` types. `#[pymodule] fn pyrustkmer(m: &Bound<'_, PyModule>) -> PyResult<()>` must register every new class via `m.add_class::<T>()?`, every new module-level function via `m.add_function(wrap_pyfunction!(path::func, m)?)?`, and the module exposes `m.add("__version__", env!("CARGO_PKG_VERSION"))?` as a stale-extension tripwire (`pyo3/tests/test_version.py`, `pyo3/tests/test_p17_contract.py`). Expose Python-callable methods inside `#[pymethods]` only — never expose private helpers named `*_impl` or test-only functions in production modules (the panic test's `__test_only_trigger_panic` lives inside `#[cfg(test)] mod panic_unwind_tests` in `pyo3/src/lib.rs` and is never registered on the real module).

---

*Convention analysis: 2026-12-30*
