//! Native FASTQ/RKDB/histogram lineage consistency audit.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::cli::args::LineageAuditArgs;
use crate::database::format::{DatabaseHeader, KmerEntry};
use crate::database::reader::DatabaseReader;
use crate::error::ProcessingError;
use crate::kmer::encoding::encode_kmer_u128;
use crate::lineage::evaluate_content_sample;

const MAX_DIAGNOSTICS: usize = 16;

#[derive(Deserialize)]
struct FastqAuditPerFile {
    input_file_sha256: String,
}

#[derive(Deserialize)]
struct FastqAudit {
    kmer_length: u32,
    totals: FastqTotals,
    #[serde(default)]
    sample_key_counts: Option<BTreeMap<String, u64>>,
    #[serde(default)]
    sample_key_strand_counts: Option<BTreeMap<String, u64>>,
    #[serde(default)]
    input_file_sha256: Option<String>,
    #[serde(default)]
    per_file: Option<Vec<FastqAuditPerFile>>,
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
    max_coverage: u64,
}

struct DatabaseData {
    report: DatabaseReport,
    frequencies: BTreeMap<u64, u64>,
    min_count: u64,
    canonical: bool,
    sorted: bool,
    format_version: u16,
    producer: String,
    embedded_input_sha256: Vec<String>,
    min_count_param: Option<u64>,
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
    content_sample_identity_matches: bool,
    metadata_k_and_min_count_bin_consistent: bool,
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
            && self.content_sample_identity_matches
            && self.metadata_k_and_min_count_bin_consistent
    }
}

#[derive(Serialize)]
struct ContentIdentityReport {
    performed: bool,
    database_canonical: bool,
    database_min_count: u64,
    count_threshold_t: u64,
    sampled_keys_total: usize,
    eligible_keys: usize,
    filtered_low_count: usize,
    hit_keys: u64,
    count_exact_keys: u64,
    hit_lower_95: Option<f64>,
    count_exact_fraction: Option<f64>,
    wilson_z_95: f64,
    input_file_sha256: Option<String>,
    allow_min_count_filter_applied: bool,
    indistinguishability_boundary: &'static str,
}

#[derive(Serialize)]
struct ProvenanceReport {
    database_format_version: u16,
    producer: String,
    embedded_sha256_eligible: bool,
    embedded_input_sha256: Vec<String>,
    fastq_input_file_sha256: Option<String>,
    fastq_file_sha256s: Vec<String>,
    checked: bool,
    sha256_match: Option<bool>,
    decision_source: &'static str,
    min_count_param: Option<u64>,
    note: &'static str,
}

#[derive(Serialize)]
struct Report {
    inputs: InputPaths,
    expected: ExpectedCounts,
    fastq: FastqReport,
    database: DatabaseReport,
    histogram: HistogramReport,
    checks: Checks,
    content_identity: ContentIdentityReport,
    provenance: ProvenanceReport,
    status: &'static str,
    diagnostics: Vec<String>,
}

struct HistogramData {
    report: HistogramReport,
    rows_strictly_increasing: bool,
    frequency_vector_matches: bool,
    min_nonzero_coverage: Option<u64>,
}

const INDISTINGUISHABILITY_BOUNDARY: &str = "K-mer content sampling verifies sequence composition and counts only; it CANNOT distinguish different sequencing batches of the SAME genome/individual (biologically identical material sequenced in different runs has near-identical k-mer content). Same-material cross-batch swaps are indistinguishable by k-mer content alone. File-level identity requires SHA-256 provenance: in Phase 20d, count-produced .rkdb v3 embedded input SHA-256 digests are checked first against fastq-stats input_file_sha256, falling back to k-mer content sampling for v2, merge/convert-produced, or missing-digest databases.";

fn hex32_digest(b: &[u8; 32]) -> String {
    use std::fmt::Write as _;
    let mut s = String::with_capacity(64);
    for byte in b {
        let _ = write!(s, "{:02x}", byte);
    }
    s
}

/// Execute the lineage audit command.
pub fn execute_lineage_audit(args: LineageAuditArgs) -> Result<()> {
    validate_output(&args.output, args.overwrite)?;
    let fastq = read_fastq_audit(&args.fastq_stats)?;
    let database = read_database(&args.database)?;
    let mut diagnostics = Vec::new();
    let histogram = read_histogram(&args.histogram, &database, &mut diagnostics)?;
    let (content_ok, metadata_ok, content_identity, provenance) = evaluate_content_layer(
        &args,
        &fastq,
        &database,
        histogram.min_nonzero_coverage,
        &mut diagnostics,
    )?;

    let fastq_report = FastqReport {
        reads: fastq.totals.reads,
        bases: fastq.totals.bases,
        kmer_length: fastq.kmer_length,
        total_kmer_windows: fastq.totals.total_kmer_windows,
        valid_kmer_windows: fastq.totals.valid_kmer_windows,
    };
    let checks = Checks {
        fastq_kmer_length_matches_database: fastq_report.kmer_length == database.report.kmer_length,
        fastq_valid_windows_match_database_observations: if args.allow_min_count_filter
            && database.min_count > 1
        {
            fastq_report.valid_kmer_windows >= database.report.observations
        } else {
            fastq_report.valid_kmer_windows == database.report.observations
        },
        fastq_valid_windows_match_histogram_observations: if args.allow_min_count_filter
            && database.min_count > 1
        {
            fastq_report.valid_kmer_windows >= histogram.report.observations
        } else {
            fastq_report.valid_kmer_windows == histogram.report.observations
        },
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
        content_sample_identity_matches: content_ok,
        metadata_k_and_min_count_bin_consistent: metadata_ok,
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
        content_identity,
        provenance,
        status: if passed { "pass" } else { "fail" },
        diagnostics,
    };
    write_report(&args.output, &report, args.overwrite)?;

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
        Err(anyhow!(ProcessingError::invalid_input(format!(
            "Lineage audit failed; report written to {}: {}",
            args.output.display(),
            report.diagnostics.join("; ")
        ))))
    }
}

fn evaluate_content_layer(
    args: &LineageAuditArgs,
    fastq: &FastqAudit,
    database: &DatabaseData,
    histogram_min_nonzero: Option<u64>,
    diagnostics: &mut Vec<String>,
) -> Result<(bool, bool, ContentIdentityReport, ProvenanceReport)> {
    let threshold_t = 2u64.max(database.min_count);
    let metadata_ok = fastq.kmer_length == database.report.kmer_length
        && (database.report.distinct_kmers == 0
            || histogram_min_nonzero == Some(database.min_count));
    if fastq.kmer_length == database.report.kmer_length && !metadata_ok {
        add_diagnostic(
            diagnostics,
            format!(
                "Database minimum retained count m_db={} does not match histogram minimum non-zero coverage {:?}",
                database.min_count, histogram_min_nonzero
            ),
        );
    }

    // Collect per-file raw FASTQ SHA-256 candidates recorded by fastq-stats (fallback to top-level).
    let mut fastq_sha256s: Vec<String> = match &fastq.per_file {
        Some(pf) if !pf.is_empty() && pf.iter().all(|e| !e.input_file_sha256.trim().is_empty()) => {
            pf.iter()
                .map(|e| e.input_file_sha256.trim().to_ascii_lowercase())
                .collect()
        }
        _ => fastq
            .input_file_sha256
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| vec![s.to_ascii_lowercase()])
            .unwrap_or_default(),
    };
    fastq_sha256s.sort();
    fastq_sha256s.dedup();

    // Embedded digests are raw input sequence file SHA-256s only for producer == "count" v3 DBs.
    // For merge/convert outputs or older v3 files without a producer tag, digests may describe
    // intermediate .rkdb inputs rather than FASTQs, so those conservatively use sampling fallback.
    let embedded_sha256_eligible = database.format_version == 3
        && database.producer == "count"
        && !database.embedded_input_sha256.is_empty();
    let sha_checked = embedded_sha256_eligible && !fastq_sha256s.is_empty();
    let sha256_match: Option<bool> = if sha_checked {
        Some(fastq_sha256s.iter().all(|fq_s| {
            database
                .embedded_input_sha256
                .iter()
                .any(|emb_s| emb_s.eq_ignore_ascii_case(fq_s))
        }))
    } else {
        None
    };
    let decision_source: &'static str = if sha_checked {
        "embedded_sha256"
    } else {
        "sampling_fallback"
    };

    let (sample_ok, sample_performed, content_identity) =
        if let (Some(canon_map), Some(strand_map)) =
            (&fastq.sample_key_counts, &fastq.sample_key_strand_counts)
        {
            let mut triples = Vec::with_capacity(canon_map.len());
            for (dna_key, canonical_total) in canon_map {
                let encoded = encode_kmer_u128(dna_key).map_err(|e| {
                    anyhow!("Invalid sampled key DNA '{dna_key}' in fastq-stats JSON: {e}")
                })?;
                let (expected_db_count, freq_for_threshold) = if database.canonical {
                    (*canonical_total, *canonical_total)
                } else {
                    let lit = strand_map.get(dna_key).copied().unwrap_or(0);
                    (lit, lit)
                };
                triples.push((encoded, expected_db_count, freq_for_threshold));
            }
            let sampled_total = triples.len();
            // Sorted DB uses mmap binary search (no preload HashMap); unsorted or small DB preloads map once.
            let preload = !database.sorted || database.report.distinct_kmers <= 50_000;
            let reader = DatabaseReader::open(&args.database, preload).map_err(|e| {
                anyhow!("Failed to open RKDB via DatabaseReader for content audit: {e}")
            })?;
            let outcome = evaluate_content_sample(&triples, threshold_t, |target| {
                reader.query_encoded(target).ok().flatten()
            });
            let report = ContentIdentityReport {
                performed: true,
                database_canonical: database.canonical,
                database_min_count: database.min_count,
                count_threshold_t: threshold_t,
                sampled_keys_total: sampled_total,
                eligible_keys: outcome.eligible_keys,
                filtered_low_count: outcome.filtered_low_count,
                hit_keys: outcome.hit_keys,
                count_exact_keys: outcome.count_exact_keys,
                hit_lower_95: Some(outcome.hit_lower_95),
                count_exact_fraction: Some(outcome.count_exact_fraction),
                wilson_z_95: 1.959_963_984_540_054,
                input_file_sha256: fastq.input_file_sha256.clone(),
                allow_min_count_filter_applied: args.allow_min_count_filter,
                indistinguishability_boundary: INDISTINGUISHABILITY_BOUNDARY,
            };
            (outcome.passed, true, report)
        } else {
            // Legacy fastq-stats JSON without sampled keys: sampling layer marked not performed.
            (
                true,
                false,
                ContentIdentityReport {
                    performed: false,
                    database_canonical: database.canonical,
                    database_min_count: database.min_count,
                    count_threshold_t: threshold_t,
                    sampled_keys_total: 0,
                    eligible_keys: 0,
                    filtered_low_count: 0,
                    hit_keys: 0,
                    count_exact_keys: 0,
                    hit_lower_95: None,
                    count_exact_fraction: None,
                    wilson_z_95: 1.959_963_984_540_054,
                    input_file_sha256: fastq.input_file_sha256.clone(),
                    allow_min_count_filter_applied: args.allow_min_count_filter,
                    indistinguishability_boundary: INDISTINGUISHABILITY_BOUNDARY,
                },
            )
        };

    // Priority: embedded SHA-256 proves exact file identity first; k-mer sampling is the fallback
    // and remains cross-checked when present. A SHA-256 mismatch fails even if sample keys pass.
    let content_identity_pass = match (sha_checked, sha256_match) {
        (true, Some(true)) => sample_ok,
        (true, _) => false,
        _ => sample_ok,
    };

    if sha_checked && sha256_match == Some(false) {
        let unmatched: Vec<&String> = fastq_sha256s
            .iter()
            .filter(|s| {
                !database
                    .embedded_input_sha256
                    .iter()
                    .any(|e| e.eq_ignore_ascii_case(s))
            })
            .collect();
        add_diagnostic(
            diagnostics,
            format!(
                "Embedded SHA-256 provenance mismatch: FASTQ input SHA-256 {:?} not found among database embedded input digests {:?} (audited FASTQ is not a recorded input file of this database; decision_source=embedded_sha256)",
                unmatched, database.embedded_input_sha256
            ),
        );
    }
    if sample_performed && !sample_ok {
        add_diagnostic(
            diagnostics,
            format!(
                "Content sample identity check failed: hit={}/{} (Wilson 95% lower bound {:.4}), count_exact={}/{} (fraction {:.4}), T={}, gate requires hit_lower_95>=0.90 and count_exact_fraction>=0.98 (or 100% on small n<30)",
                content_identity.hit_keys,
                content_identity.eligible_keys,
                content_identity.hit_lower_95.unwrap_or(0.0),
                content_identity.count_exact_keys,
                content_identity.eligible_keys,
                content_identity.count_exact_fraction.unwrap_or(0.0),
                threshold_t
            ),
        );
    }

    let provenance = ProvenanceReport {
        database_format_version: database.format_version,
        producer: database.producer.clone(),
        embedded_sha256_eligible,
        embedded_input_sha256: database.embedded_input_sha256.clone(),
        fastq_input_file_sha256: fastq.input_file_sha256.clone(),
        fastq_file_sha256s: fastq_sha256s,
        checked: sha_checked,
        sha256_match,
        decision_source,
        min_count_param: database.min_count_param,
        note: "Embedded input SHA-256 digests are authoritative for file identity when producer=='count' (exact FASTQ file SHA-256 recorded at count time; recognizes renamed/copied identical files and rejects different file content). Fallback to k-mer sampling applies for v2 databases, merge/convert-produced or untagged v3 databases, or fastq-stats lacking input_file_sha256.",
    };

    Ok((
        content_identity_pass,
        metadata_ok,
        content_identity,
        provenance,
    ))
}

fn read_fastq_audit(path: &Path) -> Result<FastqAudit> {
    let file = File::open(path)
        .with_context(|| format!("Failed to open FASTQ audit {}", path.display()))?;
    serde_json::from_reader(BufReader::new(file))
        .with_context(|| format!("Failed to parse FASTQ audit JSON {}", path.display()))
}

fn read_database(path: &Path) -> Result<DatabaseData> {
    if matches!(
        crate::database::detect_database_file_kind(path),
        Ok(crate::database::DatabaseFileKind::BinaryV3)
    ) {
        // Propagate ProcessingError via `?` (into anyhow with downcast intact) so compressed archives
        // and corrupt v3 headers surface rc=4 and the `convert --decompress` hint verbatim.
        let vr = crate::database::format_v3::V3FileReader::open(path)?;
        let h = vr.header();
        let kmer_length = u32::from(h.kmer_size);
        let canonical = h.is_canonical();
        let sorted = h.is_sorted();
        let expected_distinct = h.total_distinct;
        let expected_obs = h.total_observations;
        let mut frequencies = BTreeMap::<u64, u64>::new();
        let mut min_count = u64::MAX;
        let mut max_coverage = 0_u64;
        let mut distinct_kmers = 0_u64;
        let mut observations = 0_u64;
        vr.for_each_entry(|_key, count| {
            if count == 0 {
                return Err(crate::error::ProcessingError::invalid_input(
                    "Invalid RKDB v3 entry: k-mer count must be positive",
                ));
            }
            distinct_kmers = distinct_kmers.checked_add(1).ok_or_else(|| {
                crate::error::ProcessingError::overflow("RKDB v3 distinct k-mer count overflow")
            })?;
            observations = observations.checked_add(count).ok_or_else(|| {
                crate::error::ProcessingError::overflow("RKDB v3 observation count overflow")
            })?;
            max_coverage = max_coverage.max(count);
            min_count = min_count.min(count);
            let f = frequencies.entry(count).or_insert(0);
            *f = f.checked_add(1).ok_or_else(|| {
                crate::error::ProcessingError::overflow("RKDB v3 frequency count overflow")
            })?;
            Ok(())
        })?;
        if distinct_kmers != expected_distinct || observations != expected_obs {
            bail!(
                "Invalid RKDB v3 header totals: header distinct={expected_distinct}, observations={expected_obs}, computed distinct={distinct_kmers}, observations={observations}"
            );
        }
        return Ok(DatabaseData {
            report: DatabaseReport {
                kmer_length,
                distinct_kmers,
                observations,
                max_coverage,
            },
            frequencies,
            min_count: if distinct_kmers == 0 { 0 } else { min_count },
            canonical,
            sorted,
            format_version: 3,
            producer: vr.metadata().producer.clone(),
            embedded_input_sha256: vr
                .metadata()
                .input_digests
                .iter()
                .map(|d| hex32_digest(&d.sha256))
                .collect(),
            min_count_param: vr.metadata().min_count,
        });
    }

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

    let mut frequencies = BTreeMap::<u64, u64>::new();
    let mut distinct_kmers = 0_u64;
    let mut observations = 0_u64;
    let mut max_coverage = 0_u64;
    let mut min_count = u64::MAX;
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
        max_coverage = max_coverage.max(u64::from(entry.count));
        min_count = min_count.min(u64::from(entry.count));
        let frequency = frequencies.entry(u64::from(entry.count)).or_insert(0);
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
        min_count: if distinct_kmers == 0 { 0 } else { min_count },
        canonical: header.canonical,
        sorted: header.sorted,
        format_version: header.version,
        producer: String::new(),
        embedded_input_sha256: Vec::new(),
        min_count_param: None,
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
    let mut min_nonzero_coverage: Option<u64> = None;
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
        if frequency > 0 {
            min_nonzero_coverage =
                Some(min_nonzero_coverage.map_or(coverage, |m: u64| m.min(coverage)));
        }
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

        if report.rows <= database.report.max_coverage {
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
                    .get(&expected_coverage)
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

    let expected_rows = database.report.max_coverage;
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
        min_nonzero_coverage,
    })
}

fn add_diagnostic(diagnostics: &mut Vec<String>, diagnostic: String) {
    if diagnostics.len() < MAX_DIAGNOSTICS {
        diagnostics.push(diagnostic);
    }
}

fn validate_output(output: &Path, overwrite: bool) -> Result<()> {
    if overwrite {
        if let Ok(meta) = fs::symlink_metadata(output) {
            if meta.is_dir() {
                return Err(anyhow!(ProcessingError::invalid_input(format!(
                    "Output path is a directory, cannot overwrite with report file: {}",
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
        bail!("Invalid lineage audit output path: {}", output.display());
    }
    Ok(())
}

fn write_report(output: &Path, report: &Report, overwrite: bool) -> Result<()> {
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
