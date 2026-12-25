//! Optimized prefix and wildcard/hybrid pattern extraction on `RKDatabase`.
//!
//! Uses direct borrowed slices of `database.entries` (never clones `all_kmers()`),
//! Lemire/2-bit lexicographic prefix ranges with inclusive upper bounds, binary
//! partition-point interval location on sorted databases, and exact `PatternAst`
//! predicate filtering so sorted and unsorted databases return identical sets.

use std::ops::Bound;
use std::time::Instant;

use crate::database::format::RKDatabase;
use crate::database::pattern::PatternAst;
use crate::error::{ProcessingError, ProcessingResult};
use crate::kmer::encoding::{decode_kmer_u128, encode_kmer_u128};

/// Result of optimized prefix query
#[derive(Debug, Clone)]
pub struct OptimizedPrefixResult {
    /// List of matching k-mers with their counts
    pub matches: Vec<(String, u64)>,
    /// Memory block information for performance analysis
    pub memory_block: MemoryBlockInfo,
    /// Total number of matches found
    pub total_matches: usize,
    /// Query execution time in milliseconds
    pub query_time_ms: u64,
}

/// Memory block information
#[derive(Debug, Clone)]
pub struct MemoryBlockInfo {
    /// Start index in the sorted array
    pub start_index: usize,
    /// End index (exclusive) in the sorted array
    pub end_index: usize,
    /// Number of k-mers in the memory block
    pub block_size: usize,
    /// Whether the database is sorted
    pub is_sorted: bool,
}

/// Find first entry index with encoded k-mer >= target.
fn find_first_kmer_ge(kmers: &[crate::database::format::KmerEntry], target: u128) -> usize {
    kmers.partition_point(|e| e.kmer < target)
}

/// Find first entry index with encoded k-mer > target (fixed off-by-one on exact match).
fn find_first_kmer_gt(kmers: &[crate::database::format::KmerEntry], target: u128) -> usize {
    match kmers.binary_search_by_key(&target, |e| e.kmer) {
        Ok(idx) => idx + 1,
        Err(idx) => idx,
    }
}

/// Encode a pure fixed prefix into inclusive `(start, end)` numeric k-mer bounds.
pub(crate) fn encode_prefix_to_range(
    prefix: &str,
    kmer_size: usize,
) -> ProcessingResult<(u128, u128)> {
    if prefix.len() > kmer_size || prefix.is_empty() {
        return Err(ProcessingError::invalid_input(format!(
            "Prefix length {} must be in 1..={} for range encoding",
            prefix.len(),
            kmer_size
        )));
    }
    let prefix_encoded = encode_kmer_u128(prefix)
        .map_err(|e| ProcessingError::invalid_input(format!("Failed to encode prefix: {}", e)))?;
    let remaining_bits = (kmer_size - prefix.len()) * 2;
    if remaining_bits == 0 {
        return Ok((prefix_encoded, prefix_encoded));
    }
    if remaining_bits >= 128 {
        return Err(ProcessingError::invalid_input("Prefix shift out of range"));
    }
    let range_start = prefix_encoded << remaining_bits;
    let max_suffix = (1u128 << remaining_bits) - 1;
    Ok((range_start, range_start | max_suffix))
}

struct PatternScanOutcome {
    matches: Vec<(String, u64)>,
    start_idx: usize,
    end_idx: usize,
    is_sorted: bool,
}

/// Scan entries in coarse interval bounds and filter with exact pattern predicate.
fn scan_entries_pattern(
    database: &RKDatabase,
    ast: &PatternAst,
) -> ProcessingResult<PatternScanOutcome> {
    let entries = &database.entries;
    let kmer_size = database.kmer_size();
    let is_sorted = database.header.sorted;

    let (lo_bound, hi_bound) = ast.coarse_interval(kmer_size)?;
    let (start_idx, end_idx) = if is_sorted {
        let lo_idx = match lo_bound {
            Bound::Unbounded => 0,
            Bound::Included(v) => find_first_kmer_ge(entries, v),
            Bound::Excluded(v) => find_first_kmer_gt(entries, v),
        };
        let hi_idx = match hi_bound {
            Bound::Unbounded => entries.len(),
            Bound::Included(v) => match entries.binary_search_by_key(&v, |e| e.kmer) {
                Ok(i) => i + 1,
                Err(i) => i,
            },
            Bound::Excluded(v) => find_first_kmer_ge(entries, v),
        };
        let lo_c = lo_idx.min(entries.len());
        let hi_c = hi_idx.min(entries.len()).max(lo_c);
        (lo_c, hi_c)
    } else {
        (0, entries.len())
    };

    let mut matches = Vec::new();
    for entry in &entries[start_idx..end_idx] {
        let decoded = decode_kmer_u128(entry.kmer, kmer_size);
        if ast.matches(&decoded) {
            matches.push((decoded, u64::from(entry.count)));
        }
    }
    if !is_sorted {
        matches.sort_by(|a, b| a.0.cmp(&b.0));
    }

    Ok(PatternScanOutcome {
        matches,
        start_idx,
        end_idx,
        is_sorted,
    })
}

/// Optimized prefix extraction for sorted databases (and exact linear fallback on unsorted).
pub fn extract_prefix_optimized(
    database: &RKDatabase,
    prefix: &str,
) -> ProcessingResult<OptimizedPrefixResult> {
    let start_time = Instant::now();
    let kmer_size = database.kmer_size();
    let prefix_upper = prefix.trim().to_ascii_uppercase();
    let is_sorted = database.header.sorted;

    if prefix_upper.is_empty() || prefix_upper.len() > kmer_size {
        return Ok(OptimizedPrefixResult {
            matches: vec![],
            memory_block: MemoryBlockInfo {
                start_index: 0,
                end_index: if is_sorted { 0 } else { database.entries.len() },
                block_size: if is_sorted { 0 } else { database.entries.len() },
                is_sorted,
            },
            total_matches: 0,
            query_time_ms: start_time.elapsed().as_millis() as u64,
        });
    }

    if !prefix_upper
        .bytes()
        .all(|b| matches!(b, b'A' | b'C' | b'G' | b'T'))
    {
        return Err(ProcessingError::invalid_input(format!(
            "Prefix contains non-ACGT characters: '{}'",
            prefix
        )));
    }

    let (range_start, range_end) = encode_prefix_to_range(&prefix_upper, kmer_size)?;
    let entries = &database.entries;
    let (start_idx, end_idx) = if is_sorted {
        let s = find_first_kmer_ge(entries, range_start);
        let e = match entries.binary_search_by_key(&range_end, |entry| entry.kmer) {
            Ok(i) => i + 1,
            Err(i) => i,
        };
        (s, e.max(s))
    } else {
        (0, entries.len())
    };

    let mut matches = Vec::new();
    for entry in &entries[start_idx..end_idx] {
        let decoded = decode_kmer_u128(entry.kmer, kmer_size);
        if decoded.starts_with(&prefix_upper) {
            matches.push((decoded, u64::from(entry.count)));
        }
    }
    if !is_sorted {
        matches.sort_by(|a, b| a.0.cmp(&b.0));
    }
    let total_matches = matches.len();

    Ok(OptimizedPrefixResult {
        matches,
        memory_block: MemoryBlockInfo {
            start_index: start_idx,
            end_index: end_idx,
            block_size: end_idx - start_idx,
            is_sorted,
        },
        total_matches,
        query_time_ms: start_time.elapsed().as_millis() as u64,
    })
}

/// Extract wildcard pattern matches using `PatternAst` exact predicate and coarse ranges.
pub fn extract_pattern_optimized(
    database: &RKDatabase,
    ast: &PatternAst,
) -> ProcessingResult<OptimizedPrefixResult> {
    let start_time = Instant::now();
    if ast.len() != database.kmer_size() {
        return Err(ProcessingError::invalid_input(format!(
            "Pattern length ({}) does not match database k-mer size ({})",
            ast.len(),
            database.kmer_size()
        )));
    }

    let PatternScanOutcome {
        mut matches,
        start_idx,
        end_idx,
        is_sorted,
    } = scan_entries_pattern(database, ast)?;
    matches.sort_by(|a, b| a.0.cmp(&b.0));
    let total_matches = matches.len();
    Ok(OptimizedPrefixResult {
        matches,
        memory_block: MemoryBlockInfo {
            start_index: start_idx,
            end_index: end_idx,
            block_size: end_idx - start_idx,
            is_sorted,
        },
        total_matches,
        query_time_ms: start_time.elapsed().as_millis() as u64,
    })
}

/// Backward-compatible hybrid extraction entry point (`pattern` expanded `ACGTN` string).
pub fn extract_hybrid_optimized(
    database: &RKDatabase,
    pattern: &str,
    _n_positions: &[usize],
) -> ProcessingResult<OptimizedPrefixResult> {
    let ast = PatternAst::compile(pattern)?;
    extract_pattern_optimized(database, &ast)
}

/// Parsed hybrid pattern (kept for public API compatibility with PyO3 helpers).
pub struct HybridPattern {
    pub prefix: String,
    pub suffix: String,
    pub n_count: usize,
    pub total_length: usize,
    pub n_positions: Vec<usize>,
}

/// Parse pattern supporting multiple `{N}`/`{Nm}` groups, bare `N`, or pure prefix.
pub fn parse_hybrid_pattern(pattern: &str) -> ProcessingResult<HybridPattern> {
    let ast = PatternAst::compile(pattern)?;
    Ok(HybridPattern {
        prefix: ast.prefix.clone(),
        suffix: ast.suffix.clone(),
        n_count: ast.wildcard_positions.len(),
        total_length: ast.len(),
        n_positions: ast.wildcard_positions,
    })
}

/// Extract k-mers matching pattern (pure prefix for wildcard-free patterns, else full AST).
pub fn extract_hybrid_by_pattern(
    database: &RKDatabase,
    pattern: &str,
) -> ProcessingResult<OptimizedPrefixResult> {
    let ast = PatternAst::compile(pattern)?;
    if ast.wildcard_positions.is_empty() {
        if ast.len() == database.kmer_size() {
            // Full-length exact ACGT string: query exact key via prefix scan (same result).
            return extract_prefix_optimized(database, &ast.expanded);
        }
        return extract_prefix_optimized(database, &ast.expanded);
    }
    extract_pattern_optimized(database, &ast)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn fixture_db(sorted: bool) -> RKDatabase {
        let raw = [
            ("AAATTT", 10u32),
            ("AATTTT", 20),
            ("AATGTT", 30),
            ("CAAAAA", 40),
            ("ATTTTT", 50),
            ("ATCGTT", 60),
            ("ATGTTA", 70),
        ];
        let pairs: Vec<(u128, u32)> = raw
            .iter()
            .map(|&(s, c)| (encode_kmer_u128(s).unwrap(), c))
            .collect();
        RKDatabase::from_kmer_pairs(pairs, 6, false, sorted).unwrap()
    }

    fn map_of(res: &OptimizedPrefixResult) -> HashMap<String, u64> {
        res.matches.iter().cloned().collect()
    }

    #[test]
    fn find_first_gt_includes_exact_upper_bound() {
        let db = fixture_db(true);
        let end_code = encode_kmer_u128("AATTTT").unwrap();
        let idx = find_first_kmer_gt(&db.entries, end_code);
        // Key AATTTT must be included in slice [..idx]!
        assert!(idx > 0 && db.entries[idx - 1].kmer == end_code);
        let ge = find_first_kmer_ge(&db.entries, end_code);
        assert_eq!(ge + 1, idx);
    }

    #[test]
    fn hybrid_patterns_match_sorted_and_unsorted_identically() {
        let sdb = fixture_db(true);
        let udb = fixture_db(false);
        for pat in [
            "AA{N2}TT",
            "A{N5}",
            "A{N2}T{N2}",
            "AAA{N}C{N}",
            "AANNTT",
            "ATTTTT",
        ] {
            let rs = extract_hybrid_by_pattern(&sdb, pat).unwrap();
            let ru = extract_hybrid_by_pattern(&udb, pat).unwrap();
            assert_eq!(rs.matches, ru.matches, "sorted vs unsorted for {}", pat);
            assert_eq!(rs.total_matches, rs.matches.len());
        }

        assert_eq!(
            map_of(&extract_hybrid_by_pattern(&sdb, "AA{N2}TT").unwrap()),
            HashMap::from([
                ("AAATTT".to_string(), 10),
                ("AATTTT".to_string(), 20),
                ("AATGTT".to_string(), 30),
            ])
        );
        let oracle_nc1: HashMap<String, u64> = sdb
            .entries
            .iter()
            .map(|e| (decode_kmer_u128(e.kmer, 6), u64::from(e.count)))
            .filter(|(s, _)| s.as_bytes()[0] == b'A' && s.as_bytes()[3] == b'T')
            .collect();
        assert_eq!(
            oracle_nc1.len(),
            4,
            "fixture must exercise 4 distinct non-contiguous wildcard hits"
        );
        assert_eq!(
            map_of(&extract_hybrid_by_pattern(&sdb, "A{N2}T{N2}").unwrap()),
            oracle_nc1
        );
    }

    #[test]
    fn prefix_bounds_and_brute_force_equivalence() {
        let sdb = fixture_db(true);
        let r = extract_prefix_optimized(&sdb, "AA").unwrap();
        assert_eq!(r.total_matches, 3);
        assert_eq!(map_of(&r)["AATTTT"], 20);

        // Brute-force cross-check over all DB entries.
        for pat in ["A{N}T{N}N{N}", "NNTTAA", "AAA", "T{N2}TTA"] {
            let ast = PatternAst::compile(pat).unwrap();
            if ast.len() != 6 {
                continue;
            }
            let res = extract_pattern_optimized(&sdb, &ast).unwrap();
            let brute: HashMap<String, u64> = sdb
                .entries
                .iter()
                .map(|e| (decode_kmer_u128(e.kmer, 6), u64::from(e.count)))
                .filter(|(s, _)| {
                    s.as_bytes()
                        .iter()
                        .zip(ast.expanded.as_bytes())
                        .all(|(a, b)| *b == b'N' || a == b)
                })
                .collect();
            assert_eq!(map_of(&res), brute, "brute-force mismatch for {}", pat);
        }
    }
}
