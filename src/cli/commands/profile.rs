use std::path::Path;

use anyhow::{bail, Context, Result};

use crate::cli::args::ProfileArgs;
use crate::profile::{
    analyze_histogram, topology_catalog, AnalysisOptions, Histogram, TopologySelection,
};
use crate::report::{self, profile as profile_report};

pub fn execute_profile(args: ProfileArgs) -> Result<()> {
    validate(&args)?;
    let input_sha256 = report::sha256_file(&args.input)?;
    let input = std::fs::read_to_string(&args.input)
        .with_context(|| format!("cannot read histogram {}", args.input.display()))?;
    let histogram = Histogram::parse(&input)
        .with_context(|| format!("invalid histogram {}", args.input.display()))?;
    let options = AnalysisOptions {
        ploidy: args.ploidy,
        kmer_length: args.kmer_length,
        topology: match args.topology {
            0 => TopologySelection::Full,
            -1 => TopologySelection::AllExplicit,
            value => TopologySelection::Explicit(value as usize),
        },
        initial_lambda: args.lambda,
        initial_bias: args.bias,
        initial_repetitiveness: args.repetitiveness,
        transform_exp: Some(args.transform_exp),
        max_kmer_coverage: args.max_kmercov,
        num_rounds: args.rounds,
        start_shift: args.start_shift,
    };
    let result = analyze_histogram(&histogram, &options)
        .context("profile analysis failed; no output was created")?;
    let files = profile_report::build_files(
        &args.input,
        &args.output_dir,
        &input_sha256,
        &histogram,
        &options,
        &result,
    )
    .context("could not render profile report; no output was created")?;
    report::write_output_directory(&args.output_dir, &files)?;
    eprintln!(
        "Profile analysis complete: {} (round {}, topology {}, peak {})",
        args.output_dir.display(),
        result.selected.round + 1,
        result.selected.topology,
        result.selected.peak_index
    );
    Ok(())
}

fn validate(args: &ProfileArgs) -> Result<()> {
    if !args.input.is_file() {
        bail!(
            "input histogram is not a readable file: {}",
            args.input.display()
        );
    }
    validate_output_path(&args.output_dir)?;
    if args.topology < -1 {
        bail!("--topology must be -1, 0, or a positive explicit topology");
    }
    let catalog = topology_catalog(args.ploidy)?;
    if args.topology > 0 && args.topology as usize >= catalog.len() {
        bail!(
            "invalid topology {} for ploidy {}; valid explicit range is 1..={}",
            args.topology,
            args.ploidy,
            catalog.len() - 1
        );
    }
    if args.topology == -1 && catalog.len() == 1 {
        bail!("ploidy 1 has no explicit topologies; use --topology 0");
    }
    if let Some(lambda) = args.lambda {
        validate_positive("--lambda", lambda)?;
    }
    if let Some(bias) = args.bias {
        validate_positive("--bias", bias)?;
    }
    if let Some(repetitiveness) = args.repetitiveness {
        if !repetitiveness.is_finite() || !(0.0..=1.0).contains(&repetitiveness) {
            bail!("--repetitiveness must be finite and in [0,1]");
        }
    }
    if !args.transform_exp.is_finite() || args.transform_exp < 0.0 {
        bail!("--transform-exp must be finite and non-negative");
    }
    if args.max_kmercov == Some(0) {
        bail!("--max-kmercov must be positive");
    }
    if args.rounds == 0 {
        bail!("--rounds must be positive");
    }
    if args.start_shift == 0 {
        bail!("--start-shift must be positive");
    }
    Ok(())
}

fn validate_output_path(output: &Path) -> Result<()> {
    if output.exists() {
        return Err(crate::error::ProcessingError::output_exists(format!(
            "output path already exists: {}",
            output.display()
        ))
        .into());
    }
    if output.as_os_str().is_empty() {
        bail!("--output-dir cannot be empty");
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
