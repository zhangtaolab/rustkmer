//! Native FASTQ/RKDB/histogram lineage consistency audit.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::cli::args::LineageAuditArgs;
use crate::database::format::{DatabaseHeader, KmerEntry};

const MAX_DIAGNOSTICS: usize = 16;

#[derive(Deserialize)]
struct FastqAudit {
    kmer_length: u32,
    totals: FastqTotals,
}

#[derive(Deserialize)]
struct FastqTotals {
    reads: u64,
    bases: u64,
    total_kmer_windows: u64,
    valid_kmer_windows: u64,
}

#[derive(Serialize)]
struct InputPaths {
    fastq_stats: String,
    database: String,
    histogram: String,
}

#[derive(Serialize)]
struct ExpectedCounts {
    reads: Option<u64>,
    bases: Option<u64>,
}

#[derive(Serialize)]
struct FastqReport {
    reads: u64,
    bases: u64,
    kmer_length: u32,
    total_kmer_windows: u64,
    valid_kmer_windows: u64,
}

#[derive(Serialize)]
struct DatabaseReport {
    kmer_length: u32,
    distinct_kmers: u64,
    observations: u64,
    max_coverage: u32,
}

struct DatabaseData {
    report: DatabaseReport,
    frequencies: BTreeMap<u32, u64>,
}

#[derive(Serialize)]
struct HistogramReport {
    rows: u64,
    max_coverage: u64,
    distinct_kmers: u64,
    observations: u64,
}

#[derive(Serialize)]
struct Checks {
    fastq_kmer_length_matches_database: bool,
    fastq_valid_windows_match_database_observations: bool,
    fastq_valid_windows_match_histogram_observations: bool,
    database_observations_match_histogram_observations: bool,
    database_distinct_matches_histogram_distinct: bool,
    histogram_rows_strictly_increasing: bool,
    histogram_frequency_vector_matches: bool,
    expected_reads: Option<bool>,
    expected_bases: Option<bool>,
}

impl Checks {
    fn passed(&self) -> bool {
        self.fastq_kmer_length_matches_database
            && self.fastq_valid_windows_match_database_observations
            && self.fastq_valid_windows_match_histogram_observations
            && self.database_observations_match_histogram_observations
            && self.database_distinct_matches_histogram_distinct
            && self.histogram_rows_strictly_increasing
            && self.histogram_frequency_vector_matches
            && self.expected_reads.unwrap_or(true)
            && self.expected_bases.unwrap_or(true)
    }
}

#[derive(Serialize)]
struct Report {
    inputs: InputPaths,
    expected: ExpectedCounts,
    fastq: FastqReport,
    database: DatabaseReport,
    histogram: HistogramReport,
    checks: Checks,
    status: &'static str,
    diagnostics: Vec<String>,
}

struct HistogramData {
    report: HistogramReport,
    rows_strictly_increasing: bool,
    frequency_vector_matches: bool,
}

/// Execute the lineage audit command.
pub fn execute_lineage_audit(args: LineageAuditArgs) -> Result<()> {
    validate_output(&args.output)?;
    let fastq = read_fastq_audit(&args.fastq_stats)?;
    let database = read_database(&args.database)?;
    let mut diagnostics = Vec::new();
    let histogram = read_histogram(&args.histogram, &database, &mut diagnostics)?;

    let fastq_report = FastqReport {
        reads: fastq.totals.reads,
        bases: fastq.totals.bases,
        kmer_length: fastq.kmer_length,
        total_kmer_windows: fastq.totals.total_kmer_windows,
        valid_kmer_windows: fastq.totals.valid_kmer_windows,
    };
    let checks = Checks {
        fastq_kmer_length_matches_database: fastq_report.kmer_length == database.report.kmer_length,
        fastq_valid_windows_match_database_observations: fastq_report.valid_kmer_windows
            == database.report.observations,
        fastq_valid_windows_match_histogram_observations: fastq_report.valid_kmer_windows
            == histogram.report.observations,
        database_observations_match_histogram_observations: database.report.observations
            == histogram.report.observations,
        database_distinct_matches_histogram_distinct: database.report.distinct_kmers
            == histogram.report.distinct_kmers,
        histogram_rows_strictly_increasing: histogram.rows_strictly_increasing,
        histogram_frequency_vector_matches: histogram.frequency_vector_matches,
        expected_reads: args
            .expected_reads
            .map(|expected| expected == fastq_report.reads),
        expected_bases: args
            .expected_bases
            .map(|expected| expected == fastq_report.bases),
    };

    if !checks.fastq_kmer_length_matches_database {
        add_diagnostic(
            &mut diagnostics,
            format!(
                "FASTQ k={} does not match RKDB k={}",
                fastq_report.kmer_length, database.report.kmer_length
            ),
        );
    }
    if !checks.fastq_valid_windows_match_database_observations {
        add_diagnostic(
            &mut diagnostics,
            format!(
                "FASTQ valid k-mer windows={} do not match RKDB observations={}",
                fastq_report.valid_kmer_windows, database.report.observations
            ),
        );
    }
    if !checks.fastq_valid_windows_match_histogram_observations {
        add_diagnostic(
            &mut diagnostics,
            format!(
                "FASTQ valid k-mer windows={} do not match histogram observations={}",
                fastq_report.valid_kmer_windows, histogram.report.observations
            ),
        );
    }
    if !checks.database_observations_match_histogram_observations {
        add_diagnostic(
            &mut diagnostics,
            format!(
                "RKDB observations={} do not match histogram observations={}",
                database.report.observations, histogram.report.observations
            ),
        );
    }
    if !checks.database_distinct_matches_histogram_distinct {
        add_diagnostic(
            &mut diagnostics,
            format!(
                "RKDB distinct k-mers={} do not match histogram distinct k-mers={}",
                database.report.distinct_kmers, histogram.report.distinct_kmers
            ),
        );
    }
    if checks.expected_reads == Some(false) {
        add_diagnostic(
            &mut diagnostics,
            format!(
                "FASTQ reads={} do not match expected reads={}",
                fastq_report.reads,
                args.expected_reads.expect("checked expected reads")
            ),
        );
    }
    if checks.expected_bases == Some(false) {
        add_diagnostic(
            &mut diagnostics,
            format!(
                "FASTQ bases={} do not match expected bases={}",
                fastq_report.bases,
                args.expected_bases.expect("checked expected bases")
            ),
        );
    }

    let passed = checks.passed();
    let report = Report {
        inputs: InputPaths {
            fastq_stats: args.fastq_stats.to_string_lossy().into_owned(),
            database: args.database.to_string_lossy().into_owned(),
            histogram: args.histogram.to_string_lossy().into_owned(),
        },
        expected: ExpectedCounts {
            reads: args.expected_reads,
            bases: args.expected_bases,
        },
        fastq: fastq_report,
        database: database.report,
        histogram: histogram.report,
        checks,
        status: if passed { "pass" } else { "fail" },
        diagnostics,
    };
    write_report(&args.output, &report)?;

    if passed {
        eprintln!(
            "Lineage audit passed: reads={}, bases={}, k={}, distinct_kmers={}, observations={}",
            report.fastq.reads,
            report.fastq.bases,
            report.database.kmer_length,
            report.database.distinct_kmers,
            report.database.observations
        );
        Ok(())
    } else {
        bail!(
            "Lineage audit failed; report written to {}: {}",
            args.output.display(),
            report.diagnostics.join("; ")
        )
    }
}

fn read_fastq_audit(path: &Path) -> Result<FastqAudit> {
    let file = File::open(path)
        .with_context(|| format!("Failed to open FASTQ audit {}", path.display()))?;
    serde_json::from_reader(BufReader::new(file))
        .with_context(|| format!("Failed to parse FASTQ audit JSON {}", path.display()))
}

fn read_database(path: &Path) -> Result<DatabaseData> {
    let file = File::open(path)
        .with_context(|| format!("Failed to open RKDB database {}", path.display()))?;
    let mut reader = BufReader::new(file);
    let header = DatabaseHeader::read_from(&mut reader)
        .with_context(|| format!("Failed to read RKDB header from {}", path.display()))?;
    header
        .validate()
        .map_err(|error| anyhow!("Invalid RKDB header in {}: {error}", path.display()))?;
    reader
        .seek(SeekFrom::Start(header.data_offset))
        .with_context(|| format!("Failed to seek to RKDB data in {}", path.display()))?;

    let mut frequencies = BTreeMap::<u32, u64>::new();
    let mut distinct_kmers = 0_u64;
    let mut observations = 0_u64;
    let mut max_coverage = 0_u32;
    for index in 0..header.total_kmers {
        let entry = KmerEntry::read_from(&mut reader).with_context(|| {
            format!("Failed to read RKDB entry {index} from {}", path.display())
        })?;
        if entry.count == 0 {
            bail!("Invalid RKDB entry {index}: k-mer count must be positive");
        }
        distinct_kmers = distinct_kmers
            .checked_add(1)
            .ok_or_else(|| anyhow!("RKDB distinct k-mer count overflow"))?;
        observations = observations
            .checked_add(u64::from(entry.count))
            .ok_or_else(|| anyhow!("RKDB observation count overflow at entry {index}"))?;
        max_coverage = max_coverage.max(entry.count);
        let frequency = frequencies.entry(entry.count).or_insert(0);
        *frequency = frequency
            .checked_add(1)
            .ok_or_else(|| anyhow!("RKDB frequency overflow at coverage {}", entry.count))?;
    }

    let mut trailing = [0_u8; 1];
    if reader
        .read(&mut trailing)
        .with_context(|| format!("Failed to validate the end of RKDB {}", path.display()))?
        != 0
    {
        bail!("Invalid RKDB database: trailing data after the declared entries");
    }

    Ok(DatabaseData {
        report: DatabaseReport {
            kmer_length: u32::from(header.kmer_size),
            distinct_kmers,
            observations,
            max_coverage,
        },
        frequencies,
    })
}

fn read_histogram(
    path: &Path,
    database: &DatabaseData,
    diagnostics: &mut Vec<String>,
) -> Result<HistogramData> {
    let file =
        File::open(path).with_context(|| format!("Failed to open histogram {}", path.display()))?;
    let reader = BufReader::new(file);
    let mut report = HistogramReport {
        rows: 0,
        max_coverage: 0,
        distinct_kmers: 0,
        observations: 0,
    };
    let mut rows_strictly_increasing = true;
    let mut frequency_vector_matches = true;
    let mut previous_coverage = None;

    for (index, line) in reader.lines().enumerate() {
        let line_number = index + 1;
        let line = line.with_context(|| {
            format!(
                "Failed to read histogram line {line_number} from {}",
                path.display()
            )
        })?;
        let mut fields = line.split_whitespace();
        let coverage_text = fields.next().ok_or_else(|| {
            anyhow!("Malformed histogram line {line_number}: expected two columns")
        })?;
        let frequency_text = fields.next().ok_or_else(|| {
            anyhow!("Malformed histogram line {line_number}: expected two columns")
        })?;
        if fields.next().is_some() {
            bail!("Malformed histogram line {line_number}: expected exactly two columns");
        }
        let coverage = coverage_text.parse::<u64>().with_context(|| {
            format!("Malformed histogram coverage at line {line_number}: {coverage_text:?}")
        })?;
        let frequency = frequency_text.parse::<u64>().with_context(|| {
            format!("Malformed histogram frequency at line {line_number}: {frequency_text:?}")
        })?;

        report.rows = report
            .rows
            .checked_add(1)
            .ok_or_else(|| anyhow!("Histogram row count overflow"))?;
        report.max_coverage = report.max_coverage.max(coverage);
        report.distinct_kmers = report
            .distinct_kmers
            .checked_add(frequency)
            .ok_or_else(|| anyhow!("Histogram distinct k-mer count overflow"))?;
        let weighted = coverage
            .checked_mul(frequency)
            .ok_or_else(|| anyhow!("Histogram observation overflow at line {line_number}"))?;
        report.observations = report
            .observations
            .checked_add(weighted)
            .ok_or_else(|| anyhow!("Histogram observation count overflow"))?;

        if previous_coverage.is_some_and(|previous| coverage <= previous) {
            rows_strictly_increasing = false;
            add_diagnostic(
                diagnostics,
                format!(
                    "Histogram coverage {coverage} at line {line_number} is not strictly increasing"
                ),
            );
        }
        previous_coverage = Some(coverage);

        if report.rows <= u64::from(database.report.max_coverage) {
            let expected_coverage = report.rows;
            if coverage != expected_coverage {
                frequency_vector_matches = false;
                add_diagnostic(
                    diagnostics,
                    format!(
                        "Histogram line {line_number} has coverage {coverage}, expected {expected_coverage}"
                    ),
                );
            } else {
                let expected_frequency = database
                    .frequencies
                    .get(&(expected_coverage as u32))
                    .copied()
                    .unwrap_or(0);
                if frequency != expected_frequency {
                    frequency_vector_matches = false;
                    add_diagnostic(
                        diagnostics,
                        format!(
                            "Histogram coverage {coverage} has frequency {frequency}, expected {expected_frequency}"
                        ),
                    );
                }
            }
        } else {
            frequency_vector_matches = false;
            add_diagnostic(
                diagnostics,
                format!("Histogram has extra row at coverage {coverage} (line {line_number})"),
            );
        }
    }

    let expected_rows = u64::from(database.report.max_coverage);
    if report.rows < expected_rows {
        frequency_vector_matches = false;
        add_diagnostic(
            diagnostics,
            format!(
                "Histogram is missing coverage rows {} through {expected_rows}",
                report.rows + 1
            ),
        );
    }

    Ok(HistogramData {
        report,
        rows_strictly_increasing,
        frequency_vector_matches,
    })
}

fn add_diagnostic(diagnostics: &mut Vec<String>, diagnostic: String) {
    if diagnostics.len() < MAX_DIAGNOSTICS {
        diagnostics.push(diagnostic);
    }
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
        bail!("Invalid lineage audit output path: {}", output.display());
    }
    Ok(())
}

fn write_report(output: &Path, report: &Report) -> Result<()> {
    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temporary = tempfile::Builder::new()
        .prefix(".rustkmer-lineage-audit-")
        .tempfile_in(parent)
        .with_context(|| {
            format!(
                "Failed to create temporary lineage audit beside {}",
                output.display()
            )
        })?;
    {
        let mut writer = BufWriter::new(&mut temporary);
        serde_json::to_writer_pretty(&mut writer, report)
            .context("Failed to serialize lineage audit")?;
        writer
            .write_all(b"\n")
            .context("Failed to finish lineage audit JSON")?;
        writer
            .flush()
            .context("Failed to flush lineage audit JSON")?;
    }
    temporary
        .as_file()
        .sync_all()
        .context("Failed to synchronize temporary lineage audit")?;
    temporary
        .persist_noclobber(output)
        .map_err(|error| anyhow!("Failed to publish {}: {}", output.display(), error.error))?;
    Ok(())
}
