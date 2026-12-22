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
