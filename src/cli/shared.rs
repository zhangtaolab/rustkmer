//! Shared CLI helpers: usage errors, output precheck/atomic write, and
//! input/label resolution reused by `pan-matrix`, `collect`, and `overlap`.
//!
//! Extracted from `pan-matrix` so the pangenome commands share one contract for
//! input resolution, label disambiguation, and anti-overwrite output handling.

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::algebra::exec::open_leaf_pair_stream;
use crate::database::DbFormatArg;
use crate::error::{ProcessingError, ProcessingResult};
use crate::io::atomic::{AtomicFileWriter, OverwritePolicy};
use crate::kmer::encoding::reverse_complement_u128;
use crate::pan_matrix::KeyCollection;

/// Build a usage error (exit code 2, `USAGE_ERROR`).
pub(crate) fn usage_err(msg: impl Into<String>) -> anyhow::Error {
    ProcessingError::usage(msg).into()
}

/// Default sample label for a database path: strip `.kmc_pre`/`.kmc_suf`, else file stem.
pub(crate) fn default_label_for(path_str: &str) -> String {
    let p = Path::new(path_str);
    let file_name = p
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path_str.to_string());
    for suffix in [".kmc_pre", ".kmc_suf"] {
        if let Some(stem) = file_name.strip_suffix(suffix) {
            if !stem.is_empty() {
                return stem.to_string();
            }
        }
    }
    p.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or(file_name)
}

/// Resolve `--input` plus `--file-list` entries (relative paths resolved against
/// the list file's directory; '#' comments and blank lines ignored). Requires at
/// least `min_inputs` databases; the error names `command` for the CLI contract.
pub(crate) fn resolve_inputs(
    command: &str,
    min_inputs: usize,
    input: &[String],
    file_list: &[String],
) -> Result<Vec<String>, anyhow::Error> {
    let mut inputs: Vec<String> = input.to_vec();
    for list_path in file_list {
        let content = std::fs::read_to_string(list_path).map_err(|e| {
            ProcessingError::invalid_input(format!("cannot read --file-list {list_path}: {e}"))
        })?;
        let lp = Path::new(list_path);
        let list_dir = lp
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        for raw_line in content.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let p = Path::new(line);
            let resolved: PathBuf = if p.is_relative() {
                list_dir.join(p)
            } else {
                p.to_path_buf()
            };
            inputs.push(resolved.to_string_lossy().into_owned());
        }
    }
    if inputs.len() < min_inputs {
        return Err(usage_err(format!(
            "{command} requires at least {min_inputs} input databases"
        )));
    }
    Ok(inputs)
}

/// Resolve `--labels` (comma-separated, count match/non-empty/unique) or derive
/// unique default labels from input path stems (disambiguated with `_2`, `_3`...).
pub(crate) fn resolve_labels(
    labels: &Option<String>,
    inputs: &[String],
) -> Result<Vec<String>, anyhow::Error> {
    if let Some(raw) = labels {
        let labels: Vec<String> = raw.split(',').map(|s| s.trim().to_string()).collect();
        if labels.len() != inputs.len() {
            return Err(usage_err(format!(
                "--labels count ({}) does not match number of input databases ({})",
                labels.len(),
                inputs.len()
            )));
        }
        if labels.iter().any(|l| l.is_empty()) {
            return Err(usage_err("--labels entries must all be non-empty"));
        }
        let mut seen = HashSet::with_capacity(labels.len());
        for l in &labels {
            if !seen.insert(l.as_str()) {
                return Err(usage_err(format!("duplicate --labels entry: {l}")));
            }
        }
        return Ok(labels);
    }

    let mut used: HashSet<String> = HashSet::with_capacity(inputs.len());
    let mut out = Vec::with_capacity(inputs.len());
    for p in inputs {
        let base = default_label_for(p);
        let mut candidate = base.clone();
        let mut idx = 2usize;
        while !used.insert(candidate.clone()) {
            candidate = format!("{base}_{idx}");
            idx += 1;
        }
        out.push(candidate);
    }
    Ok(out)
}

/// Precheck an output path before loading inputs: existing target without
/// `--overwrite` -> exit code 3 (`OUTPUT_EXISTS`); missing parent dir -> exit code 4.
pub(crate) fn precheck_output_path(path_str: &str, overwrite: bool) -> Result<(), anyhow::Error> {
    let p = Path::new(path_str);
    if !overwrite && p.exists() {
        return Err(ProcessingError::output_exists(format!(
            "Output file already exists: {path_str}"
        ))
        .into());
    }
    let parent = p
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !parent.is_dir() {
        return Err(ProcessingError::invalid_input(format!(
            "Output directory does not exist: {}",
            parent.display()
        ))
        .into());
    }
    Ok(())
}

/// Atomically publish bytes to a single file honoring the overwrite policy.
pub(crate) fn atomic_write_bytes(
    path_str: &str,
    overwrite: bool,
    bytes: &[u8],
) -> Result<(), ProcessingError> {
    let policy = if overwrite {
        OverwritePolicy::AllowOverwrite
    } else {
        OverwritePolicy::NoClobber
    };
    let mut writer = AtomicFileWriter::new(Path::new(path_str), policy)?;
    writer
        .write_all(bytes)
        .map_err(|e| ProcessingError::with_context("Failed to write output", e))?;
    writer.commit()
}

/// Stream each input database once into a sorted `KeyCollection`, checking that
/// all inputs share the same k. `min_count` filtering and optional canonicalization
/// match the `pan-matrix` contract; `weighted` selects count-weighted collections.
pub(crate) fn load_key_collections(
    inputs: &[String],
    db_format: DbFormatArg,
    min_count: u64,
    canonical: bool,
    weighted: bool,
) -> Result<Vec<KeyCollection>, anyhow::Error> {
    let mut collections = Vec::with_capacity(inputs.len());
    let mut expected_k: Option<u16> = None;
    for p in inputs {
        let (mut stream, k) = open_leaf_pair_stream(Path::new(p), db_format)?;
        match expected_k {
            None => expected_k = Some(k),
            Some(prev_k) if prev_k != k => {
                return Err(ProcessingError::invalid_input(format!(
                    "incompatible k-mer sizes across input databases: expected k={prev_k}, got k={k} for {p}"
                ))
                .into());
            }
            Some(_) => {}
        }
        let mut items: Vec<(u128, u64)> = Vec::new();
        while let Some((key, count)) = stream
            .next_pair()
            .map_err(|e| e.with_exit_code(4, "INPUT_INVALID"))?
        {
            if count >= min_count {
                items.push((key, count));
            }
        }
        drop(stream);
        collections.push(KeyCollection::from_pairs(
            items,
            k,
            min_count,
            canonical,
            weighted,
            |key| reverse_complement_u128(key, usize::from(k)),
        ));
    }
    Ok(collections)
}
/// Stream one database into its sorted distinct retained keys (filtered by
/// `min_count`, optionally canonicalized). Loads on demand; used by `collect`'s
/// permutation passes and `overlap`'s canonical materialization. Errors propagate
/// (exit code 4 for invalid input / k>64).
pub(crate) fn load_sample_keys(
    path: &str,
    db_format: DbFormatArg,
    min_count: u64,
    canonical: bool,
) -> ProcessingResult<Vec<u128>> {
    let (mut stream, k) = open_leaf_pair_stream(Path::new(path), db_format)?;
    let mut keys: Vec<u128> = Vec::new();
    while let Some((key, count)) = stream
        .next_pair()
        .map_err(|e| e.with_exit_code(4, "INPUT_INVALID"))?
    {
        if count >= min_count {
            let key = if canonical {
                key.min(reverse_complement_u128(key, usize::from(k)))
            } else {
                key
            };
            keys.push(key);
        }
    }
    keys.sort_unstable();
    keys.dedup();
    Ok(keys)
}
/// Verify all inputs share one k <= 64 (exit code 4 otherwise). Used by streaming
/// paths that load samples independently and so cannot compare k during a single
/// resident load.
pub(crate) fn ensure_uniform_k(inputs: &[String], db_format: DbFormatArg) -> ProcessingResult<()> {
    let mut expected: Option<u8> = None;
    for p in inputs {
        let info =
            crate::database::pairs_io::read_db_summary_info_with_format(Path::new(p), db_format)
                .map_err(|e| e.with_exit_code(4, "INPUT_INVALID"))?;
        if info.kmer_size > 64 {
            return Err(ProcessingError::invalid_input(format!(
                "database {p} has k={} > 64; supported range is k<=64",
                info.kmer_size
            )));
        }
        match expected {
            None => expected = Some(info.kmer_size),
            Some(prev) if prev != info.kmer_size => {
                return Err(ProcessingError::invalid_input(format!(
                    "incompatible k-mer sizes across input databases: expected k={prev}, got k={} for {p}",
                    info.kmer_size
                )));
            }
            Some(_) => {}
        }
    }
    Ok(())
}

/// Write bytes to a file (atomic) or stdout when `output` is `None`.
pub(crate) fn write_output(
    output: &Option<String>,
    overwrite: bool,
    bytes: &[u8],
) -> Result<(), anyhow::Error> {
    if let Some(out) = output {
        atomic_write_bytes(out, overwrite, bytes)?;
    } else {
        let stdout = std::io::stdout();
        let mut writer = std::io::BufWriter::new(stdout.lock());
        writer.write_all(bytes)?;
        writer.flush()?;
    }
    Ok(())
}
