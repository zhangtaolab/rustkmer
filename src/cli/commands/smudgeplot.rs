use anyhow::{bail, Context, Result};

use crate::cli::args::SmudgeplotArgs;
use crate::database::format::RKDatabase;
use crate::report::{self, smudgeplot as smudgeplot_report};
use crate::smudgeplot::{
    analyze_smudges, hetmer_histogram_from_rkdb, local_aggregation, LambdaGridConfig,
    LocalAggregationConfig, PairSearchConfig, SmuTable,
};

pub fn execute_smudgeplot(args: SmudgeplotArgs) -> Result<()> {
    validate(&args)?;
    let input = args
        .database
        .as_ref()
        .or(args.smu.as_ref())
        .expect("clap requires one input");
    let input_sha256 = report::sha256_file(input)?;
    let local_config = LocalAggregationConfig {
        distance: args.distance,
        noise_filter: args.noise_filter,
        mask_errors: !args.no_mask_errors,
    };
    let (table, metadata) = if let Some(database_path) = &args.database {
        let database = RKDatabase::from_file_path(database_path)
            .map_err(|error| anyhow::anyhow!(error.to_string()))
            .with_context(|| format!("cannot read RKDB {}", database_path.display()))?;
        let pair_search = PairSearchConfig {
            min_count: args.lower_count.expect("validated for database"),
            sum_max: args.max_pair_coverage,
            oriented_pair_counting: !args.canonical_pairs,
            legacy_exclude_minor_500: args.legacy_exclude_minor_500,
        };
        let table = hetmer_histogram_from_rkdb(&database, &pair_search)
            .context("RKDB pair extraction failed")?;
        let metadata = smudgeplot_report::RunMetadata {
            input_kind: "rkdb",
            raw_input_rows: database.entries.len(),
            database_kmer_size: Some(database.header.kmer_size),
            database_entries: Some(database.entries.len()),
            pair_search: Some(pair_search),
            local_config,
        };
        (table, metadata)
    } else {
        let smu_path = args.smu.as_ref().expect("validated SMU input");
        let input = std::fs::read_to_string(smu_path)
            .with_context(|| format!("cannot read SMU {}", smu_path.display()))?;
        let table = SmuTable::parse_str(&input)
            .with_context(|| format!("invalid three-column SMU {}", smu_path.display()))?;
        let metadata = smudgeplot_report::RunMetadata {
            input_kind: "smu",
            raw_input_rows: input.lines().count(),
            database_kmer_size: None,
            database_entries: None,
            pair_search: None,
            local_config,
        };
        (table, metadata)
    };
    if table.is_empty() {
        bail!("no valid coverage pairs remain; no output was created");
    }
    let aggregation = local_aggregation(&table, &local_config)?;
    if aggregation.stats.total == 0 {
        bail!("coverage-pair frequency total is zero; no output was created");
    }
    let grid = LambdaGridConfig {
        min_cov: args.min_coverage,
        max_cov: args.max_coverage,
    };
    let analysis = analyze_smudges(&aggregation, &grid, args.lambda)
        .context("smudgeplot analysis failed; no output was created")?;
    let files = smudgeplot_report::build_files(
        input,
        &args.output_dir,
        &input_sha256,
        &table,
        &aggregation,
        &analysis,
        &grid,
        &metadata,
    )
    .context("could not render smudgeplot report; no output was created")?;
    report::write_output_directory(&args.output_dir, &files)?;
    eprintln!(
        "Smudgeplot analysis complete: {} (lambda {:.4}, {} SMU cells)",
        args.output_dir.display(),
        analysis.lambda,
        table.len()
    );
    Ok(())
}

fn validate(args: &SmudgeplotArgs) -> Result<()> {
    let input = match (&args.database, &args.smu) {
        (Some(database), None) => database,
        (None, Some(smu)) => smu,
        _ => bail!("exactly one of --database or --smu is required"),
    };
    if !input.is_file() {
        bail!("input is not a readable file: {}", input.display());
    }
    if args.output_dir.exists() {
        return Err(crate::error::ProcessingError::output_exists(format!(
            "output path already exists: {}",
            args.output_dir.display()
        ))
        .into());
    }
    if args.output_dir.as_os_str().is_empty() {
        bail!("--output-dir cannot be empty");
    }
    if args.smu.is_some()
        && (args.lower_count.is_some() || args.canonical_pairs || args.legacy_exclude_minor_500)
    {
        bail!(
            "--lower-count, --canonical-pairs, and --legacy-exclude-minor-500 require --database"
        );
    }
    if args.database.is_some() {
        let lower = args
            .lower_count
            .ok_or_else(|| anyhow::anyhow!("--lower-count/-L is required with --database"))?;
        if lower == 0 {
            bail!("--lower-count must be positive");
        }
    }
    if !(2..=u64::from(u32::MAX)).contains(&args.max_pair_coverage) {
        bail!("--max-pair-coverage must be in 2..=4294967295");
    }
    if let Some(lambda) = args.lambda {
        validate_positive("--lambda", lambda)?;
    }
    validate_positive("--min-coverage", args.min_coverage)?;
    validate_positive("--max-coverage", args.max_coverage)?;
    if args.min_coverage > args.max_coverage {
        bail!("--min-coverage cannot exceed --max-coverage");
    }
    if args.noise_filter == 0 {
        bail!("--noise-filter must be positive");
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
