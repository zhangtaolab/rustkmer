//! `smudgeplot-cutoff` subcommand: estimate L (lower) or legacy U count threshold
//! from a two-column k-mer frequency histogram.

use std::path::PathBuf;

use anyhow::Result;
use clap::Args;
use sha2::{Digest, Sha256};

use crate::error::ProcessingError;
use crate::smudgeplot::cutoff::{
    dense_histogram, estimate_lower_cutoff_L, estimate_upper_cutoff_U, parse_histogram_text,
    U_MODE_WARNING,
};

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
    let bytes = std::fs::read(&args.histogram).map_err(|error| {
        ProcessingError::invalid_input(format!(
            "cannot read histogram {}: {error}",
            args.histogram.display()
        ))
    })?;
    let content = std::str::from_utf8(&bytes).map_err(|error| {
        ProcessingError::invalid_input(format!("histogram is not valid UTF-8: {error}"))
    })?;
    let bins = parse_histogram_text(content)?;
    let ys = dense_histogram(&bins)?;
    let upper = matches!(args.boundary.as_str(), "U" | "u");
    let (boundary, threshold, method, local_minimum_coverage) = if upper {
        eprintln!("{U_MODE_WARNING}");
        (
            "U",
            estimate_upper_cutoff_U(&ys)?,
            "legacy_99.8_percent_cumulative_round_up_nice",
            None,
        )
    } else {
        let minima = crate::smudgeplot::cutoff::local_min(&ys);
        (
            "L",
            estimate_lower_cutoff_L(&ys)?,
            "first_local_minimum_times_1.25_half_even_floor_10",
            minima.first().copied(),
        )
    };
    if args.format == "json" {
        let mut hasher = Sha256::new();
        hasher.update(&bytes);
        let input_sha256 = format!("{:x}", hasher.finalize());
        let mut value = serde_json::json!({
            "boundary": boundary,
            "threshold": threshold,
            "local_minimum_coverage": local_minimum_coverage,
            "method": method,
            "input_sha256": input_sha256,
        });
        if upper {
            value["upper_count"] = serde_json::json!(threshold);
        } else {
            value["lower_count"] = serde_json::json!(threshold);
        }
        println!("{}", serde_json::to_string(&value)?);
    } else {
        println!("{threshold}");
    }
    Ok(())
}
