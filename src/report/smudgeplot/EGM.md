# Report Smudgeplot Heatmap

## Overview
Dependency-free SVG port of the GitHub Smudgeplot heatmap layout (references the Python/R renderers of `KamilSJaron/smudgeplot`, never executed here). Renders a 40×40 weighted 2-D histogram of k-mer pairs (minor-allele coverage ratio B/(A+B) vs total coverage A+B) with Viridis colours, firebrick marginal histograms, expected-structure labels, a structure-fraction table, and a colour legend. Weights come from SMU frequencies; no KDE or external plotting engine is used.

## Interface
- `pub(super) render(table: &SmuTable, aggregation: &LocalAggregation, analysis: &SmudgeplotAnalysis, logarithmic: bool) -> anyhow::Result<String>` — the only entry point, visible to the parent `report` module; returns a complete 1200×1200 SVG document string [src/report/smudgeplot/heatmap.rs:render]
- Consumes `crate::smudgeplot::{LocalAggregation, SmuTable, SmudgeplotAnalysis}` and `crate::report::svg::{self, Scale}` [src/report/smudgeplot/heatmap.rs:use crate]
- Internal helpers (private): `collect_cells`, `rasterize`, `draw_main_heatmap`, `draw_main_axes`, `draw_top_histogram`, `draw_right_histogram`, `weighted_histogram`, `draw_expected_structures`, `draw_structure_table`, `draw_legend`, `colour_index`, `legend_value`, `format_legend_tick`, `rounded_legend_value` [src/report/smudgeplot/heatmap.rs:collect_cells, rasterize, draw_main_heatmap]
- Constants: `HEATMAP_BINS = 40`, 32-entry `VIRIDIS_32` palette, `FIREBRICK = "#b22222"` [src/report/smudgeplot/heatmap.rs:HEATMAP_BINS, VIRIDIS_32, FIREBRICK]

## Invariants
- `render` fails with `anyhow::bail` when the SMU table yields zero cells [src/report/smudgeplot/heatmap.rs:render].
- Axes: x fixed to minor ratio `[0.0, 0.5]`; y spans `[min_total - 1, min(max(100, 10·lambda), max_total)]` over cell totals; main panel geometry is fixed (left 120, top 300, 740×700) [src/report/smudgeplot/heatmap.rs:render, Scale::new].
- Diagonal cells (`cov_a == cov_b`) get doubled *display* frequency for heatmap colour only; both marginal histograms always weight by the original `freq` [src/report/smudgeplot/heatmap.rs:collect_cells, weighted_histogram].
- `rasterize` drops cells whose total lies outside the y range and clamps bin indices into `[0, 39]`; density accumulates display frequency per bin [src/report/smudgeplot/heatmap.rs:rasterize].
- Right marginal histogram uses one bin per integer coverage, clamped to `[1, 700]` bins to bound allocation without changing appearance [src/report/smudgeplot/heatmap.rs:draw_right_histogram].
- `weighted_histogram` forces at least 1 bin, expands a degenerate range by ±0.5, and floors `maximum_weight` at 1.0 so bar scaling never divides by zero [src/report/smudgeplot/heatmap.rs:weighted_histogram].
- Expected-structure labels are drawn only for containers with `relative_size > 0.05` and in-range y; the fraction table lists containers with `relative_size >= 0.03`, sorted by descending relative size then structure order, capped by available panel height [src/report/smudgeplot/heatmap.rs:draw_expected_structures, draw_structure_table].
- Colour mapping: zero density or zero maximum maps to palette index 0; otherwise linear or log10 scaling with `round_ties_even`, clamped to `[0, 31]`; legend ticks are 6 equal fractions (powers of 10 in log mode), rounded to 100/1000 steps above those thresholds with trailing zeros trimmed [src/report/smudgeplot/heatmap.rs:colour_index, legend_value, format_legend_tick, rounded_legend_value].
- X-axis tick labels mark genome-structure ratios 1/5, 1/4, 1/3, 2/5, 1/2; y ticks mark `2n..=8n` multiples of `analysis.lambda` when in range [src/report/smudgeplot/heatmap.rs:draw_main_axes].

## Side Effects
- None: pure in-memory SVG string construction via `crate::report::svg` helpers; no file, network, or global-state access. The only failure path is the empty-table `bail!` [src/report/smudgeplot/heatmap.rs:render].

## Verification
- Run: `cargo test --offline --locked`