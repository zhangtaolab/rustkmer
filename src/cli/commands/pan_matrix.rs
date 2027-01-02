//! `pan-matrix` subcommand: pairwise shared k-mer / similarity matrix and
//! optional pure-Rust hierarchical clustering across multiple k-mer databases,
//! with an optional SVG heatmap (`--heatmap`) and collection curve (`--collect`).

use std::path::Path;

use clap::Args;

use crate::cli::shared::{
    atomic_write_bytes, ensure_uniform_k, load_key_collections, load_sample_keys,
    precheck_output_path, resolve_inputs, resolve_labels, usage_err, write_output,
};
use crate::database::DbFormatArg;
use crate::error::ProcessingError;
use crate::pan_collect::{collect_curve, collect_to_json, write_collect_tsv, CollectConfig};
use crate::pan_matrix::{
    cluster_hierarchical, compute_matrix, matrix_to_json, write_matrix_tsv, LinkageMethod,
    MatrixMetric,
};
use crate::report::heatmap::render_heatmap;

/// Sample count above which the heatmap emits a density warning (N×N rect grid).
const HEATMAP_LARGE_N_WARNING: usize = 100;

#[derive(Args, Debug, Clone)]
pub struct PanMatrixArgs {
    /// K-mer database files (`.rkdb` v2/v3/compressed, `.jf`, `.kmc` auto-detected); needs >= 2 inputs (or --file-list)
    #[arg(short = 'i', long = "input", num_args = 1.., value_name = "DB", conflicts_with = "file_list")]
    pub input: Vec<String>,

    /// File listing database paths (one per line; '#' comments and blank lines ignored)
    #[arg(long = "file-list", value_name = "FILE")]
    pub file_list: Vec<String>,

    /// Output matrix file (default: stdout). Existing file returns exit code 3 unless --overwrite
    #[arg(short, long, value_name = "FILE")]
    pub output: Option<String>,

    /// Allow replacing an existing output file (and --tree-output/--heatmap file)
    #[arg(long = "overwrite")]
    pub overwrite: bool,

    /// Entry metric: shared (shared distinct k-mer count), jaccard, weighted-jaccard, or containment (|A∩B|/|A_row|)
    #[arg(long = "metric", default_value = "shared", value_parser = ["shared", "jaccard", "weighted-jaccard", "containment"])]
    pub metric: String,

    /// Only consider k-mers with count >= N in each database
    #[arg(long = "min-count", default_value = "1", value_name = "N")]
    pub min_count: u64,

    /// Normalize keys to canonical form (min(k, revcomp(k))) when reading databases
    #[arg(short = 'C', long)]
    pub canonical: bool,

    /// Comma-separated sample labels in input order (default: database file stem); must match input count and be unique
    #[arg(long = "labels", value_name = "L1,L2,...")]
    pub labels: Option<String>,

    /// Output format: tsv (labeled matrix unless --no-header) or json
    #[arg(short = 'f', long = "format", default_value = "tsv", value_parser = ["tsv", "json"])]
    pub format: String,

    /// TSV only: omit header row and row label column (bare N×N numeric matrix)
    #[arg(long = "no-header")]
    pub no_header: bool,

    /// Run hierarchical clustering on distance (1 - jaccard for metric=shared, else 1 - metric)
    #[arg(long = "cluster")]
    pub cluster: bool,

    /// Hierarchical clustering linkage method (used when --cluster or --tree-output is active)
    #[arg(long = "linkage", default_value = "average", value_parser = ["average", "complete", "single"])]
    pub linkage: String,

    /// Write Newick dendrogram to this file (enables clustering even without --cluster)
    #[arg(long = "tree-output", value_name = "FILE")]
    pub tree_output: Option<String>,

    /// Render an SVG heatmap of the matrix. Optional path; defaults to <matrix-stem>.heatmap.svg when -o is a file
    #[arg(long = "heatmap", num_args = 0..=1, default_missing_value = "", value_name = "FILE")]
    pub heatmap: Option<String>,

    /// Emit the k-mer collection (openness) curve instead of the matrix (skips matrix/clustering)
    #[arg(long = "collect")]
    pub collect: bool,

    /// With --collect: seed for the permutation envelope (enables --permutations)
    #[arg(long = "seed", value_name = "S")]
    pub seed: Option<u64>,

    /// With --collect: number of permutations for the envelope (1..=1000, default 100)
    #[arg(long = "permutations", default_value = "100", value_name = "P")]
    pub permutations: u64,

    /// Database container format for input databases (auto sniffs .rkdb, .jf, .kmc by magic/header)
    #[arg(long = "db-format", value_enum, default_value = "auto")]
    pub db_format: DbFormatArg,
}

pub fn execute_pan_matrix(args: &PanMatrixArgs) -> anyhow::Result<()> {
    if args.min_count == 0 {
        return Err(usage_err("--min-count must be >= 1"));
    }
    if args.no_header && args.format == "json" {
        return Err(usage_err("--no-header is only valid with --format tsv"));
    }
    if args.collect {
        if args.heatmap.is_some() {
            return Err(usage_err("--collect cannot be combined with --heatmap"));
        }
        if args.cluster || args.tree_output.is_some() {
            return Err(usage_err(
                "--collect cannot be combined with --cluster/--tree-output",
            ));
        }
        if args.permutations < 1 || args.permutations > 1000 {
            return Err(usage_err("--permutations must be in 1..=1000"));
        }
    } else if args.seed.is_some() {
        return Err(usage_err("--seed requires --collect"));
    }

    let metric = MatrixMetric::parse(&args.metric)
        .ok_or_else(|| usage_err(format!("unsupported --metric: {}", args.metric)))?;
    let linkage = LinkageMethod::parse(&args.linkage)
        .ok_or_else(|| usage_err(format!("unsupported --linkage: {}", args.linkage)))?;

    let inputs = resolve_inputs("pan-matrix", 2, &args.input, &args.file_list)?;
    let labels = resolve_labels(&args.labels, &inputs)?;

    // Resolve the heatmap destination (if any) before loading inputs.
    let heatmap_path: Option<String> = match &args.heatmap {
        None => None,
        Some(p) if p.is_empty() => match &args.output {
            Some(out) => Some(
                Path::new(out)
                    .with_extension("heatmap.svg")
                    .to_string_lossy()
                    .into_owned(),
            ),
            None => {
                return Err(usage_err(
                    "--heatmap without a path requires -o FILE (the matrix would go to stdout)",
                ))
            }
        },
        Some(p) => Some(p.clone()),
    };

    if let (Some(out), Some(tree)) = (&args.output, &args.tree_output) {
        if Path::new(out) == Path::new(tree) {
            return Err(usage_err(
                "--output and --tree-output must be different files",
            ));
        }
    }
    if let (Some(out), Some(hm)) = (&args.output, &heatmap_path) {
        if Path::new(out) == Path::new(hm) {
            return Err(usage_err("--output and --heatmap must be different files"));
        }
    }
    if let Some(out) = &args.output {
        precheck_output_path(out, args.overwrite)?;
    }
    if let Some(tree) = &args.tree_output {
        precheck_output_path(tree, args.overwrite)?;
    }
    if let Some(hm) = &heatmap_path {
        precheck_output_path(hm, args.overwrite)?;
    }

    // Collection curve path: skip matrix/clustering entirely.
    if args.collect {
        ensure_uniform_k(&inputs, args.db_format)?;
        let cfg = CollectConfig {
            seed: args.seed,
            permutations: args.permutations as usize,
        };
        let points = collect_curve(inputs.len(), &cfg, |i| {
            load_sample_keys(&inputs[i], args.db_format, args.min_count, args.canonical)
        })?;
        let bytes: Vec<u8> = if args.format == "json" {
            let mut s = serde_json::to_string_pretty(&collect_to_json(&points, &cfg))?;
            s.push('\n');
            s.into_bytes()
        } else {
            let mut buf: Vec<u8> = Vec::new();
            write_collect_tsv(&mut buf, &points, cfg.with_envelope(), args.no_header)?;
            buf
        };
        write_output(&args.output, args.overwrite, &bytes)?;
        eprintln!(
            "info: collected {} samples ({} distinct k-mers in union{})",
            labels.len(),
            points.last().map(|p| p.union_kmers).unwrap_or(0),
            if cfg.with_envelope() {
                format!(", {} permutations", cfg.permutations)
            } else {
                String::new()
            }
        );
        return Ok(());
    }

    // Matrix path: stream each input once into compact sorted keys.
    let weighted = metric.is_weighted();
    let collections = load_key_collections(
        &inputs,
        args.db_format,
        args.min_count,
        args.canonical,
        weighted,
    )?;

    let computed = compute_matrix(&collections, metric);
    let do_cluster = args.cluster || args.tree_output.is_some();
    let clustering = if do_cluster {
        Some(cluster_hierarchical(
            &labels,
            &computed.distances,
            linkage,
            computed.distance_label,
        ))
    } else {
        None
    };

    let matrix_bytes: Vec<u8> = if args.format == "json" {
        let val = matrix_to_json(
            metric,
            args.min_count,
            args.canonical,
            &labels,
            &computed.values,
            clustering.as_ref(),
        );
        let mut s = serde_json::to_string_pretty(&val)?;
        s.push('\n');
        s.into_bytes()
    } else {
        let mut buf: Vec<u8> = Vec::new();
        write_matrix_tsv(&mut buf, &labels, &computed.values, args.no_header)?;
        buf
    };

    write_output(&args.output, args.overwrite, &matrix_bytes)?;

    if let Some(hm) = &heatmap_path {
        if labels.len() > HEATMAP_LARGE_N_WARNING {
            eprintln!(
                "warning: heatmap has {} samples (>100); the {}×{} cell grid may be dense",
                labels.len(),
                labels.len(),
                labels.len()
            );
        }
        let svg = render_heatmap(&labels, &computed.values, metric)
            .map_err(|e| ProcessingError::with_context("Failed to render heatmap", e))?;
        atomic_write_bytes(hm, args.overwrite, svg.as_bytes())?;
    }

    if let (Some(tree_path), Some(c)) = (&args.tree_output, &clustering) {
        let newick_text = format!("{}\n", c.newick);
        atomic_write_bytes(tree_path, args.overwrite, newick_text.as_bytes())?;
    }

    if args.format == "tsv" {
        if let Some(c) = &clustering {
            if let Some(tree_path) = &args.tree_output {
                eprintln!(
                    "info: clustered {} samples with linkage={}, tree written to {}",
                    labels.len(),
                    c.linkage.as_str(),
                    tree_path
                );
            } else {
                eprintln!(
                    "info: clustered {} samples with linkage={}",
                    labels.len(),
                    c.linkage.as_str()
                );
            }
        }
    }

    Ok(())
}
