---
last_mapped_commit: acd9989c42efcd49e9e60cbcc2325f60bdb6247b
last_mapped_at: 2026-12-20
---
# External Integrations

**Analysis Date:** 2026-12-20

## APIs & External Services

**Runtime network services:**
- **None detected** - The application is an offline CLI/library with no HTTP client/server, socket protocol, cloud SDK, remote database driver, or telemetry endpoint in `Cargo.toml`, `pyo3/Cargo.toml`, `src/`, or `pyo3/src/`.
  - SDK/Client: Not applicable; local entry points are `src/main.rs`, `src/lib.rs`, and `pyo3/src/lib.rs`.
  - Auth: Not applicable; no runtime API credential is read in `src/` or `pyo3/src/`.

**Bioinformatics tools:**
- **No external GenomeScope, Smudgeplot, R, Jellyfish, or similar runtime integration** - Profile and Smudgeplot behavior is implemented natively in `src/profile/`, `src/smudgeplot/`, `src/cli/commands/profile.rs`, and `src/cli/commands/smudgeplot.rs`.
  - SDK/Client: Rust modules and local files, not a service or subprocess wrapper; see `src/profile/analysis.rs` and `src/smudgeplot/inference.rs`.
  - Auth: Not applicable.
- **Development-only numerical oracles** - `tests/fixtures/profile/generate_oracle.py` and `tests/fixtures/smudgeplot/current_workflow_oracle.py` use only the Python standard library and explicitly state that Cargo/RustKmer does not execute them. They do not add a production Python, R, or reference-software dependency.

**Build and CI services:**
- **crates.io and PyPI dependency infrastructure** - Cargo and pip/Maturin resolve build dependencies from `Cargo.toml`, `pyo3/Cargo.toml`, and `pyo3/pyproject.toml`; these are development-time package downloads, not application runtime calls.
  - SDK/Client: Cargo, pip, and Maturin; CI installation is defined in `.github/workflows/ci.yml`.
  - Auth: No registry publishing credential is configured in `.github/workflows/`.
- **GitHub Actions and GitHub API** - CI runs tests/builds and uploads artifacts in `.github/workflows/ci.yml`; `.github/workflows/performance-regression.yml` contains `actions/github-script` calls for PR comments and regression issues; `.github/workflows/docs.yml` runs `mkdocs gh-deploy` for documentation.
  - SDK/Client: GitHub Actions actions and `github-script`, not an application SDK.
  - Auth: GitHub-provided `GITHUB_TOKEN`; explicit permissions appear in each workflow. No third-party monitoring, chat, or webhook service is configured.

## Data Storage

**Databases:**
- **Local RKDB v2 binary files only; no database server** - `src/database/format.rs` defines magic `RKDB`, format version 2, a 42-byte little-endian header, and k-mer records. `PyDatabase` wraps the same local format in `pyo3/src/database.rs`.
  - Connection: A filesystem path supplied through `src/cli/args.rs` or `pyo3/src/database.rs`; no connection-string environment variable exists.
  - Client: `RKDatabase` and related readers/mergers in `src/database/`; no ORM, SQL driver, Redis client, or network storage client is declared in `Cargo.toml` or `pyo3/Cargo.toml`.
  - Access control: Operating-system file permissions only. `src/database/format.rs` and `src/report/mod.rs` implement no encryption, users, sessions, or access tokens; protect genomic inputs and outputs at the filesystem layer.

**File Storage:**
- **Local filesystem only** - Inputs, databases, temporary files, reports, and exports use `std::fs`/memory mapping in `src/io/`, `src/database/`, `src/output/`, and `src/report/`; no object-storage integration is present in `Cargo.toml` or `pyo3/Cargo.toml`.
- **FASTA/FASTQ input** - `src/io/fastq.rs` selects uncompressed, gzip (`.gz`), bzip2 (`.bz2`), or xz (`.xz`) decoding case-insensitively by the final extension; `src/io/fasta.rs` routes validation/counting through the same opener. Parsing uses Rust-bio.
- **General query/statistics output** - Text, JSON, CSV, and TSV options are declared in `src/cli/args.rs` and implemented under `src/cli/commands/`; `pyo3/src/database.rs` additionally provides `export_to_file`, `export_to_json`, and `export_to_csv` for local paths.
- **Histogram interchange** - `src/cli/commands/histogram.rs` reads RKDB and writes a complete two-column `coverage<TAB>frequency` text histogram. `src/cli/commands/profile.rs` consumes that format; `src/cli/commands/smudgeplot.rs` accepts RKDB or a three-column SMU table.
- **FASTQ/lineage audit JSON** - `src/cli/commands/fastq_stats.rs` writes per-file and total read/base/k-mer-window statistics. `src/cli/commands/lineage_audit.rs` combines that JSON with RKDB and histogram data and writes a pass/fail JSON report with diagnostics.
- **Genome profile reports** - `src/report/profile.rs` emits `summary.txt`, `report.json`, `model.tsv`, `candidates.json`, `progress.txt`, `plot.svg`, and `plot.log.svg` into the directory selected by `src/cli/commands/profile.rs`.
- **Smudgeplot reports** - `src/report/smudgeplot.rs` emits `pairs.smu`, `peaks.sma`, `local_peaks.tsv`, `smudge_report.tsv`, `smudgeplot.svg`, `smudgeplot.log10.svg`, `smudgeplot.points.svg`, `summary.txt`, and `report.json`; lambda inference adds `centrality.tsv` and `centrality.svg`.
- **Report publication** - `src/report/mod.rs` writes a complete sibling temporary directory and renames it only after all files succeed, refusing an existing output. `src/cli/commands/histogram.rs` and `src/cli/commands/fastq_stats.rs` use temporary files with no-clobber publication. Preserve this pattern for new report writers.
- **Merge scratch space** - `src/database/merge_config.rs` defaults to `std::env::temp_dir()`; `src/database/temp_lifecycle.rs` manages process-unique `rustkmer-merge-*` directories and stale-temp cleanup. Use `--temp-dir` from `src/cli/args.rs` to place scratch data on suitable storage.
- **Input provenance** - `src/report/mod.rs` computes SHA-256 for report inputs. This provides integrity/provenance metadata only; it is not encryption or a remote content-addressed store.

**Caching:**
- **No external cache service** - Counting uses in-process concurrent maps in `src/hash/`; optional memory mapping lives in `src/io/mmap.rs`; prefix-cache merge work uses local temporary files in `src/database/prefix_cache_merge.rs` and `src/database/temp_lifecycle.rs`.
- **No shared persistent cache** - Do not configure Redis, Memcached, or a network cache for `src/main.rs` or `pyo3/src/lib.rs`; no such client or endpoint exists in their manifests.

## Authentication & Identity

**Auth Provider:**
- **None for the application** - `src/main.rs`, `src/lib.rs`, and `pyo3/src/lib.rs` expose local compute APIs without login, identity, sessions, ACLs, or API keys.
  - Implementation: Caller-supplied local paths plus operating-system permissions in `src/io/`, `src/database/`, and `src/report/`; no custom auth layer is present.
- **GitHub Actions identity for automation only** - `.github/workflows/docs.yml` receives `contents: read`, `pages: write`, and `id-token: write` and passes `secrets.GITHUB_TOKEN` to `mkdocs gh-deploy`; `.github/workflows/performance-regression.yml` grants `pull-requests: write` and `issues: write`; `.github/workflows/ci.yml` is read-only for contents.
  - Implementation: GitHub-provided workflow token, not an end-user credential or application secret.

**Secrets posture:**
- No `.env` file is detected by filename in the live tree, and no dotenv loader appears in `Cargo.toml`, `pyo3/pyproject.toml`, `src/`, or `pyo3/src/`. `.gitignore` excludes `.env*` with an exception for `.env.example`; no such example file is detected.
- No custom cloud, registry-publishing, signing, or deployment secret is referenced in `.github/workflows/`. Keep any future registry token in GitHub Actions secrets rather than `.rustkmerrc`, whose TOML schema in `src/config/manager.rs` is for runtime tuning, not secret storage.

## Monitoring & Observability

**Error Tracking:**
- **None** - No Sentry, Datadog, OpenTelemetry, or hosted error tracker is declared in `Cargo.toml`, `pyo3/Cargo.toml`, or `pyo3/pyproject.toml`.
- Errors propagate locally as `anyhow::Result`/typed errors through `src/main.rs` and `src/error.rs`, or as Python exceptions through `pyo3/src/errors.rs` and `pyo3/src/lib.rs`; there is no automatic remote reporting.

**Logs:**
- **CLI:** `src/main.rs` initializes `env_logger` with default filter `info`; set `RUST_LOG` using standard filter syntax. Library diagnostics use the `log` facade, for example merge/header warnings in `src/database/format.rs` and temp cleanup messages in `src/database/temp_lifecycle.rs`.
- **Human-facing CLI output:** Commands under `src/cli/commands/` also write status/results to stdout or stderr, and `indicatif` progress is used in paths such as `src/database/format.rs`. These streams are the operational interface; no log shipper or structured JSON logging sink is initialized in `src/main.rs`.
- **Python extension:** `pyo3/src/counter.rs` can emit `log::warn!`, but `pyo3/src/lib.rs` and `pyo3/Cargo.toml` do not initialize `env_logger`. A Rust embedding process must install a logger to collect those records; `RUST_LOG` alone does not create a logger in an ordinary Python process.
- **Configuration distinction:** `RUSTKMER_LOG_LEVEL`, `RUSTKMER_LOG_FILE`, and `RUSTKMER_STRUCTURED` only mutate the library `ConfigManager` data model in `src/config/manager.rs`; they do not configure the CLI logger in `src/main.rs`.

**Metrics:**
- **Optional in-process instrumentation only** - Build the root crate with `--features profiling` from `Cargo.toml` to activate timers/counters in `src/core/monitoring.rs`. Without the feature, its public timer/metric functions are no-ops; with it, `export_metrics()` returns JSON bytes to the caller. No network exporter or persistent metrics database is configured.
- **CI artifacts rather than live observability** - `.github/workflows/ci.yml` uploads wheels, `.github/workflows/docs.yml` uploads a documentation site, and `.github/workflows/performance-regression.yml` defines benchmark/memory artifacts. These do not monitor a running application because `src/main.rs` is not a service.

## CI/CD & Deployment

**Hosting:**
- **Application:** Local execution only - `Cargo.toml` produces a native CLI/library and `pyo3/Cargo.toml` produces a native Python extension. No Dockerfile, Compose file, serverless manifest, or application hosting configuration is present; no long-running production host is defined by `src/main.rs`.
- **Documentation:** GitHub Pages is the configured deployment target - `.github/workflows/docs.yml` runs `mkdocs gh-deploy --force --clean` from `docs/` on `main` or `v*` refs using `docs/mkdocs.yml`. Treat this as configured automation, not proof of a healthy live site, until the workflow blockers below are fixed.
- **Packages:** CI artifacts only - `.github/workflows/ci.yml` uploads `pyo3/target/wheels/*`; no job publishes to crates.io or PyPI in `.github/workflows/`.

**CI Pipeline:**
- **GitHub Actions merge gate** - `.github/workflows/ci.yml` runs on pushes/PRs to `dev` and `main`: rustfmt on Ubuntu; root Clippy and `cargo test` on Ubuntu/macOS; PyO3 Clippy and Maturin wheel build on Ubuntu/macOS with Python 3.11. It uses floating stable Rust, per-job Cargo caches, concurrency cancellation, and `contents: read`.
- **Python test gap** - `pyo3/pyproject.toml` configures pytest and an 80% coverage threshold for `pyo3/tests/`, but `.github/workflows/ci.yml` has no pytest step. Add an explicit extension-build/install plus pytest job before using Python tests as a release gate.
- **Wheel build blocker to validate first** - `pyo3/Cargo.toml` and `pyo3/pyproject.toml` set `python-source = "."` while the expected `pyo3/pyrustkmer/` directory is absent; `.planning/STATE.md` records Maturin failure for this pairing. Repair that configuration before relying on the `pyo3-build` artifact in `.github/workflows/ci.yml`.
- **Documentation workflow requires repair** - `.github/workflows/docs.yml` unconditionally installs absent `docs/requirements.txt` and invokes absent `scripts/check_broken_links.py` and `scripts/check_doc_coverage.py`. Its docstring step targets absent `python/rustkmer/`, and `test-docs` invokes MkDocs without a setup/install step. Supply or remove these dependencies before treating Pages deployment or docs validation as operational.
- **Performance workflow is not an effective regression gate in its live shape** - `Cargo.toml` comments out `python_cli_comparison`, so `.github/workflows/performance-regression.yml` takes its skip/placeholder path. It also conditionally references absent `scripts/check_performance_regression.py`, `scripts/memory_profiling_test.py`, `scripts/analyze_performance_trends.py`, and `scripts/generate_performance_report.py`.
- **Performance job conditions block PR comparison and issue notification** - In `.github/workflows/performance-regression.yml`, `performance-comparison` needs `baseline-benchmarks`, but the baseline runs only for push/schedule while comparison runs only for PRs. The notification job needs comparison and then restricts issue creation to push/schedule, a combination that cannot produce the intended PR-failure/push-notification flow. Rewire triggers and `needs` conditions before relying on comments or issues.
- **Performance Python/build paths need alignment** - `.github/workflows/performance-regression.yml` selects Python 3.10 although `pyo3/pyproject.toml` requires 3.11+, and its memory job runs `maturin develop --release` at repository root rather than in `pyo3/`. Align interpreter and working directory before enabling that job as a gate.
- **No continuous package deployment** - None of `.github/workflows/ci.yml`, `.github/workflows/docs.yml`, or `.github/workflows/performance-regression.yml` publishes the CLI crate or Python package. Release publication and registry credentials are outside the live automation.

## Environment Configuration

**Required env vars:**
- **None** - `src/main.rs` can run entirely from Clap arguments in `src/cli/args.rs`; `pyo3/src/lib.rs` exposes in-process classes without required environment configuration.
- **Optional effective CLI variables:** `RUST_LOG` in `src/main.rs`; `RUSTKMER_THREADS` and `RAYON_NUM_THREADS` in `src/cli/commands/count.rs`; `RAYON_NUM_THREADS` in `src/cli/commands/merge.rs`.
- **Optional build variables:** `PYO3_PYTHON` selects the interpreter for PyO3/Maturin and `PYO3_BUILD_CONFIG` is a rebuild trigger in `pyo3/build.rs`. `.cargo/config.toml` mentions `PYTHON_LIB_DIR` only in comments and supplies empty active rustflags.
- **Optional library-only variables:** When `ConfigManager::load()` is explicitly called, `src/config/manager.rs` reads `HOME`, `XDG_CONFIG_HOME`, and `RUSTKMER_*` overrides for memory (`MEMORY_LIMIT`, `MMAP_THRESHOLD`, `PAGE_SIZE`, `ADAPTIVE`, `FORCE_MMAP`), counting (`DEFAULT_K`, `CANONICAL`, `THREADS`, `HASH_SIZE`, `SORT_OUTPUT`, `MIN_COUNT`, `MAX_COUNT`, `PROGRESS`), output (`FORMAT`, `TIMESTAMPS`, `STATISTICS`, `VERBOSE`, `QUIET`), and logging (`LOG_LEVEL`, `LOG_FILE`, `STRUCTURED`). Prefix each listed suffix with `RUSTKMER_`; these values do not implicitly affect `src/main.rs`.
- **Temporary storage:** `src/database/merge_config.rs` asks the Rust standard library for the OS temp directory. Prefer the explicit `--temp-dir` option in `src/cli/args.rs` for reproducible deployment-specific placement.

**Secrets location:**
- **GitHub Actions secrets for automation only** - The only explicitly named secret is the automatic `secrets.GITHUB_TOKEN` in `.github/workflows/docs.yml`; other GitHub API operations use the workflow token permissions declared in `.github/workflows/performance-regression.yml`.
- **No application secret store** - No secret manager, credential file contract, dotenv file, or runtime credential variable is configured in `src/`, `pyo3/src/`, `Cargo.toml`, or `pyo3/pyproject.toml`. Local RKDB/FASTA/FASTQ/report files rely on host filesystem protection.

## Webhooks & Callbacks

**Incoming:**
- **None** - No HTTP listener, route, queue consumer, or webhook endpoint exists in `src/main.rs`, `src/lib.rs`, `pyo3/src/lib.rs`, or their manifests.

**Outgoing:**
- **No application webhooks** - No HTTP callback client or user-configurable callback URL exists in `src/`, `pyo3/src/`, `Cargo.toml`, or `pyo3/Cargo.toml`.
- **In-process Python progress callbacks only** - `export_to_file`, `export_to_json`, and `export_to_csv` in `pyo3/src/database.rs` accept `progress_callback` and invoke it through the Python GIL with `(exported_count, total_kmers)`. These are local `PyObject` calls, not network webhooks; callback results/errors are discarded with `.ok()`, so callback failure does not cancel the export.
- **CI-only GitHub API calls** - `.github/workflows/performance-regression.yml` defines PR comments and issue creation through `actions/github-script`, while `.github/workflows/docs.yml` can push a Pages deployment. These are automation-side effects subject to the workflow conditions above, not application runtime callbacks.

---

*Integration audit: 2026-12-20*
