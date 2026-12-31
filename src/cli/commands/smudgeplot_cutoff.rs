//! `smudgeplot-cutoff` subcommand: estimate L (lower) or legacy U count threshold
//! from a two-column k-mer frequency histogram.

use std::path::PathBuf;

use anyhow::{bail, Result};
use clap::Args;

#[derive(Args, Debug, Clone)]
pub struct SmudgeplotCutoffArgs {
    /// Two-column k-mer histogram file (coverage<TAB>frequency); '#' comments, blank lines and header rows tolerated
    #[arg(value_name = "HISTOGRAM")]
    pub histogram: PathBuf,

    /// Boundary to estimate: L (lower threshold, default and recommended) or U (legacy 99.8% upper quantile)
    #[arg(default_value = "L", value_name = "BOUNDARY", value_parser = ["L", "U", "l", "u"])]
    pub boundary: String,

    /// Output format: text (prints the integer threshold only to stdout) or json (threshold plus method and input SHA-256)
    #[arg(short = 'f', long = "format", default_value = "text", value_parser = ["text", "json"])]
    pub format: String,
}

pub fn execute_smudgeplot_cutoff(args: &SmudgeplotCutoffArgs) -> Result<()> {
    let _ = args;
    bail!("smudgeplot-cutoff implementation pending");
}
