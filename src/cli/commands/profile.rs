use std::collections::BTreeMap;

use anyhow::{Context, Result};

use crate::cli::args::ProfileArgs;
use crate::error::ProcessingError;
use crate::profile::{
    analyze_histogram, parse_histogram_input, topology_catalog, AnalysisOptions,
    HistogramInputSummary, ReliabilityGrade, TopologySelection,
};
use crate::report::{self, profile as profile_report};

pub fn execute_profile(args: ProfileArgs) -> Result<()> {
    validate(&args)?;
    let input_sha256 = report::sha256_file(&args.input)?;
    let input_text = std::fs::read_to_string(&args.input)
        .with_context(|| format!("cannot read histogram {}", args.input.display()))?;
    let (histogram, hist_summary) =
        parse_histogram_input(&input_text, args.hist_format).map_err(|e| {
            anyhow::anyhow!(ProcessingError::invalid_input(format!(
                "invalid histogram {}: {}",
                args.input.display(),
                e
            )))
        })?;

    echo_input_summary(&args, &hist_summary);
    if hist_summary.histogram_truncation_suspected {
        eprintln!(
            "WARNING: histogram_truncation_suspected=true (possible FastK 32,767 clip or high-frequency tail truncation; total observations may be biased — see docs/migration-from-jellyfish.md)"
        );
    }

    let resolved_threads = if args.threads == 0 {
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
    } else {
        args.threads
    };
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
        threads: resolved_threads,
        strict_bio: args.strict_bio,
    };

    match analyze_histogram(&histogram, &options) {
        Ok(result) => {
            let files = profile_report::build_files(
                &args.input,
                &args.output_dir,
                &input_sha256,
                &histogram,
                &options,
                &result,
                &hist_summary,
            )
            .context("could not render profile report")?;
            report::write_output_directory_with_policy(&args.output_dir, &files, args.overwrite)?;
            let grade = result.reliability.grade;
            if matches!(grade, ReliabilityGrade::High | ReliabilityGrade::Medium) {
                eprintln!(
                    "Profile analysis complete: {} (round_index={}, grade={}, lambda={:.4})",
                    args.output_dir.display(),
                    result.selected.round,
                    grade.as_str(),
                    result.selected.analysis.estimates.lambda.estimate
                );
                Ok(())
            } else {
                let msg = format!(
                    "profile reliability grade '{}' not high/medium; complete diagnostic report atomically written to {} (reasons: {})",
                    grade.as_str(),
                    args.output_dir.display(),
                    result.reliability.reasons.join("; ")
                );
                if args.write_low_confidence {
                    Err(anyhow::anyhow!(ProcessingError::diagnostic_report(msg)))
                } else {
                    Err(anyhow::anyhow!(ProcessingError::low_confidence(msg)))
                }
            }
        }
        Err(error) => {
            // Complete fit failure: still write full atomic diagnostic report to -o
            // and return 6 (default) or 8 (--write-low-confidence).
            let reason = format!("all fitting starts failed / analysis error: {error}");
            let files: BTreeMap<String, String> = profile_report::build_fit_failure_files(
                &args.input,
                &args.output_dir,
                &input_sha256,
                &options,
                &hist_summary,
                &reason,
            );
            report::write_output_directory_with_policy(&args.output_dir, &files, args.overwrite)?;
            let msg = format!(
                "{reason}; complete failure diagnostic report atomically written to {}",
                args.output_dir.display()
            );
            if args.write_low_confidence {
                Err(anyhow::anyhow!(ProcessingError::diagnostic_report(msg)))
            } else {
                Err(anyhow::anyhow!(ProcessingError::low_confidence(msg)))
            }
        }
    }
}

fn echo_input_summary(args: &ProfileArgs, s: &HistogramInputSummary) {
    eprintln!(
        "histogram input summary: format={}, rows={}, total_distinct={}, total_observations={}, coverage_monotonic_increasing={}, histogram_truncation_suspected={}, -k={}, --lambda={}",
        s.hist_format,
        s.numeric_rows,
        s.total_distinct,
        s.total_kmer_observations,
        s.coverage_monotonic_increasing,
        s.histogram_truncation_suspected,
        args.kmer_length,
        args.lambda
            .map(|v| format!("{v}"))
            .unwrap_or_else(|| "auto".to_string())
    );
}

fn validate(args: &ProfileArgs) -> Result<()> {
    if !args.input.is_file() {
        return Err(anyhow::anyhow!(ProcessingError::invalid_input(format!(
            "input histogram is not a readable file: {}",
            args.input.display()
        ))));
    }
    report::validate_output_directory(&args.output_dir, args.overwrite)?;
    let usage_err = |msg: String| -> anyhow::Error { anyhow::anyhow!(ProcessingError::usage(msg)) };
    if args.topology < -1 {
        return Err(usage_err(
            "--topology must be -1, 0, or a positive explicit topology".into(),
        ));
    }
    let catalog = topology_catalog(args.ploidy)
        .map_err(|e| usage_err(format!("invalid --ploidy {}: {}", args.ploidy, e)))?;
    if args.topology > 0 && args.topology as usize >= catalog.len() {
        return Err(usage_err(format!(
            "invalid topology {} for ploidy {}; valid explicit range is 1..={}",
            args.topology,
            args.ploidy,
            catalog.len() - 1
        )));
    }
    if args.topology == -1 && catalog.len() == 1 {
        return Err(usage_err(
            "ploidy 1 has no explicit topologies; use --topology 0".into(),
        ));
    }
    if let Some(lambda) = args.lambda {
        validate_positive("--lambda", lambda).map_err(usage_err)?;
    }
    if let Some(bias) = args.bias {
        validate_positive("--bias", bias).map_err(usage_err)?;
    }
    if let Some(repetitiveness) = args.repetitiveness {
        if !repetitiveness.is_finite() || !(0.0..=1.0).contains(&repetitiveness) {
            return Err(usage_err(
                "--repetitiveness must be finite and in [0,1]".into(),
            ));
        }
    }
    if !args.transform_exp.is_finite() || args.transform_exp < 0.0 {
        return Err(usage_err(
            "--transform-exp must be finite and non-negative".into(),
        ));
    }
    if args.max_kmercov == Some(0) {
        return Err(usage_err("--max-kmercov must be positive".into()));
    }
    if args.rounds == 0 {
        return Err(usage_err("--rounds must be positive".into()));
    }
    if args.start_shift == 0 {
        return Err(usage_err("--start-shift must be positive".into()));
    }
    if args.threads > 1024 {
        return Err(usage_err(
            "--threads must be in 0..=1024 (0 = auto cores)".into(),
        ));
    }
    Ok(())
}

fn validate_positive(name: &str, value: f64) -> std::result::Result<(), String> {
    if value.is_finite() && value > 0.0 {
        Ok(())
    } else {
        Err(format!("{name} must be finite and positive"))
    }
}
