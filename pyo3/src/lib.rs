#![deny(clippy::print_stdout, clippy::print_stderr, clippy::dbg_macro)]
//! Enhanced PyO3 binding for RustKmer with complete query functionality
//!
//! This module provides Python bindings for RustKmer, a high-performance
//! k-mer counting and querying library. It includes functionality for:
//! - K-mer counting with PyCounter
//! - Database operations with PyDatabase
//! - Fuzzy querying with PyFuzzyQuery
//! - Prefix querying with PyPrefixQuery and PyExtendedPrefixQuery
//! - Formatting utilities with PyFormatter
//!
//! All types are exported at the module level for convenience.

use pyo3::prelude::*;

// Module declarations
mod algebra_py;
mod counter;
mod database;
mod errors;
mod formatter;
mod fuzzy_query;
mod prefix_query;
mod utils;

// Re-export types for convenience
pub use counter::{PyCounter, PyCounterStats};
pub use database::{LoadMode, PyDatabase, PyDatabaseStats, PyPrefixQueryResult, PyQueryResult};
pub use errors::RustKmerError;
pub use formatter::PyFormatter;
pub use fuzzy_query::{PyFuzzyMatch, PyFuzzyQuery, PyFuzzyResult};
pub use prefix_query::{PyExtendedPrefixQuery, PyPrefixQuery, PyPrefixQueryMetrics};

/// Python module for RustKmer
///
/// This module is the entry point for the pyrustkmer Python package.
/// It exposes all high-performance Rust functionality to Python.
#[pymodule]
fn pyrustkmer(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<PyDatabase>()?;
    m.add_class::<PyDatabaseStats>()?;
    m.add_class::<PyQueryResult>()?;
    m.add_class::<PyPrefixQueryResult>()?;
    m.add_class::<LoadMode>()?;
    m.add_class::<PyCounter>()?;
    m.add_class::<PyCounterStats>()?;
    m.add_class::<PyFuzzyQuery>()?;
    m.add_class::<PyFuzzyResult>()?;
    m.add_class::<PyFuzzyMatch>()?;
    m.add_class::<PyPrefixQuery>()?;
    m.add_class::<PyExtendedPrefixQuery>()?;
    m.add_class::<PyPrefixQueryMetrics>()?;
    m.add_class::<PyFormatter>()?;
    m.add_class::<RustKmerError>()?;
    m.add_function(wrap_pyfunction!(algebra_py::algebra, m)?)?;
    m.add_function(wrap_pyfunction!(algebra_py::algebra_similarity, m)?)?;
    m.add_function(wrap_pyfunction!(algebra_py::filter_expr, m)?)?;
    // Phase 9: `add` appends the name to `__all__`, which the maturin shim
    // star-imports, so `pyrustkmer.__version__` exists on rebuilt extensions
    // only. That makes it the stale-`.so` tripwire asserted by test_version.py.
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    Ok(())
}

#[cfg(panic = "abort")]
compile_error!(
    "pyrustkmer requires panic=unwind so Rust panics become catchable Python exceptions"
);

#[cfg(test)]
mod panic_unwind_tests {
    use pyo3::prelude::*;
    use pyo3::types::PyModule;

    #[pyfunction]
    fn __test_only_trigger_panic() {
        panic!("intentional test panic for unwind safety verification");
    }

    #[test]
    fn rust_panic_raises_python_panic_exception_and_interpreter_survives() {
        pyo3::Python::initialize();
        Python::attach(|py| {
            let module = PyModule::new(py, "rk_test_panic_module").unwrap();
            module
                .add_function(wrap_pyfunction!(__test_only_trigger_panic, &module).unwrap())
                .unwrap();
            let locals = pyo3::types::PyDict::new(py);
            locals.set_item("m", &module).unwrap();
            // Exercise the real user scenario: Python bytecode calls into Rust,
            // catches pyo3_runtime.PanicException inside Python, and continues.
            py.run(
                c"try:\n    m.__test_only_trigger_panic()\nexcept BaseException as e:\n    _caught_type = type(e).__name__\nelse:\n    _caught_type = 'NO_EXCEPTION'\n",
                None,
                Some(&locals),
            )
            .expect("Python should catch PanicException without Rust aborting or resuming");
            let caught: String = locals
                .get_item("_caught_type")
                .unwrap()
                .unwrap()
                .extract()
                .unwrap();
            assert_eq!(caught, "PanicException");

            // The Python interpreter must still be fully functional afterwards.
            let answer: i32 = py.eval(c"6 * 7", None, None).unwrap().extract().unwrap();
            assert_eq!(answer, 42);
        });
    }
}
