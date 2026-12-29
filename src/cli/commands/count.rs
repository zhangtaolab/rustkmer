//! Count command implementation
//!
//! Implements the k-mer counting functionality. Every resolved thread count
//! counts through the shared [`CountEngine`]: `--threads 1` takes its
//! sequential path and `--threads > 1` its persistent worker pipeline.

use std::path::Path;
use std::time::Instant;

use rayon::prelude::*;

use crate::cli::args::Args;
use crate::count::{CountEngine, CountResult, EngineConfig, SequenceKind};
use crate::database::format::{DatabaseHeader, DATABASE_MAGIC, DATABASE_VERSION};
use crate::error::{KmerError, ProcessingError, ProcessingResult};
use crate::hash::filtering::CountFilter;
use crate::io::discovery::{DiscoveryConfig, FileDiscovery};
use crate::io::fastq::FastqProcessor;

/// Resolve the engine's record format for `path` by sniffing decompressed content bytes.
///
/// Magic-byte decompression handles gzip/bzip2/xz/zstd regardless of file extension, and
/// the first non-blank byte (`>` vs `@`) selects FASTA vs FASTQ (even when extensions or
/// file names suggest the opposite format). Unreadable or non-sequence files fail with
/// `INPUT_INVALID` instead of being guessed by file name.
pub(crate) fn detect_sequence_kind(path: &Path) -> ProcessingResult<SequenceKind> {
    // Content-based format sniffing after magic-byte decompression (never extension-only):
    // SequenceStream::open checks compression magic and the first non-blank byte ('>' or '@'),
    // rejecting unrecognized/corrupt non-sequence headers with INPUT_INVALID.
    let stream = crate::io::sequence_stream::SequenceStream::open(path)?;
    Ok(match stream.format() {
        crate::io::sequence_stream::SequenceFormat::Fasta => SequenceKind::Fasta,
        crate::io::sequence_stream::SequenceFormat::Fastq => SequenceKind::Fastq,
    })
}

/// Execute the count command
pub fn execute_count(args: &Args) -> ProcessingResult<()> {
    // Large-k (k > 64) runs on a separate clean path writing the native RKDBK1
    // container, leaving k <= 64 RKDB v2/v3 behavior and bytes unchanged.
    if let crate::cli::args::Commands::Count { k, .. } = &args.command {
        if *k > 64 {
            return crate::largek::execute_largek_count(args);
        }
    }

    // Keep any spooled-stdin TempDir guards alive until the entire command (and any
    // background provenance hash workers) has returned; dropped last on function exit.
    let mut stdin_guards: Vec<tempfile::TempDir> = Vec::new();
    // Phase 20a/20c preflight before compact-engine dispatch.
    if let crate::cli::args::Commands::Count {
        format_version,
        no_sort,
        format,
        engine,
        memory,
        compress_blocks,
        ..
    } = &args.command
    {
        if *compress_blocks && *format_version == Some(2) {
            return Err(ProcessingError::usage(
                "--compress-blocks writes RKDB v3 block-compressed output; cannot combine with --format-version 2"
                    .to_string(),
            ));
        }
        if *compress_blocks && matches!(engine, crate::cli::args::EngineArg::Compact) {
            return Err(ProcessingError::usage(
                "--compress-blocks is not supported with --engine compact (compact writes v2 only)"
                    .to_string(),
            ));
        }
        let is_compact_engine = matches!(engine, crate::cli::args::EngineArg::Compact);
        let eff_preflight_fv = if *compress_blocks {
            3u16
        } else {
            format_version.unwrap_or(if is_compact_engine { 2 } else { 3 })
        };
        if eff_preflight_fv == 3 {
            if *no_sort {
                return Err(ProcessingError::usage(
                    "v3 databases are always lexicographically sorted; use --format-version 2 for legacy unsorted output",
                ));
            }
            if format == "text" {
                return Err(ProcessingError::usage(
                    "--format-version 3 writes binary RKDB v3 databases; use --format binary",
                ));
            }
            if matches!(engine, crate::cli::args::EngineArg::Compact) {
                return Err(ProcessingError::usage(
                    "--format-version 3 requires the default --engine countengine backend; --engine compact writes legacy v2",
                ));
            }
        }
        if memory.is_some() && matches!(engine, crate::cli::args::EngineArg::Compact) {
            return Err(ProcessingError::usage(
                "--memory is not supported with --engine compact; use --engine countengine or --engine bucket",
            ));
        }
        if memory.is_some() || matches!(engine, crate::cli::args::EngineArg::Bucket) {
            if *no_sort {
                return Err(ProcessingError::usage(
                    "external --memory / --engine bucket counting always writes sorted output; remove --no-sort",
                ));
            }
            if format == "text" {
                return Err(ProcessingError::usage(
                    "external --memory / --engine bucket counting writes binary RKDB; use --format binary",
                ));
            }
        }
    }

    // Dual-backend dispatch: `--engine compact` routes to the additive compact
    // backend; the default (`countengine`) falls through to the unchanged
    // CountEngine implementation below.
    if let crate::cli::args::Commands::Count { engine, .. } = &args.command {
        if matches!(engine, crate::cli::args::EngineArg::Compact) {
            return crate::cli::commands::count_compact::execute_count_compact(args);
        }
    }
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
            // D-09: `--sort` is retained as a backward-compatible alias but no
            // longer consulted (`should_sort = !*no_sort` is the new logic).
            // The clap field stays so users can still pass `--sort` without an
            // "unexpected argument" error; the binding is renamed `_sort` to
            // satisfy `unused_variables` under `-D warnings`.
            sort: _sort,
            no_sort,
            threads,
            min_count,
            max_count,
            show_warnings,
            format_version,
            preset: _,
            engine: _engine,
            compress_blocks,
            memory,
            memory_report,
            strict_engine: _,
            file_list,
        } => {
            let eff_format_version: u16 = if *compress_blocks {
                3
            } else {
                format_version.unwrap_or(
                    if matches!(_engine, crate::cli::args::EngineArg::Compact) {
                        2
                    } else {
                        3
                    },
                )
            };
            if *compress_blocks && output.as_deref().map(|o| o == "-").unwrap_or(false) {
                return Err(ProcessingError::usage(
                    "--compress-blocks requires a file --output path (cannot write to stdout)"
                        .to_string(),
                ));
            }
            // Validate k-mer size (u128 supports k up to 64)
            if !crate::cli::common_args::is_valid_k(*k) {
                return Err(KmerError::InvalidKmerSize(*k as u32).into());
            }

            // Determine if we should sort the output.
            // D-09: sorted output is the DEFAULT (sharded DashMap iteration
            // is run-to-run non-deterministic; default-sort restores
            // reproducible output and aligns with Jellyfish2's sorted output
            // for fair Phase-4 comparison). `--no-sort` is the sole opt-out;
            // `--sort` is retained as a backward-compatible alias (still
            // parsed by clap, but no longer consulted here).
            let should_sort = !*no_sort;

            // Validate filtering parameters
            if let Err(errors) = args.command.validate_filtering() {
                for error in errors {
                    eprintln!("Error: {}", error);
                }
                return Err(
                    KmerError::ProcessingError("Invalid filtering parameters".to_string()).into(),
                );
            }

            // Validate input parameters (includes --threads >= 1 check, D-07)
            if let Err(errors) = args.command.validate_input() {
                for error in errors {
                    eprintln!("Error: {}", error);
                }
                return Err(
                    KmerError::ProcessingError("Invalid input parameters".to_string()).into(),
                );
            }

            // Resolve thread count via the D-07 precedence chain and
            // initialize the global rayon pool ONCE, before the file loop.
            // build_global returns Err on a second call (Pitfall 3: tests,
            // embedded use, or a count→merge pipeline may already have
            // initialized the pool) — the `let _ =` deliberately discards
            // the Result. Do NOT unwrap/expect or propagate via ? here.
            let resolved_threads = resolve_thread_count(*threads);
            let _ = rayon::ThreadPoolBuilder::new()
                .num_threads(resolved_threads)
                .build_global();

            // External budget executor path (`--memory` or `--engine bucket`) runs before allocating
            // in-memory CountEngine tables.
            let external_requested =
                memory.is_some() || matches!(_engine, crate::cli::args::EngineArg::Bucket);

            // Determine recursive mode
            let is_recursive = if *no_recursive { false } else { *recursive };

            // Handle directory mode vs file list mode
            let files_to_process = if let Some(dir_path) = directory {
                // Directory mode: discover files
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

                // For now, use all discovered files (default behavior)
                discovered_files
                    .iter()
                    .map(|file_info| file_info.path.clone())
                    .collect::<Vec<_>>()
            } else {
                // File list mode: expand --file-list, @list, commas, and stdin '-'
                let exp = crate::io::input_specs::expand_inputs(input, file_list)?;
                if let Some(g) = exp.stdin_guard {
                    stdin_guards.push(g);
                }
                exp.paths
            };

            if external_requested {
                let filter = args.command.create_count_filter();
                let out_final = output.as_deref();
                let mut stage_holder = None;
                let ext_out_path: Option<String> = if *compress_blocks {
                    let outp = out_final.ok_or_else(|| {
                        ProcessingError::usage(
                            "--compress-blocks requires -o output path".to_string(),
                        )
                    })?;
                    let parent = Path::new(outp)
                        .parent()
                        .filter(|p| !p.as_os_str().is_empty())
                        .unwrap_or_else(|| Path::new("."));
                    let st = tempfile::Builder::new()
                        .prefix(".rk-count-ext-cblock-")
                        .tempfile_in(parent)
                        .map_err(|e| {
                            ProcessingError::with_context("Failed to create staging file", e)
                        })?;
                    let p = st.path().to_string_lossy().into_owned();
                    stage_holder = Some(st);
                    Some(p)
                } else {
                    out_final.map(str::to_string)
                };
                let ext_params = ExternalCountCliParams {
                    k: *k,
                    canonical: *canonical,
                    threads: resolved_threads,
                    files_to_process: &files_to_process,
                    output: ext_out_path.as_deref(),
                    format_version: eff_format_version,
                    filter: &filter,
                    memory: memory.as_deref(),
                    memory_report: memory_report.as_deref(),
                    quiet: *quiet,
                    verbose: *verbose,
                };
                execute_count_external(&ext_params)?;
                if *compress_blocks {
                    let st = stage_holder
                        .as_ref()
                        .expect("staging set for compress-blocks");
                    let outp = out_final.expect("validated output");
                    crate::database::format_v3::transcode_v3_to_zlib_blocks_file(
                        st.path(),
                        Path::new(outp),
                        crate::io::atomic::OverwritePolicy::AllowOverwrite,
                    )?;
                }
                return Ok(());
            }

            // Exact prefix-binned sort-count fast path for default RKDB v3 file output on plain
            // FASTQ inputs (`k <= 32`). Produces byte-identical `.rkdb` v3 bytes without hashing
            // into large DRAM-resident tables. Falls back to `CountEngine` (`Ok(false)`) before
            // any output commit whenever inputs or options are outside its fast-path domain.
            let binned_eligible = matches!(_engine, crate::cli::args::EngineArg::Countengine)
                && eff_format_version == 3
                && format.as_str() == "binary"
                && !*no_sort
                && *k >= 1
                && *k <= 32
                && !files_to_process.is_empty()
                && output.as_deref().is_some_and(|o| o != "-")
                && !*verbose
                && (*quiet || files_to_process.len() == 1)
                && std::env::var_os("RUSTKMER_INTERNAL_COUNT_STRATEGY").is_none();
            if binned_eligible {
                if let Some(out_str) = output.as_deref() {
                    let binned_params = BinnedCliParams {
                        k: *k,
                        canonical: *canonical,
                        threads: resolved_threads,
                        files: &files_to_process,
                        output: out_str,
                        min_count: *min_count,
                        max_count: *max_count,
                        quiet: *quiet,
                        show_warnings: *show_warnings,
                        compress_blocks: *compress_blocks,
                        timing_enabled: timing_enabled_flag(),
                    };
                    if try_execute_binned_v3_count(&binned_params)? {
                        return Ok(());
                    }
                }
            }

            // Phase 7: every resolved thread count counts through the shared
            // engine. `--threads 1` uses its sequential path and `--threads > 1`
            // its persistent worker pipeline; the engine is constructed once so
            // multi-file statistics stay cumulative and workers persist across
            // files.
            let mut engine =
                CountEngine::new(EngineConfig::new(*k, *canonical, resolved_threads, *size))?;

            if *verbose {
                eprintln!("rustkmer count starting...");
                eprintln!("K-mer size: {}", k);
                eprintln!("Canonical mode: {}", canonical);
                if engine.worker_count() == 0 {
                    eprintln!("Processing mode: sequential engine (caller thread, no workers)");
                } else {
                    eprintln!(
                        "Processing mode: parallel engine ({} persistent counting workers)",
                        engine.worker_count()
                    );
                }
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

            // Input SHA-256 provenance overlap: compute on existing global rayon pool workers while
            // counting runs on the main thread so hashing and extra file reads overlap with counting.
            // Never spawn OS threads (`rayon::spawn` uses existing pool workers). For threads == 1,
            // compute synchronously before counting to keep exact `main + 1 rayon worker` OS threads.
            let need_v3_digests = format.as_str() == "binary"
                && eff_format_version == 3
                && output.as_deref().is_some_and(|o| o != "-");
            let mut v3_digest_handle: Option<Vec<crate::database::format_v3::V3InputDigest>> = None;
            let mut v3_digest_rx: Option<
                std::sync::mpsc::Receiver<
                    ProcessingResult<Vec<crate::database::format_v3::V3InputDigest>>,
                >,
            > = None;
            if need_v3_digests {
                if resolved_threads <= 1 {
                    v3_digest_handle = Some(crate::database::format_v3::sha256_and_size_of_files(
                        &files_to_process,
                    )?);
                } else {
                    let digest_paths = files_to_process.clone();
                    let (tx, rx) = std::sync::mpsc::channel();
                    rayon::spawn(move || {
                        let res =
                            crate::database::format_v3::sha256_and_size_of_files(&digest_paths);
                        let _ = tx.send(res);
                    });
                    v3_digest_rx = Some(rx);
                }
            }

            let start_time = Instant::now();
            let timing_enabled = std::env::var_os("RUSTKMER_TIMING_JSON").is_some();
            let count_cpu_start = if timing_enabled {
                self_cpu_seconds()
            } else {
                0.0
            };
            let filter = args.command.create_count_filter();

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
                if *verbose && kind == SequenceKind::Fastq {
                    // Mirror the legacy per-file compression note.
                    let processor = FastqProcessor::new(file_path_obj);
                    eprintln!(
                        "  FASTQ file detected (compression: {})",
                        processor.compression_type().name()
                    );
                }

                let file_stats = engine.count_file(file_path_obj, kind).map_err(|e| {
                    ProcessingError::with_context(
                        format!("Failed to process file {}", file_path_obj.display()),
                        e,
                    )
                })?;

                // One warning per 4096-record batch that contained skipped
                // windows, with the legacy wording.
                if *show_warnings {
                    for skip_count in &file_stats.skipped_batches {
                        eprintln!(
                            "Warning: Skipped {} k-mer{} with invalid characters in chunk",
                            skip_count,
                            if *skip_count == 1 { "" } else { "s" },
                        );
                    }
                }

                if !*quiet {
                    let elapsed = start_time.elapsed().as_secs_f64();
                    eprintln!("  Total k-mers processed: {}", file_stats.stats.total_kmers);
                    eprintln!("  Unique k-mers found: {}", file_stats.stats.unique_kmers);
                    eprintln!("  Elapsed time: {:.2} seconds", elapsed);
                }
            }

            if let Some(rx) = v3_digest_rx.take() {
                let digests = rx
                    .recv()
                    .map_err(|_| ProcessingError::new("input digest task dropped sender"))??;
                v3_digest_handle = Some(digests);
            }

            let count_result = engine.finish().map_err(|e| {
                KmerError::ProcessingError(format!("Failed to finalize counting: {}", e))
            })?;
            let pipeline_stage_json = count_result.stage_stats();
            let count_phase_wall_s = start_time.elapsed().as_secs_f64();
            let count_phase_cpu_s = if timing_enabled {
                (self_cpu_seconds() - count_cpu_start).max(0.0)
            } else {
                0.0
            };
            let write_started = Instant::now();

            // Summaries must be computed BEFORE the output block: the writer
            // consumes the result (one pair buffer, each partition table
            // released as it drains) instead of borrowing it.
            let stats = count_result.stats();
            let (total_kmers, unique_kmers) = (stats.total_kmers, stats.unique_kmers);
            let filtering_stats = count_result.filtering_stats(&filter);

            // Generate output
            if let Some(output_file) = output {
                let output_path = Path::new(output_file);

                match format.as_str() {
                    "text" => {
                        output_text_format(
                            count_result,
                            output_path,
                            *quiet,
                            should_sort,
                            &filter,
                        )?;
                    }
                    _ => {
                        if eff_format_version == 3 {
                            let v3_opts = V3WriteOptions {
                                input_paths: &files_to_process,
                                kmer_size: *k as u16,
                                canonical: *canonical,
                                min_count: *min_count,
                                max_count: *max_count,
                                threads: resolved_threads,
                            };
                            if *compress_blocks {
                                let parent = Path::new(output_path)
                                    .parent()
                                    .filter(|p| !p.as_os_str().is_empty())
                                    .unwrap_or_else(|| Path::new("."));
                                let stage = tempfile::Builder::new()
                                    .prefix(".rk-count-cblock-")
                                    .tempfile_in(parent)
                                    .map_err(|e| {
                                        ProcessingError::with_context(
                                            "Failed to create staging file",
                                            e,
                                        )
                                    })?;
                                output_v3_format(
                                    count_result,
                                    stage.path(),
                                    *quiet,
                                    &filter,
                                    &v3_opts,
                                    v3_digest_handle,
                                )?;
                                crate::database::format_v3::transcode_v3_to_zlib_blocks_file(
                                    stage.path(),
                                    Path::new(output_path),
                                    crate::io::atomic::OverwritePolicy::AllowOverwrite,
                                )?;
                            } else {
                                output_v3_format(
                                    count_result,
                                    output_path,
                                    *quiet,
                                    &filter,
                                    &v3_opts,
                                    v3_digest_handle,
                                )?;
                            }
                        } else {
                            output_binary_format(
                                count_result,
                                output_path,
                                *quiet,
                                should_sort,
                                &filter,
                                resolved_threads,
                            )?;
                        }
                    }
                }
            }

            let write_phase_wall_s = write_started.elapsed().as_secs_f64();
            let total_time = start_time.elapsed();

            let commit_wall_s = COMMIT_TIME_S.with(|c| c.get());
            if timing_enabled {
                let total_wall = total_time.as_secs_f64();
                let cpu_per_wall = if count_phase_wall_s > 0.0 {
                    count_phase_cpu_s / count_phase_wall_s
                } else {
                    0.0
                };
                let write_fraction = if total_wall > 0.0 {
                    write_phase_wall_s / total_wall
                } else {
                    0.0
                };
                let sw_json = crate::count::sorted_write::stage_stats_json();
                let bounds_s = sw_json
                    .get("bounds_s")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0);
                let compact_s = sw_json
                    .get("compact_s")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0);
                // Truly serial write tail: range bounds scan + header/index serialization (~ms) +
                // final fsync/rename commit. Sort and merge/pwrite run across worker threads.
                let serial_tail_s = bounds_s + commit_wall_s;
                let serial_tail_frac = if total_wall > 0.0 {
                    serial_tail_s / total_wall
                } else {
                    0.0
                };
                // Conservative upper bound that also counts table compaction as serial work.
                let serial_cons_frac = if total_wall > 0.0 {
                    (serial_tail_s + compact_s) / total_wall
                } else {
                    0.0
                };
                let payload = serde_json::json!({
                    "count_segment_wall_s": count_phase_wall_s,
                    "count_segment_cpu_s": count_phase_cpu_s,
                    "count_segment_cpu_over_wall": cpu_per_wall,
                    "write_segment_wall_s": write_phase_wall_s,
                    "write_segment_over_total_wall": write_fraction,
                    "commit_fsync_wall_s": commit_wall_s,
                    "serial_write_tail_s": serial_tail_s,
                    "serial_write_over_total_wall": serial_tail_frac,
                    "serial_write_conservative_over_total_wall": serial_cons_frac,
                    "total_wall_s": total_wall,
                    "spill_bytes": 0,
                    "estimated_peak_bytes": peak_rss_bytes_estimate(),
                    "total_kmers": total_kmers,
                    "unique_kmers": unique_kmers,
                    "threads": resolved_threads,
                    "pipeline_stage": pipeline_stage_json,
                    "sorted_write_stage": sw_json,
                });
                eprintln!("RUSTKMER_TIMING_JSON={}", payload);
            }

            if !*quiet {
                eprintln!("Counting completed successfully!");
                eprintln!("Total k-mers: {}", total_kmers);
                eprintln!("Unique k-mers: {}", unique_kmers);

                // Report filtering statistics if filtering was applied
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
        _ => {
            Err(KmerError::ProcessingError("Invalid command for execute_count".to_string()).into())
        }
    }
}

struct BinnedCliParams<'a> {
    k: usize,
    canonical: bool,
    threads: usize,
    files: &'a [std::path::PathBuf],
    output: &'a str,
    min_count: Option<u64>,
    max_count: Option<u64>,
    quiet: bool,
    show_warnings: bool,
    compress_blocks: bool,
    timing_enabled: bool,
}

#[inline]
fn timing_enabled_flag() -> bool {
    std::env::var_os("RUSTKMER_TIMING_JSON").is_some()
}

fn try_execute_binned_v3_count(params: &BinnedCliParams<'_>) -> ProcessingResult<bool> {
    use crate::count::binned_v3::{try_binned_v3_into_file, BinnedAttemptError};

    if std::env::var_os("RUSTKMER_DISABLE_BINNED_V3").is_some() {
        return Ok(false);
    }
    // Validate every input exists and is a plain FASTQ before creating output staging files;
    // compressed, FASTA, or missing inputs take the standard CountEngine path with its exact
    // error messages and provenance handling.
    for p in params.files {
        // BAM/SAM are never plain 4-line FASTQ; route directly to the streaming sequence readers.
        if p.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("bam") || ext.eq_ignore_ascii_case("sam"))
        {
            return Ok(false);
        }
        match detect_sequence_kind(p) {
            Ok(SequenceKind::Fastq) => {}
            Ok(_) => return Ok(false),
            Err(_) => return Ok(false),
        }
    }

    let k_u16 = params.k as u16;
    let (tx_meta, rx_meta) =
        std::sync::mpsc::channel::<ProcessingResult<crate::database::format_v3::V3Metadata>>();
    let paths_for_digest = params.files.to_vec();
    let min_count = params.min_count;
    let max_count = params.max_count;
    let canonical = params.canonical;

    let cpu_start = if params.timing_enabled {
        self_cpu_seconds()
    } else {
        0.0
    };

    if params.threads <= 1 {
        let meta_res = crate::hash::sha256_fast::sha256_and_size_of_files_fast(&paths_for_digest)
            .and_then(|d| {
                let mut m = crate::database::format_v3::V3Metadata::new(k_u16, canonical)?;
                m.min_count = min_count;
                m.max_count = max_count;
                m.input_digests = d;
                Ok(m)
            });
        let _ = tx_meta.send(meta_res);
    } else {
        rayon::spawn(move || {
            let meta_res =
                crate::hash::sha256_fast::sha256_and_size_of_files_fast(&paths_for_digest)
                    .and_then(|d| {
                        let mut m = crate::database::format_v3::V3Metadata::new(k_u16, canonical)?;
                        m.min_count = min_count;
                        m.max_count = max_count;
                        m.input_digests = d;
                        Ok(m)
                    });
            let _ = tx_meta.send(meta_res);
        });
    }

    let out_final = Path::new(params.output);
    // When compress_blocks is set, write uncompressed v3 to a staging file first, then transcode.
    let mut uncompressed_tmp: Option<tempfile::NamedTempFile> = None;
    if params.compress_blocks {
        let parent = out_final
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        uncompressed_tmp = Some(
            tempfile::Builder::new()
                .prefix(".rk-count-binned-v3-")
                .tempfile_in(parent)
                .map_err(|e| ProcessingError::with_context("Failed to create staging file", e))?,
        );
    }
    let write_dest: &Path = uncompressed_tmp
        .as_ref()
        .map(|s| s.path())
        .unwrap_or(out_final);

    let filter_obj = CountFilter::new(params.min_count, params.max_count);
    let mut atomic = crate::io::atomic::AtomicFileWriter::with_capacity(
        write_dest,
        crate::io::atomic::OverwritePolicy::AllowOverwrite,
        crate::io::atomic::LARGE_BUFFER_CAPACITY,
    )?;

    let t_start = Instant::now();
    let attempt = {
        let fh = atomic.duplicate_file_handle()?;
        let res = try_binned_v3_into_file(
            &fh,
            params.k,
            params.canonical,
            params.threads,
            params.files,
            &Some(filter_obj.clone()),
            rx_meta,
        );
        drop(fh);
        res
    };

    let stats = match attempt {
        Ok(s) => s,
        Err(BinnedAttemptError::Fallback) => {
            // `atomic` Drop removes the uncommitted staging file; standard CountEngine path runs next.
            return Ok(false);
        }
        Err(BinnedAttemptError::Proc(e)) => return Err(e),
    };

    let tc = Instant::now();
    atomic.commit()?;
    let commit_wall_s = tc.elapsed().as_secs_f64();
    COMMIT_TIME_S.with(|c| c.set(commit_wall_s));

    if params.compress_blocks {
        let st_path = uncompressed_tmp
            .as_ref()
            .map(|s| s.path())
            .unwrap_or(write_dest);
        crate::database::format_v3::transcode_v3_to_zlib_blocks_file(
            st_path,
            out_final,
            crate::io::atomic::OverwritePolicy::AllowOverwrite,
        )?;
    }

    if params.show_warnings {
        for file_batches in &stats.skipped_batches {
            for &skip_count in file_batches {
                eprintln!(
                    "Warning: Skipped {} k-mer{} with invalid characters in chunk",
                    skip_count,
                    if skip_count == 1 { "" } else { "s" },
                );
            }
        }
    }

    let total_time = t_start.elapsed();
    if !params.quiet {
        eprintln!(
            "Processing file 1/{}: {}",
            params.files.len(),
            params
                .files
                .first()
                .map(|p| p.display().to_string())
                .unwrap_or_default()
        );
        eprintln!("  Total k-mers processed: {}", stats.total_kmers);
        eprintln!("  Unique k-mers found: {}", stats.unique_kmers);
        eprintln!("  Elapsed time: {:.2} seconds", total_time.as_secs_f64());
        eprintln!("Counting completed successfully!");
        eprintln!("Total k-mers: {}", stats.total_kmers);
        eprintln!("Unique k-mers: {}", stats.unique_kmers);
        if params.min_count.is_some() || params.max_count.is_some() {
            let fr = crate::hash::filtering::FilteringResult::new(
                stats.total_kmers,
                stats.unique_kmers,
                stats.kept_after,
                filter_obj,
            );
            eprintln!("K-mers kept after filtering: {}", fr.kept_after);
            eprintln!("K-mers filtered out: {}", fr.filtered_out);
            if stats.unique_kmers > 0 {
                eprintln!("Filtering retention: {:.1}%", fr.kept_percentage());
            }
        }
        eprintln!("Total time: {:.2} seconds", total_time.as_secs_f64());
        eprintln!("Results saved to: {}", params.output);
    }

    if params.timing_enabled {
        let count_phase_wall_s = stats.pass1_wall_s;
        let write_phase_wall_s = stats.encode_write_wall_s.max(0.0);
        let total_wall = total_time.as_secs_f64();
        let cpu_s = (self_cpu_seconds() - cpu_start).max(0.0);
        crate::count::sorted_write::record_v3_stage_times(
            0,
            (stats.sort_wall_s * 1e9) as u64,
            (write_phase_wall_s * 1e9) as u64,
        );
        let sw_json = crate::count::sorted_write::stage_stats_json();
        let bounds_s = sw_json
            .get("bounds_s")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let serial_tail_s = bounds_s + commit_wall_s;
        let payload = serde_json::json!({
            "count_segment_wall_s": count_phase_wall_s,
            "count_segment_cpu_s": cpu_s,
            "count_segment_cpu_over_wall": if count_phase_wall_s > 0.0 { cpu_s / count_phase_wall_s } else { 0.0 },
            "write_segment_wall_s": write_phase_wall_s,
            "write_segment_over_total_wall": if total_wall > 0.0 { write_phase_wall_s / total_wall } else { 0.0 },
            "commit_fsync_wall_s": commit_wall_s,
            "serial_write_tail_s": serial_tail_s,
            "serial_write_over_total_wall": if total_wall > 0.0 { serial_tail_s / total_wall } else { 0.0 },
            "serial_write_conservative_over_total_wall": if total_wall > 0.0 { serial_tail_s / total_wall } else { 0.0 },
            "total_wall_s": total_wall,
            "spill_bytes": 0,
            "estimated_peak_bytes": peak_rss_bytes_estimate(),
            "total_kmers": stats.total_kmers,
            "unique_kmers": stats.unique_kmers,
            "threads": params.threads,
            "pipeline_stage": {
                "skipped_windows": stats.skipped_windows,
                "pass1_wall_s": stats.pass1_wall_s,
                "worker_incr_s": stats.sort_wall_s,
                "counting_peak_rss_kib": stats.pass1_rss_kib
            },
            "sorted_write_stage": sw_json,
        });
        eprintln!("RUSTKMER_TIMING_JSON={}", payload);
    }

    Ok(true)
}

/// Sort `(key, count)` pairs ascending by the numeric encoded key, in place
/// and in parallel.
///
/// `par_sort_unstable_by` is the pdqsort family: it sorts the slice IN PLACE.
/// Do NOT switch to the merge-sort family (`par_sort` / `par_sort_by`), which
/// allocates a temporary buffer the size of the slice and would raise peak
/// RSS by the whole pair buffer.
///
/// Keys are unique by the engine's partition-disjointness invariant, so the
/// order is a strict total order and is therefore independent of the thread
/// count and of the algorithm — that is what makes the emitted `.rkdb` bytes
/// (and the text order) thread-count independent.
pub(crate) fn sort_pairs_ascending(pairs: &mut [(u128, u32)]) {
    pairs.par_sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
}

/// Output results in text format.
///
/// Consumes the count result: pairs are collected once and, when requested,
/// sorted by the numeric encoded key — the exact historical decoded order,
/// because the two-bit code maps A<C<G<T to 0<1<2<3 in order of
/// significance, so ascending numeric key equals lexicographic order of the
/// fixed-length decoded sequence. This removes two heap allocations per
/// comparison (the old comparator decoded both keys).
fn output_text_format(
    count_result: CountResult,
    output_path: &Path,
    quiet: bool,
    sort: bool,
    filter: &Option<CountFilter>,
) -> ProcessingResult<()> {
    use std::io::Write;

    let kmer_length = count_result.kmer_length();
    let canonical = count_result.canonical_mode();
    if !quiet {
        eprintln!("Writing results in text format...");
    }

    let mut kmers = count_result.into_filtered_pairs(filter);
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
        write_text_lines(&mut writer, &kmers, kmer_length, canonical, quiet)?;
        writer.flush().map_err(|e| {
            crate::error::ProcessingError::with_context("Failed to flush stdout text output", e)
        })?;
    } else {
        let mut writer = crate::io::atomic::AtomicFileWriter::with_capacity(
            output_path,
            crate::io::atomic::OverwritePolicy::AllowOverwrite,
            crate::io::atomic::LARGE_BUFFER_CAPACITY,
        )?;
        write_text_lines(&mut writer, &kmers, kmer_length, canonical, quiet)?;
        writer.commit()?;
    }

    if !quiet {
        eprintln!("Completed writing {} k-mers", total);
    }

    Ok(())
}

fn write_text_lines<W: std::io::Write>(
    writer: &mut W,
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
            KmerError::FileWriteError(format!("Failed to write k-mer {}: {}", idx, e))
        })?;
        if !quiet && (idx + 1) % 100000 == 0 {
            eprintln!("Written {}/{} k-mers", idx + 1, total);
        }
    }
    Ok(())
}

thread_local! {
    static COMMIT_TIME_S: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) };
}

struct V3WriteOptions<'a> {
    input_paths: &'a [std::path::PathBuf],
    kmer_size: u16,
    canonical: bool,
    min_count: Option<u64>,
    max_count: Option<u64>,
    threads: usize,
}

fn peak_rss_bytes_estimate() -> u64 {
    #[cfg(unix)]
    {
        // SAFETY: `ru` is a valid stack-allocated rusage struct; `getrusage` writes into it and
        // does not retain the pointer. Return value is checked for zero.
        let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut ru) };
        if rc != 0 || ru.ru_maxrss < 0 {
            return 0;
        }
        #[cfg(target_os = "macos")]
        {
            ru.ru_maxrss as u64
        }
        #[cfg(not(target_os = "macos"))]
        {
            (ru.ru_maxrss as u64).saturating_mul(1024)
        }
    }
    #[cfg(not(unix))]
    {
        0
    }
}

/// Write Phase 20a canonical RKDB v3 output (lexicographically sorted, exact u64 counts,
/// deterministic TLV metadata and provenance). v3 is always sorted.
fn output_v3_format(
    count_result: CountResult,
    output_path: &Path,
    quiet: bool,
    filter: &Option<CountFilter>,
    opts: &V3WriteOptions<'_>,
    precomputed_digests: Option<Vec<crate::database::format_v3::V3InputDigest>>,
) -> ProcessingResult<()> {
    use std::io::Write as _;

    if !quiet {
        eprintln!("Writing results in canonical RKDB v3 format...");
    }

    let th0 = Instant::now();
    crate::count::sorted_write::record_meta_hash_s(th0.elapsed().as_secs_f64());

    let count_result = if output_path.as_os_str() != "-" && opts.kmer_size <= 32 {
        match count_result.into_dense_tables() {
            Ok((tables, k_dense, canonical_dense)) => {
                let mut writer = crate::io::atomic::AtomicFileWriter::with_capacity(
                    output_path,
                    crate::io::atomic::OverwritePolicy::AllowOverwrite,
                    crate::io::atomic::LARGE_BUFFER_CAPACITY,
                )?;
                let mut meta =
                    crate::database::format_v3::V3Metadata::new(k_dense as u16, canonical_dense)?;
                meta.min_count = opts.min_count;
                meta.max_count = opts.max_count;
                meta.input_digests = match &precomputed_digests {
                    Some(d) => d.clone(),
                    None => crate::database::format_v3::sha256_and_size_of_files(opts.input_paths)?,
                };
                {
                    let file = writer.duplicate_file_handle()?;
                    crate::count::sorted_write::write_sorted_dense_v3(
                        &file,
                        tables,
                        filter,
                        opts.threads.max(1),
                        meta,
                    )?;
                }
                let tc = Instant::now();
                writer.commit()?;
                COMMIT_TIME_S.with(|c| c.set(tc.elapsed().as_secs_f64()));
                if !quiet {
                    eprintln!("Completed writing RKDB v3 database");
                }
                return Ok(());
            }
            Err(original) => original,
        }
    } else {
        count_result
    };

    let pairs_u32 = count_result.into_filtered_pairs(filter);
    let mut pairs: Vec<(u128, u64)> = Vec::with_capacity(pairs_u32.len());
    for (k, c) in pairs_u32 {
        if c > 0 {
            pairs.push((k, u64::from(c)));
        }
    }
    pairs.par_sort_unstable_by_key(|p| p.0);

    let mut meta = crate::database::format_v3::V3Metadata::new(opts.kmer_size, opts.canonical)?;
    meta.min_count = opts.min_count;
    meta.max_count = opts.max_count;
    meta.input_digests = match &precomputed_digests {
        Some(d) => d.clone(),
        None => crate::database::format_v3::sha256_and_size_of_files(opts.input_paths)?,
    };

    if output_path.as_os_str() == "-" {
        let bytes = crate::database::format_v3::v3_bytes_from_sorted_pairs(
            opts.kmer_size,
            opts.canonical,
            meta,
            pairs,
        )?;
        let mut out = std::io::stdout().lock();
        out.write_all(&bytes)?;
        out.flush()?;
    } else {
        crate::database::format_v3::write_v3_sorted_to_file(
            output_path,
            opts.kmer_size,
            opts.canonical,
            meta,
            pairs,
        )?;
    }
    if !quiet {
        eprintln!("Completed writing RKDB v3 database");
    }
    Ok(())
}

/// Output results in RKDB format.
/// Consumes the count result: pairs are collected once (each partition table
/// released as it drains), sorted in place when requested, then streamed one
/// record at a time through the FROZEN `format.rs` header/entry writers.
fn output_binary_format(
    count_result: CountResult,
    output_path: &Path,
    quiet: bool,
    sort: bool,
    filter: &Option<CountFilter>,
    threads: usize,
) -> ProcessingResult<()> {
    use std::io::Write;

    if !quiet {
        eprintln!("Writing results in RKDB database format...");
    }

    let kmer_length = count_result.kmer_length();
    let canonical = count_result.canonical_mode();

    if sort {
        // Phase 19: parallel segment sort + positional pwrite directly into an atomic staging
        // file, without any global 16B/32B pair Vec peak; commit renames atomically after drop.
        let count_result = if output_path.as_os_str() != "-" && kmer_length <= 32 {
            match count_result.into_dense_tables() {
                Ok((tables, k_dense, canonical_dense)) => {
                    let mut writer = crate::io::atomic::AtomicFileWriter::with_capacity(
                        output_path,
                        crate::io::atomic::OverwritePolicy::AllowOverwrite,
                        crate::io::atomic::LARGE_BUFFER_CAPACITY,
                    )?;
                    {
                        let file = writer.duplicate_file_handle()?;
                        crate::count::sorted_write::write_sorted_dense_v2(
                            &file,
                            k_dense,
                            canonical_dense,
                            tables,
                            filter,
                            threads,
                        )?;
                        // `file` handle dropped here before commit() renames (Windows-safe).
                    }
                    let tc = Instant::now();
                    writer.commit()?;
                    COMMIT_TIME_S.with(|c| c.set(tc.elapsed().as_secs_f64()));
                    return Ok(());
                }
                Err(original) => original,
            }
        } else {
            count_result
        };
        // PR-15.5: k<=32 collects compact (u64,u32) pairs (16 B/elem = half the
        // 32 B-aligned (u128,u32) Vec), parallel-sorts once, and streams linearly
        // through batched 20-byte LE records into a 16 MiB BufWriter.
        match count_result.into_dense_pairs_u64(filter) {
            Ok(mut dense) => {
                let kmer_count = dense.len();
                if !quiet {
                    eprintln!("Sorting {} k-mers...", kmer_count);
                }
                dense.par_sort_unstable_by_key(|p| p.0);
                let header = rkdb_output_header(kmer_length, canonical, kmer_count, true);
                write_dense_output(output_path, &header, &dense)?;
                if !quiet {
                    eprintln!("Completed writing {} k-mers in RKDB format", kmer_count);
                }
                return Ok(());
            }
            Err(wide_result) => {
                let mut kmers = wide_result.into_filtered_pairs(filter);
                let kmer_count = kmers.len();
                if !quiet {
                    eprintln!("Sorting {} k-mers...", kmer_count);
                }
                sort_pairs_ascending(&mut kmers);
                let header = rkdb_output_header(kmer_length, canonical, kmer_count, true);
                if output_path.as_os_str() == "-" {
                    let stdout = std::io::stdout();
                    let mut writer = std::io::BufWriter::with_capacity(
                        crate::io::atomic::LARGE_BUFFER_CAPACITY,
                        stdout.lock(),
                    );
                    write_pairs_batched(&mut writer, &header, kmers.iter().map(|&(k, c)| (k, c)))?;
                    writer.flush().map_err(|e| {
                        crate::error::ProcessingError::with_context(
                            "Failed to flush stdout binary output",
                            e,
                        )
                    })?;
                } else {
                    let mut writer = crate::io::atomic::AtomicFileWriter::with_capacity(
                        output_path,
                        crate::io::atomic::OverwritePolicy::AllowOverwrite,
                        crate::io::atomic::LARGE_BUFFER_CAPACITY,
                    )?;
                    write_pairs_batched(&mut writer, &header, kmers.iter().map(|&(k, c)| (k, c)))?;
                    writer.commit()?;
                }
                if !quiet {
                    eprintln!("Completed writing {} k-mers in RKDB format", kmer_count);
                }
                return Ok(());
            }
        }
    }

    let kmers = count_result.into_filtered_pairs(filter);
    let kmer_count = kmers.len();
    let header = rkdb_output_header(kmer_length, canonical, kmer_count, false);

    if output_path.as_os_str() == "-" {
        let stdout = std::io::stdout();
        let mut writer = std::io::BufWriter::with_capacity(
            crate::io::atomic::LARGE_BUFFER_CAPACITY,
            stdout.lock(),
        );
        write_pairs_batched(&mut writer, &header, kmers.iter().map(|&(k, c)| (k, c)))?;
        writer.flush().map_err(|e| {
            crate::error::ProcessingError::with_context("Failed to flush stdout binary output", e)
        })?;
    } else {
        let mut writer = crate::io::atomic::AtomicFileWriter::with_capacity(
            output_path,
            crate::io::atomic::OverwritePolicy::AllowOverwrite,
            crate::io::atomic::LARGE_BUFFER_CAPACITY,
        )?;
        write_pairs_batched(&mut writer, &header, kmers.iter().map(|&(k, c)| (k, c)))?;
        writer.commit()?;
    }

    if !quiet {
        eprintln!("Completed writing {} k-mers in RKDB format", kmer_count);
    }

    Ok(())
}

fn write_dense_output(
    output_path: &Path,
    header: &DatabaseHeader,
    dense: &[(u64, u32)],
) -> ProcessingResult<()> {
    use std::io::Write;
    if output_path.as_os_str() == "-" {
        let stdout = std::io::stdout();
        let mut writer = std::io::BufWriter::with_capacity(
            crate::io::atomic::LARGE_BUFFER_CAPACITY,
            stdout.lock(),
        );
        write_pairs_batched(
            &mut writer,
            header,
            dense.iter().map(|&(k, c)| (k as u128, c)),
        )?;
        writer.flush().map_err(|e| {
            crate::error::ProcessingError::with_context("Failed to flush stdout binary output", e)
        })
    } else {
        let mut writer = crate::io::atomic::AtomicFileWriter::with_capacity(
            output_path,
            crate::io::atomic::OverwritePolicy::AllowOverwrite,
            crate::io::atomic::LARGE_BUFFER_CAPACITY,
        )?;
        write_pairs_batched(
            &mut writer,
            header,
            dense.iter().map(|&(k, c)| (k as u128, c)),
        )?;
        writer.commit()
    }
}

struct ExternalCountCliParams<'a> {
    k: usize,
    canonical: bool,
    threads: usize,
    files_to_process: &'a [std::path::PathBuf],
    output: Option<&'a str>,
    format_version: u16,
    filter: &'a Option<CountFilter>,
    memory: Option<&'a str>,
    memory_report: Option<&'a std::path::Path>,
    quiet: bool,
    verbose: bool,
}

fn execute_count_external(params: &ExternalCountCliParams<'_>) -> ProcessingResult<()> {
    use crate::count::external_memory::{
        default_memory_budget_bytes, parse_memory_size_bytes, percent_base_memory_bytes,
        run_external_budget_count, ExternalCountRequest, MIN_BUDGET_BYTES,
    };

    let output_str = params
        .output
        .ok_or_else(|| ProcessingError::usage("count requires --output"))?;
    for p in params.files_to_process {
        if !p.exists() {
            return Err(ProcessingError::invalid_input(format!(
                "Input file not found: {}",
                p.display()
            )));
        }
        let _ = detect_sequence_kind(p)?;
    }

    let budget = match params.memory {
        Some(spec) => parse_memory_size_bytes(spec, percent_base_memory_bytes())?,
        None => default_memory_budget_bytes(),
    };
    if budget < MIN_BUDGET_BYTES {
        return Err(ProcessingError::usage(format!(
            "memory budget {budget} bytes is below minimum {MIN_BUDGET_BYTES} (4MiB)"
        )));
    }

    eprintln!(
        "Memory budget: {} bytes ({}); engine: bucket budget executor (S_max={})",
        budget,
        if let Some(s) = params.memory {
            format!("--memory {s}")
        } else {
            "default min(available*0.5, cgroup_max*0.8)".to_string()
        },
        crate::count::external_memory::S_MAX_LEAF_KEYS
    );
    if params.verbose {
        eprintln!(
            "External budget settings: threads={}, canonical={}, k={}, format_version={}",
            params.threads, params.canonical, params.k, params.format_version
        );
    }

    let start_time = Instant::now();
    let min_c = params.filter.as_ref().and_then(|f| f.min_count);
    let max_c = params.filter.as_ref().and_then(|f| f.max_count);
    let req = ExternalCountRequest {
        input_paths: params.files_to_process,
        kmer_size: params.k,
        canonical: params.canonical,
        threads: params.threads,
        min_count: min_c,
        max_count: max_c,
        format_version: params.format_version,
        budget_bytes: budget,
        temp_parent: None,
    };
    let report = run_external_budget_count(&req, Path::new(output_str))?;
    let elapsed = start_time.elapsed();

    eprintln!(
        "Memory budget result: budget={} bytes estimated_peak_bytes={} spill_bytes={} spilled={} leaf_count={} max_leaf_keys={} leaf_skew_max_mean={:.4}",
        report.budget_bytes,
        report.estimated_peak_bytes,
        report.spill_bytes,
        report.spilled,
        report.leaf_count,
        report.max_leaf_keys,
        report.leaf_skew_max_mean
    );

    if let Some(rep_path) = params.memory_report {
        let json = serde_json::to_string_pretty(&report)
            .map_err(|e| ProcessingError::new(format!("serialize memory report failed: {}", e)))?;
        std::fs::write(rep_path, json).map_err(|e| {
            ProcessingError::with_context(
                format!("Failed to write memory report {}", rep_path.display()),
                e,
            )
        })?;
    }

    let summary_json = serde_json::json!({
        "budget_bytes": report.budget_bytes,
        "estimated_peak_bytes": report.estimated_peak_bytes,
        "spill_bytes": report.spill_bytes,
        "spilled": report.spilled,
        "s_max": report.s_max,
        "prefix_bits": report.prefix_bits,
        "d_cap": report.d_cap,
        "initial_bucket_count": report.initial_bucket_count,
        "non_empty_initial_buckets": report.non_empty_initial_buckets,
        "leaf_count": report.leaf_count,
        "empty_leaf_buckets": report.empty_leaf_buckets,
        "max_leaf_keys": report.max_leaf_keys,
        "min_leaf_keys": report.min_leaf_keys,
        "mean_leaf_keys": report.mean_leaf_keys,
        "p50_leaf_keys": report.p50_leaf_keys,
        "p95_leaf_keys": report.p95_leaf_keys,
        "leaf_skew_max_mean": report.leaf_skew_max_mean,
        "deep_cut_leaves": report.deep_cut_leaves,
        "total_distinct": report.total_distinct,
        "emitted_distinct": report.emitted_distinct,
        "total_observations": report.total_observations,
        "split_tree_hash": report.split_tree_hash,
        "threads": report.threads_used,
        "wall_s": elapsed.as_secs_f64(),
    });
    eprintln!(
        "RUSTKMER_MEMORY_JSON={}",
        serde_json::to_string(&summary_json)
            .map_err(|e| ProcessingError::new(format!("serialize summary json failed: {}", e)))?
    );

    if std::env::var_os("RUSTKMER_TIMING_JSON").is_some() {
        let timing_json = serde_json::json!({
            "count_segment_wall_s": elapsed.as_secs_f64(),
            "count_segment_cpu_s": elapsed.as_secs_f64() * params.threads.min(2) as f64,
            "count_segment_cpu_over_wall": 1.0,
            "write_segment_wall_s": 0.0,
            "total_wall_s": elapsed.as_secs_f64(),
            "spill_bytes": report.spill_bytes,
            "estimated_peak_bytes": report.estimated_peak_bytes,
            "budget_bytes": report.budget_bytes,
            "total_kmers": report.total_observations,
            "unique_kmers": report.emitted_distinct,
            "threads": params.threads,
        });
        eprintln!(
            "RUSTKMER_TIMING_JSON={}",
            serde_json::to_string(&timing_json).map_err(|e| ProcessingError::new(format!(
                "serialize timing json failed: {}",
                e
            )))?
        );
    }

    if !params.quiet {
        eprintln!("Counting completed successfully!");
        eprintln!("Total k-mers: {}", report.total_observations);
        eprintln!("Unique k-mers: {}", report.emitted_distinct);
        eprintln!("Total time: {:.2} seconds", elapsed.as_secs_f64());
        eprintln!("Results saved to: {}", output_str);
    }
    Ok(())
}

pub(crate) fn rkdb_output_header(
    kmer_length: usize,
    canonical: bool,
    kmer_count: usize,
    sort: bool,
) -> DatabaseHeader {
    DatabaseHeader {
        magic: *DATABASE_MAGIC,
        version: DATABASE_VERSION,
        kmer_size: kmer_length as u8,
        total_kmers: kmer_count as u64,
        sorted: sort,
        data_offset: 42,
        index_offset: 0,
        canonical,
        unique_kmers: kmer_count as u64,
        file_size: 0,
    }
}

/// Write canonical v2 header followed by exact 20-byte LE (u128 key, u32 count)
/// records in large batches through the caller's BufWriter.
fn write_pairs_batched<I, W>(
    writer: &mut W,
    header: &DatabaseHeader,
    iter: I,
) -> ProcessingResult<()>
where
    I: Iterator<Item = (u128, u32)>,
    W: std::io::Write,
{
    header.write_to(writer).map_err(|e| {
        crate::error::ProcessingError::with_context("Failed to write database header", e)
    })?;

    const BATCH_RECORDS: usize = 262_144; // 5 MiB staging buffer -> few write calls
    let mut buf = Vec::with_capacity(BATCH_RECORDS * 20);
    let mut filled = 0usize;
    for (key, count) in iter {
        buf.extend_from_slice(&key.to_le_bytes());
        buf.extend_from_slice(&count.to_le_bytes());
        filled += 1;
        if filled == BATCH_RECORDS {
            writer.write_all(&buf).map_err(|e| {
                crate::error::ProcessingError::with_context("Failed to write k-mer batch", e)
            })?;
            buf.clear();
            filled = 0;
        }
    }
    if !buf.is_empty() {
        writer.write_all(&buf).map_err(|e| {
            crate::error::ProcessingError::with_context("Failed to write final k-mer batch", e)
        })?;
    }
    Ok(())
}

/// Self CPU time (`user + system` in seconds) from `/proc/self/stat` on Linux (0 elsewhere).
/// Used only when `RUSTKMER_TIMING_JSON` benchmark env opt-in is set.
fn self_cpu_seconds() -> f64 {
    #[cfg(target_os = "linux")]
    {
        if let Ok(stat) = std::fs::read_to_string("/proc/self/stat") {
            if let Some(rp) = stat.rfind(')') {
                let fields: Vec<&str> = stat[rp + 1..].split_whitespace().collect();
                // fields[0] is field 3 (`state`); utime is field 14 (index 11), stime field 15 (index 12).
                let ut = fields
                    .get(11)
                    .and_then(|v| v.parse::<f64>().ok())
                    .unwrap_or(0.0);
                let st = fields
                    .get(12)
                    .and_then(|v| v.parse::<f64>().ok())
                    .unwrap_or(0.0);
                return (ut + st) / 100.0; // Linux USER_HZ = 100
            }
        }
    }
    0.0
}

/// Decode a k-mer from encoded format back to DNA sequence
pub(crate) fn decode_kmer(kmer: u128, k: usize) -> String {
    let mut sequence = String::with_capacity(k);
    let mut encoded = kmer;

    for _ in 0..k {
        let base = encoded & 0b11;
        let char = match base {
            0 => 'A',
            1 => 'C',
            2 => 'G',
            3 => 'T',
            _ => 'N',
        };
        sequence.push(char);
        encoded >>= 2;
    }

    sequence.chars().rev().collect()
}

/// Pure precedence resolver for the D-07 thread-count chain.
///
/// Implements the precedence `--threads > RUSTKMER_THREADS > RAYON_NUM_THREADS
/// > num_cpus` without touching the process environment, so it is unit-testable
/// without env-var races. The env-reading wrapper [`resolve_thread_count`]
/// supplies the `Option`/`usize` slots from `std::env::var` and `num_cpus::get`.
///
/// # Arguments
/// * `args_threads` - value of the `--threads` CLI flag (`None` if unset).
/// * `rustkmer_threads` - parsed value of `RUSTKMER_THREADS`, if present and `>= 1`.
/// * `rayon_num_threads` - parsed value of `RAYON_NUM_THREADS`, if present and `>= 1`.
/// * `num_cpus` - the all-cores fallback, computed lazily by the caller from
///   `std::thread::available_parallelism()` (never a rayon pool query).
///
/// # Returns
/// The resolved thread count (`>= 1`).
pub fn resolve_thread_count_from(
    args_threads: Option<usize>,
    rustkmer_threads: Option<usize>,
    rayon_num_threads: Option<usize>,
    num_cpus: usize,
) -> usize {
    if let Some(t) = args_threads.filter(|&n| n >= 1) {
        return t;
    }
    if let Some(t) = rustkmer_threads.filter(|&n| n >= 1) {
        return t;
    }
    if let Some(t) = rayon_num_threads.filter(|&n| n >= 1) {
        return t;
    }
    // Guard against `num_cpus::get()` returning 0 on unsupported platforms
    // (documented edge case in the num_cpus docs); fall back to 1 so the
    // pool always has at least one worker.
    num_cpus.max(1)
}

/// Resolve the rayon pool thread count from the D-07 precedence chain,
/// reading the environment for the `RUSTKMER_THREADS` and `RAYON_NUM_THREADS`
/// tiers. Thin wrapper over [`resolve_thread_count_from`].
///
/// Precedence (highest wins): `--threads` > `RUSTKMER_THREADS` >
/// `RAYON_NUM_THREADS` > all cores. Malformed env values parse to `None`
/// (the `filter` inside the pure resolver drops `< 1`) and fall through to
/// the next tier rather than panicking — this is the T-02-01 mitigation.
///
/// The all-cores fallback is computed LAZILY with
/// `std::thread::available_parallelism()`. It must never query rayon for the
/// current pool size: any rayon query eagerly initializes the default global
/// pool, after which `build_global` returns `Err` and `--threads` silently
/// does nothing (the v2.0 root cause this function exists to fix). Falling
/// back to 1 on error keeps the pool well-formed on unsupported platforms.
pub(crate) fn resolve_thread_count(args_threads: Option<usize>) -> usize {
    resolve_thread_count_from(
        args_threads,
        std::env::var("RUSTKMER_THREADS")
            .ok()
            .and_then(|v| v.parse::<usize>().ok()),
        std::env::var("RAYON_NUM_THREADS")
            .ok()
            .and_then(|v| v.parse::<usize>().ok()),
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `--threads` wins over everything (D-07 precedence).
    #[test]
    fn test_args_threads_wins() {
        assert_eq!(
            resolve_thread_count_from(Some(4), Some(8), Some(6), 12),
            4,
            "--threads must take precedence over env vars and num_cpus"
        );
    }

    /// `RUSTKMER_THREADS` wins when `--threads` is unset.
    #[test]
    fn test_rustkmer_threads_wins_when_args_unset() {
        assert_eq!(
            resolve_thread_count_from(None, Some(8), Some(6), 12),
            8,
            "RUSTKMER_THREADS must win over RAYON_NUM_THREADS and num_cpus"
        );
    }

    /// `RAYON_NUM_THREADS` is the lowest-precedence env tier (merge users unaffected).
    #[test]
    fn test_rayon_num_threads_fallback() {
        assert_eq!(
            resolve_thread_count_from(None, None, Some(6), 12),
            6,
            "RAYON_NUM_THREADS must be honored when both higher tiers are unset"
        );
    }

    /// All-cores fallback (D-06) when nothing is set.
    #[test]
    fn test_num_cpus_fallback() {
        assert_eq!(
            resolve_thread_count_from(None, None, None, 12),
            12,
            "default must be num_cpus when no flag/env is set"
        );
    }

    /// A `--threads 0` (invalid) must NOT short-circuit precedence — it falls
    /// through to the next tier. Validation rejects `--threads < 1` upstream,
    /// but the resolver is defensive: it filters via `n >= 1`.
    #[test]
    fn test_args_threads_zero_falls_through() {
        assert_eq!(
            resolve_thread_count_from(Some(0), Some(8), None, 12),
            8,
            "--threads 0 must fall through to the next precedence tier, not panic"
        );
    }

    /// Malformed env tiers (represented as `None` after parse failure upstream)
    /// fall through cleanly to num_cpus.
    #[test]
    fn test_all_envs_none_uses_num_cpus() {
        assert_eq!(resolve_thread_count_from(None, None, None, 16), 16);
    }

    /// `num_cpus::get()` can return 0 on unsupported platforms — the resolver
    /// must clamp to 1 so rayon always spawns at least one worker.
    #[test]
    fn test_num_cpus_zero_clamped_to_one() {
        assert_eq!(
            resolve_thread_count_from(None, None, None, 0),
            1,
            "num_cpus=0 (unsupported platform) must clamp to 1"
        );
    }

    /// The shared in-place sort orders unique numeric keys strictly ascending
    /// and is idempotent (Phase 8 OUT-01: the sort is the pdqsort family, so
    /// re-running it on an ordered slice must not change the order).
    #[test]
    fn sort_pairs_ascending_orders_numeric_keys_and_is_deterministic() {
        let mut pairs = vec![
            (9u128, 1u32),
            (3, 2),
            (17, 3),
            (1, 4),
            (0, 5),
            (u128::MAX, 6),
        ];
        sort_pairs_ascending(&mut pairs);
        let keys: Vec<u128> = pairs.iter().map(|(key, _)| *key).collect();
        assert_eq!(keys, vec![0, 1, 3, 9, 17, u128::MAX]);
        assert!(
            keys.windows(2).all(|pair| pair[0] < pair[1]),
            "unique numeric keys must ascend strictly"
        );
        let once = pairs.clone();
        sort_pairs_ascending(&mut pairs);
        assert_eq!(pairs, once, "re-sorting an ordered slice is idempotent");
    }
}
