//! Main entry point for rustkmer CLI application
//!
//! Provides command-line interface for k-mer counting functionality.

use std::io::ErrorKind;

use clap::Parser;
use rustkmer::cli::args::Args;
use rustkmer::error::{KmerError, ProcessingError};

fn main() {
    // Parse command line arguments (clap itself exits 0 on --help/--version and
    // 2 on CLI usage errors such as missing required flags).
    let mut args = Args::parse();
    args.command.apply_preset();

    if let Err(err) = execute_command(args) {
        let (code, error_code, is_broken_pipe) = classify_error(&err);
        if is_broken_pipe {
            // Downstream closed its end of the pipe (e.g. `dump | head`).
            // Exit silently with 141 (128 + SIGPIPE), standard CLI behavior.
            std::process::exit(141);
        }
        // Match anyhow Termination's `Error: {:?}` format so full `Caused by:`
        // context chains remain visible on stderr exactly as before.
        eprintln!("Error: {:?}", err);
        if let Some(ec) = error_code {
            eprintln!("error_code: {}", ec);
        }
        std::process::exit(code);
    }
}

/// Map an error to `(exit_code, machine_error_code, is_broken_pipe)`.
fn classify_error(err: &anyhow::Error) -> (i32, Option<&'static str>, bool) {
    for cause in err.chain() {
        if let Some(io_err) = cause.downcast_ref::<std::io::Error>() {
            if io_err.kind() == ErrorKind::BrokenPipe {
                return (141, None, true);
            }
        }
        // Some legacy writers format io::Error into String (e.g. FileWriteError),
        // losing the ErrorKind type; detect EPIPE from its canonical OS message.
        let msg = cause.to_string().to_ascii_lowercase();
        if msg.contains("broken pipe") || msg.contains("os error 32") {
            return (141, None, true);
        }
    }

    for cause in err.chain() {
        if let Some(pe) = cause.downcast_ref::<ProcessingError>() {
            if let Some(code) = pe.exit_code() {
                return (code, Some(pe.error_code()), false);
            }
        }
    }

    // KmerError may appear directly as anyhow root or chained under ProcessingError.
    for cause in err.chain() {
        if let Some(ke) = cause.downcast_ref::<KmerError>() {
            let (code, ec): (i32, &str) = match ke {
                KmerError::FileNotFound(_) | KmerError::FileFormatError { .. } => {
                    (4, "INPUT_INVALID")
                }
                KmerError::InvalidKmerSize(_)
                | KmerError::InvalidArgument(_)
                | KmerError::InvalidParameters(_) => (2, "USAGE_ERROR"),
                _ => continue,
            };
            return (code, Some(ec), false);
        }
    }

    (1, None, false)
}

fn execute_command(args: Args) -> anyhow::Result<()> {
    // Initialize logging
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    // Validate query arguments first
    if let rustkmer::cli::args::Commands::Query { .. } = &args.command {
        if let Err(errors) = rustkmer::cli::commands::query::validate_query_args(&args) {
            return Err(ProcessingError::invalid_input(errors.join("; ")).into());
        }
    }

    // Execute the appropriate command
    match args.command {
        rustkmer::cli::args::Commands::Histogram(args) => {
            rustkmer::cli::commands::histogram::execute_histogram(args)?;
        }
        rustkmer::cli::args::Commands::FastqStats(args) => {
            rustkmer::cli::commands::fastq_stats::execute_fastq_stats(args)?;
        }
        rustkmer::cli::args::Commands::LineageAudit(args) => {
            rustkmer::cli::commands::lineage_audit::execute_lineage_audit(args)?;
        }
        rustkmer::cli::args::Commands::Profile(args) => {
            rustkmer::cli::commands::profile::execute_profile(args)?;
        }
        rustkmer::cli::args::Commands::Smudgeplot(args) => {
            rustkmer::cli::commands::smudgeplot::execute_smudgeplot(args)?;
        }
        rustkmer::cli::args::Commands::SmudgeplotCutoff(sc_args) => {
            rustkmer::cli::commands::smudgeplot_cutoff::execute_smudgeplot_cutoff(&sc_args)?;
        }
        rustkmer::cli::args::Commands::PanMatrix(pm_args) => {
            rustkmer::cli::commands::pan_matrix::execute_pan_matrix(&pm_args)?;
        }
        rustkmer::cli::args::Commands::Collect(c_args) => {
            rustkmer::cli::commands::collect::execute_collect(&c_args)?;
        }
        rustkmer::cli::args::Commands::Overlap(o_args) => {
            rustkmer::cli::commands::overlap::execute_overlap(&o_args)?;
        }
        rustkmer::cli::args::Commands::Count { .. } => {
            rustkmer::cli::commands::count::execute_count(&args)?;
        }
        rustkmer::cli::args::Commands::Query { .. } => {
            rustkmer::cli::commands::query::execute_query(&args)?;
        }
        rustkmer::cli::args::Commands::Stats { .. } => {
            rustkmer::cli::commands::stats::execute_stats(&args)?;
        }
        rustkmer::cli::args::Commands::Dump { .. } => {
            rustkmer::cli::commands::dump::execute_dump(&args)?;
        }
        rustkmer::cli::args::Commands::FuzzyQuery {
            database,
            query,
            mutations,
            max_variants,
            batch_size,
            format,
            output,
            verbose,
            quiet,
            profile,
            position_mutations,
        } => {
            let args = rustkmer::cli::commands::fuzzy::FuzzyQueryArgs {
                database: database.into(),
                query,
                mutations,
                max_variants,
                batch_size,
                format,
                output: output.map(|o| o.into()),
                verbose,
                quiet,
                profile,
                position_mutations,
            };
            rustkmer::cli::commands::fuzzy::execute_fuzzy_query(&args)?;
        }
        rustkmer::cli::args::Commands::FuzzyQueryBatch {
            database,
            sequence,
            default_mutations,
            default_max_variants,
            batch_size,
            format,
            output,
            verbose,
            quiet,
            progress,
            fail_fast,
            allow_partial,
            include_headers,
        } => {
            let args = rustkmer::cli::commands::fuzzy::FuzzyQueryBatchArgs {
                database: database.into(),
                query_file: sequence.into(),
                default_mutations,
                default_max_variants,
                batch_size,
                format,
                output: output.map(|o| o.into()),
                verbose,
                quiet,
                progress,
                fail_fast,
                allow_partial,
                include_headers,
            };
            rustkmer::cli::commands::fuzzy::execute_fuzzy_query_batch(&args)?;
        }
        rustkmer::cli::args::Commands::Merge(m_args) => {
            rustkmer::cli::commands::merge::execute_merge(&m_args)?;
        }
        rustkmer::cli::args::Commands::Algebra(a_args) => {
            rustkmer::cli::commands::algebra::execute_algebra(&a_args)?;
        }
        rustkmer::cli::args::Commands::Filter(f_args) => {
            rustkmer::cli::commands::filter::execute_filter(&f_args)?;
        }
        rustkmer::cli::args::Commands::FilterReads(fr_args) => {
            rustkmer::cli::commands::filter_reads::execute_filter_reads(&fr_args)?;
        }
        rustkmer::cli::args::Commands::Convert(c_args) => {
            rustkmer::cli::commands::convert::execute_convert(&c_args)?;
        }
        rustkmer::cli::args::Commands::Info(i_args) => {
            rustkmer::cli::commands::info::execute_info(&i_args)?;
        }
        rustkmer::cli::args::Commands::PrefixQuery { .. } => {
            rustkmer::cli::commands::prefix::execute_prefix_query(&args)?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_structured_processing_errors() {
        let e1: anyhow::Error = ProcessingError::output_exists("exists").into();
        assert_eq!(classify_error(&e1), (3, Some("OUTPUT_EXISTS"), false));
        let e2: anyhow::Error = ProcessingError::overflow("integer overflow").into();
        assert_eq!(classify_error(&e2), (5, Some("OVERFLOW"), false));
        let e3: anyhow::Error = ProcessingError::invalid_input("bad db").into();
        assert_eq!(classify_error(&e3), (4, Some("INPUT_INVALID"), false));
    }

    #[test]
    fn classify_broken_pipe_as_141_silent() {
        let io_err = std::io::Error::new(ErrorKind::BrokenPipe, "Broken pipe");
        let wrapped = ProcessingError::with_context("Write failed", io_err);
        let e: anyhow::Error = wrapped.into();
        assert_eq!(classify_error(&e), (141, None, true));
    }

    #[test]
    fn classify_unknown_defaults_to_1() {
        let e = anyhow::anyhow!("generic failure");
        assert_eq!(classify_error(&e), (1, None, false));
    }

    #[test]
    fn catch_unwind_recovers_from_panic_payload() {
        let r = std::panic::catch_unwind(|| -> i32 { panic!("test unwind") });
        assert!(r.is_err(), "catch_unwind must catch unwinding panic");
    }
}
