//! Set algebra, threshold filtering and arithmetic over RKDB k-mer streams.
//!
//! Implements the frozen SPEC `rustkmer-algebra-semantics-v1`
//! (`docs/algebra-semantics-spec.md`): AST types and parsers ([`expr`]), pure
//! single-key operator kernels ([`kernel`]) and the streaming k-way merge executor
//! ([`exec`]).

pub mod exec;
pub mod expr;
pub mod kernel;

pub use exec::{
    compute_similarity, evaluate_labels_to_vec, evaluate_labels_with_loader,
    evaluate_to_sorted_vec, evaluate_with_loader, execute_to_path, execute_to_path_with_labels,
    ExecConfig, ExecSummary, LabelEvalResult, OutputConfig, ResolvedMeta,
};
pub use expr::{
    parse_expr, parse_filter_expr, Expr, LabelOp, NaryOp, SimilarityMetric, UnaryOp, MAX_AST_DEPTH,
    MAX_LABEL_SAMPLES, MAX_NARY_INPUTS,
};
pub use kernel::{
    eval_label_nary_bits, eval_nary, eval_unary, LabelBits, SimilarityRatio, SimilarityStats,
};
