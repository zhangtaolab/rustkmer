//! Deterministic text, JSON, and SVG reporting shared by analysis commands.

pub mod heatmap;
pub mod profile;
pub mod smudgeplot;
pub mod svg;
pub mod upset;
pub mod venn;

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::{Number, Value};
use sha2::{Digest, Sha256};

pub const SCHEMA_VERSION: &str = "1.0";

pub fn finite(value: f64) -> Value {
    Number::from_f64(value).map_or(Value::Null, Value::Number)
}

pub fn optional_finite(value: Option<f64>) -> Value {
    value.map_or(Value::Null, finite)
}

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)
        .with_context(|| format!("cannot open input {} for hashing", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let count = file
            .read(&mut buffer)
            .with_context(|| format!("cannot read input {}", path.display()))?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// Precheck the §3.3-A analysis report directory policy:
/// - missing path or existing empty directory is reusable;
/// - existing non-empty directory returns exit code 3 (`OUTPUT_EXISTS`) unless `overwrite`;
/// - existing non-directory path returns exit code 3.
pub fn validate_output_directory(output: &Path, overwrite: bool) -> Result<()> {
    if output.as_os_str().is_empty() {
        return Err(
            crate::error::ProcessingError::invalid_input("--output-dir cannot be empty").into(),
        );
    }
    if !output.exists() {
        return Ok(());
    }
    if !output.is_dir() {
        return Err(crate::error::ProcessingError::output_exists(format!(
            "output path already exists and is not a directory: {}",
            output.display()
        ))
        .into());
    }
    let mut entries = std::fs::read_dir(output).with_context(|| {
        format!(
            "cannot inspect existing output directory {}",
            output.display()
        )
    })?;
    let is_empty = entries.next().is_none();
    if !is_empty && !overwrite {
        return Err(crate::error::ProcessingError::output_exists(format!(
            "output path already exists and is not empty: {} (pass --overwrite to replace)",
            output.display()
        ))
        .into());
    }
    Ok(())
}

/// Write a complete report to a sibling temporary directory and publish it via
/// atomic directory rename under §3.3-A policy (empty existing dir reusable,
/// non-empty existing dir rejected with rc 3 unless `overwrite`).
pub fn write_output_directory(output: &Path, files: &BTreeMap<String, String>) -> Result<()> {
    write_output_directory_with_policy(output, files, false)
}

/// Same atomic staging write as `write_output_directory` with explicit `overwrite`
/// support. When replacing an existing directory (empty reused or `overwrite=true`),
/// the old directory is moved aside to a sibling backup and restored on any rename
/// failure so previously published reports are never left half-written.
pub fn write_output_directory_with_policy(
    output: &Path,
    files: &BTreeMap<String, String>,
    overwrite: bool,
) -> Result<()> {
    validate_output_directory(output, overwrite)?;
    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)
        .with_context(|| format!("cannot create output parent {}", parent.display()))?;
    let temporary = tempfile::Builder::new()
        .prefix(".rustkmer-report-")
        .tempdir_in(parent)
        .with_context(|| format!("cannot create temporary output in {}", parent.display()))?;
    for (name, contents) in files {
        let path = temporary.path().join(name);
        let mut file = File::create(&path)
            .with_context(|| format!("cannot create report file {}", path.display()))?;
        file.write_all(contents.as_bytes())
            .with_context(|| format!("cannot write report file {}", path.display()))?;
        file.sync_all()
            .with_context(|| format!("cannot flush report file {}", path.display()))?;
    }
    let temporary_path: PathBuf = temporary.keep();

    if output.exists() {
        // Existing directory (empty or overwrite=true): swap aside old dir first
        // (cross-platform rename never targets an existing directory on Windows).
        let backup_holder = tempfile::Builder::new()
            .prefix(".rustkmer-report-backup-")
            .tempdir_in(parent)
            .with_context(|| format!("cannot create backup temp dir in {}", parent.display()))?;
        let backup_path: PathBuf = backup_holder.keep();
        if let Err(error) = std::fs::rename(output, &backup_path) {
            let _ = std::fs::remove_dir_all(&temporary_path);
            let _ = std::fs::remove_dir_all(&backup_path);
            return Err(error).with_context(|| {
                format!("cannot move existing output aside at {}", output.display())
            });
        }
        if let Err(error) = std::fs::rename(&temporary_path, output) {
            let _ = std::fs::rename(&backup_path, output);
            let _ = std::fs::remove_dir_all(&temporary_path);
            return Err(error).with_context(|| {
                format!(
                    "cannot move completed report into place at {}",
                    output.display()
                )
            });
        }
        let _ = std::fs::remove_dir_all(&backup_path);
        return Ok(());
    }

    if let Err(error) = std::fs::rename(&temporary_path, output) {
        let _ = std::fs::remove_dir_all(&temporary_path);
        return Err(error).with_context(|| {
            format!(
                "cannot move completed report into place at {}",
                output.display()
            )
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::finite;

    #[test]
    fn non_finite_json_numbers_become_null() {
        assert!(finite(f64::NAN).is_null());
        assert!(finite(f64::INFINITY).is_null());
        assert_eq!(finite(1.25).as_f64(), Some(1.25));
    }
}
