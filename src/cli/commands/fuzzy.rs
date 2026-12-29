//! Fuzzy query CLI commands (`fuzzy-query`, `fuzzy-query-batch`).
//!
//! JSON contract (§3.4-3):
//! - Single query: `query_metadata` (`database_size`, `memory_usage_mb`,
//!   `query_params.mutation_tolerance`), `individual_matches[]` with `sequence`,
//!   `count`, `match_type` (`Exact`/`Wildcard`/`Substitution`), `hamming_distance`
//!   (integer), `effective_mutations`, plus `total_matches` (unique DB keys) and
//!   `total_count` (sum of counts).
//! - Batch query: `batch_metadata` (`total_queries`, `processed_queries`,
//!   `successful_queries`, `failed_queries`, `status`) and `query_results` + `failures`.
//!   Default exit on partial failure = `7` (`--allow-partial` -> `0`, `--fail-fast` -> `4`).

use crate::database::format::RKDatabase;
use crate::database::reader::DatabaseReader;
use crate::database::text_reader::{detect_database_file_kind, DatabaseFileKind};
use crate::error::{ProcessingError, ProcessingResult};
use crate::fuzzy::query::{execute_fuzzy_with_lookup, PositionMutationConfig};
use crate::fuzzy::{FuzzyError, FuzzyQuery, FuzzyQueryEngine, FuzzyQueryResultData, FuzzyResult};
use crate::kmer::encoding::encode_kmer_u128;
use clap::Args;
use std::io::{self, Write};
use std::path::PathBuf;
use std::time::Instant;

/// Arguments for fuzzy query command
#[derive(Args, Debug)]
pub struct FuzzyQueryArgs {
    /// Path to RKDB database file
    #[arg(help = "Path to RKDB database file")]
    pub database: PathBuf,

    /// Query string (may contain 'N' wildcards)
    #[arg(help = "Query string (may contain 'N' wildcards)")]
    pub query: String,

    /// Maximum Hamming distance for mutations
    #[arg(
        short = 'm',
        long = "mutations",
        default_value = "0",
        help = "Maximum Hamming distance for mutations"
    )]
    pub mutations: usize,

    /// Maximum number of variants to generate
    #[arg(
        short = 'M',
        long = "max-variants",
        default_value = "10000",
        help = "Maximum number of variants to generate"
    )]
    pub max_variants: usize,

    /// Batch size for processing variants
    #[arg(
        short = 'b',
        long = "batch-size",
        default_value = "1000",
        help = "Batch size for processing variants"
    )]
    pub batch_size: usize,

    /// Output format
    #[arg(
        short = 'f',
        long = "format",
        default_value = "table",
        value_parser = ["table", "json", "tsv", "csv"],
        help = "Output format"
    )]
    pub format: String,

    /// Output file path
    #[arg(short = 'o', long = "output", help = "Output file path")]
    pub output: Option<PathBuf>,

    /// Enable verbose output
    #[arg(short = 'v', long = "verbose", help = "Enable verbose output")]
    pub verbose: bool,

    /// Suppress non-error output
    #[arg(short = 'q', long = "quiet", help = "Suppress non-error output")]
    pub quiet: bool,

    /// Show performance profiling
    #[arg(long = "profile", help = "Show performance profiling")]
    pub profile: bool,

    /// Position-specific mutations (e.g., "3,4,5:2" or "3,4,5:2;6,7:1")
    #[arg(
        long = "position-mutations",
        help = "Position-specific mutations (e.g., \"3,4,5:2\" or \"3,4,5:2;6,7:1\")"
    )]
    pub position_mutations: Option<String>,
}

/// Arguments for batch fuzzy query command
#[derive(Args, Debug)]
pub struct FuzzyQueryBatchArgs {
    /// Path to RKDB database file
    #[arg(help = "Path to RKDB database file")]
    pub database: PathBuf,

    /// File containing queries (one per line)
    #[arg(help = "File containing queries (one per line)")]
    pub query_file: PathBuf,

    /// Default maximum Hamming distance for mutations
    #[arg(
        long = "default-mutations",
        default_value = "0",
        help = "Default maximum Hamming distance for mutations"
    )]
    pub default_mutations: usize,

    /// Default maximum number of variants to generate
    #[arg(
        long = "default-max-variants",
        default_value = "10000",
        help = "Default maximum number of variants to generate"
    )]
    pub default_max_variants: usize,

    /// Batch size for processing queries
    #[arg(
        short = 'b',
        long = "batch-size",
        default_value = "100",
        help = "Batch size for processing queries"
    )]
    pub batch_size: usize,

    /// Output format
    #[arg(
        short = 'f',
        long = "format",
        default_value = "table",
        value_parser = ["table", "json", "tsv", "csv"],
        help = "Output format"
    )]
    pub format: String,

    /// Output file path
    #[arg(short = 'o', long = "output", help = "Output file path")]
    pub output: Option<PathBuf>,

    /// Enable verbose output
    #[arg(short = 'v', long = "verbose", help = "Enable verbose output")]
    pub verbose: bool,

    /// Suppress non-error output
    #[arg(short = 'q', long = "quiet", help = "Suppress non-error output")]
    pub quiet: bool,

    /// Show progress bar
    #[arg(long = "progress", default_value = "true", help = "Show progress bar")]
    pub progress: bool,

    /// Stop on first error
    #[arg(long = "fail-fast", help = "Stop on first error")]
    pub fail_fast: bool,

    /// Return exit code 0 with partial results instead of failing with 7
    #[arg(long = "allow-partial", help = "Allow partial results without failing")]
    pub allow_partial: bool,

    /// Include header row in CSV/TSV output
    #[arg(
        long = "include-headers",
        help = "Include header row in CSV/TSV output"
    )]
    pub include_headers: bool,
}

fn fuzzy_err(e: FuzzyError) -> ProcessingError {
    match e {
        FuzzyError::InvalidParameters(_)
        | FuzzyError::InvalidQuery(_)
        | FuzzyError::TooManyVariants { .. } => ProcessingError::invalid_input(e.to_string()),
        FuzzyError::IoError(_) => ProcessingError::io_error(e.to_string()),
        other => ProcessingError::new(other.to_string()),
    }
}

enum FuzzyDbSource {
    Legacy(FuzzyQueryEngine),
    V3(Box<DatabaseReader>),
}

fn open_fuzzy_source(
    path: &std::path::Path,
    batch_size: usize,
) -> ProcessingResult<(FuzzyDbSource, usize)> {
    if path.exists()
        && matches!(
            detect_database_file_kind(path),
            Ok(DatabaseFileKind::LargeK)
        )
    {
        return Err(ProcessingError::usage(
            "fuzzy-query is not supported on large-k (k>64) databases; use `query` instead",
        ));
    }
    if path.exists()
        && matches!(
            detect_database_file_kind(path),
            Ok(DatabaseFileKind::BinaryV3)
        )
    {
        // Propagate ProcessingError directly: compressed v3 archives return rc=4 with convert --decompress.
        let reader = DatabaseReader::open(path, false)?;
        let k = reader.kmer_size();
        return Ok((FuzzyDbSource::V3(Box::new(reader)), k));
    }
    let database = RKDatabase::from_file_path(path)
        .map_err(|e| ProcessingError::invalid_input(format!("Failed to load database: {}", e)))?;
    let k = database.kmer_size();
    let engine = FuzzyQueryEngine::new(database).with_batch_size(batch_size);
    Ok((FuzzyDbSource::Legacy(engine), k))
}

impl FuzzyDbSource {
    fn run(&self, query: &FuzzyQuery, batch_size: usize) -> FuzzyResult<FuzzyQueryResultData> {
        match self {
            Self::Legacy(engine) => engine.execute_query(query),
            Self::V3(reader) => execute_fuzzy_with_lookup(
                query,
                reader.header().canonical,
                Some(reader.header().total_kmers),
                batch_size,
                |chunk| {
                    chunk
                        .iter()
                        .map(|s| {
                            encode_kmer_u128(s)
                                .ok()
                                .and_then(|enc| reader.query_encoded(enc).ok().flatten())
                        })
                        .collect()
                },
            ),
        }
    }
}

/// Execute fuzzy query command
pub fn execute_fuzzy_query(args: &FuzzyQueryArgs) -> ProcessingResult<()> {
    let overall_start = Instant::now();

    if !args.quiet && args.verbose {
        eprintln!("Loading database: {}", args.database.display());
    }
    let (source, kmer_size) = open_fuzzy_source(&args.database, args.batch_size)?;

    let position_mutations = if let Some(ref pos_str) = args.position_mutations {
        Some(PositionMutationConfig::parse(pos_str).map_err(fuzzy_err)?)
    } else {
        None
    };

    let effective_mutations = if position_mutations.is_some() {
        kmer_size
    } else {
        args.mutations
    };

    let query = FuzzyQuery::with_position_mutations(
        &args.query,
        kmer_size,
        effective_mutations,
        Some(args.max_variants),
        false,
        args.batch_size,
        position_mutations,
    );

    if args.verbose {
        eprintln!("Executing fuzzy query: {}", query.query_string);
        eprintln!("K-mer size: {}", query.kmer_size);
        eprintln!("Mutation tolerance: {}", query.mutation_tolerance);
        eprintln!("Max variants: {}", query.max_variants.unwrap_or(0));
    }

    let result = source.run(&query, args.batch_size).map_err(fuzzy_err)?;
    output_fuzzy_result(&result, args)?;

    if args.profile {
        output_performance_profile(&result, &overall_start, args);
    }
    Ok(())
}

/// Execute batch fuzzy query command
pub fn execute_fuzzy_query_batch(args: &FuzzyQueryBatchArgs) -> ProcessingResult<()> {
    let start_time = Instant::now();
    if args.batch_size == 0 {
        return Err(ProcessingError::usage("Batch size must be > 0"));
    }

    let (source, kmer_size) = open_fuzzy_source(&args.database, args.batch_size)?;
    let queries = load_queries_from_file(&args.query_file)?;
    if !args.quiet {
        eprintln!(
            "Loaded {} queries from {}",
            queries.len(),
            args.query_file.display()
        );
    }
    let mut success_pairs: Vec<(String, crate::fuzzy::FuzzyQueryResultData)> = Vec::new();
    let mut batch_json_items: Vec<serde_json::Value> = Vec::new();
    let mut failure_items: Vec<serde_json::Value> = Vec::new();
    let mut attempted = 0usize;
    let mut fail_fast_error: Option<String> = None;

    for (i, query_str) in queries.iter().enumerate() {
        if args.progress && !args.quiet && args.verbose {
            eprint!("\rProcessing query {}/{}...", i + 1, queries.len());
            let _ = io::stderr().flush();
        }
        attempted += 1;

        let query = FuzzyQuery::with_params(
            query_str,
            kmer_size,
            args.default_mutations,
            Some(args.default_max_variants),
            false,
            args.batch_size,
        );

        match source.run(&query, args.batch_size) {
            Ok(result) => {
                batch_json_items.push(serde_json::json!({
                    "query": query_str,
                    "result": result,
                }));
                success_pairs.push((query_str.clone(), result));
            }
            Err(e) => {
                let msg = e.to_string();
                if args.verbose {
                    eprintln!("\nError processing query '{}': {}", query_str, msg);
                }
                failure_items.push(serde_json::json!({
                    "query": query_str,
                    "error": msg,
                }));
                batch_json_items.push(serde_json::json!({
                    "query": query_str,
                    "error": msg,
                }));
                if args.fail_fast {
                    fail_fast_error = Some(msg);
                    break;
                }
            }
        }
    }

    if args.progress && !args.quiet && args.verbose {
        eprintln!();
    }

    // --fail-fast: return rc=4 immediately on first failed query (no partial stdout).
    if let Some(msg) = fail_fast_error {
        return Err(ProcessingError::invalid_input(format!(
            "Fuzzy batch --fail-fast stopped on error: {}",
            msg
        )));
    }

    let failed_queries = failure_items.len();
    let successful_queries = success_pairs.len();
    let status = if failed_queries == 0 {
        "success"
    } else {
        "partial"
    };

    output_batch_results(
        &success_pairs,
        &batch_json_items,
        &failure_items,
        queries.len(),
        attempted,
        successful_queries,
        failed_queries,
        status,
        args,
    )?;

    if !args.quiet {
        eprintln!("Batch processing complete:");
        eprintln!("  Total queries: {}", queries.len());
        eprintln!("  Successful queries: {}", successful_queries);
        eprintln!("  Failed queries: {}", failed_queries);
        eprintln!("  Total time: {:.3}s", start_time.elapsed().as_secs_f64());
    }

    if failed_queries > 0 && !args.allow_partial {
        return Err(ProcessingError::partial_failure(format!(
            "{} of {} fuzzy queries failed",
            failed_queries,
            queries.len()
        )));
    }

    Ok(())
}

fn load_queries_from_file(file_path: &PathBuf) -> ProcessingResult<Vec<String>> {
    use std::fs::File;
    use std::io::{BufRead, BufReader};

    let file = File::open(file_path).map_err(|e| {
        ProcessingError::invalid_input(format!(
            "Failed to open query file {}: {}",
            file_path.display(),
            e
        ))
    })?;
    let reader = BufReader::new(file);

    let mut queries = Vec::new();
    for line in reader.lines() {
        let line = line.map_err(|e| ProcessingError::io_error(e.to_string()))?;
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.contains('|') {
            if let Some(first) = line.split('|').next() {
                queries.push(first.trim().to_string());
            }
        } else {
            queries.push(line.to_string());
        }
    }
    Ok(queries)
}

fn write_text_output(text: &str, output: &Option<PathBuf>) -> ProcessingResult<()> {
    if let Some(path) = output {
        std::fs::write(path, text).map_err(|e| {
            ProcessingError::with_context(format!("Failed to write {}", path.display()), e)
        })?;
    } else {
        let mut stdout = io::stdout().lock();
        stdout
            .write_all(text.as_bytes())
            .and_then(|_| stdout.flush())
            .map_err(|e| ProcessingError::io_error(e.to_string()))?;
    }
    Ok(())
}

fn output_fuzzy_result(
    result: &crate::fuzzy::FuzzyQueryResultData,
    args: &FuzzyQueryArgs,
) -> ProcessingResult<()> {
    let text = match args.format.as_str() {
        "json" => serde_json::to_string_pretty(result)
            .map(|s| s + "\n")
            .map_err(|e| ProcessingError::new(e.to_string()))?,
        "tsv" => {
            let mut s = String::new();
            for m in &result.individual_matches {
                s.push_str(&format!(
                    "{}\t{}\t{}\t{:?}\t{}\n",
                    result.query_metadata.query_params.query_string,
                    m.sequence,
                    m.count,
                    m.match_type,
                    m.hamming_distance.unwrap_or(0)
                ));
            }
            s
        }
        "csv" => {
            let mut s = String::from(
                "query,sequence,count,match_type,hamming_distance,effective_mutations\n",
            );
            for m in &result.individual_matches {
                s.push_str(&format!(
                    "{},{},{},{:?},{},{}\n",
                    result.query_metadata.query_params.query_string,
                    m.sequence,
                    m.count,
                    m.match_type,
                    m.hamming_distance.unwrap_or(0),
                    m.effective_mutations
                ));
            }
            s
        }
        _ => render_single_table(result),
    };
    write_text_output(&text, &args.output)
}

fn render_single_table(result: &crate::fuzzy::FuzzyQueryResultData) -> String {
    let mut s = String::new();
    s.push_str(&format!(
        "Query: {}\nMutations: {}\nVariants Generated: {}\nTotal Matches: {}\nTotal Count: {}\nQuery Time: {}ms\n\n",
        result.query_metadata.query_params.query_string,
        result.query_metadata.query_params.mutation_tolerance,
        result.query_metadata.variants_generated,
        result.total_matches,
        result.total_count,
        result.query_metadata.query_time_ms
    ));
    if result.individual_matches.is_empty() {
        s.push_str("No matches found\n");
    } else {
        s.push_str("Sequence\tCount\tType\tHamming\tEffectiveMutations\n");
        for m in &result.individual_matches {
            s.push_str(&format!(
                "{}\t{}\t{:?}\t{}\t{}\n",
                m.sequence,
                m.count,
                m.match_type,
                m.hamming_distance.unwrap_or(0),
                m.effective_mutations
            ));
        }
    }
    s
}

#[allow(clippy::too_many_arguments)]
fn output_batch_results(
    success_pairs: &[(String, crate::fuzzy::FuzzyQueryResultData)],
    batch_json_items: &[serde_json::Value],
    failure_items: &[serde_json::Value],
    total_queries: usize,
    processed_queries: usize,
    successful_queries: usize,
    failed_queries: usize,
    status: &str,
    args: &FuzzyQueryBatchArgs,
) -> ProcessingResult<()> {
    let text = match args.format.as_str() {
        "json" => {
            let payload = serde_json::json!({
                "batch_metadata": {
                    "total_queries": total_queries,
                    "processed_queries": processed_queries,
                    "successful_queries": successful_queries,
                    "failed_queries": failed_queries,
                    "status": status,
                    "output_format": args.format,
                },
                "query_results": batch_json_items,
                "failures": failure_items,
            });
            serde_json::to_string_pretty(&payload)
                .map(|s| s + "\n")
                .map_err(|e| ProcessingError::new(e.to_string()))?
        }
        "table" => {
            let mut s = format!(
                "Batch Query Results\nTotal Queries: {}\nProcessed: {}\nSuccessful: {}\nFailed: {}\nStatus: {}\n\n",
                total_queries, processed_queries, successful_queries, failed_queries, status
            );
            s.push_str("Query\tVars\tMut\tMatches\tCountSum\tTime(ms)\tStatus\n");
            for (query, result) in success_pairs {
                s.push_str(&format!(
                    "{}\t{}\t{}\t{}\t{}\t{}\t{:?}\n",
                    query,
                    result.query_metadata.variants_generated,
                    result.query_metadata.query_params.mutation_tolerance,
                    result.total_matches,
                    result.total_count,
                    result.query_metadata.query_time_ms,
                    result.status
                ));
            }
            s
        }
        "tsv" => {
            let mut s = String::new();
            if args.include_headers {
                s.push_str("query_id\tquery_string\tvariants_generated\tmutations\ttotal_matches\ttotal_count\tquery_time_ms\tstatus\n");
            }
            for (i, (query, result)) in success_pairs.iter().enumerate() {
                s.push_str(&format!(
                    "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{:?}\n",
                    i + 1,
                    query,
                    result.query_metadata.variants_generated,
                    result.query_metadata.query_params.mutation_tolerance,
                    result.total_matches,
                    result.total_count,
                    result.query_metadata.query_time_ms,
                    result.status
                ));
            }
            s
        }
        _ => {
            let mut s = String::new();
            if args.include_headers {
                s.push_str("query_id,query_string,variants_generated,mutations,total_matches,total_count,query_time_ms,status\n");
            }
            for (i, (query, result)) in success_pairs.iter().enumerate() {
                s.push_str(&format!(
                    "{},{},{},{},{},{},{},{:?}\n",
                    i + 1,
                    query,
                    result.query_metadata.variants_generated,
                    result.query_metadata.query_params.mutation_tolerance,
                    result.total_matches,
                    result.total_count,
                    result.query_metadata.query_time_ms,
                    result.status
                ));
            }
            s
        }
    };
    write_text_output(&text, &args.output)
}

/// Print real `Instant`-measured stage timings (no hardcoded placeholders).
fn output_performance_profile(
    result: &crate::fuzzy::FuzzyQueryResultData,
    start_time: &Instant,
    args: &FuzzyQueryArgs,
) {
    let m = &result.query_metadata;
    let total_ms = start_time.elapsed().as_secs_f64() * 1000.0;
    let avg_ms = if result.total_matches > 0 {
        m.db_query_time_ms / m.variants_generated.max(1) as f64
    } else {
        0.0
    };

    eprintln!("\n=== Performance Profile ===");
    eprintln!("Total Query Time: {:.3}ms", total_ms);
    eprintln!("|- Variant Generation: {:.3}ms", m.expansion_time_ms);
    eprintln!("|- Database Queries: {:.3}ms", m.db_query_time_ms);
    eprintln!(
        "|  +- Avg per variant ({} variants): {:.4}ms",
        m.variants_generated, avg_ms
    );
    eprintln!(
        "+- Result Aggregation: {:.3}ms ({} unique matches, total_count={})",
        m.aggregation_time_ms, result.total_matches, result.total_count
    );
    if let Some(memory_usage) = m.memory_usage_mb {
        eprintln!("Variant/lookup buffer footprint: {:.3} MB", memory_usage);
    }
    eprintln!("Processing Mode: Batched (batch_size={})", args.batch_size);
}
