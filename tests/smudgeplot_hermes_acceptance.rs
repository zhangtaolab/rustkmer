use rustkmer::smudgeplot::{
    analyze_smudges, build_fishnet, fishnet_centrality, hetmer_histogram_from_entries,
    local_aggregation, LambdaGridConfig, LocalAggregationConfig, PairSearchConfig, SmuRow,
    SmuTable,
};
use std::collections::{BTreeMap, BTreeSet};

#[test]
fn real_smudgeplot_fixture_recovers_lambda_and_triploid_structure() {
    let table = SmuTable::parse_str(include_str!("fixtures/smudgeplot/fmlo.smu")).unwrap();
    assert_eq!(table.len(), 989);
    assert_eq!(table.rows().iter().map(|row| row.freq).sum::<u64>(), 1000);
    let aggregation = local_aggregation(&table, &LocalAggregationConfig::default()).unwrap();
    let analysis = analyze_smudges(
        &aggregation,
        &LambdaGridConfig {
            min_cov: 6.0,
            max_cov: 400.0,
        },
        None,
    )
    .unwrap();
    println!(
        "real Smudgeplot: lambda={}, error={}, genomic={}, dominant={:?}, structures={:?}",
        analysis.lambda,
        aggregation.stats.error,
        aggregation.stats.genomic,
        analysis.descriptive_summary.dominant_copy_number,
        analysis
            .descriptive_summary
            .smudges
            .iter()
            .map(|smudge| (&smudge.label, smudge.size, smudge.fraction))
            .collect::<Vec<_>>()
    );
    assert!(
        (analysis.lambda - 186.29).abs() < 1e-9,
        "lambda={}",
        analysis.lambda
    );
    let inference = analysis.inference.as_ref().unwrap();
    assert_eq!(inference.stages.len(), 3);
    for (stage, (expected_start, expected_stop)) in
        inference
            .stages
            .iter()
            .zip([(6.05, 400.05), (184.15, 187.95), (186.16, 186.54)])
    {
        assert!((stage.start - expected_start).abs() < 1e-9);
        assert!((stage.stop - expected_stop).abs() < 1e-9);
    }
    // P18 global-minimum invariant: returned lambda achieves min evaluated centrality.
    let min_eval = inference
        .evaluated_points()
        .map(|p| p.centrality)
        .fold(f64::INFINITY, f64::min);
    let ret_c = fishnet_centrality(&build_fishnet(&aggregation, analysis.lambda).unwrap()).unwrap();
    assert!(
        (ret_c - min_eval).abs() < 1e-12,
        "ret_c={ret_c} min_eval={min_eval}"
    );
    assert_eq!(analysis.descriptive_summary.dominant_copy_number, Some(3));
    let aab = analysis
        .descriptive_summary
        .smudges
        .iter()
        .find(|smudge| smudge.label == "AAB")
        .expect("AAB structure");
    assert!(
        (aab.fraction - 0.512).abs() <= 0.001,
        "AAB fraction={}",
        aab.fraction
    );
    assert!(analysis
        .descriptive_summary
        .warnings
        .iter()
        .any(|warning| warning.contains("not a proven evolutionary ploidy")));
}

fn rc(mut key: u128, k: usize) -> u128 {
    let mut result = 0;
    for _ in 0..k {
        result = (result << 2) | (3 - (key & 3));
        key >>= 2;
    }
    result
}

fn hamming_one(left: u128, right: u128, k: usize) -> bool {
    (0..k)
        .filter(|position| {
            let shift = 2 * (k - position - 1);
            ((left >> shift) & 3) != ((right >> shift) & 3)
        })
        .count()
        == 1
}

fn brute_force_pairs(k: usize, entries: &[(u128, u32)], config: &PairSearchConfig) -> SmuTable {
    let mut classes = BTreeMap::<u128, u64>::new();
    for &(key, count) in entries {
        let canonical = key.min(rc(key, k));
        *classes.entry(canonical).or_default() += u64::from(count);
    }
    let ids: BTreeMap<u128, usize> = classes
        .keys()
        .enumerate()
        .map(|(index, &key)| (key, index))
        .collect();
    let mut oriented = Vec::<(u128, u64, usize)>::new();
    for (&key, &count) in &classes {
        if count < config.min_count || count >= config.sum_max {
            continue;
        }
        let id = ids[&key];
        oriented.push((key, count, id));
        let reverse = rc(key, k);
        if reverse != key {
            oriented.push((reverse, count, id));
        }
    }
    oriented.sort_by_key(|entry| entry.0);
    let mut degree = vec![0u32; oriented.len()];
    for left in 0..oriented.len() {
        for right in left + 1..oriented.len() {
            if hamming_one(oriented[left].0, oriented[right].0, k)
                && oriented[left].1 + oriented[right].1 <= config.sum_max
            {
                degree[left] += 1;
                degree[right] += 1;
            }
        }
    }
    let mut canonical_seen = BTreeSet::new();
    let mut cells = BTreeMap::<(u32, u32), u64>::new();
    for left in 0..oriented.len() {
        for right in left + 1..oriented.len() {
            if !hamming_one(oriented[left].0, oriented[right].0, k)
                || oriented[left].1 + oriented[right].1 > config.sum_max
                || degree[left] != 1
                || degree[right] != 1
            {
                continue;
            }
            let a = oriented[left].2;
            let b = oriented[right].2;
            if !config.oriented_pair_counting && !canonical_seen.insert((a.min(b), a.max(b))) {
                continue;
            }
            let minor = oriented[left].1.min(oriented[right].1) as u32;
            let major = oriented[left].1.max(oriented[right].1) as u32;
            if config.legacy_exclude_minor_500 && minor == 500 {
                continue;
            }
            *cells.entry((minor, major)).or_default() += 1;
        }
    }
    SmuTable::from_rows(cells.into_iter().map(|((cov_b, cov_a), freq)| SmuRow {
        cov_b,
        cov_a,
        freq,
    }))
    .unwrap()
}

#[test]
fn recursive_pair_search_matches_independent_brute_force() {
    for k in [3usize, 4, 5] {
        let entries: Vec<(u128, u32)> = (0..(1usize << (2 * k)))
            .filter(|index| index % 5 == 0 || index % 11 == 1)
            .map(|index| (index as u128, (index % 7 + 1) as u32))
            .collect();
        for oriented_pair_counting in [true, false] {
            let config = PairSearchConfig {
                min_count: 2,
                sum_max: 16,
                oriented_pair_counting,
                legacy_exclude_minor_500: false,
            };
            let actual = hetmer_histogram_from_entries(k, &entries, &config).unwrap();
            let expected = brute_force_pairs(k, &entries, &config);
            assert_eq!(actual, expected, "k={k}, oriented={oriented_pair_counting}");
        }
    }
}
