//! `filter` CLI subcommand: single-input unary threshold/arithmetic convenience entry (SPEC §7.3).

use std::io::Write;
use std::path::PathBuf;

use clap::Args;

use crate::algebra::exec::{execute_to_path, ExecConfig, OutputConfig};
use crate::algebra::expr::parse_filter_expr;
use crate::io::atomic::OverwritePolicy;

/// Arguments for the `filter` subcommand.
#[derive(Args, Debug)]
pub struct FilterArgs {
    /// Unary filter/arithmetic expression, e.g. "greater-than(5)" or "decrease(2) | at-least(3)"
    #[arg(value_name = "EXPR")]
    pub expr: String,

    /// Input .rkdb database file
    #[arg(short = 'i', long, value_name = "INPUT.rkdb")]
    pub input: PathBuf,

    /// Output .rkdb database file
    #[arg(short = 'o', long)]
    pub output: PathBuf,

    /// Output RKDB binary format version: 2 or 3 (default: follows input format)
    #[arg(long = "format-version", value_parser = clap::value_parser!(u16).range(2..=3))]
    pub format_version: Option<u16>,

    /// Refuse to overwrite an existing output file (exit code 3 OUTPUT_EXISTS)
    #[arg(long = "no-clobber")]
    pub no_clobber: bool,

    /// Suppress non-error summary output
    #[arg(short = 'q', long)]
    pub quiet: bool,
}

/// Execute `rustkmer filter '<expr>' -i in.rkdb -o out.rkdb`.
pub fn execute_filter(args: &FilterArgs) -> anyhow::Result<()> {
    let expr = parse_filter_expr(&args.expr, &args.input)?;
    let out_cfg = OutputConfig {
        format_version: args.format_version,
        overwrite: if args.no_clobber {
            OverwritePolicy::NoClobber
        } else {
            OverwritePolicy::AllowOverwrite
        },
    };
    let (summary, _) = execute_to_path(
        &expr,
        &args.output,
        &ExecConfig::default(),
        &out_cfg,
        "filter",
    )?;
    if !args.quiet {
        let mut stdout = std::io::stdout().lock();
        writeln!(
            stdout,
            "Filter completed: {} unique k-mers -> {} (format v{})",
            summary.distinct_keys,
            args.output.display(),
            summary.format_version
        )?;
    }
    Ok(())
}
