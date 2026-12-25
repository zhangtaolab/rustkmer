//! High-level uncertainty, genome estimates, scores, and multi-start basin model selection.
//!
//! Candidate fits run in parallel in a scoped rayon pool (each fit single-threaded), then
//! deterministic basin clustering, cross-round CV and reliability assessment select one
//! model independent of thread count (`crate::profile::reliability`).

use rayon::prelude::*;

use serde::{Deserialize, Serialize};

use super::error::{ProfileError, Result};
use super::fit::{fit_histogram, FitOptions, FitResult};
use super::histogram::{Histogram, HistogramBin};
use super::model::{Model, ModelParameters, ModelSpec};
use super::optimize::solve_linear_system;
use super::partitions::topology_catalog;

const MAX_FITTING_POINTS: usize = 2000;
const FINITE_DIFFERENCE_STEP: f64 = 1e-5;
const TYPICAL_ERROR: usize = 15;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Interval {
    pub min: f64,
    pub max: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct EstimateWithInterval {
    pub estimate: f64,
    pub interval: Option<Interval>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StandardErrors {
    /// Aligned with `FitResult::named_parameters`: lambda, bias, length,
    /// repetitiveness, then active heterozygosity rates.
    pub values: Vec<Option<f64>>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GenomeEstimates {
    pub total_kmer_observations: f64,
    pub error_kmers: f64,
    pub non_error_kmers: f64,
    pub unique_kmers: f64,
    pub repeat_kmers: f64,
    /// `(N - E) - U - repeat_kmers`, before any length conversion. A negative
    /// value exposes repeat underflow instead of hiding it by forcing closure.
    pub closure_residual: f64,
    pub read_error_rate: f64,
    pub haploid_length: EstimateWithInterval,
    pub unique_length: EstimateWithInterval,
    pub repeat_length: EstimateWithInterval,
    pub model_length: EstimateWithInterval,
    pub lambda: EstimateWithInterval,
    pub total_heterozygosity: EstimateWithInterval,
    pub total_homozygosity: EstimateWithInterval,
    pub repetitiveness: EstimateWithInterval,
    pub bias: EstimateWithInterval,
    pub heterozygosity_rates: Vec<EstimateWithInterval>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelScore {
    pub rss: f64,
    pub l1_fit: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelScores {
    pub all: Option<ModelScore>,
    pub full: Option<ModelScore>,
    pub unique: Option<ModelScore>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ErrorCutoff {
    /// Zero-based row indexes are converted to one-based metadata for consistency
    /// with the reviewed error-scan contract.
    pub first_zero: usize,
    pub last_error_row: usize,
    pub lambda_lower: f64,
    pub x_err: u64,
    pub uses_point_estimate: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FitAnalysis {
    pub standard_errors: Vec<Option<f64>>,
    pub estimates: GenomeEstimates,
    pub scores: ModelScores,
    pub error_cutoff: ErrorCutoff,
    pub warnings: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum TopologySelection {
    Full,
    Explicit(usize),
    AllExplicit,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnalysisOptions {
    pub ploidy: usize,
    pub kmer_length: u32,
    pub topology: TopologySelection,
    pub initial_lambda: Option<f64>,
    pub initial_bias: Option<f64>,
    pub initial_repetitiveness: Option<f64>,
    pub transform_exp: Option<f64>,
    pub max_kmer_coverage: Option<u64>,
    pub num_rounds: usize,
    pub start_shift: usize,
    /// Rayon worker count for parallel candidate fits (each fit itself is single-threaded; 0 = auto CPU count).
    pub threads: usize,
    /// Treat strong biological-prior violations as grade-rejecting.
    pub strict_bio: bool,
}

impl Default for AnalysisOptions {
    fn default() -> Self {
        Self {
            ploidy: 2,
            kmer_length: 21,
            topology: TopologySelection::Full,
            initial_lambda: None,
            initial_bias: None,
            initial_repetitiveness: None,
            transform_exp: None,
            max_kmer_coverage: None,
            num_rounds: 4,
            start_shift: 5,
            threads: 0,
            strict_bio: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CandidateAnalysis {
    /// Zero-based outer fitting round (`round_index`).
    pub round: usize,
    /// One-based start row in the preprocessed fitting histogram.
    pub start_row: usize,
    pub topology: usize,
    pub peak_index: usize,
    /// Initial lambda hypothesis used to start this candidate's fit.
    pub start_lambda: f64,
    pub fit: FitResult,
    pub analysis: FitAnalysis,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum DiagnosticKind {
    RoundExhausted,
    FitFailed,
    AnalysisFailed,
    ScoreUnavailable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnalysisDiagnostic {
    pub kind: DiagnosticKind,
    pub round: usize,
    pub topology: Option<usize>,
    pub peak_index: Option<usize>,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnalysisResult {
    pub selected: CandidateAnalysis,
    /// Includes converged and non-converged fits in deterministic canonical order.
    pub candidates: Vec<CandidateAnalysis>,
    pub diagnostics: Vec<AnalysisDiagnostic>,
    pub reliability: crate::profile::reliability::ReliabilityAssessment,
}

/// Compute physical-parameter standard errors at a fitted optimum. The length
/// column is included analytically even though length was profiled out by the
/// optimizer. Finite differences use central formulas when both physical trials
/// are feasible and a one-sided formula at positivity, box, or simplex bounds.
pub fn parameter_standard_errors(
    fitting_histogram: &Histogram,
    fit: &FitResult,
    transform_exp: f64,
) -> Result<StandardErrors> {
    validate_transform_exp(transform_exp)?;
    let model = Model::new(fit.model)?;
    let parameter_count = fit.named_parameters.len();
    let mut output = StandardErrors {
        values: vec![None; parameter_count],
        warnings: Vec::new(),
    };
    if parameter_count != 4 + model.rate_partitions().len() {
        return Err(ProfileError::InvalidParameter {
            name: "named_parameters".to_owned(),
            reason: "does not match the fitted model".to_owned(),
        });
    }
    let bins = &fitting_histogram.bins()[..fitting_histogram.bins().len().min(MAX_FITTING_POINTS)];
    if bins.len() <= parameter_count {
        output.warnings.push(format!(
            "standard errors unavailable: {} residuals for {parameter_count} physical parameters",
            bins.len()
        ));
        return Ok(output);
    }

    let base_unit = unit_predictions(&model, &fit.parameters, bins, transform_exp)?;
    let mut rss = 0.0;
    for (bin, &unit) in bins.iter().zip(&base_unit) {
        let observed = (bin.coverage as f64).powf(transform_exp) * bin.frequency as f64;
        let residual = observed - fit.parameters.length * unit;
        rss += residual * residual;
    }
    if !rss.is_finite() {
        output
            .warnings
            .push("standard errors unavailable: non-finite fitted RSS".to_owned());
        return Ok(output);
    }

    let mut jacobian = vec![0.0; bins.len() * parameter_count];
    for row in 0..bins.len() {
        jacobian[row * parameter_count + 2] = -base_unit[row];
    }
    for column in 0..parameter_count {
        if column == 2 {
            continue;
        }
        let Some(derivative) = physical_derivative(
            &model,
            &fit.parameters,
            &base_unit,
            bins,
            transform_exp,
            column,
        ) else {
            output.warnings.push(format!(
                "standard errors unavailable: no feasible derivative for parameter {}",
                fit.named_parameters[column].name
            ));
            return Ok(output);
        };
        for row in 0..bins.len() {
            jacobian[row * parameter_count + column] = derivative[row];
        }
    }

    // Column equilibration keeps the large physical length column from
    // dominating the normal equations. The covariance is transformed back to
    // physical units after inversion.
    let mut scales = vec![0.0; parameter_count];
    for column in 0..parameter_count {
        let mut sum = 0.0;
        for row in 0..bins.len() {
            let value = jacobian[row * parameter_count + column];
            sum += value * value;
        }
        scales[column] = sum.sqrt();
        if !scales[column].is_finite() || scales[column] <= 1e-20 {
            output.warnings.push(format!(
                "rank-deficient Jacobian: column {} is zero or non-finite",
                fit.named_parameters[column].name
            ));
            return Ok(output);
        }
    }

    let mut normal = vec![0.0; parameter_count * parameter_count];
    for row in 0..bins.len() {
        for column in 0..parameter_count {
            let left = jacobian[row * parameter_count + column] / scales[column];
            for other in 0..=column {
                let right = jacobian[row * parameter_count + other] / scales[other];
                normal[column * parameter_count + other] += left * right;
            }
        }
    }
    for column in 0..parameter_count {
        for other in 0..column {
            normal[other * parameter_count + column] = normal[column * parameter_count + other];
        }
    }
    let Some(inverse) = invert_normal_matrix(&normal, parameter_count) else {
        output.warnings.push(
            "singular or rank-deficient Jacobian normal matrix; standard errors unavailable"
                .to_owned(),
        );
        return Ok(output);
    };

    let variance_factor = rss / (bins.len() - parameter_count) as f64;
    for column in 0..parameter_count {
        let variance = variance_factor * inverse[column * parameter_count + column]
            / (scales[column] * scales[column]);
        if variance.is_finite() && variance >= 0.0 {
            let standard_error = variance.sqrt();
            if standard_error.is_finite() {
                output.values[column] = Some(standard_error);
            } else {
                output.warnings.push(format!(
                    "non-finite standard error for {}",
                    fit.named_parameters[column].name
                ));
            }
        } else {
            output.warnings.push(format!(
                "invalid variance for {}: {variance}",
                fit.named_parameters[column].name
            ));
        }
    }
    Ok(output)
}

/// Compute uncertainty, original-histogram estimates, and post-error-cutoff
/// scores for one fit. The fitting histogram controls only the covariance; all
/// reported estimates and scores use the full original histogram.
pub fn analyze_fit(
    original_histogram: &Histogram,
    fitting_histogram: &Histogram,
    fit: &FitResult,
    transform_exp: f64,
) -> Result<FitAnalysis> {
    let uncertainty = parameter_standard_errors(fitting_histogram, fit, transform_exp)?;
    let mut warnings = uncertainty.warnings;
    let model = Model::new(fit.model)?;
    let parameters = &fit.parameters;
    let coefficients = model.evaluate(parameters)?;
    let bins = original_histogram.bins();
    let mut predictions = Vec::with_capacity(bins.len());
    let mut unique_predictions = Vec::with_capacity(bins.len());
    let mut total_kmer_observations = 0.0;
    for bin in bins {
        let x = bin.coverage as f64;
        total_kmer_observations += x * bin.frequency as f64;
        predictions.push(
            parameters.length
                * model.mixture_frequency(
                    bin.coverage,
                    parameters.lambda,
                    parameters.bias,
                    &coefficients.alpha,
                ),
        );
        unique_predictions.push(
            parameters.length
                * model.mixture_frequency(
                    bin.coverage,
                    parameters.lambda,
                    parameters.bias,
                    &coefficients.unique_alpha,
                ),
        );
    }
    if !total_kmer_observations.is_finite() || total_kmer_observations <= 0.0 {
        return Err(ProfileError::InvalidParameter {
            name: "histogram".to_owned(),
            reason: "total coverage-weighted observations must be finite and positive".to_owned(),
        });
    }

    let lambda_se = uncertainty.values.first().copied().flatten();
    let uses_point_estimate = lambda_se.is_none();
    if uses_point_estimate {
        warnings.push(
            "lambda standard error unavailable; error cutoff and length intervals use the point estimate"
                .to_owned(),
        );
    }
    let lambda_lower = lambda_se.map_or(parameters.lambda, |se| {
        (parameters.lambda - 2.0 * se).max(0.0)
    });
    let x_err = lambda_lower.floor().max(1.0) as u64;
    let last_error_index = bins
        .iter()
        .rposition(|bin| bin.coverage <= x_err)
        .unwrap_or(0);
    let residuals: Vec<f64> = bins
        .iter()
        .zip(&predictions)
        .map(|(bin, prediction)| bin.frequency as f64 - prediction)
        .collect();
    let mut first_zero_index = last_error_index;
    for (index, residual) in residuals.iter().enumerate().take(last_error_index + 1) {
        if *residual < 1.0 {
            first_zero_index = index;
            break;
        }
    }

    let mut error_kmers = 0.0;
    for (bin, residual) in bins.iter().zip(&residuals).take(first_zero_index + 1) {
        error_kmers += bin.coverage as f64 * residual.max(1e-10);
    }
    let raw_fraction = error_kmers / total_kmer_observations;
    if !raw_fraction.is_finite() {
        return Err(ProfileError::InvalidParameter {
            name: "error_kmers".to_owned(),
            reason: "error fraction is non-finite".to_owned(),
        });
    }
    let error_fraction = raw_fraction.clamp(0.0, 1.0);
    if error_fraction != raw_fraction {
        warnings.push(format!(
            "error fraction {raw_fraction} was clamped to {error_fraction}"
        ));
        error_kmers = error_fraction * total_kmer_observations;
    }
    let non_error_kmers = total_kmer_observations - error_kmers;
    let read_error_rate = stable_error_rate(error_fraction, fit.model.kmer_length);
    let ploidy = fit.model.ploidy as f64;
    let denominator = ploidy * parameters.lambda;
    let haploid_length = non_error_kmers / denominator;

    let unique_kmers = bins
        .iter()
        .zip(&unique_predictions)
        .map(|(bin, prediction)| bin.coverage as f64 * prediction)
        .sum::<f64>();
    let unclamped_repeat = non_error_kmers - unique_kmers;
    let repeat_kmers = unclamped_repeat.max(0.0);
    let closure_residual = non_error_kmers - unique_kmers - repeat_kmers;
    let repeat_length = repeat_kmers / denominator;
    let unique_length = if repeat_kmers == 0.0 {
        haploid_length
    } else {
        unique_kmers / denominator
    };

    let lambda = direct_estimate(parameters.lambda, lambda_se, Some(f64::INFINITY));
    let model_length = direct_estimate(
        parameters.length,
        uncertainty.values.get(2).copied().flatten(),
        Some(f64::INFINITY),
    );
    let repetitiveness = direct_estimate(
        parameters.repetitiveness,
        uncertainty.values.get(3).copied().flatten(),
        Some(1.0),
    );
    let bias = direct_estimate(
        parameters.bias,
        uncertainty.values.get(1).copied().flatten(),
        Some(f64::INFINITY),
    );
    let heterozygosity_rates: Vec<EstimateWithInterval> = parameters
        .heterozygosity
        .iter()
        .enumerate()
        .map(|(index, &rate)| {
            direct_estimate(
                rate,
                uncertainty.values.get(index + 4).copied().flatten(),
                Some(1.0),
            )
        })
        .collect();
    let (total_heterozygosity, total_homozygosity) =
        aggregate_rate_estimates(&heterozygosity_rates);

    let length_interval = |numerator: f64, label: &str, warnings: &mut Vec<String>| {
        lambda_se.and_then(|se| {
            let low = (parameters.lambda - 2.0 * se).max(0.0);
            let high = parameters.lambda + 2.0 * se;
            if low > 0.0 && high.is_finite() {
                let interval = Interval {
                    min: numerator / (ploidy * high),
                    max: numerator / (ploidy * low),
                };
                if interval.min.is_finite() && interval.max.is_finite() {
                    return Some(interval);
                }
            }
            warnings.push(format!(
                "{label} interval unavailable because the lambda lower bound is zero or non-finite"
            ));
            None
        })
    };
    let haploid_interval = length_interval(non_error_kmers, "haploid length", &mut warnings);
    let unique_interval = if repeat_kmers == 0.0 {
        haploid_interval
    } else {
        length_interval(unique_kmers, "unique length", &mut warnings)
    };
    let repeat_interval = length_interval(repeat_kmers, "repeat length", &mut warnings);

    let estimates = GenomeEstimates {
        total_kmer_observations,
        error_kmers,
        non_error_kmers,
        unique_kmers,
        repeat_kmers,
        closure_residual,
        read_error_rate,
        haploid_length: EstimateWithInterval {
            estimate: haploid_length,
            interval: haploid_interval,
        },
        unique_length: EstimateWithInterval {
            estimate: unique_length,
            interval: unique_interval,
        },
        repeat_length: EstimateWithInterval {
            estimate: repeat_length,
            interval: repeat_interval,
        },
        model_length,
        lambda,
        total_heterozygosity,
        total_homozygosity,
        repetitiveness,
        bias,
        heterozygosity_rates,
    };

    let kcovfloor = x_err;
    let scores = score_model(
        bins,
        &predictions,
        fit.model.ploidy as u64,
        transform_exp,
        first_zero_index,
        kcovfloor,
        &mut warnings,
    );
    Ok(FitAnalysis {
        standard_errors: uncertainty.values,
        estimates,
        scores,
        error_cutoff: ErrorCutoff {
            first_zero: first_zero_index + 1,
            last_error_row: last_error_index + 1,
            lambda_lower,
            x_err,
            uses_point_estimate,
        },
        warnings,
    })
}

struct CandidateTask {
    round: usize,
    start_row: usize,
    topology: usize,
    peak_index: usize,
    start_lambda: f64,
    histogram: Histogram,
}

enum CandidateOutcome {
    Ok(Box<CandidateAnalysis>),
    Fail {
        kind: DiagnosticKind,
        round: usize,
        topology: usize,
        peak_index: usize,
        message: String,
        is_fit_error: bool,
    },
}

/// Find up to `max_peaks` prominent local spectral peaks in raw frequency,
/// ordered deterministically by descending prominence then coverage ascending.
fn local_spectral_peaks(histogram: &Histogram, max_peaks: usize) -> Vec<f64> {
    let bins = histogram.bins();
    if bins.is_empty() {
        return Vec::new();
    }
    let global_max = bins.iter().map(|b| b.frequency).max().unwrap_or(0) as f64;
    if global_max <= 0.0 {
        return vec![bins[0].coverage.max(1) as f64];
    }
    // Only genuine interior local maxima above the low-coverage error tail
    // (never the coverage=1 error peak, which would send lambda0 below 1).
    let mut peaks: Vec<(u64, u64)> = Vec::new();
    for (i, bin) in bins.iter().enumerate() {
        if i == 0 || i + 1 == bins.len() || bin.coverage < 3 {
            continue;
        }
        let left_ok = bin.frequency > bins[i - 1].frequency;
        let right_ok = bin.frequency >= bins[i + 1].frequency;
        if left_ok && right_ok && bin.frequency as f64 >= 0.03 * global_max {
            peaks.push((bin.frequency, bin.coverage));
        }
    }
    peaks.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let mut chosen: Vec<u64> = Vec::new();
    for (_, cov) in peaks {
        if chosen.iter().all(|&c| {
            let denom = c.max(cov).max(1) as f64;
            (c as f64 - cov as f64).abs() / denom > 0.12
        }) {
            chosen.push(cov);
        }
        if chosen.len() >= max_peaks {
            break;
        }
    }
    chosen.sort_unstable();
    if chosen.is_empty() {
        chosen.push(bins[0].coverage.max(1));
    }
    chosen.into_iter().map(|c| (c as f64).max(1e-6)).collect()
}

/// Global deterministic multi-start lambda0 pool: foldings of multiple local
/// spectral peaks plus a log-spaced neighborhood grid over the plausible coverage
/// range. Distinct initial values make basin `start_count` a true cross-start
/// attraction measure rather than counting repeated identical per-round seeds.
pub const MAX_GLOBAL_STARTS: usize = 24;

fn global_lambda_pool(
    preprocessed: &[HistogramBin],
    first_round_histogram: &Histogram,
    options: &AnalysisOptions,
    transform_exp: f64,
) -> Result<Vec<f64>> {
    let preprocessed_hist = Histogram::from_bins(preprocessed.to_vec())?;
    let dom = options
        .initial_lambda
        .unwrap_or_else(|| first_transformed_maximum(first_round_histogram.bins(), transform_exp));
    let peaks = local_spectral_peaks(&preprocessed_hist, 4);
    let mut raw = Vec::new();
    if let Some(user_l) = options.initial_lambda {
        raw.push(user_l.max(1e-6));
        for p in 2..=options.ploidy {
            raw.push((user_l / p as f64).max(1e-6));
        }
    }
    for p in 1..=options.ploidy {
        raw.push((dom / p as f64).max(1e-6));
        for lp in &peaks {
            raw.push((lp / p as f64).max(1e-6));
        }
    }

    let pmax = options.ploidy.max(1) as f64;
    let min_fold = peaks
        .iter()
        .map(|p| *p / pmax)
        .fold(dom / pmax, |a, b| a.min(b));
    let lo = (min_fold * 0.75).max(2.0);
    let hi = (dom * 1.1).max(lo * 1.5);
    let grid_n = 16usize;
    for i in 0..grid_n {
        let t = i as f64 / (grid_n - 1) as f64;
        raw.push(lo * (hi / lo).powf(t));
    }

    raw.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mut uniq: Vec<f64> = Vec::new();
    for v in raw {
        if v.is_finite() && v > 0.0 && uniq.iter().all(|&u| rel_diff_seeds(u, v) > 0.03) {
            uniq.push(v);
        }
    }
    if uniq.len() <= MAX_GLOBAL_STARTS {
        if let Some(user_l) = options.initial_lambda {
            if uniq.iter().all(|&u| (u - user_l).abs() > 1e-9) {
                uniq.push(user_l);
                uniq.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            }
        }
        return Ok(uniq);
    }
    let mut out = Vec::with_capacity(MAX_GLOBAL_STARTS);
    for i in 0..MAX_GLOBAL_STARTS {
        let idx = i * (uniq.len() - 1) / (MAX_GLOBAL_STARTS - 1);
        let v = uniq[idx];
        if out.last().is_none_or(|last: &f64| (last - v).abs() > 1e-12) {
            out.push(v);
        }
    }
    if let Some(user_l) = options.initial_lambda {
        if out.iter().all(|&u| (u - user_l).abs() > 1e-9) {
            out.push(user_l);
            out.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        }
    }
    Ok(out)
}

fn rel_diff_seeds(a: f64, b: f64) -> f64 {
    let d = a.abs().max(b.abs());
    if d == 0.0 {
        0.0
    } else {
        (a - b).abs() / d
    }
}

fn evaluate_candidate_task(
    original: &Histogram,
    task: &CandidateTask,
    options: &AnalysisOptions,
    transform_exp: f64,
) -> CandidateOutcome {
    let model = ModelSpec {
        ploidy: options.ploidy,
        kmer_length: options.kmer_length,
        topology: task.topology,
    };
    let fit_options = FitOptions {
        model,
        initial_lambda: Some(task.start_lambda),
        initial_bias: options.initial_bias.unwrap_or(0.5),
        initial_repetitiveness: options.initial_repetitiveness.unwrap_or(0.10),
        transform_exp,
    };
    let mut fit = match fit_histogram(&task.histogram, &fit_options) {
        Ok(f) => f,
        Err(error) => {
            return CandidateOutcome::Fail {
                kind: DiagnosticKind::FitFailed,
                round: task.round,
                topology: task.topology,
                peak_index: task.peak_index,
                message: error.to_string(),
                is_fit_error: true,
            };
        }
    };
    fit.peak_index = task.peak_index;
    match analyze_fit(original, &task.histogram, &fit, transform_exp) {
        Ok(analysis) => CandidateOutcome::Ok(Box::new(CandidateAnalysis {
            round: task.round,
            start_row: task.start_row,
            topology: task.topology,
            peak_index: task.peak_index,
            start_lambda: task.start_lambda,
            fit,
            analysis,
        })),
        Err(error) => CandidateOutcome::Fail {
            kind: DiagnosticKind::AnalysisFailed,
            round: task.round,
            topology: task.topology,
            peak_index: task.peak_index,
            message: error.to_string(),
            is_fit_error: true,
        },
    }
}

/// Run deterministic multi-start, multi-peak, multi-round candidate fits in a
/// local rayon pool and select via basin clustering + cross-round consistency.
/// Parallel candidate order is canonicalized before reduction so `--threads 1`
/// and `--threads 20` produce bit-identical `AnalysisResult` content.
pub fn analyze_histogram(
    histogram: &Histogram,
    options: &AnalysisOptions,
) -> Result<AnalysisResult> {
    validate_analysis_options(options)?;
    let transform_exp = options.transform_exp.unwrap_or(1.0);
    let topologies = selected_topologies(options)?;
    let preprocessed = preprocess_for_fitting(histogram, options.max_kmer_coverage);
    if preprocessed.is_empty() {
        return Err(ProfileError::FitFailed);
    }
    let start_index = transformed_valley(&preprocessed, transform_exp);
    let mut valid_rounds: Vec<(usize, usize, Histogram)> = Vec::new();
    let mut diagnostics = Vec::new();
    for round in 0..options.num_rounds {
        let skip = round
            .checked_mul(options.start_shift)
            .and_then(|shift| start_index.checked_add(shift));
        let Some(skip) = skip.filter(|&skip| skip < preprocessed.len()) else {
            diagnostics.push(AnalysisDiagnostic {
                kind: DiagnosticKind::RoundExhausted,
                round,
                topology: None,
                peak_index: None,
                message: "round start is beyond the preprocessed histogram".to_owned(),
            });
            continue;
        };
        let round_histogram = Histogram::from_bins(preprocessed[skip..].to_vec())?;
        valid_rounds.push((round, skip + 1, round_histogram));
    }
    if valid_rounds.is_empty() {
        return Err(ProfileError::FitFailed);
    }

    let pool = global_lambda_pool(&preprocessed, &valid_rounds[0].2, options, transform_exp)?;
    let mut tasks: Vec<CandidateTask> = Vec::with_capacity(pool.len());
    for (idx, &start_lambda) in pool.iter().enumerate() {
        let (round, start_row, round_histogram) = &valid_rounds[idx % valid_rounds.len()];
        let topology = topologies[idx % topologies.len()];
        tasks.push(CandidateTask {
            round: *round,
            start_row: *start_row,
            topology,
            peak_index: idx + 1,
            start_lambda,
            histogram: round_histogram.clone(),
        });
    }

    // Canonical task order independent of seed discovery order: (round, topology, start_lambda_bits).
    tasks.sort_by_key(|t| (t.round, t.topology, t.start_lambda.to_bits()));
    // Renumber peak_index sequentially within each round after canonical sort.
    let mut cur_round = usize::MAX;
    let mut running_peak = 0usize;
    for t in &mut tasks {
        if t.round != cur_round {
            cur_round = t.round;
            running_peak = 0;
        }
        running_peak += 1;
        t.peak_index = running_peak;
    }

    let resolved_threads = if options.threads == 0 {
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
    } else {
        options.threads
    };
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(resolved_threads)
        .build()
        .map_err(|_| ProfileError::FitFailed)?;

    let outcomes: Vec<CandidateOutcome> = pool.install(|| {
        tasks
            .par_iter()
            .map(|task| evaluate_candidate_task(histogram, task, options, transform_exp))
            .collect()
    });

    let total_starts = outcomes.len();
    let mut failed_starts = 0usize;
    let mut candidates = Vec::new();
    let mut start_lambdas = Vec::new();
    for outcome in outcomes {
        match outcome {
            CandidateOutcome::Ok(c) => {
                start_lambdas.push(c.start_lambda);
                candidates.push(*c);
            }
            CandidateOutcome::Fail {
                kind,
                round,
                topology,
                peak_index,
                message,
                is_fit_error,
            } => {
                if is_fit_error {
                    failed_starts += 1;
                }
                diagnostics.push(AnalysisDiagnostic {
                    kind,
                    round,
                    topology: Some(topology),
                    peak_index: Some(peak_index),
                    message,
                });
            }
        }
    }

    let (selected_index, reliability) = crate::profile::reliability::select_and_assess(
        &candidates,
        &start_lambdas,
        failed_starts,
        total_starts,
        options.strict_bio,
    )
    .ok_or(ProfileError::FitFailed)?;

    Ok(AnalysisResult {
        selected: candidates[selected_index].clone(),
        candidates,
        diagnostics,
        reliability,
    })
}

fn unit_predictions(
    model: &Model,
    parameters: &ModelParameters,
    bins: &[HistogramBin],
    transform_exp: f64,
) -> Result<Vec<f64>> {
    let coefficients = model.evaluate(parameters)?;
    bins.iter()
        .map(|bin| {
            let weight = (bin.coverage as f64).powf(transform_exp);
            let value = weight
                * model.mixture_frequency(
                    bin.coverage,
                    parameters.lambda,
                    parameters.bias,
                    &coefficients.alpha,
                );
            if value.is_finite() {
                Ok(value)
            } else {
                Err(ProfileError::InvalidParameter {
                    name: "prediction".to_owned(),
                    reason: "non-finite unit prediction in Jacobian".to_owned(),
                })
            }
        })
        .collect()
}

fn physical_derivative(
    model: &Model,
    parameters: &ModelParameters,
    base_unit: &[f64],
    bins: &[HistogramBin],
    transform_exp: f64,
    column: usize,
) -> Option<Vec<f64>> {
    let value = physical_value(parameters, column)?;
    let step = FINITE_DIFFERENCE_STEP * value.abs().max(1.0);
    let upper = if column >= 3 { 1.0 } else { f64::INFINITY };
    let mut plus_value = (value + step).min(upper);
    let mut minus_value = value - step;
    if column < 2 && minus_value <= 0.0 {
        minus_value = value * 0.5;
    } else if column >= 3 {
        minus_value = minus_value.max(0.0);
    }
    if plus_value == value {
        plus_value = value;
    }

    let plus = if plus_value != value {
        let mut trial = parameters.clone();
        set_physical_value(&mut trial, column, plus_value);
        unit_predictions(model, &trial, bins, transform_exp).ok()
    } else {
        None
    };
    let minus = if minus_value != value && (column >= 2 || minus_value > 0.0) {
        let mut trial = parameters.clone();
        set_physical_value(&mut trial, column, minus_value);
        unit_predictions(model, &trial, bins, transform_exp).ok()
    } else {
        None
    };

    let mut derivative = Vec::with_capacity(bins.len());
    for row in 0..bins.len() {
        let value = match (&plus, &minus) {
            (Some(plus), Some(minus)) => {
                -parameters.length * (plus[row] - minus[row]) / (plus_value - minus_value)
            }
            (Some(plus), None) => {
                -parameters.length * (plus[row] - base_unit[row]) / (plus_value - value)
            }
            (None, Some(minus)) => {
                -parameters.length * (base_unit[row] - minus[row]) / (value - minus_value)
            }
            (None, None) => return None,
        };
        if !value.is_finite() {
            return None;
        }
        derivative.push(value);
    }
    Some(derivative)
}

fn physical_value(parameters: &ModelParameters, column: usize) -> Option<f64> {
    match column {
        0 => Some(parameters.lambda),
        1 => Some(parameters.bias),
        3 => Some(parameters.repetitiveness),
        index if index >= 4 => parameters.heterozygosity.get(index - 4).copied(),
        _ => None,
    }
}

fn set_physical_value(parameters: &mut ModelParameters, column: usize, value: f64) {
    match column {
        0 => parameters.lambda = value,
        1 => parameters.bias = value,
        3 => parameters.repetitiveness = value,
        index if index >= 4 => parameters.heterozygosity[index - 4] = value,
        _ => unreachable!("length is analytic and other columns are validated"),
    }
}

fn invert_normal_matrix(matrix: &[f64], size: usize) -> Option<Vec<f64>> {
    let mut inverse = vec![0.0; size * size];
    for column in 0..size {
        let mut rhs = vec![0.0; size];
        rhs[column] = 1.0;
        let solution = solve_linear_system(matrix, &rhs)?;
        for row in 0..size {
            if !solution[row].is_finite() {
                return None;
            }
            inverse[row * size + column] = solution[row];
        }
    }
    Some(inverse)
}

fn direct_estimate(
    estimate: f64,
    standard_error: Option<f64>,
    upper: Option<f64>,
) -> EstimateWithInterval {
    let interval = standard_error.and_then(|se| {
        let mut min = (estimate - 2.0 * se).max(0.0);
        let mut max = estimate + 2.0 * se;
        if let Some(upper) = upper {
            max = max.min(upper);
        }
        if min.is_finite() && max.is_finite() && min <= max {
            // Avoid negative zero in serialized reports.
            if min == 0.0 {
                min = 0.0;
            }
            Some(Interval { min, max })
        } else {
            None
        }
    });
    EstimateWithInterval { estimate, interval }
}

fn aggregate_rate_estimates(
    rates: &[EstimateWithInterval],
) -> (EstimateWithInterval, EstimateWithInterval) {
    let heterozygosity = rates.iter().map(|rate| rate.estimate).sum::<f64>();
    let homozygosity = 1.0 - heterozygosity;
    if rates.iter().all(|rate| rate.interval.is_some()) {
        let minimum = rates
            .iter()
            .map(|rate| rate.interval.expect("checked").min)
            .sum::<f64>()
            .clamp(0.0, 1.0);
        let maximum = rates
            .iter()
            .map(|rate| rate.interval.expect("checked").max)
            .sum::<f64>()
            .clamp(0.0, 1.0);
        (
            EstimateWithInterval {
                estimate: heterozygosity,
                interval: Some(Interval {
                    min: minimum,
                    max: maximum,
                }),
            },
            EstimateWithInterval {
                estimate: homozygosity,
                interval: Some(Interval {
                    min: (1.0 - maximum).max(0.0),
                    max: (1.0 - minimum).min(1.0),
                }),
            },
        )
    } else {
        (
            EstimateWithInterval {
                estimate: heterozygosity,
                interval: None,
            },
            EstimateWithInterval {
                estimate: homozygosity,
                interval: None,
            },
        )
    }
}

#[allow(clippy::too_many_arguments)]
fn score_model(
    bins: &[HistogramBin],
    predictions: &[f64],
    ploidy: u64,
    transform_exp: f64,
    first_zero: usize,
    kcovfloor: u64,
    warnings: &mut Vec<String>,
) -> ModelScores {
    let all = score_range(
        "all",
        bins,
        predictions,
        transform_exp,
        first_zero,
        u64::MAX,
        warnings,
    );
    let full_limit = (2_u64.saturating_mul(ploidy).saturating_add(1)).saturating_mul(kcovfloor);
    let unique_limit = ploidy.saturating_add(1).saturating_mul(kcovfloor);
    let full = score_range(
        "full",
        bins,
        predictions,
        transform_exp,
        first_zero,
        full_limit,
        warnings,
    );
    let unique = score_range(
        "unique",
        bins,
        predictions,
        transform_exp,
        first_zero,
        unique_limit,
        warnings,
    );
    ModelScores { all, full, unique }
}

#[allow(clippy::too_many_arguments)]
fn score_range(
    label: &str,
    bins: &[HistogramBin],
    predictions: &[f64],
    transform_exp: f64,
    first_zero: usize,
    coverage_limit: u64,
    warnings: &mut Vec<String>,
) -> Option<ModelScore> {
    let mut rss = 0.0;
    let mut absolute = 0.0;
    let mut denominator = 0.0;
    let mut count = 0_usize;
    for (bin, prediction) in bins.iter().zip(predictions).skip(first_zero) {
        if bin.coverage > coverage_limit {
            continue;
        }
        let weight = (bin.coverage as f64).powf(transform_exp);
        let observed = weight * bin.frequency as f64;
        let residual = observed - weight * prediction;
        rss += residual * residual;
        absolute += residual.abs();
        denominator += observed;
        count += 1;
    }
    if count == 0 || denominator == 0.0 {
        warnings.push(format!(
            "{label} score unavailable: empty range or zero transformed-observation denominator"
        ));
        return None;
    }
    let score = ModelScore {
        rss,
        l1_fit: 1.0 - absolute / denominator,
    };
    if score.rss.is_finite() && score.l1_fit.is_finite() {
        Some(score)
    } else {
        warnings.push(format!("{label} score unavailable: non-finite result"));
        None
    }
}

fn stable_error_rate(error_fraction: f64, kmer_length: u32) -> f64 {
    let log_survival = (-error_fraction).ln_1p();
    (-(log_survival / f64::from(kmer_length)).exp_m1()).clamp(0.0, 1.0)
}

fn validate_analysis_options(options: &AnalysisOptions) -> Result<()> {
    Model::new(ModelSpec {
        ploidy: options.ploidy,
        kmer_length: options.kmer_length,
        topology: 0,
    })?;
    if options.num_rounds == 0 {
        return Err(ProfileError::InvalidParameter {
            name: "num_rounds".to_owned(),
            reason: "must be positive".to_owned(),
        });
    }
    if let Some(lambda) = options.initial_lambda {
        validate_positive_finite("initial_lambda", lambda)?;
    }
    if let Some(bias) = options.initial_bias {
        validate_positive_finite("initial_bias", bias)?;
    }
    if let Some(repetitiveness) = options.initial_repetitiveness {
        if !repetitiveness.is_finite() || !(0.0..=1.0).contains(&repetitiveness) {
            return Err(ProfileError::InvalidParameter {
                name: "initial_repetitiveness".to_owned(),
                reason: "must be finite and in [0,1]".to_owned(),
            });
        }
    }
    validate_transform_exp(options.transform_exp.unwrap_or(1.0))
}

fn validate_transform_exp(transform_exp: f64) -> Result<()> {
    if transform_exp.is_finite() && transform_exp >= 0.0 {
        Ok(())
    } else {
        Err(ProfileError::InvalidParameter {
            name: "transform_exp".to_owned(),
            reason: "must be finite and non-negative".to_owned(),
        })
    }
}

fn validate_positive_finite(name: &str, value: f64) -> Result<()> {
    if value.is_finite() && value > 0.0 {
        Ok(())
    } else {
        Err(ProfileError::InvalidParameter {
            name: name.to_owned(),
            reason: "must be finite and positive".to_owned(),
        })
    }
}

fn selected_topologies(options: &AnalysisOptions) -> Result<Vec<usize>> {
    let catalog = topology_catalog(options.ploidy)?;
    match options.topology {
        TopologySelection::Full => Ok(vec![0]),
        TopologySelection::Explicit(topology) => {
            if catalog.get(topology).is_some() {
                Ok(vec![topology])
            } else {
                Err(ProfileError::InvalidTopology {
                    ploidy: options.ploidy,
                    topology,
                })
            }
        }
        TopologySelection::AllExplicit => Ok((1..catalog.len()).collect()),
    }
}

fn preprocess_for_fitting(
    histogram: &Histogram,
    max_kmer_coverage: Option<u64>,
) -> Vec<HistogramBin> {
    let bins = histogram.bins();
    let first = usize::from(bins.first().is_some_and(|bin| bin.coverage == 0));
    if first >= bins.len() {
        return Vec::new();
    }
    let without_zero = &bins[first..];
    let without_last = &without_zero[..without_zero.len().saturating_sub(1)];
    without_last
        .iter()
        .copied()
        .filter(|bin| max_kmer_coverage.is_none_or(|maximum| bin.coverage <= maximum))
        .collect()
}

fn transformed_valley(bins: &[HistogramBin], transform_exp: f64) -> usize {
    let mut minimum = f64::INFINITY;
    let mut start = 0;
    for (index, bin) in bins.iter().take(TYPICAL_ERROR).enumerate() {
        let value = (bin.coverage as f64).powf(transform_exp) * bin.frequency as f64;
        if value <= minimum {
            minimum = value;
            start = index;
        }
    }
    start
}

fn first_transformed_maximum(bins: &[HistogramBin], transform_exp: f64) -> f64 {
    let mut maximum = f64::NEG_INFINITY;
    let mut coverage = bins.first().map_or(1, |bin| bin.coverage.max(1));
    for bin in bins {
        let value = (bin.coverage as f64).powf(transform_exp) * bin.frequency as f64;
        if value > maximum {
            maximum = value;
            coverage = bin.coverage;
        }
    }
    (coverage as f64).max(1e-6)
}

#[cfg(test)]
mod tests {
    use super::{analyze_fit, stable_error_rate, CandidateAnalysis, ModelScore};
    use crate::profile::{FitResult, Histogram, HistogramBin, Model, ModelParameters, ModelSpec};

    #[test]
    fn error_rate_is_stable_at_zero_tiny_and_one() {
        assert_eq!(stable_error_rate(0.0, 21), 0.0);
        assert_eq!(stable_error_rate(1.0, 21), 1.0);
        let tiny = 1e-15;
        let actual = stable_error_rate(tiny, 21);
        assert!(actual > 0.0);
        assert!((actual - tiny / 21.0).abs() < 1e-30);
    }

    fn selection_candidate(rss: f64, heterozygosity: f64, peak: usize) -> CandidateAnalysis {
        let spec = ModelSpec {
            ploidy: 1,
            kmer_length: 21,
            topology: 0,
        };
        let parameters = ModelParameters {
            lambda: 1.0,
            bias: 1e-8,
            length: 1.0,
            repetitiveness: 0.0,
            heterozygosity: Vec::new(),
        };
        let model = Model::new(spec).unwrap();
        let fit = FitResult {
            model: spec,
            named_parameters: model.named_parameters(&parameters),
            parameters,
            rss: 0.0,
            iterations: 1,
            converged: true,
            starts_attempted: 1,
            peak_index: peak,
        };
        let histogram = Histogram::from_bins(vec![
            HistogramBin {
                coverage: 1,
                frequency: 10,
            },
            HistogramBin {
                coverage: 2,
                frequency: 20,
            },
        ])
        .unwrap();
        let mut analysis = analyze_fit(&histogram, &histogram, &fit, 1.0).unwrap();
        analysis.scores.all = Some(ModelScore { rss, l1_fit: 0.0 });
        analysis.estimates.total_heterozygosity.estimate = heterozygosity;
        CandidateAnalysis {
            round: 0,
            start_row: 1,
            topology: 0,
            peak_index: peak,
            start_lambda: 1.0,
            fit,
            analysis,
        }
    }

    #[test]
    fn basin_selection_deterministic_tie_and_reliability_fields_present() {
        use crate::profile::reliability::select_and_assess;
        let first = selection_candidate(100.0, 0.01, 1);
        let mut second = selection_candidate(100.0, 0.01, 2);
        second.round = 1;
        let candidates = vec![first, second];
        let (sel, rel) = select_and_assess(&candidates, &[1.0, 1.0], 0, 2, false).unwrap();
        assert_eq!(
            sel, 0,
            "same basin representative picks lowest RSS member deterministically"
        );
        assert_eq!(
            rel.grade.as_str(),
            "low",
            "toy CI/rank-deficient toy candidate graded low"
        );
        assert_eq!(rel.basin_count, 1);
    }
}
