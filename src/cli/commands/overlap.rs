//! `overlap` subcommand: bounded multi-set k-mer overlap cardinalities with
//! optional venn/upset views over the presence-pattern frequency table.

use std::collections::BTreeSet;
use std::path::Path;

use clap::Args;

use crate::algebra::exec::{open_leaf_pair_stream, PairStream};
use crate::cli::shared::{
    atomic_write_bytes, load_sample_keys, precheck_output_path, resolve_inputs, resolve_labels,
    usage_err, write_output,
};
use crate::database::memory::peak_rss_bytes_estimate;
use crate::database::pairs_io::read_db_summary_info_with_format;
use crate::database::DbFormatArg;
use crate::error::ProcessingError;
use crate::overlap::{
    build_pattern_table, combination_space, derive_combinations, union_total, CombinationCount,
    FilterPairStream, OverlapConfig, VecPairStream, COMBINATION_BUDGET, MAX_DEGREE_CAP,
    MAX_SAMPLES,
};
use crate::report::{upset::render_upset, venn::render_venn};

/// Documented preflight memory budget for the presence-pattern table (4 GiB).
const OVERLAP_MEMORY_BUDGET: u64 = 4 * 1024 * 1024 * 1024;

/// Projected pattern-table bytes: ~48 bytes per distinct key (`HashMap<[u64;4],u64>`).
fn preflight_pattern_bytes(total_distinct: u64) -> u64 {
    total_distinct.saturating_mul(48)
}

#[derive(Args, Debug, Clone)]
pub struct OverlapArgs {
    /// K-mer database files (`.rkdb` v2/v3/compressed, `.jf`, `.kmc` auto-detected); needs 2..=256 inputs (or --file-list)
    #[arg(short = 'i', long = "input", num_args = 1.., value_name = "DB", conflicts_with = "file_list")]
    pub input: Vec<String>,

    /// File listing database paths (one per line; '#' comments and blank lines ignored)
    #[arg(long = "file-list", value_name = "FILE")]
    pub file_list: Vec<String>,

    /// Output TSV file (default: stdout). Existing file returns exit code 3 unless --overwrite
    #[arg(short, long, value_name = "FILE")]
    pub output: Option<String>,

    /// Allow replacing an existing output file (and --view-out file)
    #[arg(long = "overwrite")]
    pub overwrite: bool,

    /// Emit JSON instead of TSV
    #[arg(long = "json")]
    pub json: bool,

    /// TSV only: omit the header row
    #[arg(long = "no-header")]
    pub no_header: bool,

    /// Explicit combinations: ';' separates combinations, ',' separates members (label names, indices, or index ranges like 0-2)
    #[arg(long = "combinations", value_name = "A,B;C,D")]
    pub combinations: Option<String>,

    /// Auto-mode maximum combination degree (1..=6, default 3)
    #[arg(long = "max-degree", default_value = "3", value_name = "D")]
    pub max_degree: usize,

    /// Auto-mode number of top combinations to emit (default 100)
    #[arg(long = "top-k", default_value = "100", value_name = "K")]
    pub top_k: usize,

    /// Optional view: venn (N<=3) or upset (N>=2)
    #[arg(long = "view", value_parser = ["venn", "upset"], value_name = "VIEW")]
    pub view: Option<String>,

    /// Write the view SVG to this file (requires --view)
    #[arg(long = "view-out", value_name = "FILE")]
    pub view_out: Option<String>,

    /// Only consider k-mers with count >= N in each database
    #[arg(long = "min-count", default_value = "1", value_name = "N")]
    pub min_count: u64,

    /// Normalize keys to canonical form (min(k, revcomp(k))) when reading databases
    #[arg(short = 'C', long)]
    pub canonical: bool,

    /// Comma-separated sample labels in input order (default: database file stem); must match input count and be unique
    #[arg(long = "labels", value_name = "L1,L2,...")]
    pub labels: Option<String>,

    /// Emit progress/telemetry lines to stderr (keys processed, pattern-table size, estimated peak RSS)
    #[arg(long = "progress")]
    pub progress: bool,

    /// Database container format for input databases (auto sniffs .rkdb, .jf, .kmc by magic/header)
    #[arg(long = "db-format", value_enum, default_value = "auto")]
    pub db_format: DbFormatArg,
}

/// Parse `--combinations` into sample-index sets using `labels` for name lookup.
fn parse_combinations(raw: &str, labels: &[String]) -> Result<Vec<BTreeSet<usize>>, anyhow::Error> {
    let mut result = Vec::new();
    for combo_str in raw.split(';') {
        let combo_str = combo_str.trim();
        if combo_str.is_empty() {
            continue;
        }
        let mut members = BTreeSet::new();
        for member in combo_str.split(',') {
            let member = member.trim();
            if member.is_empty() {
                return Err(usage_err("--combinations has an empty member"));
            }
            // Numeric range a-b (indices).
            if let Some((a, b)) = member.split_once('-') {
                if let (Ok(a), Ok(b)) = (a.trim().parse::<usize>(), b.trim().parse::<usize>()) {
                    if a > b || b >= labels.len() {
                        return Err(usage_err(format!(
                            "--combinations range {member} out of bounds (0..{})",
                            labels.len() - 1
                        )));
                    }
                    for i in a..=b {
                        members.insert(i);
                    }
                    continue;
                }
            }
            if let Ok(idx) = member.parse::<usize>() {
                if idx >= labels.len() {
                    return Err(usage_err(format!(
                        "--combinations index {idx} out of bounds (0..{})",
                        labels.len() - 1
                    )));
                }
                members.insert(idx);
            } else {
                let idx = labels
                    .iter()
                    .position(|l| l == member)
                    .ok_or_else(|| usage_err(format!("unknown --combinations label: {member}")))?;
                members.insert(idx);
            }
        }
        if members.is_empty() {
            return Err(usage_err("--combinations has an empty combination"));
        }
        result.push(members);
    }
    if result.is_empty() {
        return Err(usage_err("--combinations parsed no combinations"));
    }
    Ok(result)
}

/// Combination label string (member labels joined by ',').
fn combination_label(c: &CombinationCount, labels: &[String]) -> String {
    c.members
        .iter()
        .map(|&i| labels[i].as_str())
        .collect::<Vec<_>>()
        .join(",")
}

fn write_overlap_tsv(
    mut writer: impl std::io::Write,
    counts: &[CombinationCount],
    labels: &[String],
    no_header: bool,
) -> std::io::Result<()> {
    if !no_header {
        writeln!(writer, "combination\tdegree\tcount\tfraction")?;
    }
    for c in counts {
        writeln!(
            writer,
            "{}\t{}\t{}\t{:.6}",
            combination_label(c, labels),
            c.degree,
            c.count,
            c.fraction
        )?;
    }
    Ok(())
}

fn overlap_to_json(counts: &[CombinationCount], labels: &[String]) -> serde_json::Value {
    let rows: Vec<serde_json::Value> = counts
        .iter()
        .map(|c| {
            serde_json::json!({
                "combination": combination_label(c, labels),
                "degree": c.degree,
                "count": c.count,
                "fraction": c.fraction,
            })
        })
        .collect();
    serde_json::json!({ "combinations": rows })
}

pub fn execute_overlap(args: &OverlapArgs) -> anyhow::Result<()> {
    if args.min_count == 0 {
        return Err(usage_err("--min-count must be >= 1"));
    }
    if args.no_header && args.json {
        return Err(usage_err("--no-header is only valid with TSV output"));
    }
    if args.max_degree < 1 || args.max_degree > MAX_DEGREE_CAP {
        return Err(usage_err(format!(
            "--max-degree must be in 1..={MAX_DEGREE_CAP}"
        )));
    }
    if args.top_k < 1 {
        return Err(usage_err("--top-k must be >= 1"));
    }
    if args.view_out.is_some() && args.view.is_none() {
        return Err(usage_err("--view-out requires --view"));
    }

    let inputs = resolve_inputs("overlap", 2, &args.input, &args.file_list)?;
    let labels = resolve_labels(&args.labels, &inputs)?;
    let n = labels.len();
    if n > MAX_SAMPLES {
        return Err(usage_err(format!(
            "overlap supports at most {MAX_SAMPLES} samples, got {n}"
        )));
    }
    if args.view.as_deref() == Some("venn") && n > 3 {
        return Err(usage_err("--view venn requires at most 3 samples"));
    }

    if let (Some(out), Some(vo)) = (&args.output, &args.view_out) {
        if Path::new(out) == Path::new(vo) {
            return Err(usage_err("--output and --view-out must be different files"));
        }
    }
    if let Some(out) = &args.output {
        precheck_output_path(out, args.overwrite)?;
    }
    if let Some(vo) = &args.view_out {
        precheck_output_path(vo, args.overwrite)?;
    }

    // Preflight: check k consistency and estimate pattern-table memory from header
    // distinct counts (before streaming keys). k>64 is left to the loader's rc=4.
    let mut total_distinct = 0u64;
    let mut large_k = false;
    let mut expected_k: Option<u8> = None;
    for p in &inputs {
        let info = read_db_summary_info_with_format(Path::new(p), args.db_format)
            .map_err(|e| e.with_exit_code(4, "INPUT_INVALID"))?;
        if info.kmer_size > 64 {
            large_k = true;
        }
        match expected_k {
            None => expected_k = Some(info.kmer_size),
            Some(prev) if prev != info.kmer_size => {
                return Err(ProcessingError::invalid_input(format!(
                    "incompatible k-mer sizes across input databases: expected k={prev}, got k={} for {p}",
                    info.kmer_size
                ))
                .into());
            }
            Some(_) => {}
        }
        total_distinct = total_distinct.saturating_add(info.total_distinct);
    }
    if !large_k {
        let estimate = preflight_pattern_bytes(total_distinct);
        if estimate > OVERLAP_MEMORY_BUDGET {
            return Err(usage_err(format!(
                "overlap preflight: estimated pattern-table memory {estimate} bytes exceeds budget {OVERLAP_MEMORY_BUDGET} bytes; reduce inputs or raise --min-count"
            )));
        }
    }

    let combinations = match &args.combinations {
        Some(raw) => Some(parse_combinations(raw, &labels)?),
        None => None,
    };

    // Per-sample sorted key streams: stream non-canonical inputs (bounded memory);
    // materialize canonical inputs, whose canonicalization re-orders keys and so
    // requires a per-sample sort before the in-memory k-way merge (design Decision 6).
    let mut streams: Vec<Box<dyn PairStream>> = Vec::with_capacity(n);
    for p in &inputs {
        if args.canonical {
            let keys = load_sample_keys(p, args.db_format, args.min_count, true)?;
            streams.push(Box::new(VecPairStream::new(keys)));
        } else {
            let (stream, _k) = open_leaf_pair_stream(Path::new(p), args.db_format)?;
            streams.push(Box::new(FilterPairStream::new(stream, args.min_count)));
        }
    }
    let table = build_pattern_table(&mut streams)?;

    let cfg = OverlapConfig {
        max_degree: args.max_degree,
        top_k: args.top_k,
        combinations,
    };
    let counts = derive_combinations(&table, n, &cfg, &labels)?;

    let bytes: Vec<u8> = if args.json {
        let mut s = serde_json::to_string_pretty(&overlap_to_json(&counts, &labels))?;
        s.push('\n');
        s.into_bytes()
    } else {
        let mut buf: Vec<u8> = Vec::new();
        write_overlap_tsv(&mut buf, &counts, &labels, args.no_header)?;
        buf
    };
    write_output(&args.output, args.overwrite, &bytes)?;

    if let (Some(view), Some(vo)) = (&args.view, &args.view_out) {
        let svg = match view.as_str() {
            "venn" => render_venn(&labels, &table)
                .map_err(|e| ProcessingError::with_context("Failed to render venn view", e))?,
            "upset" => {
                let space = combination_space(n, args.max_degree);
                let partial = cfg.combinations.is_some() || space > COMBINATION_BUDGET;
                render_upset(&labels, &counts, partial)
                    .map_err(|e| ProcessingError::with_context("Failed to render upset view", e))?
            }
            _ => return Err(usage_err(format!("unsupported --view: {view}"))),
        };
        atomic_write_bytes(vo, args.overwrite, svg.as_bytes())?;
    }

    if args.progress {
        eprintln!(
            "progress: processed {} keys, {} presence patterns, estimated_peak_bytes {}",
            union_total(&table),
            table.len(),
            peak_rss_bytes_estimate()
        );
    }

    Ok(())
}
