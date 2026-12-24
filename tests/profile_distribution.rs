use rustkmer::profile::{log_gamma, negative_binomial_log_pmf, negative_binomial_pmf};

fn close(actual: f64, expected: f64, tolerance: f64) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "actual={actual:.16e}, expected={expected:.16e}"
    );
}

#[test]
fn profile_log_gamma_known_values() {
    close(log_gamma(1.0), 0.0, 2e-14);
    close(log_gamma(5.0), 24.0_f64.ln(), 2e-14);
    close(log_gamma(0.5), std::f64::consts::PI.sqrt().ln(), 2e-14);
    close(log_gamma(100.0), 99.0_f64.ln() + log_gamma(99.0), 2e-12);
}

#[test]
fn profile_negative_binomial_normalizes() {
    for (mean, bias) in [(3.7, 0.4), (12.0, 1.3), (0.2, 2.0)] {
        let sum: f64 = (0..20_000)
            .map(|x| negative_binomial_pmf(x, mean, bias))
            .sum();
        close(sum, 1.0, 2e-12);
    }
}

#[test]
fn profile_negative_binomial_small_x_hand_calculations() {
    // mean=2, bias=1 => size=2, prob=q=1/2.
    close(negative_binomial_pmf(0, 2.0, 1.0), 0.25, 2e-14);
    close(negative_binomial_pmf(1, 2.0, 1.0), 0.25, 2e-14);
    close(negative_binomial_pmf(2, 2.0, 1.0), 0.1875, 2e-14);
}

#[test]
fn profile_negative_binomial_poisson_limit() {
    for x in 0..15 {
        close(
            negative_binomial_pmf(x, 4.2, 1e-12),
            (-4.2_f64).exp() * 4.2_f64.powi(x as i32) / (1..=x).fold(1.0, |a, b| a * b as f64),
            2e-12,
        );
    }
}

#[test]
fn profile_negative_binomial_extreme_finite_parameters_do_not_nan() {
    let cases = [
        (0, 1e300, 1e300),
        (1, 1e300, 1e300),
        (0, 1e-300, 1e300),
        (1, 1e-300, 1e300),
        (u64::MAX, 1e300, 1e-300),
        (0, 5.0, f64::MAX),
        (1, 5.0, f64::MAX),
        (0, 1e-200, 1e-200),
    ];
    for (x, mean, bias) in cases {
        let log_value = negative_binomial_log_pmf(x, mean, bias);
        let value = negative_binomial_pmf(x, mean, bias);
        assert!(!log_value.is_nan(), "x={x}, mean={mean}, bias={bias}");
        assert!(value.is_finite() && value >= 0.0, "x={x}, value={value}");
    }
}
