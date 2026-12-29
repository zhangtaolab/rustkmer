//! Parallel large-k (`k > 64`) sequence counting and database merge.

#![allow(clippy::print_stderr)]

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Instant;

use ahash::AHashMap;

use crate::cli::args::{Args, EngineArg};
use crate::cli::commands::merge::MergeArgs;
use crate::database::text_reader::{detect_database_file_kind, DatabaseFileKind};
use crate::error::{KmerError, ProcessingError, ProcessingResult};
use crate::hash::filtering::CountFilter;
use crate::io::atomic::OverwritePolicy;
use crate::io::discovery::{DiscoveryConfig, FileDiscovery};
use crate::io::input_specs::expand_inputs;
use crate::io::sequence_stream::{SequenceRecord, SequenceStream};
use crate::largek::kmer::{BigKmer, BigKmerScanner};
use crate::largek::store::{write_largek_db, LargeKReader};

const COUNT_BATCH_BYTES: usize = 4 * 1024 * 1024;

/// Parallel large-k sequence counter over expanded sequence files.
/// Returns sorted unique `(key, count)` records after applying `filter`.
pub fn count_largek_paths(
    paths: &[PathBuf],
    k: usize,
    canonical: bool,
    threads: usize,
    filter: &CountFilter,
) -> ProcessingResult<Vec<(BigKmer, u64)>> {
    // Open every input first (fail rc=4 before creating any output file).
    for p in paths {
        if !p.is_file() {
            return Err(ProcessingError::invalid_input(format!(
                "Input sequence file not found: {}",
                p.display()
            )));
        }
        SequenceStream::open(p)?;
    }

    let worker_count = threads.clamp(1, 256);
    let paths_owned: Vec<PathBuf> = paths.to_vec();

    let maps: Vec<AHashMap<BigKmer, u64>> = std::thread::scope(|scope| {
        let (tx, rx) = mpsc::sync_channel::<ProcessingResult<Vec<u8>>>(worker_count.max(2));
        let rx = Arc::new(Mutex::new(rx));

        let prod_handle = scope.spawn(move || -> ProcessingResult<()> {
            let mut buf = Vec::with_capacity(COUNT_BATCH_BYTES);
            for path in &paths_owned {
                let mut stream = match SequenceStream::open(path) {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = tx.send(Err(e));
                        return Ok(());
                    }
                };
                let mut rec = SequenceRecord::default();
                loop {
                    let has = match stream.next_into(&mut rec) {
                        Ok(h) => h,
                        Err(e) => {
                            let _ = tx.send(Err(e));
                            return Ok(());
                        }
                    };
                    if !has {
                        break;
                    }
                    if let Err(msg) = rec.check() {
                        let pe = ProcessingError::invalid_input(format!(
                            "Invalid sequence record in {}: {}",
                            path.display(),
                            msg
                        ));
                        let _ = tx.send(Err(pe));
                        return Ok(());
                    }
                    buf.extend_from_slice(rec.seq());
                    buf.push(b'N');
                    if buf.len() >= COUNT_BATCH_BYTES {
                        if tx.send(Ok(std::mem::take(&mut buf))).is_err() {
                            return Ok(());
                        }
                        buf = Vec::with_capacity(COUNT_BATCH_BYTES);
                    }
                }
            }
            if !buf.is_empty() {
                let _ = tx.send(Ok(buf));
            }
            Ok(())
        });

        let mut handles = Vec::with_capacity(worker_count);
        for _ in 0..worker_count {
            let rx = Arc::clone(&rx);
            handles.push(
                scope.spawn(move || -> ProcessingResult<AHashMap<BigKmer, u64>> {
                    let mut local: AHashMap<BigKmer, u64> = AHashMap::new();
                    let mut scanner = BigKmerScanner::new(k, canonical);
                    loop {
                        let msg = match rx.lock() {
                            Ok(guard) => guard.recv(),
                            Err(_) => return Ok(local),
                        };
                        match msg {
                            Ok(Ok(buf)) => {
                                scanner.count_chunk(&buf, &mut local)?;
                            }
                            Ok(Err(pe)) => return Err(pe),
                            Err(_) => break,
                        }
                    }
                    Ok(local)
                }),
            );
        }

        // Drop the scope's receiver handle so channel disconnects if all workers exit early.
        drop(rx);
        // Producer dropping `tx` closes the channel, waking workers to exit cleanly.
        prod_handle
            .join()
            .map_err(|_| ProcessingError::new("large-k producer thread panicked"))??;
        let mut out = Vec::with_capacity(worker_count);
        for h in handles {
            match h.join() {
                Ok(res) => out.push(res?),
                Err(_) => {
                    return Err(ProcessingError::new(
                        "large-k counting worker thread panicked",
                    ));
                }
            }
        }
        Ok(out)
    })?;

    // Merge per-worker maps with checked u64 addition.
    let mut merged: AHashMap<BigKmer, u64> = AHashMap::new();
    for map in maps {
        for (k, c) in map {
            match merged.get_mut(&k) {
                Some(existing) => {
                    *existing = existing.checked_add(c).ok_or_else(|| {
                        ProcessingError::overflow("large-k count exceeded u64::MAX")
                    })?;
                }
                None => {
                    merged.insert(k, c);
                }
            }
        }
    }

    let mut records: Vec<(BigKmer, u64)> = merged
        .into_iter()
        .filter(|(_, c)| *c > 0 && filter.passes(*c))
        .collect();
    records.sort_unstable_by_key(|r| r.0);
    Ok(records)
}

/// `count -k 65..256` execution path writing the native large-k container.
pub fn execute_largek_count(args: &Args) -> ProcessingResult<()> {
    let crate::cli::args::Commands::Count {
        k,
        input,
        directory,
        recursive,
        no_recursive,
        output,
        canonical,
        format,
        quiet,
        verbose,
        no_sort,
        threads,
        min_count: _,
        max_count: _,
        format_version,
        engine,
        compress_blocks,
        memory,
        memory_report,
        file_list,
        ..
    } = &args.command
    else {
        return Err(ProcessingError::usage("Invalid command for large-k count"));
    };

    if !(1..=256).contains(k) {
        return Err(ProcessingError::usage(
            crate::cli::common_args::k_1_256_range_error_message(*k),
        ));
    }
    if *k <= 64 {
        return Err(ProcessingError::usage(
            "large-k count engine is only for k > 64; k <= 64 uses standard RKDB count",
        ));
    }

    if output.as_deref().map(|o| o == "-").unwrap_or(false) {
        return Err(ProcessingError::usage(
            "count -k >64 writes a native large-k binary container (RKDBK1) and cannot write to stdout (-o -); pass a file -o path and use `dump` for text output"
                .to_string(),
        ));
    }
    if matches!(engine, EngineArg::Compact) {
        return Err(ProcessingError::usage(
            "--engine compact only supports k<=32 and cannot be used with k>64 (large-k count writes the native RKDBK1 container)"
                .to_string(),
        ));
    }
    if matches!(engine, EngineArg::Bucket) || memory.is_some() {
        return Err(ProcessingError::usage(
            "--engine bucket / --memory are not supported for k>64; omit them to use the native large-k counter"
                .to_string(),
        ));
    }
    if *format_version == Some(2) {
        return Err(ProcessingError::usage(
            "--format-version 2 is an RKDB v2 u128 format and cannot store k>64; omit --format-version to write the native large-k container (RKDBK1)"
                .to_string(),
        ));
    }
    if *compress_blocks {
        return Err(ProcessingError::usage(
            "--compress-blocks is not supported with k>64 (large-k count writes uncompressed native RKDBK1 containers)"
                .to_string(),
        ));
    }
    if *no_sort {
        return Err(ProcessingError::usage(
            "large-k databases (k>64) are always sorted by BigKmer key; remove --no-sort"
                .to_string(),
        ));
    }
    if format != "binary" {
        return Err(ProcessingError::usage(
            "count with k>64 writes a binary large-k container (RKDBK1); omit --format text and use `dump` to export TSV".to_string(),
        ));
    }
    if memory_report.is_some() {
        return Err(ProcessingError::usage(
            "--memory-report requires --engine bucket, which is not supported with k>64"
                .to_string(),
        ));
    }

    if let Err(errors) = args.command.validate_filtering() {
        return Err(ProcessingError::usage(errors.join("; ")));
    }
    if let Err(errors) = args.command.validate_input() {
        return Err(ProcessingError::usage(errors.join("; ")));
    }

    let resolved_threads = crate::cli::commands::count::resolve_thread_count(*threads);
    let mut stdin_guards: Vec<tempfile::TempDir> = Vec::new();
    let files_to_process: Vec<PathBuf> = if let Some(dir_path) = directory {
        let config = DiscoveryConfig {
            recursive: !*no_recursive && *recursive,
            ..Default::default()
        };
        let discovery = FileDiscovery::new(config);
        let discovered = discovery.discover(Path::new(dir_path)).map_err(|e| {
            ProcessingError::invalid_input(format!("Failed to discover files in directory: {}", e))
        })?;
        discovered.into_iter().map(|f| f.path).collect()
    } else {
        let exp = expand_inputs(input, file_list)?;
        if let Some(g) = exp.stdin_guard {
            stdin_guards.push(g);
        }
        exp.paths
    };
    if files_to_process.is_empty() {
        return Err(ProcessingError::usage("No input sequence files specified"));
    }

    let out_path = output
        .as_deref()
        .ok_or_else(|| ProcessingError::usage("count -k >64 requires -o output path"))?;

    let start = Instant::now();
    let filter = CountFilter::new(None, None);
    let records = count_largek_paths(
        &files_to_process,
        *k,
        *canonical,
        resolved_threads,
        &args.command.create_count_filter().unwrap_or(filter),
    )?;

    write_largek_db(
        Path::new(out_path),
        *k,
        *canonical,
        &records,
        OverwritePolicy::AllowOverwrite,
    )?;

    if !*quiet || *verbose {
        eprintln!(
            "Large-k count completed: k={}, canonical={}, distinct={}, threads={}, elapsed={:.3}s, output={}",
            k,
            canonical,
            records.len(),
            resolved_threads,
            start.elapsed().as_secs_f64(),
            out_path
        );
    }
    drop(stdin_guards);
    Ok(())
}

/// Default sum merge over all-large-k inputs (k-way merge with `checked_add`).
pub fn merge_largek_databases(args: &MergeArgs) -> anyhow::Result<()> {
    for p in &args.input {
        if !p.is_file() {
            return Err(KmerError::FileNotFound(p.to_string_lossy().into_owned()).into());
        }
    }
    let kinds: Vec<DatabaseFileKind> = args
        .input
        .iter()
        .map(|p| detect_database_file_kind(p))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;

    if !kinds.contains(&DatabaseFileKind::LargeK) {
        return Err(anyhow::anyhow!(
            "internal call to merge_largek_databases without LargeK input"
        ));
    }
    if kinds.len() < 2 {
        return Err(
            ProcessingError::usage("At least 2 input databases are required for merging").into(),
        );
    }
    if !kinds.iter().all(|k| *k == DatabaseFileKind::LargeK) {
        return Err(ProcessingError::usage(
            "Cannot mix large-k (k>64 RKDBK1) databases with u128 RKDB/JF/KMC/text databases in merge; convert or run separate merges"
                .to_string(),
        )
        .into());
    }

    let is_default_sum = matches!(args.op.as_deref(), None | Some("sum" | "union-sum"));
    if !is_default_sum
        || args.param.is_some()
        || args.clamp_min
        || args.labels
        || args.labels_out.is_some()
        || args.compress_blocks
    {
        return Err(ProcessingError::usage(
            "Large-k merge supports default sum merge only (--op sum); set-algebra operators, --labels, --param, --clamp-min and --compress-blocks are not supported on large-k databases"
                .to_string(),
        )
        .into());
    }
    if args.format_version.is_some() {
        return Err(ProcessingError::usage(
            "Large-k merge always writes the native large-k RKDBK1 container; remove --format-version (v2/v3 only store k<=64)"
                .to_string(),
        )
        .into());
    }

    let readers: Vec<LargeKReader> = args
        .input
        .iter()
        .map(|p| LargeKReader::open(p))
        .collect::<ProcessingResult<Vec<_>>>()?;

    let k = readers[0].k();
    let canonical = readers[0].canonical();
    for (i, r) in readers.iter().enumerate().skip(1) {
        if r.k() != k || r.canonical() != canonical {
            return Err(ProcessingError::invalid_input(format!(
                "Incompatible large-k inputs for merge: {} has k={}, canonical={} but {} has k={}, canonical={}",
                args.input[0].display(),
                k,
                canonical,
                args.input[i].display(),
                r.k(),
                r.canonical()
            ))
            .into());
        }
    }

    if args.check_compatibility {
        if !args.quiet {
            eprintln!(
                "All {} large-k input databases are compatible (k={k}, canonical={canonical})",
                readers.len()
            );
        }
        return Ok(());
    }

    let mut streams: Vec<Vec<(BigKmer, u64)>> = Vec::with_capacity(readers.len());
    for r in &readers {
        streams.push(r.to_sorted_pairs()?);
    }
    let mut cursors = vec![0usize; streams.len()];
    let mut heap: BinaryHeap<Reverse<(BigKmer, usize, u64)>> = BinaryHeap::new();
    for (i, s) in streams.iter().enumerate() {
        if let Some(&(key, cnt)) = s.first() {
            heap.push(Reverse((key, i, cnt)));
        }
    }
    let mut merged: Vec<(BigKmer, u64)> = Vec::new();
    while let Some(Reverse((key, idx, cnt))) = heap.pop() {
        cursors[idx] += 1;
        if let Some(&(nk, nc)) = streams[idx].get(cursors[idx]) {
            heap.push(Reverse((nk, idx, nc)));
        }
        if let Some(last) = merged.last_mut() {
            if last.0 == key {
                last.1 = last.1.checked_add(cnt).ok_or_else(|| {
                    ProcessingError::overflow("u64 count overflow in large-k merge")
                })?;
                continue;
            }
        }
        merged.push((key, cnt));
    }

    let policy = if args.no_clobber {
        OverwritePolicy::NoClobber
    } else {
        OverwritePolicy::AllowOverwrite
    };
    write_largek_db(&args.output, k, canonical, &merged, policy)?;

    if !args.quiet {
        eprintln!(
            "Large-k merge completed: {} inputs, k={}, canonical={}, total_distinct={}, output={}",
            args.input.len(),
            k,
            canonical,
            merged.len(),
            args.output.display()
        );
    }
    Ok(())
}
