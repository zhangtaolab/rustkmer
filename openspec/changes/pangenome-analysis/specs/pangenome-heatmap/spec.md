# Spec Delta

## Purpose

Provides a heatmap visualization of a pan-matrix similarity/distance matrix so users can inspect pairwise k-mer relationships visually without exporting to external plotting tools.

## ADDED Requirements

### Requirement: Heatmap rendering option and output destination

`pan-matrix` SHALL provide `--heatmap [FILE]` (optional path) rendering an SVG heatmap of the computed matrix. With `FILE` omitted, the path defaults to `<matrix-stem>.heatmap.svg` only when `-o` is a file; a stdout matrix without a path exits code 2 (`USAGE`). The path SHALL be prechecked before loading inputs (mirroring `precheck_output_path`) and published atomically via `AtomicFileWriter`.

#### Scenario: Heatmap SVG emitted next to matrix file

- **WHEN** `pan-matrix -o matrix.tsv --heatmap` runs with a selected metric
- **THEN** an SVG heatmap is written to `matrix.heatmap.svg`, with one cell per sample pair

#### Scenario: Explicit heatmap path

- **WHEN** `pan-matrix --heatmap custom.svg` runs
- **THEN** the SVG is written to `custom.svg` regardless of the matrix output destination

#### Scenario: Stdout matrix without heatmap path rejected

- **WHEN** the matrix output is stdout and `--heatmap` is given without a path
- **THEN** the command exits with code 2 before loading inputs

### Requirement: Heatmap value, scale, and legend

The heatmap SHALL render the matrix `values` (the selected metric's numeric entries). Cell colors SHALL map monotonically through a perceptual color scale: similarity metrics (Jaccard/containment) SHALL use a fixed `[0,1]` domain; shared-count metrics SHALL use a log scale. The SVG title/legend SHALL identify the metric name, the scale mode (linear `[0,1]` or log), and the containment orientation. Sample labels SHALL be passed through `svg::escape`.

#### Scenario: Similarity scale fixed

- **WHEN** the selected metric is a similarity in `[0,1]`
- **THEN** cell colors map over the fixed `[0,1]` domain and the legend states the linear scale

#### Scenario: Shared-count log scale

- **WHEN** the selected metric is a shared k-mer count
- **THEN** cell colors map over a log scale and the legend states the log scale and metric name

#### Scenario: Labels escaped

- **WHEN** a sample label contains XML-special characters
- **THEN** the rendered label is escaped via `svg::escape` and the SVG remains well-formed

### Requirement: Heatmap labels and ordering

The heatmap SHALL label rows and columns with the sample labels and SHALL use the same sample order as the matrix.

#### Scenario: Labels match matrix

- **WHEN** the heatmap is rendered for a matrix with labels L1..Ln
- **THEN** row and column labels are L1..Ln in the matrix's order

### Requirement: Heatmap large-N warning

The heatmap SHALL emit a stderr warning when the sample count N exceeds a named threshold (default 100), because the rect grid grows as N²; rendering SHALL still proceed.

#### Scenario: Large-N warning emitted

- **WHEN** N exceeds the warning threshold
- **THEN** a stderr warning naming N and the threshold is emitted and the SVG is still rendered

### Requirement: Heatmap output overwrite protection

Heatmap output SHALL follow the project's anti-overwrite conventions: an existing target without `--overwrite` is refused with code 3 (`OUTPUT_EXISTS`).

#### Scenario: Existing heatmap refused

- **WHEN** the heatmap target file already exists and `--overwrite` is not given
- **THEN** the command exits with code 3 and leaves the existing file untouched

### Requirement: Heatmap input surface and k-mer size constraint

The heatmap path SHALL inherit pan-matrix input handling (`--min-count` default 1, `-C/--canonical`, `--db-format`, `--file-list`, `--labels`, and `.rkdb/.jf/.kmc` auto-detection) and SHALL accept only k≤64. A k>64 input SHALL be rejected by the inherited `open_leaf_pair_stream` path with code 4 (`INPUT_INVALID`) and a message stating the k≤64 limit; mixed-k inputs SHALL be rejected as inherited.

#### Scenario: Large-k input rejected (inherited)

- **WHEN** an input database has k>64
- **THEN** the command exits with code 4 and a message stating the k≤64 limit (inherited behavior verified)

#### Scenario: Mixed-k rejected

- **WHEN** inputs have differing k
- **THEN** the command rejects them as pan-matrix does (inherited)
