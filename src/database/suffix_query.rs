//! Suffix and wildcard library queries on `RKDatabase`.
//!
//! Uses the shared [`PatternAst`] predicate over borrowed `database.entries` slices
//! (no `all_kmers()` clones, no dead variant/exact stubs) so suffix, scattered `N`
//! and exact lookups all return exact result sets and populated `total_matches`.

use std::time::Instant;

use crate::database::format::RKDatabase;
use crate::database::pattern::PatternAst;
use crate::error::{ProcessingError, ProcessingResult};
use crate::kmer::encoding::decode_kmer_u128;

/// Result of a suffix query
#[derive(Debug, Clone)]
pub struct SuffixQueryResult {
    pub matches: Vec<(String, u64)>,
    pub total_matches: usize,
    pub suffix: String,
    pub query_time_ms: u64,
}

/// Extract all k-mers that end with the given suffix (case-insensitive).
pub fn extract_kmers_by_suffix(
    database: &RKDatabase,
    suffix: &str,
) -> ProcessingResult<SuffixQueryResult> {
    let start_time = Instant::now();
    if suffix.is_empty() {
        return Err(crate::error::KmerError::InvalidParameters(
            "Suffix cannot be empty".to_string(),
        )
        .into());
    }
    if !suffix
        .chars()
        .all(|c| matches!(c.to_ascii_uppercase(), 'A' | 'T' | 'C' | 'G'))
    {
        return Err(crate::error::KmerError::InvalidParameters(format!(
            "Suffix contains invalid characters: {}",
            suffix
        ))
        .into());
    }

    let suffix_upper = suffix.to_ascii_uppercase();
    let kmer_size = database.kmer_size();
    if suffix_upper.len() > kmer_size {
        return Err(crate::error::KmerError::InvalidParameters(format!(
            "Suffix length ({}) must not exceed k-mer size ({})",
            suffix_upper.len(),
            kmer_size
        ))
        .into());
    }

    // Coarse prefix `ACGT` repeated for non-suffix positions is wide, so scan borrowed entries directly.
    let mut matches = Vec::new();
    for entry in &database.entries {
        let decoded = decode_kmer_u128(entry.kmer, kmer_size);
        if decoded.ends_with(&suffix_upper) {
            matches.push((decoded, u64::from(entry.count)));
        }
    }
    matches.sort_by(|a, b| a.0.cmp(&b.0));
    let total_matches = matches.len();

    Ok(SuffixQueryResult {
        matches,
        total_matches,
        suffix: suffix_upper,
        query_time_ms: start_time.elapsed().as_millis() as u64,
    })
}

/// Result of smart wildcard query
#[derive(Debug, Clone)]
pub struct SmartWildcardResult {
    pub matches: Vec<(String, u64)>,
    pub strategy_used: QueryStrategy,
    pub total_matches: usize,
    pub pattern: String,
    pub query_time_ms: u64,
}

/// Query strategy types (descriptive metadata; all strategies execute exact matching).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StrategyType {
    PrefixMatching,
    SuffixMatching,
    HybridMatching,
    VariantGeneration,
}

/// Query strategy information
#[derive(Debug, Clone)]
pub struct QueryStrategy {
    pub strategy_type: StrategyType,
    pub efficiency_rating: String,
    pub description: String,
    pub estimated_variants: usize,
}

fn min_pos(positions: &[usize]) -> usize {
    positions.iter().min().copied().unwrap_or(0)
}

fn max_pos(positions: &[usize]) -> usize {
    positions.iter().max().copied().unwrap_or(0)
}

fn decide_query_strategy(
    pattern: &str,
    n_positions: &[usize],
    total_variants: usize,
) -> ProcessingResult<QueryStrategy> {
    let n_count = n_positions.len();
    let pattern_len = pattern.len();

    if total_variants <= 16 {
        return Ok(QueryStrategy {
            strategy_type: StrategyType::VariantGeneration,
            efficiency_rating: "⭐⭐⭐".to_string(),
            description: format!("Small variant count ({}) acceptable", total_variants),
            estimated_variants: total_variants,
        });
    }

    let start_n = min_pos(n_positions);
    let end_n = max_pos(n_positions);

    if start_n == pattern_len - n_count {
        let prefix = &pattern[..start_n];
        return Ok(QueryStrategy {
            strategy_type: StrategyType::PrefixMatching,
            efficiency_rating: "⭐⭐⭐⭐⭐".to_string(),
            description: format!("N at end, use prefix matching: '{}'", prefix),
            estimated_variants: 0,
        });
    }

    if end_n == n_count - 1 {
        let suffix = &pattern[n_count..];
        return Ok(QueryStrategy {
            strategy_type: StrategyType::SuffixMatching,
            efficiency_rating: "⭐⭐⭐⭐⭐".to_string(),
            description: format!("N at start, use suffix matching: '{}'", suffix),
            estimated_variants: 0,
        });
    }

    if start_n > 0 && end_n < pattern_len - 1 {
        let prefix = &pattern[..start_n];
        let suffix = &pattern[end_n + 1..];
        return Ok(QueryStrategy {
            strategy_type: StrategyType::HybridMatching,
            efficiency_rating: "⭐⭐⭐⭐".to_string(),
            description: format!(
                "N in middle, hybrid: prefix='{}' suffix='{}'",
                prefix, suffix
            ),
            estimated_variants: 0,
        });
    }

    Ok(QueryStrategy {
        strategy_type: StrategyType::VariantGeneration,
        efficiency_rating: "⭐⭐".to_string(),
        description: format!(
            "N scattered, variant generation required ({} variants)",
            total_variants
        ),
        estimated_variants: total_variants,
    })
}

/// Smart wildcard or exact query. Exact ACGT strings of length `k` perform a direct
/// binary/linear exact DB lookup; wildcard/brace patterns use exact `PatternAst` scan.
pub fn smart_wildcard_query(
    database: &RKDatabase,
    pattern: &str,
) -> ProcessingResult<SmartWildcardResult> {
    let start_time = Instant::now();
    let ast = PatternAst::compile(pattern)?;
    let kmer_size = database.kmer_size();
    let pattern_upper = ast.expanded.clone();

    if ast.len() != kmer_size {
        return Err(ProcessingError::invalid_input(format!(
            "Pattern length ({}) does not match database k-mer size ({})",
            ast.len(),
            kmer_size
        )));
    }

    let n_positions = ast.wildcard_positions.clone();
    if n_positions.is_empty() {
        let matches: Vec<(String, u64)> = match database.query_kmer(&pattern_upper) {
            Some(c) => vec![(pattern_upper.clone(), c)],
            None => Vec::new(),
        };
        let total_matches = matches.len();
        return Ok(SmartWildcardResult {
            matches,
            strategy_used: QueryStrategy {
                strategy_type: StrategyType::VariantGeneration,
                efficiency_rating: "⭐⭐⭐⭐⭐".to_string(),
                description: "Exact match query".to_string(),
                estimated_variants: 1,
            },
            total_matches,
            pattern: pattern_upper,
            query_time_ms: start_time.elapsed().as_millis() as u64,
        });
    }

    let n_count = n_positions.len();
    let total_variants = 4usize.checked_pow(n_count as u32).unwrap_or(usize::MAX);
    let strategy = decide_query_strategy(&pattern_upper, &n_positions, total_variants)?;

    let mut matches: Vec<(String, u64)> = Vec::new();
    for entry in &database.entries {
        let decoded = decode_kmer_u128(entry.kmer, kmer_size);
        if ast.matches(&decoded) {
            matches.push((decoded, u64::from(entry.count)));
        }
    }
    matches.sort_by(|a, b| a.0.cmp(&b.0));
    let total_matches = matches.len();

    Ok(SmartWildcardResult {
        matches,
        strategy_used: strategy,
        total_matches,
        pattern: pattern_upper,
        query_time_ms: start_time.elapsed().as_millis() as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kmer::encoding::encode_kmer_u128;
    use std::collections::HashMap;

    fn make_db() -> RKDatabase {
        let pairs = vec![
            (encode_kmer_u128("AAATTT").unwrap(), 10),
            (encode_kmer_u128("AATTTT").unwrap(), 20),
            (encode_kmer_u128("AATGTT").unwrap(), 30),
            (encode_kmer_u128("ATGTTA").unwrap(), 40),
        ];
        RKDatabase::from_kmer_pairs(pairs, 6, false, true).unwrap()
    }

    #[test]
    fn test_strategy_decision() {
        let pattern = "AAAANNN";
        let n_positions = vec![4, 5, 6];
        let strategy = decide_query_strategy(pattern, &n_positions, 64).unwrap();
        match strategy.strategy_type {
            StrategyType::PrefixMatching => assert!(strategy.description.contains("AAAA")),
            _ => panic!("Expected prefix matching for AAAANNN"),
        }

        let pattern = "NNNAAA";
        let n_positions = vec![0, 1, 2];
        let strategy = decide_query_strategy(pattern, &n_positions, 64).unwrap();
        match strategy.strategy_type {
            StrategyType::SuffixMatching => assert!(strategy.description.contains("AAA")),
            _ => panic!("Expected suffix matching for NNNAAA"),
        }
    }

    #[test]
    fn suffix_exact_and_scattered_wildcards_are_real() {
        let db = make_db();
        let suf = extract_kmers_by_suffix(&db, "TTT").unwrap();
        assert_eq!(suf.total_matches, 2);
        assert_eq!(suf.total_matches, suf.matches.len());

        // Exact no-N lookup returns present key with its count and misses absent key.
        let ex = smart_wildcard_query(&db, "AAATTT").unwrap();
        assert_eq!(ex.matches, vec![("AAATTT".to_string(), 10)]);
        assert_eq!(ex.total_matches, 1);
        let miss2 = smart_wildcard_query(&db, "CCCCCC").unwrap();
        assert!(miss2.matches.is_empty());
        assert_eq!(miss2.total_matches, 0);

        // Wildcard at position 2 (index 3 is 'T' in both AAATTT and AATTTT).
        let res = smart_wildcard_query(&db, "AANTTT").unwrap();
        let got: HashMap<String, u64> = res.matches.into_iter().collect();
        assert_eq!(
            got,
            HashMap::from([("AAATTT".to_string(), 10), ("AATTTT".to_string(), 20)])
        );
        assert_eq!(res.total_matches, 2);
    }
}
