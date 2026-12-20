---
last_mapped_commit: acd9989c42efcd49e9e60cbcc2325f60bdb6247b
last_mapped_at: 2026-12-20
---
<!-- refreshed: 2026-12-20 -->
# Technology Stack

**Analysis Date:** 2026-12-20

## Languages

**Primary:**
- **Rust, 2021 edition** - Implements the `rustkmer` library and CLI in `src/`, the native analysis/reporting modules in `src/profile/`, `src/smudgeplot/`, and `src/report/`, and the `pyrustkmer` extension in `pyo3/src/`. Package and target declarations live in `Cargo.toml` and `pyo3/Cargo.toml`.
- **Python 3.11+** - Packages and tests the PyO3 extension through `pyo3/pyproject.toml` and `pyo3/tests/`; supplies examples and development-only fixture oracles under `examples/`, `docs/examples/`, and `tests/fixtures/`.

**Secondary:**
- **Bash** - Provides version, build, test, and benchmark helpers in `scripts/`, `pyo3/build_with_python.sh`, and `docs/quick_build.sh`. Several helpers contain machine-specific paths; prefer the Cargo/Maturin commands below for portable work.
- **YAML and Markdown** - Define GitHub Actions in `.github/workflows/`, pre-commit hooks in `.pre-commit-config.yaml`, and MkDocs sites in `mkdocs.yml`, `docs/mkdocs.yml`, and `docs/`.
- **TOML** - Defines Rust/Python builds and the optional library configuration format in `Cargo.toml`, `pyo3/Cargo.toml`, `pyo3/pyproject.toml`, `.cargo/config.toml`, and `src/config/manager.rs`.

## Runtime

**Environment:**
- **Rust stable; Rust 1.80+ is the documented floor** - `README.md` and `docs/DEVELOPMENT.md` document 1.80+, while `.github/workflows/ci.yml` installs floating stable. `Cargo.toml` has no `rust-version`, and no `rust-toolchain` file is present, so the minimum is not enforced by Cargo.
- **Native CLI and `rlib`** - `Cargo.toml` builds `src/main.rs` as `rustkmer` and `src/lib.rs` as an `rlib`. The CLI is synchronous and uses Rayon worker threads; it does not require Python or an async/server runtime.
- **CPython 3.11+ native extension** - `pyo3/pyproject.toml` declares `requires-python = ">=3.11"`; `pyo3/Cargo.toml` builds a `cdylib` named `pyrustkmer`. CI selects Python 3.11 in `.github/workflows/ci.yml`.
- **In-process parallelism** - Rayon configuration is explicit in `src/cli/commands/count.rs`, `src/cli/commands/merge.rs`, and `pyo3/src/counter.rs`. `PyCounter(threads=None)` uses `std::thread::available_parallelism()` in `pyo3/src/counter.rs`.

Use the two Cargo packages independently; no Cargo workspace is declared in `Cargo.toml` or `pyo3/Cargo.toml`:

```bash
cargo build --release                 # root CLI + rlib, from Cargo.toml
cargo test                            # root Rust tests
cd pyo3 && cargo clippy --all-targets -- -D warnings
cd pyo3 && maturin build --release   # Python extension; see packaging caveat below
```

**Package Manager:**
- **Cargo** - Manages Rust dependencies separately through `Cargo.toml` and `pyo3/Cargo.toml`; `rustkmer-pyo3` consumes the root crate with `rustkmer = { path = ".." }` in `pyo3/Cargo.toml`.
- **pip + Maturin** - `pyo3/pyproject.toml` uses the `maturin` build backend with `maturin>=1.0,<2.0`; runtime Python dependency resolution is not locked.
- **Lockfile: present locally, not tracked** - `Cargo.lock` and `pyo3/Cargo.lock` exist in the working tree, but `.gitignore` excludes `Cargo.lock` recursively and `git status --ignored` marks both files ignored. A fresh CI checkout therefore resolves versions from manifest requirements; cache keys using `hashFiles('Cargo.lock')` in `.github/workflows/ci.yml` cannot provide lockfile-pinned reproducibility.

Versions below are **manifest requirements**, not guaranteed lockfile resolutions.

## Frameworks

**Core:**
- **Clap 4.5.53 (`derive`)** - Declares and dispatches all CLI commands through `src/cli/args.rs` and `src/main.rs`.
- **PyO3 0.27.2 + Maturin** - Exposes `PyCounter`, `PyDatabase`, fuzzy/prefix query types, results, and errors from `pyo3/src/lib.rs`; packaging configuration is split across `pyo3/Cargo.toml` and `pyo3/pyproject.toml`.
- **Rust-bio 2.0** - Parses FASTA/FASTQ records in `src/io/fasta.rs`, `src/io/fastq.rs`, and `src/cli/commands/fastq_stats.rs`.
- **Rayon 1.8 + DashMap 6.2.1** - Supplies parallel counting and concurrent sharded storage in `src/hash/` and `src/cli/commands/count.rs`; the binding declares Rayon directly in `pyo3/Cargo.toml`.
- **Serde 1.0.228 / Serde JSON 1.0.145** - Serializes configuration, database metadata, JSON reports, and binding results; see `src/config/manager.rs`, `src/database/format.rs`, `src/report/`, and `pyo3/src/database.rs`.
- **Native analysis/reporting, not an external workflow framework** - Genome profile and Smudgeplot algorithms are Rust modules in `src/profile/` and `src/smudgeplot/`; deterministic JSON/text/SVG output is implemented in `src/report/`.

**Testing:**
- **Rust built-in test harness** - Runs unit tests in `src/` and integration/property/CLI tests in `tests/` with `cargo test`; this is the root CI test command in `.github/workflows/ci.yml`.
- **Proptest 1.5** - Supports property tests under `tests/property/`; declared in `Cargo.toml`.
- **Criterion 0.5 (`html_reports`)** - Declared for benchmarks in `Cargo.toml`, but its only `[[bench]]` target is commented out and `benches/` is absent/ignored. Treat `cargo bench --bench python_cli_comparison` as unconfigured until a target is restored.
- **pytest 7+ / pytest-cov 4+ / pytest-benchmark 4+** - Configured in `pyo3/pyproject.toml` for `pyo3/tests/`; default addopts require 80% coverage and produce terminal, HTML, and XML reports. `.github/workflows/ci.yml` builds the extension but has no pytest job.
- **rand 0.8 / rand_chacha 0.3** - Provide deterministic test data generation from `Cargo.toml` for Rust tests.
- **syn 2.0 / proc-macro2 1.0** - Support source-tree lint tests such as `tests/cjk_check.rs`; both are dev-only dependencies in `Cargo.toml`.

**Build/Dev:**
- **Cargo, rustfmt, Clippy** - Canonical build, format, and lint tools; run `cargo fmt --all --check` and `cargo clippy --all-targets -- -D warnings` as in `.github/workflows/ci.yml`. No custom `rustfmt.toml` or `clippy.toml` is present.
- **Maturin >=1,<2** - Builds wheels/sdists from `pyo3/` using `pyo3/pyproject.toml`; `pyo3/build.rs` also watches `PYO3_BUILD_CONFIG` for rebuilds.
- **Black, isort, pydocstyle, docformatter** - Hook versions are pinned in `.pre-commit-config.yaml`; Black and mypy settings also live in `pyo3/pyproject.toml`. Python hook file patterns target the absent `python/` tree, not the live `pyo3/tests/` or other Python trees, so run those tools explicitly on edited files outside that configured scope.
- **flake8 6+ and mypy 1+** - Declared in the `dev` extra in `pyo3/pyproject.toml`; they are not root CI gates in `.github/workflows/ci.yml`.
- **MkDocs Material** - Two site configurations exist: `mkdocs.yml` and `docs/mkdocs.yml`. The automated build enters `docs/` in `.github/workflows/docs.yml`, making `docs/mkdocs.yml` the workflow-relevant configuration. `docs/requirements.txt` is referenced but absent, so install/version pinning must be repaired before relying on that workflow.
- **Sphinx 5+ / sphinx-rtd-theme / sphinx-autoapi** - Optional `docs` extra in `pyo3/pyproject.toml`; no Sphinx CI job is present in `.github/workflows/`.
- **Version helper** - `scripts/sync_versions.sh` compares `Cargo.toml` with `pyo3/Cargo.toml` and `pyo3/pyproject.toml`; its BSD-style `sed -i ''` update command is macOS-specific.
- **Standalone debug manifest** - `tools/Cargo.toml` declares three binaries but `tools/` contains none of their declared `.rs` files; do not treat that package as buildable in the live tree.

## Key Dependencies

**Critical:**
- **`anyhow` 1.0 / `thiserror` 2.0.17** - Application error context and typed library errors in `src/main.rs`, `src/error.rs`, and command modules under `src/cli/commands/`; declared in `Cargo.toml`.
- **`memmap2` 0.9** - Memory-mapped local database/file access in `src/io/mmap.rs` and database loading paths under `src/database/`; also declared by `pyo3/Cargo.toml`.
- **`hashbrown` 0.14 / `ahash` 0.8 / `parking_lot` 0.12** - Hashing, map storage, and synchronization for core data structures in `src/hash/`, `src/config/`, and `src/database/`; requirements are in `Cargo.toml`.
- **`byteorder` 1.5 / `bincode` 1.3 / `csv` 1.3 / `toml` 0.8** - Little-endian RKDB I/O, binary serialization, delimited exports, and TOML configuration in `src/database/format.rs`, `src/output/`, `src/cli/commands/stats.rs`, and `src/config/manager.rs`.
- **`flate2` 1.0 (`zlib`, default features off) / `bzip2` 0.4 / `xz2` 0.1** - Extension-selected gzip, bzip2, and xz decoding in `src/io/fastq.rs`; the same decoder family is declared for Python parity in `pyo3/Cargo.toml`.
- **`tempfile` 3.12** - Production merge temporary directories in `src/database/temp_lifecycle.rs` and no-clobber/atomic report publication in `src/report/mod.rs`, `src/cli/commands/histogram.rs`, and `src/cli/commands/fastq_stats.rs`.
- **`numpy` >=1.21** - Sole declared Python runtime dependency in `pyo3/pyproject.toml`; the Rust extension itself is built by PyO3/Maturin.

**Infrastructure:**
- **`smallvec` 1.13 / `itertools` 0.14 / `walkdir` 2.4** - Small-buffer optimization, iterator composition, and recursive file discovery in core/query code and `src/io/discovery.rs`; declared in `Cargo.toml`.
- **`tdigest` 0.2** - Streaming quantile estimation for database statistics in `src/database/stats.rs`; declared in `Cargo.toml`.
- **`indicatif` 0.17 / `inquire` 0.7** - CLI progress bars and interactive selection in `src/database/format.rs` and query/command code under `src/cli/`; declared in `Cargo.toml`.
- **`sha2` 0.10** - SHA-256 input provenance in `src/report/mod.rs`; this is integrity metadata, not encryption or a secret store.
- **`chrono` 0.4 (`serde`) / `sys-info` 0.9** - Serializable timestamps and host information for metadata/statistics; declared in `Cargo.toml` and used under `src/database/` and `src/core/`.
- **`log` 0.4 / `env_logger` 0.11** - Library logging facade and CLI logger initialization in `src/main.rs`; `pyo3/Cargo.toml` declares only `log`, not `env_logger`.
- **Example-only Python libraries** - `pyfastx` and `tqdm` appear in `examples/application/`; Biopython, pandas, NumPy, matplotlib, and seaborn appear in `docs/examples/python/`. Except NumPy, these are not declared runtime dependencies in `pyo3/pyproject.toml`; install them separately only when running the corresponding examples.

## Configuration

**Environment:**
- **CLI flags are the primary interface** - Command schemas and defaults live in `src/cli/args.rs`; dispatch lives in `src/main.rs`. No environment variable or configuration file is required.
- **Logging** - `RUST_LOG` controls `env_logger`, with default filter `info`, in `src/main.rs`. Library code emits through `log` but does not initialize a global logger itself; see `src/lib.rs` and `src/database/format.rs`.
- **Count threads** - `src/cli/commands/count.rs` resolves `--threads` > `RUSTKMER_THREADS` > `RAYON_NUM_THREADS` > Rayon’s current pool size; malformed or zero environment values fall through.
- **Merge threads** - `src/cli/commands/merge.rs` uses positive `--num-threads`, otherwise reads `RAYON_NUM_THREADS`; it does not directly read `RUSTKMER_THREADS`.
- **Python threads** - Pass `threads=` to `PyCounter` in `pyo3/src/counter.rs`; `None` selects available parallelism. Do not assume the CLI’s `RUSTKMER_THREADS` chain configures the binding.
- **Library-only TOML configuration** - `ConfigManager` in `src/config/manager.rs` searches `./.rustkmerrc`, `$HOME/.rustkmerrc`, then `$XDG_CONFIG_HOME/rustkmer/.rustkmerrc`, merges defaults < file < `RUSTKMER_*` overrides, and validates the result. `src/main.rs` never constructs or loads `ConfigManager`, so these settings do not implicitly configure the CLI.
- **Supported library override names** - `src/config/manager.rs` reads `RUSTKMER_MEMORY_LIMIT`, `RUSTKMER_MMAP_THRESHOLD`, `RUSTKMER_PAGE_SIZE`, `RUSTKMER_ADAPTIVE`, `RUSTKMER_FORCE_MMAP`, `RUSTKMER_DEFAULT_K`, `RUSTKMER_CANONICAL`, `RUSTKMER_THREADS`, `RUSTKMER_HASH_SIZE`, `RUSTKMER_SORT_OUTPUT`, `RUSTKMER_MIN_COUNT`, `RUSTKMER_MAX_COUNT`, `RUSTKMER_PROGRESS`, `RUSTKMER_FORMAT`, `RUSTKMER_TIMESTAMPS`, `RUSTKMER_STATISTICS`, `RUSTKMER_VERBOSE`, `RUSTKMER_QUIET`, `RUSTKMER_LOG_LEVEL`, `RUSTKMER_LOG_FILE`, and `RUSTKMER_STRUCTURED` only when the library configuration API is invoked.
- **Build-time Python selection** - Use `PYO3_PYTHON` with PyO3/Maturin and expect `PYO3_BUILD_CONFIG` changes to trigger rebuilds through `pyo3/build.rs`. `PYTHON_LIB_DIR` appears only as a suggestion in comments in `.cargo/config.toml`; that file does not consume it automatically.

A minimal embedding-only `.rustkmerrc` supported by `src/config/manager.rs` is:

```toml
[kmer_counting]
default_k = 31
canonical = true
threads = 0

[output]
format = "text"
verbose = false
```

**Build:**
- **Root crate** - `Cargo.toml` defines the `rlib`/binary, dependencies, empty default features, optional `profiling` and `disable-zstd` features, and release `lto = true`, `codegen-units = 1`, `panic = "abort"`. `profiling` gates in-process metrics in `src/core/monitoring.rs`; `disable-zstd` has no live source reference outside its declaration.
- **Python crate/package** - `pyo3/Cargo.toml` defines the `cdylib`, `extension-module` feature, and optimized release profile; `pyo3/pyproject.toml` defines Maturin, Python metadata, test/coverage, Black, and mypy settings.
- **Target/linker settings** - `.cargo/config.toml` contains empty rustflags arrays for macOS targets and commented Linux linker examples; Maturin/PyO3 owns normal Python extension linking.
- **Packaging caveat** - Both `pyo3/Cargo.toml` and `pyo3/pyproject.toml` set `python-source = "."` and `module-name = "pyrustkmer"`, but the expected `pyo3/pyrustkmer/` Python source directory is absent. `.planning/STATE.md` records Maturin refusal for this configuration; repair and exercise the wheel build before treating `.github/workflows/ci.yml` wheel artifacts as usable.
- **Portable build path** - Prefer Maturin from `pyo3/` over `pyo3/build_with_python.sh` and `scripts/test_current.sh`/`scripts/test_all_envs.sh`: those helpers hard-code `/usr/bin/python3`, user-specific absolute paths, macOS linker flags, or the import name `rustkmer_pyo3`, while `pyo3/src/lib.rs` exports `pyrustkmer`.

## Platform Requirements

**Development:**
- Install stable Rust/Cargo, a C compiler and linker for native compression dependencies, and Git; follow `docs/DEVELOPMENT.md` and build with `Cargo.toml`. Linux and macOS are exercised by `.github/workflows/ci.yml`; Windows is mentioned in `README.md` but has no CI coverage.
- For bindings, install CPython 3.11+ and Maturin >=1,<2 in a virtual environment as declared by `pyo3/pyproject.toml`; select the intended interpreter with `PYO3_PYTHON` when multiple interpreters exist.
- Provide writable input/output locations and temporary storage. Merge temporary files default to `std::env::temp_dir()` in `src/database/merge_config.rs`; override per operation with `--temp-dir` from `src/cli/args.rs` when capacity or isolation matters.
- Do not rely on the machine-specific shell helpers in `scripts/` or `pyo3/build_with_python.sh` without adapting their absolute paths and platform flags.

**Production:**
- Deploy a native `target/release/rustkmer` executable, embed the root `rlib`, or install a `pyrustkmer` wheel built from `pyo3/`; no daemon, HTTP server, container runtime, external database, or cloud service is required by `src/main.rs`, `Cargo.toml`, or `pyo3/Cargo.toml`.
- Use local filesystem capacity appropriate for FASTA/FASTQ, RKDB, report, and merge-temp data in `src/io/`, `src/database/`, and `src/report/`. No fixed memory/disk minimum is enforced by the manifests.
- Set `rustkmer merge --max-memory` explicitly for predictable operation. `src/database/merge_config.rs` derives its default from 50% of `/proc/meminfo` on Unix when available and otherwise falls back to 32 GiB; the fallback is not a portability guarantee.
- The release profiles in `Cargo.toml` and `pyo3/Cargo.toml` favor optimized native artifacts (`lto`, one codegen unit, abort on panic). Distribute a wheel matching the target OS/architecture and CPython ABI rather than treating the extension as pure Python.

---

*Stack analysis: 2026-12-20*
