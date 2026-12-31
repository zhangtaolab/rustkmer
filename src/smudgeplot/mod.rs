//! Sparse coverage-pair histograms and deterministic Smudgeplot inference.
//!
//! The pair counter follows the current symmetric, oriented-pair behavior.
//! Deliberate safety differences from the reference implementation are kept
//! explicit: canonical counts and frequencies use checked arithmetic, degrees
//! are `u32`, minor coverage 500 is included by default, and high-error inputs
//! skip local reannotation with a warning instead of dividing by zero.

mod error;

pub mod aggregate;
pub mod cutoff;
pub mod inference;
pub mod pairs;
pub mod ploidy_summary;
pub mod smu;

pub use aggregate::{
    build_fishnet, local_aggregation, reannotate_local, AggregationStats, AnnotatedRow,
    CopyNumberFraction, CoverageCenter, DescriptiveSummary, Fishnet, LocalAggregation,
    LocalAggregationConfig, LocalReannotation, SmudgeContainer, StructuralRow, Structure,
    StructureSummary, ERROR_PEAK, UNASSIGNED_PEAK,
};
pub use error::{SmudgeplotError, SmudgeplotResult};
pub use inference::{
    analyze_smudges, analyze_smudges_with_refine, fishnet_centrality, infer_lambda, refine_lambda,
    CentralityPoint, LambdaGridConfig, LambdaInference, LambdaStage, SmudgeplotAnalysis,
};
pub use pairs::{
    hetmer_histogram_from_entries, hetmer_histogram_from_rkdb, hetmer_histogram_from_u64_entries,
    PairSearchConfig,
};
pub use smu::{SmuRow, SmuTable};
