---
title: Deployment
---
<!-- generated-by: gsd-doc-writer -->

# Deployment

RustKmer ships as three distributable artifacts: a Rust CLI binary and library crate (`rustkmer`), a Python extension wheel (`pyrustkmer`), and a MkDocs documentation site. There is no long-running server or background service to deploy — RustKmer is an offline command-line and library tool — so "deployment" here means building and distributing those artifacts, plus hosting the documentation. This page describes the available targets, the CI/CD pipelines that build and publish them, the environment configuration involved, and how to roll back a bad release.

> **Note:** The repository contains no `Dockerfile`, `docker-compose.yml`, `vercel.json`, `netlify.toml`, `fly.toml`, `railway.json`, or `serverless.yml`. A container image is mentioned in `INSTALL.md` but has no build definition in the tree. See the deployment-targets table below.

## Deployment targets

| Artifact | Distribution channel | Source of truth | Automation |
| --- | --- | --- | --- |
| Rust CLI + library crate (`rustkmer` 0.5.0) | Source build with `cargo`; optionally crates.io | `Cargo.toml`, `Cargo.lock` | CI builds/tests on every PR and push to `dev`/`main`; no publish job |
| Python wheel + sdist (`pyrustkmer` 0.5.0) | Wheel built by `maturin`; optionally PyPI | `pyo3/pyproject.toml`, `pyo3/Cargo.toml` | CI builds and uploads the wheel as an Actions artifact; no PyPI upload job |
| Documentation site | GitHub Pages via `mkdocs gh-deploy` | `mkdocs.yml`, `docs/mkdocs.yml`, `.github/workflows/docs.yml` | Automatic on push to `main` and on `v*` tags |
| Container image (`rustkmer/rustkmer:latest`) | Docker Hub | Referenced in `INSTALL.md` only <!-- VERIFY: container image name and registry are documented in INSTALL.md but no Dockerfile or image-publish workflow exists in the repository --> | None detected |

Publication endpoints are not fully determined by the repository. The configured MkDocs `site_url` is `https://rustkmer.github.io` and `repo_url` is `https://github.com/rustkmer/rustkmer`, while the local git `origin` remote points at `https://github.com/zhangtaolab/rustkmer.git`; the MkDocs social links include `https://pypi.org/project/rustkmer` (in `docs/mkdocs.yml`), whereas `pyo3/pyproject.toml` declares the distribution name as `pyrustkmer` and does not declare a PyPI project URL (its `[project.urls]` lists only Homepage, Documentation, Repository, and Bug Tracker). <!-- VERIFY: final GitHub Pages org/repo URL, PyPI project name, and crates.io package name — the repository contains conflicting placeholders and no publish workflows -->

## Build pipeline

Three GitHub Actions workflows exist. Only one of them contains a deployment step.

### CI merge gate — `.github/workflows/ci.yml`

Triggered by pull requests and direct pushes to `dev` or `main`. It is a merge gate: any failing job fails the PR, and there is no `continue-on-error` or deploy step.

1. `fmt` — `cargo fmt --all --check` on `ubuntu-latest`.
2. `clippy-root` — `cargo clippy --all-targets -- -D warnings` on Ubuntu and macOS.
3. `test-root` — `cargo test` on Ubuntu and macOS.
4. `pyo3-build` — on Ubuntu and macOS: install Python 3.11 and `maturin`, run `cargo clippy --all-targets -- -D warnings` in `pyo3/`, then `maturin build`, and upload everything under `pyo3/target/wheels/*` as artifact `wheel-<os>`.

Cargo registry and `target/` directories are cached per job; `concurrency` cancels superseded runs on the same ref, and the workflow runs with read-only `contents: read` permissions.

### Documentation build and deploy — `.github/workflows/docs.yml`

Triggered by pushes to `main`, pushes of `v*` tags, pull requests to `main` touching `docs/**`, `python/**`, `mkdocs.yml`, or `.pydocstylerc`, and manual `workflow_dispatch`.

1. Check out the repository with full history (`fetch-depth: 0`).
2. Set up Python 3.10 with pip caching, then `pip install -r docs/requirements.txt`. <!-- VERIFY: docs/requirements.txt is referenced by the workflow but is not present in the repository tree; the documentation build step will fail until it is added -->
3. Run `pydocstyle` on `python/rustkmer/` (reported as non-blocking).
4. Build the site with `cd docs && mkdocs build --strict` and assert that `../site` was produced.
5. Run `scripts/check_broken_links.py` and `scripts/check_doc_coverage.py` from `docs/`. <!-- VERIFY: docs.yml unconditionally invokes both scripts, but neither is present in the repository; these invoked steps cannot run successfully until the scripts are supplied -->
6. Deploy with `mkdocs gh-deploy --force --clean` from `docs/`, but only when the ref is `refs/heads/main` or a `v*` tag, using `secrets.GITHUB_TOKEN` with `pages: write` and `id-token: write` permissions.
7. Upload the built site as artifact `documentation-site` (30-day retention) regardless of outcome.
8. The dependent `test-docs` job downloads that artifact and checks for `site/index.html`, the API pages, and a clean `mkdocs build --quiet --strict`.

### Performance regression — `.github/workflows/performance-regression.yml`

Triggered by pushes to `main`/`develop`/`012-python-bindings-complete`, PRs to `main`/`develop`, and a daily cron at 02:00 UTC. It builds with `cargo build --release`, runs Criterion benchmarks against a saved baseline, uploads benchmark and memory-profile artifacts, comments results on PRs, and opens a GitHub issue when a regression is detected. It performs no deployment.

### Local release builds

```bash
# Rust CLI binary
cargo build --release                  # -> target/release/rustkmer

# Python wheel + sdist (requires maturin)
cd pyo3 && maturin build --release     # -> pyo3/target/wheels/

# Documentation site
cd docs && mkdocs build --strict       # -> site/

# Confirm Rust CLI and PyO3 versions match before tagging
./scripts/sync_versions.sh
```

The release profile in `Cargo.toml` enables `lto = true`, `codegen-units = 1`, and `panic = "abort"`. Rust CLI and Python versions are kept in lockstep (both currently `0.5.0`); `scripts/sync_versions.sh` checks and optionally sets the version across `Cargo.toml`, `pyo3/Cargo.toml`, and `pyo3/pyproject.toml`.

## Environment setup

No environment variable or configuration file is **required** to build or run RustKmer, and there are no `.env` files or dotenv loader in the repository. The following variables are optional and are relevant when preparing a release or a deployment environment.

| Variable | Scope | Purpose |
| --- | --- | --- |
| `RUST_LOG` | Runtime (CLI) | `env_logger` filter, e.g. `debug` or `rustkmer=trace`; read at process start. |
| `RUSTKMER_THREADS`, `RAYON_NUM_THREADS` | Runtime (CLI) | Override worker-thread count when `--threads` is not passed; see CONFIGURATION.md for the full precedence chain. |
| `RUSTKMER_*` | Runtime (library) | Consumed by the `ConfigManager` library API, not by the CLI binary; see CONFIGURATION.md. |
| `PYTHON_LIB_DIR` | Build-time | Suggested in `.cargo/config.toml` when Python linking fails; not read automatically by the build scripts. |
| `PYO3_PYTHON`, `PYO3_BUILD_CONFIG` | Build-time | Select the Python interpreter used for linking and trigger PyO3 rebuilds in `pyo3/`. |
| `GITHUB_TOKEN` | CI-only secret | Injected by GitHub Actions for the GitHub Pages deployment step; no secret value is stored in the repository. |

Production hosts, registries, and per-deployment secrets cannot be determined from the source tree. <!-- VERIFY: document the production deployment URLs, registry credentials, and any secret-manager references used outside of GitHub Actions -->

## Rollback procedure

There are no rollback steps encoded in the workflows, so recovery is manual.

### Roll back the documentation site

`mkdocs gh-deploy` publishes to the `gh-pages` branch, so a bad docs deploy can be reverted there:

1. Identify the last known-good commit on the `gh-pages` branch.
2. Reset that branch to the good commit (or restore the previous site artifact from the `documentation-site` Actions artifact with 30-day retention).
3. Verify `site/index.html` and the API pages load, then re-run the documentation workflow on the last good `main` commit or tag if the build itself needs to be regenerated.

<!-- VERIFY: confirm the branch and hosting path used by gh-deploy for the live site, since the configured site_url does not match the local git remote -->

### Roll back a CLI or Python release

No workflow publishes to crates.io or PyPI, so rollback depends on the external registry:

1. Remove or yank the bad release/tag on the registry. <!-- VERIFY: exact crates.io / PyPI project names and the account with publish rights -->
2. Check out the previous release tag (for example the `0.4.1` line preceding `0.5.0`).
3. Rebuild with the local release commands above and republish the artifact.
4. Confirm `rustkmer --version` and `import pyrustkmer` report the expected version before announcing the rollback.

Because the CI workflow only gates merges and never changes production state, reverting the offending commit on `dev`/`main` is sufficient to stop future builds from including it; already-published artifacts must be handled at the registry level.

## Monitoring

No third-party application-performance-monitoring library is present in the Rust or Python dependencies — there is no Sentry, Datadog, New Relic, or OpenTelemetry integration, and no monitoring dashboard configuration file in the repository. <!-- VERIFY: add dashboard URLs and alert webhook endpoints if a hosted monitoring service is used for deployments -->

Monitoring within the project is therefore limited to two built-in mechanisms:

- **In-process instrumentation** — `src/core/monitoring.rs` provides timers and metrics used during counting and database operations. These are library-level measurements emitted by the process itself, not a deployed-service telemetry agent.
- **CI-level performance monitoring** — `.github/workflows/performance-regression.yml` runs a daily Criterion baseline, uploads benchmark and Valgrind/memory-profile artifacts, and comments benchmark results on PRs. It conditionally invokes `scripts/check_performance_regression.py` with a 10% threshold (`--threshold 0.10`) only when that script is present; the script is currently absent from the repository, so the workflow emits a warning and skips the regression check. No regression detection is performed by this step while the script is missing.
