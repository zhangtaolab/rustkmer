# Phase 19 Multi-Tool Fair Benchmark Framework (`scripts/bench/multi_tool/`)

Reproducible, pinned multi-tool k-mer counting benchmarks with canonical parameter alignment and a
hard `count_pass` admission check (never using JF's default-truncated `histo` sum as total observations).

## 1. Pinned environment

Built and verified on `linux/arm64` (`linux/amd64` supported by the same Dockerfile via multi-arch micromamba & Bioconda packages):

| Component | Pin | Source / verification |
|---|---|---|
| Base image | `debian:bookworm-slim` | Docker Hub |
| Micromamba | `2.10.0-1` | Official GitHub release asset, SHA-256 verified per arch in `Dockerfile` |
| Jellyfish | `2.3.1` (built from source) | Official release tarball, SHA-256 `ee032b57…0fcd` verified; `CXXFLAGS="-O3 -DNDEBUG -std=c++11" --disable-htslib` |
| KMC | `3.2.4` | `bioconda::kmc=3.2.4` (explicit `bioconda::` namespace) |
| meryl | `1.4.2` | `bioconda::meryl=1.4.2` |
| DSK / FastK / ntCard | `2.3.3` / `1.2` / `1.2.2` | `bioconda::dsk=2.3.3`, `bioconda::fastk=1.2`, `bioconda::ntcard=1.2.2` |

- Conda packages are installed with `--strict-channel-priority` and explicit `bioconda::` namespaces.
  Conda `jellyfish` (a name collision with Python `jellyfish` on conda-forge and outdated JF 2.2.10 on Bioconda)
  is **never installed**; `verify_install.py` asserts it is absent from `conda-explicit.lock`.
- Exact resolved package URLs are committed in `conda-explicit.aarch64.lock`.
- Build-time empirical gate (`verify_install.py`): the Docker image **fails to build** unless JF, KMC and meryl
  match an independent Python `Counter` oracle exactly on canonical and non-canonical runs, KMC `-ci1`
  keeps all singletons, KMC `-cs1000000` does not truncate counts >65535 (verified up to `500,000`),
  KMC reads gzipped FASTQ via `-fq`, JF `--timing` emits `Counting`/`Writing` segments and JF `-g` gzip
  generator input works. Verified environment manifest is committed in `verified_environment.aarch64.json`.

### Verified upstream CLI facts (measured from source & binaries, not assumed)

1. **JF 2.3.1 has no built-in zlib/bz2/lzma decompressor.** From `configure.ac` and `include/jellyfish/stream_manager.hpp`,
   positional input files are opened via plain `std::ifstream` (`file_stream`) and `.jf` input peek fails with
   `Unsupported format` on compressed bytes (the local host JF also aborts with `rc=-6` on `.gz`).
   JF's native compressed-input paths are **external generators (`-g` command file, e.g. `gzip -dc '<file>'`)**
   and **`decompressor | jellyfish ... /dev/stdin`**. The aligner supports both and `p19_abba_benchmark.py`
   measures both side-by-side on `.fq.gz`, taking JF's best (decompression time & RSS included via
   process-tree RSS sampling + GNU time).
2. **meryl canonical alphabet is `A<C<T<G` (`ACTG`), not ASCII `A<C<G<T`.** meryl's internal 2-bit code picks
   a canonical representative of `{s, rc(s)}` that for ~17% of keys is the reverse complement of ASCII `min(s, rc(s))`.
   Its equivalence classes `{s, rc(s)}` and counts are identical. For cross-tool canonical comparison:
   - `distinct` (line count of `meryl print`) and `total_observations` (sum of counts) are **invariant** to key renaming,
     so they need no adjustment;
   - for key-level / sampled-key comparison, canonical keys are normalized to standard ASCII `canonical(k) = min(k, rc(k))`
     (`count_pass.normalize_canon_dict`, and stream mode puts both `q` and `rc(q)` in `want` then canonicalizes matches).
     Verified in container that normalized meryl `count` equals the standard canonical Python oracle 100% exactly.
3. **KMC requires explicit `-fa` for FASTA or `-fq` for FASTQ** (default mode is FASTQ), canonical by default,
   `-b` turns off canonical transformation, `-ci1` keeps singletons, `-cs1000000` prevents count truncation.

## 2. Parameter alignment (canonical default)

| Tool | Aligned arguments |
|---|---|
| rustkmer | `count -k K -i IN -o OUT -t T -C --engine countengine` (default engine; internal S1/S2 strategy chosen adaptively, no user knob) |
| Jellyfish 2.3.1 | `count -m K -s {80M,160M,320M} -t T -o OUT --timing OUT.timing -C IN` — each `-s` is a separate arm, best fixed-grid arm selected by median end-to-end wall |
| KMC 3.2.4 | `kmc -kK -ci1 -cs1000000 -tT (-fa|-fq) [-b] IN OUT_PREFIX TMP_DIR`; dump via `kmc_tools transform OUT_PREFIX dump FILE` |
| meryl 1.4.2 | `meryl count k=K threads=T IN output OUT_DIR` (`count-forward` for non-canonical); print via `meryl print OUT_DIR` (`kmer\tcount`) |

## 3. `count_pass` admission

`count_pass` checks, per tool:
1. **distinct** = exact line count of full native `dump` (`#` header lines excluded).
2. **total_observations** = direct `awk` sum of every emitted count (never JF `histo` sum). `awk` reads dump
   via pipe with producer `stderr` redirected to a temp **file** (never `stderr=PIPE`, preventing 64 KiB pipe-buffer deadlock).
3. **Expected exact values**: on Benchmark A we assert the audit-pinned exact constants `distinct = 36,832,270`
   and `total_observations = 140,000,000` for every tool.
4. **≥2,000 sampled keys** (default 4,000 strided keys) plus up to 64 absent-key probes must match exact counts
   for every tool, cross-checked independently via `jellyfish query`.

## 4. Reproduce

```bash
# 1) Build pinned image (runs verify_install.py gate inside build)
bash scripts/bench/multi_tool/build_container.sh rustkmer-p19-multitool:pinned

# 2) Unit tests (aligner, count_pass, render_report, per-core gate) — stdlib only
python3 -m unittest scripts.bench.tests.test_multi_tool \
  scripts.bench.tests.test_render_report_v19 \
  scripts.bench.tests.test_p19_per_core_gate

# 3) Run Benchmark A inside the pinned container (host script orchestrates docker run, identity mounts)
python3 scripts/bench/multi_tool/run_benchmark.py \
  --docker-image rustkmer-p19-multitool:pinned \
  --input /path/to/synth_reads_2m.fq \
  --k 31 --canonical --threads 20 \
  --tools jellyfish,kmc,meryl,rustkmer \
  --blocks 3 \
  --count-pass-mode stream \
  --expected-distinct 36832270 --expected-total-obs 140000000 \
  --work-dir /tmp/rk_multi_tool_a \
  --out scripts/bench/baselines/multi_tool/benchmark_a_k31_t20_container.json \
  --label benchmark_A_2m_reads_k31_canon_t20_pinned_container

# 4) Re-render docs/benchmark-report.md and verify CI sync
python3 scripts/bench/render_report.py
python3 scripts/bench/render_report.py --check
```
