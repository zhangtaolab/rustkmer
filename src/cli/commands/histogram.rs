//! Two-column k-mer histogram command: from an existing RKDB (`--database`)
//! or streamed directly from FASTA/FASTQ inputs (`-i`, `.gz`/`.bz2`/`.xz` supported).

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context};

use crate::cli::args::HistogramArgs;
use crate::database::format::{DatabaseHeader, KmerEntry};
use crate::error::ProcessingError;
use crate::io::sequence_stream::{SequenceRecord, SequenceStream};
use crate::kmer::canonical::canonical_kmer_u128;

struct HistogramSummary {
    kmer_size: usize,
    distinct_entries: u64,
    weighted_kmer_total: u128,
    max_coverage: u64,
}

/// Execute the histogram command.
pub fn execute_histogram(args: HistogramArgs) -> anyhow::Result<()> {
    use crate::profile::ntcard::{
        NtCardEstimator, NtCardParams, DEFAULT_MAX_COVERAGE, DEFAULT_RESOLUTION_BITS,
        DEFAULT_SAMPLE_BITS,
    };

    if !args.approximate
        && (args.sample_bits.is_some()
            || args.resolution_bits.is_some()
            || args.max_coverage.is_some())
    {
        return Err(anyhow!(ProcessingError::usage(
            "--sample-bits, --resolution-bits and --max-coverage require --approximate".to_string(),
        )));
    }

    if args.approximate {
        if args.database.is_some() {
            return Err(anyhow!(ProcessingError::usage(
                "--approximate only supports sequence input (-i/--input or --file-list), not --database"
                    .to_string(),
            )));
        }
        let k = args.kmer_length.ok_or_else(|| {
            anyhow!(ProcessingError::usage(
                "-k/--kmer-length is required with -i direct sequence input".to_string(),
            ))
        })?;
        let raw_in: Vec<String> = args
            .input
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        let list_in: Vec<String> = args
            .file_list
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        let exp = crate::io::input_specs::expand_inputs(&raw_in, &list_in)
            .map_err(|e| anyhow!(e.to_string()))?;
        let _stdin_guard = exp.stdin_guard;

        let params = NtCardParams {
            kmer_size: k,
            canonical: args.canonical,
            sample_bits: args.sample_bits.unwrap_or(DEFAULT_SAMPLE_BITS),
            resolution_bits: args.resolution_bits.unwrap_or(DEFAULT_RESOLUTION_BITS),
            max_coverage: args.max_coverage.unwrap_or(DEFAULT_MAX_COVERAGE),
        };
        let table_bytes = 8usize * params.bucket_count();
        let mut estimator = if k > 64 {
            NtCardEstimator::new_for_large_k(params).map_err(anyhow::Error::new)?
        } else {
            NtCardEstimator::new(params).map_err(anyhow::Error::new)?
        };
        let threads =
            crate::cli::commands::count::resolve_thread_count(args.threads.map(|t| t as usize))
                .max(1);
        let _ = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build_global();

        let (tot_windows, tot_sampled, all_hits) = if k > 64 {
            let big_sampler = crate::largek::BigKNtCardSampler::new(
                k,
                params.canonical,
                params.sample_bits,
                params.bucket_count(),
            );
            parallel_ntcard_sampling(exp.paths, threads, move |buf| big_sampler.sample_chunk(buf))
                .map_err(anyhow::Error::new)?
        } else {
            let chunk_sampler = estimator.chunk_sampler();
            parallel_ntcard_sampling(exp.paths, threads, move |buf| {
                chunk_sampler.sample_chunk(buf)
            })
            .map_err(anyhow::Error::new)?
        };

        estimator
            .merge_sample_hits(tot_windows, tot_sampled, &all_hits)
            .map_err(anyhow::Error::new)?;

        let est = estimator.estimate().map_err(anyhow::Error::new)?;
        write_histogram(&args.output, &est.frequencies, est.max_coverage)?;

        eprintln!(
            "ntCard approximate histogram (estimates, not exact counts): sample_bits={} (rate 1/{}), resolution_bits={} ({} buckets, {:.1} MiB fixed table), sampled_occurrences={}/{} valid windows, bucket_occupancy={:.5}, threads={}",
            est.params.sample_bits,
            (1u64 << est.params.sample_bits.min(62)),
            est.params.resolution_bits,
            est.params.bucket_count(),
            table_bytes as f64 / (1024.0 * 1024.0),
            est.sampled_occurrences,
            est.total_windows,
            est.bucket_occupancy,
            threads,
        );
        if est.estimated_distinct == 0 && est.total_windows > 0 {
            eprintln!(
                "WARNING: ntCard sample contained zero hits despite {} valid windows; input may be too small for --sample-bits={}, consider a smaller --sample-bits value",
                est.total_windows, est.params.sample_bits
            );
        }
        eprintln!(
            "Histogram written to {}: k={}, distinct_entries={}, weighted_kmer_total={}, max_coverage={} (approximate)",
            args.output.display(),
            k,
            est.estimated_distinct,
            est.estimated_total_windows,
            est.max_coverage
        );
        return Ok(());
    }

    let mut _stdin_guard = None;
    let (frequencies, summary) = if let Some(db_path) = &args.database {
        read_database(db_path, args.db_format)?
    } else if !args.input.is_empty() || !args.file_list.is_empty() {
        let k = args.kmer_length.ok_or_else(|| {
            anyhow!(ProcessingError::usage(
                "-k/--kmer-length is required with -i direct sequence input"
            ))
        })?;
        let raw_in: Vec<String> = args
            .input
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        let list_in: Vec<String> = args
            .file_list
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        let exp = crate::io::input_specs::expand_inputs(&raw_in, &list_in)
            .map_err(|e| anyhow!(e.to_string()))?;
        let (f, s) = read_sequences(&exp.paths, k, args.canonical)?;
        _stdin_guard = exp.stdin_guard;
        (f, s)
    } else {
        return Err(anyhow!(ProcessingError::usage(
            "either --database or -i/--input is required"
        )));
    };

    write_histogram(&args.output, &frequencies, summary.max_coverage)?;

    eprintln!(
        "Histogram written to {}: k={}, distinct_entries={}, weighted_kmer_total={}, max_coverage={}",
        args.output.display(),
        summary.kmer_size,
        summary.distinct_entries,
        summary.weighted_kmer_total,
        summary.max_coverage
    );
    Ok(())
}

fn read_database(
    path: &Path,
    db_format: crate::database::DbFormatArg,
) -> anyhow::Result<(BTreeMap<u64, u64>, HistogramSummary)> {
    let kind =
        crate::database::resolve_db_kind(path, db_format).map_err(|e| anyhow!(e.to_string()))?;
    if matches!(
        kind,
        crate::database::DatabaseFileKind::Jellyfish
            | crate::database::DatabaseFileKind::Kmc
            | crate::database::DatabaseFileKind::Kff
    ) {
        let pairs = crate::database::pairs_io::read_db_pairs_u64_with_format(path, db_format)
            .map_err(|e| anyhow!(e.to_string()))?;
        let info = crate::database::pairs_io::read_db_summary_info_with_format(path, db_format)
            .map_err(|e| anyhow!(e.to_string()))?;
        let mut frequencies = BTreeMap::<u64, u64>::new();
        let mut weighted_kmer_total = 0_u128;
        for &(_, count) in &pairs {
            let f = frequencies.entry(count).or_insert(0);
            *f = f
                .checked_add(1)
                .ok_or_else(|| anyhow!("Frequency overflow at coverage {count}"))?;
            weighted_kmer_total = weighted_kmer_total
                .checked_add(u128::from(count))
                .ok_or_else(|| anyhow!("Weighted k-mer total overflow at coverage {count}"))?;
        }
        let max_coverage = frequencies.keys().next_back().copied().unwrap_or(0);
        return Ok((
            frequencies,
            HistogramSummary {
                kmer_size: usize::from(info.kmer_size),
                distinct_entries: pairs.len() as u64,
                weighted_kmer_total,
                max_coverage,
            },
        ));
    }

    if kind == crate::database::DatabaseFileKind::LargeK {
        let r = crate::largek::LargeKReader::open(path).map_err(|e| anyhow!(e))?;
        let kmer_size = r.k();
        let distinct_total = r.record_count();
        let mut frequencies = BTreeMap::<u64, u64>::new();
        r.for_each(|_key, count| {
            let f = frequencies.entry(count).or_insert(0);
            *f = f.checked_add(1).ok_or_else(|| {
                crate::error::ProcessingError::overflow("histogram frequency overflow")
            })?;
            Ok(())
        })
        .map_err(|e| anyhow!(e))?;
        let mut weighted_kmer_total = 0_u128;
        for (&coverage, &frequency) in &frequencies {
            let weighted = u128::from(coverage)
                .checked_mul(u128::from(frequency))
                .ok_or_else(|| anyhow!("Weighted k-mer total overflow at coverage {coverage}"))?;
            weighted_kmer_total = weighted_kmer_total
                .checked_add(weighted)
                .ok_or_else(|| anyhow!("Weighted k-mer total overflow"))?;
        }
        let max_coverage = frequencies.keys().next_back().copied().unwrap_or(0);
        return Ok((
            frequencies,
            HistogramSummary {
                kmer_size,
                distinct_entries: distinct_total,
                weighted_kmer_total,
                max_coverage,
            },
        ));
    }

    if kind == crate::database::DatabaseFileKind::BinaryV3 {
        let r = crate::database::format_v3::V3FileReader::open(path).map_err(|e| anyhow!(e))?;
        let h = r.header();
        let kmer_size = h.kmer_size as usize;
        let distinct_total = h.total_distinct;
        let mut frequencies = BTreeMap::<u64, u64>::new();
        r.for_each_entry(|_key, count| {
            let f = frequencies.entry(count).or_insert(0);
            *f = f.checked_add(1).ok_or_else(|| {
                crate::error::ProcessingError::overflow("histogram frequency overflow")
            })?;
            Ok(())
        })
        .map_err(|e| anyhow!(e))?;
        let mut weighted_kmer_total = 0_u128;
        for (&coverage, &frequency) in &frequencies {
            let weighted = u128::from(coverage)
                .checked_mul(u128::from(frequency))
                .ok_or_else(|| anyhow!("Weighted k-mer total overflow at coverage {coverage}"))?;
            weighted_kmer_total = weighted_kmer_total
                .checked_add(weighted)
                .ok_or_else(|| anyhow!("Weighted k-mer total overflow"))?;
        }
        let max_coverage = frequencies.keys().next_back().copied().unwrap_or(0);
        return Ok((
            frequencies,
            HistogramSummary {
                kmer_size,
                distinct_entries: distinct_total,
                weighted_kmer_total,
                max_coverage,
            },
        ));
    }

    let file = File::open(path)
        .with_context(|| format!("Failed to open RKDB database {}", path.display()))?;
    let mut reader = BufReader::new(file);
    let header = DatabaseHeader::read_from(&mut reader)
        .with_context(|| format!("Failed to read RKDB header from {}", path.display()))?;
    header
        .validate()
        .map_err(|error| anyhow!("Invalid RKDB header: {error}"))?;
    reader
        .seek(SeekFrom::Start(header.data_offset))
        .context("Failed to seek to the RKDB data section")?;

    let mut frequencies = BTreeMap::<u64, u64>::new();
    for index in 0..header.total_kmers {
        let entry = KmerEntry::read_from(&mut reader)
            .with_context(|| format!("Failed to read RKDB entry {index}"))?;
        if entry.count == 0 {
            bail!("Invalid RKDB entry {index}: k-mer count must be positive");
        }
        let frequency = frequencies.entry(u64::from(entry.count)).or_insert(0);
        *frequency = frequency
            .checked_add(1)
            .ok_or_else(|| anyhow!("Frequency overflow at coverage {}", entry.count))?;
    }

    let mut trailing = [0_u8; 1];
    if reader
        .read(&mut trailing)
        .context("Failed to validate the end of the RKDB database")?
        != 0
    {
        bail!("Invalid RKDB database: trailing data after the declared entries");
    }

    let mut weighted_kmer_total = 0_u128;
    for (&coverage, &frequency) in &frequencies {
        let weighted = u128::from(coverage)
            .checked_mul(u128::from(frequency))
            .ok_or_else(|| anyhow!("Weighted k-mer total overflow at coverage {coverage}"))?;
        weighted_kmer_total = weighted_kmer_total
            .checked_add(weighted)
            .ok_or_else(|| anyhow!("Weighted k-mer total overflow"))?;
    }
    let max_coverage = frequencies.keys().next_back().copied().unwrap_or(0);

    Ok((
        frequencies,
        HistogramSummary {
            kmer_size: usize::from(header.kmer_size),
            distinct_entries: header.total_kmers,
            weighted_kmer_total,
            max_coverage,
        },
    ))
}

fn read_sequences_largek(
    inputs: &[PathBuf],
    k: usize,
    canonical: bool,
) -> anyhow::Result<(BTreeMap<u64, u64>, HistogramSummary)> {
    if !(1..=256).contains(&k) {
        return Err(anyhow!(
            crate::cli::common_args::k_1_256_range_error_message(k)
        ));
    }
    let mut counts: std::collections::HashMap<crate::largek::BigKmer, u64> =
        std::collections::HashMap::new();
    for path in inputs {
        let mut stream = SequenceStream::open(path)
            .map_err(|e| anyhow!(e.to_string()))
            .with_context(|| format!("Failed to open sequence input {}", path.display()))?;
        let mut rec = SequenceRecord::new_fasta(String::new(), None, Vec::new());
        let mut scanner = crate::largek::BigKmerScanner::new(k, canonical);
        while stream
            .next_into(&mut rec)
            .map_err(|e| anyhow!(e.to_string()))
            .with_context(|| format!("Failed to read sequence record in {}", path.display()))?
        {
            rec.check()
                .map_err(|e| anyhow!("Invalid sequence record in {}: {}", path.display(), e))?;
            scanner.reset();
            for &b in rec.seq() {
                if let Some(key) = scanner.push(b) {
                    let entry = counts.entry(key).or_insert(0);
                    *entry = entry
                        .checked_add(1)
                        .ok_or_else(|| anyhow!("k-mer count exceeded u64::MAX"))?;
                }
            }
        }
    }

    let mut frequencies = BTreeMap::<u64, u64>::new();
    for &count in counts.values() {
        if count == 0 {
            continue;
        }
        let f = frequencies.entry(count).or_insert(0);
        *f = f
            .checked_add(1)
            .ok_or_else(|| anyhow!("Frequency overflow"))?;
    }
    let mut weighted_kmer_total = 0_u128;
    for (&coverage, &frequency) in &frequencies {
        weighted_kmer_total = weighted_kmer_total
            .checked_add(u128::from(coverage) * u128::from(frequency))
            .ok_or_else(|| anyhow!("Weighted k-mer total overflow"))?;
    }
    let max_coverage = frequencies.keys().next_back().copied().unwrap_or(0);
    let distinct_entries = frequencies.values().sum();
    Ok((
        frequencies,
        HistogramSummary {
            kmer_size: k,
            distinct_entries,
            weighted_kmer_total,
            max_coverage,
        },
    ))
}

/// Parallel fixed-multiplicity ntCard sampling with a pluggable chunk sampler
/// (supports both u128 `k<=64` and `BigKmer` `k>64` samplers; identical for both
/// samplers across thread counts and schedules).
fn parallel_ntcard_sampling<F>(
    paths: Vec<PathBuf>,
    threads: usize,
    sampler: F,
) -> Result<(u64, u64, Vec<u32>), ProcessingError>
where
    F: Fn(&[u8]) -> (u64, u64, Vec<u32>) + Sync,
{
    const TARGET_BATCH_BYTES: usize = 2 * 1024 * 1024;
    let sampler = &sampler;
    let (tx, rx) =
        std::sync::mpsc::sync_channel::<Result<Vec<u8>, ProcessingError>>(threads.max(2));
    let rx = std::sync::Arc::new(std::sync::Mutex::new(rx));
    let shared_error = std::sync::Arc::new(std::sync::Mutex::new(None::<ProcessingError>));
    let partial_results = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));

    std::thread::scope(|tscope| {
        tscope.spawn(move || {
            let mut reader = ApproxBatchReader::new(paths);
            loop {
                match reader.next_batch(TARGET_BATCH_BYTES) {
                    Some(buf) => {
                        if tx.send(Ok(buf)).is_err() {
                            break;
                        }
                    }
                    None => {
                        if let Some(pe) = reader.take_error() {
                            let _ = tx.send(Err(pe));
                        }
                        break;
                    }
                }
            }
        });

        let rx_ref = &rx;
        let err_ref = &shared_error;
        let res_ref = &partial_results;
        rayon::scope(|rscope| {
            for _ in 0..threads {
                rscope.spawn(move |_| {
                    let mut local: Vec<(u64, u64, Vec<u32>)> = Vec::new();
                    loop {
                        let msg = match rx_ref.lock() {
                            Ok(guard) => guard.recv(),
                            Err(_) => break,
                        };
                        match msg {
                            Ok(Ok(buf)) => {
                                let (w, s, hits) = sampler(&buf);
                                local.push((w, s, hits));
                            }
                            Ok(Err(pe)) => {
                                if let Ok(mut guard) = err_ref.lock() {
                                    if guard.is_none() {
                                        *guard = Some(pe);
                                    }
                                }
                                return;
                            }
                            Err(_) => break,
                        }
                    }
                    if let Ok(mut guard) = res_ref.lock() {
                        guard.push(local);
                    }
                });
            }
        });
    });

    if let Some(pe) = shared_error.lock().ok().and_then(|mut g| g.take()) {
        return Err(pe);
    }

    let mut tot_windows = 0u64;
    let mut tot_sampled = 0u64;
    let mut all_hits: Vec<u32> = Vec::new();
    if let Ok(mut groups) = partial_results.lock() {
        for group in groups.drain(..) {
            for (w, s, mut hits) in group {
                tot_windows = tot_windows.saturating_add(w);
                tot_sampled = tot_sampled.saturating_add(s);
                all_hits.append(&mut hits);
            }
        }
    }
    Ok((tot_windows, tot_sampled, all_hits))
}

#[inline]
fn base_code(byte: u8) -> Option<u128> {
    match byte {
        b'A' | b'a' => Some(0),
        b'C' | b'c' => Some(1),
        b'G' | b'g' => Some(2),
        b'T' | b't' => Some(3),
        _ => None,
    }
}

/// Streaming single-pass k-mer window counter over sequence records (skip-N
/// semantics identical to `count`: windows containing non-ACGT bases skipped).
fn count_sequence_windows(
    seq: &[u8],
    k: usize,
    canonical: bool,
    mask: u128,
    counts: &mut HashMap<u128, u32>,
) -> anyhow::Result<()> {
    let mut val: u128 = 0;
    let mut run_len: usize = 0;
    for &byte in seq {
        if let Some(code) = base_code(byte) {
            val = ((val << 2) | code) & mask;
            run_len += 1;
            if run_len >= k {
                let key = if canonical {
                    canonical_kmer_u128(val, k).map_err(|e| anyhow!(e.to_string()))?
                } else {
                    val
                };
                match counts.get_mut(&key) {
                    Some(existing) => {
                        *existing = existing.checked_add(1).ok_or_else(|| {
                            anyhow!(ProcessingError::overflow("k-mer count exceeded u32::MAX"))
                        })?;
                    }
                    None => {
                        counts.insert(key, 1);
                    }
                }
            }
        } else {
            val = 0;
            run_len = 0;
        }
    }
    Ok(())
}

fn read_sequences(
    inputs: &[PathBuf],
    k: usize,
    canonical: bool,
) -> anyhow::Result<(BTreeMap<u64, u64>, HistogramSummary)> {
    if k > 64 {
        return read_sequences_largek(inputs, k, canonical);
    }
    if !crate::cli::common_args::is_valid_k(k) {
        return Err(anyhow!(crate::cli::common_args::k_range_error_message(k)));
    }
    let mask: u128 = if 2 * k >= 128 {
        u128::MAX
    } else {
        (1u128 << (2 * k)) - 1
    };
    let mut counts: HashMap<u128, u32> = HashMap::new();
    for path in inputs {
        let mut stream = SequenceStream::open(path)
            .map_err(|e| anyhow!(e.to_string()))
            .with_context(|| format!("Failed to open sequence input {}", path.display()))?;
        let mut rec = SequenceRecord::new_fasta(String::new(), None, Vec::new());
        while stream
            .next_into(&mut rec)
            .map_err(|e| anyhow!(e.to_string()))
            .with_context(|| format!("Failed to read sequence record in {}", path.display()))?
        {
            rec.check()
                .map_err(|e| anyhow!("Invalid sequence record in {}: {}", path.display(), e))?;
            count_sequence_windows(rec.seq(), k, canonical, mask, &mut counts)?;
        }
    }

    let mut frequencies = BTreeMap::<u64, u64>::new();
    for &count in counts.values() {
        if count == 0 {
            continue;
        }
        let frequency = frequencies.entry(u64::from(count)).or_insert(0);
        *frequency = frequency
            .checked_add(1)
            .ok_or_else(|| anyhow!("Frequency overflow at coverage {count}"))?;
    }
    let mut weighted_kmer_total = 0_u128;
    for (&coverage, &frequency) in &frequencies {
        weighted_kmer_total = weighted_kmer_total
            .checked_add(u128::from(coverage) * u128::from(frequency))
            .ok_or_else(|| anyhow!("Weighted k-mer total overflow"))?;
    }
    let max_coverage = frequencies.keys().next_back().copied().unwrap_or(0);
    let distinct_entries = frequencies.values().sum();

    Ok((
        frequencies,
        HistogramSummary {
            kmer_size: k,
            distinct_entries,
            weighted_kmer_total,
            max_coverage,
        },
    ))
}

fn write_histogram(
    output: &Path,
    frequencies: &BTreeMap<u64, u64>,
    max_coverage: u64,
) -> anyhow::Result<()> {
    match fs::symlink_metadata(output) {
        Ok(_) => {
            return Err(anyhow!(ProcessingError::output_exists(format!(
                "Output path already exists: {}",
                output.display()
            ))));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error)
                .with_context(|| format!("Failed to inspect output path {}", output.display()));
        }
    }

    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if output.file_name().is_none() {
        bail!("Invalid histogram output path: {}", output.display());
    }
    let mut temporary = tempfile::Builder::new()
        .prefix(".rustkmer-histogram-")
        .tempfile_in(parent)
        .with_context(|| {
            format!(
                "Failed to create temporary output beside {}",
                output.display()
            )
        })?;

    {
        let mut writer = BufWriter::new(&mut temporary);
        for coverage in 1..=max_coverage {
            let frequency = frequencies.get(&coverage).copied().unwrap_or(0);
            writeln!(writer, "{coverage}\t{frequency}")
                .context("Failed to write the temporary histogram")?;
        }
        writer.flush().context("Failed to flush the histogram")?;
    }
    temporary
        .as_file()
        .sync_all()
        .context("Failed to sync the temporary histogram")?;
    temporary.persist_noclobber(output).map_err(|e| {
        if e.error.kind() == std::io::ErrorKind::AlreadyExists {
            anyhow!(ProcessingError::output_exists(format!(
                "Output path already exists: {}",
                output.display()
            )))
        } else {
            anyhow!(e.error).context("Failed to persist histogram output")
        }
    })?;
    Ok(())
}

/// Serial stream-to-batch adapter: pulls validated sequence records into ~2 MiB contiguous byte
/// buffers separated by `b'N'` (non-ACGT resets rolling k-mer state, preventing cross-record windows).
struct ApproxBatchReader {
    paths: std::vec::IntoIter<PathBuf>,
    stream: Option<SequenceStream>,
    rec: SequenceRecord,
    done: bool,
    error: Option<ProcessingError>,
}

impl ApproxBatchReader {
    fn new(paths: Vec<PathBuf>) -> Self {
        Self {
            paths: paths.into_iter(),
            stream: None,
            rec: SequenceRecord::new_fasta(String::new(), None, Vec::new()),
            done: false,
            error: None,
        }
    }

    fn take_error(&mut self) -> Option<ProcessingError> {
        self.error.take()
    }

    fn fail(&mut self, pe: ProcessingError) -> Option<Vec<u8>> {
        self.error = Some(pe);
        self.done = true;
        None
    }

    fn next_batch(&mut self, target_bytes: usize) -> Option<Vec<u8>> {
        if self.done || self.error.is_some() {
            return None;
        }
        let mut buf = Vec::with_capacity(target_bytes);
        loop {
            if self.stream.is_none() {
                match self.paths.next() {
                    Some(path) => match SequenceStream::open(&path) {
                        Ok(stream) => self.stream = Some(stream),
                        Err(pe) => {
                            return self.fail(ProcessingError::invalid_input(format!(
                                "Failed to open sequence input {}: {}",
                                path.display(),
                                pe
                            )));
                        }
                    },
                    None => {
                        self.done = true;
                        return if buf.is_empty() { None } else { Some(buf) };
                    }
                }
            }
            let stream = self.stream.as_mut().expect("stream just initialized");
            match stream.next_into(&mut self.rec) {
                Ok(true) => {
                    if let Err(e) = self.rec.check() {
                        return self.fail(ProcessingError::invalid_input(format!(
                            "Invalid sequence record: {}",
                            e
                        )));
                    }
                    buf.extend_from_slice(self.rec.seq());
                    buf.push(b'N');
                    if buf.len() >= target_bytes {
                        return Some(buf);
                    }
                }
                Ok(false) => {
                    self.stream = None;
                }
                Err(pe) => {
                    return self.fail(pe);
                }
            }
        }
    }
}
