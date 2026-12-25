# Changelog

All notable changes to `rustkmer` are documented in this file.

## Versioning and tag policy

- From `0.6.0` onward, git tags strictly follow `vX.Y.Z` and must equal the Cargo package
  version (`Cargo.toml`) without the leading `v`.
- Legacy tags `v1.0`, `v2.0` and `v2.1` in repository history are **early internal milestone
  labels, not semver releases**; they are never reused or moved.
- Historical note on `0.5.x`: crates.io received manual `0.5.1`/`0.5.2` releases (and crates.io
  shows `0.5.2` as latest `0.5.x`) while in-repo `Cargo.toml` and PyO3 manifests lagged at
  `0.5.0`. `0.6.0` is a fresh semver minor release above `0.5.2` and **unifies all five
  version sources** (root Cargo / crates.io, PyO3 Cargo / `CARGO_PKG_VERSION`, PyPI via
  `dynamic = ["version"]`, Bioconda recipe, and git tag `v0.6.0`) to strict equality.

## [0.6.0] — 2026-12-26

### Highlights

Milestone M1 ("止血、契约与数值王牌 + 首轮可安装发布", Phases 15–18):

- **Audit defect zero**: all 16 audit defects and 20 ADDENDUM defect probes fixed and locked in
  the CI ratchet (`run_gate.py` ratchet + Phase 17 all-green invariant), with 3/3 controls and
  8 `POS_*` positive controls intact; `pyo3/src` LLVM line coverage >=80% and 3/3 mutation-RED
  mutants killed in CI.
- **Pure-Rust IO and zero C/C++**: removed `rust-bio` reader dependency in favor of pure-Rust
  `SequenceStream` (FASTA/FASTQ, multi-member gzip/bzip2/xz, strict ASCII/length contracts);
  decompression uses pure-Rust backends; `check_zero_c.py` gate enforced.
- **Memory footprint**: SoA compact count table layout cut peak RSS by ~54% on the 6-mer-counting
  benchmark baseline (12.8 GiB -> ~4 GiB peak RSS median vs Jellyfish ~3.1 GiB) while keeping
  `.rkdb` bytes unchanged.
- **Query contract**: unified `query` formats (`tsv`, `plain`, `json`, `csv`), invalid-key policies
  (`zero`, `error`, `skip`), `-s` sequence streaming skipping `N` windows, deterministic exit
  codes (`0`, `2`, `3`, `4`, `5`, `6`, `7`, `8`, `141`) and `error_code` strings on stderr.
- **Fuzzy and pattern search**: exact wildcard/substitution math with pre-computed variant budget
  guards, true batching and per-phase timings, real prefix/pattern interval predicates, and
  consistent PyO3 fuzzy result fields (`total_matches` distinct keys vs `total_count` sum).
- **PyO3 unified core**: `PyDatabase` backed by a single `DatabaseReader` over real mmap with
  optional `Preload` cache — consistent across `Preload`, `MemoryMapped` and `Lazy` modes; DNA
  `dump()`, integer prefix counts, true fuzzy queries, deprecated `force_lazy_mode` no-op.

### Phase 18 additions

- **`profile` numerical guardrails (`02-F2`)**: deterministic multi-peak `lambda0` pool with
  parallel single-threaded LM fits (rayon) — `--threads 1` and `--threads 20` bit-identical;
  basin clustering with fragment merging and cross-round CV selection; G1–G8 reliability fields
  in `report.json.reliability` (SE/Jacobian & CI bounds 15%/25%, ~2x cross-basin folding
  disagreement, `error_kmer_fraction > 0.10` error-mass guardrail, biological priors as advisory
  `high -> medium` unless `--strict-bio`); `--write-low-confidence` exits `8` (default `6`) with
  byte-identical complete atomic report bundles; `round_index`/`round_number` consistency,
  `schema_version`, `--lambda` physical meaning (`lambda0`, not homozygous peak depth), and
  `recommended_smudgeplot_lambda`.
- **`profile` interoperability**: `--hist-format rk-jf|meryl`, meryl column-order `rc=4` guard
  with hint, tolerant `#`/blank/header parsing, input summary echo and
  `histogram_truncation_suspected` detection.
- **`smudgeplot` (`02-F1`)**: global-minimum lambda guarantee around un-truncated float best
  lambda, `.9` regression tests and 100 perturbation grids, `--input-format auto|smu3|official`
  (official `.smu` support), `rc=6` with diagnostics when no usable lambda exists.
- **`lineage-audit` three-layer content check (M1)**: `fastq-stats` `input_file_sha256` and fixed-seed
  KMV sampled keys/counts, canonical-aligned hit and Wilson 95% lower bound plus
  `count_exact_fraction` rules catching A/B sample swaps with identical read/length budgets
  (`rc=4`), with explicit non-identifiability boundary fields in the report JSON.
- **`histogram -i` streaming**: direct FASTQ/FASTA (`-k`, optional `-C`) to two-column JF-compatible
  `coverage\tfrequency` without requiring an intermediate `.rkdb`, 100% identical to DB histogram.
- **CLI contract v1 (`P2-1`, `P2-2`)**: `MIN_K=1`, `MAX_K=64`, `COMPACT_MAX_K=32` shared constants
  (`count -k` range `1..=64` consistent between `--help` and error); compact engine fallback
  stderr warning and `--strict-engine`; single `MergeArgs` (`-i a -i b` via `ArgAction::Append`,
  `--batch-size` default `100000`, `-t/--threads` with deprecated `num-threads` alias);
  `query -L` deprecation stderr warning while preserving `--no-load` meaning.
  See `docs/cli-contract.md` and `docs/migration-from-jellyfish.md`.
- **Distribution & five-source governance (`P2-5`, `P2-6`)**: `0.6.0` across all sources, clean
  `cargo package` include list (no `.planning`/`.opencode`), clean crates.io metadata
  (`repository`, `homepage`, `documentation`, authors), `pyproject.toml` distribution `rustkmer`
  (`dynamic = ["version"]`, module `pyrustkmer`), `pyrustkmer` zero-top-level alias wheel with
  `Requires-Dist: rustkmer>=0.6` verified by offline 4-scenario `pip check` tests, static musl
  release binaries via `.github/workflows/release.yml`, PyPI Trusted Publishing and crates.io
  Trusted Publishing workflow jobs, `packaging/bioconda/meta.yaml`, `CITATION.cff`, GitHub Pages
  workflow deployment with HTTP 200 post-deploy check, and `examples/snakemake/` wrapper.

### Known scope boundaries and follow-ups for `0.6.1`

- Real-data verification bottom line met: public Arabidopsis F1 `tests/fixtures/profile/ara_F1_21.hist`
  (`k=21`) default `profile` (`--lambda` omitted) recovers `L` within documented neighborhood
  (~155.0 Mbp) with `grade=high` and finite CI, alongside 50/50 held-out synthetic truth cases and
  8/8 polyploid extension cases. Additional public real datasets toward target >=3
  within the 10-workday timebox are tracked for `0.6.1` follow-up in
  <https://github.com/zhangtaolab/rustkmer/issues/29> per plan §18b item 10 timebox rule.
- PyPI project pre-registration (`0.6.0.dev0`) and PyPI/crates.io Trusted Publisher OIDC setup are
  external account actions documented in `docs/release-runbook.md`; Bioconda upstream recipe PR
  merge is explicitly not a `0.6.0` release blocker.
