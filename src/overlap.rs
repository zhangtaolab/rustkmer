//! Pure-Rust bounded multi-set k-mer overlap cardinalities.
//!
//! A k-way merge over per-sample sorted distinct key sets builds a presence-pattern
//! frequency table: each distinct k-mer is counted once under its exact presence
//! bitmask (exclusive pattern). Combination counts are derived from that table.
//! The primary TSV `count` is the exclusive pattern count (k-mers present in
//! exactly the selected samples); inclusive-intersection counts are derivable by
//! summing supersets. Mirrors `LabelMergeStream` union semantics using the public
//! `LabelBits` mask, without coupling to the algebra `Expr` machinery.

use std::cmp::Reverse;
use std::collections::{BTreeSet, BinaryHeap, HashMap};

use crate::algebra::kernel::LabelBits;
use crate::error::{ProcessingError, ProcessingResult};

/// Maximum sample count (inherits the `LabelBits` 256-bit capacity).
pub const MAX_SAMPLES: usize = 256;
/// Auto-mode combination budget: sum_{d<=max_degree} C(N,d) must not exceed this.
pub const COMBINATION_BUDGET: u64 = 100_000;
/// Hard cap on explicit `--combinations` requests.
pub const MAX_EXPLICIT_COMBINATIONS: usize = 10_000;
/// Hard cap on `--max-degree`.
pub const MAX_DEGREE_CAP: usize = 6;

/// One derived combination count.
#[derive(Debug, Clone, PartialEq)]
pub struct CombinationCount {
    /// Sample indices in the combination (sorted ascending).
    pub members: Vec<usize>,
    /// Combination size.
    pub degree: usize,
    /// Exclusive pattern count: k-mers present in exactly these samples.
    pub count: u64,
    /// `count / union_total` (0 when the union is empty).
    pub fraction: f64,
}

/// Overlap derivation configuration.
#[derive(Debug, Clone)]
pub struct OverlapConfig {
    /// Auto-mode maximum combination degree (default 3, hard cap 6).
    pub max_degree: usize,
    /// Auto-mode number of top combinations to emit (default 100).
    pub top_k: usize,
    /// Explicit combinations (sample-index sets); when `Some`, overrides auto mode.
    pub combinations: Option<Vec<BTreeSet<usize>>>,
}

/// Presence mask for a set of sample indices.
fn mask_of(members: &[usize]) -> LabelBits {
    let mut m = LabelBits::ZERO;
    for &i in members {
        m = m | LabelBits::single_bit(i);
    }
    m
}

fn fraction(count: u64, union_total: u64) -> f64 {
    if union_total == 0 {
        0.0
    } else {
        count as f64 / union_total as f64
    }
}

/// Build the exclusive presence-pattern frequency table by k-way merging the
/// per-sample sorted distinct key sets. Each distinct key contributes 1 to the
/// pattern equal to the set of samples containing it. O(U log N) time, O(U) space.
pub fn build_pattern_table(samples: &[Vec<u128>]) -> HashMap<[u64; 4], u64> {
    let n = samples.len();
    let mut idx = vec![0usize; n];
    let mut heap: BinaryHeap<Reverse<(u128, usize)>> = BinaryHeap::new();
    for (i, keys) in samples.iter().enumerate() {
        if !keys.is_empty() {
            heap.push(Reverse((keys[0], i)));
        }
    }

    let mut table: HashMap<[u64; 4], u64> = HashMap::new();
    while let Some(Reverse((key, first))) = heap.pop() {
        let mut mask = LabelBits::single_bit(first);
        idx[first] += 1;
        if idx[first] < samples[first].len() {
            heap.push(Reverse((samples[first][idx[first]], first)));
        }
        while let Some(&Reverse((k, i))) = heap.peek() {
            if k != key {
                break;
            }
            heap.pop();
            mask = mask | LabelBits::single_bit(i);
            idx[i] += 1;
            if idx[i] < samples[i].len() {
                heap.push(Reverse((samples[i][idx[i]], i)));
            }
        }
        *table.entry(mask.0).or_insert(0) += 1;
    }
    table
}

/// Total distinct k-mers in the union (sum of all pattern frequencies).
pub fn union_total(table: &HashMap<[u64; 4], u64>) -> u64 {
    table.values().copied().sum()
}

/// Inclusive-intersection count: k-mers present in ALL samples of `members`
/// (regardless of other samples), derived by summing pattern supersets.
pub fn inclusive_intersection(table: &HashMap<[u64; 4], u64>, members: &[usize]) -> u64 {
    let mask = mask_of(members);
    table
        .iter()
        .filter(|(p, _)| {
            let p = LabelBits(**p);
            (p & mask) == mask
        })
        .map(|(_, c)| *c)
        .sum()
}

/// Binomial coefficient C(n,k) with saturating arithmetic (budget guard).
fn binomial(n: usize, k: usize) -> u64 {
    if k > n {
        return 0;
    }
    let k = k.min(n - k);
    let mut c: u64 = 1;
    for i in 1..=k {
        c = c.saturating_mul((n - i + 1) as u64) / i as u64;
    }
    c
}

/// Total auto-mode combination space sum_{d=1..=max_degree} C(n,d) (saturating).
pub fn combination_space(n: usize, max_degree: usize) -> u64 {
    (1..=max_degree)
        .map(|d| binomial(n, d))
        .fold(0u64, |a, b| a.saturating_add(b))
}

/// Lexicographic combinations of `d` distinct indices from `0..n`.
fn combinations(n: usize, d: usize) -> Vec<Vec<usize>> {
    let mut result = Vec::new();
    if d == 0 || d > n {
        return result;
    }
    let mut combo: Vec<usize> = (0..d).collect();
    loop {
        result.push(combo.clone());
        let mut i = d;
        while i > 0 && combo[i - 1] == n - d + i - 1 {
            i -= 1;
        }
        if i == 0 {
            break;
        }
        i -= 1;
        combo[i] += 1;
        for j in (i + 1)..d {
            combo[j] = combo[j - 1] + 1;
        }
    }
    result
}

/// Derive combination counts from the pattern table per the configuration.
///
/// Explicit mode emits exactly the requested combinations (including zero counts).
/// Auto mode enumerates up to `max_degree`, ranks non-zero combinations by count
/// descending (tie-break: member indices lexicographic ascending), and emits the
/// top `top_k`. Enforces the degree cap and combination budget (exit code 2).
pub fn derive_combinations(
    table: &HashMap<[u64; 4], u64>,
    n: usize,
    cfg: &OverlapConfig,
) -> ProcessingResult<Vec<CombinationCount>> {
    let total = union_total(table);
    let mut out = Vec::new();

    if let Some(combs) = &cfg.combinations {
        if combs.len() > MAX_EXPLICIT_COMBINATIONS {
            return Err(ProcessingError::usage(format!(
                "--combinations requests {} combinations, exceeding the cap of {MAX_EXPLICIT_COMBINATIONS}",
                combs.len()
            )));
        }
        for members in combs {
            let mask = mask_of(&members.iter().copied().collect::<Vec<_>>());
            let count = table.get(&mask.0).copied().unwrap_or(0);
            out.push(CombinationCount {
                members: members.iter().copied().collect(),
                degree: members.len(),
                count,
                fraction: fraction(count, total),
            });
        }
        return Ok(out);
    }

    if cfg.max_degree > MAX_DEGREE_CAP {
        return Err(ProcessingError::usage(format!(
            "--max-degree {} exceeds the hard cap of {MAX_DEGREE_CAP}",
            cfg.max_degree
        )));
    }
    let budget = combination_space(n, cfg.max_degree);
    if budget > COMBINATION_BUDGET {
        return Err(ProcessingError::usage(format!(
            "overlap auto combination space {budget} exceeds budget {COMBINATION_BUDGET}; lower --max-degree or use --combinations"
        )));
    }

    let mut all = Vec::new();
    for d in 1..=cfg.max_degree.min(n) {
        for combo in combinations(n, d) {
            let mask = mask_of(&combo);
            let count = table.get(&mask.0).copied().unwrap_or(0);
            if count > 0 {
                all.push(CombinationCount {
                    members: combo.clone(),
                    degree: d,
                    count,
                    fraction: fraction(count, total),
                });
            }
        }
    }
    all.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| a.members.cmp(&b.members))
    });
    all.truncate(cfg.top_k);
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Samples: A={1,2,3}, B={2,3,4}, C={3,4,5}.
    // Patterns: {1}:A only=1; {2,3}:A,B=1 (key2); {3}:A,B,C=1 (key3);
    //           {4}:B,C=1 (key4); {5}:C only=1.
    fn samples() -> Vec<Vec<u128>> {
        vec![vec![1, 2, 3], vec![2, 3, 4], vec![3, 4, 5]]
    }

    fn cfg_auto() -> OverlapConfig {
        OverlapConfig {
            max_degree: 3,
            top_k: 100,
            combinations: None,
        }
    }

    #[test]
    fn pattern_table_exclusive_counts() {
        let table = build_pattern_table(&samples());
        assert_eq!(union_total(&table), 5);
        // A-only mask bit0
        assert_eq!(table.get(&LabelBits::single_bit(0).0).copied(), Some(1));
        // A,B mask bits0,1
        let ab = (LabelBits::single_bit(0) | LabelBits::single_bit(1)).0;
        assert_eq!(table.get(&ab).copied(), Some(1));
        // A,B,C
        let abc =
            (LabelBits::single_bit(0) | LabelBits::single_bit(1) | LabelBits::single_bit(2)).0;
        assert_eq!(table.get(&abc).copied(), Some(1));
    }

    #[test]
    fn inclusive_intersection_sums_supersets() {
        let table = build_pattern_table(&samples());
        // keys present in A and B (inclusive): key2 (A,B) + key3 (A,B,C) = 2
        assert_eq!(inclusive_intersection(&table, &[0, 1]), 2);
        // keys present in A: 1,2,3 = 3
        assert_eq!(inclusive_intersection(&table, &[0]), 3);
        // all three: key3 = 1
        assert_eq!(inclusive_intersection(&table, &[0, 1, 2]), 1);
    }

    #[test]
    fn auto_topk_ranks_by_count_then_members() {
        let table = build_pattern_table(&samples());
        let out = derive_combinations(&table, 3, &cfg_auto()).unwrap();
        // every non-zero combination emitted (space C(3,1..3)=7 < budget)
        assert!(!out.is_empty());
        // sorted by count desc
        for w in out.windows(2) {
            assert!(w[0].count >= w[1].count);
            if w[0].count == w[1].count {
                assert!(w[0].members <= w[1].members);
            }
        }
        // degree-1 A count = 1 (key1 exclusive)
        let a = out.iter().find(|c| c.members == vec![0]).unwrap();
        assert_eq!(a.count, 1);
        assert_eq!(a.degree, 1);
    }

    #[test]
    fn explicit_combinations_exact_including_zero() {
        let table = build_pattern_table(&samples());
        let combs = vec![
            BTreeSet::from([0, 1]),
            BTreeSet::from([0, 2]), // A,C exclusive: no key in exactly A,C -> 0
        ];
        let cfg = OverlapConfig {
            max_degree: 3,
            top_k: 100,
            combinations: Some(combs),
        };
        let out = derive_combinations(&table, 3, &cfg).unwrap();
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].members, vec![0, 1]);
        assert_eq!(out[0].count, 1);
        assert_eq!(out[1].members, vec![0, 2]);
        assert_eq!(out[1].count, 0);
    }

    #[test]
    fn degree_cap_and_budget_enforced() {
        let table = build_pattern_table(&samples());
        let cfg = OverlapConfig {
            max_degree: 7,
            top_k: 100,
            combinations: None,
        };
        let err = derive_combinations(&table, 3, &cfg).unwrap_err();
        assert_eq!(err.exit_code(), Some(2));
        // N=256, degree 3 -> ~2.8M > budget
        let cfg = OverlapConfig {
            max_degree: 3,
            top_k: 100,
            combinations: None,
        };
        let err = derive_combinations(&table, 256, &cfg).unwrap_err();
        assert_eq!(err.exit_code(), Some(2));
        // N=256 degree 2 -> C(256,1)+C(256,2)=32896 < budget -> ok
        let cfg = OverlapConfig {
            max_degree: 2,
            top_k: 100,
            combinations: None,
        };
        assert!(derive_combinations(&table, 256, &cfg).is_ok());
    }

    #[test]
    fn top_k_truncates() {
        let table = build_pattern_table(&samples());
        let cfg = OverlapConfig {
            max_degree: 3,
            top_k: 2,
            combinations: None,
        };
        let out = derive_combinations(&table, 3, &cfg).unwrap();
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn empty_union() {
        let table = build_pattern_table(&[vec![], vec![]]);
        assert_eq!(union_total(&table), 0);
        let out = derive_combinations(&table, 2, &cfg_auto()).unwrap();
        assert!(out.is_empty());
    }

    #[test]
    fn binomial_values() {
        assert_eq!(binomial(5, 0), 1);
        assert_eq!(binomial(5, 2), 10);
        assert_eq!(binomial(256, 3), 2763520);
        assert_eq!(binomial(3, 5), 0);
    }
}
