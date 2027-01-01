# ci — Release & Contract CI Helper Scripts

## Overview
Standalone CI gate and packaging helpers (Python stdlib + one bash coverage gate) invoked
by GitHub Actions workflows and release preflight. They split into three roles:
**gates** that assert repository/CI contracts (version sync, metadata, zero-C dependency
policy, CI-green check runs, PyO3 mutation-RED, LLVM line coverage), **packagers** that
build distributable artifacts (conda channel packages, GitHub Release binary archives,
Bioconda recipe, alias wheel, wheel verification), and **post-release** automation
(Zenodo DOI verification and supplementary deposit). Each script is a self-contained CLI
printing a JSON verdict; none import each other.

## Interface
- `check_version_sync.py:main` — five-source version gate: root `Cargo.toml`,
  `pyo3/Cargo.toml`, `pyo3/pyproject.toml` (static `project.version` or `dynamic` resolved
  from pyo3 Cargo), `packaging/bioconda/meta.yaml` `package.version`, and git tag
  (`--tag` or tag-like `GITHUB_REF_NAME`). Flags `--root`, `--tag`, `--allow-missing-tag`
  (PR mode), `--require-tag`. `collect_sources` also cross-checks `Cargo.lock` /
  `pyo3/Cargo.lock` package versions and the pyo3 `rustkmer` path-dep version.
  `versions_match`: formal `X.Y.Z` requires exact string equality; prereleases compare
  base + `to_pep440`-normalized tokens (`a/b/rc/dev`). Exit 0/1, JSON report.
  [scripts/ci/check_version_sync.py:main]
  [scripts/ci/check_version_sync.py:collect_sources]
  [scripts/ci/check_version_sync.py:versions_match]
  [scripts/ci/check_version_sync.py:read_bioconda_version]
- `check_manifest_metadata.py:run_checks` — anti-placeholder metadata gate over root
  `Cargo.toml`, `pyo3/Cargo.toml`, `pyo3/pyproject.toml`: forbids `FORBIDDEN`
  (`yourusername`, `example.com`, `github.com/rustkmer/`); requires cargo
  repository/homepage/documentation/readme/description/license, repository
  `https://github.com/zhangtaolab/rustkmer`, documentation `https://docs.rs/rustkmer`,
  explicit `include`; pyproject `name=rustkmer`, dynamic version,
  `tool.maturin.module-name=pyrustkmer`; declared URLs under zhangtaolab/docs.rs;
  `CITATION.cff` version == Cargo version; `CHANGELOG.md` has `## [<version>]`.
  CLI `--root`, `--check-http` (HTTP 200 via `http_status`), `--include-pages`
  (adds `https://zhangtaolab.org/rustkmer/`). Exit 0/1.
  [scripts/ci/check_manifest_metadata.py:run_checks]
  [scripts/ci/check_manifest_metadata.py:FORBIDDEN]
- `check_zero_c.py:evaluate_metadata` — pure-Rust policy gate on platform-filtered
  `cargo metadata`: walks reachable non-dev graph (normal + build edges, dev excluded)
  from workspace members; errors on `links` outside `ALLOWED_LINKS`
  (libc/rayon-core/pyo3/pyo3-ffi/pyo3-build-config), build-deps on `BUILD_DRIVER_BANS`
  (cc, cmake, cxx, cxx-build, autotools, bindgen), or any `NATIVE_OR_POLICY_CRATE_BANS`
  crate (native -sys wrappers, ring, jemalloc/mimalloc, plus policy-banned stale/archived
  bincode/lzma-rs/xz2/sys-info). `check_lockfile_names` bans the same crates in
  `Cargo.lock`; `run_for_manifest` runs `cargo metadata --filter-platform <host>`
  (`host_target_triple` from `rustc -vV`) for root and `pyo3/Cargo.toml`. CLI
  `--repo-root`; exit 0 pass / 1 fail / 2 missing manifest.
  [scripts/ci/check_zero_c.py:evaluate_metadata]
  [scripts/ci/check_zero_c.py:ALLOWED_LINKS]
  [scripts/ci/check_zero_c.py:BUILD_DRIVER_BANS]
  [scripts/ci/check_zero_c.py:NATIVE_OR_POLICY_CRATE_BANS]
  [scripts/ci/check_zero_c.py:check_lockfile_names]
- `check_ci_green.py:check_runs` — release preflight over GitHub check-runs:
  every name in `REQUIRED_CHECK_NAMES` (13 hard-required jobs incl. `audit contract
  ratchet`, `pyo3 mutation-RED (3 mutants killed)`, `gate (linux)`) fails if any
  non-queue-cancelled completed run is non-success (a green rerun does not override an earlier failure); `is_queue_cancelled` = cancelled with
  zero executed steps; any completed run in `MACOS_CHECK_NAMES` must be `success`.
  `fetch_check_runs` pages GitHub REST `commits/<sha>/check-runs?per_page=100` with
  Bearer `GITHUB_TOKEN`/`GH_TOKEN`, retrying transient network errors 4× (HTTP errors
  raise immediately). CLI `--commit`, `--repo` (default `GITHUB_REPOSITORY` or
  `zhangtaolab/rustkmer`), `--runs-json` (offline payload), `--skip-live`; exit 0/1,
  2 when token/commit missing.
  [scripts/ci/check_ci_green.py:check_runs]
  [scripts/ci/check_ci_green.py:REQUIRED_CHECK_NAMES]
  [scripts/ci/check_ci_green.py:is_queue_cancelled]
  [scripts/ci/check_ci_green.py:fetch_check_runs]
- `pyo3_mutation_gate.py:run_gate` — Phase 17 mutation-RED gate: injects the 3 `MUTANTS`
  (frozen `Mutant(name, anchor, replacement)`) into `pyo3/src/database.rs` one at a time —
  `query_exact_count_plus_one`, `query_prefix_always_empty`, `dump_constant_string`;
  `apply_mutation` requires each anchor to occur exactly once. Per mutant: `maturin build
  --release` (LTO off, codegen-units 16, offline by default), install wheel
  `--force-reinstall --no-deps --no-index` (pip, else uv with `UV_OFFLINE`; the uv fallback hardcodes `/home/forrest/.local/bin/uv` when uv is not on PATH), run
  `pyo3/tests/test_p17_contract.py`; KILLED iff pytest rc ≠ 0. Gate fails unless all 3
  killed; `finally` restores `database.rs` byte-for-byte and verifies SHA-256. CLI
  `--venv`, `--work-dir`, `--no-offline`; creates venv + installs maturin/pytest/numpy
  when absent; exit 0/1 with JSON summary.
  [scripts/ci/pyo3_mutation_gate.py:run_gate]
  [scripts/ci/pyo3_mutation_gate.py:MUTANTS]
  [scripts/ci/pyo3_mutation_gate.py:apply_mutation]
- `pyo3_rust_coverage.sh` — LLVM source-based line-coverage gate for `pyo3/src`.
  Flags `--threshold` (default 80), `--venv`, `--work-dir`, `--reuse-venv`. Rebuilds the
  non-instrumented release CLI (`cargo build --release --locked --bin rustkmer`) BEFORE
  exporting `RUSTFLAGS="-C instrument-coverage"`; builds an instrumented wheel via maturin
  into `pyo3/target/cov_wheels` (skips `py3-none-any` alias wheels), installs it, asserts
  the native extension's realpath lies inside the venv; runs `pytest tests/` with
  `LLVM_PROFILE_FILE=cov_%p.profraw` and `target/release` on PATH; asserts junit
  `tests>0, failures=0, errors=0, skipped=0`; merges profraw with rustc-matched
  `llvm-profdata`/`llvm-cov` (sysroot bin dir, overridable via `LLVM_PROFDATA`/`LLVM_COV`)
  and fails if aggregate `pyo3/src/*.rs` line coverage < threshold.
  [scripts/ci/pyo3_rust_coverage.sh:THRESHOLD]
  [scripts/ci/pyo3_rust_coverage.sh:RUSTFLAGS]
  [scripts/ci/pyo3_rust_coverage.sh:LLVM_PROFILE_FILE]
- `build_conda_binary_package.py:build_package` — packages a prebuilt binary into
  `rustkmer-<version>-<build>.tar.bz2` (`bin/rustkmer` 0755 + `info/index.json` +
  `info/files`; PAX tar, mtime=0, uid/gid=0, bz2 level 9) under
  `<out-dir>/<subdir>/`, updates that subdir's `repodata.json` (md5/sha256/size entry,
  sorted) and ensures an empty `noarch/repodata.json`. `PLATFORMS`: linux-64,
  linux-aarch64, osx-64, osx-arm64. CLI `--binary` (required), `--version` (default root
  Cargo.toml via tomllib), `--platform` (default host auto), `--out-dir` (required),
  `--build-string`; prints JSON result.
  [scripts/ci/build_conda_binary_package.py:build_package]
  [scripts/ci/build_conda_binary_package.py:PLATFORMS]
- `build_pyrustkmer_alias.py:build_alias_wheel` / `validate_alias_wheel` — builds the
  zero-top-level `pyrustkmer-<version>-py3-none-any.whl` alias containing only
  `pyrustkmer-<version>.dist-info/{METADATA,WHEEL,RECORD}` with
  `Requires-Dist: rustkmer>=<major>.<minor>` (lower bound only; `default_lower_bound`).
  Validator enforces: no top-level files, exactly 1 dist-info, `Name: pyrustkmer`,
  exactly 1 lower-bound-only Requires-Dist (no `<`, `==`, `;`), `Root-Is-Purelib: true`,
  `Tag: py3-none-any`, RECORD urlsafe-b64 sha256/size integrity with empty self-entry.
  CLI `--version`, `--out-dir` (default `dist-alias`), `--lower-bound`, `--check <whl>`;
  exit 0/1 with JSON verdict.
  [scripts/ci/build_pyrustkmer_alias.py:build_alias_wheel]
  [scripts/ci/build_pyrustkmer_alias.py:validate_alias_wheel]
  [scripts/ci/build_pyrustkmer_alias.py:default_lower_bound]
- `test_alias_upgrade.py` — implements the hard-required CI check `pyrustkmer alias wheel (4 scenarios, RECORD disjoint)` (invoked by ci.yml/release.yml): imports `build_pyrustkmer_alias` helpers, repacks real wheels, runs offline pip upgrade scenarios [scripts/ci/test_alias_upgrade.py].
- `test_conda_channel_install.py` — end-to-end conda channel-install verifier (manual/offline tool; no workflow invokes it); imports `build_conda_binary_package.build_package`, runs docker `--network none` containers and optional remote-macOS SSH [scripts/ci/test_conda_channel_install.py].
- `package_release_binary.py:smoke_test_binary` / `make_archive` — release binary
  packaging matching `[package.metadata.binstall]` `bin-dir` layout (binary at archive
  root): `rustkmer-<version>-<target>.tar.gz` (Unix, mode 0755) or `.zip`
  (`*-pc-windows-msvc`), plus `<archive>.sha256` sidecar (`sha256_file`). Smoke test:
  `--version` contains expected version, seeded RNG (12345) FASTQ (20 kb genome, 4000×100 bp
  reads), `count -k 21 -C`, non-empty `histogram` output. `--arch-only` substitutes
  `lipo_check_macho` (`lipo -archs` must include `expected_macho_arch`: arm64/x86_64).
  CLI `--binary --version --target --out-dir` (required), `--skip-smoke`, `--arch-only`;
  exit 2 missing binary, else 0.
  [scripts/ci/package_release_binary.py:smoke_test_binary]
  [scripts/ci/package_release_binary.py:make_archive]
  [scripts/ci/package_release_binary.py:lipo_check_macho]
- `render_bioconda_recipe.py:render_recipe` — renders self-contained URL+SHA256 Bioconda
  `meta.yaml` (cargo install `--locked --path . --root "$PREFIX"`, build req `rust`, run
  `libgcc`, tests `rustkmer --version` / `count --help`, maintainer `forrestzhang`);
  rejects non-64-hex sha256. CLI `--version --out` (required), `--url`/`--tarball`
  (file:// URI + `sha256_file` defaults), `--sha256`, `--cargo-args`; exit 2 on bad input.
  [scripts/ci/render_bioconda_recipe.py:render_recipe]
  [scripts/ci/render_bioconda_recipe.py:main]
- `verify_release_wheel.py:verify_wheel` — static wheel verification: zip integrity
  (`testzip`), exactly one `.dist-info/METADATA` with `Name: rustkmer` and matching
  `Version:`, native `pyrustkmer` `.so`/`.pyd` entry; macOS wheels (or `--expect-arch`)
  get `lipo -archs` CPU check. With `--python <exe>`: host `pip --python` install
  `--force-reinstall --no-deps`, then isolated import asserting
  `pyrustkmer.__version__ == importlib.metadata.version("rustkmer") == <version>` and
  `PyCounter`/`PyDatabase` exist. CLI `--wheel --version` (required), `--expect-arch`,
  `--python`; exit 0/1 JSON verdict.
  [scripts/ci/verify_release_wheel.py:verify_wheel]
  [scripts/ci/verify_release_wheel.py:main]
- `zenodo_post_release.py:main` — post-release Zenodo DOI gate with subcommands `verify`
  and `supplement` (common: `--repo --version` required, `--tag` default `v<version>`,
  `--zenodo-base` (`ZENODO_BASE_URL`), `--token` (`ZENODO_TOKEN`), `--report-json`).
  `run_verify`: requires repo `LICENSE` + `CITATION.cff`; `build_snapshot` copies
  `docs/methodology-and-benchmarks.md`, `docs/species-consistency-report.md`,
  `docs/benchmark-report.md`, `CITATION.cff` + `snapshot_manifest.json` (SHA-256s);
  polls `find_release_record` until `--timeout-minutes` (default 30, `--poll-interval-s`
  default 60); both release and concept DOI (`extract_dois`) must resolve
  `https://doi.org/<doi>` HTTP 200; checks snapshot docs on record, auto-runs
  `run_supplement` when token present AND snapshot docs are missing from the record (unless `--no-auto-supplement`); `ok` = DOIs 200
  and (docs archived iff `--strict-docs`). `run_supplement`: opens a draft of the existing
  published record (InvenioRDM `POST /api/records/<id>/draft`, fallback legacy
  `actions/edit`), `_upload_files_to_draft` (RDM files init/PUT/commit, fallback legacy
  multipart deposit), publishes, re-fetches and verifies file presence — preserving the
  release DOI. All network funnels through `request_json`/`http_status` (mockable);
  `ZenodoApiError` on HTTP/JSON failure. Exit 0 iff `ok`.
  [scripts/ci/zenodo_post_release.py:run_verify]
  [scripts/ci/zenodo_post_release.py:run_supplement]
  [scripts/ci/zenodo_post_release.py:build_snapshot]
  [scripts/ci/zenodo_post_release.py:request_json]

## Invariants
- Formal releases: all five version sources strictly identical strings; prereleases equal
  only after PEP 440 normalization; lockfile versions must not drift from manifests.
  [scripts/ci/check_version_sync.py:versions_match]
  [scripts/ci/check_version_sync.py:collect_sources]
- Zero-C graph traversal (`evaluate_metadata`) excludes dev-only edges so cross-platform dev
  build-deps don't false-positive; however `check_lockfile_names` bans
  `NATIVE_OR_POLICY_CRATE_BANS` across the entire `Cargo.lock` including dev-only entries.
  The `ALLOWED_LINKS` allowlist is pure-Rust FFI/runtime markers only.
  [scripts/ci/check_zero_c.py:evaluate_metadata] [scripts/ci/check_zero_c.py:check_lockfile_names]
- Mutation gate: each anchor must match exactly once; `pyo3/src/database.rs` must be
  restored byte-identical (SHA-256 verified) even on failure; a mutant that compiles-fails
  is an invalid mutant (error), and any surviving mutant fails the gate.
  [scripts/ci/pyo3_mutation_gate.py:apply_mutation]
  [scripts/ci/pyo3_mutation_gate.py:run_gate]
- Coverage gate: zero failures/errors/skips (zero-skip contract), aggregate `pyo3/src`
  line coverage ≥ threshold, instrumented extension must live inside the isolated venv,
  and the release CLI must be rebuilt non-instrumented before `RUSTFLAGS` is exported.
  [scripts/ci/pyo3_rust_coverage.sh:THRESHOLD]
- CI-green: queue-cancelled runs (zero executed steps) never satisfy a required check,
  but completed macOS runs are never ignored; HTTP status errors are not retried as
  transient. [scripts/ci/check_ci_green.py:is_queue_cancelled]
  [scripts/ci/check_ci_green.py:check_runs]
  [scripts/ci/check_ci_green.py:fetch_check_runs]
- Alias wheel contract: zero top-level module files, exactly one dist-info,
  lower-bound-only `rustkmer>=X.Y` dependency, RECORD hashes/sizes valid.
  [scripts/ci/build_pyrustkmer_alias.py:validate_alias_wheel]
- Release archives keep the binstall layout (binary at archive root) with a `.sha256`
  sidecar; conda packages are deterministic (mtime=0, uid/gid=0) and repodata carries
  md5+sha256+size; every channel needs a `noarch` index.
  [scripts/ci/package_release_binary.py:make_archive]
  [scripts/ci/build_conda_binary_package.py:build_package]
- Zenodo automation is post-release only (never a pre-release gate); supplementary upload
  edits the existing published version so the release/concept DOIs are preserved; both
  DOIs must resolve HTTP 200 for `ok`.
  [scripts/ci/zenodo_post_release.py:run_verify]
  [scripts/ci/zenodo_post_release.py:run_supplement]

## Side Effects
- Containers/SSH: `test_conda_channel_install.py` runs docker `--network none` containers and optional remote-macOS SSH; `test_alias_upgrade.py` runs offline pip upgrade scenarios in temp dirs [scripts/ci/test_conda_channel_install.py] [scripts/ci/test_alias_upgrade.py].
- Network: GitHub REST check-runs (`GITHUB_TOKEN`/`GH_TOKEN` Bearer) in `check_ci_green`;
  Zenodo REST (search, draft, file upload, publish) and `doi.org` resolution in
  `zenodo_post_release` (`ZENODO_TOKEN`); optional declared-URL HTTP GETs in
  `check_manifest_metadata --check-http`.
  [scripts/ci/check_ci_green.py:fetch_check_runs]
  [scripts/ci/zenodo_post_release.py:request_json]
  [scripts/ci/check_manifest_metadata.py:http_status]
- Builds/installs: `cargo build --release --locked --bin rustkmer` and instrumented
  maturin wheel builds (coverage gate); per-mutant `maturin build --release` + pip/uv
  force-reinstall into venvs (mutation gate); venv creation and pip installs of
  maturin/pytest/numpy; `cargo metadata` / `rustc -vV` invocations (zero-C gate).
  [scripts/ci/pyo3_rust_coverage.sh:RUSTFLAGS]
  [scripts/ci/pyo3_mutation_gate.py:run_gate]
  [scripts/ci/check_zero_c.py:run_for_manifest]
- Temporary source mutation: the mutation gate writes mutant bytes into
  `pyo3/src/database.rs` during the run and restores the original in `finally`.
  [scripts/ci/pyo3_mutation_gate.py:run_gate]
- Disk writes: conda channel `<subdir>/` packages + `repodata.json` (+`noarch`),
  `dist-alias` wheels, release archives + `.sha256`, rendered `meta.yaml` (`--out`),
  Zenodo snapshot dirs + `snapshot_manifest.json`, `--report-json` verdicts, temp
  workdirs (smoke FASTQ/DB, profraw/junit/llvm-cov exports, mutation wheels).
  [scripts/ci/build_conda_binary_package.py:build_package]
  [scripts/ci/package_release_binary.py:main]
  [scripts/ci/zenodo_post_release.py:build_snapshot]
  [scripts/ci/render_bioconda_recipe.py:main]
- Executes binaries under test: smoke `count`/`histogram`, `lipo -archs`, wheel import
  probes, and `pytest pyo3/tests/` (mutation + coverage gates).
  [scripts/ci/package_release_binary.py:smoke_test_binary]
  [scripts/ci/verify_release_wheel.py:verify_wheel]

## Verification
- Run: `python3 -m unittest discover -s scripts/ci/tests`
