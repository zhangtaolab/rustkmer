//! Query expansion and exact Hamming-ball variant generation for fuzzy queries.
//!
//! Exact mathematical model (§3.4-3):
//! - Query `N` positions are wildcards (0 mutation cost, match any ACGT base).
//! - Non-`N` positions may be substituted with one of the 3 other ACGT bases; a
//!   substitution costs 1 `effective_mutations` toward `mutation_tolerance` (and
//!   respects position-group limits when `position_mutations` is set).
//! - Variant budget is prechecked with exact checked combinatorics BEFORE any
//!   vector allocation so combinatorial explosion fails loudly and cheaply.

use crate::fuzzy::{FuzzyError, FuzzyQuery, FuzzyResult};
use serde::{Deserialize, Serialize};
use std::time::Instant;

/// Represents how k-mer variants were generated
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum ExpansionMethod {
    WildcardOnly {
        wildcard_count: usize,
    },
    MutationOnly {
        mutation_distance: usize,
    },
    Combined {
        wildcard_count: usize,
        mutation_distance: usize,
    },
    LengthNormalization {
        original_length: usize,
        target_length: usize,
    },
}

/// Represents the generated set of concrete k-mers to be queried
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueryExpansion {
    pub concrete_kmers: Vec<String>,
    pub expansion_method: ExpansionMethod,
    pub combination_count: usize,
    pub original_query: String,
    pub generation_time_ms: u64,
}

const BASES: [u8; 4] = *b"ACGT";

/// Exact `C(n, k)` via u128 checked arithmetic, saturating at `u128::MAX`.
#[inline]
pub fn binomial_u128(n: usize, k: usize) -> u128 {
    if k > n {
        return 0;
    }
    let k = k.min(n - k);
    let mut acc: u128 = 1;
    for i in 0..k {
        acc = acc.saturating_mul((n - i) as u128) / ((i + 1) as u128);
    }
    acc
}

fn pow3_saturating(exp: usize) -> u128 {
    let mut acc: u128 = 1;
    for _ in 0..exp {
        let next = acc.saturating_mul(3);
        if next == acc {
            break;
        }
        acc = next;
    }
    acc
}

/// Exact `sum_{j=0}^{m} C(n, j) * 3^j` (ball size over non-wildcard positions), capped at `usize::MAX`.
pub fn hamming_ball_count(non_n_positions: usize, max_mutations: usize) -> usize {
    let cap = max_mutations.min(non_n_positions);
    let mut total: u128 = 0;
    for j in 0..=cap {
        let term = binomial_u128(non_n_positions, j).saturating_mul(pow3_saturating(j));
        total = total.saturating_add(term);
        if total == u128::MAX {
            break;
        }
    }
    total.min(usize::MAX as u128) as usize
}

/// Exact count `4^wildcard_count * ball_count(non_n_count, m)` saturating at `usize::MAX`.
pub fn exact_variant_count_parts(
    wildcard_count: usize,
    non_n_count: usize,
    max_mutations: usize,
) -> usize {
    let wc: u128 = (4u128.checked_pow(wildcard_count as u32)).unwrap_or(u128::MAX);
    let b = hamming_ball_count(non_n_count, max_mutations) as u128;
    wc.saturating_mul(b).min(usize::MAX as u128) as usize
}

/// Compute exact (or conservative group-product) variant count before allocation.
pub fn exact_query_variant_count(query: &FuzzyQuery) -> usize {
    let q = query.query_string.as_bytes();
    let wildcard_count = q.iter().filter(|&&b| b == b'N').count();
    let non_n_count = q.len().saturating_sub(wildcard_count);

    let base_combos = match &query.position_mutations {
        None => hamming_ball_count(non_n_count, query.mutation_tolerance.min(non_n_count)),
        Some(cfg) => {
            let mut prod: u128 = 1;
            for group in &cfg.groups {
                let gn = group
                    .positions
                    .iter()
                    .filter(|&&pos| pos < q.len() && q[pos] != b'N')
                    .count();
                prod = prod.saturating_mul(hamming_ball_count(gn, group.max_mutations) as u128);
            }
            prod.min(usize::MAX as u128) as usize
        }
    };

    let wc: u128 = (4u128.checked_pow(wildcard_count as u32)).unwrap_or(u128::MAX);
    wc.saturating_mul(base_combos as u128)
        .min(usize::MAX as u128) as usize
}

/// Precheck budget with exact checked combinatorics; returns estimated count or error.
pub fn validate_expansion_budget(query: &FuzzyQuery) -> FuzzyResult<usize> {
    let estimated = exact_query_variant_count(query);
    if let Some(limit) = query.max_variants {
        if estimated > limit {
            return Err(FuzzyError::TooManyVariants {
                actual: estimated,
                limit,
            });
        }
    }
    Ok(estimated)
}

/// Recursive non-N substitution on a slice of positions with `max_mut` budget.
fn enumerate_positions(
    positions: &[usize],
    cursor: usize,
    q: &[u8],
    max_mut: usize,
    used: usize,
    local_out: &mut Vec<(Vec<(usize, u8)>, usize)>,
    current_alts: &mut Vec<(usize, u8)>,
) {
    if cursor == positions.len() {
        local_out.push((current_alts.clone(), used));
        return;
    }
    enumerate_positions(
        positions,
        cursor + 1,
        q,
        max_mut,
        used,
        local_out,
        current_alts,
    );

    if used < max_mut {
        let pos = positions[cursor];
        let orig = q[pos];
        for &b in BASES.iter().filter(|&&b| b != orig) {
            current_alts.push((pos, b));
            enumerate_positions(
                positions,
                cursor + 1,
                q,
                max_mut,
                used + 1,
                local_out,
                current_alts,
            );
            current_alts.pop();
        }
    }
}

fn position_group_ball(
    positions: &[usize],
    q: &[u8],
    max_mut: usize,
) -> Vec<(Vec<(usize, u8)>, usize)> {
    let mut out = Vec::new();
    let mut cur_alts = Vec::new();
    enumerate_positions(positions, 0, q, max_mut, 0, &mut out, &mut cur_alts);
    out
}

/// Expand every `N` byte in `skeleton` over `A/C/G/T`, producing concrete ACGT strings.
fn expand_skeleton_n(skeleton: &[u8], eff: usize, out: &mut Vec<(String, usize)>) {
    fn rec(
        cur: &mut [u8],
        w_positions: &[usize],
        w_idx: usize,
        eff: usize,
        out: &mut Vec<(String, usize)>,
    ) {
        if w_idx == w_positions.len() {
            if let Ok(s) = String::from_utf8(cur.to_vec()) {
                out.push((s, eff));
            }
            return;
        }
        let pos = w_positions[w_idx];
        for &b in &BASES {
            cur[pos] = b;
            rec(cur, w_positions, w_idx + 1, eff, out);
        }
    }
    let w_positions: Vec<usize> = skeleton
        .iter()
        .enumerate()
        .filter(|(_, &b)| b == b'N')
        .map(|(i, _)| i)
        .collect();
    let mut cur = skeleton.to_vec();
    rec(&mut cur, &w_positions, 0, eff, out);
}

/// Generate exact `(concrete_acgt_string, effective_mutations)` variants for `query`.
/// All produced strings have length `k` over pure `{A,C,G,T}` and satisfy the mutation
/// budget by construction. Deduplicated by string keeping minimal `effective_mutations`.
pub fn generate_exact_variants(query: &FuzzyQuery) -> FuzzyResult<Vec<(String, usize)>> {
    validate_expansion_budget(query)?;
    let q = query.query_string.as_bytes();
    let non_n_count = q.iter().filter(|&&b| b != b'N').count();
    let global_cap = query.mutation_tolerance.min(non_n_count);

    // Skeletons over non-N positions before expanding query 'N' wildcards.
    let skeletons: Vec<(Vec<(usize, u8)>, usize)> = match &query.position_mutations {
        None => {
            let non_n_positions: Vec<usize> = (0..q.len()).filter(|&i| q[i] != b'N').collect();
            position_group_ball(&non_n_positions, q, global_cap)
        }
        Some(cfg) => {
            let mut acc: Vec<(Vec<(usize, u8)>, usize)> = vec![(Vec::new(), 0)];
            for group in &cfg.groups {
                let gpos: Vec<usize> = group
                    .positions
                    .iter()
                    .copied()
                    .filter(|&pos| pos < q.len() && q[pos] != b'N')
                    .collect();
                let g_ball = position_group_ball(&gpos, q, group.max_mutations);
                let mut next = Vec::new();
                for (alts_a, eff_a) in &acc {
                    for (alts_b, eff_b) in &g_ball {
                        let combined_eff = eff_a + eff_b;
                        if combined_eff <= global_cap {
                            let mut merged = alts_a.clone();
                            merged.extend_from_slice(alts_b);
                            next.push((merged, combined_eff));
                        }
                    }
                }
                acc = next;
            }
            acc
        }
    };

    let mut out = Vec::new();
    for (alts, eff) in &skeletons {
        let mut skeleton = q.to_vec();
        for &(pos, b) in alts {
            skeleton[pos] = b;
        }
        expand_skeleton_n(&skeleton, *eff, &mut out);
    }

    // Sort by string then minimal effective_mutations and dedup by string.
    out.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    out.dedup_by(|a, b| a.0 == b.0);
    Ok(out)
}

/// Generate query expansion (compatibility wrapper around exact generator).
pub fn generate_query_expansion(query: &FuzzyQuery) -> FuzzyResult<QueryExpansion> {
    let start_time = Instant::now();
    if query.query_string.len() != query.kmer_size {
        return Err(FuzzyError::InvalidParameters(format!(
            "Query length {} does not match k-mer size {}",
            query.query_string.len(),
            query.kmer_size
        )));
    }
    let pairs = generate_exact_variants(query)?;
    let mut concrete_kmers: Vec<String> = pairs.into_iter().map(|(s, _)| s).collect();
    concrete_kmers.sort();
    concrete_kmers.dedup();

    let wildcard_count = query.query_string.bytes().filter(|&b| b == b'N').count();
    let method = match (wildcard_count, query.mutation_tolerance) {
        (w, m) if w > 0 && m > 0 => ExpansionMethod::Combined {
            wildcard_count: w,
            mutation_distance: m,
        },
        (w, _) if w > 0 => ExpansionMethod::WildcardOnly { wildcard_count: w },
        _ => ExpansionMethod::MutationOnly {
            mutation_distance: query.mutation_tolerance,
        },
    };
    let combination_count = concrete_kmers.len();

    Ok(QueryExpansion {
        concrete_kmers,
        expansion_method: method,
        combination_count,
        original_query: query.query_string.clone(),
        generation_time_ms: start_time.elapsed().as_millis() as u64,
    })
}

/// Generate variants for batch queries
pub fn generate_batch_expansions(queries: &[FuzzyQuery]) -> FuzzyResult<Vec<QueryExpansion>> {
    queries.iter().map(generate_query_expansion).collect()
}

/// Validate expansion parameters with explicit `wildcard_count` (no hardcoded 0).
pub fn validate_expansion_params(
    query_length: usize,
    kmer_size: usize,
    mutation_tolerance: usize,
    wildcard_count: usize,
    max_variants: Option<usize>,
) -> FuzzyResult<()> {
    if query_length > kmer_size + 3 || query_length < kmer_size.saturating_sub(3) {
        return Err(FuzzyError::InvalidParameters(
            "Query length differs too much from k-mer size (max difference: 3)".to_string(),
        ));
    }
    if mutation_tolerance > kmer_size / 2 {
        return Err(FuzzyError::InvalidParameters(
            "Mutation tolerance cannot exceed k-mer size / 2".to_string(),
        ));
    }
    if let Some(max_variants) = max_variants {
        let non_n = query_length.saturating_sub(wildcard_count);
        let estimated = exact_variant_count_parts(wildcard_count, non_n, mutation_tolerance);
        if estimated > max_variants {
            return Err(FuzzyError::TooManyVariants {
                actual: estimated,
                limit: max_variants,
            });
        }
    }
    Ok(())
}

/// Exact variant count for `(wildcard_count, sequence_length, mutation_tolerance)`.
pub fn estimate_variant_count(
    wildcard_count: usize,
    sequence_length: usize,
    mutation_tolerance: usize,
) -> usize {
    let non_n = sequence_length.saturating_sub(wildcard_count);
    exact_variant_count_parts(wildcard_count, non_n, mutation_tolerance)
}

/// Check if an expansion would exceed limits
pub fn would_exceed_limits(
    wildcard_count: usize,
    sequence_length: usize,
    mutation_tolerance: usize,
    max_variants: usize,
) -> bool {
    estimate_variant_count(wildcard_count, sequence_length, mutation_tolerance) > max_variants
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_query_expansion_simple() {
        let query = FuzzyQuery::new("ATGCGATGCTAGN", 13, 0);
        let expansion = generate_query_expansion(&query).unwrap();
        assert_eq!(expansion.original_query, "ATGCGATGCTAGN");
        assert_eq!(expansion.combination_count, 4);
    }

    #[test]
    fn test_query_expansion_multiple_wildcards() {
        let query = FuzzyQuery::new("ATNNGATGCTAGC", 13, 0);
        let expansion = generate_query_expansion(&query).unwrap();
        assert_eq!(expansion.combination_count, 16);
    }

    #[test]
    fn test_query_expansion_with_mutations() {
        let query = FuzzyQuery::new("ATGCGATGCTAGC", 13, 1);
        let expansion = generate_query_expansion(&query).unwrap();
        assert_eq!(expansion.combination_count, 1 + 13 * 3);
    }

    #[test]
    fn test_estimate_variant_count() {
        assert_eq!(estimate_variant_count(1, 13, 0), 4);
        assert_eq!(estimate_variant_count(2, 13, 0), 16);
        assert!(estimate_variant_count(0, 13, 1) >= 13);
    }

    #[test]
    fn test_would_exceed_limits() {
        assert!(would_exceed_limits(3, 13, 0, 50));
        assert!(!would_exceed_limits(2, 13, 0, 20));
    }

    #[test]
    fn test_validate_expansion_params() {
        assert!(validate_expansion_params(13, 13, 0, 0, Some(100)).is_ok());
        assert!(validate_expansion_params(20, 13, 0, 0, Some(100)).is_err());
        assert!(validate_expansion_params(13, 13, 8, 0, Some(100)).is_err());
        // Wildcard count is now real: 1 wildcard expands to 4 concrete strings at m=0.
        assert!(validate_expansion_params(13, 13, 0, 1, Some(2)).is_err());
    }

    #[test]
    fn exact_wildcard_plus_mutation_count_and_overflow_safety() {
        // Query ACGTN (1 N, 4 non-N) m=1: non-N choices = 1 + 4*3 = 13, wildcard expands x4 -> 52.
        let q = FuzzyQuery::new("ACGTN", 5, 1);
        let vars = generate_exact_variants(&q).unwrap();
        assert_eq!(vars.len(), 52);
        assert_eq!(exact_query_variant_count(&q), 52);
        for (s, eff) in &vars {
            assert_eq!(s.len(), 5);
            assert!(!s.contains('N'));
            // Non-N positions differ in exactly `eff` positions.
            let real_eff = s
                .as_bytes()
                .iter()
                .zip(b"ACGTN".iter())
                .filter(|(a, b)| **b != b'N' && a != b)
                .count();
            assert_eq!(real_eff, *eff);
            assert!(*eff <= 1);
        }
        // Huge count saturates cleanly without overflowing/panicking.
        assert_eq!(exact_variant_count_parts(1000, 1000, 1000), usize::MAX);
    }
}
