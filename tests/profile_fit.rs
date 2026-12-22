use rustkmer::profile::{
    fit_histogram, levenberg_marquardt, FitOptions, Histogram, HistogramBin, LmOptions, Model,
    ModelParameters, ModelSpec,
};

fn close(actual: f64, expected: f64, tolerance: f64, label: &str) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{label}: actual={actual:.12e}, expected={expected:.12e}, tolerance={tolerance:.2e}"
    );
}

#[test]
fn profile_lm_recovers_simple_nonlinear_parameters() {
    let true_parameters = [2.3, -0.7];
    let observations: Vec<(f64, f64)> = (0..12)
        .map(|index| {
            let x = index as f64 * 0.25;
            let y = true_parameters[0] * (true_parameters[1] * x).exp();
            (x, y)
        })
        .collect();
    let fit = levenberg_marquardt(
        &[1.0, 0.1],
        &[0.1, -2.0],
        &[5.0, 2.0],
        observations.len(),
        LmOptions::default(),
        |parameters, residuals| {
            for (residual, (x, observed)) in residuals.iter_mut().zip(&observations) {
                *residual = observed - parameters[0] * (parameters[1] * x).exp();
            }
            true
        },
    )
    .unwrap();
    assert!(fit.converged);
    close(fit.parameters[0], true_parameters[0], 1e-7, "amplitude");
    close(fit.parameters[1], true_parameters[1], 1e-7, "exponent");
    assert!(fit.rss < 1e-18);
    assert!(fit.iterations <= 200);
}

#[test]
fn profile_lm_respects_bounds() {
    let fit = levenberg_marquardt(
        &[1.0],
        &[0.0],
        &[2.0],
        1,
        LmOptions::default(),
        |parameters, residuals| {
            residuals[0] = 10.0 - parameters[0];
            true
        },
    )
    .unwrap();
    close(fit.parameters[0], 2.0, 1e-12, "bounded parameter");
    close(fit.rss, 64.0, 1e-10, "bounded RSS");
}

fn synthetic_histogram(spec: ModelSpec, parameters: &ModelParameters, maximum: u64) -> Histogram {
    let model = Model::new(spec).unwrap();
    let bins = (1..=maximum)
        .map(|coverage| HistogramBin {
            coverage,
            frequency: model
                .predict_frequency(coverage, parameters)
                .unwrap()
                .round() as u64,
        })
        .collect();
    Histogram::from_bins(bins).unwrap()
}

fn assert_recovery(spec: ModelSpec, truth: ModelParameters, maximum: u64) {
    let histogram = synthetic_histogram(spec, &truth, maximum);
    let options = FitOptions {
        model: spec,
        initial_lambda: Some(truth.lambda * 1.13),
        initial_bias: truth.bias * 1.4 + 0.05,
        initial_repetitiveness: (truth.repetitiveness - 0.05).max(0.01),
        transform_exp: 1.0,
    };
    let fit = fit_histogram(&histogram, &options).unwrap();
    close(fit.parameters.lambda, truth.lambda, 0.03, "lambda");
    close(fit.parameters.bias, truth.bias, 0.03, "bias");
    close(
        fit.parameters.repetitiveness,
        truth.repetitiveness,
        0.003,
        "repetitiveness",
    );
    close(
        fit.parameters.length / truth.length,
        1.0,
        0.003,
        "relative length",
    );
    assert_eq!(
        fit.parameters.heterozygosity.len(),
        truth.heterozygosity.len()
    );
    for (index, (&actual, &expected)) in fit
        .parameters
        .heterozygosity
        .iter()
        .zip(&truth.heterozygosity)
        .enumerate()
    {
        close(actual, expected, 0.003, &format!("rate {index}"));
    }
    assert!(
        !fit.named_parameters.is_empty(),
        "named parameters must not be empty"
    );
}

#[test]
fn profile_noiseless_synthetic_recovery_p1_through_p4() {
    let cases = [
        (
            ModelSpec {
                ploidy: 1,
                kmer_length: 21,
                topology: 0,
            },
            ModelParameters {
                lambda: 31.0,
                bias: 0.55,
                length: 3.0e7,
                repetitiveness: 0.16,
                heterozygosity: vec![],
            },
            120,
        ),
        (
            ModelSpec {
                ploidy: 2,
                kmer_length: 21,
                topology: 0,
            },
            ModelParameters {
                lambda: 29.0,
                bias: 0.62,
                length: 4.0e7,
                repetitiveness: 0.14,
                heterozygosity: vec![0.01],
            },
            190,
        ),
        (
            ModelSpec {
                ploidy: 3,
                kmer_length: 21,
                topology: 0,
            },
            ModelParameters {
                lambda: 27.0,
                bias: 0.68,
                length: 5.0e7,
                repetitiveness: 0.11,
                heterozygosity: vec![0.10, 0.06],
            },
            250,
        ),
        (
            ModelSpec {
                ploidy: 4,
                kmer_length: 21,
                topology: 0,
            },
            ModelParameters {
                lambda: 26.0,
                bias: 0.72,
                length: 6.0e7,
                repetitiveness: 0.10,
                heterozygosity: vec![0.08, 0.04, 0.07, 0.03],
            },
            340,
        ),
    ];
    for (spec, truth, maximum) in cases {
        assert_recovery(spec, truth, maximum);
    }
}

#[test]
fn profile_noiseless_synthetic_recovery_explicit_p4_chain() {
    assert_recovery(
        ModelSpec {
            ploidy: 4,
            kmer_length: 21,
            topology: 2,
        },
        ModelParameters {
            lambda: 28.0,
            bias: 0.58,
            length: 5.0e7,
            repetitiveness: 0.18,
            heterozygosity: vec![0.08, 0.06, 0.03],
        },
        350,
    );
}

#[test]
fn profile_fitting_is_deterministic() {
    let spec = ModelSpec {
        ploidy: 2,
        kmer_length: 21,
        topology: 0,
    };
    let truth = ModelParameters {
        lambda: 24.0,
        bias: 0.7,
        length: 2.0e6,
        repetitiveness: 0.2,
        heterozygosity: vec![0.1],
    };
    let histogram = synthetic_histogram(spec, &truth, 160);
    let options = FitOptions {
        model: spec,
        initial_lambda: Some(27.0),
        ..FitOptions::default()
    };
    let first = fit_histogram(&histogram, &options).unwrap();
    let second = fit_histogram(&histogram, &options).unwrap();
    assert_eq!(first.parameters, second.parameters);
    assert_eq!(first.rss, second.rss);
    assert_eq!(first.starts_attempted, 6);
}
