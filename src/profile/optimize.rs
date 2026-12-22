//! A small bounded Levenberg-Marquardt solver with central finite differences
//! and partial-pivoting Gaussian elimination.

use super::error::{ProfileError, Result};

#[derive(Clone, Copy, Debug)]
pub struct LmOptions {
    pub max_iterations: usize,
    pub finite_difference_step: f64,
    pub relative_tolerance: f64,
    pub step_tolerance: f64,
}

impl Default for LmOptions {
    fn default() -> Self {
        Self {
            max_iterations: 200,
            finite_difference_step: 1e-6,
            relative_tolerance: 1e-11,
            step_tolerance: 1e-10,
        }
    }
}

#[derive(Clone, Debug)]
pub struct LmResult {
    pub parameters: Vec<f64>,
    pub rss: f64,
    pub iterations: usize,
    pub converged: bool,
}

/// Minimize a sum of squared residuals subject to finite box bounds.
///
/// The callback returns false for a non-finite or otherwise infeasible trial.
/// Invalid trial steps and invalid one-sided finite differences are rejected
/// without aborting the whole fit. The returned RSS uses the same fixed,
/// sequential summation order on every call, making optimization deterministic.
pub fn levenberg_marquardt<F>(
    initial: &[f64],
    lower: &[f64],
    upper: &[f64],
    residual_count: usize,
    options: LmOptions,
    evaluate: F,
) -> Result<LmResult>
where
    F: Fn(&[f64], &mut [f64]) -> bool,
{
    let n = initial.len();
    if lower.len() != n
        || upper.len() != n
        || residual_count == 0
        || options.max_iterations == 0
        || !options.finite_difference_step.is_finite()
        || options.finite_difference_step <= 0.0
        || !options.relative_tolerance.is_finite()
        || options.relative_tolerance < 0.0
        || !options.step_tolerance.is_finite()
        || options.step_tolerance < 0.0
        || initial.iter().any(|value| !value.is_finite())
        || lower.iter().any(|value| !value.is_finite())
        || upper.iter().any(|value| !value.is_finite())
        || (0..n).any(|index| {
            lower[index] > upper[index]
                || initial[index] < lower[index]
                || initial[index] > upper[index]
        })
    {
        return Err(ProfileError::InvalidParameter {
            name: "optimizer".to_owned(),
            reason: "inconsistent dimensions, bounds, or iteration limit".to_owned(),
        });
    }

    let mut parameters = initial.to_vec();
    let mut residuals = vec![0.0; residual_count];
    if !evaluate(&parameters, &mut residuals) {
        return Err(ProfileError::InvalidInitialPoint);
    }
    let mut rss = sum_squares(&residuals);
    if !rss.is_finite() {
        return Err(ProfileError::InvalidInitialPoint);
    }

    let mut jacobian = vec![0.0; residual_count * n];
    let mut plus_residuals = vec![0.0; residual_count];
    let mut minus_residuals = vec![0.0; residual_count];
    let mut damping = 1e-3;
    let mut converged = false;
    let mut completed_iterations = 0;

    for iteration in 0..options.max_iterations {
        completed_iterations = iteration + 1;
        for column in 0..n {
            let step = options.finite_difference_step * parameters[column].abs().max(1.0);
            let mut plus = parameters.clone();
            let mut minus = parameters.clone();
            plus[column] = (parameters[column] + step).min(upper[column]);
            minus[column] = (parameters[column] - step).max(lower[column]);
            let plus_valid =
                plus[column] != parameters[column] && evaluate(&plus, &mut plus_residuals);
            let minus_valid =
                minus[column] != parameters[column] && evaluate(&minus, &mut minus_residuals);
            for row in 0..residual_count {
                jacobian[row * n + column] = match (plus_valid, minus_valid) {
                    (true, true) => {
                        (plus_residuals[row] - minus_residuals[row])
                            / (plus[column] - minus[column])
                    }
                    (true, false) => {
                        (plus_residuals[row] - residuals[row]) / (plus[column] - parameters[column])
                    }
                    (false, true) => {
                        (residuals[row] - minus_residuals[row])
                            / (parameters[column] - minus[column])
                    }
                    (false, false) => 0.0,
                };
            }
        }

        let mut normal = vec![0.0; n * n];
        let mut gradient = vec![0.0; n];
        for row in 0..residual_count {
            for column in 0..n {
                let derivative = jacobian[row * n + column];
                gradient[column] += derivative * residuals[row];
                for other in 0..=column {
                    normal[column * n + other] += derivative * jacobian[row * n + other];
                }
            }
        }
        for column in 0..n {
            for other in 0..column {
                normal[other * n + column] = normal[column * n + other];
            }
        }

        let mut accepted = false;
        let mut step_norm: f64 = 0.0;
        let mut previous_rss = rss;
        while damping <= 1e12 {
            let mut damped = normal.clone();
            for diagonal in 0..n {
                let scale = normal[diagonal * n + diagonal].abs().max(1e-12);
                damped[diagonal * n + diagonal] += damping * scale;
            }
            let rhs: Vec<f64> = gradient.iter().map(|value| -*value).collect();
            let Some(delta) = solve_linear_system(&damped, &rhs) else {
                damping *= 10.0;
                continue;
            };
            let mut trial = parameters.clone();
            step_norm = 0.0;
            for index in 0..n {
                trial[index] = (parameters[index] + delta[index]).clamp(lower[index], upper[index]);
                let scaled_delta =
                    (trial[index] - parameters[index]) / parameters[index].abs().max(1.0);
                step_norm = step_norm.max(scaled_delta.abs());
            }
            let mut trial_residuals = vec![0.0; residual_count];
            if !evaluate(&trial, &mut trial_residuals) {
                damping *= 10.0;
                continue;
            }
            let trial_rss = sum_squares(&trial_residuals);
            if trial_rss.is_finite() && trial_rss < rss {
                previous_rss = rss;
                parameters = trial;
                residuals = trial_residuals;
                rss = trial_rss;
                damping = (damping / 3.0).max(1e-12);
                accepted = true;
                break;
            }
            damping *= 10.0;
        }

        if accepted {
            let improvement = previous_rss - rss;
            if rss <= 1e-24
                || improvement <= options.relative_tolerance * previous_rss.max(1e-24)
                || step_norm <= options.step_tolerance
            {
                converged = true;
                break;
            }
        } else {
            break;
        }
    }

    Ok(LmResult {
        parameters,
        rss,
        iterations: completed_iterations,
        converged,
    })
}

fn sum_squares(values: &[f64]) -> f64 {
    values.iter().map(|value| value * value).sum()
}

/// Solve a dense square system using Gaussian elimination with partial pivoting.
pub(crate) fn solve_linear_system(matrix: &[f64], rhs: &[f64]) -> Option<Vec<f64>> {
    let n = rhs.len();
    if matrix.len() != n * n {
        return None;
    }
    let mut a = matrix.to_vec();
    let mut b = rhs.to_vec();
    for column in 0..n {
        let pivot = (column..n).max_by(|&left, &right| {
            a[left * n + column]
                .abs()
                .partial_cmp(&a[right * n + column].abs())
                .unwrap_or(std::cmp::Ordering::Equal)
        })?;
        if a[pivot * n + column].abs() < 1e-14 || !a[pivot * n + column].is_finite() {
            return None;
        }
        if pivot != column {
            for entry in 0..n {
                a.swap(column * n + entry, pivot * n + entry);
            }
            b.swap(column, pivot);
        }
        for row in column + 1..n {
            let factor = a[row * n + column] / a[column * n + column];
            if factor == 0.0 {
                continue;
            }
            for entry in column + 1..n {
                a[row * n + entry] -= factor * a[column * n + entry];
            }
            b[row] -= factor * b[column];
        }
    }
    let mut solution = vec![0.0; n];
    for row in (0..n).rev() {
        let mut value = b[row];
        for column in row + 1..n {
            value -= a[row * n + column] * solution[column];
        }
        solution[row] = value / a[row * n + row];
        if !solution[row].is_finite() {
            return None;
        }
    }
    Some(solution)
}

#[cfg(test)]
mod tests {
    use super::solve_linear_system;

    #[test]
    fn pivoting_handles_zero_leading_pivot() {
        let solution = solve_linear_system(&[0.0, 2.0, 1.0, 3.0], &[4.0, 7.0]).unwrap();
        assert!((solution[0] - 1.0).abs() < 1e-12);
        assert!((solution[1] - 2.0).abs() < 1e-12);
    }
}
