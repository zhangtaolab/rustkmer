use rustkmer::smudgeplot::{
    analyze_smudges, build_fishnet, fishnet_centrality, infer_lambda, local_aggregation,
    reannotate_local, DescriptiveSummary, LambdaGridConfig, LocalAggregation,
    LocalAggregationConfig, SmuRow, SmuTable, Structure,
};
use std::collections::BTreeSet;

fn row(cov_b: u32, cov_a: u32, freq: u64) -> SmuRow {
    SmuRow { cov_b, cov_a, freq }
}

fn aggregate(rows: Vec<SmuRow>) -> LocalAggregation {
    local_aggregation(
        &SmuTable::from_rows(rows).unwrap(),
        &LocalAggregationConfig {
            distance: 2,
            noise_filter: 0,
            mask_errors: false,
        },
    )
    .unwrap()
}

fn structure(a: u32, b: u32) -> Structure {
    Structure::new(a, b).unwrap()
}

#[test]
fn smudgeplot_fishnet_uses_strict_open_intervals_and_copy_limits() {
    let aggregated = aggregate(vec![
        row(14, 14, 100),
        row(15, 15, 100),
        row(10, 20, 100),
        row(10, 15, 100),
        row(10, 25, 100),
        row(20, 20, 100),
        row(90, 90, 100),
        row(80, 90, 100),
    ]);
    let fishnet = build_fishnet(&aggregated, 10.0).unwrap();
    let labels: BTreeSet<_> = fishnet
        .containers
        .iter()
        .map(|container| container.structure.label())
        .collect();
    assert_eq!(
        labels,
        BTreeSet::from(["AB".to_string(), "AAB".to_string(), "AABB".to_string()])
    );
    assert!(fishnet
        .containers
        .iter()
        .all(|container| container.structure.b <= 8 && container.structure.copy_number() <= 16));
    assert_eq!(fishnet.unassigned.len(), 5);
    assert_eq!(fishnet.genomic_total, 800);
}

#[test]
fn smudgeplot_fishnet_mode_tie_uses_first_cov_sorted_row() {
    let fishnet =
        build_fishnet(&aggregate(vec![row(11, 11, 1000), row(10, 10, 1000)]), 10.0).unwrap();
    assert_eq!(fishnet.containers.len(), 1);
    assert_eq!(fishnet.containers[0].mode_center.cov_a, 10);
    assert_eq!(fishnet.containers[0].mode_center.cov_b, 10);
    assert_eq!(fishnet.containers[0].size, 2000);
    assert_eq!(fishnet.containers[0].relative_size, 1.0);
}

#[test]
fn smudgeplot_fishnet_excludes_errors_but_includes_noise() {
    let aggregated = local_aggregation(
        &SmuTable::from_rows(vec![row(1, 20, 2000), row(10, 10, 500)]).unwrap(),
        &LocalAggregationConfig {
            distance: 2,
            noise_filter: 1000,
            mask_errors: true,
        },
    )
    .unwrap();
    let fishnet = build_fishnet(&aggregated, 10.0).unwrap();
    assert_eq!(fishnet.containers.len(), 1);
    assert_eq!(fishnet.containers[0].rows, vec![row(10, 10, 500)]);
    assert_eq!(fishnet.containers[0].relative_size, 1.0);
}

#[test]
fn smudgeplot_fishnet_empty_has_unit_centrality() {
    let fishnet = build_fishnet(&aggregate(Vec::new()), 20.0).unwrap();
    assert!(fishnet.containers.is_empty());
    assert_eq!(fishnet_centrality(&fishnet).unwrap(), 1.0);
}

fn lambda_twenty_aggregation() -> LocalAggregation {
    aggregate(vec![
        row(20, 20, 5000),
        row(19, 20, 1500),
        row(20, 21, 1500),
        row(20, 40, 4000),
        row(19, 40, 1200),
        row(20, 41, 1200),
        row(20, 60, 3000),
        row(20, 59, 1200),
        row(21, 60, 1200),
        row(40, 40, 2000),
        row(39, 40, 1200),
        row(40, 41, 1200),
    ])
}

#[test]
fn smudgeplot_lambda_recovers_twenty_and_expected_fishnet_fractions() {
    let aggregated = lambda_twenty_aggregation();
    let inference = infer_lambda(&aggregated, &LambdaGridConfig::default()).unwrap();
    assert!(
        (inference.lambda - 20.0).abs() <= 0.02,
        "lambda={}",
        inference.lambda
    );
    assert_eq!(inference.stages.len(), 3);
    assert_eq!(inference.stages[0].start, 6.05);
    assert_eq!(inference.stages[0].stop, 100.05);
    assert_eq!(inference.stages[0].step, 2.0);
    assert_eq!(inference.stages[1].step, 0.2);
    assert_eq!(inference.stages[2].step, 0.01);

    let fishnet = build_fishnet(&aggregated, inference.lambda).unwrap();
    let labels: BTreeSet<_> = fishnet
        .containers
        .iter()
        .map(|container| container.structure.label())
        .collect();
    assert_eq!(
        labels,
        BTreeSet::from([
            "AB".to_string(),
            "AAB".to_string(),
            "AAAB".to_string(),
            "AABB".to_string(),
        ])
    );
    for container in &fishnet.containers {
        let expected = container.size as f64 / aggregated.stats.genomic as f64;
        assert!((container.relative_size - expected).abs() < 1e-12);
    }
}

#[test]
fn smudgeplot_lambda_fine_grid_appends_and_evaluates_half_best() {
    let inference =
        infer_lambda(&lambda_twenty_aggregation(), &LambdaGridConfig::default()).unwrap();
    let fine = &inference.stages[2];
    let half = fine.half_lambda_check.expect("half-lambda check");
    let grid_best = fine.points[..fine.points.len() - 1]
        .iter()
        .copied()
        .reduce(|best, point| {
            if point.centrality < best.centrality {
                point
            } else {
                best
            }
        })
        .unwrap();
    assert_eq!(fine.points.last().copied(), Some(half));
    assert!((half.lambda - grid_best.lambda / 2.0).abs() < 1e-12);
    let best = fine
        .points
        .iter()
        .copied()
        .reduce(|best, point| {
            if point.centrality < best.centrality {
                point
            } else {
                best
            }
        })
        .unwrap();
    assert_eq!(best.lambda, fine.best_lambda);
    assert_eq!(
        inference.evaluated_points().count(),
        inference
            .stages
            .iter()
            .map(|stage| stage.points.len())
            .sum::<usize>()
    );
}

#[test]
fn smudgeplot_reannotation_rounds_ties_even_and_merges_equal_structures() {
    let aggregated = aggregate(vec![
        row(50, 50, 2000),
        row(70, 70, 2000),
        row(20, 20, 1500),
        row(22, 22, 1500),
    ]);
    let reannotated = reannotate_local(&aggregated, 20.0).unwrap();
    let by_coordinate: std::collections::BTreeMap<_, _> = reannotated
        .rows
        .iter()
        .map(|row| ((row.row.cov_b, row.row.cov_a), row.structure.unwrap()))
        .collect();
    assert_eq!(by_coordinate[&(50, 50)], structure(2, 2), "2.5 rounds to 2");
    assert_eq!(by_coordinate[&(20, 20)], structure(1, 1));
    assert_eq!(by_coordinate[&(22, 22)], structure(1, 1));
    assert_eq!(by_coordinate[&(70, 70)], structure(4, 4), "3.5 rounds to 4");
    let ab = reannotated
        .containers
        .iter()
        .find(|container| container.structure == structure(1, 1))
        .unwrap();
    assert_eq!(ab.rows.len(), 2);
    assert_eq!(ab.size, 3000);
    assert_eq!(structure(4, 4).short_label(), "4A4B");
    assert_eq!(structure(5, 2).short_label(), "5A2B");
    assert_eq!(structure(3, 1).short_label(), "AAAB");
}

#[test]
fn smudgeplot_reannotation_skips_invalid_labels_with_warnings() {
    let aggregated = aggregate(vec![row(1, 20, 2000), row(180, 180, 2000)]);
    let reannotated = reannotate_local(&aggregated, 20.0).unwrap();
    assert!(reannotated.containers.is_empty());
    assert_eq!(reannotated.warnings.len(), 2);
    assert!(reannotated
        .warnings
        .iter()
        .all(|warning| warning.contains("skipped")));
    assert!(reannotated.rows.iter().all(|row| row.structure.is_none()));
}

#[test]
fn smudgeplot_summary_dominant_copy_number_sums_structures() {
    let aggregated = aggregate(vec![
        row(20, 20, 2500),
        row(20, 60, 2000),
        row(40, 40, 2000),
    ]);
    let fishnet = build_fishnet(&aggregated, 20.0).unwrap();
    let summary = DescriptiveSummary::from_fishnet(&fishnet).unwrap();
    assert_eq!(summary.dominant_copy_number, Some(4));
    assert_eq!(summary.copy_numbers.len(), 2);
    assert_eq!(summary.copy_numbers[0].copy_number, 2);
    assert_eq!(summary.copy_numbers[0].size, 2500);
    assert_eq!(summary.copy_numbers[1].copy_number, 4);
    assert_eq!(summary.copy_numbers[1].size, 4000);
    assert!((summary.dominant_fraction - 4000.0 / 6500.0).abs() < 1e-12);
    assert_eq!(summary.top_smudges[0].structure, structure(1, 1));
    assert!(summary
        .warnings
        .iter()
        .any(|warning| warning.contains("AB")));
    assert!(summary
        .warnings
        .iter()
        .any(|warning| warning.contains("AAAB")));
    assert!(summary
        .warnings
        .iter()
        .any(|warning| warning.contains("Repeats")));
    assert!(summary
        .warnings
        .iter()
        .any(|warning| warning.contains("not a proven")));
}

#[test]
fn smudgeplot_analysis_user_lambda_bypasses_centrality() {
    let analysis = analyze_smudges(
        &lambda_twenty_aggregation(),
        &LambdaGridConfig::default(),
        Some(20.0),
    )
    .unwrap();
    assert_eq!(analysis.lambda, 20.0);
    assert!(analysis.inference.is_none());
    assert!(!analysis.fishnet.containers.is_empty());
    assert!(!analysis.descriptive_summary.warnings.is_empty());
}

#[test]
fn smudgeplot_analysis_high_error_retains_lambda_but_skips_reannotation() {
    let aggregated = local_aggregation(
        &SmuTable::from_rows(vec![row(1, 1, 7000), row(20, 20, 3000)]).unwrap(),
        &LocalAggregationConfig::default(),
    )
    .unwrap();
    assert_eq!(aggregated.stats.error_fraction, 0.7);
    let analysis = analyze_smudges(&aggregated, &LambdaGridConfig::default(), None).unwrap();
    assert!(analysis.inference.is_some());
    assert!((analysis.lambda - 20.0).abs() <= 0.02);
    assert!(analysis.local_reannotation.containers.is_empty());
    assert!(analysis
        .local_reannotation
        .warnings
        .iter()
        .any(|warning| warning.contains(">= 0.7")));
    assert!(analysis
        .local_reannotation
        .rows
        .iter()
        .all(|row| row.structure.is_none()));
}

#[test]
fn smudgeplot_lambda_rejects_invalid_bounds_and_user_values() {
    let aggregated = aggregate(Vec::new());
    for config in [
        LambdaGridConfig {
            min_cov: 0.0,
            max_cov: 100.0,
        },
        LambdaGridConfig {
            min_cov: f64::NAN,
            max_cov: 100.0,
        },
        LambdaGridConfig {
            min_cov: 6.0,
            max_cov: f64::INFINITY,
        },
        LambdaGridConfig {
            min_cov: 10.0,
            max_cov: 6.0,
        },
    ] {
        assert!(infer_lambda(&aggregated, &config).is_err());
    }
    assert!(analyze_smudges(&aggregated, &Default::default(), Some(0.0)).is_err());
}
