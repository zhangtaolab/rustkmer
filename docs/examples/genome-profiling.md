# Genome Profiling Examples

These workflows use rustkmer for counting, pair extraction, model fitting, reports, and SVG generation. Shell text tools are used only to convert a k-mer dump into the two-column histogram required by `profile`; no GenomeScope, Smudgeplot, R, or reference scientific executable is involved.

## Count to RKDB, then profile and analyze pairs

Count canonical 21-mers into a sorted RKDB:

```bash
rustkmer count \
  --kmer-length 21 \
  --canonical \
  --input reads.fastq.gz \
  --output sample.k21.rkdb
```

Export the records and aggregate them by count. `profile` requires strictly increasing numeric coverage and no header:

```bash
rustkmer dump sample.k21.rkdb --output sample.k21.tsv
awk '!/^#/ {frequency[$2]++} END {for (coverage in frequency) print coverage, frequency[coverage]}' \
  sample.k21.tsv | sort -k1,1n > sample.k21.hist
```

Fit the diploid model and inspect the selected candidate and residual table:

```bash
rustkmer profile \
  --input sample.k21.hist \
  --output-dir sample.profile \
  --kmer-length 21 \
  --ploidy 2 \
  --topology 0
```

Use the same RKDB for pair extraction. The threshold `L` is data-dependent and must be chosen explicitly; 10 is only a command example, not a recommended universal cutoff:

```bash
rustkmer smudgeplot \
  --database sample.k21.rkdb \
  --lower-count 10 \
  --output-dir sample.smudgeplot
```

To use the profile's fitted coverage as a deliberate fixed diagnostic rather than an automatic lambda search, substitute its value and run a separate output directory:

```bash
rustkmer smudgeplot \
  --database sample.k21.rkdb \
  --lower-count 10 \
  --lambda 22 \
  --output-dir sample.smudgeplot.fixed
```

A fixed lambda omits `centrality.tsv` and `centrality.svg`; this is intentional and does not imply that a grid search occurred.

## Real Arabidopsis histogram fixture

The repository includes `tests/fixtures/profile/ara_F1_21.hist`, a real two-column Arabidopsis F1 histogram. Run the documented diploid acceptance configuration directly:

```bash
rustkmer profile \
  --input tests/fixtures/profile/ara_F1_21.hist \
  --output-dir ara-F1.profile \
  --ploidy 2 \
  --kmer-length 21 \
  --lambda 22 \
  --topology 0
```

Inspect `report.json`, `summary.txt`, and `candidates.json` together. The initial lambda is not fixed, and the selected round can differ from the first round. The SVG files are independent rustkmer renderings, not reference-plot reproductions.

## Real SMU fixture

The repository also includes `tests/fixtures/smudgeplot/fmlo.smu`, a real normalized three-column SMU fixture. Reuse it without pair extraction:

```bash
rustkmer smudgeplot \
  --smu tests/fixtures/smudgeplot/fmlo.smu \
  --output-dir fmlo.smudgeplot \
  --min-coverage 6 \
  --max-coverage 400 \
  --noise-filter 1000
```

This exercises the current sorted/all-workflow three-stage centrality search. Compare `peaks.sma` (fishnet labels) with `local_peaks.tsv` (numeric local peaks and local rounded structures), then read the descriptive copy-number warning in `summary.txt` before interpreting dominant structures.

The report includes `smudgeplot.svg` (linear 40×40 Viridis heatmap), `smudgeplot.log10.svg` (log-density heatmap), and `smudgeplot.points.svg` (the original point/fishnet diagnostic). The two heatmaps include marginal histograms, structure fractions, and a colour legend; they are different views of one unchanged analysis.

## Reproducibility and failure behavior

Output directories must be new. Reports are rendered to a temporary sibling directory and moved into place only after all files are written. Invalid options, malformed input, failed fitting, and rendering errors return a nonzero status without a success message. Repeating the same command into separate directories produces deterministic report content apart from the recorded input/output paths.
