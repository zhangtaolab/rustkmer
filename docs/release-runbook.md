# rustkmer `0.6.0` Release Runbook

This runbook describes how `0.6.0` is packaged, verified and published, and lists
the **external account settings** that must exist before pushing the immutable git
tag `v0.6.0` (or triggering `release.yml` with publishing enabled).

## 1. Five-source version rule and local preflight

The five version sources must be strictly identical for a formal release (`X.Y.Z`):

1. Root `Cargo.toml` `[package].version` (also the crates.io package version and `Cargo.lock`)
2. `pyo3/Cargo.toml` `[package].version` (`pyrustkmer.__version__` via `CARGO_PKG_VERSION`; `pyo3/Cargo.lock`)
3. PyPI `pyo3/pyproject.toml` — `dynamic = ["version"]`, resolved by maturin from `pyo3/Cargo.toml`
   (`[project].name = "rustkmer"`, Python import package name stays `pyrustkmer`)
4. Bioconda recipe `packaging/bioconda/meta.yaml` `package.version`
5. Git tag without leading `v` (`v0.6.0` ↔ `0.6.0`)

Prereleases (for dry-run testing only — crates.io publishes only formal `0.6.0`) use normalized
base-version comparison between semver (`0.6.0-rc.1`) and PEP 440 (`0.6.0rc1` / `0.6.0.dev0`).
Old tags `v1.0`, `v2.0`, `v2.1` are early internal milestone labels and are never reused.

To bump versions and verify locally:

```bash
./scripts/sync_versions.sh 0.6.0
python3 scripts/ci/check_version_sync.py --allow-missing-tag
python3 scripts/ci/check_manifest_metadata.py
cargo package --list --allow-dirty --offline    # must contain only src/, tests/, Cargo.*, README.md, LICENSE
cargo package --allow-dirty --offline            # verifies standalone crate compilation
cargo publish --dry-run --allow-dirty            # online sparse-index dry-run; no token needed, uploads nothing
python3 -m unittest discover -s scripts/ci/tests
```

## 2. External account prerequisites (must be done by repo/PyPI/crates owner)

### 2.1 PyPI: primary `rustkmer` and alias `pyrustkmer`

Status checked on 2026-12-26 via PyPI JSON API:

- **`pyrustkmer`** already exists on PyPI (project version `0.5.2`, owned by the project
  maintainer; its old metadata URLs are updated to `zhangtaolab/rustkmer` in this release).
  Its next alias release is `pyrustkmer==0.6.0` — **zero top-level files**, pure metadata wheel
  (`py3-none-any`) with `Requires-Dist: rustkmer>=0.6` (lower bound only, no upper bound, no exact pin).
  `0.6.0` does not collide with `0.5.2`.
- **`rustkmer`** on PyPI returned **404 (currently unclaimed)** at the time of this check.
  Because crates.io already owns `rustkmer` (`0.5.2`), PyPI's `rustkmer` name should be claimed
  promptly to prevent name squatting.

Two supported ways to register `rustkmer` on PyPI and enable OIDC Trusted Publishing:

**Option A (recommended — zero local token handling): PyPI Pending Trusted Publisher.**
On <https://pypi.org/manage/account/publishing/> ("Add a new pending publisher"), fill:

| Field | Value |
|---|---|
| PyPI Project Name | `rustkmer` |
| Owner | `zhangtaolab` (or the exact GitHub owner/org account configured for OIDC) |
| Repository name | `rustkmer` |
| Workflow name | `release.yml` |
| Environment name | `pypi` |

On first tag release, GitHub Actions OIDC exchange creates the PyPI project `rustkmer`
automatically and uploads its `0.6.0` sdist/wheels. (`Pending Publisher` takes precedence over
manual `0.6.0.dev0` upload — do NOT manually upload `rustkmer` first if using a Pending Publisher
with that exact version, and do not upload `0.6.0` before the workflow is ready.)

**Option B (manual `0.6.0.dev0` pre-registration per plan text, then Trusted Publisher).**
1. Temporarily set version `0.6.0.dev0` (Cargo accepts PEP 440 `.dev0` semver pre-release identifier:
   `0.6.0-dev.0` in Cargo ↔ PEP 440 `0.6.0.dev0`; maturin converts Cargo `0.6.0-dev.0` to `0.6.0.dev0`),
   build with `maturin build --release --manifest-path pyo3/Cargo.toml` and upload once with
   `twine upload pyo3/dist/rustkmer-0.6.0*` using your PyPI API token to claim project `rustkmer`.
2. Restore version to `0.6.0` via `./scripts/sync_versions.sh 0.6.0` (never publish `0.6.0` from a dirty tree).
3. On PyPI project `rustkmer` → **Settings → Publishing → Add a new publisher (GitHub)**:
   - Owner: `zhangtaolab` (or exact owner/org)
   - Repository: `rustkmer`
   - Workflow name: `release.yml`
   - Environment name: `pypi`

For **both** Option A and B, also add a **Trusted Publisher** to the existing `pyrustkmer` PyPI
project (`pyrustkmer` → Settings → Publishing) with identical GitHub values:

- Owner: exact owner used by Pending Publisher above
- Repository: `rustkmer`
- Workflow name: `release.yml`
- Environment name: `pypi`

`release.yml` uses `environment: pypi` and `pypa/gh-action-pypi-publish@release/v1` (OIDC, no stored
PyPI password/token secret) for both `dist-rustkmer/` (sdist + `rustkmer` wheels) and `dist-alias/`
(only the `pyrustkmer` alias wheel), with separate `packages-dir` directories so each upload step
targets exactly one PyPI project.

### 2.2 crates.io (`rustkmer`)

- crates.io already has `rustkmer` at **`0.5.2`** with `repository` =
  `https://github.com/zhangtaolab/rustkmer` (project-owned). `0.6.0` is strictly newer (`0.5.2` < `0.6.0`).
- `release.yml` uses crates.io **Trusted Publishing (OIDC)** via `rust-lang/crates-io-auth-action@v1`:
  on crates.io crate `rustkmer` → Settings → Trusted Publishing, configure GitHub repository
  `zhangtaolab/rustkmer` (or exact org owner), workflow `release.yml`, and leave environment
  blank (job `publish-crates-io` uses no GitHub `environment` by default; if you set a GitHub
  environment on the job, fill the identical environment name in crates.io settings).
  Alternatively, set a repository Actions secret `CARGO_REGISTRY_TOKEN` and pass it via
  `env: CARGO_REGISTRY_TOKEN` on the `cargo publish --locked` step instead of the OIDC step.

### 2.3 GitHub Pages

- Pages is already enabled via GitHub API (`build_type: workflow`, HTTPS source branch `dev`).
- `.github/workflows/docs.yml` deploys via `actions/upload-pages-artifact` + `actions/deploy-pages`
  on pushes to `dev` and `main`, then runs `verify-pages` curling
  `https://zhangtaolab.org/rustkmer/` until it returns HTTP 200.
- Custom domain `zhangtaolab.org` serves `https://zhangtaolab.org/` with HTTP 200; once the first
  Pages deployment finishes and certificate provisioning completes, enforce HTTPS with:
  `gh api -X PUT repos/zhangtaolab/rustkmer/pages -f https_enforced=true` (if GitHub replies
  "certificate does not exist yet", retry after 5–10 minutes).

## 3. Release sequence for `v0.6.0`

Once `dev` (or `main`) has the `0.6.0` commit and all CI checks are green:

```bash
# Confirm all five sources are 0.6.0 and tag matches before pushing tag
python3 scripts/ci/check_version_sync.py --tag v0.6.0 --require-tag

git checkout dev
git pull --ff-only origin dev
git tag -a v0.6.0 -m "rustkmer 0.6.0"
git push origin v0.6.0
```

Pushing tag `v0.6.0` triggers `.github/workflows/release.yml`:

1. **`preflight`** (must pass before any publish):
   - 5-source strict version check (`check_version_sync.py --tag v0.6.0 --require-tag`);
   - manifest metadata + URL cleanliness check (`check_manifest_metadata.py`);
   - zero-C gate, Python script gate unit tests (`scripts/audit_gate/tests`, `scripts/ci/tests`);
   - **§6.5 script gates**: `run_gate.py --phase ratchet` and `--phase P17` against freshly built wheel
     and Jellyfish apt oracle;
   - **all required CI checks green** on the commit (`scripts/ci/check_ci_green.py` — requires completed
     `success` for the core Linux/Windows/ratchet/truth/alias checks; ignores zero-step queue-cancelled
     macOS runner records, but never ignores any real completed `failure`, including macOS failures);
   - `cargo package` clean file-list assertion and `cargo publish --dry-run --locked`;
   - real `rustkmer` wheel + `pyrustkmer` alias wheel offline **4-scenario upgrade `pip check` test**
     (`scripts/ci/test_alias_upgrade.py`) plus `RECORD` disjointness and post-uninstall import checks.
2. **`build-binaries`** matrix builds and **smoke-tests on the build runner** (real `count` + `histogram` run):
   - `x86_64-unknown-linux-musl` on `ubuntu-latest`, `aarch64-unknown-linux-musl` on `ubuntu-24.04-arm`
     (**static musl single-file binaries**, `ldd` reports not dynamic);
   - `aarch64-apple-darwin` and `x86_64-apple-darwin` on `macos-latest` (arm64 pool with fast scheduling).
     Matching-arch targets (`linux` x86_64/aarch64, `macos-arm64`, `windows` x64) run real execution smoke
     (`count`/`histogram` for binaries, `pip install`+`import` for wheels). Cross-arch `x86_64-apple-darwin`
     binaries and `macos-x86_64` wheels built on arm64 Macs are verified deterministically by zip/METADATA
     integrity plus native `lipo -archs` Mach-O CPU architecture checks (foreign-arch `.so` is never
     force-loaded into a mismatched host Python);
   - `x86_64-pc-windows-msvc` on `windows-latest`.
3. **`github-release`**:
   - packs `rustkmer-<version>-<target>.tar.gz` (`.zip` on Windows) with binary at archive root
     (matching `[package.metadata.binstall]`), plus deterministic `rustkmer-<version>-source.tar.gz`;
   - writes `SHA256SUMS`, runs `actions/attest-build-provenance@v2` provenance attestations, and
     creates GitHub Release `v0.6.0` with release notes including real-data timebox status and
     tracking issue <https://github.com/zhangtaolab/rustkmer/issues/29>.
4. **`pypi-wheels` / `pypi-wheels-macos` / `pypi-alias`**: builds `rustkmer` sdist and CPython
   `3.10`–`3.14` wheels across manylinux `x86_64`/`aarch64` (`PyO3/maturin-action@v1` per platform/Python)
   and Windows `x64`, smoke-tested natively via `scripts/ci/verify_release_wheel.py`
   (`pyrustkmer.__version__ == version("rustkmer")`). On macOS, `arm64` and `x86_64` wheels are each
   built in one consolidated job across `cp3.10`–`cp3.14` (reusing `setup-python` `python-path` per
   interpreter and cargo caches) to cut macOS runner slot contention from 10 jobs to 2; `macos-arm64`
   wheels run native import smoke while cross-built `macos-x86_64` wheels pass `lipo -archs` and
   metadata checks. `pypi-alias` (on Linux) builds the `pyrustkmer` alias wheel and runs the offline
   4-scenario upgrade matrix independently of macOS runner queues; `publish-pypi` depends on all
   wheel jobs succeeding before uploading.
5. **`publish-pypi`** (OIDC) and **`publish-crates-io`** (OIDC + `cargo publish --locked`) run
   automatically on tag push after `preflight` (and artifact gates) succeed. Both skip on manual
   `workflow_dispatch` runs unless `publish` input is explicitly set to `true`.
6. **`bioconda-check`** renders a URL+SHA256 `meta.yaml` via `scripts/ci/render_bioconda_recipe.py`
   (against the release source tarball and its `SHA256SUMS` hash) and builds/tests it locally
   with pinned `rattler-build` (`rustkmer --version`). Submitting the recipe to upstream
   `bioconda/bioconda-recipes` (placing the rendered `meta.yaml` into `recipes/rustkmer/meta.yaml` and
   opening a PR with `extra.recipe-maintainers: [forrestzhang]`) is done after the GitHub Release
   tarball URL is live — **upstream Bioconda merge is explicitly NOT a `0.6.0` release blocker**.

## 4. Post-release clean-environment verification checklist

- Linux `x86_64` / `aarch64` clean `ubuntu:24.04` and `alpine` containers: download release
  `*-linux-musl` binary, verify `SHA256SUMS`, run `count` and `query`.
- `cargo install rustkmer --version 0.6.0` (or docs.rs build for `rustkmer 0.6.0`).
- Clean `python:3.11-slim` / `python:3.12-slim` containers: `pip install rustkmer==0.6.0` and
  `pip install pyrustkmer==0.6.0` both allow `import pyrustkmer` and run `PyCounter`/`PyDatabase`.
- Alias 4 upgrade scenarios keep `pip check` green, `RECORD` disjoint, and `import pyrustkmer`
  still works after `pip uninstall -y pyrustkmer`.
