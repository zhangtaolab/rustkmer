---
title: Development
---
<!-- generated-by: gsd-doc-writer -->

# Development

This page covers how to set up a local development environment for RustKmer, the build and lint commands in use, the code style conventions, and the branch and pull-request workflow. It targets contributors working on the Rust CLI, the core library, or the optional PyO3 bindings under `pyo3/`.

## Local setup

1. Install the **Rust 1.80+ stable** toolchain with Cargo via [rustup](https://rustup.rs). Verify with `rustc --version` and `cargo --version`.
2. Install a **C compiler and linker** (required by crates that link native code): `build-essential` on Ubuntu/Debian, the Development Tools group on CentOS/RHEL, or the Xcode Command Line Tools (`xcode-select --install`) on macOS.
3. Fork the repository and clone your fork:

   ```bash
   git clone https://github.com/zhangtaolab/rustkmer.git
   cd rustkmer
   ```

4. Fetch dependencies and verify the checkout builds before making changes:

   ```bash
   cargo build
   cargo test
   ```

5. *(Optional, for the Python bindings)* Install **Python >= 3.11** and **maturin >= 1.0, < 2.0** in a virtual environment, then build from `pyo3/` as CI does:

   ```bash
   python3 -m pip install 'maturin>=1.0,<2.0'
   cd pyo3
   maturin build
   ```

6. *(Optional, recommended)* Install the git hooks so style checks run locally before each commit:

   ```bash
   python3 -m pip install pre-commit
   pre-commit install
   ```

There is no `Makefile` in this repository — Cargo is the build system, and the Python bindings have their own `pyo3/Cargo.toml` manifest.

## Build commands

All commands run from the repository root unless noted otherwise.

| Command | Description |
| --- | --- |
| `cargo build` | Debug build of the library and the `rustkmer` binary (`target/debug/rustkmer`). |
| `cargo build --release` | Optimized release build; binary at `target/release/rustkmer`. Release profile enables LTO, one codegen unit, and `panic = "abort"`. |
| `cargo install --path .` | Install the `rustkmer` binary onto your `PATH`. |
| `cargo test` | Run the full Rust test suite (integration tests live in `tests/`). |
| `cargo fmt --all` | Format all Rust workspace crates with rustfmt. |
| `cargo fmt --all --check` | Verify formatting without writing — the CI formatting gate. |
| `cargo clippy --all-targets -- -D warnings` | Run Clippy over all targets, treating warnings as errors — the CI lint gate. |
| `cargo watch -x run` | Rebuild and rerun on file changes (requires `cargo install cargo-watch`). |
| `cargo flamegraph --bin rustkmer -- count -k 21 -i input.fa` | Generate a flame graph for the `count` path (requires `cargo install cargo-flamegraph`). |
| `cd pyo3 && maturin build` | Build the `pyrustkmer` wheel; wheels land in `pyo3/target/wheels/`. |
| `cd pyo3 && cargo clippy --all-targets -- -D warnings` | Clippy for the Python bindings — a CI gate. |
| `./scripts/sync_versions.sh [version]` | Keep the CLI version in `Cargo.toml` in sync with both `pyo3/Cargo.toml` and `pyo3/pyproject.toml`. |

Development tools used by the project but not required for a normal build: `cargo-watch`, `cargo-flamegraph`.

## Code style

**Rust.** Follow standard Rust conventions. Formatting is enforced by rustfmt (`cargo fmt --all --check`) and linting by Clippy with warnings denied (`cargo clippy --all-targets -- -D warnings`). No custom `rustfmt.toml` or `clippy.toml` is checked in, so tool defaults apply. Both checks run in CI on every pull request and push to `dev`/`main`.

**Python (bindings and tooling).** The following tools are configured in `.pre-commit-config.yaml`:

- **black** (line length 88, target Python 3.11) — configured in `pyo3/pyproject.toml` under `[tool.black]`.
- **isort** with the `black` profile.
- **pydocstyle** using `.pydocstylerc`.
- **docformatter** in-place with `--black`.
- **mypy** in strict-ish mode under `[tool.mypy]` in `pyo3/pyproject.toml`.

Install the hooks with `pre-commit install` (see Local setup) so these run automatically before a commit. Note that the Python hooks in `.pre-commit-config.yaml` are scoped to `^python/.*\.py$`; contributors editing the `pyo3/` Python sources should run the formatters on those files directly.

## Branch conventions

- The default branch is `dev` (the remote `HEAD` points to `origin/dev`); `main` is also maintained and is protected by CI.
- The documented pattern is a feature branch named `feature/<name>`, for example `git checkout -b feature/AmazingFeature`.
- No `CONTRIBUTING.md` or `.github/PULL_REQUEST_TEMPLATE.md` exists in the repository. Branch and contribution conventions are documented in the `## 🤝 贡献` section of `README.md`.

## PR process

1. Fork the repository, create a `feature/<name>` branch, commit your changes with a descriptive message, and push the branch to your fork.
2. Open a pull request against `dev` or `main`. CI runs on pull requests targeting either branch (`.github/workflows/ci.yml`).
3. All CI gates must pass before merge — there is no `continue-on-error` on any gate step:
   - `rustfmt` — `cargo fmt --all --check`.
   - `clippy (root)` — `cargo clippy --all-targets -- -D warnings`, on Ubuntu and macOS.
   - `test (root)` — `cargo test`, on Ubuntu and macOS.
   - `pyo3 clippy + wheel` — Clippy plus `maturin build` in `pyo3/`, on Ubuntu and macOS.
4. If you change the package version, run `./scripts/sync_versions.sh <version>` so the CLI and PyO3 bindings stay aligned.
5. Documentation changes under `docs/` are also built in CI by `.github/workflows/docs.yml`, which runs `mkdocs build --strict`; keep links to other docs valid.
