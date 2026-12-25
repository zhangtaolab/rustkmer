use std::io;

/// Errors produced by histogram parsing, model evaluation, and fitting.
#[derive(Debug, thiserror::Error)]
pub enum ProfileError {
    #[error("ploidy must be in 1..=6, got {0}")]
    InvalidPloidy(usize),
    #[error("k-mer length must be positive, got {0}")]
    InvalidKmerLength(u32),
    #[error("invalid topology {topology} for ploidy {ploidy}")]
    InvalidTopology { ploidy: usize, topology: usize },
    #[error("histogram is empty")]
    EmptyHistogram,
    #[error("histogram line {line} must contain exactly two columns")]
    MalformedRow { line: usize },
    #[error("invalid unsigned integer at histogram line {line}, column {column}: {value:?}")]
    InvalidInteger {
        line: usize,
        column: usize,
        value: String,
    },
    #[error(
        "histogram coverage must be strictly increasing at line {line}: previous {previous}, found {found}"
    )]
    NonIncreasingCoverage {
        line: usize,
        previous: u64,
        found: u64,
    },
    #[error("histogram statistics overflow")]
    StatisticsOverflow,
    #[error("histogram column order may be reversed (列序可能相反，请检查是否应传 --hist-format meryl): {0}")]
    SuspectedColumnOrder(String),
    #[error("invalid parameter {name}: {reason}")]
    InvalidParameter { name: String, reason: String },
    #[error("nucleotide rates must be finite, non-negative, and sum to at most one")]
    InvalidRateSimplex,
    #[error("optimizer could not evaluate a finite initial residual vector")]
    InvalidInitialPoint,
    #[error("all fitting starts failed")]
    FitFailed,
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
}

pub type Result<T> = std::result::Result<T, ProfileError>;
