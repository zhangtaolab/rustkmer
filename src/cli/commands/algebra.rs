//! `algebra` CLI subcommand and `merge --op` execution entry (SPEC §7.3).

use std::io::Write;
use std::path::{Path, PathBuf};

use clap::Args;

use crate::algebra::exec::{
    compute_similarity, execute_to_path, execute_to_path_with_labels, ExecConfig, OutputConfig,
};
use crate::algebra::expr::{parse_expr, Expr, NaryOp, UnaryOp};
use crate::algebra::kernel::SimilarityRatio;
use crate::cli::commands::merge::MergeArgs;
use crate::error::{ProcessingError, ProcessingResult};
use crate::io::atomic::{AtomicFileWriter, OverwritePolicy};

fn usage(msg: impl Into<String>) -> ProcessingError {
    ProcessingError::usage(msg)
}

fn parse_strict_u64(s: &str, flag: &str) -> ProcessingResult<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(usage(format!(
            "{} must be a non-negative decimal u64 integer, got '{}'",
            flag, s
        )));
    }
    s.parse::<u64>()
        .map_err(|_| usage(format!("{} exceeds u64::MAX: '{}'", flag, s)))
}

/// Arguments for the `algebra` subcommand.
#[derive(Args, Debug)]
pub struct AlgebraArgs {
    /// Functional algebra expression, e.g. "subtract(sum(a.rkdb,b.rkdb), bg.rkdb) | greater-than(5)"
    #[arg(value_name = "EXPR")]
    pub expr: String,

    /// Output .rkdb file (required except for similarity(...) root, which writes statistics)
    #[arg(short = 'o', long)]
    pub output: Option<PathBuf>,

    /// Output RKDB binary format version: 2 or 3 (default: 3 if any input DB is v3, else 2)
    #[arg(long = "format-version", value_parser = clap::value_parser!(u16).range(2..=3))]
    pub format_version: Option<u16>,

    /// K-mer size for inline count(path) leaves (inferred from database leaves when omitted)
    #[arg(short = 'k', long = "k")]
    pub k: Option<usize>,

    /// Use canonical k-mers for inline count(path) leaves (default: inherit from db leaves)
    #[arg(short = 'C', long = "canonical", conflicts_with = "no_canonical")]
    pub canonical: bool,

    /// Use non-canonical (forward-only) k-mers for inline count(path) leaves
    #[arg(long = "no-canonical", conflicts_with = "canonical")]
    pub no_canonical: bool,

    /// Number of threads for inline count(...) leaves (0 = all available cores)
    #[arg(short = 't', long = "threads", default_value = "0")]
    pub num_threads: usize,

    /// Optional JSON statistics report output path for similarity(...) expressions
    #[arg(long = "json", value_name = "PATH")]
    pub json: Option<PathBuf>,

    /// Refuse to overwrite an existing output file (exit code 3 OUTPUT_EXISTS)
    #[arg(long = "no-clobber")]
    pub no_clobber: bool,

    /// Output label bitset popcount as the .rkdb count column (SPEC §11.4)
    #[arg(long = "labels")]
    pub labels: bool,

    /// Write per-key label bitset TSV details to this path (does not modify .rkdb format)
    #[arg(long = "labels-out", value_name = "PATH.tsv")]
    pub labels_out: Option<PathBuf>,

    /// Suppress non-error summary output
    #[arg(short = 'q', long)]
    pub quiet: bool,
}

fn overwrite_policy(no_clobber: bool) -> OverwritePolicy {
    if no_clobber {
        OverwritePolicy::NoClobber
    } else {
        OverwritePolicy::AllowOverwrite
    }
}

fn similarity_text(metric_name: &str, ratio: &SimilarityRatio) -> String {
    format!(
        "{}: {}/{} ({:.12})\n",
        metric_name,
        ratio.num,
        ratio.den,
        ratio.as_f64()
    )
}

fn similarity_json(metric_name: &str, ratio: &SimilarityRatio) -> ProcessingResult<Vec<u8>> {
    let v = serde_json::json!({
        "spec_id": "rustkmer-algebra-semantics-v1",
        "metric": metric_name,
        "num": ratio.num.to_string(),
        "den": ratio.den.to_string(),
        "value": ratio.as_f64(),
    });
    serde_json::to_vec_pretty(&v)
        .map_err(|e| ProcessingError::new(format!("JSON encode failed: {e}")))
}

fn write_text_atomic(dest: &Path, bytes: &[u8], policy: OverwritePolicy) -> ProcessingResult<()> {
    let mut atomic = AtomicFileWriter::new(dest, policy)?;
    atomic.write_all(bytes)?;
    atomic.commit()?;
    Ok(())
}

/// Execute `rustkmer algebra '<expr>' ...`.
pub fn execute_algebra(args: &AlgebraArgs) -> anyhow::Result<()> {
    let expr = parse_expr(&args.expr)?;

    let k_u16 = match args.k {
        Some(k) if (1..=64).contains(&k) => Some(k as u16),
        Some(k) => return Err(usage(format!("-k must be in 1..=64, got {}", k)).into()),
        None => None,
    };
    let canonical_opt = if args.canonical {
        Some(true)
    } else if args.no_canonical {
        Some(false)
    } else {
        None
    };
    let cfg = ExecConfig {
        k: k_u16,
        canonical: canonical_opt,
        threads: args.num_threads,
    };
    let policy = overwrite_policy(args.no_clobber);

    if let Expr::Similarity {
        metric,
        args: sargs,
    } = &expr
    {
        if args.labels || args.labels_out.is_some() {
            return Err(usage(
                "--labels and --labels-out are not supported for similarity(...) expressions",
            )
            .into());
        }
        if let Some(out) = &args.output {
            if out.extension().is_some_and(|ext| ext == "rkdb") {
                return Err(usage(
                    "similarity(...) statistics output must not use a .rkdb file extension",
                )
                .into());
            }
        }
        let ratio = compute_similarity(&sargs[0], &sargs[1], *metric, &cfg)?;
        let text = similarity_text(metric.as_str(), &ratio);
        if let Some(out) = &args.output {
            write_text_atomic(out, text.as_bytes(), policy)?;
        } else if !args.quiet {
            let mut stdout = std::io::stdout().lock();
            stdout.write_all(text.as_bytes())?;
        }
        if let Some(jp) = &args.json {
            write_text_atomic(jp, &similarity_json(metric.as_str(), &ratio)?, policy)?;
        }
        return Ok(());
    }

    let out = args
        .output
        .as_ref()
        .ok_or_else(|| usage("-o/--output is required for non-similarity expressions"))?;
    if args.json.is_some() {
        return Err(
            usage("--json is only valid when the expression root is similarity(...)").into(),
        );
    }
    let out_cfg = OutputConfig {
        format_version: args.format_version,
        overwrite: policy,
    };
    let (summary, _) = execute_to_path_with_labels(
        &expr,
        out,
        &cfg,
        &out_cfg,
        "algebra",
        args.labels,
        args.labels_out.as_deref(),
    )?;
    if !args.quiet {
        let mut stdout = std::io::stdout().lock();
        writeln!(
            stdout,
            "Algebra completed: {} unique k-mers -> {} (format v{}, k={}, canonical={})",
            summary.distinct_keys,
            out.display(),
            summary.format_version,
            summary.k,
            summary.canonical
        )?;
    }
    Ok(())
}

/// Build and statically validate the expression for `merge --op <op>` (23 SPEC operators only).
pub(crate) fn build_merge_op_expr(args: &MergeArgs, op_name: &str) -> ProcessingResult<Expr> {
    let expr = if let Some(op) = NaryOp::from_name(op_name) {
        if args.param.is_some() {
            return Err(usage(format!(
                "N-ary operator '{}' does not accept --param",
                op.as_str()
            )));
        }
        if args.clamp_min && !op.allows_clamp_min() {
            return Err(usage(format!(
                "--clamp-min is only supported with --op subtract or --op decrease (got '{}')",
                op.as_str()
            )));
        }
        if args.input.is_empty() || args.input.len() > 256 {
            return Err(usage(format!(
                "--op '{}' requires 1..=256 input databases, got {}",
                op.as_str(),
                args.input.len()
            )));
        }
        Expr::Nary {
            op,
            args: args.input.iter().map(|p| Expr::Db(p.clone())).collect(),
            clamp_min: args.clamp_min,
        }
    } else if let Some(op) = UnaryOp::from_name(op_name) {
        let param_str = args.param.as_deref().ok_or_else(|| {
            usage(format!(
                "unary operator '{}' requires --param <u64>",
                op.as_str()
            ))
        })?;
        let param = parse_strict_u64(param_str, "--param")?;
        if args.clamp_min && !op.allows_clamp_min() {
            return Err(usage(format!(
                "--clamp-min is only supported with --op subtract or --op decrease (got '{}')",
                op.as_str()
            )));
        }
        if args.input.len() != 1 {
            return Err(usage(format!(
                "unary operator '{}' expects exactly 1 input database via -i, got {}",
                op.as_str(),
                args.input.len()
            )));
        }
        Expr::Unary {
            op,
            param,
            args: vec![Expr::Db(args.input[0].clone())],
            clamp_min: args.clamp_min,
        }
    } else {
        return Err(usage(format!(
            "unsupported --op '{}': expected one of the 23 SPEC algebra operators (or alias union-sum; popcount and label-* run via algebra)",
            op_name
        )));
    };

    expr.validate_static()?;
    Ok(expr)
}

/// Execute `rustkmer merge --op <op> -i ... -o ... [--param X] [--clamp-min]`.
pub fn execute_merge_with_op(args: &MergeArgs, op_name: &str) -> anyhow::Result<()> {
    let expr = build_merge_op_expr(args, op_name)?;
    let cfg = ExecConfig {
        k: None,
        canonical: None,
        threads: args.num_threads,
    };
    let out_cfg = OutputConfig {
        format_version: args.format_version,
        overwrite: overwrite_policy(args.no_clobber),
    };
    let (summary, _) = execute_to_path(&expr, &args.output, &cfg, &out_cfg, "merge --op")?;
    if !args.quiet {
        let mut stdout = std::io::stdout().lock();
        writeln!(
            stdout,
            "Merge --op {} completed: {} unique k-mers -> {} (format v{})",
            op_name,
            summary.distinct_keys,
            args.output.display(),
            summary.format_version
        )?;
    }
    Ok(())
}

/// Execute `merge` when `--labels` or `--labels-out` is given (SPEC §11.4–§11.6).
pub(crate) fn execute_merge_with_labels(args: &MergeArgs) -> anyhow::Result<()> {
    let (expr, format_version, producer) = match args.op.as_deref() {
        Some(op_name) => {
            let expr = build_merge_op_expr(args, op_name)?;
            (expr, args.format_version, "merge --labels --op")
        }
        None => {
            if args.param.is_some() || args.clamp_min {
                return Err(
                    usage("--param and --clamp-min on merge require --op <operator>").into(),
                );
            }
            if args.input.len() < 2 {
                return Err(anyhow::anyhow!(
                    "At least 2 input databases are required for merging"
                ));
            }
            let expr = Expr::nary(
                NaryOp::Sum,
                args.input.iter().map(|p| Expr::Db(p.clone())).collect(),
            );
            (
                expr,
                Some(args.format_version.unwrap_or(2)),
                "merge --labels",
            )
        }
    };

    let cfg = ExecConfig {
        k: None,
        canonical: None,
        threads: args.num_threads,
    };
    let out_cfg = OutputConfig {
        format_version,
        overwrite: overwrite_policy(args.no_clobber),
    };
    let (summary, _) = execute_to_path_with_labels(
        &expr,
        &args.output,
        &cfg,
        &out_cfg,
        producer,
        args.labels,
        args.labels_out.as_deref(),
    )?;
    if !args.quiet {
        let mut stdout = std::io::stdout().lock();
        writeln!(
            stdout,
            "Merge --labels completed: {} unique k-mers -> {} (format v{})",
            summary.distinct_keys,
            args.output.display(),
            summary.format_version
        )?;
    }
    Ok(())
}
