pub(crate) mod heatmap;

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{bail, Result};
use serde_json::{json, Value};

use crate::report::svg::{self, Scale};
use crate::report::{finite, SCHEMA_VERSION};
use crate::smudgeplot::ploidy_summary::{ploidy_model_summary, ploidy_summary_section};
use crate::smudgeplot::{
    LambdaGridConfig, LocalAggregation, LocalAggregationConfig, PairSearchConfig, SmuTable,
    SmudgeContainer, SmudgeplotAnalysis,
};

#[derive(Debug, Clone)]
pub struct RunMetadata {
    pub input_kind: &'static str,
    pub raw_input_rows: usize,
    pub database_kmer_size: Option<u8>,
    pub database_entries: Option<usize>,
    pub pair_search: Option<PairSearchConfig>,
    pub local_config: LocalAggregationConfig,
}

#[allow(clippy::too_many_arguments)]
pub fn build_files(
    input: &Path,
    output: &Path,
    input_sha256: &str,
    table: &SmuTable,
    aggregation: &LocalAggregation,
    analysis: &SmudgeplotAnalysis,
    grid: &LambdaGridConfig,
    metadata: &RunMetadata,
) -> Result<BTreeMap<String, String>> {
    let mut files = BTreeMap::new();
    let mut pairs = Vec::new();
    table.write_to(&mut pairs)?;
    files.insert("pairs.smu".to_owned(), String::from_utf8(pairs)?);
    files.insert("peaks.sma".to_owned(), peaks_sma(table, analysis));
    files.insert(
        "local_peaks.tsv".to_owned(),
        local_peaks_tsv(aggregation, analysis),
    );
    files.insert(
        "smudge_report.tsv".to_owned(),
        smudge_report(&analysis.fishnet.containers, analysis.lambda),
    );
    files.insert(
        "smudgeplot.svg".to_owned(),
        heatmap::render(table, aggregation, analysis, false)?,
    );
    files.insert(
        "smudgeplot.log10.svg".to_owned(),
        heatmap::render(table, aggregation, analysis, true)?,
    );
    files.insert(
        "smudgeplot.points.svg".to_owned(),
        points_svg(table, analysis)?,
    );
    files.insert(
        "summary.txt".to_owned(),
        summary(input, output, aggregation, analysis, metadata),
    );
    files.insert(
        "report.json".to_owned(),
        serde_json::to_string_pretty(&report_json(
            input,
            output,
            input_sha256,
            table,
            aggregation,
            analysis,
            grid,
            metadata,
        ))? + "\n",
    );
    if let Some(inference) = &analysis.inference {
        files.insert("centrality.tsv".to_owned(), centrality_tsv(inference));
        files.insert("centrality.svg".to_owned(), centrality_svg(inference)?);
    }
    Ok(files)
}

fn peaks_sma(table: &SmuTable, analysis: &SmudgeplotAnalysis) -> String {
    let mut assignments = BTreeMap::new();
    for container in &analysis.fishnet.containers {
        for row in &container.rows {
            assignments.insert((row.cov_b, row.cov_a), container.structure.short_label());
        }
    }
    let errors: std::collections::BTreeSet<(u32, u32)> = analysis
        .local_reannotation
        .rows
        .iter()
        .filter(|row| row.peak == crate::smudgeplot::ERROR_PEAK)
        .map(|row| (row.row.cov_b, row.row.cov_a))
        .collect();
    let mut output = String::from("covB\tcovA\tfreq\tsmudge\n");
    for row in table.rows() {
        let coordinate = (row.cov_b, row.cov_a);
        let label = assignments.get(&coordinate).map_or_else(
            || {
                if errors.contains(&coordinate) {
                    "error".to_owned()
                } else {
                    "unassigned".to_owned()
                }
            },
            Clone::clone,
        );
        output.push_str(&format!(
            "{}\t{}\t{}\t{}\n",
            row.cov_b, row.cov_a, row.freq, label
        ));
    }
    output
}

fn local_peaks_tsv(aggregation: &LocalAggregation, analysis: &SmudgeplotAnalysis) -> String {
    let mut output = String::from("covB\tcovA\tfreq\tlocal_peak_id\tlocal_structure\n");
    for annotated in &aggregation.rows {
        let structure = analysis
            .local_reannotation
            .rows
            .iter()
            .find(|row| {
                row.row.cov_b == annotated.row.cov_b && row.row.cov_a == annotated.row.cov_a
            })
            .and_then(|row| row.structure)
            .map_or_else(
                || {
                    if annotated.peak == crate::smudgeplot::ERROR_PEAK {
                        "error".to_owned()
                    } else {
                        "unassigned".to_owned()
                    }
                },
                |structure| structure.short_label(),
            );
        output.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\n",
            annotated.row.cov_b, annotated.row.cov_a, annotated.row.freq, annotated.peak, structure
        ));
    }
    output
}

fn smudge_report(containers: &[SmudgeContainer], lambda: f64) -> String {
    let mut output = String::from("structure\tsize\tfraction\tmode_covB\tmode_covA\tcentrality\n");
    for container in containers {
        let centrality = (f64::from(container.mode_center.cov_a) / lambda
            - f64::from(container.structure.a))
        .abs()
            + (f64::from(container.mode_center.cov_b) / lambda - f64::from(container.structure.b))
                .abs();
        output.push_str(&format!(
            "{}\t{}\t{:.10}\t{}\t{}\t{:.10}\n",
            container.structure.short_label(),
            container.size,
            container.relative_size,
            container.mode_center.cov_b,
            container.mode_center.cov_a,
            centrality
        ));
    }
    output
}

fn summary(
    input: &Path,
    output: &Path,
    aggregation: &LocalAggregation,
    analysis: &SmudgeplotAnalysis,
    metadata: &RunMetadata,
) -> String {
    let noise = aggregation.stats.genomic - aggregation.stats.in_smudges;
    let unassigned = analysis
        .fishnet
        .unassigned
        .iter()
        .map(|row| row.row.freq)
        .sum::<u64>();
    let unassigned_fraction = fraction(unassigned, aggregation.stats.genomic);
    let mut text = format!(
        "rustkmer smudgeplot version {}\ninput file = {}\noutput directory = {}\ninput kind = {}\nlambda = {:.10}\nlambda source = {}\n",
        env!("CARGO_PKG_VERSION"),
        input.display(),
        output.display(),
        metadata.input_kind,
        analysis.lambda,
        if analysis.inference.is_some() { "automatic three-stage grid" } else { "user supplied" }
    );
    if analysis.inference.is_none() {
        text.push_str("centrality = not run (fixed lambda; no automatic search is implied)\n");
    } else {
        text.push_str("centrality = all coarse/medium/fine/half-lambda points in centrality.tsv and centrality.svg\n");
    }
    text.push_str(&format!(
        "normalized SMU cells = {}\npair frequency total = {}\nlocal error frequency = {}\nlocal noise frequency = {}\nlocal genomic frequency = {}\nlocal in-smudge frequency = {}\nfishnet unassigned frequency = {}\nfishnet unassigned fraction = {:.10}\ndescriptive dominant copy number = {}\ndescriptive dominant fraction = {:.10}\n",
        aggregation.rows.len(),
        aggregation.stats.total,
        aggregation.stats.error,
        noise,
        aggregation.stats.genomic,
        aggregation.stats.in_smudges,
        unassigned,
        unassigned_fraction,
        analysis.descriptive_summary.dominant_copy_number.map_or_else(|| "NA".to_owned(), |value| value.to_string()),
        analysis.descriptive_summary.dominant_fraction
    ));
    text.push_str("\nFishnet structures (not local-aggregation labels):\n");
    text.push_str("structure\tsize\tfraction\tmode_covB\tmode_covA\n");
    for container in &analysis.fishnet.containers {
        text.push_str(&format!(
            "{}\t{}\t{:.10}\t{}\t{}\n",
            container.structure.short_label(),
            container.size,
            container.relative_size,
            container.mode_center.cov_b,
            container.mode_center.cov_a
        ));
    }
    text.push_str("\nWarnings:\n");
    for warning in &analysis.warnings {
        text.push_str(&format!("- {warning}\n"));
    }
    text.push_str("- Dominant copy number is descriptive, not evolutionary ploidy.\n- AB may indicate duplication/paralogs or erroneous pairs rather than heterozygosity.\n- Repeats can inflate copy-number estimates and homolog divergence can deflate them.\n");
    let unassigned = analysis
        .fishnet
        .unassigned
        .iter()
        .map(|row| row.row.freq)
        .sum::<u64>();
    let ploidy = ploidy_model_summary(
        &analysis.fishnet.containers,
        fraction(unassigned, aggregation.stats.genomic),
    );
    text.push_str(&ploidy_summary_section(&ploidy));
    text
}

#[allow(clippy::too_many_arguments)]
fn report_json(
    input: &Path,
    output: &Path,
    input_sha256: &str,
    table: &SmuTable,
    aggregation: &LocalAggregation,
    analysis: &SmudgeplotAnalysis,
    grid: &LambdaGridConfig,
    metadata: &RunMetadata,
) -> Value {
    let noise = aggregation.stats.genomic - aggregation.stats.in_smudges;
    let unassigned = analysis
        .fishnet
        .unassigned
        .iter()
        .map(|row| row.row.freq)
        .sum::<u64>();
    let pair_search = metadata.pair_search.as_ref().map(|config| {
        json!({
            "lower_count": config.min_count,
            "max_pair_coverage": config.sum_max,
            "canonical_pairs": !config.oriented_pair_counting,
            "legacy_exclude_minor_500": config.legacy_exclude_minor_500,
        })
    });
    let ploidy_summary = ploidy_model_summary(
        &analysis.fishnet.containers,
        fraction(unassigned, aggregation.stats.genomic),
    );
    let inference = analysis.inference.as_ref().map(|inference| {
        json!({
            "stages": inference.stages.iter().map(|stage| json!({
                "stage": stage.stage,
                "name": (["coarse", "medium", "fine"].get(stage.stage).copied().unwrap_or("unknown")),
                "start": finite(stage.start),
                "stop": finite(stage.stop),
                "step": finite(stage.step),
                "best_lambda": finite(stage.best_lambda),
                "evaluated_points": stage.points.len(),
                "half_lambda_check": stage.half_lambda_check.map(|point| json!({
                    "lambda": finite(point.lambda),
                    "centrality": finite(point.centrality),
                })),
            })).collect::<Vec<_>>(),
        })
    });
    json!({
        "schema_version": SCHEMA_VERSION,
        "rustkmer_version": env!("CARGO_PKG_VERSION"),
        "analysis": "smudgeplot",
        "input": {
            "path": input.display().to_string(),
            "sha256": input_sha256,
            "kind": metadata.input_kind,
            "raw_input_rows": metadata.raw_input_rows,
            "database_kmer_size": metadata.database_kmer_size,
            "database_entries": metadata.database_entries,
        },
        "output_directory": output.display().to_string(),
        "options": {
            "lambda_supplied": analysis.inference.is_none(),
            "min_coverage": grid.min_cov,
            "max_coverage": grid.max_cov,
            "distance": metadata.local_config.distance,
            "noise_filter": metadata.local_config.noise_filter,
            "mask_errors": metadata.local_config.mask_errors,
            "pair_search": pair_search,
        },
        "extraction": {
            "normalized_smu_cells": table.len(),
            "pair_frequency_total": aggregation.stats.total,
            "minor_500_policy": metadata.pair_search.as_ref().map_or("not_applicable", |config| if config.legacy_exclude_minor_500 { "excluded" } else { "included" }),
        },
        "lambda": finite(analysis.lambda),
        "lambda_source": if analysis.inference.is_some() { "automatic" } else { "supplied" },
        "lambda_inference": inference,
        "centrality": {
            "status": if analysis.inference.is_some() { "completed" } else { "not_run_fixed_lambda" },
            "point_count": analysis.inference.as_ref().map_or(0, |inference| inference.evaluated_points().count()),
            "files": if analysis.inference.is_some() { vec!["centrality.tsv", "centrality.svg"] } else { Vec::new() },
        },
        "local_aggregation": {
            "total": aggregation.stats.total,
            "error": aggregation.stats.error,
            "noise": noise,
            "genomic": aggregation.stats.genomic,
            "in_smudges": aggregation.stats.in_smudges,
            "error_fraction": finite(aggregation.stats.error_fraction),
            "minimum_cov_b": aggregation.min_cov_b,
            "structures": analysis.local_reannotation.containers.iter().map(structure_json).collect::<Vec<_>>(),
        },
        "fishnet_summary": {
            "unassigned": unassigned,
            "unassigned_fraction": finite(fraction(unassigned, aggregation.stats.genomic)),
            "copy_numbers": analysis.descriptive_summary.copy_numbers.iter().map(|entry| json!({
                "copy_number": entry.copy_number,
                "size": entry.size,
                "fraction": finite(entry.fraction),
            })).collect::<Vec<_>>(),
            "structures": analysis.fishnet.containers.iter().map(structure_json).collect::<Vec<_>>(),
        },
        "dominant_copy_number": analysis.descriptive_summary.dominant_copy_number,
        "dominant_fraction": finite(analysis.descriptive_summary.dominant_fraction),
        "dominant_copy_number_interpretation": "descriptive, not evolutionary ploidy",
        "ploidy_model_summary": ploidy_summary,
        "peaks_sma_structure_source": "fishnet",
        "local_peaks_structure_source": "local rounded mode centers",
        "warnings": analysis.warnings,
    })
}

fn structure_json(container: &SmudgeContainer) -> Value {
    json!({
        "structure": container.structure.label(),
        "short_structure": container.structure.short_label(),
        "copy_number": container.structure.copy_number(),
        "size": container.size,
        "fraction": finite(container.relative_size),
        "mode_cov_b": container.mode_center.cov_b,
        "mode_cov_a": container.mode_center.cov_a,
    })
}

fn fraction(size: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        size as f64 / total as f64
    }
}

fn centrality_tsv(inference: &crate::smudgeplot::LambdaInference) -> String {
    let mut output = String::from("stage\tlambda\tcentrality\tis_half_lambda\n");
    for stage in &inference.stages {
        let name = ["coarse", "medium", "fine"][stage.stage];
        for point in &stage.points {
            let is_half = stage.half_lambda_check.is_some_and(|half| {
                half.lambda == point.lambda && half.centrality == point.centrality
            });
            output.push_str(&format!(
                "{}\t{:.10}\t{:.10}\t{}\n",
                name, point.lambda, point.centrality, is_half
            ));
        }
    }
    output
}

fn centrality_svg(inference: &crate::smudgeplot::LambdaInference) -> Result<String> {
    let points: Vec<_> = inference.evaluated_points().collect();
    if points.is_empty() {
        bail!("automatic lambda inference has no centrality points");
    }
    let mut x_min = points
        .iter()
        .map(|point| point.lambda)
        .fold(f64::INFINITY, f64::min);
    let mut x_max = points
        .iter()
        .map(|point| point.lambda)
        .fold(f64::NEG_INFINITY, f64::max);
    let y_min = points
        .iter()
        .map(|point| point.centrality)
        .fold(f64::INFINITY, f64::min)
        .min(0.0);
    let mut y_max = points
        .iter()
        .map(|point| point.centrality)
        .fold(f64::NEG_INFINITY, f64::max);
    if x_max == x_min {
        x_min -= 0.5;
        x_max += 0.5;
    }
    if y_max == y_min {
        y_max = y_min + 1.0;
    }
    y_max *= 1.05;
    let scale = Scale::new(85.0, 70.0, 850.0, 500.0, x_min, x_max, y_min, y_max)?;
    let mut svg = svg::start(
        1100,
        650,
        "Lambda grid centrality",
        "All coarse, medium, fine, and final half-lambda candidates; lower centrality is better.",
    );
    scatter_axes(
        &mut svg,
        scale,
        "Candidate lambda (coverage x)",
        "Centrality (relative mode deviation)",
    );
    for (index, stage) in inference.stages.iter().enumerate() {
        let color = ["#2563eb", "#059669", "#dc2626"][stage.stage];
        for point in &stage.points {
            svg::circle(
                &mut svg,
                scale.x(point.lambda),
                scale.y(point.centrality),
                if stage.half_lambda_check.is_some_and(|half| {
                    half.lambda == point.lambda && half.centrality == point.centrality
                }) {
                    6.0
                } else {
                    3.0
                },
                color,
                0.75,
            );
        }
        svg::text(
            &mut svg,
            965.0,
            100.0 + index as f64 * 25.0,
            ["coarse", "medium", "fine"][stage.stage],
            13.0,
            "start",
            color,
            false,
        );
    }
    let best_x = scale.x(inference.lambda);
    svg::line(
        &mut svg,
        best_x,
        scale.top,
        best_x,
        scale.top + scale.height,
        "#111111",
        1.2,
        Some("5 4"),
    );
    svg::text(
        &mut svg,
        550.0,
        30.0,
        "Lambda grid centrality",
        20.0,
        "middle",
        "black",
        true,
    );
    svg::text(
        &mut svg,
        965.0,
        190.0,
        &format!("best = {:.4}x", inference.lambda),
        13.0,
        "start",
        "black",
        true,
    );
    svg::text(
        &mut svg,
        965.0,
        215.0,
        "large point = half check",
        11.0,
        "start",
        "black",
        false,
    );
    Ok(svg::finish(svg))
}

fn scatter_axes(svg_output: &mut String, scale: Scale, x_label: &str, y_label: &str) {
    svg_output.push_str(&format!(
        "<rect x=\"{:.3}\" y=\"{:.3}\" width=\"{:.3}\" height=\"{:.3}\" fill=\"none\" stroke=\"#333\"/>\n",
        scale.left, scale.top, scale.width, scale.height
    ));
    for index in 0..=5 {
        let fraction = index as f64 / 5.0;
        let x_value = scale.x_min + fraction * (scale.x_max - scale.x_min);
        let y_value = scale.y_min + fraction * (scale.y_max - scale.y_min);
        svg::text(
            svg_output,
            scale.x(x_value),
            scale.top + scale.height + 23.0,
            &format!("{x_value:.2}"),
            11.0,
            "middle",
            "black",
            false,
        );
        svg::text(
            svg_output,
            scale.left - 10.0,
            scale.y(y_value) + 4.0,
            &format!("{y_value:.3}"),
            11.0,
            "end",
            "black",
            false,
        );
    }
    svg::text(
        svg_output,
        scale.left + scale.width / 2.0,
        scale.top + scale.height + 52.0,
        x_label,
        14.0,
        "middle",
        "black",
        false,
    );
    svg_output.push_str(&format!(
        "<text x=\"20\" y=\"{:.3}\" transform=\"rotate(-90 20 {:.3})\" font-family=\"sans-serif\" font-size=\"14\" text-anchor=\"middle\">{}</text>\n",
        scale.top + scale.height / 2.0,
        scale.top + scale.height / 2.0,
        svg::escape(y_label)
    ));
}

fn points_svg(table: &SmuTable, analysis: &SmudgeplotAnalysis) -> Result<String> {
    let max_total = table
        .rows()
        .iter()
        .map(|row| row.total())
        .max()
        .unwrap_or(1);
    let max_frequency = table.rows().iter().map(|row| row.freq).max().unwrap_or(1);
    let y_max = (max_total as f64 + 1.0).max(2.0);
    let scale = Scale::new(85.0, 70.0, 800.0, 520.0, 0.0, 0.5, 0.0, y_max)?;
    let mut svg = svg::start(
        1150,
        680,
        "rustkmer smudgeplot",
        "Sparse coverage-pair heatmap. x = minor/total; y = total coverage. Radius = 2 + 8*sqrt(freq/max_freq) px; color uses log10(freq)/log10(max_freq).",
    );
    scatter_axes(
        &mut svg,
        scale,
        "Minor / total coverage B / (A + B)",
        "Total pair coverage A + B (x)",
    );
    let mut rows = table.rows().to_vec();
    rows.sort_by_key(|row| std::cmp::Reverse(row.freq));
    for row in rows {
        let total = row.total() as f64;
        let x = f64::from(row.cov_b) / total;
        let radius = 2.0 + 8.0 * (row.freq as f64 / max_frequency as f64).sqrt();
        let color = frequency_color(row.freq, max_frequency);
        svg::circle(&mut svg, scale.x(x), scale.y(total), radius, &color, 0.72);
    }
    for container in &analysis.fishnet.containers {
        let a = f64::from(container.structure.a);
        let b = f64::from(container.structure.b);
        let x = b / (a + b);
        let y = (a + b) * analysis.lambda;
        if y > y_max {
            continue;
        }
        let px = scale.x(x);
        let py = scale.y(y);
        svg::circle(&mut svg, px, py, 11.0, "none", 0.0);
        svg_output_ring(&mut svg, px, py);
        let (label_x, label_y, label_anchor) =
            fishnet_label_position(px, py, scale.left + scale.width);
        svg::text(
            &mut svg,
            label_x,
            label_y,
            &container.structure.short_label(),
            12.0,
            label_anchor,
            "black",
            true,
        );
    }
    svg::text(
        &mut svg,
        550.0,
        30.0,
        "rustkmer smudgeplot",
        20.0,
        "middle",
        "black",
        true,
    );
    svg::text(
        &mut svg,
        925.0,
        95.0,
        &format!("lambda = {:.4}x", analysis.lambda),
        14.0,
        "start",
        "black",
        true,
    );
    svg::text(
        &mut svg,
        925.0,
        125.0,
        "Circle radius:",
        12.0,
        "start",
        "black",
        true,
    );
    svg::text(
        &mut svg,
        925.0,
        145.0,
        "2 + 8*sqrt(freq/max)",
        11.0,
        "start",
        "black",
        false,
    );
    svg::text(
        &mut svg, 925.0, 175.0, "Color:", 12.0, "start", "black", true,
    );
    svg::text(
        &mut svg,
        925.0,
        195.0,
        "log10 frequency",
        11.0,
        "start",
        "black",
        false,
    );
    for (index, container) in analysis.fishnet.containers.iter().take(12).enumerate() {
        svg::text(
            &mut svg,
            925.0,
            235.0 + index as f64 * 24.0,
            &format!(
                "{}  {:.1}%",
                container.structure.short_label(),
                container.relative_size * 100.0
            ),
            12.0,
            "start",
            "black",
            false,
        );
    }
    Ok(svg::finish(svg))
}

fn fishnet_label_position(px: f64, py: f64, plot_right: f64) -> (f64, f64, &'static str) {
    if px + 70.0 > plot_right {
        (px - 13.0, py - 8.0, "end")
    } else {
        (px + 13.0, py - 8.0, "start")
    }
}

fn svg_output_ring(svg_output: &mut String, x: f64, y: f64) {
    svg_output.push_str(&format!(
        "<circle cx=\"{x:.3}\" cy=\"{y:.3}\" r=\"11\" fill=\"none\" stroke=\"#111\" stroke-width=\"1.2\" stroke-dasharray=\"3 2\"/>\n"
    ));
}

fn frequency_color(frequency: u64, maximum: u64) -> String {
    let ratio = if maximum <= 1 {
        1.0
    } else {
        (frequency as f64).log10() / (maximum as f64).log10()
    }
    .clamp(0.0, 1.0);
    let red = (68.0 + ratio * (253.0 - 68.0)).round() as u8;
    let green = (1.0 + ratio * (231.0 - 1.0)).round() as u8;
    let blue = (84.0 + ratio * (37.0 - 84.0)).round() as u8;
    format!("#{red:02x}{green:02x}{blue:02x}")
}

#[cfg(test)]
mod tests {
    use super::fishnet_label_position;

    #[test]
    fn right_edge_fishnet_labels_face_into_the_plot_not_the_legend() {
        assert_eq!(
            fishnet_label_position(885.0, 200.0, 885.0),
            (872.0, 192.0, "end")
        );
        assert_eq!(
            fishnet_label_position(100.0, 200.0, 885.0),
            (113.0, 192.0, "start")
        );
    }
}
