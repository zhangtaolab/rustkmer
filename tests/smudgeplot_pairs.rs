use rustkmer::database::format::RKDatabase;
use rustkmer::kmer::canonical::canonical_kmer_u128;
use rustkmer::kmer::encoding::{encode_kmer_u128, reverse_complement_u128};
use rustkmer::smudgeplot::{
    hetmer_histogram_from_entries, hetmer_histogram_from_rkdb, PairSearchConfig, SmuRow, SmuTable,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy)]
struct Oriented {
    key: u128,
    count: u64,
    class_id: usize,
}

fn encode(sequence: &str) -> u128 {
    encode_kmer_u128(sequence).unwrap()
}

fn hamming(left: u128, right: u128, k: usize) -> usize {
    (0..k)
        .filter(|position| ((left ^ right) >> (2 * position)) & 0b11 != 0)
        .count()
}

/// Independent test-only expansion and O(N²) oracle, including both degree passes.
fn brute_force(k: usize, entries: &[(u128, u32)], config: &PairSearchConfig) -> SmuTable {
    let expanded = expand(k, entries, config);
    let mut degrees = vec![0u32; expanded.len()];
    for left in 0..expanded.len() {
        for right in (left + 1)..expanded.len() {
            if hamming(expanded[left].key, expanded[right].key, k) == 1
                && expanded[left].count + expanded[right].count <= config.sum_max
            {
                degrees[left] += 1;
                degrees[right] += 1;
            }
        }
    }

    let mut cells = BTreeMap::<(u32, u32), u64>::new();
    let mut physical_pairs = BTreeSet::new();
    for left in 0..expanded.len() {
        for right in (left + 1)..expanded.len() {
            let sum = expanded[left].count + expanded[right].count;
            if hamming(expanded[left].key, expanded[right].key, k) != 1
                || sum > config.sum_max
                || degrees[left] != 1
                || degrees[right] != 1
            {
                continue;
            }
            if !config.oriented_pair_counting {
                let a = expanded[left].class_id;
                let b = expanded[right].class_id;
                if !physical_pairs.insert((a.min(b), a.max(b))) {
                    continue;
                }
            }
            let minor = expanded[left].count.min(expanded[right].count) as u32;
            let major = expanded[left].count.max(expanded[right].count) as u32;
            if config.legacy_exclude_minor_500 && minor == 500 {
                continue;
            }
            *cells.entry((minor, major)).or_insert(0) += 1;
        }
    }
    SmuTable::from_rows(cells.into_iter().map(|((cov_b, cov_a), freq)| SmuRow {
        cov_b,
        cov_a,
        freq,
    }))
    .unwrap()
}

fn expand(k: usize, entries: &[(u128, u32)], config: &PairSearchConfig) -> Vec<Oriented> {
    let mut canonical = BTreeMap::<u128, u64>::new();
    for &(key, count) in entries {
        let key = canonical_kmer_u128(key, k).unwrap();
        *canonical.entry(key).or_insert(0) += u64::from(count);
    }
    let mut expanded = Vec::new();
    for (class_id, (key, count)) in canonical.into_iter().enumerate() {
        if count < config.min_count || count >= config.sum_max {
            continue;
        }
        let reverse = reverse_complement_u128(key, k);
        expanded.push(Oriented {
            key,
            count,
            class_id,
        });
        if reverse != key {
            expanded.push(Oriented {
                key: reverse,
                count,
                class_id,
            });
        }
    }
    expanded.sort_by_key(|entry| entry.key);
    expanded
}

fn assert_matches_oracle(k: usize, entries: &[(u128, u32)], config: &PairSearchConfig) -> SmuTable {
    let expected = brute_force(k, entries, config);
    let actual = hetmer_histogram_from_entries(k, entries, config).unwrap();
    assert_eq!(actual, expected, "full sparse histogram mismatch");
    actual
}

fn snp(sequence: &str, position: usize, replacement: u8) -> String {
    let mut bytes = sequence.as_bytes().to_vec();
    assert_ne!(bytes[position].to_ascii_uppercase(), replacement);
    bytes[position] = replacement;
    String::from_utf8(bytes).unwrap()
}

#[test]
fn smudgeplot_pairs_find_snp_at_first_middle_and_last_base() {
    for position in [0, 2, 4] {
        let original = "AACGA";
        let variant = snp(original, position, b'T');
        let entries = [(encode(original), 20), (encode(&variant), 30)];
        let table = assert_matches_oracle(5, &entries, &PairSearchConfig::default());
        assert_eq!(
            table.rows(),
            &[SmuRow {
                cov_b: 20,
                cov_a: 30,
                freq: 2
            }]
        );
    }
}

#[test]
fn smudgeplot_pairs_filter_chain_and_star_nonunique_graphs() {
    for sequences in [vec!["AAAA", "CAAA", "CCAA"], vec!["AAAA", "CAAA", "GAAA"]] {
        let entries: Vec<_> = sequences
            .into_iter()
            .map(|sequence| (encode(sequence), 20))
            .collect();
        let table = assert_matches_oracle(4, &entries, &PairSearchConfig::default());
        assert!(table.is_empty());
    }
}

#[test]
fn smudgeplot_pairs_high_sum_neighbor_does_not_increment_degree() {
    let original = "AACGA";
    let low = snp(original, 0, b'C');
    let high = snp(original, 0, b'G');
    let entries = [
        (encode(original), 20),
        (encode(&low), 20),
        (encode(&high), 990),
    ];
    let table = assert_matches_oracle(5, &entries, &PairSearchConfig::default());
    assert_eq!(
        table.rows(),
        &[SmuRow {
            cov_b: 20,
            cov_a: 20,
            freq: 2
        }]
    );
}

#[test]
fn smudgeplot_pairs_l_and_sum_boundaries_are_exact() {
    let original = encode("AACGA");
    let variant = encode("CACGA");
    let config = PairSearchConfig {
        min_count: 10,
        ..Default::default()
    };
    assert!(assert_matches_oracle(5, &[(original, 9), (variant, 10)], &config).is_empty());
    assert_eq!(
        assert_matches_oracle(5, &[(original, 10), (variant, 10)], &config).rows(),
        &[SmuRow {
            cov_b: 10,
            cov_a: 10,
            freq: 2
        }]
    );

    let config = PairSearchConfig::default();
    assert_eq!(
        assert_matches_oracle(5, &[(original, 500), (variant, 500)], &config).rows(),
        &[SmuRow {
            cov_b: 500,
            cov_a: 500,
            freq: 2
        }]
    );
    assert!(assert_matches_oracle(5, &[(original, 500), (variant, 501)], &config).is_empty());
    assert!(assert_matches_oracle(5, &[(original, 1000), (variant, 1)], &config).is_empty());
}

#[test]
fn smudgeplot_pairs_minor_500_legacy_exclusion_is_opt_in() {
    let entries = [(encode("AACGA"), 500), (encode("CACGA"), 500)];
    let legacy = PairSearchConfig {
        legacy_exclude_minor_500: true,
        ..Default::default()
    };
    assert!(assert_matches_oracle(5, &entries, &legacy).is_empty());
    assert_eq!(
        assert_matches_oracle(5, &entries, &PairSearchConfig::default()).rows(),
        &[SmuRow {
            cov_b: 500,
            cov_a: 500,
            freq: 2
        }]
    );
}

#[test]
fn smudgeplot_pairs_symmetric_expansion_finds_opposite_canonical_orientations() {
    let mut found = None;
    'outer: for left in 0u128..1024 {
        for right in (left + 1)..1024 {
            if hamming(left, right, 5) == 1 {
                let canonical_left = canonical_kmer_u128(left, 5).unwrap();
                let canonical_right = canonical_kmer_u128(right, 5).unwrap();
                if hamming(canonical_left, canonical_right, 5) > 1 {
                    found = Some((left, right));
                    break 'outer;
                }
            }
        }
    }
    let (left, right) = found.expect("small-k opposite-orientation case");
    assert!(
        hamming(
            canonical_kmer_u128(left, 5).unwrap(),
            canonical_kmer_u128(right, 5).unwrap(),
            5
        ) > 1
    );
    let table = assert_matches_oracle(5, &[(left, 20), (right, 30)], &PairSearchConfig::default());
    assert_eq!(
        table.rows(),
        &[SmuRow {
            cov_b: 20,
            cov_a: 30,
            freq: 2
        }]
    );
}

#[test]
fn smudgeplot_pairs_palindrome_expands_once() {
    let palindrome = encode("ATAT");
    assert_eq!(reverse_complement_u128(palindrome, 4), palindrome);
    let entries = [(palindrome, 20), (encode("ATAG"), 30)];
    let expanded = expand(4, &entries, &PairSearchConfig::default());
    assert_eq!(
        expanded
            .iter()
            .filter(|entry| entry.key == palindrome)
            .count(),
        1
    );
    assert_eq!(expanded.len(), 3);
    assert_matches_oracle(4, &entries, &PairSearchConfig::default());
}

#[test]
fn smudgeplot_pairs_near_palindrome_center_snp_contributes_once() {
    let near_palindrome = encode("AACTT");
    assert_eq!(reverse_complement_u128(near_palindrome, 5), encode("AAGTT"));
    assert_eq!(
        hamming(
            near_palindrome,
            reverse_complement_u128(near_palindrome, 5),
            5
        ),
        1
    );
    let table = assert_matches_oracle(5, &[(near_palindrome, 20)], &PairSearchConfig::default());
    assert_eq!(
        table.rows(),
        &[SmuRow {
            cov_b: 20,
            cov_a: 20,
            freq: 1
        }]
    );
    let physical = PairSearchConfig {
        oriented_pair_counting: false,
        ..Default::default()
    };
    assert_eq!(
        assert_matches_oracle(5, &[(near_palindrome, 20)], &physical),
        table
    );
}

#[test]
fn smudgeplot_pairs_noncanonical_entries_merge_before_expansion() {
    let original = encode("AACGA");
    let reverse = reverse_complement_u128(original, 5);
    let entries = [(original, 20), (reverse, 30), (encode("CACGA"), 50)];
    let table = assert_matches_oracle(5, &entries, &PairSearchConfig::default());
    assert_eq!(
        table.rows(),
        &[SmuRow {
            cov_b: 50,
            cov_a: 50,
            freq: 2
        }]
    );

    let database = RKDatabase::from_kmer_pairs(entries.to_vec(), 5, true, false).unwrap();
    let from_database =
        hetmer_histogram_from_rkdb(&database, &PairSearchConfig::default()).unwrap();
    assert_eq!(from_database, table);
}

#[test]
fn smudgeplot_pairs_oriented_and_physical_factor_semantics() {
    let entries = [(encode("AACGA"), 20), (encode("CACGA"), 30)];
    let oriented = assert_matches_oracle(5, &entries, &PairSearchConfig::default());
    let physical_config = PairSearchConfig {
        oriented_pair_counting: false,
        ..Default::default()
    };
    let physical = assert_matches_oracle(5, &entries, &physical_config);
    assert_eq!(oriented.rows()[0].freq, 2);
    assert_eq!(physical.rows()[0].freq, 1);
    assert_eq!(oriented.rows()[0].cov_b, physical.rows()[0].cov_b);
    assert_eq!(oriented.rows()[0].cov_a, physical.rows()[0].cov_a);
}

#[test]
fn smudgeplot_pairs_fixed_seed_random_small_k_property() {
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let mut random = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        state
    };
    for _ in 0..120 {
        let k = 1 + (random() as usize % 5);
        let entry_count = 2 + (random() as usize % 30);
        let space = 1u128 << (2 * k);
        let mut entries = Vec::new();
        for _ in 0..entry_count {
            entries.push(((random() as u128) % space, 1 + (random() as u32 % 40)));
        }
        let config = PairSearchConfig {
            min_count: 1 + random() % 5,
            sum_max: 20 + random() % 80,
            oriented_pair_counting: random() & 1 == 0,
            legacy_exclude_minor_500: false,
        };
        assert_matches_oracle(k, &entries, &config);
    }
}

#[test]
fn smudgeplot_pairs_reject_invalid_k_counts_encoding_and_config() {
    let config = PairSearchConfig::default();
    assert!(hetmer_histogram_from_entries(0, &[], &config).is_err());
    assert!(hetmer_histogram_from_entries(65, &[], &config).is_err());
    assert!(hetmer_histogram_from_entries(1, &[(4, 1)], &config).is_err());
    assert!(hetmer_histogram_from_entries(1, &[(0, 0)], &config).is_err());
    assert!(hetmer_histogram_from_entries(
        1,
        &[],
        &PairSearchConfig {
            min_count: 0,
            ..Default::default()
        }
    )
    .is_err());
    assert!(hetmer_histogram_from_entries(
        1,
        &[],
        &PairSearchConfig {
            sum_max: u64::from(u32::MAX) + 1,
            ..Default::default()
        }
    )
    .is_err());
}
