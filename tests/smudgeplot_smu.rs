use rustkmer::smudgeplot::{
    local_aggregation, LocalAggregationConfig, SmuRow, SmuTable, ERROR_PEAK,
};

fn row(cov_b: u32, cov_a: u32, freq: u64) -> SmuRow {
    SmuRow { cov_b, cov_a, freq }
}

fn table(rows: Vec<SmuRow>) -> SmuTable {
    SmuTable::from_rows(rows).unwrap()
}

fn config(distance: u32, noise_filter: u64, mask_errors: bool) -> LocalAggregationConfig {
    LocalAggregationConfig {
        distance,
        noise_filter,
        mask_errors,
    }
}

#[test]
fn smudgeplot_smu_parse_merge_sort_and_write_round_trip() {
    let parsed = SmuTable::parse_str("20 40 1000\n10 10 2000\n20 40 500\n").unwrap();
    assert_eq!(parsed.rows(), &[row(10, 10, 2000), row(20, 40, 1500)]);
    let mut output = Vec::new();
    parsed.write_to(&mut output).unwrap();
    let text = String::from_utf8(output).unwrap();
    assert_eq!(text, "10\t10\t2000\n20\t40\t1500\n");
    let reread = SmuTable::parse_str(&text).unwrap();
    assert_eq!(reread, parsed);
}

#[test]
fn smudgeplot_smu_rejects_malformed_unsigned_and_overflow_rows() {
    for input in [
        "-1 20 3",
        "+1 20 3",
        "1 20",
        "1 20 3 4",
        "1 20 0",
        "0 20 3",
        "20 10 3",
        "\n",
        "1 20 18446744073709551616",
        "4294967295 4294967295 1",
        "1 4294967296 1",
        "covB covA freq",
    ] {
        assert!(SmuTable::parse_str(input).is_err(), "accepted {input:?}");
    }
    assert!(SmuRow::new(1, 1, 0).is_err());
    assert!(SmuRow::new(2, 1, 1).is_err());
}

#[test]
fn smudgeplot_local_aggregation_marks_error_noise_new_and_inherited_peaks() {
    let table = table(vec![
        row(5, 50, 3000),
        row(7, 50, 2500),
        row(10, 20, 2000),
        row(30, 60, 1800),
        row(11, 21, 1500),
        row(12, 22, 999),
    ]);
    let aggregated = local_aggregation(&table, &config(2, 1000, true)).unwrap();
    let labels: std::collections::BTreeMap<_, _> = aggregated
        .rows
        .iter()
        .map(|annotated| ((annotated.row.cov_b, annotated.row.cov_a), annotated.peak))
        .collect();
    assert_eq!(labels[&(5, 50)], ERROR_PEAK);
    assert_eq!(labels[&(7, 50)], ERROR_PEAK, "inherits the error label");
    assert_eq!(labels[&(10, 20)], 1);
    assert_eq!(labels[&(11, 21)], 1);
    assert_eq!(labels[&(30, 60)], 2);
    assert_eq!(labels[&(12, 22)], 0);
    assert_eq!(aggregated.min_cov_b, Some(5));
    assert_eq!(aggregated.stats.total, 11799);
    assert_eq!(aggregated.stats.error, 5500);
    assert_eq!(aggregated.stats.in_smudges, 5300);
    assert_eq!(aggregated.stats.genomic, 6299);
    assert!((aggregated.stats.error_fraction - 5500.0 / 11799.0).abs() < 1e-12);
    let sorted: Vec<_> = aggregated
        .rows
        .iter()
        .map(|annotated| (annotated.row.cov_a, annotated.row.cov_b))
        .collect();
    let mut expected = sorted.clone();
    expected.sort();
    assert_eq!(sorted, expected);
}

#[test]
fn smudgeplot_local_aggregation_uses_manhattan_not_euclidean_or_chebyshev() {
    // Chebyshev distance is 2 and Euclidean is sqrt(5), but Manhattan is 3.
    let chebyshev = local_aggregation(
        &table(vec![row(10, 20, 2000), row(11, 22, 1500)]),
        &config(2, 0, false),
    )
    .unwrap();
    assert_ne!(chebyshev.rows[0].peak, chebyshev.rows[1].peak);

    // Chebyshev distance is 2 and Euclidean is sqrt(8) < 3, Manhattan is 4.
    let euclidean = local_aggregation(
        &table(vec![row(10, 20, 2000), row(12, 22, 1500)]),
        &config(3, 0, false),
    )
    .unwrap();
    assert_ne!(euclidean.rows[0].peak, euclidean.rows[1].peak);
}

#[test]
fn smudgeplot_local_aggregation_selects_highest_frequency_neighbor() {
    let table = table(vec![
        row(10, 20, 3000),
        row(12, 22, 2500),
        row(11, 21, 2000),
    ]);
    let aggregated = local_aggregation(&table, &config(2, 0, false)).unwrap();
    let labels: std::collections::BTreeMap<_, _> = aggregated
        .rows
        .iter()
        .map(|annotated| ((annotated.row.cov_b, annotated.row.cov_a), annotated.peak))
        .collect();
    assert_eq!(labels[&(10, 20)], 1);
    assert_eq!(labels[&(12, 22)], 2);
    assert_eq!(labels[&(11, 21)], 1);
}

#[test]
fn smudgeplot_local_aggregation_equal_frequency_ties_are_deterministic() {
    let table = table(vec![
        row(12, 22, 2000),
        row(11, 21, 1000),
        row(10, 20, 2000),
    ]);
    let first = local_aggregation(&table, &config(2, 0, false)).unwrap();
    let second = local_aggregation(&table, &config(2, 0, false)).unwrap();
    assert_eq!(first, second);
    let labels: std::collections::BTreeMap<_, _> = first
        .rows
        .iter()
        .map(|annotated| ((annotated.row.cov_b, annotated.row.cov_a), annotated.peak))
        .collect();
    assert_eq!(
        labels[&(10, 20)],
        1,
        "initial total/minor order breaks processing ties"
    );
    assert_eq!(labels[&(12, 22)], 2);
    assert_eq!(
        labels[&(11, 21)],
        1,
        "diamond traversal breaks neighbor ties"
    );
}

#[test]
fn smudgeplot_local_aggregation_empty_total_is_zero_not_nan() {
    let aggregated = local_aggregation(&SmuTable::default(), &Default::default()).unwrap();
    assert!(aggregated.rows.is_empty());
    assert_eq!(aggregated.min_cov_b, None);
    assert_eq!(aggregated.stats.total, 0);
    assert_eq!(aggregated.stats.genomic, 0);
    assert_eq!(aggregated.stats.error_fraction, 0.0);
    assert!(aggregated.stats.error_fraction.is_finite());
}

#[test]
fn smudgeplot_local_aggregation_default_matches_all_workflow() {
    let defaults = LocalAggregationConfig::default();
    assert_eq!(defaults.distance, 2);
    assert_eq!(defaults.noise_filter, 1000);
    assert!(defaults.mask_errors);
}
