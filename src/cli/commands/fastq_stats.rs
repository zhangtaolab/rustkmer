//! Independent streaming FASTQ audit statistics and single-pass content sampling.

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufWriter, Write};
use std::path::Path;

use anyhow::{anyhow, bail, Context, Result};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::cli::args::FastqStatsArgs;
use crate::error::ProcessingError;
use crate::io::sequence_stream::{SequenceFormat, SequenceRecord, SequenceStream};
use crate::kmer::encoding::decode_kmer_u128;
use crate::lineage::{KmvSampler, KMV_SAMPLE_CAPACITY};

#[derive(Debug, Default, Serialize)]
struct Stats {
    reads: u64,
    bases: u64,
    min_read_length: Option<u64>,
    max_read_length: Option<u64>,
    non_acgt_bases: u64,
    total_kmer_windows: u64,
    valid_kmer_windows: u64,
}

#[derive(Serialize)]
struct FileReport {
    path: String,
    input_file_sha256: String,
    #[serde(flatten)]
    stats: Stats,
}

#[derive(Serialize)]
struct Report {
    kmer_length: u32,
    input_file_sha256: String,
    per_file: Vec<FileReport>,
    totals: Stats,
    sample_key_counts: BTreeMap<String, u64>,
    sample_key_strand_counts: BTreeMap<String, u64>,
    sample_method: &'static str,
    sample_capacity: usize,
}

impl Stats {
    fn add_record(
        &mut self,
        sequence: &[u8],
        kmer_length: usize,
        sampler: &mut KmvSampler,
        mask: u128,
    ) -> Result<()> {
        let read_length = u64::try_from(sequence.len()).context("Read length exceeds u64")?;
        self.reads = self
            .reads
            .checked_add(1)
            .ok_or_else(|| anyhow!("Read count overflow"))?;
        self.bases = self
            .bases
            .checked_add(read_length)
            .ok_or_else(|| anyhow!("Base count overflow"))?;
        self.min_read_length = Some(
            self.min_read_length
                .map_or(read_length, |m| m.min(read_length)),
        );
        self.max_read_length = Some(
            self.max_read_length
                .map_or(read_length, |m| m.max(read_length)),
        );

        let windows = sequence.len().saturating_sub(kmer_length.saturating_sub(1));
        self.total_kmer_windows = self
            .total_kmer_windows
            .checked_add(u64::try_from(windows).context("K-mer window count exceeds u64")?)
            .ok_or_else(|| anyhow!("Total k-mer window count overflow"))?;

        // Single pass over sequence bytes: compute window stats AND feed the KMV sampler
        // simultaneously (no second read for sampling).
        let mut valid_run = 0_usize;
        let mut encoded: u128 = 0;
        for &base in sequence {
            let code = match base {
                b'A' | b'a' => Some(0u128),
                b'C' | b'c' => Some(1u128),
                b'G' | b'g' => Some(2u128),
                b'T' | b't' => Some(3u128),
                _ => None,
            };
            if let Some(c) = code {
                encoded = ((encoded << 2) | c) & mask;
                valid_run += 1;
                if valid_run >= kmer_length {
                    self.valid_kmer_windows = self
                        .valid_kmer_windows
                        .checked_add(1)
                        .ok_or_else(|| anyhow!("Valid k-mer window count overflow"))?;
                    sampler
                        .add_encoded(encoded)
                        .map_err(|e| anyhow!("Failed to sample k-mer: {e}"))?;
                }
            } else {
                valid_run = 0;
                encoded = 0;
                self.non_acgt_bases = self
                    .non_acgt_bases
                    .checked_add(1)
                    .ok_or_else(|| anyhow!("Non-ACGT base count overflow"))?;
            }
        }
        Ok(())
    }

    fn add_file(&mut self, other: &Stats) -> Result<()> {
        self.reads = self
            .reads
            .checked_add(other.reads)
            .ok_or_else(|| anyhow!("Total read count overflow"))?;
        self.bases = self
            .bases
            .checked_add(other.bases)
            .ok_or_else(|| anyhow!("Total base count overflow"))?;
        self.min_read_length = match (self.min_read_length, other.min_read_length) {
            (Some(left), Some(right)) => Some(left.min(right)),
            (None, value) | (value, None) => value,
        };
        self.max_read_length = match (self.max_read_length, other.max_read_length) {
            (Some(left), Some(right)) => Some(left.max(right)),
            (None, value) | (value, None) => value,
        };
        self.non_acgt_bases = self
            .non_acgt_bases
            .checked_add(other.non_acgt_bases)
            .ok_or_else(|| anyhow!("Total non-ACGT base count overflow"))?;
        self.total_kmer_windows = self
            .total_kmer_windows
            .checked_add(other.total_kmer_windows)
            .ok_or_else(|| anyhow!("Total k-mer window count overflow"))?;
        self.valid_kmer_windows = self
            .valid_kmer_windows
            .checked_add(other.valid_kmer_windows)
            .ok_or_else(|| anyhow!("Total k-mer window count overflow"))?;
        Ok(())
    }
}

/// Execute the FASTQ audit command.
pub fn execute_fastq_stats(args: FastqStatsArgs) -> Result<()> {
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
    let input_exp = crate::io::input_specs::expand_inputs(&raw_in, &list_in)
        .map_err(|e| anyhow!(e.to_string()))?;
    let input_files = &input_exp.paths;
    let _stdin_keep = &input_exp.stdin_guard;

    validate_output(&args.output, args.overwrite)?;
    for input in input_files {
        let metadata = fs::metadata(input)
            .with_context(|| format!("Failed to inspect FASTQ input {}", input.display()))?;
        if !metadata.is_file() {
            bail!("FASTQ input is not a regular file: {}", input.display());
        }
    }

    let kmer_length = args.kmer_length as usize;
    let mask: u128 = if 2 * kmer_length >= 128 {
        u128::MAX
    } else {
        (1u128 << (2 * kmer_length)) - 1
    };
    let mut sampler =
        KmvSampler::new(kmer_length, KMV_SAMPLE_CAPACITY).map_err(|e| anyhow!(e.to_string()))?;
    let mut per_file = Vec::with_capacity(input_files.len());
    let mut file_hashes = Vec::with_capacity(input_files.len());
    let mut totals = Stats::default();

    for input in input_files {
        let input_file_sha256 = crate::report::sha256_file(input)?;
        let stats = read_stats(input, kmer_length, &mut sampler, mask)?;
        totals.add_file(&stats)?;
        file_hashes.push(input_file_sha256.clone());
        per_file.push(FileReport {
            path: input.to_string_lossy().into_owned(),
            input_file_sha256,
            stats,
        });
    }

    // Top-level input_file_sha256: exact file hash for single input; for multiple inputs
    // deterministic SHA-256 over the concatenated per-file hex digests (order-sensitive).
    let input_file_sha256 = if file_hashes.len() == 1 {
        file_hashes[0].clone()
    } else {
        let joined = file_hashes.join("");
        format!("{:x}", Sha256::digest(joined.as_bytes()))
    };

    let mut sample_key_counts = BTreeMap::new();
    let mut sample_key_strand_counts = BTreeMap::new();
    for (encoded, counts) in sampler.into_sorted_map() {
        let dna = decode_kmer_u128(encoded, kmer_length);
        sample_key_counts.insert(dna.clone(), counts.canonical_total);
        sample_key_strand_counts.insert(dna, counts.canonical_strand_literal);
    }

    let report = Report {
        kmer_length: args.kmer_length,
        input_file_sha256,
        per_file,
        totals,
        sample_key_counts,
        sample_key_strand_counts,
        sample_method: "kmv-bottom-k-splitmix64-canonical-fixed-seed-v1",
        sample_capacity: KMV_SAMPLE_CAPACITY,
    };
    write_report(&args.output, &report, args.overwrite)?;
    eprintln!(
        "FASTQ audit written to {}: files={}, reads={}, bases={}, valid_kmer_windows={}",
        args.output.display(),
        report.per_file.len(),
        report.totals.reads,
        report.totals.bases,
        report.totals.valid_kmer_windows
    );
    Ok(())
}

fn read_stats(
    path: &Path,
    kmer_length: usize,
    sampler: &mut KmvSampler,
    mask: u128,
) -> Result<Stats> {
    let mut stream = SequenceStream::open_with_hint(path, SequenceFormat::Fastq)
        .map_err(|error| anyhow!("Failed to open FASTQ {}: {error}", path.display()))?;
    if stream.format() != SequenceFormat::Fastq {
        bail!("Input is not FASTQ format: {}", path.display());
    }
    let compression_name = stream.compression_type().name();
    let mut stats = Stats::default();
    let mut record = SequenceRecord::default();
    loop {
        let has_record = stream.next_into(&mut record).map_err(|error| {
            anyhow!(
                "Failed to read FASTQ {} ({}) : {error}",
                path.display(),
                compression_name
            )
        })?;
        if !has_record {
            break;
        }
        record
            .check()
            .map_err(|error| anyhow!("Invalid FASTQ record in {}: {error}", path.display()))?;
        stats
            .add_record(record.seq(), kmer_length, sampler, mask)
            .with_context(|| format!("Failed to audit FASTQ {}", path.display()))?;
    }
    Ok(stats)
}

fn validate_output(output: &Path, overwrite: bool) -> Result<()> {
    if overwrite {
        if let Ok(meta) = fs::symlink_metadata(output) {
            if meta.is_dir() {
                return Err(anyhow!(ProcessingError::invalid_input(format!(
                    "Output path is a directory, cannot overwrite with JSON file: {}",
                    output.display()
                ))));
            }
        }
        return Ok(());
    }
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
    if output.file_name().is_none() {
        bail!("Invalid FASTQ statistics output path: {}", output.display());
    }
    Ok(())
}

fn write_report(output: &Path, report: &Report, overwrite: bool) -> Result<()> {
    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temporary = tempfile::Builder::new()
        .prefix(".rustkmer-fastq-stats-")
        .tempfile_in(parent)
        .with_context(|| {
            format!(
                "Failed to create temporary output beside {}",
                output.display()
            )
        })?;
    {
        let mut writer = BufWriter::new(&mut temporary);
        serde_json::to_writer_pretty(&mut writer, report)
            .context("Failed to serialize FASTQ statistics")?;
        writer
            .write_all(b"\n")
            .context("Failed to finish FASTQ statistics JSON")?;
        writer
            .flush()
            .context("Failed to flush FASTQ statistics JSON")?;
    }
    temporary
        .as_file()
        .sync_all()
        .context("Failed to synchronize temporary FASTQ statistics")?;
    if overwrite {
        temporary
            .persist(output)
            .map_err(|error| anyhow!("Failed to publish {}: {}", output.display(), error.error))?;
    } else {
        temporary
            .persist_noclobber(output)
            .map_err(|error| anyhow!("Failed to publish {}: {}", output.display(), error.error))?;
    }
    Ok(())
}
