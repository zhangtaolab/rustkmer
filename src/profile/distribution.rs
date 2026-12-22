//! Stable distribution primitives; no external statistics crate is used.

use std::f64::consts::PI;

/// Natural logarithm of the gamma function for positive finite `x`, using the
/// Lanczos approximation (g=7, nine coefficients).
pub fn log_gamma(x: f64) -> f64 {
    const COEFFICIENTS: [f64; 9] = [
        0.999_999_999_999_809_9,
        676.520_368_121_885_1,
        -1_259.139_216_722_402_8,
        771.323_428_777_653_1,
        -176.615_029_162_140_6,
        12.507_343_278_686_905,
        -0.138_571_095_265_720_12,
        9.984_369_578_019_572e-6,
        1.505_632_735_149_311_6e-7,
    ];
    if x.is_nan() || x <= 0.0 {
        return f64::NAN;
    }
    if x == f64::INFINITY {
        return x;
    }
    if x < 0.5 {
        return PI.ln() - (PI * x).sin().ln() - log_gamma(1.0 - x);
    }
    let shifted = x - 1.0;
    let mut series = COEFFICIENTS[0];
    for (index, coefficient) in COEFFICIENTS.iter().enumerate().skip(1) {
        series += coefficient / (shifted + index as f64);
    }
    let t = shifted + 7.5;
    0.918_938_533_204_672_8 + (shifted + 0.5) * t.ln() - t + series.ln()
}

fn poisson_log_pmf(x: u64, mean: f64) -> f64 {
    let x_float = x as f64;
    let product = if x == 0 { 0.0 } else { x_float * mean.ln() };
    product - mean - log_gamma(x_float + 1.0)
}

/// Log PMF of `NB(x; mean, size=mean/bias)`, parameterized as in GenomeScope:
/// `prob=1/(1+bias)` and `q=bias/(1+bias)`. The Poisson limit is used as bias
/// approaches zero and when the size is too large for a useful gamma difference.
pub fn negative_binomial_log_pmf(x: u64, mean: f64, bias: f64) -> f64 {
    if !mean.is_finite() || mean <= 0.0 || !bias.is_finite() || bias < 0.0 {
        return f64::NAN;
    }
    if bias <= 1e-8 {
        return poisson_log_pmf(x, mean);
    }
    let size = mean / bias;
    if size == 0.0 {
        return if x == 0 { 0.0 } else { f64::NEG_INFINITY };
    }
    if !size.is_finite() || size > 1e100 {
        return poisson_log_pmf(x, mean);
    }
    let x_float = x as f64;
    let log_prob = -bias.ln_1p();
    let log_q = bias.ln() - bias.ln_1p();
    let q_term = if x == 0 { 0.0 } else { x_float * log_q };
    log_gamma(x_float + size) - log_gamma(size) - log_gamma(x_float + 1.0)
        + size * log_prob
        + q_term
}

/// Negative-binomial PMF. Values below the floating-point range underflow to
/// zero rather than producing NaN.
pub fn negative_binomial_pmf(x: u64, mean: f64, bias: f64) -> f64 {
    let log_value = negative_binomial_log_pmf(x, mean, bias);
    if log_value < -745.0 {
        0.0
    } else {
        log_value.exp()
    }
}
