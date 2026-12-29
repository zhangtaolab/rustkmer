//! PyFuzzyQuery thin wrapper over the shared fuzzy kernel and core `DatabaseReader`.

use crate::database::PyDatabase;
use pyo3::prelude::*;
use rustkmer::database::reader::DatabaseReader;
use rustkmer::fuzzy::query::PositionMutationConfig;
use rustkmer::fuzzy::{FuzzyQuery, FuzzyQueryResultData, MatchType};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

/// Individual fuzzy match result
#[pyclass]
#[derive(Clone, Debug)]
pub struct PyFuzzyMatch {
    pub kmer: String,
    pub count: u64,
    pub distance: Option<usize>,
    pub match_type: String,
    pub mutation_positions: Vec<usize>,
    pub effective_mutations: usize,
}

#[pymethods]
impl PyFuzzyMatch {
    #[getter]
    fn sequence(&self) -> &str {
        &self.kmer
    }

    #[getter]
    fn hamming_distance(&self) -> Option<usize> {
        self.distance
    }

    #[getter]
    fn effective_mutations(&self) -> usize {
        self.effective_mutations
    }

    #[getter]
    fn kmer(&self) -> &str {
        &self.kmer
    }

    #[getter]
    fn count(&self) -> u64 {
        self.count
    }

    #[getter]
    fn distance(&self) -> Option<usize> {
        self.distance
    }

    #[getter]
    fn mutation_positions(&self) -> Vec<usize> {
        self.mutation_positions.clone()
    }

    #[getter]
    fn match_type(&self) -> &str {
        &self.match_type
    }

    fn __repr__(&self) -> String {
        format!(
            "PyFuzzyMatch(kmer='{}', count={}, distance={:?}, mutation_positions={:?}, match_type='{}')",
            self.kmer, self.count, self.distance, self.mutation_positions, self.match_type
        )
    }
}

/// Complete fuzzy query result
#[pyclass]
#[derive(Clone)]
pub struct PyFuzzyResult {
    pub query_kmer: String,
    pub exact_match: Option<PyFuzzyMatch>,
    pub matches: Vec<PyFuzzyMatch>,
    pub total_matches: usize,
    pub total_count: u64,
    pub mutation_tolerance: u32,
    pub query_time_ms: u64,
    pub has_position_mutations: bool,
}

#[pymethods]
impl PyFuzzyResult {
    #[getter]
    fn query_kmer(&self) -> &str {
        &self.query_kmer
    }

    #[getter]
    fn exact_match(&self) -> Option<PyFuzzyMatch> {
        self.exact_match.clone()
    }

    #[getter]
    fn matches(&self) -> Vec<PyFuzzyMatch> {
        self.matches.clone()
    }

    #[getter]
    fn total_matches(&self) -> usize {
        self.total_matches
    }

    #[getter]
    fn total_count(&self) -> u64 {
        self.total_count
    }

    #[getter]
    fn mutation_tolerance(&self) -> u32 {
        self.mutation_tolerance
    }

    #[getter]
    fn query_time_ms(&self) -> u64 {
        self.query_time_ms
    }

    #[getter]
    fn has_position_mutations(&self) -> bool {
        self.has_position_mutations
    }

    fn get_matches_by_distance(&self, distance: u32) -> Vec<PyFuzzyMatch> {
        self.matches
            .iter()
            .filter(|m| m.distance == Some(distance as usize))
            .cloned()
            .collect()
    }

    fn get_top_matches(&self, limit: usize) -> Vec<PyFuzzyMatch> {
        let mut matches = self.matches.clone();
        matches.sort_by_key(|b| std::cmp::Reverse(b.count));
        matches.into_iter().take(limit).collect()
    }

    fn __repr__(&self) -> String {
        format!(
            "PyFuzzyResult(query='{}', total_matches={}, mutation_tolerance={}, query_time_ms={})",
            self.query_kmer, self.total_matches, self.mutation_tolerance, self.query_time_ms
        )
    }

    fn to_json(&self) -> PyResult<String> {
        fn match_val(m: &PyFuzzyMatch) -> serde_json::Value {
            serde_json::json!({
                "kmer": m.kmer,
                "count": m.count,
                "distance": m.distance,
                "match_type": m.match_type,
                "mutation_positions": m.mutation_positions,
            })
        }
        let exact_json = self
            .exact_match
            .as_ref()
            .map(match_val)
            .unwrap_or(serde_json::Value::Null);
        let matches_json: Vec<serde_json::Value> = self.matches.iter().map(match_val).collect();
        Ok(serde_json::json!({
            "query_kmer": self.query_kmer,
            "exact_match": exact_json,
            "matches": matches_json,
            "total_matches": self.total_matches,
            "total_count": self.total_count,
            "mutation_tolerance": self.mutation_tolerance,
            "query_time_ms": self.query_time_ms,
            "has_position_mutations": self.has_position_mutations,
        })
        .to_string())
    }

    fn to_csv(&self) -> PyResult<String> {
        let mut csv = String::from("kmer,count,distance,match_type,mutation_positions\n");
        if let Some(exact) = &self.exact_match {
            csv.push_str(&format!(
                "{},{},{},{},\"{:?}\"\n",
                exact.kmer,
                exact.count,
                exact.distance.unwrap_or(0),
                exact.match_type,
                exact.mutation_positions
            ));
        }
        for m in &self.matches {
            if m.match_type == "exact"
                && self.exact_match.as_ref().map(|e| e.kmer.as_str()) == Some(m.kmer.as_str())
            {
                continue;
            }
            csv.push_str(&format!(
                "{},{},{},{},\"{:?}\"\n",
                m.kmer,
                m.count,
                m.distance.unwrap_or(0),
                m.match_type,
                m.mutation_positions
            ));
        }
        csv.push_str(&format!(
            "# query_kmer={}\n# total_matches={}\n# mutation_tolerance={}\n# query_time_ms={}\n# has_position_mutations={}\n",
            self.query_kmer, self.total_matches, self.mutation_tolerance, self.query_time_ms, self.has_position_mutations
        ));
        Ok(csv)
    }

    fn to_tsv(&self) -> PyResult<String> {
        let mut tsv = String::from("kmer\tcount\tdistance\tmatch_type\tmutation_positions\n");
        if let Some(exact) = &self.exact_match {
            tsv.push_str(&format!(
                "{}\t{}\t{}\t{}\t{:?}\n",
                exact.kmer,
                exact.count,
                exact.distance.unwrap_or(0),
                exact.match_type,
                exact.mutation_positions
            ));
        }
        for m in &self.matches {
            if m.match_type == "exact"
                && self.exact_match.as_ref().map(|e| e.kmer.as_str()) == Some(m.kmer.as_str())
            {
                continue;
            }
            tsv.push_str(&format!(
                "{}\t{}\t{}\t{}\t{:?}\n",
                m.kmer,
                m.count,
                m.distance.unwrap_or(0),
                m.match_type,
                m.mutation_positions
            ));
        }
        tsv.push_str(&format!(
            "# query_kmer={}\n# total_matches={}\n# mutation_tolerance={}\n# query_time_ms={}\n# has_position_mutations={}\n",
            self.query_kmer, self.total_matches, self.mutation_tolerance, self.query_time_ms, self.has_position_mutations
        ));
        Ok(tsv)
    }
}

/// Convert core `FuzzyQueryResultData` into Python result type (shared by `PyFuzzyQuery`
/// and `PyDatabase.query_fuzzy`). `total_matches` is unique matched key count; `total_count`
/// is the database count sum.
pub(crate) fn fuzzy_data_to_py(
    query_upper: &str,
    result: FuzzyQueryResultData,
    max_results: Option<usize>,
    query_time_ms: u64,
    mutation_tolerance: u32,
    has_position_mutations: bool,
) -> PyFuzzyResult {
    let q_bytes = query_upper.as_bytes();
    let mut py_matches: Vec<PyFuzzyMatch> = result
        .individual_matches
        .into_iter()
        .map(|km| {
            let match_type = match km.match_type {
                MatchType::Exact => "exact",
                MatchType::Wildcard => "wildcard",
                MatchType::Substitution => "substitution",
            }
            .to_string();
            let mutation_positions: Vec<usize> = km
                .sequence
                .as_bytes()
                .iter()
                .zip(q_bytes.iter())
                .enumerate()
                .filter(|(_, (s, q))| **q != b'N' && s != q)
                .map(|(i, _)| i)
                .collect();
            PyFuzzyMatch {
                kmer: km.sequence,
                count: km.count,
                distance: km.hamming_distance,
                match_type,
                mutation_positions,
                effective_mutations: km.effective_mutations,
            }
        })
        .collect();

    let exact_match = if !query_upper.contains('N') {
        py_matches.iter().find(|m| m.kmer == query_upper).cloned()
    } else {
        None
    };

    let total_matches = py_matches.len();
    let total_count = result.total_count;
    if let Some(limit) = max_results {
        py_matches.truncate(limit);
    }

    PyFuzzyResult {
        query_kmer: query_upper.to_string(),
        exact_match,
        matches: py_matches,
        total_matches,
        total_count,
        mutation_tolerance,
        query_time_ms,
        has_position_mutations,
    }
}

/// High-performance fuzzy k-mer query for Python.
#[pyclass]
pub struct PyFuzzyQuery {
    reader: Arc<DatabaseReader>,
    database_path: String,
    kmer_size: usize,
}

// Private Rust implementation outside `#[pymethods]` (not exposed in Python `dir()`).
impl PyFuzzyQuery {
    fn run_query(
        &self,
        py: Python<'_>,
        pattern: &str,
        max_mutations: u32,
        position_mutations: &str,
        max_results: Option<usize>,
    ) -> PyResult<PyFuzzyResult> {
        let parsed_config = if !position_mutations.trim().is_empty() {
            Some(
                PositionMutationConfig::parse(position_mutations).map_err(|e| {
                    PyErr::new::<pyo3::exceptions::PyValueError, _>(format!(
                        "Invalid position mutation configuration: {}",
                        e
                    ))
                })?,
            )
        } else {
            None
        };

        let pattern_upper = pattern.to_ascii_uppercase();
        if pattern_upper.len() != self.kmer_size {
            return Err(PyErr::new::<pyo3::exceptions::PyValueError, _>(format!(
                "Pattern length {} does not match database k-mer size {}",
                pattern_upper.len(),
                self.kmer_size
            )));
        }
        if !pattern_upper
            .chars()
            .all(|c| matches!(c, 'A' | 'T' | 'C' | 'G' | 'N'))
        {
            return Err(PyErr::new::<pyo3::exceptions::PyValueError, _>(
                "Pattern contains invalid characters (only A,T,C,G,N allowed)".to_string(),
            ));
        }

        let max_variants = Some(1_000_000usize);
        let query = if let Some(ref config) = parsed_config {
            FuzzyQuery::with_position_mutations(
                &pattern_upper,
                self.kmer_size,
                max_mutations as usize,
                max_variants,
                false,
                1000,
                Some(config.clone()),
            )
        } else {
            FuzzyQuery::with_params(
                &pattern_upper,
                self.kmer_size,
                max_mutations as usize,
                max_variants,
                false,
                1000,
            )
        };

        let reader = self.reader.clone();
        let (data, ms) = py
            .detach(move || {
                let start = Instant::now();
                let data = reader.fuzzy_query(&query).map_err(|e| e.to_string())?;
                let ms = start.elapsed().as_millis() as u64;
                Ok((data, ms))
            })
            .map_err(|e: String| {
                PyErr::new::<pyo3::exceptions::PyValueError, _>(format!("Fuzzy query failed: {}", e))
            })?;
        Ok(fuzzy_data_to_py(
            &pattern_upper,
            data,
            max_results,
            ms,
            max_mutations,
            parsed_config.is_some(),
        ))
    }
}

#[pymethods]
impl PyFuzzyQuery {
    /// Create from a `PyDatabase`, a path `str`, or `os.PathLike`.
    #[new]
    fn new(py: Python<'_>, source: &Bound<'_, pyo3::types::PyAny>) -> PyResult<Self> {
        if let Ok(db_ref) = source.extract::<pyo3::PyRef<'_, PyDatabase>>() {
            let kmer_size = db_ref.header.kmer_size as usize;
            return Ok(Self {
                reader: db_ref.shared_reader(),
                database_path: db_ref.path.clone(),
                kmer_size,
            });
        }
        if let Ok(pb) = source.extract::<PathBuf>() {
            let pb_open = pb.clone();
            let reader = py
                .detach(move || DatabaseReader::open(&pb_open, true).map_err(|e| e.to_string()))
                .map_err(|e: String| {
                    PyErr::new::<pyo3::exceptions::PyValueError, _>(format!(
                        "Failed to load database for fuzzy queries: {}",
                        e
                    ))
                })?;
            let kmer_size = reader.kmer_size();
            return Ok(Self {
                reader: Arc::new(reader),
                database_path: pb.to_string_lossy().into_owned(),
                kmer_size,
            });
        }
        Err(PyErr::new::<pyo3::exceptions::PyTypeError, _>(
            "PyFuzzyQuery expects a PyDatabase, str path, or os.PathLike",
        ))
    }

    #[pyo3(signature = (pattern, max_mutations=0, max_results=None))]
    fn fuzzy_query(
        &self,
        py: Python<'_>,
        pattern: &Bound<'_, pyo3::types::PyString>,
        max_mutations: u32,
        max_results: Option<usize>,
    ) -> PyResult<PyFuzzyResult> {
        self.run_query(py, &pattern.to_string_lossy(), max_mutations, "", max_results)
    }

    #[pyo3(signature = (pattern, max_mutations, position_mutations, max_results=None))]
    fn fuzzy_query_with_position_mutations(
        &self,
        py: Python<'_>,
        pattern: &Bound<'_, pyo3::types::PyString>,
        max_mutations: u32,
        position_mutations: &str,
        max_results: Option<usize>,
    ) -> PyResult<PyFuzzyResult> {
        self.run_query(
            py,
            &pattern.to_string_lossy(),
            max_mutations,
            position_mutations,
            max_results,
        )
    }

    #[pyo3(signature = (pattern, max_mutations=0, max_results=None))]
    fn query_fuzzy(
        &self,
        py: Python<'_>,
        pattern: &Bound<'_, pyo3::types::PyString>,
        max_mutations: u32,
        max_results: Option<usize>,
    ) -> PyResult<PyFuzzyResult> {
        self.run_query(py, &pattern.to_string_lossy(), max_mutations, "", max_results)
    }

    #[pyo3(signature = (pattern, max_mutations, position_mutations, max_results=None))]
    fn query_fuzzy_position(
        &self,
        py: Python<'_>,
        pattern: &Bound<'_, pyo3::types::PyString>,
        max_mutations: u32,
        position_mutations: &str,
        max_results: Option<usize>,
    ) -> PyResult<PyFuzzyResult> {
        self.run_query(
            py,
            &pattern.to_string_lossy(),
            max_mutations,
            position_mutations,
            max_results,
        )
    }

    #[getter]
    fn kmer_size(&self) -> usize {
        self.kmer_size
    }

    fn __repr__(&self) -> String {
        format!(
            "PyFuzzyQuery(database='{}', kmer_size={})",
            self.database_path, self.kmer_size
        )
    }
}
