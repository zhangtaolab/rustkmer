# Proposal

## Why

rustkmer's core k-mer features (count, query, set algebra, histogram, genome profiling) are at or beyond parity with the benchmarked competitor group (Jellyfish, KMC, meryl, DSK, FastK, ntCard, GenomeScope2, smudgeplot, PanKmer). A verified per-tool audit found the algebra operator set covers all of meryl's set and arithmetic operations, and the counting/querying/analysis surfaces match the rest (a FastK Vennex-style multi-set visualization gap remains, addressed here by `overlap`). The remaining actionable, k-mer-pure feature gaps concentrate in PanKmer-style pangenome analysis: a heatmap view of the similarity matrix, a k-mer collection (openness) curve, and multi-set overlap visualization. This change closes the gaps that fit the project's k-mer-only positioning, ranked by positioning-fit and cost/benefit rather than pure parity. `overlap` is not a low-cost item: its auto combination space is bounded by an explicit budget and rejects over-large requests.

## What Changes

- Add `pan-matrix --heatmap [FILE]`: render a similarity/distance heatmap SVG from the already-computed matrix, building directly on `src/report/svg.rs` primitives + shared palette/legend utilities. The smudgeplot helper-extraction refactor is **deferred** until venn/upset need shared code (gated, with a byte-golden prerequisite). Plain heatmap only; clustermap/dendrogram leaf-ordering is separately costed and out of this change.
- Add a k-mer collection curve command (`collect`) plus `pan-matrix --collect`, sharing one normalized core: incremental union cardinality over on-demand streamed samples as samples are added, producing an openness curve (TSV primary). Index-free; input-order default with an optional seeded permutation envelope (`--seed` + `--permutations`, default 100 cap 1000, splitmix64 RNG, per-step min/max). `--collect` skips matrix/clustering.
- Add a unified `overlap` command: a presence-pattern frequency table (multi-way merge, O(U)) derives bounded multi-set combination counts. N≤256; explicit `--combinations` (cap 10000) vs auto (`--max-degree` default 3 cap 6, `--top-k` default 100, combination budget B=100000; over-budget rc=2). TSV primary, with optional `--view {venn,upset}` thin renderers over the same primitive.
- Deliver a meryl-haplotype algebra recipe as documentation (no new code; `difference(intersect(child, parent1), parent2)` is expressible via existing algebra).
- Explicitly defer the persistent presence/absence index (a gated workstream, separate change after measured repeat-use demand; trigger TBD, owner=author). PanKmer anchor-* (reference/alignment-dependent) is a hard Non-Goal. Also deferred: presence/absence long-table TSV, Heaps' law fitting, and a collect-specific SVG (the TSV curve covers the core need).

## Capabilities

### New Capabilities

- `pangenome-heatmap`: heatmap visualization of a pan-matrix similarity/distance matrix (SVG), built on svg primitives + shared palette/legend utilities.
- `pangenome-collect`: k-mer collection/openness curve across multiple databases (incremental union cardinality, deterministic ordering, optional permutation envelope, TSV output).
- `kmer-overlap`: bounded multi-set k-mer overlap cardinalities via a presence-pattern frequency table, with optional venn/upset views (degree/N caps, combination budget, top-k selection, TSV primary).

### Modified Capabilities

None. No canonical `openspec/specs/` exist yet; the existing pan-matrix matrix/clustering behavior is unchanged (heatmap/collect are additive options).

## Impact

- Code (compute): new `src/pan_collect.rs` and `src/overlap.rs` (pure compute, no rendering); `src/pan_matrix.rs` unchanged (pure compute).
- Code (CLI/wiring): `PanMatrixArgs` + `execute_pan_matrix` in `src/cli/commands/pan_matrix.rs` (`--heatmap`/`--collect`); new `src/cli/commands/collect.rs` + `overlap.rs`; `Commands` enum variants in `src/cli/args.rs`; module registration in `src/lib.rs`, `src/cli/commands/mod.rs`, `src/report/mod.rs`; dispatch arms in `src/main.rs`.
- Code (render): `src/report/heatmap.rs`, `src/report/venn.rs`, `src/report/upset.rs` (svg primitives); shared palette/legend utilities; `src/report/smudgeplot.rs` rewire deferred.
- Dependencies: none added; the seeded permutation uses a hand-rolled canonical fixed-seed splitmix64 in `src/pan_collect.rs` (stability contract documented; chosen over promoting `rand`).
- Inherited constraints: k≤64 is a u128-key implementation ceiling (cost-deferral, not positioning; revisit on k>64 demand); LabelBits caps at 256 samples; collect/overlap stream samples with bounded state (overlap materializes canonical inputs per sample) + `--progress` + peak-RSS + preflight memory gate (shared `peak_rss_bytes_estimate` helper, non-unix 0 fallback).
- Docs: `docs/cli-contract.md` (new flags/commands, rc/no-clobber, k≤64), README feature matrix, `docs/guides/haplotype-kmers.md`.
- Tests: CLI contract tests (p18/p27 style) for new commands/flags; TSV/SVG golden outputs; smudgeplot byte-goldens only for the deferred refactor.
- No new on-disk database format in this change (TSV-first; persistent index deferred).
