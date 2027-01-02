# Spec Delta

## Purpose

Computes bounded multi-set k-mer overlap cardinalities across sample databases via a presence-pattern frequency table, with optional venn/upset views, so users can quantify shared and exclusive k-mer content without combinatorial re-streaming.

## ADDED Requirements

### Requirement: Presence-pattern primitive and semantics

`overlap` SHALL build a presence-pattern frequency table by streaming `LabelBits` k-way merge (canonical inputs materialized per sample), counting distinct k-mers by exact presence bitmask (exclusive patterns) in O(U) time/space. The TSV `count` is the exclusive pattern count; inclusive-intersection counts SHALL be derivable by summing pattern supersets. Under a degree cap, only computed combinations SHALL be emitted; uncomputed combinations SHALL NOT appear as zero-count rows.

#### Scenario: Exclusive pattern counts

- **WHEN** `overlap` builds the pattern table
- **THEN** each pattern's count is the number of distinct k-mers present in exactly that sample subset

#### Scenario: Inclusive intersection derived

- **WHEN** an inclusive-intersection count for a combination is requested
- **THEN** it is derived by summing the pattern table's supersets

### Requirement: Sample-count bound

`overlap` SHALL accept at most N=256 samples (inherited `MAX_LABEL_SAMPLES`, `src/algebra/expr.rs:17`); N>256 SHALL be rejected with code 2. N<2 SHALL be rejected with code 2.

#### Scenario: N cap enforced

- **WHEN** N>256
- **THEN** the command exits with code 2 naming the 256-sample limit

#### Scenario: Too few samples

- **WHEN** N<2
- **THEN** the command exits with code 2

### Requirement: Bounded combination derivation

`overlap` SHALL derive combination counts in two modes. Explicit `--combinations` (comma-separated labels/indices/ranges, e.g. `A,B,C` or `0-2`) computes exactly the requested combinations (cap 10000; over → code 2). Auto mode (default) enumerates up to `--max-degree` (default 3, cap 6; over → code 2) and ranks `--top-k` (default 100), enforcing budget B=100000: sum_{d≤max-degree} C(N,d) > B exits code 2 advising a lower degree or explicit combinations.

#### Scenario: Degree cap honored

- **WHEN** `--max-degree d` is given
- **THEN** only combinations of size at most d are derived

#### Scenario: Auto budget enforced

- **WHEN** auto mode's combination space sum_{d≤max-degree} C(N,d) exceeds 100000
- **THEN** the command exits with code 2 advising a lower degree or explicit combinations

#### Scenario: Explicit combination list

- **WHEN** `--combinations` lists specific sample subsets
- **THEN** the output contains exactly those combinations

#### Scenario: Explicit request cap

- **WHEN** `--combinations` requests more than 10000 combinations
- **THEN** the command exits with code 2

#### Scenario: Degree over cap

- **WHEN** `--max-degree` exceeds 6
- **THEN** the command exits with code 2

### Requirement: Ranking and tie-break

Auto mode SHALL rank combinations by count descending, breaking ties by combination label lexicographic ascending, and emit the top `--top-k`.

#### Scenario: Top-k default

- **WHEN** `--combinations` is not given
- **THEN** the output contains the top 100 combinations (or fewer if the space is smaller) ranked by count desc, tie-break label asc

#### Scenario: Tie-break order

- **WHEN** two combinations have equal count
- **THEN** the lexicographically smaller combination label sorts first

### Requirement: TSV primary output and destination

`overlap` SHALL emit a TSV as its primary output via `-o FILE` (default stdout), with columns `combination,degree,count,fraction` (fraction=count/union). `--no-header` SHALL suppress the header; `--json` SHALL emit JSON. Output SHALL follow anti-overwrite conventions (existing target without `--overwrite` → code 3).

#### Scenario: TSV combination counts

- **WHEN** `overlap` runs
- **THEN** the primary output is a TSV with header `combination,degree,count,fraction` and one row per combination

#### Scenario: Default stdout

- **WHEN** `-o` is not given
- **THEN** the TSV is written to stdout

#### Scenario: Existing output refused

- **WHEN** the output target exists and `--overwrite` is not given
- **THEN** the command exits with code 3 (`OUTPUT_EXISTS`)

### Requirement: Optional venn and upset views

`overlap` SHALL offer `--view {venn,upset}` (default none, TSV only) as thin views over the primitive using `src/report/svg.rs`. venn requires N≤3, upset N≥2 (mismatch → code 2). Upset renders full only when sum C(N,d)≤B, else a ranked top-k bar chart labeled partial. View SVG goes to `--view-out FILE`; `--view-out` without `--view`, or `-o`==`--view-out` path, → code 2.

#### Scenario: Venn view for small N

- **WHEN** N≤3 and `--view venn --view-out v.svg` is given
- **THEN** a venn SVG is rendered from the combination counts

#### Scenario: Upset full vs partial

- **WHEN** `--view upset` is given and the full space exceeds B
- **THEN** a ranked top-k bar chart labeled partial is rendered (no zero-count bars for uncomputed combinations)

#### Scenario: View/N mismatch

- **WHEN** `--view venn` is given with N>3
- **THEN** the command exits with code 2

#### Scenario: View-out without view

- **WHEN** `--view-out` is given without `--view`
- **THEN** the command exits with code 2

### Requirement: Telemetry and preflight

`overlap` SHALL support `--progress` (stderr lines: keys processed, pattern-table size, estimated RSS) and SHALL preflight-estimate memory before loading, exiting with code 2 over the documented budget. On non-unix platforms the RSS estimate SHALL report 0.

#### Scenario: Progress lines

- **WHEN** `--progress` is given
- **THEN** stderr receives progress lines naming keys processed and estimated RSS

#### Scenario: Over-budget preflight

- **WHEN** the preflight estimate exceeds the documented budget
- **THEN** the command exits with code 2 naming the estimate and budget

### Requirement: Input surface and k-mer size constraint

`overlap` SHALL inherit pan-matrix input flags (`--min-count` default 1, `-C/--canonical`, `--db-format`, `--file-list`, `--labels`, `.rkdb/.jf/.kmc` auto-detection); `--labels` SHALL name combinations. Cardinalities SHALL be over filtered/canonical-merged retained keys. k>64 SHALL be rejected by the inherited `open_leaf_pair_stream` path with code 4 and a message stating the k≤64 limit; mixed-k inputs SHALL be rejected as inherited.

#### Scenario: Large-k input rejected (inherited)

- **WHEN** an input database has k>64
- **THEN** the command exits with code 4 and a message stating the k≤64 limit (inherited behavior verified)

#### Scenario: Labels name combinations

- **WHEN** `--labels A,B,C` is given
- **THEN** combination rows use the labels A,B,C
