---
last_mapped_commit: 7703aabaf15fbd85fdb013af583fd5c8f3743ec5
last_mapped_at: 2026-12-30
---
# Technology Stack

**Analysis Date:** 2026-12-30

> **Source-of-truth rule:** versions below come from `Cargo.toml`, `pyo3/Cargo.toml`, `Cargo.lock`, `pyo3/pyproject.toml`, and `.github/workflows/*.yml` at HEAD (`7703aab`). Several older docs/comments still state older floors — prefer the manifests over `AGENTS.md` ("Rust 1.82+ / Python 3.11+ via PyO3 0.27.2"), `docs/getting-started/index.md` ("Rust 1.82+ / Python 3.11+"), and the `pyo3 0.27` comment in `pyo3/build.rs`.

## Languages

**Primary:**
- Rust, edition `2021`, MSRV `rust-version = "1.87"` in `Cargo.toml:5` and `pyo3/Cargo.toml:5`. Core library, CLI binary, counting engine, formats, and PyO3 extension live in `src/` and `pyo3/src/`.

**Secondary:**
- Python (stdlib-heavy harness/gate scripts and pytest suites) in `scripts/` and `pyo3/tests/`. `pyo3/pyproject.toml` sets `requires-python = ">=3.10"` with classifiers `3.10`–`3.14`; CI runs pytest and gate jobs on `'3.11'` (`actions/setup-python@v5`), and `.github/workflows/release.yml` builds wheels for CPython `'3.10'`–`'3.14'`. Docs claiming Python 3.11+ are stale relative to `pyo3/pyproject.toml`.
- Shell (`bash`/`sh`) for CI helpers (`scripts/ci/pyo3_rust_coverage.sh`, `scripts/sync_versions.sh`, `pyo3/build_with_python.sh`) and example workflows (`examples/bash/`). Note `pyo3/build_with_python.sh` contains hardcoded legacy paths (`/Users/forrest/...`, `import rustkmer_pyo3`) — use `maturin build` instead.
- Groovy (Nextflow DSL) in `examples/nextflow/main.nf` and `modules/local/rustkmer_*/main.nf`; Snakemake Python DSL in `examples/snakemake/Snakefile`; YAML for conda (`packaging/bioconda/meta.yaml`) and GitHub Actions (`.github/workflows/*.yml`).

## Runtime

**Environment:**
- Native compiled Rust binary `rustkmer` (`[[bin]]` path `src/main.rs` in `Cargo.toml`) and library crate `rustkmer` (`crate-type = ["rlib"]`, `src/lib.rs`). No interpreter needed at runtime for the CLI.
- CPython native extension `pyrustkmer` (`[lib] name = "pyrustkmer"`, `crate-type = ["cdylib"]` in `pyo3/Cargo.toml`). Pure-Rust extension layout: no Python package sources ship inside the wheel (`python-source` intentionally unset in `pyo3/pyproject.toml`).
- Local toolchain observed on dev host: `rustc 1.101.0 (4fe83d837 2026-12-22)` stable, `cargo 1.101.0`, `python3 3.14.7`.

**Package Manager:**
- Cargo (Rust). Lockfiles committed for reproducibility in BOTH crates: `Cargo.lock` (root) and `pyo3/Cargo.lock` (`pyo3/` is a separate crate with its own lockfile, not a Cargo workspace member — root `Cargo.toml` has no `[workspace]`). CI passes `--locked` on `cargo build`, `cargo test`, `cargo clippy`, `cargo package`, and `cargo publish`.
- pip + maturin (`requires = ["maturin>=1.0,<2.0"]`, `build-backend = "maturin"` in `pyo3/pyproject.toml`). CI pins maturin as `'maturin>=1.0,<2.0'`.

## Frameworks

**Core:**
- `clap` `4.6` (resolved `4.6.10`, `features = ["derive"]`) — CLI argument parsing with `#[derive(Parser)]`/`Args`/`ValueEnum` in `src/cli/args.rs`, `src/cli/common_args.rs`, and `src/database/text_reader.rs` (`DbFormatArg`).
- `rayon` `1.8` — data-parallel counting/sorting/merge; global pool configured from `--threads` > `RUSTKMER_THREADS` > `RAYON_NUM_THREADS` > core count (see `.planning/PROJECT.md` and `src/count/`). `pyo3/src/counter.rs` and `pyo3/src/database.rs` also configure `rayon` and release the GIL (`py.detach`).
- `pyo3` `0.30.1` (in `pyo3/Cargo.toml`; `pyo3-build-config = "0.30.1"` build-dep) — Python bindings in `pyo3/src/lib.rs` using `Bound<'_, PyModule>` and `#[pymodule] fn pyrustkmer(m: &Bound<'_, PyModule>)`.
- `memmap2` `0.9.11` — read-only memory-mapped `.rkdb` v3 (`src/database/format_v3.rs`), large-k `RKDBK1` (`src/largek/store.rs`), and v2 (`src/database/format.rs`). `0.9.11` is a security floor — do not downgrade.
- `hashbrown` `0.17` (resolved `0.17.2`), `ahash` `0.8.17`, `foldhash` `0.2` — high-performance hash tables/hashing. Note `Cargo.lock` currently resolves three `hashbrown` versions (`0.14.5`, `0.16.1`, `0.17.2`), so the comment in `Cargo.toml` about dashmap sharing a single hashbrown version is stale.
- `dashmap` `6.2.1` — sharded concurrent map for lock-free counting paths (`.planning/PROJECT.md`, `src/count/`).
- `parking_lot` — synchronization; root `Cargo.toml` uses `0.13` (resolved `0.13.0`), while `pyo3/Cargo.toml` declares `0.12` (check `pyo3/Cargo.lock` before relying on shared mutex types across crates).
- `thiserror` `2.0` (`2.0.17` spec) + `anyhow` `1.0` — typed library errors (`src/error.rs`, `ProcessingError`/`ProcessingResult`) and contextual application errors.
- `serde` `1` (`derive`) + `serde_json` `1` (`features = ["unbounded_depth"]`) + `toml` `1` — metadata, lineage audit JSON, config files, and Jellyfish `.jf` JSON header (`src/database/jf_format.rs`).
- `log` `0.4` + `env_logger` `0.11` — library logging through the `log` facade (never `println!` in library code; enforced by clippy lint below).

**Compression & crypto (100% pure-Rust backends):**
- `flate2` `1.1` with `default-features = false, features = ["zlib-rs", "runtime_detection"]` — resolved `flate2 1.1.11` + `zlib-rs 0.6.10` (NOT `libz-sys`). Powers gzip multi-member decoding (`flate2::read::MultiGzDecoder`), gzip writing, BGZF/BAM decompression, and RKDB v3 `codec = 1` / `codec = 2`.
- `bzip2` `0.6` (resolved `0.6.1`) backed by pure-Rust `libbz2-rs-sys` (`0.2.8`); use `bzip2::read::MultiBzDecoder` as in `src/io/fastq.rs:105`.
- `lzma-rust2` `0.27` (resolved `0.27.0`, default features) — pure-Rust LZMA2/xz decoder; use `lzma_rust2::XzReader::new(reader, true)` for multi-stream `.xz` (`src/io/fastq.rs:110`). Replaces `xz2`/`lzma-sys`; `lzma-rs` is explicitly banned as unmaintained.
- `ruzstd` `0.9.1` (default features) — pure-Rust zstd streaming decoder wrapped in `src/io/zstd.rs` (`ZstdMultiFrameReader` over `ruzstd::decoding::FrameDecoder` for concatenated + skippable frames and a 64 MiB window cap). Decoding only; no zstd compressor dependency exists.
- `sha2` `0.10` — SHA-256 integrity digests in RKDB v3 (`src/database/format_v3.rs` imports `sha2::{Digest, Sha256}`; note `Cargo.lock` also has `sha2 0.11.3` pulled transitively by `lzma-rust2`).

**Other runtime crates (`Cargo.toml`):**
- Binary/IO/data: `byteorder = "1.5"` (`LittleEndian`/`BigEndian` I/O), `csv = "1.3"`, `smallvec = "1.13"`, `itertools = "0.16"`, `tdigest = "1.1"` (streaming quantiles), `walkdir = "3.1"`, `indicatif = "0.18"` (progress bars), `sysinfo = "0.40"` (pure-Rust system stats, replaces C-compiling `sys-info`), `tempfile = "3.12"` (production dep for RAII merge temp dirs `rustkmer-merge-*` in `src/database/temp_lifecycle.rs`), `libc = "0.2"` (OS FFI declarations only; `links = "c"` explicitly allowlisted in `scripts/ci/check_zero_c.py`).

**Testing / dev-only (`Cargo.toml` `[dev-dependencies]`):**
- `proptest = "1.12"` — property-based tests in `tests/`.
- `syn = { version = "2.0", features = ["full", "extra-traits", "visit", "parsing"] }` + `proc-macro2 = "1.0"` — AST parsing for `tests/cjk_check.rs` (English-only string literal gate).
- `rand = "0.10"` — randomized test inputs.
- Python test/lint tooling (`pyo3/pyproject.toml` optional `dev` extra): `pytest>=7.0`, `pytest-cov>=4.0`, `pytest-benchmark>=4.0`, `black>=23.0`, `flake8>=6.0`, `mypy>=1.0`. Python runtime dep is `numpy>=1.21` (used by Python callers/tests; the Rust `pyo3` crate does not depend on `numpy`/`ndarray` crates).
- Harness Python tests (`scripts/audit_gate/tests`, `scripts/ci/tests`, `scripts/bench/tests`) use stdlib `unittest` (`python3 -m unittest discover ...`) in CI — not pytest.

**Build/Dev:**
- Cargo + rustup via `dtolnay/rust-toolchain@stable` in all four workflows (`ci.yml`, `release.yml`, `benchmark.yml`, `docs.yml`). CI does NOT hard-pin a numeric Rust version in YAML; it tracks rolling `stable` (1.101.0 at mapping date).
- Local pre-push convention in `AGENTS.md` (`<!-- MANUAL ADDITIONS START -->`): run fmt/clippy/tests with `cargo +1.101.0` (install toolchain `1.101.0` explicitly) and cross-target clippy for `x86_64-unknown-linux-gnu`, `x86_64-pc-windows-msvc`, and `x86_64-apple-darwin` to catch `#[cfg(target_arch = ...)]`/`#[cfg(target_os = ...)]` breakage before pushing. Host default on the dev machine may differ from CI stable.
- Maturin (`>=1.0,<2.0`) builds wheels/sdists from `pyo3/`; `PyO3/maturin-action@v1` (`manylinux: auto`) builds Linux release wheels in `.github/workflows/release.yml`.

## Configuration

**Cargo features & profiles (`Cargo.toml`, `pyo3/Cargo.toml`):**
- Root features: `default = []`, `profiling = []`, `disable-zstd = []`. `disable-zstd` is a legacy inert flag — `ruzstd` is a non-optional dependency and `src/io/zstd.rs` compiles unconditionally. Do not gate code on `disable-zstd`.
- `pyo3` crate features: `default = []`, `extension-module = ["pyo3/extension-module"]`. Maturin always enables it via `pyo3/pyproject.toml` `[tool.maturin]` (`features = ["pyo3/extension-module"]`, `module-name = "pyrustkmer"`, `manifest-path = "Cargo.toml"`). Note `pyo3/Cargo.toml` `[package.metadata.maturin]` also lists `module-name = "pyrustkmer"`, but `pyproject.toml` takes precedence.
- Root `[profile.release]`: `lto = true`, `codegen-units = 1`, `overflow-checks = true` (checked arithmetic even in release). `panic` is deliberately unset (defaults to `unwind`). Never set `panic = "abort"`:
  - `src/lib.rs:22` has `#[cfg(panic = "abort")] compile_error!("rustkmer requires panic=unwind for atomic cleanup and PyO3 exception safety");`
  - `pyo3/src/lib.rs` has an identical `compile_error!` so Rust panics become catchable Python exceptions rather than aborting the interpreter.
- `pyo3/Cargo.toml` `[profile.release]`: `opt-level = 3`, `lto = true`, `codegen-units = 1`, `overflow-checks = true`; `[profile.dev]` sets `opt-level = 0`, `debug = true`. Profiles in a dependency crate only apply when building inside that crate (`pyo3/`), so `pyo3` defines its own.

**`.cargo/config.toml`:**
- Sets `[target.x86_64-pc-windows-msvc]` and `[target.aarch64-pc-windows-msvc]` `rustflags = ["-C", "link-arg=/STACK:33554432"]` (32 MiB main-thread PE stack reserve to prevent deep debug-build stack overflows on Windows).
- macOS (`aarch64-apple-darwin`, `x86_64-apple-darwin`) and Linux (`x86_64-unknown-linux-gnu`) sections exist with empty/commented `rustflags` — do not hardcode Python `-lpython` or `-L` paths there.
- `pyo3/build.rs` calls `pyo3_build_config::add_extension_module_link_args()` unconditionally (with `println!("cargo:rerun-if-env-changed=PYO3_BUILD_CONFIG")`) to emit macOS `-undefined dynamic_lookup` for `cdylib` links. `pyo3/build.rs` only uses `pyo3-build-config`; Python interpreter discovery is automatic via maturin or `PYO3_PYTHON` env var.

**Cargo lints & formatting:**
- No `[lints]` table in `Cargo.toml`. Instead both `src/lib.rs:1` and `pyo3/src/lib.rs:1` declare:
  ```rust
  #![deny(clippy::print_stdout, clippy::print_stderr, clippy::dbg_macro)]
  ```
- CI enforces `cargo clippy --locked --all-targets -- -D warnings` (root on Linux/macOS/Windows, `pyo3` likewise in `.github/workflows/ci.yml`) and `cargo fmt --all --check` (`rustfmt` component).
- English-only source strings enforced by `tests/cjk_check.rs` using `syn::parse_file` (including macro string literals via `visit_macro`). Keep user-facing and error strings ASCII/English; comments may contain CJK.

**`.cargo` / env vars:**
- `PYO3_BUILD_CONFIG` / `PYO3_PYTHON`: Python build config / interpreter override for PyO3 builds (`pyo3/build.rs`, `pyo3/build_with_python.sh`).
- `RUSTKMER_THREADS`, `RAYON_NUM_THREADS`, `RUST_LOG`: runtime thread-pool sizing and `env_logger` filtering.

## Platform Requirements

**Development:**
- Rust toolchain matching `rust-version = "1.87"` minimum (1.87+; current stable 1.101.0 verified) with `rustfmt` and `clippy` components.
- Python 3.10+ (3.11 used in CI gates) plus `maturin>=1.0,<2.0` and `numpy>=1.21` for `pyo3/tests/` via pytest.
- External oracle binaries are only needed for specific local gates/benchmarks: `jellyfish` (required by `.github/workflows/ci.yml` `audit-gate`, installed via `apt-get install jellyfish`), and `kmc`/`kmc_tools`/`meryl` for `scripts/bench/p22_interop_gates.py` and `scripts/bench/p21*` oracles (not installed by default CI). Most `tests/` Rust tests are self-contained (`tests/bam_sam_and_filter_reads_tests.rs` explicitly states no KMC/Jellyfish/samtools needed).

**Production / Release targets (`.github/workflows/release.yml`):**
- CLI binaries: `x86_64-unknown-linux-musl` and `aarch64-unknown-linux-musl` (static musl single-file, run on `ubuntu:24.04` and `alpine`), `aarch64-apple-darwin` and `x86_64-apple-darwin`, `x86_64-pc-windows-msvc` (`.zip`/`.tar.gz` via `scripts/ci/package_release_binary.py`). `x86_64-unknown-linux-gnu` is built and smoke-tested in CI and used by Bioconda (`packaging/bioconda/meta.yaml`).
- Python wheels on PyPI (distribution name `rustkmer`, import module `pyrustkmer`): manylinux wheels on `linux-x86_64` (`ubuntu-latest`) and `linux-aarch64` (`ubuntu-24.04-arm`) via `PyO3/maturin-action@v1` (`manylinux: auto`), `windows-x64`, and separate `macos-arm64`/`macos-x86_64` wheels for CPython 3.10–3.14, plus `sdist` and a pure-Python zero-file alias wheel distribution `pyrustkmer` (`scripts/ci/build_pyrustkmer_alias.py`).
- crates.io package `rustkmer` (`include = ["/src/**", "/tests/**", "/Cargo.toml", "/Cargo.lock", "/README.md", "/LICENSE"]` in `Cargo.toml`; `cargo-binstall` metadata embedded in `[package.metadata.binstall]`), Bioconda recipe (`packaging/bioconda/meta.yaml`, `cargo install --locked --path . --root "$PREFIX"`), and source archives with `SHA256SUMS` + build provenance attestations on GitHub Releases.

---

*Stack analysis: 2026-12-30*
