use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{bail, Result};
use serde_json::{json, Value};

use crate::profile::histogram::HistogramInputSummary;
use crate::profile::{
    AnalysisOptions, AnalysisResult, CandidateAnalysis, EstimateWithInterval, Histogram, Model,
    ModelScore, ModelScores,
};
use crate::report::svg::{self, Scale};
use crate::report::{finite, optional_finite, SCHEMA_VERSION};

#[derive(Clone, Copy, Debug)]
struct ModelRow {
    coverage: u64,
    observed: f64,
    full: f64,
    unique: f64,
    repeat: f64,
    error: f64,
    plot_error: Option<f64>,
}

pub fn build_files(
    input: &Path,
    output: &Path,
    input_sha256: &str,
    histogram: &Histogram,
    options: &AnalysisOptions,
    result: &AnalysisResult,
    hist_summary: &HistogramInputSummary,
) -> Result<BTreeMap<String, String>> {
    let rows = model_rows(histogram, result)?;
    let selected = &result.selected;
    let mut files = BTreeMap::new();
    files.insert(
        "summary.txt".to_owned(),
        summary(input, output, options, result),
    );
    files.insert(
        "report.json".to_owned(),
        serde_json::to_string_pretty(&report_json(
            input,
            output,
            input_sha256,
            histogram,
            options,
            result,
            hist_summary,
        ))? + "\n",
    );
    files.insert("model.tsv".to_owned(), model_tsv(&rows));
    files.insert(
        "candidates.json".to_owned(),
        serde_json::to_string_pretty(&candidates_json(result))? + "\n",
    );
    files.insert("progress.txt".to_owned(), progress(result));
    files.insert("plot.svg".to_owned(), plot_svg(&rows, selected, false)?);
    files.insert("plot.log.svg".to_owned(), plot_svg(&rows, selected, true)?);
    Ok(files)
}

/// Complete atomic diagnostic file bundle for the case where every candidate fit
/// failed (`FitFailed`). Written before returning exit code 6 (or 8 with flag).
pub fn build_fit_failure_files(
    input: &Path,
    output: &Path,
    input_sha256: &str,
    options: &AnalysisOptions,
    hist_summary: &HistogramInputSummary,
    failure_reason: &str,
) -> BTreeMap<String, String> {
    let mut files = BTreeMap::new();
    let warnings = vec![failure_reason.to_owned()];
    let report = json!({
        "schema_version": SCHEMA_VERSION,
        "rustkmer_version": env!("CARGO_PKG_VERSION"),
        "analysis": "profile",
        "status": "fit_failed",
        "fit_failed": true,
        "grade": "low",
        "input": {
            "path": input.display().to_string(),
            "sha256": input_sha256,
            "histogram_bins": hist_summary.numeric_rows,
        },
        "output_directory": output.display().to_string(),
        "options": options_json(options),
        "histogram_input": hist_summary,
        "histogram_truncation_suspected": hist_summary.histogram_truncation_suspected,
        "recommended_smudgeplot_lambda": Value::Null,
        "reliability": {
            "grade": "low",
            "fit_failed": true,
            "reasons": warnings,
        },
        "selected": Value::Null,
        "estimates": Value::Null,
        "candidate_count": 0,
        "warnings": [failure_reason],
        "failure_reason": failure_reason,
    });
    files.insert(
        "report.json".to_owned(),
        serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}\n".to_owned()) + "\n",
    );

    let summary = format!(
        "rustkmer profile version {}\nstatus = fit_failed\ngrade = low\ninput file = {}\noutput directory = {}\np = {}\nk = {}\nlambda initial value = {}\n\nNotes:\n- lambda is haploid effective k-mer coverage (monoploid scale), not homozygous peak mean depth.\n- All multi-start candidate fits failed; full failure diagnostics are written to report.json and diagnostics.json.\n\nWarnings:\n- {}\n",
        env!("CARGO_PKG_VERSION"),
        input.display(),
        output.display(),
        options.ploidy,
        options.kmer_length,
        options
            .initial_lambda
            .map_or_else(|| "auto".to_string(), |v| format!("{v}")),
        failure_reason
    );
    files.insert("summary.txt".to_owned(), summary);
    let cand = json!({
        "schema_version": SCHEMA_VERSION,
        "rustkmer_version": env!("CARGO_PKG_VERSION"),
        "fit_failed": true,
        "candidates": [],
        "diagnostics": [{ "kind": "FitFailed", "round": null, "topology": null, "peak": null, "message": failure_reason }],
    });
    files.insert(
        "candidates.json".to_owned(),
        serde_json::to_string_pretty(&cand).unwrap_or_else(|_| "{}\n".to_owned()) + "\n",
    );
    files.insert(
        "progress.txt".to_owned(),
        format!("status=fit_failed round_index=0 message={}\ndone status=fit_failed selected_round_index=NA round_index=NA\n", failure_reason.replace(['\n', '\r'], " ")),
    );
    let diag = json!({
        "analysis": "profile",
        "status": "fit_failed",
        "grade": "low",
        "reason": failure_reason,
        "histogram_input": hist_summary,
    });
    files.insert(
        "diagnostics.json".to_owned(),
        serde_json::to_string_pretty(&diag).unwrap_or_else(|_| "{}\n".to_owned()) + "\n",
    );
    files
}

fn report_warnings(result: &AnalysisResult) -> Vec<String> {
    let mut w = result.selected.analysis.warnings.clone();
    for reason in &result.reliability.reasons {
        if !w.contains(reason) {
            w.push(reason.clone());
        }
    }
    w
}

fn model_rows(histogram: &Histogram, result: &AnalysisResult) -> Result<Vec<ModelRow>> {
    let selected = &result.selected;
    let model = Model::new(selected.fit.model)?;
    let coefficients = model.evaluate(&selected.fit.parameters)?;
    let parameters = &selected.fit.parameters;
    let first_zero = selected.analysis.error_cutoff.first_zero;
    let x_err = selected.analysis.error_cutoff.x_err;
    let mut rows = Vec::with_capacity(histogram.bins().len());
    for (index, bin) in histogram.bins().iter().enumerate() {
        let full = parameters.length
            * model.mixture_frequency(
                bin.coverage,
                parameters.lambda,
                parameters.bias,
                &coefficients.alpha,
            );
        let unique = parameters.length
            * model.mixture_frequency(
                bin.coverage,
                parameters.lambda,
                parameters.bias,
                &coefficients.unique_alpha,
            );
        let observed = bin.frequency as f64;
        let error = observed - full;
        let repeat = (full - unique).max(0.0);
        if [full, unique, repeat, error]
            .iter()
            .any(|value| !value.is_finite())
        {
            bail!("non-finite model prediction at coverage {}", bin.coverage);
        }
        rows.push(ModelRow {
            coverage: bin.coverage,
            observed,
            full,
            unique,
            repeat,
            error,
            plot_error: (index < first_zero && bin.coverage <= x_err).then_some(error.max(0.0)),
        });
    }
    Ok(rows)
}

fn model_tsv(rows: &[ModelRow]) -> String {
    let mut output = String::from(
        "coverage\tobserved\tfull_model\tunique_model\trepeat_model\terror_residual\n",
    );
    for row in rows {
        output.push_str(&format!(
            "{}\t{}\t{:.10}\t{:.10}\t{:.10}\t{:.10}\n",
            row.coverage, row.observed, row.full, row.unique, row.repeat, row.error
        ));
    }
    output
}

fn summary(
    input: &Path,
    output: &Path,
    options: &AnalysisOptions,
    result: &AnalysisResult,
) -> String {
    let selected = &result.selected;
    let estimates = &selected.analysis.estimates;
    let mut text = format!(
        "rustkmer profile version {}\ninput file = {}\noutput directory = {}\np = {}\nk = {}\ntopology = {}\nreliability grade = {}\nlambda meaning = haploid effective k-mer coverage (lambda0 initial value = {})\nselected round_index={} round_number={} (round_index 0-based, round_number 1-based)\nselected round = {}\nselected peak = {}\nselected start row = {}\n\n",
        env!("CARGO_PKG_VERSION"),
        input.display(),
        output.display(),
        options.ploidy,
        options.kmer_length,
        selected.topology,
        result.reliability.grade.as_str(),
        options
            .initial_lambda
            .map_or_else(|| "auto".to_string(), |v| format!("{v}")),
        selected.round,
        selected.round + 1,
        selected.round,
        selected.peak_index,
        selected.start_row
    );
    text.push_str("Intervals are estimate +/- 2SE; NA means uncertainty is unavailable.\n");
    text.push_str(&format!(
        "{:<34} {:>18} {:>18} {:>18}\n",
        "property", "estimate", "min", "max"
    ));
    summary_estimate(
        &mut text,
        "Genome Haploid Length (bp)",
        &estimates.haploid_length,
        0,
    );
    summary_estimate(
        &mut text,
        "Genome Unique Length (bp)",
        &estimates.unique_length,
        0,
    );
    summary_estimate(
        &mut text,
        "Genome Repeat Length (bp)",
        &estimates.repeat_length,
        0,
    );
    summary_estimate(
        &mut text,
        "Heterozygosity",
        &estimates.total_heterozygosity,
        8,
    );
    summary_estimate(&mut text, "Homozygosity", &estimates.total_homozygosity, 8);
    summary_estimate(&mut text, "Repetitiveness", &estimates.repetitiveness, 8);
    summary_estimate(&mut text, "Read Duplication / Bias", &estimates.bias, 8);
    summary_estimate(
        &mut text,
        "Haploid effective k-mer coverage (lambda)",
        &estimates.lambda,
        8,
    );
    text.push_str(&format!(
        "{:<34} {:>18.8} {:>18} {:>18}\n",
        "Read Error Rate", estimates.read_error_rate, "NA", "NA"
    ));
    summary_scores(&mut text, &selected.analysis.scores);
    text.push_str(&format!(
        "\nError cutoff coverage = {}\nError residual first-zero row = {}\nFitting RSS = {:.10}\n",
        selected.analysis.error_cutoff.x_err,
        selected.analysis.error_cutoff.first_zero,
        selected.fit.rss
    ));
    // Notes section precedes Warnings; Warnings is the LAST section of summary.txt so
    // `Warnings: none` is never followed by `- ` bullet lines.
    text.push_str("\nNotes:\n");
    text.push_str("- Haploid effective k-mer coverage (lambda) is the monoploid effective depth, not the homozygous peak mean depth.\n");
    text.push_str("- Estimates assume canonical k-mers, sufficient per-haplotype coverage, and low-error reads; repeats and homolog divergence can bias the fit.\n");
    let warnings = report_warnings(result);
    if warnings.is_empty() {
        text.push_str("\nWarnings: none\n");
    } else {
        text.push_str("\nWarnings:\n");
        for warning in &warnings {
            text.push_str(&format!("- {warning}\n"));
        }
    }
    text
}

fn summary_estimate(
    text: &mut String,
    label: &str,
    estimate: &EstimateWithInterval,
    digits: usize,
) {
    let (min, max) = estimate.interval.map_or((None, None), |interval| {
        (Some(interval.min), Some(interval.max))
    });
    text.push_str(&format!(
        "{label:<34} {value:>18.*} {min:>18} {max:>18}\n",
        digits,
        value = estimate.estimate,
        min = optional_display(min, digits),
        max = optional_display(max, digits),
    ));
}

fn optional_display(value: Option<f64>, digits: usize) -> String {
    value.map_or_else(|| "NA".to_owned(), |value| format!("{value:.digits$}"))
}

fn summary_scores(text: &mut String, scores: &ModelScores) {
    for (label, score) in [
        ("Model Fit (all)", scores.all),
        ("Model Fit (full)", scores.full),
        ("Model Fit (unique)", scores.unique),
    ] {
        if let Some(score) = score {
            text.push_str(&format!(
                "{label:<34} {:>18.8} {:>18} {:>18}\n",
                score.l1_fit, "NA", "NA"
            ));
        } else {
            text.push_str(&format!(
                "{label:<34} {:>18} {:>18} {:>18}\n",
                "NA", "NA", "NA"
            ));
        }
    }
}

fn report_json(
    input: &Path,
    output: &Path,
    input_sha256: &str,
    histogram: &Histogram,
    options: &AnalysisOptions,
    result: &AnalysisResult,
    hist_summary: &HistogramInputSummary,
) -> Value {
    let selected = &result.selected;
    let estimates = &selected.analysis.estimates;
    let named_parameters: Vec<Value> = selected
        .fit
        .named_parameters
        .iter()
        .zip(&selected.analysis.standard_errors)
        .map(|(parameter, standard_error)| {
            json!({
                "name": parameter.name,
                "estimate": finite(parameter.value),
                "standard_error": optional_finite(*standard_error),
            })
        })
        .collect();
    json!({
        "schema_version": SCHEMA_VERSION,
        "rustkmer_version": env!("CARGO_PKG_VERSION"),
        "analysis": "profile",
        "input": {
            "path": input.display().to_string(),
            "sha256": input_sha256,
            "histogram_bins": histogram.bins().len(),
        },
        "output_directory": output.display().to_string(),
        "options": options_json(options),
        "histogram_input": hist_summary,
        "histogram_truncation_suspected": hist_summary.histogram_truncation_suspected,
        "grade": result.reliability.grade.as_str(),
        "reliability": serde_json::to_value(&result.reliability).unwrap_or(Value::Null),
        "recommended_smudgeplot_lambda": finite(estimates.lambda.estimate),
        "recommended_smudgeplot_lambda_meaning": "haploid monoploid coverage scale suitable as smudgeplot lambda reference",
        "lambda_meaning": "haploid effective k-mer coverage initial guess (lambda0), NOT homozygous peak mean depth; k-mer length k is echoed in options.kmer_length",
        "selected": selected_json(selected, true),
        "parameters": named_parameters,
        "estimates": {
            "genome_haploid_length": estimate_json(&estimates.haploid_length),
            "genome_unique_length": estimate_json(&estimates.unique_length),
            "genome_repeat_length": estimate_json(&estimates.repeat_length),
            "model_length": estimate_json(&estimates.model_length),
            "lambda": estimate_json(&estimates.lambda),
            "heterozygosity": estimate_json(&estimates.total_heterozygosity),
            "homozygosity": estimate_json(&estimates.total_homozygosity),
            "repetitiveness": estimate_json(&estimates.repetitiveness),
            "read_duplication_bias": estimate_json(&estimates.bias),
            "heterozygosity_rates": estimates.heterozygosity_rates.iter().map(estimate_json).collect::<Vec<_>>(),
            "total_kmer_observations": finite(estimates.total_kmer_observations),
            "error_kmers": finite(estimates.error_kmers),
            "non_error_kmers": finite(estimates.non_error_kmers),
            "unique_kmers": finite(estimates.unique_kmers),
            "repeat_kmers": finite(estimates.repeat_kmers),
            "closure_residual": finite(estimates.closure_residual),
            "read_error_rate": finite(estimates.read_error_rate),
        },
        "model_scores": scores_json(&selected.analysis.scores),
        "error_cutoff": {
            "first_zero_row": selected.analysis.error_cutoff.first_zero,
            "last_error_row": selected.analysis.error_cutoff.last_error_row,
            "lambda_lower": finite(selected.analysis.error_cutoff.lambda_lower),
            "coverage": selected.analysis.error_cutoff.x_err,
            "uses_point_estimate": selected.analysis.error_cutoff.uses_point_estimate,
        },
        "selection_rule": "minimum post-error-cutoff transformed RSS; within 20% relative RSS, heterozygosity differences greater than 0.01 prefer the higher value; stable generation-order ties",
        "candidate_count": result.candidates.len(),
        "diagnostic_count": result.diagnostics.len(),
        "warnings": report_warnings(result),
    })
}

fn options_json(options: &AnalysisOptions) -> Value {
    json!({
        "ploidy": options.ploidy,
        "kmer_length": options.kmer_length,
        "topology": match options.topology {
            crate::profile::TopologySelection::Full => 0,
            crate::profile::TopologySelection::Explicit(value) => value as i32,
            crate::profile::TopologySelection::AllExplicit => -1,
        },
        "initial_lambda": optional_finite(options.initial_lambda),
        "initial_bias": optional_finite(options.initial_bias),
        "initial_repetitiveness": optional_finite(options.initial_repetitiveness),
        "transform_exp": finite(options.transform_exp.unwrap_or(1.0)),
        "max_kmer_coverage": options.max_kmer_coverage,
        "rounds": options.num_rounds,
        "start_shift": options.start_shift,
    })
}

fn selected_json(candidate: &CandidateAnalysis, selected: bool) -> Value {
    let score = candidate.analysis.scores.all;
    json!({
        "round": candidate.round,
        "round_index": candidate.round,
        "round_number": candidate.round + 1,
        "start_row": candidate.start_row,
        "topology": candidate.topology,
        "peak": candidate.peak_index,
        "start_lambda": finite(candidate.start_lambda),
        "converged": candidate.fit.converged,
        "optimizer_converged": candidate.fit.converged,
        "fitting_rss": finite(candidate.fit.rss),
        "post_error_rss": score.map_or(Value::Null, |value| finite(value.rss)),
        "score": score.map_or(Value::Null, |value| finite(value.l1_fit)),
        "lambda": finite(candidate.fit.parameters.lambda),
        "heterozygosity": finite(candidate.analysis.estimates.total_heterozygosity.estimate),
        "iterations": candidate.fit.iterations,
        "starts_attempted": candidate.fit.starts_attempted,
        "selected": selected,
        "reason": if selected {
            "selected by deterministic basin and cross-round consistency rule"
        } else if score.is_none() {
            "not selected: post-error-cutoff score unavailable"
        } else {
            "not selected: ranked lower by basin selection rule"
        },
        "warnings": candidate.analysis.warnings,
    })
}

fn candidates_json(result: &AnalysisResult) -> Value {
    let candidates: Vec<Value> = result
        .candidates
        .iter()
        .map(|candidate| {
            let selected = candidate.round == result.selected.round
                && candidate.topology == result.selected.topology
                && candidate.peak_index == result.selected.peak_index;
            selected_json(candidate, selected)
        })
        .collect();
    let diagnostics: Vec<Value> = result
        .diagnostics
        .iter()
        .map(|diagnostic| {
            json!({
                "kind": format!("{:?}", diagnostic.kind),
                "round": diagnostic.round,
                "topology": diagnostic.topology,
                "peak": diagnostic.peak_index,
                "message": diagnostic.message,
            })
        })
        .collect();
    json!({
        "schema_version": SCHEMA_VERSION,
        "rustkmer_version": env!("CARGO_PKG_VERSION"),
        "candidates": candidates,
        "diagnostics": diagnostics,
    })
}

fn progress(result: &AnalysisResult) -> String {
    let mut output = String::new();
    for candidate in &result.candidates {
        let score = candidate
            .analysis
            .scores
            .all
            .map_or_else(|| "NA".to_owned(), |score| format!("{:.10}", score.rss));
        output.push_str(&format!(
            "round_index={} round_number={} round={} start_row={} topology={} peak={} start_lambda={:.10} converged={} optimizer_converged={} fitting_rss={:.10} post_error_rss={} lambda={:.10} heterozygosity={:.10}\n",
            candidate.round,
            candidate.round + 1,
            candidate.round,
            candidate.start_row,
            candidate.topology,
            candidate.peak_index,
            candidate.start_lambda,
            candidate.fit.converged,
            candidate.fit.converged,
            candidate.fit.rss,
            score,
            candidate.fit.parameters.lambda,
            candidate.analysis.estimates.total_heterozygosity.estimate
        ));
    }
    for diagnostic in &result.diagnostics {
        output.push_str(&format!(
            "diagnostic kind={:?} round={} topology={:?} peak={:?} message={}\n",
            diagnostic.kind,
            diagnostic.round,
            diagnostic.topology,
            diagnostic.peak_index,
            diagnostic.message.replace(['\n', '\r'], " ")
        ));
    }
    output.push_str(&format!(
        "done round_index={} selected_round_index={} selected_round={} selected_topology={} selected_peak={}\n",
        result.selected.round, result.selected.round, result.selected.round, result.selected.topology, result.selected.peak_index
    ));
    output
}

fn estimate_json(estimate: &EstimateWithInterval) -> Value {
    json!({
        "estimate": finite(estimate.estimate),
        "min": estimate.interval.map_or(Value::Null, |interval| finite(interval.min)),
        "max": estimate.interval.map_or(Value::Null, |interval| finite(interval.max)),
        "standard_error_interval": estimate.interval.is_some(),
    })
}

fn score_json(score: Option<ModelScore>) -> Value {
    score.map_or(
        Value::Null,
        |score| json!({"rss": finite(score.rss), "l1_fit": finite(score.l1_fit)}),
    )
}

fn scores_json(scores: &ModelScores) -> Value {
    json!({
        "all": score_json(scores.all),
        "full": score_json(scores.full),
        "unique": score_json(scores.unique),
    })
}

fn plot_svg(rows: &[ModelRow], selected: &CandidateAnalysis, logarithmic: bool) -> Result<String> {
    let parameters = &selected.fit.parameters;
    let requested_max = ((2 * selected.fit.model.ploidy + 1) as f64 * parameters.lambda)
        .ceil()
        .max(100.0);
    let original_max = rows.last().map_or(1, |row| row.coverage).max(1) as f64;
    let x_max = requested_max.min(original_max).max(2.0);
    let transform = |value: f64| {
        if logarithmic {
            value.max(1.0).log10()
        } else {
            value.max(0.0)
        }
    };
    let mut y_max: f64 = 0.0;
    for row in rows.iter().filter(|row| row.coverage as f64 <= x_max) {
        for value in [row.observed, row.full, row.unique, row.repeat] {
            y_max = y_max.max(transform(value));
        }
        if let Some(error) = row.plot_error {
            y_max = y_max.max(transform(error));
        }
    }
    y_max = (y_max * 1.05).max(if logarithmic { 1.0 } else { 1e-6 });
    let scale = Scale::new(85.0, 70.0, 850.0, 500.0, 0.0, x_max, 0.0, y_max)?;
    let (title, description) = if logarithmic {
        (
            "rustkmer profile (log10 frequency transform)",
            "Coverage in x; y = log10(max(frequency, 1)); observed, full, unique, repeat, and non-negative error-residual curves.",
        )
    } else {
        (
            "rustkmer profile",
            "Coverage in x; distinct k-mer frequency in y. Error residuals are clamped only for this display.",
        )
    };
    let mut svg = svg::start(1100, 650, title, description);
    draw_axes(
        &mut svg,
        scale,
        logarithmic,
        "Coverage (x)",
        if logarithmic {
            "log10(max(frequency, 1))"
        } else {
            "Distinct k-mer frequency"
        },
    );
    let series = [
        ("Observed", "#9ca3af", 1.0, 0_usize),
        ("Full model", "#111111", 2.0, 1_usize),
        ("Unique model", "#d4a017", 1.8, 2_usize),
        ("Repeat model", "#c2410c", 1.8, 3_usize),
        ("Error residual", "#7c3aed", 1.5, 4_usize),
    ];
    for (_, color, width, index) in series {
        let points: Vec<(f64, f64)> = rows
            .iter()
            .filter(|row| row.coverage as f64 <= x_max)
            .filter_map(|row| {
                let value = match index {
                    0 => Some(row.observed),
                    1 => Some(row.full),
                    2 => Some(row.unique),
                    3 => Some(row.repeat),
                    _ => row.plot_error,
                }?;
                Some((scale.x(row.coverage as f64), scale.y(transform(value))))
            })
            .collect();
        svg::polyline(&mut svg, &points, color, width);
    }
    draw_marker(
        &mut svg,
        scale,
        parameters.lambda,
        "lambda",
        "#2563eb",
        true,
        16.0,
    );
    draw_marker(
        &mut svg,
        scale,
        selected.analysis.error_cutoff.x_err as f64,
        "error cutoff",
        "#dc2626",
        false,
        32.0,
    );
    svg::text(&mut svg, 550.0, 30.0, title, 20.0, "middle", "black", true);
    let legend = [
        ("Observed", "#9ca3af"),
        ("Full model", "#111111"),
        ("Unique model", "#d4a017"),
        ("Repeat model", "#c2410c"),
        ("Error residual", "#7c3aed"),
    ];
    for (index, (label, color)) in legend.into_iter().enumerate() {
        let y = 95.0 + index as f64 * 27.0;
        svg::line(&mut svg, 960.0, y - 5.0, 985.0, y - 5.0, color, 2.0, None);
        svg::text(&mut svg, 992.0, y, label, 12.0, "start", "black", false);
    }
    svg::text(
        &mut svg,
        960.0,
        245.0,
        &format!("lambda = {:.4}x", parameters.lambda),
        12.0,
        "start",
        "#2563eb",
        false,
    );
    svg::text(
        &mut svg,
        960.0,
        267.0,
        &format!(
            "p = {}, k = {}",
            selected.fit.model.ploidy, selected.fit.model.kmer_length
        ),
        12.0,
        "start",
        "black",
        false,
    );
    svg::text(
        &mut svg,
        960.0,
        289.0,
        &format!("topology = {}", selected.topology),
        12.0,
        "start",
        "black",
        false,
    );
    Ok(svg::finish(svg))
}

fn draw_axes(
    svg_output: &mut String,
    scale: Scale,
    logarithmic: bool,
    x_label: &str,
    y_label: &str,
) {
    svg_output.push_str(&format!(
        "<rect x=\"{:.3}\" y=\"{:.3}\" width=\"{:.3}\" height=\"{:.3}\" fill=\"none\" stroke=\"#333\" stroke-width=\"1\"/>\n",
        scale.left, scale.top, scale.width, scale.height
    ));
    for index in 0..=5 {
        let fraction = index as f64 / 5.0;
        let x_value = scale.x_min + fraction * (scale.x_max - scale.x_min);
        let y_value = scale.y_min + fraction * (scale.y_max - scale.y_min);
        let x = scale.x(x_value);
        let y = scale.y(y_value);
        svg::line(
            svg_output,
            x,
            scale.top + scale.height,
            x,
            scale.top + scale.height + 6.0,
            "#333",
            1.0,
            None,
        );
        svg::text(
            svg_output,
            x,
            scale.top + scale.height + 23.0,
            &format!("{x_value:.1}"),
            11.0,
            "middle",
            "black",
            false,
        );
        svg::line(
            svg_output,
            scale.left - 6.0,
            y,
            scale.left,
            y,
            "#333",
            1.0,
            None,
        );
        let label = if logarithmic {
            format!("{y_value:.2}")
        } else {
            format_linear_tick(y_value)
        };
        svg::text(
            svg_output,
            scale.left - 10.0,
            y + 4.0,
            &label,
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

fn format_linear_tick(value: f64) -> String {
    if value != 0.0 && (value.abs() >= 1_000_000.0 || value.abs() < 0.001) {
        format!("{value:.3e}")
    } else {
        format!("{value:.3}")
    }
}

fn draw_marker(
    svg_output: &mut String,
    scale: Scale,
    value: f64,
    label: &str,
    color: &str,
    label_on_left: bool,
    label_y_offset: f64,
) {
    if !value.is_finite() || value < scale.x_min || value > scale.x_max {
        return;
    }
    let x = scale.x(value);
    svg::line(
        svg_output,
        x,
        scale.top,
        x,
        scale.top + scale.height,
        color,
        1.2,
        Some("5 4"),
    );
    let (label_x, anchor) = if label_on_left {
        (x - 4.0, "end")
    } else {
        (x + 4.0, "start")
    };
    svg::text(
        svg_output,
        label_x,
        scale.top + label_y_offset,
        label,
        11.0,
        anchor,
        color,
        false,
    );
}

#[cfg(test)]
mod tests {
    use super::{draw_marker, format_linear_tick};
    use crate::report::svg::Scale;

    #[test]
    fn large_linear_ticks_use_compact_scientific_notation() {
        assert_eq!(format_linear_tick(418_486_737.9), "4.185e8");
        assert_eq!(format_linear_tick(999.0), "999.000");
        assert_eq!(format_linear_tick(0.0), "0.000");
    }

    #[test]
    fn nearby_marker_labels_face_away_and_use_separate_rows() {
        let scale = Scale::new(85.0, 70.0, 850.0, 500.0, 0.0, 100.0, 0.0, 1.0).unwrap();
        let mut output = String::new();
        draw_marker(&mut output, scale, 22.0, "lambda", "#2563eb", true, 16.0);
        draw_marker(
            &mut output,
            scale,
            22.0,
            "error cutoff",
            "#dc2626",
            false,
            32.0,
        );
        assert!(output.contains("text-anchor=\"end\" fill=\"#2563eb\">lambda</text>"));
        assert!(output.contains("text-anchor=\"start\" fill=\"#dc2626\">error cutoff</text>"));
        assert!(output.contains("y=\"86.000\""));
        assert!(output.contains("y=\"102.000\""));
    }
}
