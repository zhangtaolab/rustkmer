//! Deterministic multi-start fitting with analytically profiled linear length.

use serde::{Deserialize, Serialize};

use super::error::{ProfileError, Result};
use super::histogram::{Histogram, HistogramBin};
use super::model::{Model, ModelParameters, ModelSpec, NamedParameter};
use super::optimize::{levenberg_marquardt, LmOptions};

const MAX_FITTING_POINTS: usize = 2000;
const MAX_LM_ITERATIONS: usize = 200;
const MIN_HETEROZYGOSITY: f64 = 1e-5;

#[derive(Clone, Copy, Debug)]
pub struct FitOptions {
    pub model: ModelSpec,
    pub initial_lambda: Option<f64>,
    pub initial_bias: f64,
    pub initial_repetitiveness: f64,
    pub transform_exp: f64,
}

impl FitOptions {
    pub fn new(model: ModelSpec) -> Self {
        Self {
            model,
            ..Self::default()
        }
    }
}

impl Default for FitOptions {
    fn default() -> Self {
        Self {
            model: ModelSpec {
                ploidy: 2,
                kmer_length: 21,
                topology: 0,
            },
            initial_lambda: None,
            initial_bias: 0.5,
            initial_repetitiveness: 0.10,
            transform_exp: 1.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FitResult {
    pub model: ModelSpec,
    pub parameters: ModelParameters,
    pub named_parameters: Vec<NamedParameter>,
    pub rss: f64,
    pub iterations: usize,
    pub converged: bool,
    pub starts_attempted: usize,
    /// One-based peak hypothesis used for the selected initial lambda.
    pub peak_index: usize,
}

/// Fit at most 2000 points using deterministic peak hypotheses and six
/// heterozygosity starts. For each nonlinear trial, length is solved exactly as
/// `sum(a*b)/sum(a*a)`, where `a=x^e*mixture` and `b=x^e*observed`. This profiles
/// out a linear parameter without changing the transformed-RSS objective.
pub fn fit_histogram(histogram: &Histogram, options: &FitOptions) -> Result<FitResult> {
    let model = Model::new(options.model)?;
    if !options.initial_bias.is_finite() || options.initial_bias <= 0.0 {
        return Err(ProfileError::InvalidParameter {
            name: "initial_bias".to_owned(),
            reason: "must be finite and positive".to_owned(),
        });
    }
    if !options.initial_repetitiveness.is_finite()
        || !(0.0..=1.0).contains(&options.initial_repetitiveness)
    {
        return Err(ProfileError::InvalidParameter {
            name: "initial_repetitiveness".to_owned(),
            reason: "must be finite and in [0,1]".to_owned(),
        });
    }
    if !options.transform_exp.is_finite() || options.transform_exp < 0.0 {
        return Err(ProfileError::InvalidParameter {
            name: "transform_exp".to_owned(),
            reason: "must be finite and non-negative".to_owned(),
        });
    }
    let bins = &histogram.bins()[..histogram.bins().len().min(MAX_FITTING_POINTS)];
    let rate_count = model.rate_partitions().len();
    let patterns = initial_rate_patterns(rate_count);

    let peak_coverage = match options.initial_lambda {
        Some(lambda) if lambda.is_finite() && lambda > 0.0 => lambda,
        Some(_) => {
            return Err(ProfileError::InvalidParameter {
                name: "initial_lambda".to_owned(),
                reason: "must be finite and positive".to_owned(),
            })
        }
        None => automatic_peak(bins, options.transform_exp),
    };
    let peak_hypotheses: Vec<(usize, f64)> = if options.initial_lambda.is_some() {
        vec![(1, peak_coverage)]
    } else {
        (1..=options.model.ploidy)
            .map(|peak| (peak, (peak_coverage / peak as f64).max(1e-6)))
            .collect()
    };

    let lambda_upper = bins
        .last()
        .map_or(1000.0, |bin| bin.coverage as f64 * 4.0)
        .max(peak_coverage * 20.0)
        .max(1000.0);
    let lower = std::iter::once(1e-8_f64.ln())
        .chain(std::iter::once(1e-6_f64.ln()))
        .chain(std::iter::once(0.0))
        .chain(std::iter::repeat_n(MIN_HETEROZYGOSITY, rate_count))
        .collect::<Vec<_>>();
    let upper = std::iter::once(lambda_upper.ln())
        .chain(std::iter::once(1e4_f64.ln()))
        .chain(std::iter::once(1.0))
        .chain(std::iter::repeat_n(1.0, rate_count))
        .collect::<Vec<_>>();

    let mut best: Option<(f64, ModelParameters, usize, usize, bool)> = None;
    let mut starts_attempted = 0;
    let mut total_iterations = 0;
    for (peak_index, lambda) in peak_hypotheses {
        let initial_length = bins.iter().fold(0.0, |sum, bin| {
            sum + bin.coverage as f64 * bin.frequency as f64
        }) / lambda
            / options.model.ploidy as f64;
        if !initial_length.is_finite() || initial_length <= 0.0 {
            continue;
        }
        for rates in &patterns {
            starts_attempted += 1;
            let initial = std::iter::once(lambda.ln())
                .chain(std::iter::once(options.initial_bias.ln()))
                .chain(std::iter::once(options.initial_repetitiveness))
                .chain(rates.iter().copied())
                .collect::<Vec<_>>();
            let lm_options = LmOptions {
                max_iterations: MAX_LM_ITERATIONS,
                ..LmOptions::default()
            };
            let fit = levenberg_marquardt(
                &initial,
                &lower,
                &upper,
                bins.len(),
                lm_options,
                |trial, residuals| {
                    evaluate_profile(&model, bins, trial, options.transform_exp, residuals)
                        .is_some()
                },
            );
            total_iterations += fit.as_ref().map_or(0, |result| result.iterations);
            let Ok(fit) = fit else { continue };
            let Some(parameters) = evaluate_profile(
                &model,
                bins,
                &fit.parameters,
                options.transform_exp,
                &mut vec![0.0; bins.len()],
            ) else {
                continue;
            };
            let replace = best.as_ref().is_none_or(|(rss, ..)| fit.rss < *rss);
            if replace {
                best = Some((
                    fit.rss,
                    parameters,
                    peak_index,
                    fit.iterations,
                    fit.converged,
                ));
            }
        }
    }

    let (rss, parameters, peak_index, _, converged) = best.ok_or(ProfileError::FitFailed)?;
    let named_parameters = model.named_parameters(&parameters);
    Ok(FitResult {
        model: options.model,
        parameters,
        named_parameters,
        rss,
        iterations: total_iterations,
        converged,
        starts_attempted,
        peak_index,
    })
}

fn automatic_peak(bins: &[HistogramBin], transform_exp: f64) -> f64 {
    let mut best: Option<(f64, u64)> = None;
    for bin in bins {
        let value = (bin.coverage as f64).powf(transform_exp) * bin.frequency as f64;
        if best.is_none_or(|(best_value, _)| value > best_value) {
            best = Some((value, bin.coverage));
        }
    }
    let peak = best.map_or(1.0, |(_, coverage)| coverage as f64);
    if peak > 0.0 {
        peak
    } else {
        bins.last().map_or(1.0, |bin| bin.coverage.max(1) as f64)
    }
}

fn initial_rate_patterns(count: usize) -> Vec<Vec<f64>> {
    if count == 0 {
        return vec![Vec::new()];
    }
    let increasing = |base: f64| (0..count).map(|index| base * (index + 1) as f64).collect();
    let decreasing = |base: f64| {
        (0..count)
            .map(|index| base * (count - index) as f64)
            .collect()
    };
    vec![
        vec![0.001; count],
        increasing(0.001),
        decreasing(0.001),
        vec![0.01; count],
        increasing(0.01),
        decreasing(0.01),
    ]
}

fn evaluate_profile(
    model: &Model,
    bins: &[HistogramBin],
    nonlinear: &[f64],
    transform_exp: f64,
    residuals: &mut [f64],
) -> Option<ModelParameters> {
    if nonlinear.len() != model.rate_partitions().len() + 3 {
        return None;
    }
    let lambda = nonlinear[0].exp();
    let bias = nonlinear[1].exp();
    let repetitiveness = nonlinear[2];
    let heterozygosity = &nonlinear[3..];
    if !lambda.is_finite()
        || lambda <= 0.0
        || !bias.is_finite()
        || bias <= 0.0
        || heterozygosity.iter().sum::<f64>() > 1.0 + 1e-12
    {
        return None;
    }
    let coefficients = model.coefficients(repetitiveness, heterozygosity).ok()?;
    let mut numerator = 0.0;
    let mut denominator = 0.0;
    let mut transformed_observed = Vec::with_capacity(bins.len());
    let mut transformed_unit = Vec::with_capacity(bins.len());
    for bin in bins {
        let weight = (bin.coverage as f64).powf(transform_exp);
        let unit =
            weight * model.mixture_frequency(bin.coverage, lambda, bias, &coefficients.alpha);
        let observed = weight * bin.frequency as f64;
        numerator += unit * observed;
        denominator += unit * unit;
        transformed_observed.push(observed);
        transformed_unit.push(unit);
    }
    let length = numerator / denominator;
    if !length.is_finite() || length <= 0.0 {
        return None;
    }
    for ((residual, observed), unit) in residuals
        .iter_mut()
        .zip(transformed_observed)
        .zip(transformed_unit)
    {
        *residual = observed - length * unit;
        if !residual.is_finite() {
            return None;
        }
    }
    Some(ModelParameters {
        lambda,
        bias,
        length,
        repetitiveness,
        heterozygosity: heterozygosity.to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::{automatic_peak, evaluate_profile, initial_rate_patterns};
    use crate::profile::{HistogramBin, Model, ModelSpec};

    #[test]
    fn automatic_peak_uses_transformed_first_maximum() {
        let bins = vec![
            HistogramBin {
                coverage: 1,
                frequency: 50,
            },
            HistogramBin {
                coverage: 2,
                frequency: 30,
            },
            HistogramBin {
                coverage: 3,
                frequency: 20,
            },
        ];
        assert_eq!(automatic_peak(&bins, 1.0), 2.0);
        assert_eq!(automatic_peak(&bins, 0.0), 1.0);
    }

    #[test]
    fn six_reference_rate_patterns_are_ordered() {
        let patterns = initial_rate_patterns(3);
        assert_eq!(patterns.len(), 6);
        assert_eq!(patterns[0], vec![0.001; 3]);
        assert_eq!(patterns[1], vec![0.001, 0.002, 0.003]);
        assert_eq!(patterns[2], vec![0.003, 0.002, 0.001]);
        assert_eq!(patterns[3], vec![0.01; 3]);
        assert_eq!(patterns[4], vec![0.01, 0.02, 0.03]);
        assert_eq!(patterns[5], vec![0.03, 0.02, 0.01]);
    }

    #[test]
    fn profiled_length_matches_closed_form() {
        let model = Model::new(ModelSpec {
            ploidy: 2,
            kmer_length: 21,
            topology: 0,
        })
        .unwrap();
        let bins = vec![
            HistogramBin {
                coverage: 1,
                frequency: 100,
            },
            HistogramBin {
                coverage: 2,
                frequency: 200,
            },
            HistogramBin {
                coverage: 3,
                frequency: 80,
            },
        ];
        let nonlinear = [25.0_f64.ln(), 0.7_f64.ln(), 0.15, 0.04];
        let coefficients = model.coefficients(0.15, &[0.04]).unwrap();
        let mut numerator = 0.0;
        let mut denominator = 0.0;
        for bin in &bins {
            let a = bin.coverage as f64
                * model.mixture_frequency(bin.coverage, 25.0, 0.7, &coefficients.alpha);
            let b = bin.coverage as f64 * bin.frequency as f64;
            numerator += a * b;
            denominator += a * a;
        }
        let expected = numerator / denominator;
        let actual = evaluate_profile(&model, &bins, &nonlinear, 1.0, &mut [0.0; 3]).unwrap();
        assert!((actual.length - expected).abs() < 1e-10 * expected.max(1.0));
    }
}
