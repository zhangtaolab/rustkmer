# Smudgeplot validation fixtures

- `fmlo_pairs.tsv`: 1,000 real two-column k-mer-pair coverage rows from Smudgeplot v0.2.5's public test data (`fmlo_smaple_cov_file.tsv`, original filename spelling preserved at source).
  - URL: https://raw.githubusercontent.com/KamilSJaron/smudgeplot/v0.2.5/tests/testthat/fmlo_smaple_cov_file.tsv
  - 8,038 bytes; SHA-256 `4528c1312eb6bbe1d9e31f1a1bc42463261f21b8b3d2b31b061c8f4d312b2665`.
  - Historical public tests document haploid coverage 207±10 and a triploid dominant structure. They are read as numerical expectations only; no reference R code is executed.
- `fmlo.smu`: deterministic aggregation of the same real rows into the current three-column `(covB,covA,freq)` representation. The two input values are sorted into minor/major coverage, duplicate cells are summed, and rows are sorted by total then minor coverage.
  - 989 cells representing 1,000 pairs, 9,928 bytes.
  - SHA-256 `1ff7d1d099a2c68fe9e114548a8f698119843febaea7ec6df9f880bdbb3b36d9`.
  - Hermes's independent formula-level oracle for the current `all` workflow (noise-filtered local aggregation sorted by `(covA,covB)`, integer-truncated subsequent lambda grids) yields lambda 186.01, dominant `AAB` (51.2% of all pairs), and descriptive copy number 3. An earlier raw-row-order diagnostic gave 198.0 / 56.5%; that is not the current sorted workflow and is retained only as an investigated discrepancy, not the acceptance target. The historical v0.2.5 expectation 207±10 belongs to its older R estimator.
- `current_workflow_oracle.py`: the independently authored, standard-library-only development oracle for the calculation above. Run `python3 tests/fixtures/smudgeplot/current_workflow_oracle.py` to print the lambda stages, AAB fraction and descriptive copy number. It neither imports nor executes Smudgeplot/R and is not used by rustkmer or Cargo tests.

No reference scientific implementation is included or executed. Only numerical fixtures and independently authored oracle generators are vendored.

## Phase 18 additions (`02-F1` global-minimum fix fixtures)

- `synth_lam19_6.smu`: original synthetic three-column `covB covA freq` input from report 02 `02-F1` (SHA-256 `17fa9f6b72da72872f136a477d339ea34f0889ef9954bbb95d30a0ecb826ff0d`, 252 bytes), which triggered non-monotonic truncation under the old `.trunc()` window rule. With Phase 18 float-centered windows and global-minimum retention, default grid returns `lambda=40.0` (`centrality=0.025`) and `--min-coverage 15 --max-coverage 30` returns `lambda=20.0` (`centrality=0.05`), each exactly equal to the global minimum evaluated centrality.
- `diploid_pairs.smu`: original real diploid `pairs.smu` input from report 02 `02-F1` (SHA-256 `9a75482f0ef75368d2086a48d696a49b6885d157873ce78972b92e8c25deb96b`, 2.7 KiB). Automatic default grid now returns `lambda=20.0`, `dominant_copy_number=2`, `AB` fraction ≈ 95.18%, with returned centrality strictly equal to the global evaluated minimum (`0.0641525947`).
- Historical note: `fmlo.smu` and `current_workflow_oracle.py` above describe the pre-Phase-18 integer-truncated oracle (`lambda 186.01`). Phase 18 replaces truncation with float-centered windows and global minimum tracking; on `fmlo.smu` (max-coverage 400) this evaluates and returns the true evaluated optimum `lambda 186.29` (float stage windows `[6.05, 400.05)`, `[184.15, 187.95)`, `[186.16, 186.54)`), with `AB`/`AAB` structure interpretation unchanged (`AAB` ≈ 51.2%, dominant copy number 3). The Python oracle file is retained unchanged as historical evidence of the old behavior.
