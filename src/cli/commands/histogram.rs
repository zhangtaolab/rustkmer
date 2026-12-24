//! Native RKDB to two-column k-mer histogram conversion.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

use anyhow::{anyhow, bail, Context};

use crate::cli::args::HistogramArgs;
use crate::database::format::{DatabaseHeader, KmerEntry};

struct HistogramSummary {
    kmer_size: u8,
    distinct_entries: u64,
    weighted_kmer_total: u128,
    max_coverage: u32,
}

/// Execute the histogram command.
pub fn execute_histogram(args: HistogramArgs) -> anyhow::Result<()> {
    let (frequencies, summary) = read_database(&args.database)?;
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

fn read_database(path: &Path) -> anyhow::Result<(BTreeMap<u32, u64>, HistogramSummary)> {
    let file = File::open(path)
        .with_context(|| format!("Failed to open RKDB database {}", path.display()))?;
    let mut reader = BufReader::new(file);
    let header = DatabaseHeader::read_from(&mut reader)
        .with_context(|| format!("Failed to read RKDB header from {}", path.display()))?;
    header
        .validate()
        .map_err(|error| anyhow!("Invalid RKDB header: {error}"))?;
    if header.total_kmers == 0 {
        bail!("Cannot build a histogram from an empty RKDB database");
    }

    reader
        .seek(SeekFrom::Start(header.data_offset))
        .context("Failed to seek to the RKDB data section")?;

    let mut frequencies = BTreeMap::<u32, u64>::new();
    for index in 0..header.total_kmers {
        let entry = KmerEntry::read_from(&mut reader)
            .with_context(|| format!("Failed to read RKDB entry {index}"))?;
        if entry.count == 0 {
            bail!("Invalid RKDB entry {index}: k-mer count must be positive");
        }
        let frequency = frequencies.entry(entry.count).or_insert(0);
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
    let max_coverage = frequencies
        .keys()
        .next_back()
        .copied()
        .ok_or_else(|| anyhow!("Cannot build a histogram from an empty RKDB database"))?;

    Ok((
        frequencies,
        HistogramSummary {
            kmer_size: header.kmer_size,
            distinct_entries: header.total_kmers,
            weighted_kmer_total,
            max_coverage,
        },
    ))
}

fn write_histogram(
    output: &Path,
    frequencies: &BTreeMap<u32, u64>,
    max_coverage: u32,
) -> anyhow::Result<()> {
    match fs::symlink_metadata(output) {
        Ok(_) => bail!("Output path already exists: {}", output.display()),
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
        .context("Failed to synchronize the temporary histogram")?;

    // This uses an atomic no-replace rename where supported, so a path created
    // after the check above still cannot be overwritten.
    temporary
        .persist_noclobber(output)
        .map_err(|error| anyhow!("Failed to publish {}: {}", output.display(), error.error))?;
    Ok(())
}
