# Smudgeplot Guide

`rustkmer smudgeplot` analyzes sparse Hamming-1 k-mer coverage pairs using only the Rust database, pair-search, aggregation, and inference cores. It does not require FastK, Smudgeplot, R, matplotlib, or another scientific executable.

## RKDB and SMU workflows

Start from an existing RKDB and choose the low-count threshold explicitly:

```bash
rustkmer smudgeplot \
  --database genome.rkdb \
  --lower-count 10 \
  --output-dir smudge-results
```

Or reuse a headerless three-column SMU frequency table:

```bash
rustkmer smudgeplot \
  --smu pairs.smu \
  --output-dir smudge-results \
  --min-coverage 6 \
  --max-coverage 100 \
  --noise-filter 1000
```

SMU columns are `covB covA freq`, where `covB <= covA` is minor coverage and `covA` is major coverage. Duplicate coordinates are merged with checked arithmetic and output is normalized into total-coverage/minor-coverage order. A two-column raw pair list is rejected rather than silently aggregated.

`--database` and `--smu` are mutually exclusive. `--lower-count/-L` is required for RKDB extraction and has no hidden default. `--max-pair-coverage` defaults to 1000 and limits the count sum used during degree filtering and pair retention.

## Canonical and oriented pair semantics

The pair core canonicalizes every database key defensively, merges reverse-complement classes before applying `L`, and expands each non-palindromic canonical class into both orientations. Palindromes expand once. A retained pair differs at exactly one base, has count sum within the configured maximum, and has degree one at both ends among eligible neighbors.

By default, the two oriented representations of a physical pair are counted separately, matching the current symmetric-pair convention. `--canonical-pairs` deduplicates them after oriented degree filtering. The historical omission of `minor == 500` is disabled by default and can be requested only with `--legacy-exclude-minor-500`.

## Local aggregation and fishnet labels

These are separate annotations and must not be interchanged:

- **Local peak IDs** come from deterministic frequency-descending aggregation in a Manhattan diamond controlled by `--distance`. Peak `0` means noise/unassigned and `-1` means masked error. `--noise-filter` defaults to 1000. Error masking is enabled unless `--no-mask-errors` is supplied.
- **Local rounded structures** use each local peak's mode center divided by lambda, rounded ties-to-even. Multiple local peaks can merge into one local structure.
- **Fishnet structures** assign each non-error cell independently to strict-open coverage intervals for `A^a B^b`, with `b = 1..8`, `a >= b`, and `a+b <= 16`. Noise/unassigned local rows can still enter the fishnet.

`peaks.sma` deliberately contains final fishnet labels for workflow compatibility. `local_peaks.tsv` contains numeric local peak IDs and local rounded structures. Cells outside the fishnet are labeled `unassigned`; masked cells are labeled `error` in these diagnostic tables.

## Lambda stages

Without `--lambda`, the current three-stage search evaluates:

1. A coarse grid from `trunc(min_coverage)+0.05` to `trunc(max_coverage)+0.05`, step 2, stop-exclusive.
2. A medium grid around `trunc(best)`, offsets `-1.9..1.9`, step 0.2.
3. A fine grid around `trunc(best)`, offsets `-0.19..0.19`, step 0.01, followed by a `best/2` check.

For each candidate, fishnet centrality is the frequency-weighted mean of absolute mode-center deviations from the theoretical `a*lambda` and `b*lambda`, normalized by lambda. Lower is better; the first minimum wins ties. All points, including the half-lambda check, are written to `centrality.tsv` and `centrality.svg`.

With fixed `--lambda`, no automatic search is claimed and both centrality files are omitted. JSON records `centrality.status = not_run_fixed_lambda`.

## Outputs

- `pairs.smu`: normalized three-column sparse coverage-pair table.
- `peaks.sma`: `covB covA freq smudge`, with final fishnet labels.
- `local_peaks.tsv`: coordinates, frequency, numeric local peak ID, and local rounded structure.
- `smudge_report.tsv`: one row per fishnet structure with size, fraction, mode `covB/covA`, and centrality at the final lambda.
- `centrality.tsv`, `centrality.svg`: automatic-search diagnostics only.
- `smudgeplot.svg`: GitHub-style linear heatmap with a 40×40 weighted two-dimensional histogram, 32-colour Viridis ramp, firebrick marginal histograms, structure fractions, and expected fishnet centers. Coordinates are `x = B/(A+B)` in `0..0.5` and `y = A+B`.
- `smudgeplot.log10.svg`: the same matrix using `log10(density)` colour scaling; zero-density cells remain at the bottom of the ramp. Linear and logarithmic views share exactly the same analysis result.
- `smudgeplot.points.svg`: the original sparse point/fishnet diagnostic. Circle radius is `2 + 8*sqrt(freq/max_freq)` pixels; color scales by `log10(freq)/log10(max_freq)`.

For heatmap display only, diagonal `A == B` cells contribute twice their SMU frequency, following the current upstream renderer. Marginal histograms always use the original SMU frequencies. SMU frequencies are weights for compressed pairs; no KDE, Python, R, or external plotting runtime is used.
- `summary.txt`: input, lambda source, local totals, fishnet unassigned fraction, descriptive dominant copy number, structures, and biological warnings.
- `report.json`: schema/version, input SHA-256, options, extraction and local statistics, grid stages, separate local/fishnet summaries, unassigned fraction, and warnings. Non-finite values, if encountered at a reporting boundary, become JSON `null` rather than invalid `NaN` tokens.

Fractions use the non-error genomic pair-frequency denominator, which includes local noise label 0. Absolute frequencies are k-mer-pair frequencies under the selected oriented/canonical convention, not direct counts of heterozygous loci.

## Biological caveats

The dominant copy number is a descriptive summary of fishnet pair frequency, not an evolutionary ploidy prediction. AB can represent heterozygosity, recent duplication/paralogs, or erroneous pairs. Repeats can inflate apparent copy number, while divergent homologs can eliminate one-SNP pairs and deflate it. AAAB and AABB describe different copy-number patterns and are not interchangeable. Coverage bias, high error rates, high repetitiveness, and homolog divergence require cautious interpretation.
