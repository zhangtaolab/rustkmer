use crate::smudgeplot::aggregate::{
    build_fishnet, reannotate_local, DescriptiveSummary, Fishnet, LocalAggregation,
    LocalReannotation,
};
use crate::smudgeplot::{SmudgeplotError, SmudgeplotResult};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CentralityPoint {
    pub lambda: f64,
    pub centrality: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LambdaStage {
    /// 0 = coarse, 1 = medium, 2 = fine plus the half-lambda check.
    pub stage: usize,
    pub start: f64,
    pub stop: f64,
    pub step: f64,
    /// Every evaluated point in candidate order; the fine stage includes best/2 last.
    pub points: Vec<CentralityPoint>,
    pub best_lambda: f64,
    pub half_lambda_check: Option<CentralityPoint>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LambdaInference {
    pub lambda: f64,
    pub stages: Vec<LambdaStage>,
}

impl LambdaInference {
    pub fn evaluated_points(&self) -> impl Iterator<Item = &CentralityPoint> {
        self.stages.iter().flat_map(|stage| stage.points.iter())
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LambdaGridConfig {
    pub min_cov: f64,
    pub max_cov: f64,
}

impl Default for LambdaGridConfig {
    fn default() -> Self {
        Self {
            min_cov: 6.0,
            max_cov: 100.0,
        }
    }
}

/// Weighted mean mode-center deviation for an already-built fishnet.
pub fn fishnet_centrality(fishnet: &Fishnet) -> SmudgeplotResult<f64> {
    if fishnet.containers.is_empty() {
        return Ok(1.0);
    }
    let mut weighted_sum = 0.0;
    let mut total_size = 0u64;
    for container in &fishnet.containers {
        let center = container.mode_center;
        let structure = container.structure;
        let centrality = (f64::from(center.cov_a) / fishnet.lambda - f64::from(structure.a)).abs()
            + (f64::from(center.cov_b) / fishnet.lambda - f64::from(structure.b)).abs();
        weighted_sum += container.size as f64 * centrality;
        total_size = total_size
            .checked_add(container.size)
            .ok_or(SmudgeplotError::ArithmeticOverflow("centrality weight"))?;
    }
    if total_size == 0 {
        return Ok(1.0);
    }
    let result = weighted_sum / total_size as f64;
    if !result.is_finite() {
        return Err(SmudgeplotError::InvalidLambda(
            "centrality became non-finite".to_string(),
        ));
    }
    Ok(result)
}

/// Current three-stage grid search with deterministic integer-step generation.
pub fn infer_lambda(
    aggregation: &LocalAggregation,
    config: &LambdaGridConfig,
) -> SmudgeplotResult<LambdaInference> {
    if !config.min_cov.is_finite()
        || !config.max_cov.is_finite()
        || config.min_cov <= 0.0
        || config.max_cov <= 0.0
        || config.min_cov > config.max_cov
    {
        return Err(SmudgeplotError::InvalidLambda(
            "coverage bounds must be positive, finite, and min_cov <= max_cov".to_string(),
        ));
    }

    let parameters = [(0.05, 0.05, 2.0), (-1.9, 1.9, 0.2), (-0.19, 0.19, 0.01)];
    let mut stages = Vec::with_capacity(3);
    let mut previous_best: Option<f64> = None;

    for (stage_index, (lower_offset, upper_offset, step)) in parameters.into_iter().enumerate() {
        let (start, stop) = match previous_best {
            None => (
                config.min_cov.trunc() + lower_offset,
                config.max_cov.trunc() + upper_offset,
            ),
            Some(best) => (best.trunc() + lower_offset, best.trunc() + upper_offset),
        };
        let lambdas = arange(start, stop, step)?;
        let mut points = evaluate_candidates(aggregation, lambdas)?;
        let grid_best = best_point(&points)?;
        let mut best = grid_best;
        let mut half_lambda_check = None;

        if stage_index == 2 {
            let half = evaluate_candidates(aggregation, vec![grid_best.lambda / 2.0])?;
            half_lambda_check = half.first().copied();
            points.extend(half);
            best = best_point(&points)?;
        }

        stages.push(LambdaStage {
            stage: stage_index,
            start,
            stop,
            step,
            points,
            best_lambda: best.lambda,
            half_lambda_check,
        });
        previous_best = Some(best.lambda);
    }

    let lambda = previous_best.expect("all three stages were evaluated");
    Ok(LambdaInference { lambda, stages })
}

fn evaluate_candidates(
    aggregation: &LocalAggregation,
    lambdas: Vec<f64>,
) -> SmudgeplotResult<Vec<CentralityPoint>> {
    lambdas
        .into_iter()
        .map(|lambda| {
            let fishnet = build_fishnet(aggregation, lambda)?;
            Ok(CentralityPoint {
                lambda,
                centrality: fishnet_centrality(&fishnet)?,
            })
        })
        .collect()
}

/// Return the first minimum, preserving candidate-list tie behavior.
fn best_point(points: &[CentralityPoint]) -> SmudgeplotResult<CentralityPoint> {
    let mut iter = points.iter().copied();
    let mut best = iter.next().ok_or_else(|| {
        SmudgeplotError::InvalidLambda("a lambda grid produced no candidates".to_string())
    })?;
    for point in iter {
        if point.centrality < best.centrality {
            best = point;
        }
    }
    Ok(best)
}

/// Equivalent to `arange(start, stop, step)`: stop-exclusive and no cumulative addition.
fn arange(start: f64, stop: f64, step: f64) -> SmudgeplotResult<Vec<f64>> {
    if !start.is_finite() || !stop.is_finite() || !step.is_finite() || step <= 0.0 {
        return Err(SmudgeplotError::InvalidLambda(
            "grid start/stop must be finite and step must be positive".to_string(),
        ));
    }
    if start == stop {
        // Deliberate safety extension for min_cov == max_cov: evaluate the sole
        // representable point instead of failing in an empty argmin.
        return Ok(vec![start]);
    }
    let length = ((stop - start) / step).ceil();
    if !length.is_finite() || length <= 0.0 || length > 10_000_000.0 {
        return Err(SmudgeplotError::InvalidLambda(
            "grid is empty, non-finite, or exceeds 10 million candidates".to_string(),
        ));
    }
    let mut values = Vec::with_capacity(length as usize);
    for index in 0..(length as usize) {
        let value = start + index as f64 * step;
        if value < stop {
            values.push(value);
        }
    }
    Ok(values)
}

#[derive(Debug, Clone, PartialEq)]
pub struct SmudgeplotAnalysis {
    pub lambda: f64,
    /// `None` for a user-supplied lambda, so no centrality output is implied.
    pub inference: Option<LambdaInference>,
    pub fishnet: Fishnet,
    pub local_reannotation: LocalReannotation,
    pub descriptive_summary: DescriptiveSummary,
    pub warnings: Vec<String>,
}

/// Run the library analysis while keeping local and fishnet summaries distinct.
pub fn analyze_smudges(
    aggregation: &LocalAggregation,
    grid: &LambdaGridConfig,
    user_lambda: Option<f64>,
) -> SmudgeplotResult<SmudgeplotAnalysis> {
    let (lambda, inference) = match user_lambda {
        Some(lambda) => {
            if !lambda.is_finite() || lambda <= 0.0 {
                return Err(SmudgeplotError::InvalidLambda(
                    "user lambda must be positive and finite".to_string(),
                ));
            }
            (lambda, None)
        }
        None => {
            let inference = infer_lambda(aggregation, grid)?;
            (inference.lambda, Some(inference))
        }
    };
    let fishnet = build_fishnet(aggregation, lambda)?;
    let local_reannotation = reannotate_local(aggregation, lambda)?;
    let descriptive_summary = DescriptiveSummary::from_fishnet(&fishnet)?;
    let mut warnings = local_reannotation.warnings.clone();
    warnings.extend(descriptive_summary.warnings.iter().cloned());
    Ok(SmudgeplotAnalysis {
        lambda,
        inference,
        fishnet,
        local_reannotation,
        descriptive_summary,
        warnings,
    })
}
