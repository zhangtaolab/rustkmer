//! Content-level lineage sampling and statistics (Phase 18 §3.5-C).
//!
//! Pure safe Rust: fixed-seed KMV bottom-K sampling over canonical k-mers with
//! exact single-pass frequency accumulation, Wilson 95% lower bound, and the
//! five statistical comparison rules for `lineage-audit`.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::error::{ProcessingError, ProcessingResult};
use crate::kmer::canonical::canonical_kmer_u128;

/// Maximum number of sampled keys emitted by `fastq-stats` (§3.5-C M1).
pub const KMV_SAMPLE_CAPACITY: usize = 10_000;

/// Fixed seed for deterministic cross-run / cross-platform KMV hashing.
pub const KMV_HASH_SEED: u64 = 0x9E37_79B9_7F4A_7C15;

/// Minimum eligible sample size for Wilson/count-fraction threshold testing;
/// below this size we require 100% exact hits and counts instead of hard-judging tiny n.
pub const MIN_POWER_SAMPLE_N: u64 = 30;

/// SplitMix64 mixer — pure arithmetic, deterministic on every platform.
#[inline]
fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Deterministic fixed-seed hash of a canonical u128-encoded k-mer.
#[inline]
pub fn kmv_hash(canonical_key: u128) -> u64 {
    let lo = canonical_key as u64;
    let hi = (canonical_key >> 64) as u64;
    splitmix64(lo ^ hi.rotate_left(29) ^ KMV_HASH_SEED)
}

/// Per-sampled-key exact FASTQ counts accumulated in one streaming pass.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SampleCounts {
    /// Total canonical-strand-folded count (both forward and reverse-complement strands).
    pub canonical_total: u64,
    /// Literal count of the canonical DNA string itself (one specific strand).
    pub canonical_strand_literal: u64,
}

/// Online KMV bottom-`capacity` sampler over canonical k-mer keys.
///
/// Exactness invariant: the k-th smallest hash threshold is monotonically
/// non-increasing as more distinct keys are observed. Any key in the final bottom-K
/// set therefore had `hash <= threshold(t)` at every earlier time `t`, so it was
/// admitted at its FIRST occurrence and never evicted — its accumulated count is
/// the exact whole-stream frequency (never a partial tail count).
pub struct KmvSampler {
    k: usize,
    capacity: usize,
    entries: HashMap<u128, SampleCounts>,
    order: BTreeSet<(u64, u128)>,
}

impl KmvSampler {
    pub fn new(k: usize, capacity: usize) -> ProcessingResult<Self> {
        if k == 0 || k > 64 {
            return Err(ProcessingError::invalid_input(format!(
                "KMV sampler k must be in 1..=64, got {k}"
            )));
        }
        if capacity == 0 {
            return Err(ProcessingError::invalid_input(
                "KMV sampler capacity must be > 0".to_string(),
            ));
        }
        Ok(Self {
            k,
            capacity,
            entries: HashMap::with_capacity(capacity.min(4096)),
            order: BTreeSet::new(),
        })
    }

    /// Add one already-encoded ACGT window on its raw input strand (strand folds to canonical).
    pub fn add_encoded(&mut self, raw_key: u128) -> ProcessingResult<()> {
        let canon = canonical_kmer_u128(raw_key, self.k)
            .map_err(|e| ProcessingError::invalid_input(e.to_string()))?;
        let is_canon_strand = raw_key == canon;

        if let Some(counts) = self.entries.get_mut(&canon) {
            counts.canonical_total = counts
                .canonical_total
                .checked_add(1)
                .ok_or_else(|| ProcessingError::overflow("sampled canonical count overflow"))?;
            if is_canon_strand {
                counts.canonical_strand_literal = counts
                    .canonical_strand_literal
                    .checked_add(1)
                    .ok_or_else(|| ProcessingError::overflow("sampled strand count overflow"))?;
            }
            return Ok(());
        }

        let hash = kmv_hash(canon);
        if self.entries.len() >= self.capacity {
            let Some(&(max_hash, max_key)) = self.order.iter().next_back() else {
                return Ok(());
            };
            if (hash, canon) < (max_hash, max_key) {
                self.order.remove(&(max_hash, max_key));
                self.entries.remove(&max_key);
            } else {
                return Ok(());
            }
        }

        self.order.insert((hash, canon));
        self.entries.insert(
            canon,
            SampleCounts {
                canonical_total: 1,
                canonical_strand_literal: if is_canon_strand { 1 } else { 0 },
            },
        );
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Largest hash currently retained in the sample (None when sample empty).
    pub fn max_retained_hash(&self) -> Option<u64> {
        self.order.iter().next_back().map(|(h, _)| *h)
    }

    /// Drain into a deterministic key-sorted map (`u128` canonical encoded key ascending).
    pub fn into_sorted_map(self) -> BTreeMap<u128, SampleCounts> {
        self.entries.into_iter().collect()
    }
}

/// Wilson score lower confidence bound at 95% (two-sided z = 1.959963984540054).
pub fn wilson_lower_95(hits: u64, total: u64) -> f64 {
    if total == 0 || hits == 0 {
        return 0.0;
    }
    let z: f64 = 1.959_963_984_540_054;
    let n = total as f64;
    let phat = hits as f64 / n;
    let denom = 1.0 + z * z / n;
    let center = phat + z * z / (2.0 * n);
    let spread = z * ((phat * (1.0 - phat) + z * z / (4.0 * n)) / n).sqrt();
    let lower = (center - spread) / denom;
    lower.clamp(0.0, 1.0)
}

/// Outcome of the sampled content-identity check (rules ②–④).
#[derive(Debug, Clone, PartialEq)]
pub struct ContentCheckOutcome {
    pub eligible_keys: usize,
    pub filtered_low_count: usize,
    pub hit_keys: u64,
    pub count_exact_keys: u64,
    pub hit_lower_95: f64,
    pub count_exact_fraction: f64,
    pub passed: bool,
}

/// Evaluate sampled candidate keys against database counts.
///
/// Input triples `(lookup_key_u128, expected_db_count_u64, fastq_freq_for_threshold_u64)`:
/// - rule ②: threshold `threshold_t` (`max(2, m_db)`); keys with `freq < threshold_t`
///   are counted as `filtered_low_count` and never cause failures;
/// - rule ③: count exact match ratio over eligible keys (`DB count == FASTQ count`);
/// - rule ④: Wilson 95% lower bound >= 0.90 and `count_exact_fraction >= 0.98`; for
///   small `n` (`< MIN_POWER_SAMPLE_N`) require 100% hits and 100% count-exact instead
///   of rejecting on small-n Wilson width (`n == 0` vacuously passes filter stage).
pub fn evaluate_content_sample<F>(
    entries: &[(u128, u64, u64)],
    threshold_t: u64,
    mut lookup_db_count: F,
) -> ContentCheckOutcome
where
    F: FnMut(u128) -> Option<u32>,
{
    let mut eligible_keys = 0usize;
    let mut filtered_low_count = 0usize;
    let mut hit_keys: u64 = 0;
    let mut count_exact_keys: u64 = 0;

    for &(key, expected_db_count, freq_for_threshold) in entries {
        if freq_for_threshold < threshold_t {
            filtered_low_count += 1;
            continue;
        }
        eligible_keys += 1;
        let found = lookup_db_count(key).filter(|c| *c > 0);
        if found.is_some() {
            hit_keys += 1;
        }
        if found.map(u64::from) == Some(expected_db_count) {
            count_exact_keys += 1;
        }
    }

    let n = eligible_keys as u64;
    let hit_lower_95 = wilson_lower_95(hit_keys, n);
    let count_exact_fraction = if n == 0 {
        1.0
    } else {
        count_exact_keys as f64 / n as f64
    };

    let passed = if n == 0 {
        true
    } else if n < MIN_POWER_SAMPLE_N {
        hit_keys == n && count_exact_keys == n
    } else {
        hit_lower_95 >= 0.90 && count_exact_fraction >= 0.98
    };

    ContentCheckOutcome {
        eligible_keys,
        filtered_low_count,
        hit_keys,
        count_exact_keys,
        hit_lower_95,
        count_exact_fraction,
        passed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kmer::encoding::{encode_kmer_u128, reverse_complement_u128};

    #[test]
    fn kmv_surviving_keys_have_exact_whole_stream_counts_under_eviction() {
        let k = 11;
        let mut sampler = KmvSampler::new(k, 16).unwrap();
        let mut brute_canon: HashMap<u128, u64> = HashMap::new();
        let mut brute_strand: HashMap<u128, u64> = HashMap::new();

        let mut state = 12345u64;
        for _step in 0..50_000u32 {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let key = (state as u128) & ((1u128 << (2 * k)) - 1);
            let canon = canonical_kmer_u128(key, k).unwrap();
            *brute_canon.entry(canon).or_insert(0) += 1;
            if key == canon {
                *brute_strand.entry(canon).or_insert(0) += 1;
            }
            sampler.add_encoded(key).unwrap();
        }

        let map = sampler.into_sorted_map();
        assert_eq!(map.len(), 16);
        for (c, counts) in &map {
            assert_eq!(
                counts.canonical_total, brute_canon[c],
                "surviving KMV key must have exact whole-stream canonical count"
            );
            assert_eq!(
                counts.canonical_strand_literal,
                brute_strand.get(c).copied().unwrap_or(0)
            );
        }
    }

    #[test]
    fn kmv_deterministic_across_runs_and_handles_strand_pair() {
        let u = encode_kmer_u128("AACTG").unwrap(); // canonical of ("AACTG", "CAGTT") is AACTG
        let canon_check = canonical_kmer_u128(u, 5).unwrap();
        assert_eq!(
            u, canon_check,
            "test literal must itself be canonical strand"
        );
        let rc = reverse_complement_u128(u, 5);
        let mut s1 = KmvSampler::new(5, 100).unwrap();
        let mut s2 = KmvSampler::new(5, 100).unwrap();
        for _ in 0..3 {
            s1.add_encoded(u).unwrap();
            s2.add_encoded(u).unwrap();
        }
        s1.add_encoded(rc).unwrap();
        s2.add_encoded(rc).unwrap();
        let m1 = s1.into_sorted_map();
        let m2 = s2.into_sorted_map();
        assert_eq!(m1, m2);
        let canon = canonical_kmer_u128(u, 5).unwrap();
        assert_eq!(m1[&canon].canonical_total, 4);
        assert_eq!(m1[&canon].canonical_strand_literal, 3);
    }

    #[test]
    fn wilson_lower_bound_bounds_and_reference_points() {
        assert_eq!(wilson_lower_95(0, 0), 0.0);
        assert_eq!(wilson_lower_95(0, 10), 0.0);
        assert!(wilson_lower_95(30, 30) < 0.90);
        assert!(wilson_lower_95(40, 40) > 0.90);
        assert!(wilson_lower_95(95, 100) > 0.88 && wilson_lower_95(95, 100) < 0.90);
    }

    #[test]
    fn content_rules_threshold_low_count_and_wilson() {
        // 40 keys of frequency >= T=2 in DB, 2 low-count keys absent from DB (filtered).
        let mut db = HashMap::new();
        let mut entries = Vec::new();
        for i in 0..40u128 {
            db.insert(i + 1, 5u32);
            entries.push((i + 1, 5, 5));
        }
        entries.push((999, 1, 1)); // freq 1 < T=2 -> filtered_low_count
        let out = evaluate_content_sample(&entries, 2, |k| db.get(&k).copied());
        assert!(out.passed);
        assert_eq!(out.filtered_low_count, 1);
        assert_eq!(out.eligible_keys, 40);
        assert_eq!(out.count_exact_fraction, 1.0);
        assert!(out.hit_lower_95 >= 0.90);

        // Wrong source content: only 10 of 40 keys hit -> must fail.
        let mut wrong_db = HashMap::new();
        for i in 0..10u128 {
            wrong_db.insert(i + 1, 5u32);
        }
        let bad = evaluate_content_sample(&entries, 2, |k| wrong_db.get(&k).copied());
        assert!(!bad.passed);
        assert!(bad.hit_lower_95 < 0.90);

        // Small n (5 keys): all exact -> passes despite narrow-sample Wilson bound.
        let small: Vec<_> = entries[..5].to_vec();
        let small_out = evaluate_content_sample(&small, 2, |k| db.get(&k).copied());
        assert!(small_out.passed);
        assert!(small_out.hit_lower_95 < 0.90);
    }
}
