//! Native PyO3 bindings for k-mer set algebra, filtering and similarity.
//!
//! Every function calls `rustkmer::algebra` in-process (no CLI subprocesses)
//! and releases the GIL via `py.detach` during expression execution.

use pyo3::exceptions::{
    PyFileExistsError, PyOverflowError, PyRuntimeError, PyValueError,
};
use pyo3::prelude::*;
use pyo3::types::PyDict;
use rustkmer::algebra::{
    compute_similarity, execute_to_path, parse_expr, parse_filter_expr, ExecConfig, OutputConfig,
    SimilarityMetric,
};
use rustkmer::error::ProcessingError;
use rustkmer::io::atomic::OverwritePolicy;
use std::path::PathBuf;

fn py_algebra_err(e: ProcessingError) -> PyErr {
    let msg = e.to_string();
    match e.exit_code() {
        Some(3) => PyErr::new::<PyFileExistsError, _>(msg),
        Some(2 | 4) => PyErr::new::<PyValueError, _>(msg),
        Some(5) => PyErr::new::<PyOverflowError, _>(msg),
        _ => PyErr::new::<PyRuntimeError, _>(msg),
    }
}

fn exec_config(k: Option<u16>, canonical: Option<bool>, threads: Option<usize>) -> PyResult<ExecConfig> {
    if let Some(threads) = threads {
        if threads > 65_536 {
            return Err(PyErr::new::<PyValueError, _>(format!(
                "Invalid thread count: {}",
                threads
            )));
        }
    }
    Ok(ExecConfig {
        k,
        canonical,
        threads: threads.unwrap_or(0),
    })
}

fn output_config(format_version: Option<u8>, overwrite: bool) -> PyResult<OutputConfig> {
    if let Some(v) = format_version {
        if v != 2 && v != 3 {
            return Err(PyErr::new::<PyValueError, _>(format!(
                "format_version must be 2 or 3, got {}",
                v
            )));
        }
    }
    Ok(OutputConfig {
        format_version: format_version.map(u16::from),
        overwrite: if overwrite {
            OverwritePolicy::AllowOverwrite
        } else {
            OverwritePolicy::NoClobber
        },
    })
}

fn summary_to_dict<'py>(
    py: Python<'py>,
    summary: rustkmer::algebra::ExecSummary,
) -> PyResult<Py<PyDict>> {
    let dict = PyDict::new(py);
    dict.set_item("distinct_keys", summary.distinct_keys)?;
    dict.set_item("k", summary.k)?;
    dict.set_item("canonical", summary.canonical)?;
    dict.set_item("format_version", summary.format_version)?;
    Ok(dict.unbind())
}

/// Evaluate a k-mer set algebra expression and write the result atomically as `.rkdb`.
///
/// Args:
///     expr: Algebra expression text (e.g. `"intersect('a.rkdb', 'b.rkdb')"` or `"sum(a.rkdb, b.rkdb) | at-least(3)"`
///         per SPEC text syntax; database path leaves may be bare or quoted).
///     output: Destination `.rkdb` path written via `AtomicFileWriter`.
///     format_version: Output `.rkdb` format `2` or `3` (default: follows input mix per SPEC).
///     overwrite: Allow replacing an existing destination (default `False`, raises `FileExistsError`).
///     k: Explicit k-mer length for inline `count(...)` leaves when not inferable from `db` leaves.
///     canonical: Explicit canonical mode for inline `count(...)` leaves.
///     threads: Worker threads for inline counting (default `0` = available parallelism).
///
/// Returns:
///     dict with `distinct_keys`, `k`, `canonical`, `format_version`.
#[pyfunction]
#[allow(clippy::too_many_arguments)]
#[pyo3(signature = (expr, output, *, format_version=None, overwrite=false, k=None, canonical=None, threads=None))]
pub fn algebra(
    py: Python<'_>,
    expr: &str,
    output: &str,
    format_version: Option<u8>,
    overwrite: bool,
    k: Option<u16>,
    canonical: Option<bool>,
    threads: Option<usize>,
) -> PyResult<Py<PyDict>> {
    let expr_owned = expr.to_owned();
    let out_path = PathBuf::from(output);
    let cfg = exec_config(k, canonical, threads)?;
    let out_cfg = output_config(format_version, overwrite)?;

    let res = py.detach(move || {
        let ast = parse_expr(&expr_owned)?;
        execute_to_path(&ast, &out_path, &cfg, &out_cfg, "pyrustkmer-algebra")
    });
    let (summary, _meta) = res.map_err(py_algebra_err)?;
    summary_to_dict(py, summary)
}

/// Apply a unary filter/arithmetic expression to one input `.rkdb` and write `.rkdb` output.
///
/// Args:
///     expr: Unary filter/arithmetic pipeline expression such as `"greater-than(5)"` or `"decrease(2) | at-least(3)"`.
///     input: Input `.rkdb` path (binds to implicit input leaf).
///     output: Destination `.rkdb` path.
///     format_version: Output format `2` or `3` (default follows input).
///     overwrite: Allow replacing existing output (default `False`).
#[pyfunction]
#[pyo3(signature = (expr, input, output, *, format_version=None, overwrite=false))]
pub fn filter_expr(
    py: Python<'_>,
    expr: &str,
    input: &str,
    output: &str,
    format_version: Option<u8>,
    overwrite: bool,
) -> PyResult<Py<PyDict>> {
    let expr_owned = expr.to_owned();
    let input_path = PathBuf::from(input);
    let out_path = PathBuf::from(output);
    let cfg = ExecConfig::default();
    let out_cfg = output_config(format_version, overwrite)?;

    let res = py.detach(move || {
        let ast = parse_filter_expr(&expr_owned, &input_path)?;
        execute_to_path(&ast, &out_path, &cfg, &out_cfg, "pyrustkmer-filter")
    });
    let (summary, _meta) = res.map_err(py_algebra_err)?;
    summary_to_dict(py, summary)
}

/// Compute exact Jaccard / weighted Jaccard / containment ratio between two algebra expressions.
///
/// Args:
///     left: Left algebra expression (e.g. database path `"a.rkdb"` or `"intersect(a, b)"`).
///     right: Right algebra expression.
///     metric: One of `"jaccard"`, `"weighted-jaccard"`, `"containment-a-in-b"`, `"containment-b-in-a"`.
///     k: Optional k for inline `count(...)` leaves.
///     canonical: Optional canonical flag for inline `count(...)` leaves.
///     threads: Worker threads for inline counting.
///
/// Returns:
///     dict with exact integer strings `num` and `den` (reduced fraction), and floating-point `value`.
#[pyfunction]
#[pyo3(signature = (left, right, metric="jaccard", *, k=None, canonical=None, threads=None))]
pub fn algebra_similarity(
    py: Python<'_>,
    left: &str,
    right: &str,
    metric: &str,
    k: Option<u16>,
    canonical: Option<bool>,
    threads: Option<usize>,
) -> PyResult<Py<PyDict>> {
    let metric_kind = SimilarityMetric::from_name(metric).ok_or_else(|| {
        PyErr::new::<PyValueError, _>(format!(
            "Unknown similarity metric '{}': expected jaccard, weighted-jaccard, containment-a-in-b or containment-b-in-a",
            metric
        ))
    })?;
    let left_owned = left.to_owned();
    let right_owned = right.to_owned();
    let cfg = exec_config(k, canonical, threads)?;

    let ratio = py
        .detach(move || {
            let l_ast = parse_expr(&left_owned)?;
            let r_ast = parse_expr(&right_owned)?;
            compute_similarity(&l_ast, &r_ast, metric_kind, &cfg)
        })
        .map_err(py_algebra_err)?;

    let value = if ratio.den == 0 {
        0.0
    } else {
        ratio.num as f64 / ratio.den as f64
    };
    let dict = PyDict::new(py);
    dict.set_item("num", ratio.num.to_string())?;
    dict.set_item("den", ratio.den.to_string())?;
    dict.set_item("value", value)?;
    Ok(dict.unbind())
}
