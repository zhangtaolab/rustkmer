use thiserror::Error;

/// Errors produced by the Smudgeplot data model and inference routines.
#[derive(Debug, Error)]
pub enum SmudgeplotError {
    #[error("invalid k-mer size {0}; expected 1..=64")]
    InvalidKmerSize(usize),

    #[error("k-mer {kmer:#x} does not fit in the low 2*{k} bits")]
    InvalidKmerEncoding { kmer: u128, k: usize },

    #[error("invalid count {count} at input entry {index}; counts must be positive")]
    InvalidCount { index: usize, count: u32 },

    #[error("invalid pair-search configuration: {0}")]
    InvalidPairConfig(String),

    #[error("SMU parse error at line {line}: {message}")]
    SmuParse { line: usize, message: String },

    #[error("invalid SMU row: {0}")]
    InvalidSmuRow(String),

    #[error("invalid lambda or lambda grid: {0}")]
    InvalidLambda(String),

    #[error("invalid structure: {0}")]
    InvalidStructure(String),

    #[error("arithmetic overflow while computing {0}")]
    ArithmeticOverflow(&'static str),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

pub type SmudgeplotResult<T> = Result<T, SmudgeplotError>;
