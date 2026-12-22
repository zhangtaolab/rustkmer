//! Deterministic text, JSON, and SVG reporting shared by analysis commands.

pub mod profile;
pub mod smudgeplot;
pub mod svg;

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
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

/// Write a complete report to a sibling temporary directory and rename it only
/// after every file succeeds. Existing output directories are never overwritten.
pub fn write_output_directory(output: &Path, files: &BTreeMap<String, String>) -> Result<()> {
    if output.exists() {
        bail!("output path already exists: {}", output.display());
    }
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
