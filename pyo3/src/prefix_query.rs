//! Prefix query Python bindings over the unified core `DatabaseReader`.

use pyo3::prelude::*;
use rustkmer::database::reader::DatabaseReader;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

fn py_invalid_str(msg: String) -> PyErr {
    PyErr::new::<pyo3::exceptions::PyValueError, _>(msg)
}

/// Prefix query result with performance metrics (`results` values are int counts).
#[pyclass]
pub struct PyPrefixQueryMetrics {
    pub results: HashMap<String, u64>,
    pub execution_time_ms: u64,
    pub start_index: usize,
    pub end_index: usize,
    pub block_size: usize,
    pub total_matches: usize,
}

#[pymethods]
impl PyPrefixQueryMetrics {
    #[getter]
    fn results(&self) -> HashMap<String, u64> {
        self.results.clone()
    }

    #[getter]
    fn execution_time_ms(&self) -> u64 {
        self.execution_time_ms
    }

    #[getter]
    fn total_matches(&self) -> usize {
        self.total_matches
    }

    #[getter]
    fn start_index(&self) -> usize {
        self.start_index
    }

    #[getter]
    fn end_index(&self) -> usize {
        self.end_index
    }

    #[getter]
    fn block_size(&self) -> usize {
        self.block_size
    }

    fn __repr__(&self) -> String {
        format!(
            "PyPrefixQueryMetrics(matches={}, time={}ms, block=[{},{})",
            self.total_matches, self.execution_time_ms, self.start_index, self.end_index
        )
    }
}

/// Prefix query helper for Python.
#[pyclass]
pub struct PyPrefixQuery {
    pub(crate) database_path: String,
    pub(crate) reader: Arc<DatabaseReader>,
    pub(crate) kmer_size: usize,
}

// Private Rust helpers outside `#[pymethods]`.
impl PyPrefixQuery {
    pub(crate) fn prefix_map(&self, py: Python<'_>, prefix: &str) -> PyResult<HashMap<String, u64>> {
        if prefix.trim().is_empty() {
            return Ok(HashMap::new());
        }
        let reader = self.reader.clone();
        let p = prefix.to_owned();
        py.detach(move || {
            reader
                .query_prefix(&p)
                .map(|r| r.matches.into_iter().collect())
                .map_err(|e| e.to_string())
        })
        .map_err(py_invalid_str)
    }

    fn hybrid_map(&self, py: Python<'_>, pattern: &str) -> PyResult<HashMap<String, u64>> {
        if pattern.trim().is_empty() {
            return Err(PyErr::new::<pyo3::exceptions::PyValueError, _>(
                "Pattern cannot be empty",
            ));
        }
        let reader = self.reader.clone();
        let pat = pattern.to_owned();
        py.detach(move || {
            reader
                .query_pattern(&pat)
                .map(|m| m.into_iter().collect())
                .map_err(|e| e.to_string())
        })
        .map_err(py_invalid_str)
    }

    fn metrics_from(
        results: HashMap<String, u64>,
        elapsed_ms: u64,
        start_index: usize,
        end_index: usize,
    ) -> PyPrefixQueryMetrics {
        let total_matches = results.len();
        PyPrefixQueryMetrics {
            results,
            execution_time_ms: elapsed_ms,
            start_index,
            end_index: end_index.max(start_index),
            block_size: end_index.saturating_sub(start_index),
            total_matches,
        }
    }

    fn prefix_metrics_for(&self, py: Python<'_>, prefix: &str) -> PyResult<PyPrefixQueryMetrics> {
        if prefix.trim().is_empty() {
            return Ok(Self::metrics_from(HashMap::new(), 0, 0, 0));
        }
        let reader = self.reader.clone();
        let p = prefix.to_owned();
        let (map, ms, start_index, end_index) = py
            .detach(move || {
                let t = Instant::now();
                let res = reader.query_prefix(&p).map_err(|e| e.to_string())?;
                let ms = t.elapsed().as_millis() as u64;
                let map = res.matches.into_iter().collect();
                Ok((map, ms, res.start_index, res.end_index))
            })
            .map_err(py_invalid_str)?;
        Ok(Self::metrics_from(map, ms, start_index, end_index))
    }

    fn hybrid_metrics_for(&self, py: Python<'_>, pattern: &str) -> PyResult<PyPrefixQueryMetrics> {
        let reader = self.reader.clone();
        let pat = pattern.to_owned();
        let (pairs, ms) = py
            .detach(move || {
                let t = Instant::now();
                let pairs: HashMap<String, u64> = reader
                    .query_pattern(&pat)
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .collect();
                let ms = t.elapsed().as_millis() as u64;
                Ok((pairs, ms))
            })
            .map_err(py_invalid_str)?;
        let len = pairs.len();
        Ok(Self::metrics_from(pairs, ms, 0, len))
    }

    fn open_reader(py: Python<'_>, database_path: PathBuf) -> PyResult<Self> {
        let pb = database_path.clone();
        let reader = py
            .detach(move || DatabaseReader::open(&pb, true).map_err(|e| e.to_string()))
            .map_err(py_invalid_str)?;
        let kmer_size = reader.kmer_size();
        Ok(Self {
            database_path: database_path.to_string_lossy().into_owned(),
            reader: Arc::new(reader),
            kmer_size,
        })
    }
}

#[pymethods]
impl PyPrefixQuery {
    #[new]
    fn new(py: Python<'_>, database_path: PathBuf) -> PyResult<Self> {
        Self::open_reader(py, database_path)
    }

    #[pyo3(signature = (prefix))]
    fn query_prefix(&self, py: Python<'_>, prefix: &str) -> PyResult<HashMap<String, u64>> {
        self.prefix_map(py, prefix)
    }

    #[pyo3(signature = (pattern))]
    fn query_hybrid(&self, py: Python<'_>, pattern: &str) -> PyResult<HashMap<String, u64>> {
        self.hybrid_map(py, pattern)
    }

    #[pyo3(signature = (pattern))]
    fn parse_pattern(&self, pattern: &str) -> PyResult<HashMap<String, String>> {
        let parsed = rustkmer::database::prefix_query_optimized::parse_hybrid_pattern(
            &pattern.to_ascii_uppercase(),
        )
        .map_err(|e| {
            PyErr::new::<pyo3::exceptions::PyValueError, _>(format!(
                "Pattern parsing failed: {}",
                e
            ))
        })?;
        let mut info = HashMap::new();
        info.insert("prefix".to_string(), parsed.prefix);
        info.insert("suffix".to_string(), parsed.suffix);
        info.insert("n_count".to_string(), parsed.n_count.to_string());
        info.insert("total_length".to_string(), parsed.total_length.to_string());
        info.insert(
            "n_positions".to_string(),
            format!("{:?}", parsed.n_positions),
        );
        Ok(info)
    }

    fn database_info(&self) -> HashMap<String, String> {
        let mut info = HashMap::new();
        info.insert("database_path".to_string(), self.database_path.clone());
        info.insert("kmer_size".to_string(), self.kmer_size.to_string());
        info.insert("is_loaded".to_string(), "true".to_string());
        info
    }

    fn is_loaded(&self) -> bool {
        true
    }

    fn kmer_size(&self) -> usize {
        self.kmer_size
    }

    fn __repr__(&self) -> String {
        format!(
            "PyPrefixQuery(database='{}', kmer_size={}, loaded=true)",
            self.database_path, self.kmer_size
        )
    }
}

/// Extended prefix query with detailed metrics
#[pyclass]
pub struct PyExtendedPrefixQuery {
    query_engine: PyPrefixQuery,
}

#[pymethods]
impl PyExtendedPrefixQuery {
    #[new]
    fn new(py: Python<'_>, database_path: PathBuf) -> PyResult<Self> {
        Ok(Self {
            query_engine: PyPrefixQuery::open_reader(py, database_path)?,
        })
    }

    #[pyo3(signature = (prefix))]
    fn query_with_metrics(&self, py: Python<'_>, prefix: &str) -> PyResult<PyPrefixQueryMetrics> {
        self.query_engine.prefix_metrics_for(py, prefix)
    }

    #[pyo3(signature = (pattern))]
    fn query_hybrid_with_metrics(&self, py: Python<'_>, pattern: &str) -> PyResult<PyPrefixQueryMetrics> {
        self.query_engine.hybrid_metrics_for(py, pattern)
    }

    #[pyo3(signature = (prefix))]
    fn query_with_metrics_string(&self, py: Python<'_>, prefix: &str) -> PyResult<PyPrefixQueryMetrics> {
        self.query_engine.prefix_metrics_for(py, prefix)
    }

    #[pyo3(signature = (prefixes))]
    fn batch_query(
        &self,
        py: Python<'_>,
        prefixes: Vec<String>,
    ) -> PyResult<HashMap<String, PyPrefixQueryMetrics>> {
        self.query_prefix_batch_metrics(py, prefixes)
    }

    #[pyo3(signature = (prefix))]
    fn query_prefix_metrics(&self, py: Python<'_>, prefix: &str) -> PyResult<PyPrefixQueryMetrics> {
        self.query_engine.prefix_metrics_for(py, prefix)
    }

    #[pyo3(signature = (pattern))]
    fn query_hybrid_metrics(&self, py: Python<'_>, pattern: &str) -> PyResult<PyPrefixQueryMetrics> {
        self.query_engine.hybrid_metrics_for(py, pattern)
    }

    #[pyo3(signature = (prefix))]
    fn query_prefix_metrics_string(&self, py: Python<'_>, prefix: &str) -> PyResult<PyPrefixQueryMetrics> {
        self.query_engine.prefix_metrics_for(py, prefix)
    }

    #[pyo3(signature = (prefixes))]
    fn query_prefix_batch_metrics(
        &self,
        py: Python<'_>,
        prefixes: Vec<String>,
    ) -> PyResult<HashMap<String, PyPrefixQueryMetrics>> {
        let mut out = HashMap::with_capacity(prefixes.len());
        for p in prefixes {
            let m = self.query_engine.prefix_metrics_for(py, &p)?;
            out.insert(p, m);
        }
        Ok(out)
    }

    fn __repr__(&self) -> String {
        format!(
            "PyExtendedPrefixQuery(database='{}', kmer_size={})",
            self.query_engine.database_path, self.query_engine.kmer_size
        )
    }
}
