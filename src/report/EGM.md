# Report

## Overview
Deterministic text, JSON, and SVG reporting shared by the analysis commands. `mod.rs` owns the report-directory publication policy (atomic staging + rename, §3.3-A), input hashing, and JSON number sanitization; `svg.rs` provides dependency-free SVG primitives; `profile.rs` renders genome-profile fit reports; `smudgeplot.rs` renders smudgeplot reports and delegates the main heatmap to the private child module `heatmap` (`smudgeplot/heatmap.rs`). All builders return `BTreeMap<String, String>` file bundles (name → contents) so ordering is deterministic and publication is centralized.

## Interface
- `SCHEMA_VERSION: &str = "1.0"` — stamped into every `report.json`/`candidates.json` [src/report/mod.rs:SCHEMA_VERSION]
- `finite(f64) -> serde_json::Value`, `optional_finite(Option<f64>) -> Value` — non-finite values become JSON `Null` [src/report/mod.rs:finite, optional_finite]
- `sha256_file(path) -> Result<String>` — streaming SHA256 hex of an input file (64 KiB buffer) [src/report/mod.rs:sha256_file]
- `validate_output_directory(output, overwrite) -> Result<()>` — §3.3-A precheck [src/report/mod.rs:validate_output_directory]
- `write_output_directory(output, files)` / `write_output_directory_with_policy(output, files, overwrite)` — atomic bundle publication [src/report/mod.rs:write_output_directory, write_output_directory_with_policy]
- SVG primitives: `Scale` (`new`, `x`, `y`), `escape`, `start`, `finish`, `line`, `polyline`, `rect`, `circle`, `text` [src/report/svg.rs:Scale, escape, start, finish, line, polyline, rect, circle, text]
- Profile reporting: `build_files(input, output, input_sha256, histogram, options, result, hist_summary) -> Result<BTreeMap<String, String>>` producing `summary.txt`, `report.json`, `model.tsv`, `candidates.json`, `progress.txt`, `plot.svg`, `plot.log.svg`; `build_fit_failure_files(...) -> BTreeMap<String, String>` producing the `fit_failed` diagnostic bundle (`report.json`, `summary.txt`, `candidates.json`, `progress.txt`, `diagnostics.json`) [src/report/profile.rs:build_files, build_fit_failure_files]
- Smudgeplot reporting: `RunMetadata` (input kind, raw rows, database k-mer size/entries, optional `PairSearchConfig`, `LocalAggregationConfig`); `build_files(input, output, input_sha256, table, aggregation, analysis, grid, metadata) -> Result<BTreeMap<String, String>>` producing `pairs.smu`, `peaks.sma`, `local_peaks.tsv`, `smudge_report.tsv`, `smudgeplot.svg`, `smudgeplot.log10.svg`, `smudgeplot.points.svg`, `summary.txt`, `report.json`, plus `centrality.tsv`/`centrality.svg` when automatic lambda inference ran [src/report/smudgeplot.rs:RunMetadata, build_files]
- Child contract: [./smudgeplot/EGM.md](./smudgeplot/EGM.md) — the 40×40 Viridis heatmap renderer (`mod heatmap;` in `smudgeplot.rs`).

## Invariants
- Output-directory policy: empty path is `invalid_input`; missing path or existing empty directory is reusable; existing non-directory or non-empty directory without `overwrite` fails with `ProcessingError::output_exists` (exit code 3) [src/report/mod.rs:validate_output_directory].
- Publication is atomic: files are written and `sync_all`-ed into a sibling `.rustkmer-report-*` tempdir, then renamed into place. Replacing an existing directory first moves it to a `.rustkmer-report-backup-*` sibling; any rename failure restores the backup and removes staging, so published reports are never half-written [src/report/mod.rs:write_output_directory_with_policy].
- `Scale::new` rejects non-finite parameters, non-positive width/height, and empty x/y ranges (`bail!`); `y` maps increasing values upward (inverted screen axis) [src/report/svg.rs:Scale::new, Scale::y].
- All user-visible SVG text passes `escape` (five XML entities; control characters except tab replaced by space); `polyline` emits nothing for empty point lists [src/report/svg.rs:escape, polyline].
- JSON floats always go through `finite`/`optional_finite`, so reports never contain NaN/Infinity [src/report/mod.rs:finite; src/report/profile.rs:report_json; src/report/smudgeplot.rs:report_json].
- Profile `model_rows` bails on any non-finite model prediction; `repeat = max(full - unique, 0)`; the plotted error residual exists only for rows before `error_cutoff.first_zero` with `coverage <= x_err` and is clamped non-negative for display only [src/report/profile.rs:model_rows].
- `summary.txt` keeps `Warnings:` as the last section (`Warnings: none` when empty); intervals are estimate ± 2SE with `NA` for unavailable uncertainty [src/report/profile.rs:summary].
- Candidate selection identity is `(round, topology, peak_index)`; the documented selection rule is minimum post-error-cutoff transformed RSS with a 20% relative-RSS band preferring heterozygosity differences > 0.01 and stable generation-order ties [src/report/profile.rs:candidates_json, report_json].
- Topology JSON encoding: `Full → 0`, `Explicit(v) → v`, `AllExplicit → -1` [src/report/profile.rs:options_json].
- Fit-failure bundles always carry `status = "fit_failed"`, `grade = "low"`, null estimates, and the failure reason (written before exit code 6, or 8 with flag) [src/report/profile.rs:build_fit_failure_files].
- Profile plot x-range: `min(max(ceil((2p+1)·λ), 100), last_coverage)` floored at 2; log mode transforms `max(value, 1).log10`; y-max padded ×1.05; lambda/error-cutoff markers are skipped when non-finite or out of range [src/report/profile.rs:plot_svg, draw_marker].
- `peaks.sma` labels come from fishnet container assignments keyed `(cov_b, cov_a)`; rows reannotated as `ERROR_PEAK` get `error`, others `unassigned`. `local_peaks.tsv` labels come from local reannotation instead — the two structure sources are deliberately distinct and named in `report.json` [src/report/smudgeplot.rs:peaks_sma, local_peaks_tsv, report_json].
- Smudge centrality = `|mode_cov_a/λ − a| + |mode_cov_b/λ − b|` per container [src/report/smudgeplot.rs:smudge_report].
- Centrality files exist only when `analysis.inference` is present; with a user-supplied lambda the summary states centrality was not run. `centrality_svg` bails on zero evaluated points; stage index selects name/color from the fixed coarse/medium/fine arrays; half-lambda check points render larger (r=6 vs 3) [src/report/smudgeplot.rs:build_files, summary, centrality_tsv, centrality_svg].
- Points SVG: radius `2 + 8·sqrt(freq/max_freq)`, colour from clamped `log10(freq)/log10(max_freq)` interpolating Viridis endpoints; rows drawn in descending frequency so small points stay visible; fishnet markers are dashed r=11 rings with labels flipping anchor near the right edge; legend lists at most 12 containers [src/report/smudgeplot.rs:points_svg, frequency_color, fishnet_label_position].
- `fraction(size, total)` returns 0.0 for zero totals (no division by zero in unassigned fractions) [src/report/smudgeplot.rs:fraction].

## Side Effects
- `sha256_file` reads input files from disk [src/report/mod.rs:sha256_file].
- `write_output_directory*` performs all report disk I/O: parent `create_dir_all`, tempdir creation, file writes + `sync_all`, directory renames, backup restore, and `remove_dir_all` cleanup on failure/success [src/report/mod.rs:write_output_directory_with_policy].
- `validate_output_directory` inspects the filesystem (`exists`, `is_dir`, `read_dir`) [src/report/mod.rs:validate_output_directory].
- Builders themselves are pure string/JSON construction (no I/O); version strings come from `env!("CARGO_PKG_VERSION")` at compile time [src/report/profile.rs:build_files; src/report/smudgeplot.rs:build_files].
- Errors surface as `anyhow::Result` with context, or as `crate::error::ProcessingError` mapped to CLI exit codes [src/report/mod.rs:validate_output_directory].

## Verification
- Run: `cargo test --offline --locked`