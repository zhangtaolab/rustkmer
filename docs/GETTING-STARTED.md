---
title: Getting Started
---
<!-- generated-by: gsd-doc-writer -->

# Getting Started

RustKmer is a high-performance k-mer counting and querying tool for genomic data. It ships as a Rust CLI (`rustkmer`) that builds an indexed `.rkdb` database from FASTA/FASTQ input and supports exact, prefix, and mutation-tolerant queries. An optional Python package (`pyrustkmer`) exposes the same library through PyO3 bindings. This guide takes you from a clean checkout to a working CLI and a first database.

## Prerequisites

- **Rust 1.80+ stable** and Cargo. Install both with [rustup](https://rustup.rs): `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`, then `source ~/.cargo/env`. Verify with `rustc --version` and `cargo --version`.
- **A C compiler and linker**. The Rust crates used here link native code; on Ubuntu/Debian install `build-essential`, on CentOS/RHEL the "Development Tools" group plus `gcc`, and on macOS the Xcode Command Line Tools (`xcode-select --install`).
- **Python >= 3.11** and **maturin >= 1.0, < 2.0** — only needed if you want the optional `pyrustkmer` bindings. `pyo3/pyproject.toml` declares `requires-python = ">=3.11"`, the maturin build backend, and a runtime dependency on `numpy>=1.21`.
- **Operating system**: Linux, macOS, or Windows (64-bit). For large genomes, allow several GB of RAM and disk space; exact k-mer counting scales with the number of distinct k-mers.

## Installation steps

1. Install the Rust toolchain (see Prerequisites if it is not already present).

2. Clone the repository and enter it:

   ```bash
   git clone https://github.com/zhangtaolab/rustkmer.git
   cd rustkmer
   ```

3. Build the CLI in release mode:

   ```bash
   cargo build --release
   ```

   The executable is written to `target/release/rustkmer`. To place it on your `PATH` instead, run `cargo install --path .`.

4. *(Optional)* Build the Python bindings from the `pyo3/` directory. Using a virtual environment is recommended:

   ```bash
   python3 -m pip install 'maturin>=1.0,<2.0'
   cd pyo3
   maturin build
   ```

   This produces a wheel under `pyo3/target/wheels/`, the same command used by the CI workflow in `.github/workflows/ci.yml`.

## First run

1. Confirm the binary is ready:

   ```bash
   ./target/release/rustkmer --version
   ./target/release/rustkmer --help
   ```

2. Count k-mers in one of the small FASTAs bundled with the repository (`test_data/sequences/tiny_test.fasta`):

   ```bash
   ./target/release/rustkmer count -k 21 -i test_data/sequences/tiny_test.fasta -o tiny.rkdb
   ```

   `count` requires either `-i/--input` (one or more files) or `-d/--directory`, and `-k` must be between 1 and 127. The output is a `.rkdb` database.

3. Read statistics from the database you just built:

   ```bash
   ./target/release/rustkmer stats tiny.rkdb
   ```

   From here you can query it with `rustkmer query tiny.rkdb <KMER>`, export it with `rustkmer dump`, or explore the other subcommands shown by `--help` (`fuzzy-query`, `prefix-query`, `merge`, `histogram`, `profile`, and more).

## Common setup issues

- **Linker error `error: linker 'cc' not found`** — a C toolchain is missing. Install `build-essential` (Ubuntu/Debian), the Development Tools group (CentOS/RHEL), or run `xcode-select --install` (macOS), then rebuild.

- **Cargo cannot reach crates.io** — dependency downloads may fail on restricted networks. Configure a registry mirror in your user-level `~/.cargo/config.toml` (leave the repository's own `.cargo/config.toml` untouched; it only contains Python-linking placeholders). <!-- VERIFY: crates.io mirror URL/registry availability depends on your network -->

- **Python binding build or import fails** — confirm the active interpreter is Python 3.11 or newer and that `maturin` is installed in the same environment, then build from `pyo3/` with `maturin build`. If the linker cannot find `libpython`, set `PYTHON_LIB_DIR` as described in the comments in `.cargo/config.toml`.

- **Out-of-memory errors on large datasets** — start with a small input to validate your workflow, then scale up. Limit concurrency with `count --threads` or `merge --num-threads` (both default to all available cores). Note that the current CLI has no `--memory` flag on `count` despite older installation notes.

## Next steps

- [Architecture](ARCHITECTURE.md) — how the CLI, library layers, and Python bindings fit together.
- [Configuration](CONFIGURATION.md) — command-line defaults and the environment variables that affect the binary.
- [Development](DEVELOPMENT.md) — local development setup, build commands, and code style.
- [Testing](TESTING.md) — how to run the Rust and Python test suites.
- [Deployment](DEPLOYMENT.md) — packaging and release options.
- Extended hand-written guides: [detailed installation](getting-started/installation.md), [first steps](getting-started/first-steps.md), and [troubleshooting](getting-started/troubleshooting.md).
