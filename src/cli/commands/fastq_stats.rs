//! Independent streaming FASTQ audit statistics.

use std::fs;
use std::io::{BufWriter, Write};
use std::path::Path;

use anyhow::{anyhow, bail, Context, Result};
use serde::Serialize;

use crate::cli::args::FastqStatsArgs;
use crate::io::sequence_stream::SequenceStream;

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
    #[serde(flatten)]
    stats: Stats,
}

#[derive(Serialize)]
struct Report {
    kmer_length: u32,
    per_file: Vec<FileReport>,
    totals: Stats,
}

impl Stats {
    fn add_record(&mut self, sequence: &[u8], kmer_length: usize) -> Result<()> {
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
                .map_or(read_length, |minimum| minimum.min(read_length)),
        );
        self.max_read_length = Some(
            self.max_read_length
                .map_or(read_length, |maximum| maximum.max(read_length)),
        );

        let windows = sequence.len().saturating_sub(kmer_length - 1);
        self.total_kmer_windows = self
            .total_kmer_windows
            .checked_add(u64::try_from(windows).context("K-mer window count exceeds u64")?)
            .ok_or_else(|| anyhow!("Total k-mer window count overflow"))?;

        let mut valid_run = 0_usize;
        for &base in sequence {
            if matches!(base, b'A' | b'C' | b'G' | b'T' | b'a' | b'c' | b'g' | b't') {
                valid_run += 1;
                if valid_run >= kmer_length {
                    self.valid_kmer_windows = self
                        .valid_kmer_windows
                        .checked_add(1)
                        .ok_or_else(|| anyhow!("Valid k-mer window count overflow"))?;
                }
            } else {
                valid_run = 0;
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
            .ok_or_else(|| anyhow!("Total valid k-mer window count overflow"))?;
        Ok(())
    }
}

/// Execute the FASTQ audit command.
pub fn execute_fastq_stats(args: FastqStatsArgs) -> Result<()> {
    validate_output(&args.output)?;
    for input in &args.input {
        let metadata = fs::metadata(input)
            .with_context(|| format!("Failed to inspect FASTQ input {}", input.display()))?;
        if !metadata.is_file() {
            bail!("FASTQ input is not a regular file: {}", input.display());
        }
    }

    let kmer_length = args.kmer_length as usize;
    let mut per_file = Vec::with_capacity(args.input.len());
    let mut totals = Stats::default();
    for input in &args.input {
        let stats = read_stats(input, kmer_length)?;
        totals.add_file(&stats)?;
        per_file.push(FileReport {
            path: input.to_string_lossy().into_owned(),
            stats,
        });
    }
    let report = Report {
        kmer_length: args.kmer_length,
        per_file,
        totals,
    };
    write_report(&args.output, &report)?;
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

fn read_stats(path: &Path, kmer_length: usize) -> Result<Stats> {
    let mut stream =
        SequenceStream::open_with_hint(path, crate::io::sequence_stream::SequenceFormat::Fastq)
            .map_err(|error| anyhow!("Failed to open FASTQ {}: {error}", path.display()))?;
    if stream.format() != crate::io::sequence_stream::SequenceFormat::Fastq {
        bail!("Input is not FASTQ format: {}", path.display());
    }
    let compression_name = stream.compression_type().name();
    let mut stats = Stats::default();
    let mut record = crate::io::sequence_stream::SequenceRecord::default();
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
            .add_record(record.seq(), kmer_length)
            .with_context(|| format!("Failed to audit FASTQ {}", path.display()))?;
    }
    Ok(stats)
}

fn validate_output(output: &Path) -> Result<()> {
    match fs::symlink_metadata(output) {
        Ok(_) => bail!("Output path already exists: {}", output.display()),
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

fn write_report(output: &Path, report: &Report) -> Result<()> {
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
    temporary
        .persist_noclobber(output)
        .map_err(|error| anyhow!("Failed to publish {}: {}", output.display(), error.error))?;
    Ok(())
}
