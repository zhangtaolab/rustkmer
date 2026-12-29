//! Compact-backend count command implementation.
//!
//! Selected by `rustkmer count --engine compact`. Mirrors the counting logic
//! of the `compact` architecture (bounded record-chunk `par_iter` over a
//! shared `Arc<CompactKmerCounter>`, producer-side total flushing, and a
//! prefix-bucketed sorted RKDB write). Output format, validation, file
//! discovery and filtering semantics are shared with the CountEngine default
//! path so both backends produce identical counts and identical output.

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use rayon::prelude::*;

use crate::cli::args::Args;
use crate::cli::commands::count::{decode_kmer, detect_sequence_kind, sort_pairs_ascending};
use crate::count::SequenceKind;
use crate::database::format::{DatabaseHeader, KmerEntry, DATABASE_MAGIC, DATABASE_VERSION};
use crate::error::{KmerError, ProcessingError, ProcessingResult};
use crate::hash::compact_counter::CompactKmerCounter;
use crate::hash::filtering::CountFilter;
use crate::io::discovery::{DiscoveryConfig, FileDiscovery};
use crate::io::fasta::{validate_fasta_file, FastaProcessor};
use crate::io::fastq::{validate_fastq_file, FastqProcessor};
use crate::kmer::encoding::RollingKmerEncoder;

/// Bounded record-chunk size for the per-record rayon `par_iter`: the producer
/// reads records sequentially and buffers up to this many before handing the
/// chunk to rayon workers, bounding extra memory to one chunk.
const CHUNK_SIZE: usize = 4096;

/// Execute the count command using the compact counting backend.
pub fn execute_count_compact(args: &Args) -> ProcessingResult<()> {
    let mut _stdin_guards: Vec<tempfile::TempDir> = Vec::new();
    match &args.command {
        crate::cli::args::Commands::Count {
            k,
            input,
            directory,
            select,
            recursive,
            no_recursive,
            output,
            canonical,
            size,
            format,
            quiet,
            verbose,
            sort: _sort,
            no_sort,
            threads,
            min_count: _,
            max_count: _,
            show_warnings,
            engine: _engine,
            file_list,
            strict_engine,
            format_version,
            compress_blocks: _,
            memory: _,
            memory_report: _,
        } => {
            if format_version.unwrap_or(2) == 3 {
                return Err(ProcessingError::usage(
                    "--format-version 3 requires the default --engine countengine backend; --engine compact writes legacy v2",
                ));
            }
            if !crate::cli::common_args::is_valid_k(*k) {
                return Err(KmerError::InvalidKmerSize(*k as u32).into());
            }

            let should_sort = !*no_sort;

            if let Err(errors) = args.command.validate_filtering() {
                for error in errors {
                    eprintln!("Error: {}", error);
                }
                return Err(
                    KmerError::ProcessingError("Invalid filtering parameters".to_string()).into(),
                );
            }

            if let Err(errors) = args.command.validate_input() {
                for error in errors {
                    eprintln!("Error: {}", error);
                }
                return Err(
                    KmerError::ProcessingError("Invalid input parameters".to_string()).into(),
                );
            }

            // Resolve thread count via the D-07 precedence chain and initialize
            // the global rayon pool ONCE before the file loop (see count.rs).
            let resolved_threads = crate::cli::commands::count::resolve_thread_count(*threads);
            let _ = rayon::ThreadPoolBuilder::new()
                .num_threads(resolved_threads)
                .build_global();

            let is_recursive = if *no_recursive { false } else { *recursive };

            let files_to_process = if let Some(dir_path) = directory {
                let config = DiscoveryConfig {
                    recursive: is_recursive,
                    ..Default::default()
                };
                let discovery = FileDiscovery::new(config);
                let dir_path_obj = Path::new(dir_path);
                let discovered_files = discovery.discover(dir_path_obj).map_err(|e| {
                    KmerError::ProcessingError(format!(
                        "Failed to discover files in directory: {}",
                        e
                    ))
                })?;
                discovered_files
                    .iter()
                    .map(|file_info| file_info.path.clone())
                    .collect::<Vec<_>>()
            } else {
                let exp = crate::io::input_specs::expand_inputs(input, file_list)?;
                if let Some(g) = exp.stdin_guard {
                    _stdin_guards.push(g);
                }
                exp.paths
            };

            if *verbose {
                eprintln!("rustkmer count starting...");
                eprintln!("K-mer size: {}", k);
                eprintln!("Canonical mode: {}", canonical);
                eprintln!(
                    "Processing mode: compact ({} rayon workers, {} records/chunk)",
                    resolved_threads, CHUNK_SIZE
                );
                eprintln!("Hash table size: {}", size);
                eprintln!("Threads: {}", resolved_threads);

                if directory.is_some() {
                    eprintln!("Directory: {:?}", directory);
                    eprintln!("Recursive: {}", is_recursive);
                    eprintln!("Interactive selection: {}", select);
                    eprintln!("Files discovered: {}", files_to_process.len());
                } else {
                    eprintln!("Input files: {:?}", input);
                }

                if let Some(out) = output {
                    eprintln!("Output file: {}", out);
                }
            }

            // P18 / P1-6: never silently switch backends. Print explicit stderr
            // warning with requested engine, actual engine, lsize and minimum
            // --size; --strict-engine turns fallback into exit code 4.
            if let Some(fb) = crate::hash::compact_counter::compact_fallback_info(*k, *size) {
                let detail = if fb.min_initial_size > 0 {
                    format!(
                        "lsize={} (required min lsize={}), min --size for compact core is {}",
                        fb.lsize, fb.min_lsize, fb.min_initial_size
                    )
                } else {
                    format!(
                        "lsize={} (required min lsize={} exceeds compact max lsize=32; compact core supports k<=32 only), min --size=N/A for k>{}",
                        fb.lsize, fb.min_lsize, crate::cli::common_args::COMPACT_MAX_K
                    )
                };
                let summary = format!(
                    "requested engine='{}', actual engine='{}', k={}, --size={}, mapped_capacity={}, {} ({})",
                    fb.requested_engine,
                    fb.actual_engine,
                    fb.k,
                    size,
                    fb.mapped_capacity,
                    detail,
                    fb.reason
                );
                if *strict_engine {
                    return Err(ProcessingError::invalid_input(format!(
                        "--strict-engine: compact engine fallback refused ({})",
                        summary
                    )));
                }
                eprintln!(
                    "WARNING: compact engine fallback ({}); pass --strict-engine to error instead of falling back",
                    summary
                );
            }

            let counter = Arc::new(CompactKmerCounter::new(
                *k,
                *canonical,
                *size,
                resolved_threads,
            )?);

            let start_time = Instant::now();

            for (file_idx, file_path_obj) in files_to_process.iter().enumerate() {
                if !*quiet {
                    eprintln!(
                        "Processing file {}/{}: {}",
                        file_idx + 1,
                        files_to_process.len(),
                        file_path_obj.display()
                    );
                }

                let kind = detect_sequence_kind(file_path_obj)?;
                let result = match kind {
                    SequenceKind::Fasta => {
                        validate_fasta_file(file_path_obj)?;
                        let processor = FastaProcessor::new(file_path_obj);
                        process_fasta_file(&processor, &counter, *k, *canonical, *show_warnings)
                    }
                    SequenceKind::Fastq => {
                        validate_fastq_file(file_path_obj)?;
                        let processor = FastqProcessor::new(file_path_obj);
                        if *verbose {
                            eprintln!(
                                "  FASTQ file detected (compression: {})",
                                processor.compression_type().name()
                            );
                        }
                        process_fastq_file(&processor, &counter, *k, *canonical, *show_warnings)
                    }
                };

                if let Err(e) = result {
                    return Err(KmerError::ProcessingError(format!(
                        "Failed to process file {}: {}",
                        file_path_obj.display(),
                        e
                    ))
                    .into());
                }

                if !*quiet {
                    let elapsed = start_time.elapsed().as_secs_f64();
                    let stats = counter.get_stats();
                    eprintln!("  Total k-mers processed: {}", stats.total_kmers);
                    eprintln!("  Unique k-mers found: {}", stats.unique_kmers);
                    eprintln!("  Elapsed time: {:.2} seconds", elapsed);
                }
            }

            let filter = args.command.create_count_filter();

            if let Some(output_file) = output {
                let output_path = Path::new(output_file);

                match format.as_str() {
                    "text" => {
                        output_text_format(&counter, output_path, *quiet, should_sort, &filter)?;
                    }
                    _ => {
                        output_binary_format(&counter, output_path, *quiet, should_sort, &filter)?;
                    }
                }
            }

            let total_time = start_time.elapsed();
            let final_stats = counter.get_stats();
            let filtering_stats = counter.get_filtering_stats(&filter);

            if !*quiet {
                eprintln!("Counting completed successfully!");
                eprintln!("Total k-mers: {}", final_stats.total_kmers);
                eprintln!("Unique k-mers: {}", final_stats.unique_kmers);

                if filter
                    .as_ref()
                    .is_some_and(|f| f.min_count.is_some() || f.max_count.is_some())
                {
                    eprintln!(
                        "K-mers kept after filtering: {}",
                        filtering_stats.kept_after
                    );
                    eprintln!("K-mers filtered out: {}", filtering_stats.filtered_out);
                    if filtering_stats.unique_before > 0 {
                        eprintln!(
                            "Filtering retention: {:.1}%",
                            filtering_stats.kept_percentage()
                        );
                    }
                }

                eprintln!("Total time: {:.2} seconds", total_time.as_secs_f64());

                if let Some(output_file) = output {
                    eprintln!("Results saved to: {}", output_file);
                }
            }

            Ok(())
        }
        _ => Err(KmerError::ProcessingError(
            "Invalid command for execute_count_compact".to_string(),
        )
        .into()),
    }
}

/// Per-record encode -> canonicalize -> increment body shared by the FASTA and
/// FASTQ parallel paths. Returns `(counted, skipped)`.
fn process_one_record(
    seq: &[u8],
    counter: &Arc<CompactKmerCounter>,
    k: usize,
    canonical: bool,
) -> ProcessingResult<(u64, u64)> {
    if seq.len() < k {
        return Ok((0, 0));
    }

    let mut counted: u64 = 0;
    let mut skipped: u64 = 0;

    let mut encoder = RollingKmerEncoder::new(k)
        .map_err(|e| KmerError::ProcessingError(format!("Invalid k-mer size: {}", e)))?;
    for (j, &byte) in seq.iter().enumerate() {
        match encoder.push(byte, canonical) {
            Some(final_kmer) => {
                counter.increment_no_total(final_kmer).map_err(|e| {
                    KmerError::ProcessingError(format!("Failed to increment k-mer count: {}", e))
                })?;
                counted += 1;
            }
            None => {
                if j >= k - 1 {
                    skipped += 1;
                }
            }
        }
    }

    Ok((counted, skipped))
}

/// Run one record chunk through rayon and flush its total once.
fn count_chunk<R: Sync>(
    chunk: &[R],
    counter: &Arc<CompactKmerCounter>,
    k: usize,
    canonical: bool,
    show_warnings: bool,
    seq_of: impl Fn(&R) -> &[u8] + Sync,
) -> ProcessingResult<()> {
    let (chunk_counted, chunk_skips): (u64, u64) = chunk
        .par_iter()
        .try_fold(
            || (0u64, 0u64),
            |acc, record| {
                process_one_record(seq_of(record), counter, k, canonical)
                    .map(|(c, s)| (acc.0 + c, acc.1 + s))
            },
        )
        .try_reduce(|| (0u64, 0u64), |a, b| Ok((a.0 + b.0, a.1 + b.1)))?;
    counter.add_total_kmers(chunk_counted);
    if show_warnings && chunk_skips > 0 {
        eprintln!(
            "Warning: Skipped {} k-mer{} with invalid characters in chunk",
            chunk_skips,
            if chunk_skips == 1 { "" } else { "s" },
        );
    }
    Ok(())
}

/// Process a FASTA file and count k-mers (bounded record-chunk `par_iter`).
fn process_fasta_file(
    processor: &FastaProcessor,
    counter: &Arc<CompactKmerCounter>,
    k: usize,
    canonical: bool,
    show_warnings: bool,
) -> ProcessingResult<()> {
    use crate::io::sequence_stream::{SequenceFormat, SequenceRecord, SequenceStream};

    let mut stream = SequenceStream::open_with_hint(
        std::path::Path::new(processor.file_path()),
        SequenceFormat::Fasta,
    )
    .map_err(|e| {
        ProcessingError::with_context(
            format!("Failed to open FASTA file: {}", processor.file_path()),
            e,
        )
    })?;
    if stream.format() != SequenceFormat::Fasta {
        return Err(ProcessingError::invalid_input(format!(
            "Expected FASTA format in file: {}",
            processor.file_path()
        )));
    }

    let mut chunk: Vec<SequenceRecord> = Vec::with_capacity(CHUNK_SIZE);
    loop {
        let record = stream.next_record().map_err(|e| {
            ProcessingError::with_context(
                format!(
                    "Error reading FASTA record from file: {}",
                    processor.file_path()
                ),
                e,
            )
        })?;
        let Some(record) = record else {
            break;
        };
        chunk.push(record);

        if chunk.len() == CHUNK_SIZE {
            count_chunk(&chunk, counter, k, canonical, show_warnings, |r| r.seq())?;
            chunk.clear();
        }
    }

    if !chunk.is_empty() {
        count_chunk(&chunk, counter, k, canonical, show_warnings, |r| r.seq())?;
    }

    Ok(())
}

/// Process a FASTQ file and count k-mers (bounded record-chunk `par_iter`).
fn process_fastq_file(
    processor: &FastqProcessor,
    counter: &Arc<CompactKmerCounter>,
    k: usize,
    canonical: bool,
    show_warnings: bool,
) -> ProcessingResult<()> {
    use crate::io::sequence_stream::{SequenceFormat, SequenceRecord, SequenceStream};

    let mut stream = SequenceStream::open_with_hint(
        std::path::Path::new(processor.file_path()),
        SequenceFormat::Fastq,
    )
    .map_err(|e| {
        ProcessingError::with_context(
            format!(
                "Failed to open FASTQ file: {} ({})",
                processor.file_path(),
                processor.compression_type().name()
            ),
            e,
        )
    })?;
    let compression_name = stream.compression_type().name();
    if stream.format() != SequenceFormat::Fastq {
        return Err(ProcessingError::invalid_input(format!(
            "Expected FASTQ format in file: {}",
            processor.file_path()
        )));
    }

    let mut chunk: Vec<SequenceRecord> = Vec::with_capacity(CHUNK_SIZE);
    loop {
        let record = stream.next_record().map_err(|e| {
            ProcessingError::with_context(
                format!(
                    "Error reading FASTQ record from file: {} ({})",
                    processor.file_path(),
                    compression_name
                ),
                e,
            )
        })?;
        let Some(record) = record else {
            break;
        };
        chunk.push(record);

        if chunk.len() == CHUNK_SIZE {
            count_chunk(&chunk, counter, k, canonical, show_warnings, |r| r.seq())?;
            chunk.clear();
        }
    }

    if !chunk.is_empty() {
        count_chunk(&chunk, counter, k, canonical, show_warnings, |r| r.seq())?;
    }

    Ok(())
}

/// Output results in text format.
fn output_text_format(
    counter: &Arc<CompactKmerCounter>,
    output_path: &Path,
    quiet: bool,
    sort: bool,
    filter: &Option<CountFilter>,
) -> ProcessingResult<()> {
    use std::io::Write;

    let kmer_length = counter.get_kmer_length();
    let canonical = counter.canonical_mode();

    if !quiet {
        eprintln!("Writing results in text format...");
    }

    let mut kmers = counter.get_filtered_kmers(filter);
    let total = kmers.len();

    if sort {
        if !quiet {
            eprintln!("Sorting {} k-mers...", total);
        }
        sort_pairs_ascending(&mut kmers);
    }

    if output_path.as_os_str() == "-" {
        let stdout = std::io::stdout();
        let mut writer = std::io::BufWriter::with_capacity(
            crate::io::atomic::LARGE_BUFFER_CAPACITY,
            stdout.lock(),
        );
        write_compact_text_lines(&mut writer, &kmers, kmer_length, canonical, quiet)?;
        writer.flush().map_err(|e| {
            crate::error::ProcessingError::with_context("Failed to flush stdout text output", e)
        })?;
    } else {
        let mut writer = crate::io::atomic::AtomicFileWriter::with_capacity(
            output_path,
            crate::io::atomic::OverwritePolicy::AllowOverwrite,
            crate::io::atomic::LARGE_BUFFER_CAPACITY,
        )?;
        write_compact_text_lines(&mut writer, &kmers, kmer_length, canonical, quiet)?;
        writer.commit()?;
    }

    if !quiet {
        eprintln!("Completed writing {} k-mers", total);
    }

    Ok(())
}

fn write_compact_text_lines(
    writer: &mut dyn std::io::Write,
    kmers: &[(u128, u32)],
    kmer_length: usize,
    canonical: bool,
    quiet: bool,
) -> ProcessingResult<()> {
    let total = kmers.len();
    writeln!(
        writer,
        "# rustkmer-text v1 k={} canonical={} total={}",
        kmer_length,
        if canonical { 1 } else { 0 },
        total
    )
    .map_err(|e| crate::error::ProcessingError::with_context("Failed to write text header", e))?;

    for (idx, &(kmer, count)) in kmers.iter().enumerate() {
        let sequence = decode_kmer(kmer, kmer_length);
        writeln!(writer, "{}\t{}", sequence, count).map_err(|e| {
            crate::error::ProcessingError::with_context(
                format!("Failed to write k-mer {}: {}", idx, kmer),
                e,
            )
        })?;

        if !quiet && (idx + 1) % 100000 == 0 {
            eprintln!("Written {}/{} k-mers", idx + 1, total);
        }
    }
    Ok(())
}

/// Output results in RKDB format.
///
/// Streams entries through `CompactKmerCounter::for_each_entry`, which uses
/// the prefix-bucketed sorted path on the pure-compact table (the low-RSS
/// write that avoids materializing a full pair Vec).
fn output_binary_format(
    counter: &Arc<CompactKmerCounter>,
    output_path: &Path,
    quiet: bool,
    sort: bool,
    filter: &Option<CountFilter>,
) -> ProcessingResult<()> {
    use std::io::Write;

    if !quiet {
        eprintln!("Writing results in RKDB database format...");
    }

    let kmer_count = counter.filtered_entry_count(filter);

    if sort && !quiet {
        eprintln!("Sorting {} k-mers...", kmer_count);
    }

    let header = DatabaseHeader {
        magic: *DATABASE_MAGIC,
        version: DATABASE_VERSION,
        kmer_size: counter.get_kmer_length() as u8,
        total_kmers: kmer_count,
        sorted: sort,
        data_offset: 42,
        index_offset: 0,
        canonical: counter.canonical_mode(),
        unique_kmers: kmer_count,
        file_size: 0,
    };

    let written = if output_path.as_os_str() == "-" {
        let stdout = std::io::stdout();
        let mut writer = std::io::BufWriter::new(stdout.lock());
        let n = write_compact_records(&mut writer, &header, counter, filter, sort)?;
        writer.flush().map_err(|e| {
            KmerError::FileWriteError(format!("Failed to flush stdout binary output: {}", e))
        })?;
        n
    } else {
        let mut writer = crate::io::atomic::AtomicFileWriter::new(
            output_path,
            crate::io::atomic::OverwritePolicy::AllowOverwrite,
        )?;
        let n = write_compact_records(&mut writer, &header, counter, filter, sort)?;
        writer.commit()?;
        n
    };

    if !quiet {
        eprintln!("Completed writing {} k-mers in RKDB format", written);
    }

    Ok(())
}

/// Write v2 header and compact counter records via the canonical serializers.
fn write_compact_records<W: std::io::Write>(
    writer: &mut W,
    header: &DatabaseHeader,
    counter: &CompactKmerCounter,
    filter: &Option<CountFilter>,
    sort: bool,
) -> ProcessingResult<u64> {
    header.write_to(writer).map_err(|e| {
        KmerError::FileWriteError(format!("Failed to write database header: {}", e))
    })?;
    let written = counter.for_each_entry(filter, sort, |kmer, count| -> ProcessingResult<()> {
        KmerEntry::new(kmer, count).write_to(writer)?;
        Ok(())
    })?;
    writer
        .flush()
        .map_err(|e| KmerError::FileWriteError(format!("Failed to flush output file: {}", e)))?;
    Ok(written)
}
