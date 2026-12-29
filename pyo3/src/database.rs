//! `PyDatabase` thin Python wrapper over the unified core `DatabaseReader`.
//!
//! All `LoadMode`s (`Preload`, `MemoryMapped`, `Lazy`) delegate exact, batch,
//! prefix, fuzzy, dump, stats and export operations to one shared core reader
//! (`Arc<DatabaseReader>`) — no private `BTreeMap`/`Vec`/`RKDatabase` divergent copies,
//! no hex key formatting, and no `*_impl`/`test_method` exported to Python.

use pyo3::prelude::*;
use pyo3::types::{PyList, PyModule};
use rustkmer::database::format::{DatabaseHeader, RKDatabase};
use rustkmer::database::reader::{DatabaseReader, ReaderPrefixResult};
use rustkmer::database::MergeConfig;
use rustkmer::fuzzy::FuzzyQuery;
use rustkmer::kmer::encoding::decode_kmer_u128;
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use crate::fuzzy_query::{fuzzy_data_to_py, PyFuzzyResult};

/// Database loading modes (memory residency strategies over the same core reader).
#[pyclass(eq, eq_int, from_py_object)]
#[derive(Clone, PartialEq)]
pub enum LoadMode {
    /// Preload all k-mers into an in-memory map for fastest lookups.
    #[pyo3(name = "Preload")]
    Preload,
    /// Read directly from the OS-mapped database file.
    #[pyo3(name = "MemoryMapped")]
    MemoryMapped,
    /// On-demand access through the mapped pages (lowest upfront memory).
    #[pyo3(name = "Lazy")]
    Lazy,
}

/// Query result for k-mer lookups.
#[pyclass]
#[derive(Clone)]
pub struct PyQueryResult {
    pub kmer: String,
    pub count: u64,
    pub found: bool,
}

#[pymethods]
impl PyQueryResult {
    #[getter]
    fn kmer(&self) -> &str {
        &self.kmer
    }

    #[getter]
    fn count(&self) -> u64 {
        self.count
    }

    #[getter]
    fn found(&self) -> bool {
        self.found
    }

    fn __repr__(&self) -> String {
        format!(
            "PyQueryResult(kmer='{}', count={}, found={})",
            self.kmer, self.count, self.found
        )
    }

    fn to_json(&self) -> PyResult<String> {
        Ok(serde_json::json!({
            "kmer": self.kmer,
            "count": self.count,
            "found": self.found,
        })
        .to_string())
    }

    fn to_csv(&self) -> PyResult<String> {
        Ok(format!(
            "kmer,count,found\n{},{},{}\n",
            self.kmer, self.count, self.found
        ))
    }

    fn to_tsv(&self) -> PyResult<String> {
        Ok(format!(
            "kmer\tcount\tfound\n{}\t{}\t{}\n",
            self.kmer, self.count, self.found
        ))
    }

    fn to_dict(&self, py: Python<'_>) -> PyResult<Py<pyo3::types::PyAny>> {
        let dict = pyo3::types::PyDict::new(py);
        dict.set_item("kmer", &self.kmer)?;
        dict.set_item("count", self.count)?;
        dict.set_item("found", self.found)?;
        Ok(dict.into())
    }
}

/// Prefix query result with integer counts (`dict[str, int]`).
#[pyclass]
pub struct PyPrefixQueryResult {
    pub matches: HashMap<String, u64>,
    pub start_index: usize,
    pub end_index: usize,
    pub block_size: usize,
    pub is_sorted: bool,
    pub total_matches: usize,
    pub query_time_ms: u64,
}

#[pymethods]
impl PyPrefixQueryResult {
    #[getter]
    fn matches(&self) -> HashMap<String, u64> {
        self.matches.clone()
    }

    #[getter]
    fn total_matches(&self) -> usize {
        self.total_matches
    }

    #[getter]
    fn query_time_ms(&self) -> u64 {
        self.query_time_ms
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

    #[getter]
    fn is_sorted(&self) -> bool {
        self.is_sorted
    }

    fn __repr__(&self) -> String {
        format!(
            "PyPrefixQueryResult(matches={}, total_matches={}, query_time_ms={}ms, sorted={})",
            self.matches.len(),
            self.total_matches,
            self.query_time_ms,
            self.is_sorted
        )
    }

    fn to_json(&self) -> PyResult<String> {
        let mut pairs: Vec<_> = self.matches.iter().collect();
        pairs.sort_by_key(|(k, _)| *k);
        let arr: Vec<serde_json::Value> = pairs
            .into_iter()
            .map(|(k, v)| serde_json::json!([k, v]))
            .collect();
        Ok(serde_json::json!({
            "matches": arr,
            "total_matches": self.total_matches,
            "start_index": self.start_index,
            "end_index": self.end_index,
            "block_size": self.block_size,
            "is_sorted": self.is_sorted,
            "query_time_ms": self.query_time_ms,
        })
        .to_string())
    }

    fn to_csv(&self) -> PyResult<String> {
        let mut out = String::from("kmer,count\n");
        let mut pairs: Vec<_> = self.matches.iter().collect();
        pairs.sort_by_key(|(k, _)| *k);
        for (kmer, count) in pairs {
            out.push_str(&format!("{},{}\n", kmer, count));
        }
        out.push_str(&format!(
            "# total_matches={}\n# query_time_ms={}\n# start_index={}\n# end_index={}\n# block_size={}\n# is_sorted={}\n",
            self.total_matches,
            self.query_time_ms,
            self.start_index,
            self.end_index,
            self.block_size,
            self.is_sorted
        ));
        Ok(out)
    }

    fn to_tsv(&self) -> PyResult<String> {
        let mut out = String::from("kmer\tcount\n");
        let mut pairs: Vec<_> = self.matches.iter().collect();
        pairs.sort_by_key(|(k, _)| *k);
        for (kmer, count) in pairs {
            out.push_str(&format!("{}\t{}\n", kmer, count));
        }
        out.push_str(&format!(
            "# total_matches={}\n# query_time_ms={}\n# start_index={}\n# end_index={}\n# block_size={}\n# is_sorted={}\n",
            self.total_matches,
            self.query_time_ms,
            self.start_index,
            self.end_index,
            self.block_size,
            self.is_sorted
        ));
        Ok(out)
    }

    fn to_table(&self) -> PyResult<String> {
        let mut pairs: Vec<_> = self.matches.iter().collect();
        pairs.sort_by_key(|(k, _)| *k);
        let kmer_width = pairs.iter().map(|(k, _)| k.len()).max().unwrap_or(4).max(4);
        let count_width = pairs
            .iter()
            .map(|(_, v)| v.to_string().len())
            .max()
            .unwrap_or(5)
            .max(5);
        let mut table = String::new();
        let sep = format!(
            "+{}+{}+\n",
            "-".repeat(kmer_width + 2),
            "-".repeat(count_width + 2)
        );
        table.push_str(&sep);
        for (kmer, count) in pairs {
            table.push_str(&format!(
                "| {:<kmer_width$} | {:>count_width$} |\n",
                kmer, count
            ));
        }
        table.push_str(&sep);
        table.push_str(&format!(
            "Total matches: {}\nQuery time: {}ms\nMemory block: [{}, {}) size={}\nSorted: {}\n",
            self.total_matches,
            self.query_time_ms,
            self.start_index,
            self.end_index,
            self.block_size,
            self.is_sorted
        ));
        Ok(table)
    }
}

/// Database statistics with real file byte size.
#[pyclass]
pub struct PyDatabaseStats {
    pub kmer_size: usize,
    pub total_kmers: u64,
    pub unique_kmers: u64,
    pub file_size: u64,
    pub is_sorted: bool,
    pub canonical: bool,
}

#[pymethods]
impl PyDatabaseStats {
    #[getter]
    fn kmer_size(&self) -> usize {
        self.kmer_size
    }

    #[getter]
    fn total_kmers(&self) -> u64 {
        self.total_kmers
    }

    #[getter]
    fn unique_kmers(&self) -> u64 {
        self.unique_kmers
    }

    #[getter]
    fn file_size(&self) -> u64 {
        self.file_size
    }

    #[getter]
    fn is_sorted(&self) -> bool {
        self.is_sorted
    }

    #[getter]
    fn canonical(&self) -> bool {
        self.canonical
    }

    fn __repr__(&self) -> String {
        format!(
            "PyDatabaseStats(kmer_size={}, total_kmers={}, unique_kmers={}, file_size={}, is_sorted={}, canonical={})",
            self.kmer_size, self.total_kmers, self.unique_kmers, self.file_size, self.is_sorted, self.canonical
        )
    }

    fn to_json(&self) -> PyResult<String> {
        Ok(serde_json::json!({
            "kmer_size": self.kmer_size,
            "total_kmers": self.total_kmers,
            "unique_kmers": self.unique_kmers,
            "file_size": self.file_size,
            "is_sorted": self.is_sorted,
            "canonical": self.canonical,
        })
        .to_string())
    }

    fn to_csv(&self) -> PyResult<String> {
        Ok(format!(
            "metric,value\nkmer_size,{}\ntotal_kmers,{}\nunique_kmers,{}\nfile_size,{}\nis_sorted,{}\ncanonical,{}\n",
            self.kmer_size, self.total_kmers, self.unique_kmers, self.file_size, self.is_sorted, self.canonical
        ))
    }

    fn to_tsv(&self) -> PyResult<String> {
        Ok(format!(
            "metric\tvalue\nkmer_size\t{}\ntotal_kmers\t{}\nunique_kmers\t{}\nfile_size\t{}\nis_sorted\t{}\ncanonical\t{}\n",
            self.kmer_size, self.total_kmers, self.unique_kmers, self.file_size, self.is_sorted, self.canonical
        ))
    }
}

fn pattern_info_map(pattern: &str) -> PyResult<HashMap<String, String>> {
    let parsed = rustkmer::database::prefix_query_optimized::parse_hybrid_pattern(
        &pattern.to_ascii_uppercase(),
    )
    .map_err(|e| {
        PyErr::new::<pyo3::exceptions::PyValueError, _>(format!("Pattern parsing failed: {}", e))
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

fn py_invalid(e: rustkmer::error::ProcessingError) -> PyErr {
    PyErr::new::<pyo3::exceptions::PyValueError, _>(e.to_string())
}

fn py_invalid_str(msg: String) -> PyErr {
    PyErr::new::<pyo3::exceptions::PyValueError, _>(msg)
}

struct TempFileCleanup(Vec<PathBuf>);

impl Drop for TempFileCleanup {
    fn drop(&mut self) {
        for p in &self.0 {
            let _ = std::fs::remove_file(p);
        }
    }
}

fn is_v3_rkdb_file(path: &Path) -> Result<bool, String> {
    use std::io::Read;
    let mut f = File::open(path).map_err(|e| e.to_string())?;
    let mut head = [0u8; 6];
    match f.read_exact(&mut head) {
        Ok(()) => Ok(&head[0..4] == b"RKDB" && u16::from_le_bytes([head[4], head[5]]) == 3),
        Err(_) => Ok(false),
    }
}

fn run_py_merge(
    input_paths: &[PathBuf],
    output_path: &Path,
    config: &MergeConfig,
    format_version: Option<u8>,
) -> Result<(), String> {
    if format_version == Some(3) {
        use rustkmer::algebra::{execute_to_path, ExecConfig, Expr, NaryOp, OutputConfig};
        use rustkmer::io::atomic::OverwritePolicy;
        let args = input_paths.iter().map(Expr::db).collect();
        let expr = Expr::nary(NaryOp::Sum, args);
        let out_cfg = OutputConfig {
            format_version: Some(3),
            overwrite: OverwritePolicy::AllowOverwrite,
        };
        execute_to_path(
            &expr,
            output_path,
            &ExecConfig::default(),
            &out_cfg,
            "pyrustkmer-merge",
        )
        .map_err(|e| e.to_string())?;
        return Ok(());
    }

    static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut cleanup = TempFileCleanup(Vec::new());
    let mut effective_inputs = Vec::with_capacity(input_paths.len());
    for p in input_paths {
        if is_v3_rkdb_file(p)? {
            use rustkmer::database::format::RKDatabase;
            use rustkmer::database::format_v3::V3FileReader;
            use std::io::BufWriter;
            let reader = V3FileReader::open(p).map_err(|e| e.to_string())?;
            let mut pairs_u32 = Vec::new();
            reader
                .for_each_entry(|k, c| {
                    let cu = u32::try_from(c).map_err(|_| {
                        rustkmer::ProcessingError::overflow(
                            "v3 count exceeds u32 range for v2 merge output; pass format_version=3",
                        )
                    })?;
                    pairs_u32.push((k, cu));
                    Ok(())
                })
                .map_err(|e| e.to_string())?;
            let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let tmp_path = std::env::temp_dir().join(format!(
                "pyrustkmer-merge-v2in-{}-{}.rkdb",
                std::process::id(),
                seq
            ));
            cleanup.0.push(tmp_path.clone());
            let db = RKDatabase::from_sorted_kmer_pairs(
                pairs_u32,
                reader.header().kmer_size as u8,
                reader.header().is_canonical(),
            )
            .map_err(|e| e.to_string())?;
            let f = File::create(&tmp_path).map_err(|e| e.to_string())?;
            let mut bw = BufWriter::new(f);
            db.write_to(&mut bw).map_err(|e| e.to_string())?;
            use std::io::Write;
            bw.flush().map_err(|e| e.to_string())?;
            effective_inputs.push(tmp_path);
        } else {
            effective_inputs.push(p.clone());
        }
    }
    RKDatabase::merge_databases_to_path(&effective_inputs, config, output_path)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[derive(Clone, Copy)]
enum ExportKind {
    Tsv,
    Json,
    Csv,
}

fn py_export_str(msg: String) -> PyErr {
    if let Some(rest) = msg.strip_prefix("OPEN:") {
        PyErr::new::<pyo3::exceptions::PyPermissionError, _>(rest.to_owned())
    } else {
        PyErr::new::<pyo3::exceptions::PyRuntimeError, _>(msg)
    }
}

fn export_pairs_sync(
    reader: &DatabaseReader,
    start: u64,
    end: u64,
    k: usize,
    _total: u64,
    output_path: &Path,
    kind: ExportKind,
) -> Result<u64, String> {
    let output_file = File::create(output_path)
        .map_err(|e| format!("OPEN:Cannot create output file '{}': {}", output_path.display(), e))?;
    let mut writer = BufWriter::with_capacity(1024 * 1024, output_file);
    let mut exported: u64 = 0;
    if matches!(kind, ExportKind::Json) {
        writeln!(writer, "[").map_err(|e| format!("Failed to write to file: {}", e))?;
    } else if matches!(kind, ExportKind::Csv) {
        writeln!(writer, "kmer,count").map_err(|e| format!("Failed to write to file: {}", e))?;
    }
    for idx in start..end {
        let entry = reader.entry_at(idx).map_err(|e| e.to_string())?;
        let dna = decode_kmer_u128(entry.kmer, k);
        match kind {
            ExportKind::Tsv => {
                writeln!(writer, "{}\t{}", dna, entry.count)
            }
            ExportKind::Json => {
                let comma = if exported > 0 { "," } else { "" };
                writeln!(
                    writer,
                    "{}  {{\"kmer\": \"{}\", \"count\": {}}}",
                    comma, dna, entry.count
                )
            }
            ExportKind::Csv => writeln!(writer, "{},{}", dna, entry.count),
        }
        .map_err(|e| format!("Failed to write to file: {}", e))?;
        exported += 1;
    }
    if matches!(kind, ExportKind::Json) {
        writeln!(writer, "\n]").map_err(|e| format!("Failed to write to file: {}", e))?;
    }
    writer
        .flush()
        .map_err(|e| format!("Failed to flush output file: {}", e))?;
    Ok(exported)
}

/// High-performance k-mer database Python handle backed by a unified core reader.
#[pyclass]
pub struct PyDatabase {
    pub path: String,
    pub header: DatabaseHeader,
    pub load_mode: LoadMode,
    pub(crate) reader: Arc<DatabaseReader>,
}

// Internal Rust helpers — deliberately OUTSIDE `#[pymethods]` so Python `dir()`
// never exposes `*_impl` or helper names.
impl PyDatabase {
    pub(crate) fn shared_reader(&self) -> Arc<DatabaseReader> {
        self.reader.clone()
    }

    pub(crate) fn mode_str(&self) -> &'static str {
        match self.load_mode {
            LoadMode::Preload => "preload",
            LoadMode::MemoryMapped => "memory_mapped",
            LoadMode::Lazy => "lazy",
        }
    }

    fn page_bounds(&self, offset: usize, limit: Option<usize>) -> (u64, u64) {
        let total = self.header.total_kmers;
        let start = (offset as u64).min(total);
        let end = match limit {
            Some(l) => start.saturating_add(l as u64).min(total),
            None => total,
        };
        (start, end.max(start))
    }

    fn query_result_inner(reader: &DatabaseReader, kmer: &str) -> Result<PyQueryResult, String> {
        let count = reader.query_kmer(kmer).map_err(|e| e.to_string())?.unwrap_or(0);
        Ok(PyQueryResult {
            kmer: kmer.to_ascii_uppercase(),
            count,
            found: count > 0,
        })
    }

    fn prefix_result_inner(
        reader: &DatabaseReader,
        prefix: &str,
    ) -> Result<PyPrefixQueryResult, String> {
        let t = Instant::now();
        let ReaderPrefixResult {
            matches,
            start_index,
            end_index,
            block_size,
            is_sorted,
        } = reader.query_prefix(prefix).map_err(|e| e.to_string())?;
        let total_matches = matches.len();
        let map: HashMap<String, u64> = matches.into_iter().collect();
        Ok(PyPrefixQueryResult {
            matches: map,
            start_index,
            end_index,
            block_size,
            is_sorted,
            total_matches,
            query_time_ms: t.elapsed().as_millis() as u64,
        })
    }

    fn fuzzy_result_inner(
        reader: &DatabaseReader,
        k: usize,
        pattern: &str,
        max_mutations: u32,
    ) -> Result<PyFuzzyResult, String> {
        let query_upper = pattern.to_ascii_uppercase();
        if query_upper.len() != k {
            return Err(format!(
                "Pattern length {} does not match database k-mer size {}",
                query_upper.len(),
                k
            ));
        }
        if !query_upper
            .chars()
            .all(|c| matches!(c, 'A' | 'T' | 'C' | 'G' | 'N'))
        {
            return Err("Pattern contains invalid characters (only A,T,C,G,N allowed)".to_string());
        }
        let fq = FuzzyQuery::with_params(
            &query_upper,
            k,
            max_mutations as usize,
            Some(1_000_000),
            false,
            1000,
        );
        let t = Instant::now();
        let data = reader
            .fuzzy_query(&fq)
            .map_err(|e| format!("Fuzzy query failed: {}", e))?;
        let ms = t.elapsed().as_millis() as u64;
        Ok(fuzzy_data_to_py(
            &query_upper,
            data,
            None,
            ms,
            max_mutations,
            false,
        ))
    }

    fn dump_list(
        &self,
        limit: Option<usize>,
        offset: usize,
        py: Python<'_>,
    ) -> PyResult<Py<PyList>> {
        let (start, end) = self.page_bounds(offset, limit);
        let k = self.header.kmer_size as usize;
        let reader = self.reader.clone();
        let rows: Vec<(u128, u64)> = py
            .detach(move || {
                let mut out = Vec::with_capacity((end - start) as usize);
                for idx in start..end {
                    let entry = reader.entry_at(idx).map_err(|e| e.to_string())?;
                    out.push((entry.kmer, entry.count));
                }
                Ok(out)
            })
            .map_err(|msg: String| PyErr::new::<pyo3::exceptions::PyValueError, _>(msg))?;
        let py_list = PyList::empty(py);
        for (kmer, count) in rows {
            let item = PyQueryResult {
                kmer: decode_kmer_u128(kmer, k),
                count,
                found: count > 0,
            };
            py_list.append(Py::new(py, item)?)?;
        }
        Ok(py_list.unbind())
    }
}

#[pymethods]
impl PyDatabase {
    /// Open a `.rkdb` database. `path` accepts `str` or `os.PathLike`; default mode is `Preload`.
    #[new]
    #[pyo3(signature = (path, load_mode=LoadMode::Preload))]
    fn new(py: Python<'_>, path: PathBuf, load_mode: LoadMode) -> PyResult<Self> {
        if !path.exists() {
            return Err(PyErr::new::<pyo3::exceptions::PyFileNotFoundError, _>(
                format!("Database file not found: {}", path.display()),
            ));
        }
        let preload = matches!(load_mode, LoadMode::Preload);
        let path_buf = path.clone();
        let reader = py
            .detach(move || DatabaseReader::open(&path_buf, preload).map_err(|e| e.to_string()))
            .map_err(|e: String| {
                PyErr::new::<pyo3::exceptions::PyValueError, _>(format!("Failed to load database: {}", e))
            })?;
        let header = reader.header().clone();
        Ok(Self {
            path: path.to_string_lossy().into_owned(),
            header,
            load_mode,
            reader: Arc::new(reader),
        })
    }

    /// Deprecated no-op: emits a stderr deprecation warning and leaves load mode/results unchanged.
    fn force_lazy_mode(&self, py: Python<'_>) -> PyResult<()> {
        let warnings: Bound<'_, PyModule> = py.import("warnings")?;
        warnings.call_method1(
            "warn",
            ("force_lazy_mode() is deprecated and is a no-op; load_mode and query results are unchanged",),
        )?;
        Ok(())
    }

    #[pyo3(signature = (kmer))]
    fn query(&self, py: Python<'_>, kmer: &str) -> PyResult<PyQueryResult> {
        self.query_exact(py, kmer)
    }

    #[pyo3(signature = (kmers))]
    fn query_batch(&self, py: Python<'_>, kmers: Vec<String>) -> PyResult<HashMap<String, PyQueryResult>> {
        self.query_exact_batch(py, kmers)
    }

    fn get_stats(&self) -> PyDatabaseStats {
        PyDatabaseStats {
            kmer_size: self.header.kmer_size as usize,
            total_kmers: self.header.total_kmers,
            unique_kmers: self.header.unique_kmers,
            file_size: self.reader.file_size(),
            is_sorted: self.header.sorted,
            canonical: self.header.canonical,
        }
    }

    fn get_memory_usage(&self) -> HashMap<String, String> {
        let mut usage = HashMap::new();
        usage.insert("mode".to_string(), self.mode_str().to_string());
        usage.insert(
            "preloaded_map".to_string(),
            self.reader.is_preloaded().to_string(),
        );
        usage.insert("file_size".to_string(), self.reader.file_size().to_string());
        usage
    }

    fn database_info(&self) -> HashMap<String, String> {
        let mut info = HashMap::new();
        info.insert("database_path".to_string(), self.path.clone());
        info.insert("kmer_size".to_string(), self.header.kmer_size.to_string());
        info.insert("is_loaded".to_string(), "true".to_string());
        info.insert(
            "total_kmers".to_string(),
            self.header.total_kmers.to_string(),
        );
        info.insert(
            "unique_kmers".to_string(),
            self.header.unique_kmers.to_string(),
        );
        info.insert("load_mode".to_string(), self.mode_str().to_string());
        info
    }

    #[getter]
    fn kmer_size(&self) -> usize {
        self.header.kmer_size as usize
    }

    #[getter]
    fn path(&self) -> &str {
        &self.path
    }

    #[getter]
    fn load_mode(&self) -> LoadMode {
        self.load_mode.clone()
    }

    #[getter]
    fn is_loaded(&self) -> bool {
        true
    }

    #[getter]
    fn total_kmers(&self) -> u64 {
        self.header.total_kmers
    }

    #[getter]
    fn unique_kmers(&self) -> u64 {
        self.header.unique_kmers
    }

    #[getter]
    fn canonical(&self) -> bool {
        self.header.canonical
    }

    fn exists(&self, py: Python<'_>, kmer: &str) -> PyResult<bool> {
        Ok(self.query_exact(py, kmer)?.found)
    }

    #[pyo3(signature = (limit=None, offset=0))]
    fn get_all_kmers(
        &self,
        limit: Option<usize>,
        offset: usize,
        py: Python<'_>,
    ) -> PyResult<Py<PyList>> {
        self.dump_list(limit, offset, py)
    }

    #[pyo3(signature = (prefix))]
    fn extract_by_prefix(&self, py: Python<'_>, prefix: &str) -> PyResult<HashMap<String, u64>> {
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

    #[pyo3(signature = (pattern))]
    fn extract_by_pattern(&self, py: Python<'_>, pattern: &str) -> PyResult<HashMap<String, u64>> {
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

    #[pyo3(signature = (pattern))]
    fn parse_pattern(&self, pattern: &str) -> PyResult<HashMap<String, String>> {
        pattern_info_map(pattern)
    }

    #[pyo3(signature = (prefix))]
    fn query_prefix_optimized(&self, py: Python<'_>, prefix: &str) -> PyResult<PyPrefixQueryResult> {
        self.query_prefix(py, prefix)
    }

    #[pyo3(signature = (prefixes))]
    fn query_prefix_batch(&self, py: Python<'_>, prefixes: Vec<String>) -> PyResult<Vec<PyPrefixQueryResult>> {
        let reader = self.reader.clone();
        py.detach(move || -> Result<Vec<PyPrefixQueryResult>, String> {
            prefixes
                .iter()
                .map(|p| Self::prefix_result_inner(&reader, p))
                .collect()
        })
        .map_err(py_invalid_str)
    }

    #[pyo3(signature = (pattern))]
    fn query_hybrid(&self, py: Python<'_>, pattern: &str) -> PyResult<HashMap<String, u64>> {
        self.extract_by_pattern(py, pattern)
    }

    #[pyo3(signature = (patterns))]
    fn query_hybrid_batch(&self, py: Python<'_>, patterns: Vec<String>) -> PyResult<Vec<HashMap<String, u64>>> {
        let reader = self.reader.clone();
        py.detach(move || -> Result<Vec<HashMap<String, u64>>, String> {
            patterns
                .iter()
                .map(|p| {
                    reader
                        .query_pattern(p)
                        .map(|m| m.into_iter().collect())
                        .map_err(|e| e.to_string())
                })
                .collect()
        })
        .map_err(py_invalid_str)
    }

    fn parse_pattern_string(&self, pattern: &str) -> PyResult<HashMap<String, String>> {
        pattern_info_map(pattern)
    }

    #[pyo3(signature = (pattern, max_mutations=0))]
    fn fuzzy_query(&self, py: Python<'_>, pattern: &str, max_mutations: u32) -> PyResult<PyFuzzyResult> {
        self.query_fuzzy(py, pattern, max_mutations)
    }

    #[pyo3(signature = (kmer))]
    fn query_exact(&self, py: Python<'_>, kmer: &str) -> PyResult<PyQueryResult> {
        let reader = self.reader.clone();
        let kmer_owned = kmer.to_owned();
        py.detach(move || Self::query_result_inner(&reader, &kmer_owned))
            .map_err(py_invalid_str)
    }

    #[pyo3(signature = (kmers))]
    fn query_exact_batch(&self, py: Python<'_>, kmers: Vec<String>) -> PyResult<HashMap<String, PyQueryResult>> {
        let reader = self.reader.clone();
        py.detach(move || {
            let mut out = HashMap::with_capacity(kmers.len());
            for k in kmers {
                let r = Self::query_result_inner(&reader, &k)?;
                out.insert(k, r);
            }
            Ok(out)
        })
        .map_err(py_invalid_str)
    }

    #[pyo3(signature = (pattern, max_mutations=0))]
    fn query_fuzzy(&self, py: Python<'_>, pattern: &str, max_mutations: u32) -> PyResult<PyFuzzyResult> {
        let reader = self.reader.clone();
        let k = self.header.kmer_size as usize;
        let pat = pattern.to_owned();
        py.detach(move || Self::fuzzy_result_inner(&reader, k, &pat, max_mutations))
            .map_err(py_invalid_str)
    }

    #[pyo3(signature = (prefix))]
    fn query_prefix(&self, py: Python<'_>, prefix: &str) -> PyResult<PyPrefixQueryResult> {
        let reader = self.reader.clone();
        let p = prefix.to_owned();
        py.detach(move || Self::prefix_result_inner(&reader, &p))
            .map_err(py_invalid_str)
    }

    #[pyo3(signature = (limit=None, offset=0))]
    fn dump(&self, limit: Option<usize>, offset: usize, py: Python<'_>) -> PyResult<Py<PyList>> {
        self.dump_list(limit, offset, py)
    }

    fn __repr__(&self) -> String {
        format!(
            "PyDatabase(path='{}', kmer_size={}, total_kmers={}, load_mode='{}')",
            self.path,
            self.header.kmer_size,
            self.header.total_kmers,
            self.mode_str()
        )
    }

    /// Merge multiple `.rkdb` databases into one output database.
    ///
    /// Args:
    ///     databases: Input database file paths.
    ///     output: Output `.rkdb` file path.
    ///     max_memory: Optional memory budget string (e.g. "512MB", "2GB").
    ///     merge_mode: Merge routing mode — "auto", "memory" or "streaming".
    ///
    /// Raises:
    ///     ValueError: On empty input list, invalid merge_mode or invalid max_memory.
    ///     FileNotFoundError: If an input database file does not exist.
    ///     RuntimeError: If the underlying merge or output write fails.
    #[staticmethod]
    #[pyo3(signature = (databases, output, *, max_memory=None, merge_mode="auto".to_string(), format_version=None))]
    fn merge(
        py: Python<'_>,
        databases: Vec<String>,
        output: String,
        max_memory: Option<String>,
        merge_mode: String,
        format_version: Option<u8>,
    ) -> PyResult<()> {
        if let Some(v) = format_version {
            if v != 2 && v != 3 {
                return Err(PyErr::new::<pyo3::exceptions::PyValueError, _>(format!(
                    "format_version must be 2 or 3, got {}",
                    v
                )));
            }
        }
        use std::path::PathBuf as Pb;

        if databases.is_empty() {
            return Err(PyErr::new::<pyo3::exceptions::PyValueError, _>(
                "databases list cannot be empty",
            ));
        }
        for db_path in &databases {
            if !Path::new(db_path).exists() {
                return Err(PyErr::new::<pyo3::exceptions::PyFileNotFoundError, _>(
                    format!("Database file not found: {}", db_path),
                ));
            }
        }

        const VALID_MERGE_MODES: [&str; 3] = ["auto", "memory", "streaming"];
        if !VALID_MERGE_MODES.contains(&merge_mode.as_str()) {
            return Err(PyErr::new::<pyo3::exceptions::PyValueError, _>(format!(
                "Invalid merge_mode: {}. Must be one of: auto, memory, streaming",
                merge_mode
            )));
        }

        let parsed_max_memory = match max_memory.as_deref() {
            None => None,
            Some(size_str) => Some(
                rustkmer::cli::commands::merge::parse_memory_size(size_str).map_err(|e| {
                    PyErr::new::<pyo3::exceptions::PyValueError, _>(format!(
                        "Invalid max_memory: {}. {}",
                        size_str, e
                    ))
                })?,
            ),
        };

        let input_paths: Vec<Pb> = databases.into_iter().map(Pb::from).collect();
        let defaults = MergeConfig::default();
        let config = MergeConfig {
            max_memory_usage: parsed_max_memory.unwrap_or(defaults.max_memory_usage),
            merge_mode,
            ..defaults
        };
        let output_path = PathBuf::from(output);
        py.detach(move || run_py_merge(&input_paths, &output_path, &config, format_version))
        .map_err(|e: String| {
            PyErr::new::<pyo3::exceptions::PyRuntimeError, _>(format!(
                "Merge operation failed: {}",
                e
            ))
        })?;
        Ok(())
    }

    #[pyo3(signature = (output_path, limit=None, offset=0, progress_callback=None))]
    fn export_to_file(
        &self,
        py: Python<'_>,
        output_path: PathBuf,
        limit: Option<usize>,
        offset: usize,
        progress_callback: Option<Py<pyo3::types::PyAny>>,
    ) -> PyResult<u64> {
        if progress_callback.is_none() {
            let reader = self.reader.clone();
            let total = self.header.total_kmers;
            let k = self.header.kmer_size as usize;
            let (start, end) = self.page_bounds(offset, limit);
            let path_buf = output_path.clone();
            return py
                .detach(move || export_pairs_sync(&reader, start, end, k, total, &path_buf, ExportKind::Tsv))
                .map_err(py_export_str);
        }
        let output_file = File::create(&output_path).map_err(|e| {
            PyErr::new::<pyo3::exceptions::PyPermissionError, _>(format!(
                "Cannot create output file '{}': {}",
                output_path.display(),
                e
            ))
        })?;
        let mut writer = BufWriter::with_capacity(1024 * 1024, output_file);
        let (start, end) = self.page_bounds(offset, limit);
        let k = self.header.kmer_size as usize;
        let total = self.header.total_kmers;
        let mut exported: u64 = 0;

        for idx in start..end {
            let entry = self.reader.entry_at(idx).map_err(py_invalid)?;
            let dna = decode_kmer_u128(entry.kmer, k);
            writeln!(writer, "{}\t{}", dna, entry.count).map_err(|e| {
                PyErr::new::<pyo3::exceptions::PyRuntimeError, _>(format!(
                    "Failed to write to file: {}",
                    e
                ))
            })?;
            exported += 1;
            if let Some(cb) = &progress_callback {
                cb.call1(py, (exported, total))?;
            }
        }
        writer.flush().map_err(|e| {
            PyErr::new::<pyo3::exceptions::PyRuntimeError, _>(format!(
                "Failed to flush output file: {}",
                e
            ))
        })?;
        Ok(exported)
    }

    #[pyo3(signature = (output_path, limit=None, offset=0, progress_callback=None))]
    fn export_to_json(
        &self,
        py: Python<'_>,
        output_path: PathBuf,
        limit: Option<usize>,
        offset: usize,
        progress_callback: Option<Py<pyo3::types::PyAny>>,
    ) -> PyResult<u64> {
        if progress_callback.is_none() {
            let reader = self.reader.clone();
            let total = self.header.total_kmers;
            let k = self.header.kmer_size as usize;
            let (start, end) = self.page_bounds(offset, limit);
            let path_buf = output_path.clone();
            return py
                .detach(move || export_pairs_sync(&reader, start, end, k, total, &path_buf, ExportKind::Json))
                .map_err(py_export_str);
        }
        let output_file = File::create(&output_path).map_err(|e| {
            PyErr::new::<pyo3::exceptions::PyPermissionError, _>(format!(
                "Cannot create output file '{}': {}",
                output_path.display(),
                e
            ))
        })?;
        let mut writer = BufWriter::with_capacity(1024 * 1024, output_file);
        let (start, end) = self.page_bounds(offset, limit);
        let k = self.header.kmer_size as usize;
        let total = self.header.total_kmers;
        let mut exported: u64 = 0;

        writeln!(writer, "[").map_err(|e| {
            PyErr::new::<pyo3::exceptions::PyRuntimeError, _>(format!(
                "Failed to write to file: {}",
                e
            ))
        })?;
        for idx in start..end {
            let entry = self.reader.entry_at(idx).map_err(py_invalid)?;
            let dna = decode_kmer_u128(entry.kmer, k);
            let comma = if exported > 0 { "," } else { "" };
            writeln!(
                writer,
                "{}  {{\"kmer\": \"{}\", \"count\": {}}}",
                comma, dna, entry.count
            )
            .map_err(|e| {
                PyErr::new::<pyo3::exceptions::PyRuntimeError, _>(format!(
                    "Failed to write to file: {}",
                    e
                ))
            })?;
            exported += 1;
            if let Some(cb) = &progress_callback {
                cb.call1(py, (exported, total))?;
            }
        }
        writeln!(writer, "\n]").map_err(|e| {
            PyErr::new::<pyo3::exceptions::PyRuntimeError, _>(format!(
                "Failed to write to file: {}",
                e
            ))
        })?;
        writer.flush().map_err(|e| {
            PyErr::new::<pyo3::exceptions::PyRuntimeError, _>(format!(
                "Failed to flush output file: {}",
                e
            ))
        })?;
        Ok(exported)
    }

    #[pyo3(signature = (output_path, limit=None, offset=0, progress_callback=None))]
    fn export_to_csv(
        &self,
        py: Python<'_>,
        output_path: PathBuf,
        limit: Option<usize>,
        offset: usize,
        progress_callback: Option<Py<pyo3::types::PyAny>>,
    ) -> PyResult<u64> {
        if progress_callback.is_none() {
            let reader = self.reader.clone();
            let total = self.header.total_kmers;
            let k = self.header.kmer_size as usize;
            let (start, end) = self.page_bounds(offset, limit);
            let path_buf = output_path.clone();
            return py
                .detach(move || export_pairs_sync(&reader, start, end, k, total, &path_buf, ExportKind::Csv))
                .map_err(py_export_str);
        }
        let output_file = File::create(&output_path).map_err(|e| {
            PyErr::new::<pyo3::exceptions::PyPermissionError, _>(format!(
                "Cannot create output file '{}': {}",
                output_path.display(),
                e
            ))
        })?;
        let mut writer = BufWriter::with_capacity(1024 * 1024, output_file);
        let (start, end) = self.page_bounds(offset, limit);
        let k = self.header.kmer_size as usize;
        let total = self.header.total_kmers;
        let mut exported: u64 = 0;

        writeln!(writer, "kmer,count").map_err(|e| {
            PyErr::new::<pyo3::exceptions::PyRuntimeError, _>(format!(
                "Failed to write to file: {}",
                e
            ))
        })?;
        for idx in start..end {
            let entry = self.reader.entry_at(idx).map_err(py_invalid)?;
            let dna = decode_kmer_u128(entry.kmer, k);
            writeln!(writer, "{},{}", dna, entry.count).map_err(|e| {
                PyErr::new::<pyo3::exceptions::PyRuntimeError, _>(format!(
                    "Failed to write to file: {}",
                    e
                ))
            })?;
            exported += 1;
            if let Some(cb) = &progress_callback {
                cb.call1(py, (exported, total))?;
            }
        }
        writer.flush().map_err(|e| {
            PyErr::new::<pyo3::exceptions::PyRuntimeError, _>(format!(
                "Failed to flush output file: {}",
                e
            ))
        })?;
        Ok(exported)
    }

    #[pyo3(signature = (limit=None, offset=0))]
    fn export_all_kmers(
        &self,
        limit: Option<usize>,
        offset: usize,
        py: Python<'_>,
    ) -> PyResult<Py<PyList>> {
        self.dump_list(limit, offset, py)
    }
}
