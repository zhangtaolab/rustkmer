use rustkmer::profile::{
    analyze_fit, analyze_histogram, parameter_standard_errors, AnalysisOptions, FitResult,
    Histogram, HistogramBin, Model, ModelParameters, ModelSpec, TopologySelection,
};

fn close(actual: f64, expected: f64, tolerance: f64, label: &str) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{label}: actual={actual:.17e}, expected={expected:.17e}, tolerance={tolerance:.3e}"
    );
}

fn manual_fit(spec: ModelSpec, parameters: ModelParameters) -> FitResult {
    let model = Model::new(spec).unwrap();
    FitResult {
        model: spec,
        named_parameters: model.named_parameters(&parameters),
        parameters,
        rss: 0.0,
        iterations: 1,
        converged: true,
        starts_attempted: 1,
        peak_index: 1,
    }
}

fn toy_histogram() -> Histogram {
    Histogram::from_bins(vec![
        HistogramBin {
            coverage: 1,
            frequency: 10,
        },
        HistogramBin {
            coverage: 2,
            frequency: 20,
        },
        HistogramBin {
            coverage: 3,
            frequency: 30,
        },
        HistogramBin {
            coverage: 4,
            frequency: 5,
        },
    ])
    .unwrap()
}

fn toy_fit(length: f64) -> FitResult {
    manual_fit(
        ModelSpec {
            ploidy: 1,
            kmer_length: 21,
            topology: 0,
        },
        ModelParameters {
            lambda: 1.0,
            bias: 1e-8,
            length,
            repetitiveness: 0.0,
            heterozygosity: Vec::new(),
        },
    )
}

#[test]
fn profile_analysis_hand_calculated_estimates_and_scores_use_original_histogram() {
    let original = toy_histogram();
    let fitting = Histogram::from_bins(original.bins()[..3].to_vec()).unwrap();
    let fit = toy_fit(1.0);
    let analysis = analyze_fit(&original, &fitting, &fit, 1.0).unwrap();
    let q = (-1.0_f64).exp();

    // Poisson(1) predictions are q/x!, and x_err=1 leaves the first row as
    // the error region. The x=4 row is absent from fitting but present here.
    let expected_error = 10.0 - q;
    let expected_n = 160.0;
    let expected_unique = q * (1.0 + 1.0 + 0.5 + 1.0 / 6.0);
    close(
        analysis.estimates.total_kmer_observations,
        expected_n,
        1e-12,
        "N",
    );
    close(analysis.estimates.error_kmers, expected_error, 1e-12, "E");
    close(analysis.estimates.unique_kmers, expected_unique, 1e-12, "U");
    close(
        analysis.estimates.haploid_length.estimate,
        expected_n - expected_error,
        1e-10,
        "haploid length",
    );
    close(
        analysis.estimates.repeat_length.estimate,
        expected_n - expected_error - expected_unique,
        1e-10,
        "repeat length",
    );
    close(
        analysis.estimates.read_error_rate,
        -((1.0 - expected_error / expected_n).ln() / 21.0).exp_m1(),
        1e-15,
        "read error rate",
    );
    assert_eq!(analysis.error_cutoff.first_zero, 1);
    assert!(analysis.error_cutoff.uses_point_estimate);
    assert!(analysis.estimates.lambda.interval.is_none());

    let residuals = [10.0 - q, 40.0 - q, 90.0 - q / 2.0, 20.0 - q / 6.0];
    let expected_all_rss = residuals.iter().map(|value| value * value).sum::<f64>();
    let all = analysis.scores.all.unwrap();
    close(all.rss, expected_all_rss, 1e-10, "all RSS");
    close(
        all.l1_fit,
        1.0 - residuals.iter().sum::<f64>() / 160.0,
        1e-14,
        "all L1",
    );
    let full = analysis.scores.full.unwrap();
    close(
        full.rss,
        residuals[..3].iter().map(|value| value * value).sum(),
        1e-10,
        "full RSS",
    );
    let unique = analysis.scores.unique.unwrap();
    close(
        unique.rss,
        residuals[..2].iter().map(|value| value * value).sum(),
        1e-10,
        "unique RSS",
    );
    assert!(expected_all_rss > full.rss);
}

#[test]
fn profile_analysis_unique_repeat_closure_and_underflow_remain_explicit() {
    let histogram = toy_histogram();
    let fitting = Histogram::from_bins(histogram.bins()[..3].to_vec()).unwrap();
    let ordinary = analyze_fit(&histogram, &fitting, &toy_fit(1.0), 1.0).unwrap();
    close(
        ordinary.estimates.unique_length.estimate + ordinary.estimates.repeat_length.estimate,
        ordinary.estimates.haploid_length.estimate,
        1e-10,
        "unique plus repeat",
    );
    close(ordinary.estimates.closure_residual, 0.0, 1e-10, "closure");

    let underflow = analyze_fit(&histogram, &fitting, &toy_fit(1.0e9), 1.0).unwrap();
    assert_eq!(underflow.estimates.repeat_kmers, 0.0);
    assert!(underflow.estimates.closure_residual < 0.0);
    close(
        underflow.estimates.unique_length.estimate,
        underflow.estimates.haploid_length.estimate,
        1e-12,
        "zero-repeat unique length",
    );
}

#[test]
fn profile_analysis_singular_jacobian_returns_no_standard_errors_and_warns() {
    let histogram = Histogram::from_bins(
        (1000..=1005)
            .map(|coverage| HistogramBin {
                coverage,
                frequency: 1,
            })
            .collect(),
    )
    .unwrap();
    let fit = manual_fit(
        ModelSpec {
            ploidy: 1,
            kmer_length: 21,
            topology: 0,
        },
        ModelParameters {
            lambda: 1.0,
            bias: 0.5,
            length: 1.0,
            repetitiveness: 0.0,
            heterozygosity: Vec::new(),
        },
    );
    let uncertainty = parameter_standard_errors(&histogram, &fit, 1.0).unwrap();
    assert_eq!(uncertainty.values, vec![None; 4]);
    assert!(uncertainty
        .warnings
        .iter()
        .any(|warning| warning.contains("rank-deficient") || warning.contains("singular")));
}

fn synthetic_histogram(spec: ModelSpec, parameters: &ModelParameters, maximum: u64) -> Histogram {
    let model = Model::new(spec).unwrap();
    Histogram::from_bins(
        (1..=maximum)
            .map(|coverage| HistogramBin {
                coverage,
                frequency: model
                    .predict_frequency(coverage, parameters)
                    .unwrap()
                    .round() as u64,
            })
            .collect(),
    )
    .unwrap()
}

fn synthetic_case() -> (Histogram, ModelSpec, ModelParameters) {
    let spec = ModelSpec {
        ploidy: 2,
        kmer_length: 21,
        topology: 0,
    };
    let truth = ModelParameters {
        lambda: 29.0,
        bias: 0.62,
        length: 4.0e6,
        repetitiveness: 0.14,
        heterozygosity: vec![0.01],
    };
    (synthetic_histogram(spec, &truth, 160), spec, truth)
}

#[test]
fn profile_analysis_high_level_recovers_synthetic_parameters() {
    let (histogram, spec, truth) = synthetic_case();
    let result = analyze_histogram(
        &histogram,
        &AnalysisOptions {
            ploidy: spec.ploidy,
            kmer_length: spec.kmer_length,
            initial_lambda: Some(31.0),
            num_rounds: 1,
            ..AnalysisOptions::default()
        },
    )
    .unwrap();
    assert!(!result.candidates.is_empty(), "multi-start pool non-empty");
    assert!(result.candidates.iter().all(|c| c.start_lambda > 0.0));
    assert!(result.selected.fit.converged);
    assert!(!result.reliability.grade.as_str().is_empty());
    close(
        result.selected.fit.parameters.lambda,
        truth.lambda,
        0.03,
        "lambda",
    );
    close(
        result.selected.fit.parameters.bias,
        truth.bias,
        0.03,
        "bias",
    );
    close(
        result.selected.fit.parameters.repetitiveness,
        truth.repetitiveness,
        0.003,
        "repetitiveness",
    );
    close(
        result.selected.fit.parameters.heterozygosity[0],
        truth.heterozygosity[0],
        0.003,
        "heterozygosity",
    );
    assert!(result.selected.analysis.scores.all.is_some());
}

#[test]
fn profile_analysis_round_peak_and_explicit_topology_metadata_is_complete_and_ordered() {
    let (histogram, spec, _) = synthetic_case();
    let result = analyze_histogram(
        &histogram,
        &AnalysisOptions {
            ploidy: spec.ploidy,
            kmer_length: spec.kmer_length,
            topology: TopologySelection::AllExplicit,
            num_rounds: 2,
            start_shift: 2,
            ..AnalysisOptions::default()
        },
    )
    .unwrap();
    let metadata: Vec<(usize, usize, usize)> = result
        .candidates
        .iter()
        .map(|candidate| (candidate.round, candidate.peak_index, candidate.topology))
        .collect();
    assert!(!metadata.is_empty());
    // Canonical task order: (round, topology, start_lambda_bits) with sequential peak_index 1..=N per round.
    for pair in metadata.windows(2) {
        assert!(pair[0].0 < pair[1].0 || (pair[0].0 == pair[1].0 && pair[0].1 < pair[1].1));
    }
    assert!(result
        .candidates
        .iter()
        .all(|candidate| candidate.fit.starts_attempted == 6));
    for r in [0usize, 1] {
        let rows: Vec<usize> = result
            .candidates
            .iter()
            .filter(|c| c.round == r)
            .map(|c| c.start_row)
            .collect();
        assert!(!rows.is_empty());
        assert!(
            rows.windows(2).all(|w| w[0] == w[1]),
            "same round shares start_row"
        );
    }
    let r0_first = result.candidates.iter().find(|c| c.round == 0).unwrap();
    let r1_first = result.candidates.iter().find(|c| c.round == 1).unwrap();
    assert_eq!(r1_first.start_row, r0_first.start_row + 2);
}

#[test]
fn profile_analysis_arabidopsis_has_positive_ses_and_documented_estimates() {
    let histogram = Histogram::parse(include_str!("fixtures/profile/ara_F1_21.hist")).unwrap();
    let result = analyze_histogram(
        &histogram,
        &AnalysisOptions {
            ploidy: 2,
            kmer_length: 21,
            topology: TopologySelection::Full,
            initial_lambda: Some(22.0),
            num_rounds: 4,
            ..AnalysisOptions::default()
        },
    )
    .unwrap();
    let selected = &result.selected;
    assert_eq!(selected.topology, 0);
    assert!(selected.fit.converged);
    assert_eq!(selected.analysis.standard_errors.len(), 5);
    for (index, se) in selected.analysis.standard_errors.iter().enumerate() {
        assert!(
            se.is_some_and(|value| value.is_finite() && value > 0.0),
            "SE[{index}]={se:?}; warnings={:?}",
            selected.analysis.warnings
        );
    }
    let estimates = &selected.analysis.estimates;
    assert!(
        (145.0e6..=160.0e6).contains(&estimates.haploid_length.estimate),
        "haploid={}",
        estimates.haploid_length.estimate
    );
    assert!(
        (95.0e6..=115.0e6).contains(&estimates.unique_length.estimate),
        "unique={}",
        estimates.unique_length.estimate
    );
    assert!(
        (40.0e6..=55.0e6).contains(&estimates.repeat_length.estimate),
        "repeat={}",
        estimates.repeat_length.estimate
    );
    assert!(
        (0.0030..=0.0037).contains(&estimates.read_error_rate),
        "error={}",
        estimates.read_error_rate
    );
}
