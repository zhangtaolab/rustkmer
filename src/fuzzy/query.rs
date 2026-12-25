//! Core fuzzy query engine and types
//!
//! This module defines the main data structures and engine for executing fuzzy queries
//! against k-mer databases.

use crate::database::format::RKDatabase;
use crate::fuzzy::{constants, expansion, FuzzyError, FuzzyResult, PerformanceMetrics};
pub type FuzzyQueryResult<T> = Result<T, crate::fuzzy::FuzzyError>;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::time::Instant;

/// Configuration for position-specific mutation limits
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PositionMutationConfig {
    /// Multiple position groups with independent limits
    pub groups: Vec<PositionMutationGroup>,
    /// Global mutation limit across all groups (optional)
    pub global_max_mutations: Option<usize>,
}

/// A single group of positions with shared mutation limits
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PositionMutationGroup {
    /// Positions where mutations are allowed (0-based, sorted, unique)
    pub positions: Vec<usize>,
    /// Maximum number of mutations allowed in this group
    pub max_mutations: usize,
    /// Optional group name for debugging/logging
    #[serde(skip)]
    pub group_name: Option<String>,
}

impl PositionMutationConfig {
    /// Parse from string format like "3,4,5:2;6,7:1" or "4-7:1;10,12:2"
    pub fn parse(input: &str) -> FuzzyResult<Self> {
        let mut config = PositionMutationConfig::default();

        if input.trim().is_empty() {
            return Ok(config);
        }

        for (group_idx, group_str) in input.split(';').enumerate() {
            let group_str = group_str.trim();
            if group_str.is_empty() {
                continue;
            }

            let (positions_str, limit_str) = group_str.split_once(':').ok_or_else(|| {
                FuzzyError::InvalidParameters(format!(
                    "Invalid group format '{}', expected 'positions:limit'",
                    group_str
                ))
            })?;

            let mut positions = Vec::new();

            for s in positions_str.split(',') {
                let trimmed = s.trim();
                if trimmed.is_empty() {
                    return Err(FuzzyError::InvalidParameters(format!(
                        "Group '{}': empty position specified",
                        group_str
                    )));
                }

                // Check if it's a range like "4-7"
                if let Some((start_str, end_str)) = trimmed.split_once('-') {
                    if let (Ok(start), Ok(end)) =
                        (start_str.parse::<usize>(), end_str.parse::<usize>())
                    {
                        if start <= end {
                            positions.extend(start..=end);
                            continue;
                        }
                    }
                    // Invalid range format
                    return Err(FuzzyError::InvalidParameters(format!(
                        "Group '{}': invalid range format '{}'",
                        group_str, trimmed
                    )));
                }

                // Single position parsing
                if let Ok(pos) = trimmed.parse::<usize>() {
                    positions.push(pos);
                } else {
                    return Err(FuzzyError::InvalidParameters(format!(
                        "Group '{}': invalid position '{}'",
                        group_str, trimmed
                    )));
                }
            }

            // Validate that we have at least one position
            if positions.is_empty() {
                return Err(FuzzyError::InvalidParameters(format!(
                    "Group '{}': no valid positions specified",
                    group_str
                )));
            }

            let max_mutations: usize = limit_str.trim().parse().map_err(|_| {
                FuzzyError::InvalidParameters(format!(
                    "Invalid mutation limit '{}'",
                    limit_str.trim()
                ))
            })?;

            config.groups.push(PositionMutationGroup {
                positions,
                max_mutations,
                group_name: Some(format!("group_{}", group_idx)),
            });
        }

        Ok(config)
    }

    /// Validate all groups
    pub fn validate(&self, sequence_length: usize) -> FuzzyResult<()> {
        let mut all_positions = HashSet::new();

        for (idx, group) in self.groups.iter().enumerate() {
            // Validate positions are within bounds
            for &pos in &group.positions {
                if pos >= sequence_length {
                    return Err(FuzzyError::InvalidParameters(format!(
                        "Group {}: Position {} exceeds sequence length {} (valid: 0-{})",
                        idx,
                        pos,
                        sequence_length,
                        sequence_length - 1
                    )));
                }
            }

            // Check for overlap with previous groups
            for &pos in &group.positions {
                if !all_positions.insert(pos) {
                    return Err(FuzzyError::InvalidParameters(format!(
                        "Group {}: Position {} already used in another group",
                        idx, pos
                    )));
                }
            }

            // Validate mutation limit
            if group.max_mutations > group.positions.len() {
                return Err(FuzzyError::InvalidParameters(format!(
                    "Group {}: Max mutations ({}) cannot exceed number of positions ({})",
                    idx,
                    group.max_mutations,
                    group.positions.len()
                )));
            }
        }

        Ok(())
    }
}

/// Main fuzzy query configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FuzzyQuery {
    /// The input query string (may contain 'N' wildcards)
    pub query_string: String,

    /// Target k-mer size for the database
    pub kmer_size: usize,

    /// Maximum allowed Hamming distance for mutations
    pub mutation_tolerance: usize,

    /// Maximum number of variants to generate (combinatorial explosion protection)
    pub max_variants: Option<usize>,

    /// Whether to enable parallel processing (deprecated - always uses sequential processing)
    pub enable_parallel: bool,

    /// Batch size for processing variants
    pub batch_size: usize,

    /// Position-specific mutation constraints (optional)
    pub position_mutations: Option<PositionMutationConfig>,
}

impl FuzzyQuery {
    /// Create a new fuzzy query with default parameters
    pub fn new(query_string: &str, kmer_size: usize, mutation_tolerance: usize) -> Self {
        Self {
            query_string: query_string.to_ascii_uppercase(),
            kmer_size,
            mutation_tolerance,
            max_variants: Some(constants::DEFAULT_MAX_VARIANTS),
            enable_parallel: false, // Always sequential processing
            batch_size: constants::DEFAULT_BATCH_SIZE,
            position_mutations: None,
        }
    }

    /// Create a fuzzy query with custom parameters
    pub fn with_params(
        query_string: &str,
        kmer_size: usize,
        mutation_tolerance: usize,
        max_variants: Option<usize>,
        _enable_parallel: bool, // Ignored - always uses sequential processing
        batch_size: usize,
    ) -> Self {
        Self {
            query_string: query_string.to_ascii_uppercase(),
            kmer_size,
            mutation_tolerance,
            max_variants,
            enable_parallel: false, // Always sequential processing
            batch_size,
            position_mutations: None,
        }
    }

    /// Create a fuzzy query with position mutation constraints
    pub fn with_position_mutations(
        query_string: &str,
        kmer_size: usize,
        mutation_tolerance: usize,
        max_variants: Option<usize>,
        _enable_parallel: bool, // Ignored - always uses sequential processing
        batch_size: usize,
        position_mutations: Option<PositionMutationConfig>,
    ) -> Self {
        Self {
            query_string: query_string.to_ascii_uppercase(),
            kmer_size,
            mutation_tolerance,
            max_variants,
            enable_parallel: false, // Always sequential processing
            batch_size,
            position_mutations,
        }
    }

    /// Validate the query parameters
    pub fn validate(&self) -> FuzzyResult<()> {
        // Validate query string characters
        if !self
            .query_string
            .chars()
            .all(|c| matches!(c, 'A' | 'T' | 'C' | 'G' | 'N'))
        {
            return Err(FuzzyError::InvalidQuery(
                "Query contains invalid characters (only A,T,C,G,N allowed)".to_string(),
            ));
        }

        // Validate query string length
        if self.query_string.is_empty() {
            return Err(FuzzyError::InvalidQuery(
                "Query string cannot be empty".to_string(),
            ));
        }

        if self.query_string.len() > 1000 {
            return Err(FuzzyError::InvalidQuery(
                "Query string too long (max 1000 characters)".to_string(),
            ));
        }

        // Validate k-mer size
        if self.kmer_size == 0 {
            return Err(FuzzyError::InvalidParameters(
                "k-mer size must be > 0".to_string(),
            ));
        }

        // Validate mutation tolerance (only if not using position mutations)
        if self.position_mutations.is_none()
            && self.mutation_tolerance
                > (self.kmer_size as f64 * constants::MAX_MUTATION_RATIO) as usize
        {
            return Err(FuzzyError::InvalidParameters(
                "Mutation tolerance too high (max k/2)".to_string(),
            ));
        }

        // Validate batch size
        if self.batch_size == 0 {
            return Err(FuzzyError::InvalidParameters(
                "Batch size must be > 0".to_string(),
            ));
        }

        // Validate position mutations if specified
        if let Some(ref position_config) = self.position_mutations {
            position_config.validate(self.query_string.len())?;
        }

        Ok(())
    }
}

/// Represents the aggregated result from fuzzy query operations
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FuzzyQueryResultData {
    /// Number of unique matching database keys (distinct from `total_count` sum).
    pub total_matches: usize,

    /// Total sum of counts of matching k-mers in the database
    pub total_count: u64,

    /// Individual matches with their counts and query metadata
    pub individual_matches: Vec<KmerMatch>,

    /// Query metadata and performance information
    pub query_metadata: QueryMetadata,

    /// Success/failure status
    pub status: QueryStatus,
}

/// Represents an individual k-mer match
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KmerMatch {
    /// The matching k-mer sequence
    pub sequence: String,

    /// Count of this k-mer in the database
    pub count: u64,

    /// How this match relates to the original query
    pub match_type: MatchType,

    /// Literal position difference count between `sequence` and uppercase query (including N positions; always `Some`)
    pub hamming_distance: Option<usize>,

    /// Non-N substitution count (mutation tolerance threshold criterion)
    pub effective_mutations: usize,
}

/// Types of matches that can occur during fuzzy querying
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MatchType {
    /// Exact match to original query (`sequence == query_upper` and no query `N`)
    Exact,
    /// Wildcard match (`effective_mutations == 0` with query N, or canonical fold with 0 non-N substitutions)
    Wildcard,
    /// Substitution match (non-N position substitutions > 0)
    Substitution,
}

/// Metadata about the query execution
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueryMetadata {
    /// Original query parameters
    pub query_params: FuzzyQuery,

    /// Number of variants generated and queried
    pub variants_generated: usize,

    /// Total query execution time in milliseconds
    pub query_time_ms: u64,

    /// Database size (number of k-mers)
    pub database_size: Option<u64>,

    /// Measured heap capacity footprint of variant and lookup buffers in MiB
    pub memory_usage_mb: Option<f64>,

    /// Measured variant generation stage time in milliseconds
    pub expansion_time_ms: f64,
    /// Measured database lookup stage time in milliseconds
    pub db_query_time_ms: f64,
    /// Measured aggregation/dedup stage time in milliseconds
    pub aggregation_time_ms: f64,
}

/// Query execution status
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum QueryStatus {
    /// Query completed successfully
    Success,

    /// Query failed due to combinatorial explosion
    CombinatorialExplosion,

    /// Query failed due to invalid parameters
    InvalidParameters,

    /// Query failed due to database error
    DatabaseError,

    /// Query cancelled by user
    Cancelled,
}

/// Run database lookups over `keys` in real batches of size `batch_size`, invoking
/// `query_chunk` once per chunk (so batching changes real DB round call boundaries).
pub(crate) fn batched_lookup<F>(
    keys: &[String],
    batch_size: usize,
    mut query_chunk: F,
) -> Vec<Option<u64>>
where
    F: FnMut(&[String]) -> Vec<Option<u64>>,
{
    assert!(batch_size > 0, "batch_size validated > 0 before lookup");
    let mut out = Vec::with_capacity(keys.len());
    for chunk in keys.chunks(batch_size) {
        out.extend(query_chunk(chunk));
    }
    out
}

/// Canonical representative of a concrete ACGT string: `min(s, revcomp(s))`.
/// Lexicographic `min` on equal-length ACGT strings equals numeric 2-bit minimum
/// (`A<C<G<T`), matching canonical count database representatives.
pub fn canonical_representative(s: &str) -> String {
    let rc = reverse_complement_ascii(s);
    if rc.as_str() < s {
        rc
    } else {
        s.to_string()
    }
}

/// Reverse complement of an ASCII DNA string.
pub fn reverse_complement_ascii(s: &str) -> String {
    s.bytes()
        .rev()
        .map(|b| match b {
            b'A' => 'T',
            b'T' => 'A',
            b'C' => 'G',
            b'G' => 'C',
            other => other as char,
        })
        .collect()
}

/// Literal position difference count between two equal-length strings (includes `N` positions).
pub fn literal_hamming(a: &str, b: &str) -> usize {
    a.as_bytes()
        .iter()
        .zip(b.as_bytes().iter())
        .filter(|(x, y)| x != y)
        .count()
}

/// Main fuzzy query engine
pub struct FuzzyQueryEngine {
    database: RKDatabase,
    batch_size: usize,
}

impl FuzzyQueryEngine {
    /// Create a new fuzzy query engine with the given database
    pub fn new(database: RKDatabase) -> Self {
        Self {
            database,
            batch_size: constants::DEFAULT_BATCH_SIZE,
        }
    }

    /// Set the DB variant lookup batch size (`> 0`; validated at execution time).
    pub fn with_batch_size(mut self, batch_size: usize) -> Self {
        self.batch_size = batch_size;
        self
    }

    /// Execute a fuzzy query with exact strand, canonical-dedup and match-type semantics:
    /// - Non-canonical DB: literal variants `u` only (never `revcomp`).
    /// - Canonical DB: variants mapped via `canon(u)` before lookup, deduplicated by
    ///   stored DB key `s = canon(u)`, keeping minimal `effective_mutations`.
    pub fn execute_query(&self, query: &FuzzyQuery) -> FuzzyQueryResult<FuzzyQueryResultData> {
        let overall_start = Instant::now();

        query.validate()?;
        if query.query_string.len() != query.kmer_size {
            return Err(FuzzyError::InvalidParameters(format!(
                "Query length {} does not match k-mer size {}",
                query.query_string.len(),
                query.kmer_size
            )));
        }

        // Stage 1: exact budget precheck + variant generation (Instant timed).
        let exp_start = Instant::now();
        let variants = expansion::generate_exact_variants(query)?;
        let variants_generated = variants.len();
        let expansion_time_ms = exp_start.elapsed().as_secs_f64() * 1000.0;

        let is_canonical = self.database.is_canonical();
        let query_upper = &query.query_string;
        let query_has_n = query_upper.contains('N');

        // Stage 2: map variants to DB lookup keys (canonical fold only on canonical DBs),
        // dedup lookups by stored key, then probe DB in real `self.batch_size` batches.
        if self.batch_size == 0 {
            return Err(FuzzyError::InvalidParameters(
                "Batch size must be > 0".to_string(),
            ));
        }
        let db_start = Instant::now();
        let mut best_eff_by_key: std::collections::HashMap<String, usize> =
            std::collections::HashMap::with_capacity(variants.len());
        for (variant, eff) in &variants {
            let lookup = if is_canonical {
                canonical_representative(variant)
            } else {
                variant.clone()
            };
            best_eff_by_key
                .entry(lookup)
                .and_modify(|e| *e = (*e).min(*eff))
                .or_insert(*eff);
        }
        let mut lookup_keys: Vec<String> = best_eff_by_key.keys().cloned().collect();
        lookup_keys.sort_unstable();

        let hit_options: Vec<Option<u64>> =
            batched_lookup(&lookup_keys, self.batch_size, |chunk| {
                chunk.iter().map(|k| self.database.query_kmer(k)).collect()
            });
        let db_query_time_ms = db_start.elapsed().as_secs_f64() * 1000.0;

        // Stage 3: build deduplicated match list with exact labels.
        let agg_start = Instant::now();
        let mut individual_matches: Vec<KmerMatch> = Vec::new();
        for (key, maybe_count) in lookup_keys.iter().zip(hit_options) {
            let Some(count) = maybe_count else {
                continue;
            };
            // `key` is the exact DB stored key on canonical DB (canonical rep stored in DB)
            // and exact literal DB key on non-canonical DB (queried literally).
            let eff = best_eff_by_key.get(key).copied().unwrap_or(0);
            let hd = literal_hamming(key, query_upper);
            let match_type = if key == query_upper && !query_has_n {
                MatchType::Exact
            } else if eff == 0 || query_has_n {
                MatchType::Wildcard
            } else {
                MatchType::Substitution
            };
            individual_matches.push(KmerMatch {
                sequence: key.clone(),
                count,
                match_type,
                hamming_distance: Some(hd),
                effective_mutations: eff,
            });
        }
        let total_matches = individual_matches.len();
        let total_count: u64 = individual_matches
            .iter()
            .fold(0u64, |acc, m| acc.saturating_add(m.count));
        let aggregation_time_ms = agg_start.elapsed().as_secs_f64() * 1000.0;

        let buffer_bytes: usize = variants
            .iter()
            .map(|(s, _)| s.capacity())
            .sum::<usize>()
            .saturating_add(lookup_keys.iter().map(|s| s.capacity()).sum::<usize>());

        Ok(FuzzyQueryResultData {
            total_matches,
            total_count,
            individual_matches,
            query_metadata: QueryMetadata {
                query_params: query.clone(),
                variants_generated,
                query_time_ms: overall_start.elapsed().as_millis() as u64,
                database_size: self.database.size(),
                memory_usage_mb: Some(buffer_bytes as f64 / 1_048_576.0),
                expansion_time_ms,
                db_query_time_ms,
                aggregation_time_ms,
            },
            status: QueryStatus::Success,
        })
    }

    /// Execute multiple queries in batch
    pub fn execute_batch(
        &self,
        queries: &[FuzzyQuery],
    ) -> FuzzyQueryResult<Vec<FuzzyQueryResultData>> {
        queries.iter().map(|q| self.execute_query(q)).collect()
    }

    /// Get performance metrics for the last query execution
    pub fn get_last_metrics(&self) -> Option<PerformanceMetrics> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_fuzzy_query_creation() {
        let query = FuzzyQuery::new("ATGCGATGCTAGCN", 13, 0);
        assert_eq!(query.query_string, "ATGCGATGCTAGCN");
        assert_eq!(query.kmer_size, 13);
        assert_eq!(query.mutation_tolerance, 0);
    }

    #[test]
    fn test_fuzzy_query_validation() {
        // Valid query
        let query = FuzzyQuery::new("ATGCGATGCTAGCN", 13, 0);
        assert!(query.validate().is_ok());

        // Invalid characters
        let query = FuzzyQuery::new("ATGCGXATGCTAGC", 13, 0);
        assert!(query.validate().is_err());

        // Empty query
        let query = FuzzyQuery::new("", 13, 0);
        assert!(query.validate().is_err());

        // Too many mutations
        let query = FuzzyQuery::new("ATGCGATGCTAGCN", 13, 10);
        assert!(query.validate().is_err());
    }

    #[test]
    fn test_kmer_match() {
        let kmer_match = KmerMatch {
            sequence: "ATGCGATGCTAGCA".to_string(),
            count: 5,
            match_type: MatchType::Wildcard,
            hamming_distance: Some(1),
            effective_mutations: 0,
        };

        assert_eq!(kmer_match.sequence, "ATGCGATGCTAGCA");
        assert_eq!(kmer_match.count, 5);
        let json = serde_json::to_value(&kmer_match).unwrap();
        assert_eq!(json["match_type"], serde_json::json!("Wildcard"));
        assert_eq!(json["hamming_distance"], serde_json::json!(1));
    }

    #[test]
    fn batch_size_drives_real_chunk_calls() {
        use std::cell::RefCell;
        let sizes = RefCell::new(Vec::new());
        let keys: Vec<String> = (0..10).map(|i| format!("K{}", i)).collect();
        let out = batched_lookup(&keys, 4, |chunk| {
            sizes.borrow_mut().push(chunk.len());
            chunk.iter().map(|_| Some(1)).collect()
        });
        assert_eq!(out.len(), 10);
        assert_eq!(&*sizes.borrow(), &vec![4usize, 4, 2]);
        assert!(sizes.borrow().len() > 1);
    }

    #[test]
    fn canonical_and_strand_semantics_on_synthetic_dbs() {
        use crate::database::format::RKDatabase;
        use crate::kmer::encoding::encode_kmer_u128;

        // Canonical DB storing only ACAGT (canonical rep of ACTGT).
        let cdb = RKDatabase::from_kmer_pairs(
            vec![(encode_kmer_u128("ACAGT").unwrap(), 1)],
            5,
            true,
            true,
        )
        .unwrap();
        let eng = FuzzyQueryEngine::new(cdb);
        let res = eng
            .execute_query(&FuzzyQuery::with_params(
                "ACAGT",
                5,
                1,
                Some(10_000),
                false,
                2,
            ))
            .unwrap();
        assert_eq!(res.total_matches, 1);
        assert_eq!(res.individual_matches.len(), 1);
        assert_eq!(res.individual_matches[0].sequence, "ACAGT");
        assert_eq!(res.total_count, 1);

        // Non-canonical DB with only TTTTT queried AAAAA at m=0 -> empty.
        let ncd = RKDatabase::from_kmer_pairs(
            vec![(encode_kmer_u128("TTTTT").unwrap(), 8)],
            5,
            false,
            true,
        )
        .unwrap();
        let neng = FuzzyQueryEngine::new(ncd);
        let m0 = neng
            .execute_query(&FuzzyQuery::with_params(
                "AAAAA",
                5,
                0,
                Some(10_000),
                false,
                100,
            ))
            .unwrap();
        assert_eq!(m0.total_matches, 0);
        assert_eq!(m0.total_count, 0);
        assert!(m0.individual_matches.is_empty());

        // Wildcard N at m=0 matches ACGT* with Wildcard label (not Exact).
        let ncd2 = RKDatabase::from_kmer_pairs(
            vec![(encode_kmer_u128("ACGTA").unwrap(), 4)],
            5,
            false,
            true,
        )
        .unwrap();
        let wres = FuzzyQueryEngine::new(ncd2)
            .execute_query(&FuzzyQuery::with_params(
                "ACGTN",
                5,
                0,
                Some(10_000),
                false,
                3,
            ))
            .unwrap();
        assert_eq!(wres.individual_matches.len(), 1);
        assert_eq!(wres.individual_matches[0].match_type, MatchType::Wildcard);
        assert_eq!(wres.individual_matches[0].hamming_distance, Some(1));
        assert_eq!(wres.individual_matches[0].effective_mutations, 0);
    }
}
