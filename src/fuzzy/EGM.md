# Fuzzy — Approximate K-mer Querying

## Overview

`src/fuzzy` provides fuzzy query capabilities over k-mer databases: N-wildcard
expansion, Hamming-distance mutation tolerance (global and position-group
constrained), exact combined variant generation with budget prechecks, length
normalization (padding/truncation to the database k), the `FuzzyQueryEngine`
execution pipeline, and performance monitoring/optimization helpers. The
module root [src/fuzzy/mod.rs:pub use] re-exports `ExpansionMethod`,
`QueryExpansion`, `DatabaseQueryMetrics`, `PerformanceMetrics`,
`VariantGenerationMetrics`, `FuzzyQuery`, `FuzzyQueryEngine`,
`FuzzyQueryResult`, `FuzzyQueryResultData`, `KmerMatch`, `MatchType`,
`QueryMetadata`, `QueryStatus`.

External boundary: `FuzzyQueryEngine` owns an `RKDatabase` from
`crate::database::format` (outside this package) and performs lookups through
`database.query_kmer`, `database.is_canonical`, `database.size`.

## Interface

### Module root (`mod.rs`)
- [src/fuzzy/mod.rs:FuzzyError] Error enum: `InvalidQuery`, `TooManyVariants{actual, limit}`, `MemoryLimitExceeded{usage_mb, limit_mb}`, `DatabaseError`, `PerformanceConstraint`, `InvalidParameters`, `Cancelled`, `IoError(#[from] std::io::Error)`.
- [src/fuzzy/mod.rs:FuzzyResult] `pub type FuzzyResult<T> = Result<T, FuzzyError>`.
- [src/fuzzy/mod.rs:constants] `DEFAULT_MAX_VARIANTS = 10_000`, `DEFAULT_BATCH_SIZE = 1_000`, `MAX_MUTATION_RATIO = 0.5`, `DEFAULT_MEMORY_LIMIT_MB = 1024.0`, `DEFAULT_TIMEOUT_SECONDS = 300`, `PARALLEL_THRESHOLD = 100`.

### Query configuration and engine (`query.rs`)
- [src/fuzzy/query.rs:FuzzyQuery] Serde query configuration: `query_string`, `kmer_size`, `mutation_tolerance`, `max_variants`, `enable_parallel`, `batch_size`, `position_mutations`.
- [src/fuzzy/query.rs:FuzzyQuery::new] Uppercased query, `DEFAULT_MAX_VARIANTS`, `DEFAULT_BATCH_SIZE`, sequential, no position mutations.
- [src/fuzzy/query.rs:FuzzyQuery::with_params] Custom max_variants/batch_size; `_enable_parallel` argument ignored.
- [src/fuzzy/query.rs:FuzzyQuery::with_position_mutations] Adds optional `PositionMutationConfig`; `_enable_parallel` ignored.
- [src/fuzzy/query.rs:FuzzyQuery::validate] Validates characters, length, kmer_size, mutation_tolerance, batch_size, position mutations.
- [src/fuzzy/query.rs:PositionMutationConfig] Serde struct of ordered `PositionMutationGroup`s + optional `global_max_mutations`; `parse` ("pos,range:limit;..." syntax), `validate(sequence_length)`.
- [src/fuzzy/query.rs:PositionMutationGroup] Serde struct: allowed 0-based positions, `max_mutations`, optional debug `group_name`.
- [src/fuzzy/query.rs:FuzzyQueryEngine] Stateful engine owning an `RKDatabase` and batch size; `new` (DEFAULT_BATCH_SIZE), `with_batch_size`, `execute_query`, `execute_batch`, `get_last_metrics` (always None).
- [src/fuzzy/query.rs:execute_fuzzy_with_lookup] Shared pipeline: validate → `generate_exact_variants` → canonical/literal key mapping → sorted dedup → batched lookup → classification → aggregation → metadata/timing.
- [src/fuzzy/query.rs:FuzzyQueryResultData] Serde result: `total_matches`, `total_count`, `individual_matches`, `query_metadata`, `status`.
- [src/fuzzy/query.rs:KmerMatch] Serde hit: `sequence`, `count`, `match_type`, `hamming_distance` (always Some), `effective_mutations`.
- [src/fuzzy/query.rs:MatchType] `{Exact, Wildcard, Substitution}`.
- [src/fuzzy/query.rs:QueryMetadata] Serde: `query_params`, `variants_generated`, timings (query/expansion/db/aggregation ms), `database_size`, `memory_usage_mb`.
- [src/fuzzy/query.rs:QueryStatus] `{Success, CombinatorialExplosion, InvalidParameters, DatabaseError, Cancelled}`.
- [src/fuzzy/query.rs:FuzzyQueryResult] Type alias `Result<T, FuzzyError>`.
- [src/fuzzy/query.rs:batched_lookup] `pub(crate)` chunk-callback helper over `keys.chunks(batch_size)`.
- [src/fuzzy/query.rs:canonical_representative] Lexicographic `min(s, revcomp(s))` for ACGT strings.
- [src/fuzzy/query.rs:reverse_complement_ascii] ASCII DNA reverse complement (A↔T, C↔G, others unchanged).
- [src/fuzzy/query.rs:literal_hamming] Literal position differences over zipped bytes.

### Wildcard expansion (`wildcard.rs`)
- [src/fuzzy/wildcard.rs:expand_wildcards] Recursive N → A/T/C/G expansion; `vec![query]` if no N; `TooManyVariants` when `4^N > limit`.
- [src/fuzzy/wildcard.rs:expand_wildcards_iterative] Iterative variant with the same limit check.
- [src/fuzzy/wildcard.rs:expand_wildcards_streaming] Streams variants to a batch processor callback with limit check and final remainder flush.
- [src/fuzzy/wildcard.rs:count_wildcards] / [src/fuzzy/wildcard.rs:estimate_wildcard_variants] N count / `4^count`.
- [src/fuzzy/wildcard.rs:would_exceed_wildcard_limit] Estimate > max_variants.
- [src/fuzzy/wildcard.rs:validate_wildcard_query] Allowed chars A/T/C/G/N; combinatorial limit only when max_variants is Some.
- [src/fuzzy/wildcard.rs:remove_duplicate_variants] In-place dedup preserving first-occurrence order.

### Mutation variants (`mutation.rs`)
- [src/fuzzy/mutation.rs:generate_mutation_variants] Original + all variants within Hamming distance, sorted; empty input → `Ok(vec![])`.
- [src/fuzzy/mutation.rs:generate_mutation_variants_iterative] Level-by-level generation; `TooManyVariants` once the set exceeds the limit.
- [src/fuzzy/mutation.rs:generate_mutation_variants_batched] Validates, generates all variants, invokes processor on `chunks(batch_size)`.
- [src/fuzzy/mutation.rs:generate_multi_group_mutation_variants] Group-constrained recursive generation, sorted, optionally truncated to max_variants.
- [src/fuzzy/mutation.rs:generate_hybrid_mutation_variants] Dispatches to group-constrained (global cap = sum of group max_mutations, ignores mutation_distance) or traditional generation.
- [src/fuzzy/mutation.rs:hamming_distance] Differing-position count; panics on length mismatch.
- [src/fuzzy/mutation.rs:within_mutation_tolerance] False on length mismatch, else distance <= tolerance.
- [src/fuzzy/mutation.rs:find_mutation_matches] Candidates within tolerance with their distances.
- [src/fuzzy/mutation.rs:estimate_mutation_variants] Approximate `sum C(n,i)*3^i` (exact only for i <= 2).
- [src/fuzzy/mutation.rs:estimate_position_constrained_variants] Approximation over mutable positions only.
- [src/fuzzy/mutation.rs:would_exceed_mutation_limit] Estimate > max_variants.
- [src/fuzzy/mutation.rs:validate_mutation_params] ACGT-only sequence, distance cap, optional variant cap.

### Exact expansion (`expansion.rs`)
- [src/fuzzy/expansion.rs:ExpansionMethod] Serde enum: `WildcardOnly{wildcard_count}`, `MutationOnly{mutation_distance}`, `Combined{wildcard_count, mutation_distance}`, `LengthNormalization{original_length, target_length}`.
- [src/fuzzy/expansion.rs:QueryExpansion] Serde struct: `concrete_kmers`, `expansion_method`, `combination_count`, `original_query`, `generation_time_ms`.
- [src/fuzzy/expansion.rs:generate_exact_variants] Exact ACGT length-k variants with minimal effective_mutations, deduplicated by string.
- [src/fuzzy/expansion.rs:generate_query_expansion] Validates length == kmer_size, generates sorted/deduped variants, selects method, records elapsed ms.
- [src/fuzzy/expansion.rs:generate_batch_expansions] Maps expansion over queries, failing on first error.
- [src/fuzzy/expansion.rs:validate_expansion_budget] Exact-count precheck against `query.max_variants`; returns the count.
- [src/fuzzy/expansion.rs:exact_query_variant_count] Exact count without position_mutations; conservative product-of-group-balls with them; saturating.
- [src/fuzzy/expansion.rs:exact_variant_count_parts] `4^wildcards * hamming_ball_count`, saturating at usize::MAX.
- [src/fuzzy/expansion.rs:hamming_ball_count] Exact `sum C(n,j)*3^j` capped at usize::MAX.
- [src/fuzzy/expansion.rs:binomial_u128] Exact C(n,k) with saturating u128 multiplication (0 when k > n).
- [src/fuzzy/expansion.rs:validate_expansion_params] Length drift <= 3, tolerance <= kmer_size/2, optional exact-count cap.
- [src/fuzzy/expansion.rs:estimate_variant_count] / [src/fuzzy/expansion.rs:would_exceed_limits] Exact-parts estimate / limit test.

### Length normalization (`normalization.rs`)
- [src/fuzzy/normalization.rs:generate_normalized_variants] Single query if equal length; padded variants if shorter; truncated substrings if longer.
- [src/fuzzy/normalization.rs:intelligent_normalization] Heuristic selection: shorter queries prefer front pad, then back pad, then balanced `N{}N` when diff == 2; longer queries sort truncations by distance from center.
- [src/fuzzy/normalization.rs:validate_and_normalize] Validates params then delegates to `generate_normalized_variants`.
- [src/fuzzy/normalization.rs:validate_normalization_params] k in 5..=31, length diff <= 3, chars in {A,T,C,G,N}.
- [src/fuzzy/normalization.rs:estimate_normalization_variants] / [src/fuzzy/normalization.rs:would_exceed_normalization_limit] Count estimate / limit test.
- [src/fuzzy/normalization.rs:get_normalization_info] Validates and reports `NormalizationInfo`.
- [src/fuzzy/normalization.rs:NormalizationInfo] `original_length`, `target_length`, `normalization_type`, `variants_count`, `padding_front`, `padding_back`, `truncation_start`.
- [src/fuzzy/normalization.rs:NormalizationType] `{None, Padding, Truncation}`.

### Performance (`performance.rs`)
- [src/fuzzy/performance.rs:PerformanceMetrics] Serde: `variant_generation`, `database_queries`, `memory_usage`.
- [src/fuzzy/performance.rs:VariantGenerationMetrics] Total time, variants generated, rate, peak memory, wildcard/mutation/normalization timing breakups.
- [src/fuzzy/performance.rs:DatabaseQueryMetrics] Query counts, avg/successful/hit-rate, total/fastest/slowest times.
- [src/fuzzy/performance.rs:MemoryUsageMetrics] Peak/variants/results memory, efficiency, growth rate.
- [src/fuzzy/performance.rs:PerformanceMonitor] `new`, `checkpoint(name)`, `record_query(time_ms, success)`, `generate_metrics(variant_count, result_count)`; Default via new.
- [src/fuzzy/performance.rs:PerformanceConfig] `enable_parallel`, `worker_threads`, `batch_size`, `memory_limit_mb`, `enable_monitoring`, `timeout_seconds`; Default: sequential, DEFAULT_BATCH_SIZE, DEFAULT_MEMORY_LIMIT_MB, monitoring on, DEFAULT_TIMEOUT_SECONDS.
- [src/fuzzy/performance.rs:PerformanceOptimizer] `new(config)`, `optimal_batch_size`, `optimal_thread_count` (always 1), `check_memory_constraints`, `validate_config`, `monitor`, `take_monitor`.
- [src/fuzzy/performance.rs:utils] `estimate_query_time`, `should_abort_query`, `optimize_variant_order`, `calculate_optimal_chunk_size`.

## Invariants

### Query validation and execution pipeline
- [src/fuzzy/query.rs:FuzzyQuery::new] Constructors uppercase via `to_ascii_uppercase` and force `enable_parallel = false` (documented deprecated; always sequential).
- [src/fuzzy/query.rs:FuzzyQuery::validate] Non-empty query of only A,T,C,G,N (else InvalidQuery); length <= 1000 chars; kmer_size > 0; batch_size > 0; without position_mutations, `mutation_tolerance <= floor(kmer_size * MAX_MUTATION_RATIO)` (ratio check skipped when position_mutations is Some); position config validated against `query_string.len()`.
- [src/fuzzy/query.rs:PositionMutationConfig::validate] Every position < sequence_length; positions globally unique across and within groups; `max_mutations <= group.positions.len()`.
- [src/fuzzy/query.rs:PositionMutationConfig::parse] Groups `positions:limit` joined by `;`; ranges `start-end` require start <= end; empty positions or non-numeric tokens → InvalidParameters; generated names `group_{idx}`; empty/blank input yields default.
- [src/fuzzy/query.rs:execute_fuzzy_with_lookup] Validates then requires `query_string.len() == kmer_size` else InvalidParameters; rejects batch_size == 0; Stage 1 delegates to `generate_exact_variants` (exact budget precheck); canonical DBs fold variants to `canonical_representative`, non-canonical DBs use literal keys; dedup keeps minimum effective mutations per key; keys sorted (`sort_unstable`) before lookup.
- [src/fuzzy/query.rs:execute_fuzzy_with_lookup] `MatchType::Exact` iff key == query_upper and no query N; `Wildcard` if effective_mutations == 0 or query contains N; else `Substitution`. `hamming_distance` is literal (includes N positions), always Some; `total_matches` = unique DB-matching keys; `total_count` = saturating sum; only `QueryStatus::Success` on Ok (errors propagate as Err; other status variants never produced in this path).
- [src/fuzzy/query.rs:batched_lookup] Asserts batch_size > 0; one callback per real chunk boundary.
- [src/fuzzy/query.rs:canonical_representative] Lexicographic min on equal-length ACGT strings equals the numeric 2-bit minimum (A<C<G<T), matching canonical count-DB representatives.
- [src/fuzzy/query.rs:FuzzyQueryResultData] `memory_usage_mb` is measured buffer capacity footprint (buffer_bytes / 1_048_576).

### Wildcard expansion
- [src/fuzzy/wildcard.rs:expand_wildcards] No N → `vec![query]`; else `4^wildcard_positions` precheck, `TooManyVariants{actual, limit}` when over `max_variants.unwrap_or(DEFAULT_MAX_VARIANTS)`; same for the iterative variant.
- [src/fuzzy/wildcard.rs:NUCLEOTIDES] Substitution order `['A','T','C','G']` at every generated position.
- [src/fuzzy/wildcard.rs:validate_wildcard_query] Rejects chars outside A,T,C,G,N (InvalidQuery); enforces the combinatorial limit only when max_variants is Some.
- [src/fuzzy/wildcard.rs:expand_wildcards_streaming] Uses `4^count_wildcards` estimate with the same default limit; does NOT validate query characters; flushes at `batch.len() >= batch_size` plus non-empty remainder; processor errors propagate immediately.
- [src/fuzzy/wildcard.rs:remove_duplicate_variants] First occurrence kept, original order preserved.

### Mutation generation
- [src/fuzzy/mutation.rs:generate_mutation_variants] `mutation_distance > floor(len * MAX_MUTATION_RATIO)` → InvalidParameters; estimated count > max_variants (default DEFAULT_MAX_VARIANTS) → TooManyVariants before generation; original always included; substitutions only to a different base in A/T/C/G; output sorted.
- [src/fuzzy/mutation.rs:generate_mutation_variants_iterative] Same ratio cap; stops with TooManyVariants as soon as `variants.len() > limit`.
- [src/fuzzy/mutation.rs:hamming_distance] Panics "Sequences must have the same length for Hamming distance calculation" on length mismatch; `within_mutation_tolerance` returns false instead, but `find_mutation_matches` calls hamming_distance without a length guard.
- [src/fuzzy/mutation.rs:estimate_mutation_variants] Exact only for i <= 2 (C(n,1)=n, C(n,2)=n(n-1)/2); i >= 3 uses `n^i / i^i` approximation; returns 1 at distance 0.
- [src/fuzzy/mutation.rs:validate_mutation_params] Non-ACGT → InvalidQuery; distance > floor(len*0.5) → InvalidParameters; estimate > max_variants → TooManyVariants.
- [src/fuzzy/mutation.rs:generate_mutation_variants_batched] Validation runs with max_variants=None (cap enforced inside generation); `chunks(batch_size)` requires batch_size >= 1.
- [src/fuzzy/mutation.rs:generate_group_constrained_mutations] Stops at `current_mutations >= global_remaining`; skips groups at their max; skips out-of-range positions; HashSet dedup with backtracked per-group counts; result sorted then truncated to max_variants.
- [src/fuzzy/mutation.rs:generate_multi_group_mutation_variants] All groups position-less → `vec![sequence]`; `global_mutation_distance == Some(0)` → original only.
- [src/fuzzy/mutation.rs:generate_hybrid_mutation_variants] With position config, mutation_distance ignored and global cap = sum of group max_mutations; without, falls back to `generate_mutation_variants`.

### Exact expansion model and counting
- [src/fuzzy/expansion.rs:model] Query N positions are 0-cost wildcards over A/C/G/T; non-N substitutions cost 1 effective mutation bounded by mutation_tolerance and per-group max_mutations; N positions inside group positions are excluded from mutation candidates.
- [src/fuzzy/expansion.rs:binomial_u128] All counting arithmetic saturating, capped at usize::MAX, never panicking on large sizes; C(n,k) = 0 when k > n.
- [src/fuzzy/expansion.rs:exact_query_variant_count] With position_mutations: product of per-group hamming balls over in-range non-N positions (conservative; may overcount overlaps); not capped by mutation_tolerance except through exact generation.
- [src/fuzzy/expansion.rs:validate_expansion_budget] Prechecks exact count against `query.max_variants` before any allocation; `generate_exact_variants` calls it first.
- [src/fuzzy/expansion.rs:generate_exact_variants] Every string length k over ACGT; combined group effective mutations <= `mutation_tolerance.min(non_n_count)` by construction; sorted by string then minimal effective_mutations; dedup keeps first (minimal) per string.
- [src/fuzzy/expansion.rs:generate_query_expansion] `query_string.len() != kmer_size` → InvalidParameters; concrete_kmers sorted/deduped; combination_count = len; method Combined if wildcards>0 and tolerance>0, WildcardOnly if wildcards>0, else MutationOnly.
- [src/fuzzy/expansion.rs:validate_expansion_params] Length outside `[kmer_size-3, kmer_size+3]` → InvalidParameters; tolerance > kmer_size/2 (integer division) rejected; optional exact-count cap.

### Normalization
- [src/fuzzy/normalization.rs:layout] Padding uses N; all variants exactly kmer_size long, containing the whole original query contiguously (padded) or a contiguous length-k window (truncated).
- [src/fuzzy/normalization.rs:generate_padded_variants] / [src/fuzzy/normalization.rs:generate_truncated_variants] Difference > 3 → InvalidParameters; padded emits `padding_needed+1` variants (front padding 0..=needed); truncated emits `excess+1` windows (start 0..=excess).
- [src/fuzzy/normalization.rs:validate_normalization_params] kmer_size in 5..=31; |len diff| <= 3; uppercase A,T,C,G,N only (else InvalidQuery).
- [src/fuzzy/normalization.rs:estimate_normalization_variants] Estimate equals generated count (1 / padding+1 / excess+1).
- [src/fuzzy/normalization.rs:intelligent_normalization] Equal length → original; diff <= 1 delegates to full generation; shorter diff > 1 pads WITHOUT the max-3 check (can produce variants for diffs > 3); longer path enforces excess <= 3 and sorts by distance of first occurrence from `query_len/2` (center first).
- [src/fuzzy/normalization.rs:get_normalization_info] Padding reports front=back=padding_needed; Truncation reports truncation_start=excess; equal reports None with variants_count=1.

### Performance
- [src/fuzzy/performance.rs:PerformanceMonitor::new] Starts at `Instant::now()`, peak_memory 0.0, fastest u64::MAX, slowest 0.
- [src/fuzzy/performance.rs:get_memory_usage_mb] Always returns 0.0 placeholder (documented stub; no real OS memory query).
- [src/fuzzy/performance.rs:PerformanceMonitor::generate_metrics] rate = variants*1000/elapsed_ms (0.0 if elapsed 0); avg/hit-rate 0.0 when no queries; fastest reported 0 while still u64::MAX; variants memory estimated 13 B/variant, results 32 B/result; efficiency = results/peak (0.0 if peak <= 0).
- [src/fuzzy/performance.rs:PerformanceMonitor::extract_timing_breakdown] Checkpoint names containing wildcard/mutation/normalization accumulate elapsed since previous checkpoint; other names ignored.
- [src/fuzzy/performance.rs:PerformanceOptimizer::validate_config] batch_size > 0, memory_limit_mb > 0.0, timeout_seconds > 0 required.
- [src/fuzzy/performance.rs:PerformanceOptimizer::check_memory_constraints] Estimate = variant_count*64 B; over limit → MemoryLimitExceeded{usage_mb, limit_mb}.
- [src/fuzzy/performance.rs:PerformanceOptimizer::optimal_batch_size] <100 variants: min(base, count); <1000: base; <10000: 2×base; else 4×base; [src/fuzzy/performance.rs:PerformanceOptimizer::optimal_thread_count] always 1 (sequential).
- [src/fuzzy/performance.rs:utils::estimate_query_time] Base ms by DB size: 1.0 (<1e6), 5.0 (<1e8), 20.0 else; total = variants×base, ÷4 if parallel, truncated to whole ms.
- [src/fuzzy/performance.rs:utils::should_abort_query] Aborts only when `elapsed.as_secs() > timeout_seconds` (strict, whole seconds).
- [src/fuzzy/performance.rs:utils::calculate_optimal_chunk_size] `max(total/num_threads, min_chunk_size)`; num_threads must be non-zero (unvalidated division).

## Side Effects

- [src/fuzzy/query.rs:FuzzyQueryEngine::execute_query] Reads database state (`is_canonical`, `size`) and performs real DB lookups via `database.query_kmer` per chunk (external database IO boundary).
- [src/fuzzy/query.rs:execute_fuzzy_with_lookup] Invokes the caller-provided `lookup_batch` callback once per chunk of <= batch_size sorted keys; wall-clock timing via `Instant` for query/expansion/db/aggregation ms.
- [src/fuzzy/expansion.rs:generate_query_expansion] Measures generation duration with `Instant::now()/elapsed()` into `generation_time_ms`.
- [src/fuzzy/mutation.rs:generate_mutation_variants] HashSet + string clones during recursion; memory guarded by an approximate estimate precheck against max_variants (the estimate underestimates the Hamming ball for distance ≥ 3, and the recursive path has no hard mid-generation cap, unlike the iterative variant).
- [src/fuzzy/mutation.rs:generate_mutation_variants_batched] Allocates the full variant Vec in memory before chunked processing despite the batch API.
- [src/fuzzy/mutation.rs:generate_multi_group_mutation_variants] HashSet + cloned char vectors/strings per recursion node; truncation to max_variants happens after full generation.
- [src/fuzzy/expansion.rs:generate_exact_variants] Allocates all skeleton/variant vectors; `validate_expansion_budget` is the guard against combinatorial explosion (itself pure computation).
- [src/fuzzy/wildcard.rs:expand_wildcards_streaming] Repeatedly invokes the caller processor callback per batch and remainder.
- [src/fuzzy/performance.rs:PerformanceMonitor] `new`/`checkpoint`/`generate_metrics` read the system clock (`Instant::now()`); `record_query` grows an unbounded query_times Vec; memory sampling is a 0.0 stub (no OS query).
- [src/fuzzy/performance.rs:utils::optimize_variant_order] Sorts the caller's `&mut [String]` in place.
- [src/fuzzy/performance.rs:PerformanceOptimizer::new] Allocates a `PerformanceMonitor` when monitoring enabled; `take_monitor` moves it out.

## Verification

- Run: `cargo test --offline --locked`
