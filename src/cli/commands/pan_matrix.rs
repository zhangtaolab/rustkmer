//! `pan-matrix` subcommand: pairwise shared k-mer / similarity matrix and
//! optional pure-Rust hierarchical clustering across multiple k-mer databases.

use std::collections::HashSet;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

use clap::Args;

use crate::algebra::exec::open_leaf_pair_stream;
use crate::database::DbFormatArg;
use crate::error::ProcessingError;
use crate::io::atomic::{AtomicFileWriter, OverwritePolicy};
use crate::kmer::encoding::reverse_complement_u128;
use crate::pan_matrix::{
    cluster_hierarchical, compute_matrix, matrix_to_json, write_matrix_tsv, LinkageMethod,
    MatrixMetric,
};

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

    /// Allow replacing an existing output file (and --tree-output file)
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

    /// Database container format for input databases (auto sniffs .rkdb, .jf, .kmc by magic/header)
    #[arg(long = "db-format", value_enum, default_value = "auto")]
    pub db_format: DbFormatArg,
}

fn usage_err(msg: impl Into<String>) -> anyhow::Error {
    ProcessingError::usage(msg).into()
}

fn default_label_for(path_str: &str) -> String {
    let p = Path::new(path_str);
    let file_name = p
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path_str.to_string());
    for suffix in [".kmc_pre", ".kmc_suf"] {
        if let Some(stem) = file_name.strip_suffix(suffix) {
            if !stem.is_empty() {
                return stem.to_string();
            }
        }
    }
    p.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or(file_name)
}

fn resolve_inputs(args: &PanMatrixArgs) -> Result<Vec<String>, anyhow::Error> {
    let mut inputs: Vec<String> = args.input.clone();
    for list_path in &args.file_list {
        let content = std::fs::read_to_string(list_path).map_err(|e| {
            ProcessingError::invalid_input(format!("cannot read --file-list {list_path}: {e}"))
        })?;
        let lp = Path::new(list_path);
        let list_dir = lp
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        for raw_line in content.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let p = Path::new(line);
            let resolved: PathBuf = if p.is_relative() {
                list_dir.join(p)
            } else {
                p.to_path_buf()
            };
            inputs.push(resolved.to_string_lossy().into_owned());
        }
    }
    if inputs.len() < 2 {
        return Err(usage_err("pan-matrix requires at least 2 input databases"));
    }
    Ok(inputs)
}

fn resolve_labels(args: &PanMatrixArgs, inputs: &[String]) -> Result<Vec<String>, anyhow::Error> {
    if let Some(raw) = &args.labels {
        let labels: Vec<String> = raw.split(',').map(|s| s.trim().to_string()).collect();
        if labels.len() != inputs.len() {
            return Err(usage_err(format!(
                "--labels count ({}) does not match number of input databases ({})",
                labels.len(),
                inputs.len()
            )));
        }
        if labels.iter().any(|l| l.is_empty()) {
            return Err(usage_err("--labels entries must all be non-empty"));
        }
        let mut seen = HashSet::with_capacity(labels.len());
        for l in &labels {
            if !seen.insert(l.as_str()) {
                return Err(usage_err(format!("duplicate --labels entry: {l}")));
            }
        }
        return Ok(labels);
    }

    let mut used: HashSet<String> = HashSet::with_capacity(inputs.len());
    let mut out = Vec::with_capacity(inputs.len());
    for p in inputs {
        let base = default_label_for(p);
        let mut candidate = base.clone();
        let mut idx = 2usize;
        while !used.insert(candidate.clone()) {
            candidate = format!("{base}_{idx}");
            idx += 1;
        }
        out.push(candidate);
    }
    Ok(out)
}

fn precheck_output_path(path_str: &str, overwrite: bool) -> Result<(), anyhow::Error> {
    let p = Path::new(path_str);
    if !overwrite && p.exists() {
        return Err(ProcessingError::output_exists(format!(
            "Output file already exists: {path_str}"
        ))
        .into());
    }
    let parent = p
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !parent.is_dir() {
        return Err(ProcessingError::invalid_input(format!(
            "Output directory does not exist: {}",
            parent.display()
        ))
        .into());
    }
    Ok(())
}

fn atomic_write_bytes(
    path_str: &str,
    overwrite: bool,
    bytes: &[u8],
) -> Result<(), ProcessingError> {
    let policy = if overwrite {
        OverwritePolicy::AllowOverwrite
    } else {
        OverwritePolicy::NoClobber
    };
    let mut writer = AtomicFileWriter::new(Path::new(path_str), policy)?;
    writer
        .write_all(bytes)
        .map_err(|e| ProcessingError::with_context("Failed to write output", e))?;
    writer.commit()
}

pub fn execute_pan_matrix(args: &PanMatrixArgs) -> anyhow::Result<()> {
    if args.min_count == 0 {
        return Err(usage_err("--min-count must be >= 1"));
    }
    if args.no_header && args.format == "json" {
        return Err(usage_err("--no-header is only valid with --format tsv"));
    }

    let metric = MatrixMetric::parse(&args.metric)
        .ok_or_else(|| usage_err(format!("unsupported --metric: {}", args.metric)))?;
    let linkage = LinkageMethod::parse(&args.linkage)
        .ok_or_else(|| usage_err(format!("unsupported --linkage: {}", args.linkage)))?;

    let inputs = resolve_inputs(args)?;
    let labels = resolve_labels(args, &inputs)?;

    if let (Some(out), Some(tree)) = (&args.output, &args.tree_output) {
        if Path::new(out) == Path::new(tree) {
            return Err(usage_err(
                "--output and --tree-output must be different files",
            ));
        }
    }
    if let Some(out) = &args.output {
        precheck_output_path(out, args.overwrite)?;
    }
    if let Some(tree) = &args.tree_output {
        precheck_output_path(tree, args.overwrite)?;
    }

    // Stream each input database once and collect compact sorted keys; free each stream immediately.
    let weighted = metric.is_weighted();
    let mut collections = Vec::with_capacity(inputs.len());
    let mut expected_k: Option<u16> = None;
    for p in &inputs {
        let (mut stream, k) = open_leaf_pair_stream(Path::new(p), args.db_format)?;
        match expected_k {
            None => expected_k = Some(k),
            Some(prev_k) if prev_k != k => {
                return Err(ProcessingError::invalid_input(format!(
                    "incompatible k-mer sizes across input databases: expected k={prev_k}, got k={k} for {p}"
                ))
                .into());
            }
            Some(_) => {}
        }

        let mut items: Vec<(u128, u64)> = Vec::new();
        while let Some((key, count)) = stream
            .next_pair()
            .map_err(|e| e.with_exit_code(4, "INPUT_INVALID"))?
        {
            if count >= args.min_count {
                items.push((key, count));
            }
        }
        drop(stream);

        collections.push(crate::pan_matrix::KeyCollection::from_pairs(
            items,
            k,
            args.min_count,
            args.canonical,
            weighted,
            |key| reverse_complement_u128(key, usize::from(k)),
        ));
    }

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

    if let Some(out) = &args.output {
        atomic_write_bytes(out, args.overwrite, &matrix_bytes)?;
    } else {
        let stdout = io::stdout();
        let mut writer = BufWriter::new(stdout.lock());
        writer.write_all(&matrix_bytes)?;
        writer.flush()?;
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
