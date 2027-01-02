# Spec Delta

## Purpose

Computes a k-mer collection (openness) curve across multiple databases, reporting how the cumulative union of distinct k-mers grows as samples are added, to characterize pangenome openness without a persistent index.

## ADDED Requirements

### Requirement: Collection curve computation

`collect` SHALL compute the incremental union cardinality of distinct k-mers as each sample database is added, producing one curve point per sample. Cardinalities SHALL be over the filtered (`--min-count`) and canonical-merged retained keys. The core SHALL load samples on demand with bounded counter state (O(U) union histogram, one sample's keys resident at a time), not N resident collections.

#### Scenario: Curve points per sample

- **WHEN** `collect` runs over N databases
- **THEN** it outputs N points, each pairing the number of samples added with the cumulative distinct-k-mer union cardinality at that step

#### Scenario: Single sample

- **WHEN** N=1
- **THEN** the curve is a single point (samples_added=1, union=that sample's distinct count)

#### Scenario: Empty union

- **WHEN** all inputs are empty after filtering
- **THEN** every curve point has union cardinality 0

### Requirement: Dual entry points with normalized shared core

`collect` SHALL be available both as a standalone command and as a `pan-matrix --collect` option, sharing one core routine in `src/pan_collect.rs` that takes a normalized contract (ordered input paths, k, min_count, canonical, ordering/seed). Each entry SHALL map its CLI flags to that contract. `pan-matrix --collect` SHALL skip matrix and clustering computation. Parity SHALL hold for identical normalized contracts.

#### Scenario: Standalone and flag parity

- **WHEN** the same databases are processed via standalone `collect` and via `pan-matrix --collect` with identical normalized contracts (same input order, k, min_count, canonical, seed)
- **THEN** the resulting curve TSV is byte-identical

#### Scenario: Non-default filter parity

- **WHEN** both entries run with the same non-default `--min-count` and canonical setting
- **THEN** the curve TSV is byte-identical

#### Scenario: --collect skips matrix

- **WHEN** `pan-matrix --collect` runs
- **THEN** no pairwise matrix or cluster tree is computed or emitted

### Requirement: Deterministic sample ordering

`collect` SHALL order samples by their input order by default, and the curve SHALL be reproducible for a fixed input order. The input-order curve is a greedy ordering and MAY differ from a permutation-averaged curve; this bias SHALL be documented.

#### Scenario: Input order honored

- **WHEN** databases are provided in the order A, B, C
- **THEN** the curve x-axis follows the order A, B, C

### Requirement: Optional permutation envelope

`collect` SHALL accept `--seed S` to enable seeded permutations and `--permutations P` (default 100, hard cap 1000; P>1000 or P<1 rejected with code 2). With `--seed`, it SHALL compute P Fisher–Yates permutations driven by a hand-rolled canonical fixed-seed splitmix64 RNG (precedent `src/hash/compact.rs:217`) and emit a per-step min/max permutation envelope (not a statistical confidence interval). Without `--seed`, it SHALL produce a single deterministic input-order curve.

#### Scenario: Seeded envelope reproducible

- **WHEN** `--seed S --permutations P` is given
- **THEN** the envelope is reproducible for seed S and P

#### Scenario: Permutation cap enforced

- **WHEN** `--permutations` exceeds 1000 (or is <1)
- **THEN** the command exits with code 2

#### Scenario: No seed yields single curve

- **WHEN** `--seed` is not given
- **THEN** the output is a single deterministic curve with no envelope columns

#### Scenario: First-point envelope width

- **WHEN** the envelope is computed
- **THEN** the first point (samples_added=1) has env_low equal to the smallest sample's distinct count and env_high equal to the largest sample's distinct count (env_low=env_high only when all samples have equal size, or without --seed)

### Requirement: TSV output, destination, and overwrite protection

`collect` SHALL output a TSV via `-o FILE` (default stdout). Without `--seed` the columns SHALL be `samples_added,union_kmers`; with `--seed` they SHALL be `samples_added,union_kmers,env_low,env_high`. `--no-header` SHALL suppress the header; `--json` SHALL emit JSON instead of TSV. Output SHALL follow anti-overwrite conventions (existing target without `--overwrite` → code 3).

#### Scenario: TSV format without seed

- **WHEN** `collect` writes its curve without `--seed`
- **THEN** the output is a TSV with header `samples_added,union_kmers` and one numeric row per sample

#### Scenario: TSV format with seed

- **WHEN** `collect` writes its curve with `--seed`
- **THEN** the header is `samples_added,union_kmers,env_low,env_high`

#### Scenario: Default stdout

- **WHEN** `-o` is not given
- **THEN** the TSV is written to stdout

#### Scenario: Existing output refused

- **WHEN** the output target exists and `--overwrite` is not given
- **THEN** the command exits with code 3 (`OUTPUT_EXISTS`)

### Requirement: Telemetry and preflight

`collect` SHALL support `--progress`, emitting stderr progress lines (samples processed, cumulative union size, estimated RSS). Before loading, it SHALL preflight-estimate memory (via the shared `peak_rss_bytes_estimate` helper / `get_current_memory_usage`) and, when over the documented budget, exit with code 2 and a message naming the estimate and budget. On non-unix platforms the RSS estimate SHALL report 0 (documented fallback).

#### Scenario: Progress lines

- **WHEN** `--progress` is given
- **THEN** stderr receives progress lines naming samples processed and estimated RSS

#### Scenario: Over-budget preflight

- **WHEN** the preflight estimate exceeds the documented budget
- **THEN** the command exits with code 2 naming the estimate and budget

#### Scenario: Non-unix RSS fallback

- **WHEN** running on a non-unix platform
- **THEN** the reported RSS estimate is 0

### Requirement: Input surface and k-mer size constraint

`collect` SHALL inherit pan-matrix input flags (`--min-count` default 1, `-C/--canonical`, `--db-format`, `--file-list`, `--labels`, `.rkdb/.jf/.kmc` auto-detection) and SHALL accept only k≤64. k>64 SHALL be rejected by the inherited `open_leaf_pair_stream` path with code 4 and a message stating the k≤64 limit; mixed-k inputs SHALL be rejected as inherited. N=0 SHALL be rejected with code 2.

#### Scenario: Large-k input rejected (inherited)

- **WHEN** an input database has k>64
- **THEN** the command exits with code 4 and a message stating the k≤64 limit (inherited behavior verified)

#### Scenario: No inputs rejected

- **WHEN** N=0
- **THEN** the command exits with code 2
