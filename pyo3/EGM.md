# pyrustkmer PyO3 Binding Blueprint

## System Overview

`pyo3/` builds the `pyrustkmer` Python extension (crate `rustkmer-pyo3`, `cdylib`, maturin-built): thin PyO3 wrappers over the `rustkmer` core crate (path dependency `..`). It reuses the core counting, querying, and set-algebra engines rather than reimplementing them; heavy work runs GIL-released via `py.detach`, and Rust errors map to precise Python exceptions. The import module is `pyrustkmer` (the distribution name is `rustkmer`).

## Local Interface & Invariants

Direct files in `pyo3/` (manifests and build scripts):

- `[pyo3/build.rs:main]` emits `cargo:rerun-if-env-changed=PYO3_BUILD_CONFIG` and unconditionally calls `pyo3_build_config::add_extension_module_link_args()` (macOS `-undefined dynamic_lookup` cdylib link args that pyo3 0.27+ no longer emits automatically).
- `[pyo3/build_with_python.sh]` developer convenience build: queries `python3` sysconfig, exports `PYO3_PYTHON`, runs `cargo clean` + `cargo build`, smoke-imports under a hardcoded macOS `PYTHONPATH` (uses the stale name `rustkmer_pyo3`; the actual cdylib module is `pyrustkmer`).
- `[pyo3/Cargo.toml:lib]` `[lib] name = "pyrustkmer"`, `crate-type = ["cdylib"]`; deps pyo3 0.30.1, `rustkmer` path `..`; `[features] extension-module`; release profile keeps `panic=unwind`.
- `[pyo3/pyproject.toml:tool.maturin]` maturin backend, `module-name = "pyrustkmer"`, `features = ["pyo3/extension-module"]`, `python-source` deliberately unset (pure-Rust layout); `[tool.pytest.ini_options] testpaths = ["tests"]`.

Invariants:
- `build.rs` link-arg emission must stay unconditional (gating on the cargo feature would leave the manual-build path unfixed) (`[pyo3/build.rs:main]`).
- Maturin layout must remain pure-Rust (no `python-source`); setting it makes maturin validate a mixed layout that does not exist and refuse to build (`[pyo3/pyproject.toml:tool.maturin]`).
- Release profile keeps `panic=unwind` so PyO3 raises `PanicException` instead of aborting the interpreter (`[pyo3/Cargo.toml:profile.release]`).

Side Effects:
- `build.rs` emits cargo directives affecting only this crate's cdylib link step (`[pyo3/build.rs:main]`).
- `build_with_python.sh` runs `cargo clean` (deletes `target/`) and `cargo build`; env exports are process-local; hardcoded macOS path and stale import name make it developer-machine-specific (`[pyo3/build_with_python.sh]`).

## Subdirectories & System Boundaries

- `src`: [./src/EGM.md](./src/EGM.md) — PyO3 wrappers: `PyCounter`, `PyDatabase`, `PyFuzzyQuery`, `PyPrefixQuery`, `PyExtendedPrefixQuery`, `PyFormatter`, `LoadMode`, `RustKmerError`, result/stats payload types, and module-level `algebra`/`filter_expr`/`algebra_similarity`; GIL-release via `py.detach`; exception mapping.
- `tests`: pytest binding suite (test-only; not contracted). Run with `python -m pytest tests/`.

## Global Invariants

- All heavy operations run in `py.detach` closures capturing only owned `Send` types; detached bodies return `String`/private `Send` enums mapped to `PyErr` after GIL reacquisition (`[pyo3/src/counter.rs:add_from_fasta]`, `[pyo3/src/algebra_py.rs:py_algebra_err]`).
- `k ∈ 1..=64` and `threads >= 1` validated before counter construction; skip-N windows (non-ACGT bytes never counted); `format_version ∈ {2,3}` at save/merge/algebra output (`[pyo3/src/counter.rs:PyCounter::new]`, `[pyo3/src/algebra_py.rs:output_config]`).
- Algebra `overwrite=False` → `OverwritePolicy::NoClobber`; existing destination → `FileExistsError` via exit-code-3 mapping (`[pyo3/src/algebra_py.rs:py_algebra_err]`).
- `panic=unwind` mandatory: `compile_error!` under `cfg(panic="abort")` (`[pyo3/src/lib.rs:compile_error]`).
- All `LoadMode`s delegate to one `Arc<DatabaseReader>`; mode changes residency, not results (`[pyo3/src/database.rs:PyDatabase]`).

## Global Side Effects

- Disk reads: FASTA/FASTQ (incl. `.gz`/`.bz2`/`.xz` via core), `.rkdb` open/mmap via `DatabaseReader` (`[pyo3/src/counter.rs:count_file_into_counter]`, `[pyo3/src/database.rs:is_v3_rkdb_file]`).
- Disk writes: `save_database` (v2 truncate/overwrite, v3 atomic staging), merge outputs, TSV/JSON/CSV exports, atomic algebra/filter `.rkdb` writes (`[pyo3/src/counter.rs:save_database_on_counter]`, `[pyo3/src/algebra_py.rs:algebra]`).
- Temp files `pyrustkmer-merge-v2in-{pid}-{seq}.rkdb` during v2 merge of v3 inputs, removed by `TempFileCleanup::drop` on all exit paths (`[pyo3/src/database.rs:run_py_merge]`).
- Process-global rayon pool installed once via `build_global`; Python-visible `warnings.warn` (`force_lazy_mode`) and export `progress_callback`; no network calls (`[pyo3/src/counter.rs:PyCounter::new]`, `[pyo3/src/database.rs:force_lazy_mode]`).

## System Verification

- Run: `cargo test --offline --locked` (Rust core) and `cd pyo3 && pytest` (bindings)
