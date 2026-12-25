# Genome Profile Guide

`rustkmer profile` fits the independent Rust `rustkmer::profile` core to a two-column k-mer histogram. It implements the GenomeScope-style polyploid mixture mathematics directly; it does not invoke GenomeScope, R, an external optimizer, or a reference executable. Numerical agreement with another implementation is not implied unless independently tested.

## Mathematical scope

For ploidy `p = 1..6`, the model is a mixture of negative-binomial components centered at `lambda, 2*lambda, ..., 2p*lambda`. The `bias` parameter controls overdispersion; the Poisson distribution is the limiting low-bias case. Integer partitions and their refinement order determine k-mer heterozygosity probabilities. Repetitiveness contributes ordered two-copy partition combinations. Fitting supports the full rate simplex (`topology = 0`) and the explicit reference topology catalog.

The default objective is transformed least squares with exponent 1:

```text
observed(x) = x^transform_exp * frequency(x)
fitted(x)   = x^transform_exp * full_model(x)
```

The linear genome-length parameter is profiled out analytically. The optimizer uses deterministic bounded Levenberg-Marquardt trials, six heterozygosity starting patterns, peak hypotheses, and successive low-coverage trimming rounds. `--transform-exp` defaults to 1; it is not a display-only option.

## Native FASTQ-to-histogram workflow

No external k-mer counter or text-aggregation utility is required. Count one or more local FASTQ/FASTA inputs (including gzip-compressed FASTQ), convert the resulting RKDB, and fit the histogram:

```bash
rustkmer fastq-stats \
  --kmer-length 31 \
  --input sample_1.fastq.gz sample_2.fastq.gz \
  --output sample.fastq-stats.json

rustkmer count \
  --k 31 \
  --canonical \
  --threads 4 \
  --input sample_1.fastq.gz sample_2.fastq.gz \
  --output sample.k31.rkdb \
  --format binary

rustkmer histogram \
  --database sample.k31.rkdb \
  --output sample.k31.hist

rustkmer lineage-audit \
  --fastq-stats sample.fastq-stats.json \
  --database sample.k31.rkdb \
  --histogram sample.k31.hist \
  --output sample.k31.lineage-audit.json
```

`rustkmer fastq-stats` reads the complete plain-text or gzip-compressed FASTQ streams and reports reads, bases, read-length bounds, non-ACGT bases, total k-length windows, and valid all-ACGT windows per file and in total. For the same inputs and k, `totals.valid_kmer_windows` is an independent expected value for the count command's total k-mer observations and the histogram's coverage-weighted total. The command validates malformed or truncated records, uses checked 64-bit aggregates, and never overwrites an existing JSON report.

`rustkmer histogram` streams the RKDB and writes `coverage<TAB>distinct_kmer_frequency` for every integer coverage from 1 through the maximum observed count. Missing coverage values are emitted with zero frequency so the downstream fit retains those bins. Its summary reports distinct entries, the coverage-weighted k-mer total, and maximum coverage. Existing output paths and malformed, truncated, empty, or unsupported databases are rejected.

`rustkmer lineage-audit` independently rescans the RKDB and histogram. It checks k, reads and bases, valid k-mer windows, distinct k-mers, total count observations, and the complete coverage-frequency vector—not only aggregate totals. Optional `--expected-reads` and `--expected-bases` reconcile publisher metadata. A mismatch writes a deterministic diagnostic JSON report and exits nonzero; output is written atomically and existing paths are never overwritten.

For paired-end ENA runs, do not assume that `read_count` is the combined record count of both mate FASTQs. Check the run XML (`ENA-SPOT-COUNT`) and experiment layout (`PAIRED`): when each mate has one record per spot, the combined expected record count is `2 × ENA-SPOT-COUNT`, while `ENA-BASE-COUNT` already describes bases across the run. Resolve this metadata semantic before changing any scientific count.

## Command

```bash
rustkmer profile \
  --input sample.hist \
  --output-dir profile-results \
  --kmer-length 21 \
  --ploidy 2 \
  --topology 0 \
  --rounds 4 \
  --start-shift 5
```

With the default `--hist-format rk-jf`, rows are two unsigned-integer columns `coverage frequency` (distinct-mer frequency second) with increasing coverage; `#` comment lines, blank lines, and a single leading column-header row are tolerated. With `--hist-format meryl`, columns are meryl's reversed `frequency<TAB>count` (distinct-mer count first, coverage second). Feeding reversed `meryl` columns as default `rk-jf` triggers non-monotonic first-column detection and fails with exit code 4 and a stderr hint to check `--hist-format meryl` rather than fitting garbage `L`. Possible FastK `32,767` clip pile-up or high-coverage tail truncation sets `histogram_truncation_suspected: true` in `report.json` and emits a stderr warning.

Important options:

- Omit `--lambda` for automatic multi-peak multi-start search. `--lambda` is the **initial haploid effective k-mer coverage `lambda0`** (monoploid effective coverage initial guess), **not** the homozygous peak mean depth. `--bias` and `--repetitiveness` also set initial values, not fixed fitted values.
- `--topology 0` selects the full model, a positive integer selects one explicit topology, and `-1` evaluates all explicit topologies for the requested ploidy.
- `--max-kmercov` limits fitting only. `model.tsv` still covers every original input row.
- `--threads` sets candidate-fit parallelism (default `0` = all CPU cores). Each candidate fit is single-threaded with fixed floating-point order and tasks are canonically ordered before selection, so `--threads 1` and `--threads 20` produce bit-identical parameters and estimates.
- **Output directory reuse policy**: a missing directory or an **existing empty directory** is accepted; an **existing non-empty directory** returns exit code 3 (`OUTPUT_EXISTS`) and preserves existing files unless `--overwrite` is passed. Publication is atomic via a sibling temporary directory and rename (applies on both success and failure reports). See [Migration from Jellyfish](../migration-from-jellyfish.md).

## Multi-start search, basin clustering, and candidate selection

`profile` builds a deterministic multi-peak `lambda0` pool (foldings of prominent interior spectral peaks above the coverage>=3 error tail plus a geometric grid across the plausible monoploid range). Candidates are evaluated across low-coverage trimming rounds in a dedicated rayon pool and sorted by canonical `(round, topology, start_lambda_bits)` before any reduction, so thread count never changes selected results.

Candidates (both converged and non-converged) are clustered into parameter-proximity basins over `(lambda, heterozygosity, repetitiveness)`, with fragment merging so close physical modes are unified. Each basin summarizes cross-start distinct initial value count (`start_count`), rounds present, cross-round CV of `lambda` and `L`, `best_post_error_rss`, SE/CI health (`reliable_stats`) and selection pathology (`pathological_bio`, including collapsed near-zero-het repeat modes and `unique_length / L < 0.1` repeat-collapse modes).

Selection tiers prefer basins with healthy statistics and non-pathological parameters. Within a tier the deterministic comparator prefers converged representatives, then combines `best_post_error_rss` with cross-round CV consistency (within 1% relative RSS, lower cross-round CV then broader cross-start/round support), and breaks exact ties by fixed `(round_index, topology_index, start_lambda_bits)`. `candidates.json` and `progress.txt` retain the full candidate and diagnostic audit trail.

## Reliability grading (`reliability`) and exit codes

`report.json.reliability` embeds the G1–G8 reliability assessment (`grade` is `high`, `medium`, `low`, or `degenerate`):

- Hard statistical identifiability checks: SE availability and positive finite SEs with no rank-deficiency warnings (`jacobian_se_ok`), non-null finite CIs (`ci_intervals_present`), CI width bounds (`haploid_length` relative CI width `> 15%` caps `high` to at most `medium`; `> 25%` forces `low`), cross-round CV (`<= 5%`), reliable non-pathological cross-basin agreement on `L` (~2x folding factor with `ratio >= 1.9` among comparably supported basins flags `multi_start_disagreement`), `error_kmer_fraction = error_kmers / total_kmer_observations <= 0.10` (above 10% sequencing-error k-mer mass, error noise overlaps heterozygous signal), and start failure fraction `<= 0.40`.
- Biological priors (`repetitiveness >= 0.95`, `het >= 0.2`, `unique_length / L < 0.1`) are **advisory** (`high -> medium`, never a standalone hard reject) unless `--strict-bio` is passed, which turns strong prior violations into `low`.

| `grade` / outcome | Default | With `--write-low-confidence` |
|---|---|---|
| `high` / `medium` | `rc = 0` | `rc = 0` (grade and report files unchanged) |
| `low` / `degenerate` / all fits failed | `rc = 6`, full atomic report still written | `rc = 8`, identical complete report bundle |

No legacy low-confidence alias exists. `selected.round_index` is 0-based and `selected.round_number` is `round_index + 1` (legacy `round` remains a deprecated alias equal to `round_index`); `summary.txt` prints `selected round_index=...` and `round_index` is cross-checkable with `candidates.json`. `Notes:` and `Warnings:` sections are separated; under `Warnings: none` no `- ` bullet lines appear. `report.json` includes `lambda_meaning` and `recommended_smudgeplot_lambda` (monoploid effective coverage reference for `smudgeplot`). Reproducible zero-`--lambda` truth gates live in `scripts/verify_profile_truth_gate.py` and `tests/profile_reliability_guardrail_tests.rs`.

## Estimates and uncertainty

The report includes haploid, unique, and repeat genome lengths; total heterozygosity and homozygosity; repetitiveness; bias/read duplication; mean k-mer coverage; and read error rate. Error k-mers come from the low-coverage residual after the first residual below 1, not from a separate negative-binomial mixture component. Read error rate is a per-base estimate derived from the coverage-weighted error fraction and k-mer length.

Parameter intervals are simple `estimate +/- 2SE` intervals, with physical bounds applied. Genome-length intervals propagate the lambda interval. A missing or singular covariance estimate produces `NA` in `summary.txt` and `null` in JSON; it is never replaced by zero uncertainty.

## Outputs

- `summary.txt`: readable estimates, min/max intervals, model scores, selected round/topology/peak, error cutoff, and warnings.
- `report.json`: schema and rustkmer versions, input SHA-256, all options, selected candidate, named parameters and SEs, estimates, scores, and warnings.
- `model.tsv`: `coverage observed full_model unique_model repeat_model error_residual` for every original row. Repeat is `max(full-unique,0)`. The signed error residual is preserved, including negative values.
- `candidates.json` and `progress.txt`: candidate-level convergence, RSS, score, lambda, heterozygosity, selection reason, and diagnostics.
- `plot.svg`: observed, full, unique, repeat, and display-clamped error curves with coverage and frequency units.
- `plot.log.svg`: the same model with the documented vertical transform `log10(max(y,1))`.

The SVGs are generated by rustkmer and are not byte-for-byte reproductions of any reference plots. Automatic limits are finite; lambda and error-cutoff markers are drawn when inside the selected range.

## Limitations

Use canonical k-mer counts, sufficient coverage per haplotype, and low-error reads. Low coverage, high error rates, repeats, biased libraries, truncated high-coverage tails, and divergent homologs can make the optimum unstable or misleading. A converged fit is not proof of biological ploidy or genome size. Inspect candidate diagnostics, uncertainty, residuals, and warnings before interpreting the result.
