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

The input is headerless, contains exactly two unsigned-integer columns (`coverage frequency`), and has strictly increasing coverage. Blank lines, comments, extra columns, and duplicate coverage rows are rejected. The complete original table is retained for diagnostics; fitting may remove the zero-coverage row, final row, low-coverage rounds, or rows above `--max-kmercov`.

Important options:

- `--lambda`, `--bias`, and `--repetitiveness` set initial values, not fixed fitted values.
- `--topology 0` selects the full model, a positive integer selects one explicit topology, and `-1` evaluates all explicit topologies for the requested ploidy.
- `--max-kmercov` limits fitting only. `model.tsv` still covers every original input row.
- The output path must not already exist. Analysis and rendering finish before a temporary report directory is renamed into place.

## Fitting, scores, and candidate selection

Every converged and non-converged candidate returned by the high-level analysis remains in `candidates.json`. Failures, exhausted rounds, and unavailable scores are retained as diagnostics. `progress.txt` provides a plain-text audit trail.

Candidate selection uses post-error-cutoff transformed RSS. Candidates within 20% relative RSS use the documented heterozygosity tie-break; exact ties preserve round/peak/topology generation order. This candidate score is distinct from the optimizer's fitting-interval RSS and from the `all`, `full`, and `unique` L1 fit fractions in the final report.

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
