use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{anyhow, bail, Context, Result};

use crate::cli::args::{SmuInputFormat, SmudgeplotArgs};
use crate::database::format::RKDatabase;
use crate::database::format_v3::V3FileReader;
use crate::database::text_reader::{detect_database_file_kind, DatabaseFileKind};
use crate::error::ProcessingError;
use crate::report::{self, smudgeplot as smudgeplot_report};
use crate::smudgeplot::cutoff::{dense_histogram, estimate_lower_cutoff_L};
use crate::smudgeplot::{
    analyze_smudges_with_refine, hetmer_histogram_from_rkdb, hetmer_histogram_from_u64_entries,
    local_aggregation, LambdaGridConfig, LocalAggregationConfig, PairSearchConfig, SmuRow,
    SmuTable,
};

pub fn execute_smudgeplot(args: SmudgeplotArgs) -> Result<()> {
    validate(&args)?;
    let input = args
        .database
        .as_ref()
        .or(args.smu.as_ref())
        .expect("clap requires one input");
    let input_sha256 = report::sha256_file(input)?;
    let local_config = LocalAggregationConfig {
        distance: args.distance,
        noise_filter: args.noise_filter,
        mask_errors: !args.no_mask_errors,
    };
    let (table, metadata) = if let Some(database_path) = &args.database {
        let mut pair_search = PairSearchConfig {
            min_count: args.lower_count.unwrap_or(1),
            sum_max: args.max_pair_coverage,
            oriented_pair_counting: !args.canonical_pairs,
            legacy_exclude_minor_500: args.legacy_exclude_minor_500,
        };
        if matches!(
            detect_database_file_kind(database_path),
            Ok(DatabaseFileKind::BinaryV3)
        ) {
            // Phase 20b: stream v3 pairs with exact u64 counts without materializing v2 u32 RKDatabase.
            // `?` converts ProcessingError into anyhow preserving downcast (rc=4 + hint on archives).
            let vr = V3FileReader::open(database_path)?;
            let k = vr.header().kmer_size;
            let total_distinct = vr.header().total_distinct;
            let pairs = vr.collect_sorted_pairs()?;
            if args.auto_lower_count {
                let min_count = auto_lower_count(pairs.iter().map(|(_, count)| *count))?;
                pair_search.min_count = min_count;
                eprintln!("info: auto-estimated lower_count L={min_count} (cutoff heuristic)");
            }
            let table = hetmer_histogram_from_u64_entries(usize::from(k), pairs, &pair_search)
                .context("RKDB v3 pair extraction failed")?;
            let rows_usize = usize::try_from(total_distinct).unwrap_or(usize::MAX);
            let metadata = smudgeplot_report::RunMetadata {
                input_kind: "rkdb",
                raw_input_rows: rows_usize,
                database_kmer_size: Some(u8::try_from(k).unwrap_or(u8::MAX)),
                database_entries: Some(rows_usize),
                pair_search: Some(pair_search),
                local_config,
            };
            (table, metadata)
        } else {
            let database = RKDatabase::from_file_path(database_path)
                .map_err(|error| anyhow::anyhow!(error.to_string()))
                .with_context(|| format!("cannot read RKDB {}", database_path.display()))?;
            if args.auto_lower_count {
                let min_count =
                    auto_lower_count(database.entries.iter().map(|entry| u64::from(entry.count)))?;
                pair_search.min_count = min_count;
                eprintln!("info: auto-estimated lower_count L={min_count} (cutoff heuristic)");
            }
            let table = hetmer_histogram_from_rkdb(&database, &pair_search)
                .context("RKDB pair extraction failed")?;
            let metadata = smudgeplot_report::RunMetadata {
                input_kind: "rkdb",
                raw_input_rows: database.entries.len(),
                database_kmer_size: Some(database.header.kmer_size),
                database_entries: Some(database.entries.len()),
                pair_search: Some(pair_search),
                local_config,
            };
            (table, metadata)
        }
    } else {
        let smu_path = args.smu.as_ref().expect("validated SMU input");
        let content = std::fs::read_to_string(smu_path)
            .with_context(|| format!("cannot read SMU {}", smu_path.display()))?;
        let table = parse_smu_table(&content, args.input_format).with_context(|| {
            format!(
                "invalid SMU {} (input-format {:?}; three-column order is covB covA freq)",
                smu_path.display(),
                args.input_format
            )
        })?;
        let metadata = smudgeplot_report::RunMetadata {
            input_kind: "smu",
            raw_input_rows: content.lines().count(),
            database_kmer_size: None,
            database_entries: None,
            pair_search: None,
            local_config,
        };
        (table, metadata)
    };

    if table.is_empty() {
        if args.lambda.is_none() {
            return fail_auto_no_lambda(
                &args,
                input,
                &input_sha256,
                &table,
                "no valid coverage pairs remain after SMU/pair extraction",
            );
        }
        bail!("no valid coverage pairs remain; no output was created");
    }
    let aggregation = local_aggregation(&table, &local_config)?;
    if aggregation.stats.total == 0 {
        if args.lambda.is_none() {
            return fail_auto_no_lambda(
                &args,
                input,
                &input_sha256,
                &table,
                "coverage-pair frequency total is zero after local aggregation",
            );
        }
        bail!("coverage-pair frequency total is zero; no output was created");
    }
    let grid = LambdaGridConfig {
        min_cov: args.min_coverage,
        max_cov: args.max_coverage,
    };
    let analysis =
        match analyze_smudges_with_refine(&aggregation, &grid, args.lambda, args.refine_lambda) {
            Ok(analysis) if analysis.lambda.is_finite() && analysis.lambda > 0.0 => analysis,
            Ok(_) => {
                if args.lambda.is_none() {
                    return fail_auto_no_lambda(
                        &args,
                        input,
                        &input_sha256,
                        &table,
                        "automatic lambda search produced a non-finite or non-positive lambda",
                    );
                }
                bail!("smudgeplot analysis failed: non-finite fixed lambda result");
            }
            Err(error) => {
                if args.lambda.is_none() {
                    return fail_auto_no_lambda(
                        &args,
                        input,
                        &input_sha256,
                        &table,
                        &format!("automatic lambda search failed: {error}"),
                    );
                }
                return Err(
                    anyhow!(error).context("smudgeplot analysis failed; no output was created")
                );
            }
        };

    let files = smudgeplot_report::build_files(
        input,
        &args.output_dir,
        &input_sha256,
        &table,
        &aggregation,
        &analysis,
        &grid,
        &metadata,
    )
    .context("could not render smudgeplot report; no output was created")?;
    report::write_output_directory_with_policy(&args.output_dir, &files, args.overwrite)?;
    eprintln!(
        "Smudgeplot analysis complete: {} (lambda {:.4}, {} SMU cells)",
        args.output_dir.display(),
        analysis.lambda,
        table.len()
    );
    Ok(())
}

fn fail_auto_no_lambda(
    args: &SmudgeplotArgs,
    input: &Path,
    input_sha256: &str,
    table: &SmuTable,
    reason: &str,
) -> Result<()> {
    write_no_lambda_diagnostics(args, input, input_sha256, table, reason)?;
    Err(anyhow!(ProcessingError::low_confidence(format!(
        "no usable lambda in automatic smudgeplot search: {} (complete diagnostic report written atomically to {})",
        reason,
        args.output_dir.display()
    ))))
}

fn write_no_lambda_diagnostics(
    args: &SmudgeplotArgs,
    input: &Path,
    input_sha256: &str,
    table: &SmuTable,
    reason: &str,
) -> Result<()> {
    let mut files = BTreeMap::new();
    let mut pairs = Vec::new();
    table
        .write_to(&mut pairs)
        .map_err(|e| anyhow!("cannot encode diagnostic pairs.smu: {e}"))?;
    files.insert("pairs.smu".to_string(), String::from_utf8(pairs)?);
    files.insert(
        "summary.txt".to_string(),
        format!(
            "Smudgeplot automatic lambda search diagnostic\nstatus: no_usable_lambda\nexit_code: 6\ninput: {}\ninput_sha256: {}\nmin_coverage: {}\nmax_coverage: {}\nsmu_cells: {}\nreason: {}\n",
            input.display(),
            input_sha256,
            args.min_coverage,
            args.max_coverage,
            table.len(),
            reason
        ),
    );
    let diag = serde_json::json!({
        "schema_version": report::SCHEMA_VERSION,
        "analysis": "smudgeplot",
        "status": "no_usable_lambda",
        "exit_code": 6,
        "error_code": "LOW_CONFIDENCE",
        "lambda": serde_json::Value::Null,
        "min_coverage": args.min_coverage,
        "max_coverage": args.max_coverage,
        "smu_cells": table.len(),
        "input_sha256": input_sha256,
        "reason": reason,
    });
    files.insert(
        "diagnostics.json".to_string(),
        format!("{}\n", serde_json::to_string_pretty(&diag)?),
    );
    report::write_output_directory_with_policy(&args.output_dir, &files, args.overwrite)
}

fn is_header_line(line: &str) -> bool {
    let Some(first) = line.split_whitespace().next() else {
        return false;
    };
    if first.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    let lower: Vec<String> = line
        .split_whitespace()
        .map(|t| t.to_ascii_lowercase())
        .collect();
    lower.iter().any(|t| {
        matches!(
            t.as_str(),
            "covb" | "cova" | "freq" | "frequency" | "minor" | "major"
        ) || t.starts_with("cov")
    })
}

fn parse_u32_field(field: &str, line_number: usize, name: &str) -> Result<u32> {
    if field.is_empty() || !field.bytes().all(|b| b.is_ascii_digit()) {
        bail!("line {line_number}: {name} must be an unsigned decimal integer, got '{field}'");
    }
    field
        .parse::<u32>()
        .map_err(|_| anyhow!("line {line_number}: {name} exceeds u32 range"))
}

fn parse_u64_field(field: &str, line_number: usize, name: &str) -> Result<u64> {
    if field.is_empty() || !field.bytes().all(|b| b.is_ascii_digit()) {
        bail!("line {line_number}: {name} must be an unsigned decimal integer, got '{field}'");
    }
    field
        .parse::<u64>()
        .map_err(|_| anyhow!("line {line_number}: {name} exceeds u64 range"))
}

fn parse_official_lines(raw_lines: &[(usize, String)]) -> Result<SmuTable> {
    let mut data_start = 0usize;
    // Column index mapping `(covB, covA, freq)` for three-column official rows.
    let mut col_idx: Option<(usize, usize, usize)> = None;

    if let Some((_, first)) = raw_lines.first() {
        if is_header_line(first) {
            let headers: Vec<String> = first
                .split_whitespace()
                .map(|s| s.to_ascii_lowercase())
                .collect();
            data_start = 1;
            if headers.len() == 3 {
                let find_col =
                    |names: &[&str]| headers.iter().position(|h| names.contains(&h.as_str()));
                if let (Some(ib), Some(ia), Some(ifreq)) = (
                    find_col(&["covb", "minor", "b"]),
                    find_col(&["cova", "major", "a"]),
                    find_col(&["freq", "frequency"]),
                ) {
                    col_idx = Some((ib, ia, ifreq));
                } else {
                    bail!(
                        "unrecognized official .smu header (expected covB covA freq column names)"
                    );
                }
            } else {
                bail!(
                    "official .smu header must have three columns (covB covA freq), got {}",
                    headers.len()
                );
            }
        }
    }

    let mut rows = Vec::with_capacity(raw_lines.len().saturating_sub(data_start));
    for (line_number, line) in &raw_lines[data_start..] {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() == 3 {
            let (ib, ia, ifreq) = col_idx.unwrap_or((0, 1, 2));
            let x = parse_u32_field(fields[ib], *line_number, "covB")?;
            let y = parse_u32_field(fields[ia], *line_number, "covA")?;
            let freq = parse_u64_field(fields[ifreq], *line_number, "freq")?;
            if freq == 0 {
                continue;
            }
            let minor = x.min(y);
            let major = x.max(y);
            rows.push(SmuRow::new(minor, major, freq).map_err(|e| anyhow!(e.to_string()))?);
        } else if fields.len() == 2 && col_idx.is_none() {
            // Official two-column raw coverage pair file (`cov1 cov2`, one pair per row).
            let x = parse_u32_field(fields[0], *line_number, "cov1")?;
            let y = parse_u32_field(fields[1], *line_number, "cov2")?;
            let minor = x.min(y);
            let major = x.max(y);
            rows.push(SmuRow::new(minor, major, 1).map_err(|e| anyhow!(e.to_string()))?);
        } else {
            bail!(
                "line {line_number}: expected three columns (covB covA freq) or two columns (cov1 cov2), got {}",
                fields.len()
            );
        }
    }
    SmuTable::from_rows(rows).map_err(|e| anyhow!(e.to_string()))
}

fn parse_smu_table(content: &str, format: SmuInputFormat) -> Result<SmuTable> {
    match format {
        SmuInputFormat::Smu3 => SmuTable::parse_str(content).map_err(|e| anyhow!(e.to_string())),
        SmuInputFormat::Official => {
            let lines: Vec<(usize, String)> = content
                .lines()
                .enumerate()
                .map(|(i, l)| (i + 1, l.trim().to_string()))
                .filter(|(_, l)| !l.is_empty() && !l.starts_with('#'))
                .collect();
            parse_official_lines(&lines)
        }
        SmuInputFormat::Auto => {
            let has_header = content
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty() && !l.starts_with('#'))
                .map(is_header_line)
                .unwrap_or(false);
            if has_header {
                let lines: Vec<(usize, String)> = content
                    .lines()
                    .enumerate()
                    .map(|(i, l)| (i + 1, l.trim().to_string()))
                    .filter(|(_, l)| !l.is_empty() && !l.starts_with('#'))
                    .collect();
                parse_official_lines(&lines)
            } else {
                // Default headerless numeric input keeps strict three-column `smu3` contract.
                SmuTable::parse_str(content).map_err(|e| anyhow!(e.to_string()))
            }
        }
    }
}

fn auto_lower_count(counts: impl Iterator<Item = u64>) -> Result<u64> {
    let mut bins = BTreeMap::<u64, u64>::new();
    for count in counts {
        *bins.entry(count).or_insert(0) += 1;
    }
    let ys = dense_histogram(&bins)?;
    Ok(estimate_lower_cutoff_L(&ys)?)
}

fn validate(args: &SmudgeplotArgs) -> Result<()> {
    let input = match (&args.database, &args.smu) {
        (Some(database), None) => database,
        (None, Some(smu)) => smu,
        _ => bail!("exactly one of --database or --smu is required"),
    };
    if !input.is_file() {
        bail!("input is not a readable file: {}", input.display());
    }
    report::validate_output_directory(&args.output_dir, args.overwrite)?;
    if args.auto_lower_count && args.database.is_none() {
        bail!("--auto-lower-count requires --database");
    }
    if args.smu.is_some()
        && (args.lower_count.is_some()
            || args.auto_lower_count
            || args.canonical_pairs
            || args.legacy_exclude_minor_500)
    {
        bail!(
            "--lower-count, --auto-lower-count, --canonical-pairs, and --legacy-exclude-minor-500 require --database"
        );
    }
    if args.database.is_some() {
        if args.lower_count.is_none() && !args.auto_lower_count {
            bail!("pass --lower-count/-L or --auto-lower-count with --database");
        }
        if args.lower_count == Some(0) {
            bail!("--lower-count must be positive");
        }
    }
    if !(2..=u64::from(u32::MAX)).contains(&args.max_pair_coverage) {
        bail!("--max-pair-coverage must be in 2..=4294967295");
    }
    if let Some(lambda) = args.lambda {
        validate_positive("--lambda", lambda)?;
    }
    validate_positive("--min-coverage", args.min_coverage)?;
    validate_positive("--max-coverage", args.max_coverage)?;
    if args.min_coverage > args.max_coverage {
        bail!("--min-coverage cannot exceed --max-coverage");
    }
    if args.noise_filter == 0 {
        bail!("--noise-filter must be positive");
    }
    Ok(())
}

fn validate_positive(name: &str, value: f64) -> Result<()> {
    if value.is_finite() && value > 0.0 {
        Ok(())
    } else {
        bail!("{name} must be finite and positive")
    }
}
