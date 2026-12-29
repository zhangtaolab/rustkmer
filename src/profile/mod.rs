//! Independent Rust implementation of the GenomeScope 2.0 core mathematics.
//!
//! Reference: Ranallo-Benavidez et al., *Nature Communications* 11, 1432
//! (2020), DOI 10.1038/s41467-020-14998-3, especially Supplementary Methods
//! "Integer Partitions" through "Polyploid Alpha Coefficients". No reference
//! implementation code or external statistics/optimization stack is used.

mod analysis;
mod distribution;
mod error;
mod fit;
pub mod histogram;
mod model;
pub mod ntcard;
mod optimize;
mod partitions;
pub mod reliability;

pub use analysis::{
    analyze_fit, analyze_histogram, parameter_standard_errors, AnalysisDiagnostic, AnalysisOptions,
    AnalysisResult, CandidateAnalysis, DiagnosticKind, ErrorCutoff, EstimateWithInterval,
    FitAnalysis, GenomeEstimates, Interval, ModelScore, ModelScores, StandardErrors,
    TopologySelection,
};
pub use distribution::{log_gamma, negative_binomial_log_pmf, negative_binomial_pmf};
pub use error::{ProfileError, Result};
pub use fit::{fit_histogram, FitOptions, FitResult};
pub use histogram::{
    parse_histogram_input, HistFormat, Histogram, HistogramBin, HistogramInputSummary,
    HistogramStats,
};
pub use model::{
    repeat_multiplicities, unique_multiplicities, Model, ModelParameters, ModelSpec,
    NamedParameter, ProfileCoefficients,
};
pub use optimize::{levenberg_marquardt, LmOptions, LmResult};
pub use partitions::{
    integer_partitions, partition_label, rate_name, refines, shape_chains, topology_catalog,
    Partition, Topology,
};
pub use reliability::{ReliabilityAssessment, ReliabilityGrade};
