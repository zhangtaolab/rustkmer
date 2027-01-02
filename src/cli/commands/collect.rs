//! `collect` subcommand: k-mer collection (openness) curve across databases.
//!
//! Shares the `pan_collect` core with `pan-matrix --collect`; for identical
//! normalized contracts (input order, k, min_count, canonical, seed) the curve
//! TSV is byte-identical.

use std::path::Path;

use clap::Args;

use crate::cli::shared::{
    load_sample_keys, precheck_output_path, resolve_inputs, resolve_labels, usage_err, write_output,
};
use crate::database::memory::peak_rss_bytes_estimate;
use crate::database::pairs_io::read_db_summary_info_with_format;
use crate::database::DbFormatArg;
use crate::error::ProcessingError;
use crate::pan_collect::{collect_curve, collect_to_json, write_collect_tsv, CollectConfig};

/// Documented preflight memory budget for the union histogram (4 GiB).
const UNION_MEMORY_BUDGET: u64 = 4 * 1024 * 1024 * 1024;

/// Projected union-histogram bytes: ~32 bytes per distinct key (HashSet<u128>).
fn preflight_union_bytes(total_distinct: u64) -> u64 {
    total_distinct.saturating_mul(32)
}

#[derive(Args, Debug, Clone)]
pub struct CollectArgs {
    /// K-mer database files (`.rkdb` v2/v3/compressed, `.jf`, `.kmc` auto-detected); needs >= 1 input (or --file-list)
    #[arg(short = 'i', long = "input", num_args = 1.., value_name = "DB", conflicts_with = "file_list")]
    pub input: Vec<String>,

    /// File listing database paths (one per line; '#' comments and blank lines ignored)
    #[arg(long = "file-list", value_name = "FILE")]
    pub file_list: Vec<String>,

    /// Output curve file (default: stdout). Existing file returns exit code 3 unless --overwrite
    #[arg(short, long, value_name = "FILE")]
    pub output: Option<String>,

    /// Allow replacing an existing output file
    #[arg(long = "overwrite")]
    pub overwrite: bool,

    /// Emit JSON instead of TSV
    #[arg(long = "json")]
    pub json: bool,

    /// TSV only: omit the header row
    #[arg(long = "no-header")]
    pub no_header: bool,

    /// Seed for the permutation envelope (enables --permutations)
    #[arg(long = "seed", value_name = "S")]
    pub seed: Option<u64>,

    /// Number of permutations for the envelope (1..=1000, default 100; used with --seed)
    #[arg(long = "permutations", default_value = "100", value_name = "P")]
    pub permutations: u64,

    /// Only consider k-mers with count >= N in each database
    #[arg(long = "min-count", default_value = "1", value_name = "N")]
    pub min_count: u64,

    /// Normalize keys to canonical form (min(k, revcomp(k))) when reading databases
    #[arg(short = 'C', long)]
    pub canonical: bool,

    /// Comma-separated sample labels in input order (default: database file stem); must match input count and be unique
    #[arg(long = "labels", value_name = "L1,L2,...")]
    pub labels: Option<String>,

    /// Emit progress/telemetry lines to stderr (samples processed, union size, estimated peak RSS)
    #[arg(long = "progress")]
    pub progress: bool,

    /// Database container format for input databases (auto sniffs .rkdb, .jf, .kmc by magic/header)
    #[arg(long = "db-format", value_enum, default_value = "auto")]
    pub db_format: DbFormatArg,
}

pub fn execute_collect(args: &CollectArgs) -> anyhow::Result<()> {
    if args.min_count == 0 {
        return Err(usage_err("--min-count must be >= 1"));
    }
    if args.no_header && args.json {
        return Err(usage_err("--no-header is only valid with TSV output"));
    }
    if args.permutations < 1 || args.permutations > 1000 {
        return Err(usage_err("--permutations must be in 1..=1000"));
    }

    let inputs = resolve_inputs("collect", 1, &args.input, &args.file_list)?;
    let labels = resolve_labels(&args.labels, &inputs)?;

    if let Some(out) = &args.output {
        precheck_output_path(out, args.overwrite)?;
    }

    // Preflight: check k consistency and estimate union memory from header distinct
    // counts (before streaming keys). k>64 is left to the loader's inherited rc=4.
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
        let estimate = preflight_union_bytes(total_distinct);
        if estimate > UNION_MEMORY_BUDGET {
            return Err(usage_err(format!(
                "collect preflight: estimated union memory {estimate} bytes exceeds budget {UNION_MEMORY_BUDGET} bytes; reduce inputs or raise --min-count"
            )));
        }
    }

    let cfg = CollectConfig {
        seed: args.seed,
        permutations: args.permutations as usize,
    };
    // Stream samples on demand: only the union and one sample's keys are resident.
    let points = collect_curve(inputs.len(), &cfg, |i| {
        load_sample_keys(&inputs[i], args.db_format, args.min_count, args.canonical)
    })?;

    let bytes: Vec<u8> = if args.json {
        let mut s = serde_json::to_string_pretty(&collect_to_json(&points, &cfg))?;
        s.push('\n');
        s.into_bytes()
    } else {
        let mut buf: Vec<u8> = Vec::new();
        write_collect_tsv(&mut buf, &points, cfg.with_envelope(), args.no_header)?;
        buf
    };
    write_output(&args.output, args.overwrite, &bytes)?;

    if args.progress {
        eprintln!(
            "progress: processed {} samples, union {} distinct k-mers, estimated_peak_bytes {}",
            labels.len(),
            points.last().map(|p| p.union_kmers).unwrap_or(0),
            peak_rss_bytes_estimate()
        );
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preflight_estimate_scales_with_distinct_keys() {
        assert_eq!(preflight_union_bytes(0), 0);
        assert_eq!(preflight_union_bytes(1000), 32_000);
        assert!(preflight_union_bytes(u64::MAX) == u64::MAX); // saturating
        assert!(preflight_union_bytes(UNION_MEMORY_BUDGET / 32 + 1) > UNION_MEMORY_BUDGET);
    }
}
