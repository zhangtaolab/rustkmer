//! Pure-Rust bounded multi-set k-mer overlap cardinalities.
//!
//! A k-way merge over per-sample sorted distinct key iterators builds a
//! presence-pattern frequency table: each distinct k-mer is counted once under its
//! exact presence bitmask (exclusive pattern). Combination counts are derived from
//! that table. The primary TSV `count` is the exclusive pattern count (k-mers
//! present in exactly the selected samples); inclusive-intersection counts are
//! derivable by summing supersets. Mirrors `LabelMergeStream` union semantics using
//! the public `LabelBits` mask, without coupling to the algebra `Expr` machinery.
//!
//! The merge accepts sorted key iterators so callers can stream samples (bounded
//! memory) rather than holding N resident collections; canonical inputs that need
//! re-sorting are materialized per sample by the caller (design Decision 6).

use std::cmp::Reverse;
use std::collections::{BTreeSet, BinaryHeap, HashMap};

use crate::algebra::exec::PairStream;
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

/// Combination label string (member labels joined by ',').
fn combination_label(members: &[usize], labels: &[String]) -> String {
    members
        .iter()
        .map(|&i| labels[i].as_str())
        .collect::<Vec<_>>()
        .join(",")
}

/// Infallible `PairStream` over a materialized sorted distinct key vector (count
/// 1). Used for canonical samples that must be re-sorted, and by tests.
pub struct VecPairStream {
    keys: Vec<u128>,
    idx: usize,
}

impl VecPairStream {
    pub fn new(keys: Vec<u128>) -> Self {
        Self { keys, idx: 0 }
    }
}

impl PairStream for VecPairStream {
    fn next_pair(&mut self) -> ProcessingResult<Option<(u128, u64)>> {
        if self.idx >= self.keys.len() {
            return Ok(None);
        }
        let k = self.keys[self.idx];
        self.idx += 1;
        Ok(Some((k, 1)))
    }
}

/// Streaming `PairStream` adapter dropping pairs with `count < min_count`. Keys
/// stay sorted (the inner stream is sorted), so no materialization is needed.
pub struct FilterPairStream {
    inner: Box<dyn PairStream>,
    min_count: u64,
}

impl FilterPairStream {
    pub fn new(inner: Box<dyn PairStream>, min_count: u64) -> Self {
        Self { inner, min_count }
    }
}

impl PairStream for FilterPairStream {
    fn next_pair(&mut self) -> ProcessingResult<Option<(u128, u64)>> {
        while let Some((k, c)) = self.inner.next_pair()? {
            if c >= self.min_count {
                return Ok(Some((k, c)));
            }
        }
        Ok(None)
    }
}

/// Build the exclusive presence-pattern frequency table by k-way merging the
/// per-sample sorted, pre-filtered key streams. Each distinct key contributes 1
/// to the pattern equal to the set of samples containing it. O(U log N) time; the
/// merge holds only one current key per sample plus the O(U) table, so callers may
/// stream samples without N resident collections. Errors propagate (exit code 4).
pub fn build_pattern_table(
    streams: &mut [Box<dyn PairStream>],
) -> ProcessingResult<HashMap<[u64; 4], u64>> {
    let mut heap: BinaryHeap<Reverse<(u128, usize)>> = BinaryHeap::new();
    for (i, s) in streams.iter_mut().enumerate() {
        if let Some((k, _)) = s.next_pair()? {
            heap.push(Reverse((k, i)));
        }
    }

    let mut table: HashMap<[u64; 4], u64> = HashMap::new();
    while let Some(Reverse((key, first))) = heap.pop() {
        let mut mask = LabelBits::single_bit(first);
        if let Some((k, _)) = streams[first].next_pair()? {
            heap.push(Reverse((k, first)));
        }
        while let Some(&Reverse((k, i))) = heap.peek() {
            if k != key {
                break;
            }
            heap.pop();
            mask = mask | LabelBits::single_bit(i);
            if let Some((nk, _)) = streams[i].next_pair()? {
                heap.push(Reverse((nk, i)));
            }
        }
        *table.entry(mask.0).or_insert(0) += 1;
    }
    Ok(table)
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
/// descending (tie-break: combination label lexicographic ascending), and emits
/// the top `top_k`. Enforces the degree cap and combination budget (exit code 2).
pub fn derive_combinations(
    table: &HashMap<[u64; 4], u64>,
    n: usize,
    cfg: &OverlapConfig,
    labels: &[String],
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
        b.count.cmp(&a.count).then_with(|| {
            combination_label(&a.members, labels).cmp(&combination_label(&b.members, labels))
        })
    });
    all.truncate(cfg.top_k);
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Samples: A={1,2,3}, B={2,3,4}, C={3,4,5}.
    fn samples() -> Vec<Vec<u128>> {
        vec![vec![1, 2, 3], vec![2, 3, 4], vec![3, 4, 5]]
    }

    fn streams(samples: &[Vec<u128>]) -> Vec<Box<dyn PairStream>> {
        samples
            .iter()
            .map(|v| Box::new(VecPairStream::new(v.clone())) as Box<dyn PairStream>)
            .collect()
    }

    fn table() -> HashMap<[u64; 4], u64> {
        build_pattern_table(&mut streams(&samples())).unwrap()
    }

    fn labels3() -> Vec<String> {
        vec!["A".to_string(), "B".to_string(), "C".to_string()]
    }

    fn labels_n(n: usize) -> Vec<String> {
        (0..n).map(|i| format!("S{i:03}")).collect()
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
        let t = table();
        assert_eq!(union_total(&t), 5);
        assert_eq!(t.get(&LabelBits::single_bit(0).0).copied(), Some(1));
        let ab = (LabelBits::single_bit(0) | LabelBits::single_bit(1)).0;
        assert_eq!(t.get(&ab).copied(), Some(1));
        let abc =
            (LabelBits::single_bit(0) | LabelBits::single_bit(1) | LabelBits::single_bit(2)).0;
        assert_eq!(t.get(&abc).copied(), Some(1));
    }

    #[test]
    fn streaming_merge_matches_materialized() {
        // A filtered streaming adapter (no resident Vec) yields the same table.
        let raw: Vec<Vec<(u128, u64)>> = vec![
            vec![(1, 1), (2, 1), (3, 1)],
            vec![(2, 1), (3, 1), (4, 1)],
            vec![(3, 1), (4, 1), (5, 1)],
        ];
        let mut s: Vec<Box<dyn PairStream>> = raw
            .into_iter()
            .map(|pairs| {
                Box::new(FilterPairStream::new(
                    Box::new(VecPairStream::new(pairs.iter().map(|&(k, _)| k).collect())),
                    1,
                )) as Box<dyn PairStream>
            })
            .collect();
        assert_eq!(build_pattern_table(&mut s).unwrap(), table());
    }

    #[test]
    fn inclusive_intersection_sums_supersets() {
        let t = table();
        assert_eq!(inclusive_intersection(&t, &[0, 1]), 2);
        assert_eq!(inclusive_intersection(&t, &[0]), 3);
        assert_eq!(inclusive_intersection(&t, &[0, 1, 2]), 1);
    }

    #[test]
    fn auto_topk_ranks_by_count_then_label() {
        let t = table();
        let labels = labels3();
        let out = derive_combinations(&t, 3, &cfg_auto(), &labels).unwrap();
        assert!(!out.is_empty());
        for w in out.windows(2) {
            assert!(w[0].count >= w[1].count);
            if w[0].count == w[1].count {
                let la = combination_label(&w[0].members, &labels);
                let lb = combination_label(&w[1].members, &labels);
                assert!(la <= lb);
            }
        }
        let a = out.iter().find(|c| c.members == vec![0]).unwrap();
        assert_eq!(a.count, 1);
        assert_eq!(a.degree, 1);
    }

    #[test]
    fn tie_break_uses_label_not_index() {
        // Each sample has exactly one exclusive key (count 1): sample0={1,9},
        // sample1={2,9}, sample2={3,9} (key9 shared by all). Labels deliberately out
        // of index order: index0="C", index1="A", index2="B". Ties must sort by label
        // asc: A(index1), B(index2), C(index0) — NOT index order 0,1,2.
        let mut streams: Vec<Box<dyn PairStream>> = [vec![1u128, 9], vec![2, 9], vec![3, 9]]
            .iter()
            .map(|v| Box::new(VecPairStream::new(v.clone())) as Box<dyn PairStream>)
            .collect();
        let t = build_pattern_table(&mut streams).unwrap();
        let labels = vec!["C".to_string(), "A".to_string(), "B".to_string()];
        let cfg = OverlapConfig {
            max_degree: 1,
            top_k: 100,
            combinations: None,
        };
        let out = derive_combinations(&t, 3, &cfg, &labels).unwrap();
        let order: Vec<usize> = out.iter().map(|c| c.members[0]).collect();
        assert_eq!(order, vec![1, 2, 0], "ties must follow label A,B,C order");
    }

    #[test]
    fn explicit_combinations_exact_including_zero() {
        let t = table();
        let combs = vec![BTreeSet::from([0, 1]), BTreeSet::from([0, 2])];
        let cfg = OverlapConfig {
            max_degree: 3,
            top_k: 100,
            combinations: Some(combs),
        };
        let out = derive_combinations(&t, 3, &cfg, &labels3()).unwrap();
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].members, vec![0, 1]);
        assert_eq!(out[0].count, 1);
        assert_eq!(out[1].members, vec![0, 2]);
        assert_eq!(out[1].count, 0);
    }

    #[test]
    fn degree_cap_and_budget_enforced() {
        let t = table();
        let cfg = OverlapConfig {
            max_degree: 7,
            top_k: 100,
            combinations: None,
        };
        assert_eq!(
            derive_combinations(&t, 3, &cfg, &labels3())
                .unwrap_err()
                .exit_code(),
            Some(2)
        );
        let cfg = OverlapConfig {
            max_degree: 3,
            top_k: 100,
            combinations: None,
        };
        assert_eq!(
            derive_combinations(&t, 256, &cfg, &labels_n(256))
                .unwrap_err()
                .exit_code(),
            Some(2)
        );
        let cfg = OverlapConfig {
            max_degree: 2,
            top_k: 100,
            combinations: None,
        };
        assert!(derive_combinations(&t, 256, &cfg, &labels_n(256)).is_ok());
    }

    #[test]
    fn top_k_truncates() {
        let t = table();
        let cfg = OverlapConfig {
            max_degree: 3,
            top_k: 2,
            combinations: None,
        };
        assert_eq!(
            derive_combinations(&t, 3, &cfg, &labels3()).unwrap().len(),
            2
        );
    }

    #[test]
    fn empty_union() {
        let t = build_pattern_table(&mut streams(&[vec![], vec![]])).unwrap();
        assert_eq!(union_total(&t), 0);
        let labels = vec!["A".to_string(), "B".to_string()];
        assert!(derive_combinations(&t, 2, &cfg_auto(), &labels)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn binomial_values() {
        assert_eq!(binomial(5, 0), 1);
        assert_eq!(binomial(5, 2), 10);
        assert_eq!(binomial(256, 3), 2763520);
        assert_eq!(binomial(3, 5), 0);
    }
}
