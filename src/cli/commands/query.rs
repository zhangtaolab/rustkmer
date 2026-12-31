//! Unified `query` command implementation.
//!
//! All non-sequence entry modes (positional, `-b` batch, `-i` interactive) feed one
//! [`QueryService`] with a shared `InvalidKeyPolicy` and `QueryFormat`. Sequence mode
//! (`-s`) streams FASTA/FASTQ via `SequenceStream`, skips non-ACGT windows (never
//! emitting literal `N` keys) and reports `valid_windows`/`skipped_windows` on stderr.

use std::collections::HashSet;
use std::io::{self, BufRead, Write};
use std::path::Path;

use crate::cli::args::Args;
use crate::database::format::DatabaseHeader;
use crate::database::query_service::{InvalidKeyPolicy, QueryFormat, QueryService, RowFormatter};
use crate::database::UnifiedQueryReader;
use crate::error::{KmerError, ProcessingError, ProcessingResult};
use crate::io::sequence_stream::SequenceStream;

/// Execute the query command
pub fn execute_query(args: &Args) -> ProcessingResult<()> {
    if std::env::args().any(|arg| arg == "-L") {
        eprintln!(
            "warning: -L (short flag for --no-load) is deprecated during CLI contract transition; use --no-load instead"
        );
    }
    match &args.command {
        crate::cli::args::Commands::Query {
            database,
            kmers,
            sequence,
            batch,
            output,
            interactive,
            load,
            no_load: _,
            only_present,
            format,
            invalid_key_policy,
            unique_keys,
            db_format,
            per_read,
            per_read_min_count,
            file_list,
        } => {
            if let Err(errors) = validate_query_args(args) {
                return Err(ProcessingError::invalid_input(errors.join("; ")));
            }
            if kmers.is_empty()
                && sequence.is_none()
                && batch.is_none()
                && !*interactive
                && !*per_read
            {
                return Err(ProcessingError::usage(
                    "Must specify k-mers, sequence file, batch file, or interactive mode",
                ));
            }

            let policy = InvalidKeyPolicy::parse(invalid_key_policy)?;
            let query_format = QueryFormat::parse(format)?;

            // Contract: all query modes default to non-preloaded lookup (mmap/disk/index)
            // so memory stays O(block/page) rather than O(database size). Only explicit
            // -l/--load preloads; -L/--no-load are retained as explicit no-op compatibility flags.
            let preload = *load;
            let mut db_query = UnifiedQueryReader::open_with_format(database, preload, *db_format)?;
            let db_info = db_query.get_info().clone();

            if *per_read {
                let seq_source = sequence.clone().or_else(|| {
                    if kmers.len() == 1 {
                        Some(kmers[0].clone())
                    } else {
                        None
                    }
                });
                let mut raw_specs: Vec<String> = Vec::new();
                if let Some(s) = seq_source {
                    raw_specs.push(s);
                }
                let expansion = crate::io::input_specs::expand_inputs(&raw_specs, file_list)?;
                let _stdin_keep = &expansion.stdin_guard;
                handle_per_read_query(
                    &mut db_query,
                    output.as_deref(),
                    &expansion.paths,
                    &db_info,
                    query_format,
                    *per_read_min_count,
                )?;
                return Ok(());
            }

            // Sequence mode streams directly to the output writer.
            if let Some(sequence_file) = sequence {
                if *interactive {
                    return Err(ProcessingError::usage(
                        "Cannot combine --interactive and --sequence",
                    ));
                }
                let mut writer = open_writer(output.as_deref())?;
                handle_sequence_query(
                    &mut db_query,
                    &mut writer,
                    sequence_file,
                    &db_info,
                    query_format,
                    *only_present,
                    *unique_keys,
                )?;
                writer.flush().map_err(|e| {
                    ProcessingError::with_context("Failed to flush query output", e)
                })?;
                return Ok(());
            }

            // Token modes: collect whole batch, precheck atomically, then write.
            let tokens: Vec<String> = if *interactive {
                read_interactive_tokens()?
            } else if let Some(batch_file) = batch {
                read_batch_tokens(batch_file)?
            } else {
                kmers.clone()
            };

            let mut service = QueryService::new(&mut db_query);
            let result = service.run_tokens(&tokens, policy, *only_present, query_format)?;
            let mut writer = open_writer(output.as_deref())?;
            writer
                .write_all(&result.output)
                .and_then(|_| writer.flush())
                .map_err(|e| ProcessingError::with_context("Failed to write query output", e))?;

            match policy {
                InvalidKeyPolicy::Skip if result.stats.invalid_keys > 0 => {
                    eprintln!("skipped {} invalid lines", result.stats.invalid_keys);
                }
                InvalidKeyPolicy::Zero if result.stats.invalid_keys > 0 => {
                    eprintln!("invalid_keys={}", result.stats.invalid_keys);
                }
                InvalidKeyPolicy::Skip | InvalidKeyPolicy::Zero => {}
                InvalidKeyPolicy::Error => {}
            }

            Ok(())
        }
        _ => {
            Err(KmerError::ProcessingError("Invalid command for execute_query".to_string()).into())
        }
    }
}

fn open_writer(output: Option<&str>) -> ProcessingResult<Box<dyn Write>> {
    if let Some(path) = output {
        let file = std::fs::File::create(path).map_err(|e| {
            ProcessingError::with_context(format!("Failed to create output file: {}", path), e)
        })?;
        Ok(Box::new(io::BufWriter::with_capacity(256 * 1024, file)))
    } else {
        Ok(Box::new(io::BufWriter::new(io::stdout())))
    }
}

fn read_batch_tokens(batch_file: &str) -> ProcessingResult<Vec<String>> {
    let path = Path::new(batch_file);
    if !path.exists() {
        return Err(KmerError::FileNotFound(batch_file.to_string()).into());
    }
    let file = std::fs::File::open(path).map_err(|e| KmerError::FileFormatError {
        file: batch_file.to_string(),
        reason: format!("Failed to open batch file: {}", e),
    })?;
    let reader = io::BufReader::new(file);
    let mut tokens = Vec::new();
    for (idx, line) in reader.lines().enumerate() {
        let line = line.map_err(|e| {
            ProcessingError::invalid_input(format!(
                "Failed reading batch file {} line {}: {}",
                batch_file,
                idx + 1,
                e
            ))
        })?;
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        tokens.push(trimmed.to_string());
    }
    Ok(tokens)
}

fn read_interactive_tokens() -> ProcessingResult<Vec<String>> {
    let stdin = io::stdin();
    let mut tokens = Vec::new();
    for line in stdin.lock().lines() {
        let line = line.map_err(|e| {
            ProcessingError::with_context("Failed to read interactive input line", e)
        })?;
        for tok in line.split_whitespace() {
            tokens.push(tok.to_string());
        }
    }
    Ok(tokens)
}

fn is_acgt_base(b: u8) -> bool {
    matches!(b, b'A' | b'C' | b'G' | b'T' | b'a' | b'c' | b'g' | b't')
}

/// Stream FASTA/FASTQ sequence windows, skipping N/non-ACGT windows without emitting them.
/// Window validity matches `fastq-stats` (`ACGT`/`acgt` only; lowercase windows counted
/// and queried as uppercase k-mers).
/// Per-read hit-rate mode: emit one summary row per FASTA/FASTQ record with fields
/// `read_id, total_valid_windows, matched_windows, matched_fraction, mean_count`.
///
/// Semantics (SPEC frozen):
/// - A window is valid iff its length is `k` and every base is A/C/G/T (case-insensitive;
///   `N` or other characters skip the window). Sequences shorter than `k` have 0 valid windows.
/// - A valid window is matched iff its database count `>= min_count` (default 1 = present).
/// - `matched_fraction = matched_windows / total_valid_windows` (`0.0` when `total_valid_windows == 0`).
/// - `mean_count = sum of DB counts over all valid windows / total_valid_windows` (`0.0` when 0).
fn handle_per_read_query(
    db_query: &mut UnifiedQueryReader,
    output: Option<&str>,
    paths: &[std::path::PathBuf],
    _db_info: &DatabaseHeader,
    format: QueryFormat,
    min_count: u64,
) -> ProcessingResult<()> {
    if matches!(format, QueryFormat::Plain) {
        return Err(ProcessingError::usage(
            "--per-read supports -f tsv, -f json, or -f csv (not -f plain)",
        ));
    }
    let is_json = matches!(format, QueryFormat::Json);
    let is_csv = matches!(format, QueryFormat::Csv);
    let mut writer = open_writer(output)?;
    let k = db_query.kmer_size_usize();
    if k == 0 || k > 256 {
        return Err(ProcessingError::invalid_input(format!(
            "Unsupported database k={k} for --per-read"
        )));
    }

    let mut out_buf: Vec<u8> = Vec::with_capacity(256 * 1024);
    if is_json {
        out_buf.extend_from_slice(b"[\n");
    } else if is_csv {
        out_buf.extend_from_slice(
            b"read_id,total_valid_windows,matched_windows,matched_fraction,mean_count\n",
        );
    } else {
        out_buf.extend_from_slice(
            b"read_id\ttotal_valid_windows\tmatched_windows\tmatched_fraction\tmean_count\n",
        );
    }

    let mut first_json_row = true;
    for path in paths {
        let mut stream = SequenceStream::open(path).map_err(|e| {
            ProcessingError::invalid_input(format!(
                "Failed to open --per-read sequence input {}: {}",
                path.display(),
                e
            ))
        })?;
        let mut rec = crate::io::sequence_stream::SequenceRecord::default();
        while stream.next_into(&mut rec)? {
            let rid = rec.id().to_string();
            let seq_upper = rec.seq().to_ascii_uppercase();
            let mut total_valid: u64 = 0;
            let mut matched: u64 = 0;
            let mut sum_counts: u128 = 0;
            if seq_upper.len() >= k {
                for i in 0..=(seq_upper.len() - k) {
                    let w = &seq_upper[i..i + k];
                    if !w.iter().all(|b| matches!(b, b'A' | b'C' | b'G' | b'T')) {
                        continue;
                    }
                    let ws = std::str::from_utf8(w).map_err(|_| {
                        ProcessingError::invalid_input("window is not valid UTF-8 ASCII")
                    })?;
                    let cnt = db_query.query_kmer(ws)?.unwrap_or(0);
                    total_valid += 1;
                    if cnt >= min_count {
                        matched += 1;
                    }
                    sum_counts = sum_counts.saturating_add(u128::from(cnt));
                }
            }
            let frac: f64 = if total_valid > 0 {
                matched as f64 / total_valid as f64
            } else {
                0.0
            };
            let mean: f64 = if total_valid > 0 {
                sum_counts as f64 / total_valid as f64
            } else {
                0.0
            };

            if is_json {
                if !first_json_row {
                    out_buf.extend_from_slice(b",\n");
                }
                first_json_row = false;
                let val = serde_json::json!({
                    "read_id": rid,
                    "total_valid_windows": total_valid,
                    "matched_windows": matched,
                    "matched_fraction": frac,
                    "mean_count": mean,
                });
                let s = serde_json::to_string(&val).map_err(|e| {
                    ProcessingError::invalid_input(format!("JSON serialization failed: {}", e))
                })?;
                out_buf.extend_from_slice(s.as_bytes());
            } else if is_csv {
                out_buf.extend_from_slice(
                    format!("{},{},{},{},{}\n", rid, total_valid, matched, frac, mean).as_bytes(),
                );
            } else {
                out_buf.extend_from_slice(
                    format!(
                        "{}\t{}\t{}\t{}\t{}\n",
                        rid, total_valid, matched, frac, mean
                    )
                    .as_bytes(),
                );
            }

            if out_buf.len() >= 256 * 1024 {
                writer.write_all(&out_buf).map_err(|e| {
                    ProcessingError::with_context("Failed to write per-read output", e)
                })?;
                out_buf.clear();
            }
        }
    }

    if is_json {
        out_buf.extend_from_slice(b"\n]\n");
    }
    if !out_buf.is_empty() {
        writer.write_all(&out_buf).map_err(|e| {
            ProcessingError::with_context("Failed to write final per-read output", e)
        })?;
    }
    writer
        .flush()
        .map_err(|e| ProcessingError::with_context("Failed to flush per-read output", e))?;
    Ok(())
}

/// Stream FASTA/FASTQ sequence records via `SequenceStream` and emit k-mer counts in the requested format.
fn handle_sequence_query(
    db_query: &mut UnifiedQueryReader,
    writer: &mut dyn Write,
    sequence_file: &str,
    _db_info: &DatabaseHeader,
    format: QueryFormat,
    only_present: bool,
    unique_keys: bool,
) -> ProcessingResult<()> {
    let path = Path::new(sequence_file);
    if !path.exists() {
        return Err(KmerError::FileNotFound(sequence_file.to_string()).into());
    }

    let mut stream = SequenceStream::open(path)?;
    let k = db_query.kmer_size_usize();
    let mut record = crate::io::sequence_stream::SequenceRecord::default();
    let mut service = QueryService::new(db_query);

    let mut out_buf: Vec<u8> = Vec::with_capacity(256 * 1024);
    let mut formatter = RowFormatter::new(format);
    formatter.start(&mut out_buf);

    let mut valid_windows: u64 = 0;
    let mut skipped_windows: u64 = 0;
    let mut chunk_keys: Vec<String> = Vec::with_capacity(8192);
    let mut all_seen: HashSet<String> = HashSet::new();

    let flush_chunk = |service: &mut QueryService<'_>,
                       chunk_keys: &mut Vec<String>,
                       out_buf: &mut Vec<u8>,
                       formatter: &mut RowFormatter,
                       writer: &mut dyn Write|
     -> ProcessingResult<()> {
        if chunk_keys.is_empty() {
            return Ok(());
        }
        let counts = service.query_valid_upper(chunk_keys)?;
        for (kmer, count) in chunk_keys.iter().zip(counts) {
            if !only_present || count > 0 {
                formatter.push_row(out_buf, kmer, count);
            }
        }
        writer
            .write_all(out_buf)
            .map_err(|e| ProcessingError::with_context("Failed to write sequence query rows", e))?;
        out_buf.clear();
        chunk_keys.clear();
        Ok(())
    };

    loop {
        let has_record = stream.next_into(&mut record)?;
        if !has_record {
            break;
        }
        let seq = record.seq();
        if seq.len() < k || k == 0 {
            continue;
        }
        let mut valid_run = 0usize;
        for (i, &base) in seq.iter().enumerate() {
            if is_acgt_base(base) {
                valid_run += 1;
            } else {
                valid_run = 0;
            }
            if i + 1 < k {
                continue;
            }
            if valid_run >= k {
                valid_windows += 1;
                let start = i + 1 - k;
                let upper = std::str::from_utf8(&seq[start..i + 1])
                    .map_err(|_| ProcessingError::new("Non-ASCII window"))?
                    .to_ascii_uppercase();
                if !unique_keys || all_seen.insert(upper.clone()) {
                    chunk_keys.push(upper);
                }
            } else {
                skipped_windows += 1;
            }
        }

        if chunk_keys.len() >= 8192 {
            flush_chunk(
                &mut service,
                &mut chunk_keys,
                &mut out_buf,
                &mut formatter,
                writer,
            )?;
        }
    }

    flush_chunk(
        &mut service,
        &mut chunk_keys,
        &mut out_buf,
        &mut formatter,
        writer,
    )?;
    formatter.finish(&mut out_buf);
    writer
        .write_all(&out_buf)
        .map_err(|e| ProcessingError::with_context("Failed to finish sequence query output", e))?;

    eprintln!(
        "valid_windows={} skipped_windows={}",
        valid_windows, skipped_windows
    );
    Ok(())
}

/// Validate structural query parameters (mode conflicts, option contradictions, DB path).
/// Per-kmer character/length policy is handled by `InvalidKeyPolicy` inside `QueryService`,
/// never by aborting the process before output.
pub fn validate_query_args(args: &Args) -> Result<(), Vec<String>> {
    match &args.command {
        crate::cli::args::Commands::Query {
            database,
            kmers,
            sequence,
            batch,
            interactive,
            load,
            no_load,
            per_read,
            file_list,
            ..
        } => {
            let mut errors = Vec::new();

            if !Path::new(database).exists()
                && !crate::database::kmc_format::kmc_files_exist(Path::new(database))
            {
                errors.push(format!("Database file not found: {}", database));
            }
            if *load && *no_load {
                errors.push("Cannot specify both --load and --no-load".to_string());
            }
            if !kmers.is_empty() && sequence.is_some() {
                errors.push("Cannot specify both k-mers and sequence file".to_string());
            }
            if !kmers.is_empty() && *interactive {
                errors.push("Cannot specify both k-mers and interactive mode".to_string());
            }
            if sequence.is_some() && *interactive {
                errors.push("Cannot specify both sequence file and interactive mode".to_string());
            }
            if batch.is_some() && *interactive {
                errors.push("Cannot specify both batch file and interactive mode".to_string());
            }
            if batch.is_some() && sequence.is_some() {
                errors.push("Cannot specify both batch file and sequence file".to_string());
            }

            if *per_read {
                if batch.is_some() || *interactive {
                    errors.push(
                        "--per-read cannot be combined with -b/--batch or -i/--interactive"
                            .to_string(),
                    );
                }
                if sequence.is_none() && kmers.len() != 1 && file_list.is_empty() {
                    errors.push(
                        "--per-read requires -s <sequences> (or '-') or one positional sequence file or --file-list"
                            .to_string(),
                    );
                }
                if let Some(sf) = sequence {
                    if sf.as_str() != "-" && !Path::new(sf).exists() {
                        errors.push(format!("Sequence file not found: {}", sf));
                    }
                } else if kmers.len() == 1 && kmers[0] != "-" && !Path::new(&kmers[0]).exists() {
                    errors.push(format!("Sequence file not found: {}", kmers[0]));
                }
            } else if !file_list.is_empty() {
                errors.push("--file-list with query requires --per-read".to_string());
            }

            if errors.is_empty() {
                Ok(())
            } else {
                Err(errors)
            }
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::args::{Args, Commands};

    fn query_args(database: String, kmers: Vec<String>) -> Args {
        Args {
            command: Commands::Query {
                database,
                kmers,
                sequence: None,
                output: None,
                interactive: false,
                load: false,
                no_load: false,
                batch: None,
                only_present: false,
                format: "tsv".to_string(),
                invalid_key_policy: "zero".to_string(),
                unique_keys: false,
                db_format: crate::database::DbFormatArg::Auto,
                per_read: false,
                per_read_min_count: 1,
                file_list: Vec::new(),
            },
        }
    }

    fn create_temp_db() -> tempfile::NamedTempFile {
        let temp_file = tempfile::NamedTempFile::new().unwrap();
        let mut file = temp_file.as_file();
        file.write_all(b"RKDB").unwrap();
        file.write_all(&[1u8; 8]).unwrap();
        temp_file
    }

    #[test]
    fn test_validate_query_args_valid() {
        let temp_db = create_temp_db();
        let args = query_args(
            temp_db.path().to_str().unwrap().to_string(),
            vec!["ATGCG".into()],
        );
        assert!(validate_query_args(&args).is_ok());
    }

    #[test]
    fn test_validate_query_args_conflicting_options() {
        let temp_db = create_temp_db();
        let mut args = query_args(
            temp_db.path().to_str().unwrap().to_string(),
            vec!["ATGCG".into()],
        );
        if let Commands::Query { sequence, .. } = &mut args.command {
            *sequence = Some("test.fa".to_string());
        }
        assert!(validate_query_args(&args).is_err());
    }

    #[test]
    fn test_validate_query_args_leaves_tokens_to_policy() {
        let temp_db = create_temp_db();
        let args = query_args(
            temp_db.path().to_str().unwrap().to_string(),
            vec!["ATXCG".to_string(), "ACGTN".to_string()],
        );
        // Per-token validity is decided by InvalidKeyPolicy in QueryService, not
        // rejected pre-dispatch (which used to wipe stdout and exit 1).
        assert!(validate_query_args(&args).is_ok());
    }
}
