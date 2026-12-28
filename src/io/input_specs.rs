//! Unified input specification expansion for sequence-input CLI commands (`Phase 22b`).
//!
//! Frozen rules:
//! - Explicit `--file-list <FILE>` entries are processed in argument order, followed by `-i` tokens.
//! - List files contain one entry per line; leading/trailing whitespace is trimmed; empty lines and
//!   lines starting with `#` after trimming are ignored. A `-` line denotes stdin (at most once overall).
//!   Relative paths inside a list file resolve **relative to the list file's parent directory**.
//!   Lines inside list files are literal entries (no recursive `@` or comma splitting).
//! - `-i` tokens:
//!   - `-` denotes stdin. At most one `-` may appear across all inputs and list files (`rc=2` otherwise).
//!     Stdin raw bytes are spooled to an RAII temporary regular file so every counting engine,
//!     background provenance SHA-256 worker, and streaming reader can treat it like a normal file.
//!     Since RKDB v3 `input_digests` store `(size, sha256)` only (no file name), `-` carrying the exact
//!     bytes of file F produces a byte-identical v3 `.rkdb` to `-i F`.
//!   - A token that is itself an existing regular file is always used literally (handles file names
//!     containing commas, spaces, or a leading `@`).
//!   - Otherwise a token starting with `@` (length > 1) names an `@list.txt` file; if that list file
//!     does not exist, fail with `rc=4` rather than treating `@missing` as a silent path.
//!   - Otherwise a token containing `,` is split on `,` (segments trimmed, empty segments skipped).
//!   - Plain tokens are passed through as paths (existence checked by the downstream command with its
//!     original error code/message semantics).

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};

use crate::error::{ProcessingError, ProcessingResult};

/// Expanded sequence input paths plus an optional temporary directory holding spooled stdin bytes.
pub struct InputExpansion {
    pub paths: Vec<PathBuf>,
    /// Kept alive by the caller until all counting and provenance hashing has finished.
    pub stdin_guard: Option<tempfile::TempDir>,
}

fn invalid(msg: impl Into<String>) -> ProcessingError {
    ProcessingError::invalid_input(msg)
}

/// Resolve raw `-i` tokens and `--file-list` paths into `(paths, stdin_requested)`.
///
/// Pure path resolution (reads list files from disk; never reads process stdin), which makes
/// list/comment/relative-path/comma/`@` semantics directly unit-testable.
pub fn resolve_input_tokens(
    raw: &[String],
    file_lists: &[String],
) -> ProcessingResult<(Vec<PathBuf>, bool)> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut stdin_count = 0usize;

    for list_spec in file_lists {
        read_list_entries(Path::new(list_spec), &mut out, &mut stdin_count)?;
    }

    for token in raw {
        if token.is_empty() {
            return Err(ProcessingError::usage(
                "Empty input path token is not allowed",
            ));
        }
        if token == "-" {
            stdin_count += 1;
            continue;
        }
        let tok_path = Path::new(token);
        // 1) Literal existing regular file always wins (handles commas or '@' in file names).
        if tok_path.is_file() {
            out.push(tok_path.to_path_buf());
            continue;
        }
        // 2) @list expansion.
        if let Some(list_name) = token.strip_prefix('@') {
            if list_name.is_empty() {
                return Err(ProcessingError::usage(
                    "Invalid '@' input token: expected '@<list-file-path>'",
                ));
            }
            let list_path = Path::new(list_name);
            if !list_path.is_file() {
                return Err(invalid(format!(
                    "@list file does not exist or is not a regular file: {}",
                    list_path.display()
                )));
            }
            read_list_entries(list_path, &mut out, &mut stdin_count)?;
            continue;
        }
        // 3) Comma-separated list (only when not an existing literal file).
        if token.contains(',') {
            for seg in token.split(',') {
                let s = seg.trim();
                if !s.is_empty() {
                    out.push(PathBuf::from(s));
                }
            }
            continue;
        }
        // 4) Plain path (existence reported by caller with original error semantics).
        out.push(tok_path.to_path_buf());
    }

    if stdin_count > 1 {
        return Err(ProcessingError::usage(
            "stdin '-' may be specified at most once across inputs and file lists",
        ));
    }
    Ok((out, stdin_count == 1))
}

fn read_list_entries(
    list_path: &Path,
    out: &mut Vec<PathBuf>,
    stdin_count: &mut usize,
) -> ProcessingResult<()> {
    let f = File::open(list_path).map_err(|e| {
        invalid(format!(
            "Cannot open input list file {}: {}",
            list_path.display(),
            e
        ))
    })?;
    let parent = list_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let reader = BufReader::new(f);
    for (lineno, line_res) in reader.lines().enumerate() {
        let line = line_res.map_err(|e| {
            invalid(format!(
                "Failed to read line {} of input list {}: {}",
                lineno + 1,
                list_path.display(),
                e
            ))
        })?;
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed == "-" {
            *stdin_count += 1;
            continue;
        }
        let entry_path = Path::new(trimmed);
        if entry_path.is_absolute() {
            out.push(entry_path.to_path_buf());
        } else {
            out.push(parent.join(entry_path));
        }
    }
    Ok(())
}

/// Expand input specs and, if stdin `-` was requested, spool raw stdin bytes into a temporary file.
pub fn expand_inputs(raw: &[String], file_lists: &[String]) -> ProcessingResult<InputExpansion> {
    let (mut paths, stdin_requested) = resolve_input_tokens(raw, file_lists)?;
    if !stdin_requested && paths.is_empty() {
        return Err(ProcessingError::usage(
            "No input files specified after expanding inputs and list files",
        ));
    }
    let mut stdin_guard = None;
    if stdin_requested {
        let tmp = tempfile::Builder::new()
            .prefix("rustkmer-stdin-")
            .tempdir()
            .map_err(|e| {
                ProcessingError::with_context("Failed to create stdin temp directory", e)
            })?;
        let spool_path = tmp.path().join("stdin_input.bin");
        {
            let mut out_f = File::create(&spool_path).map_err(|e| {
                ProcessingError::with_context("Failed to create stdin spool file", e)
            })?;
            let stdin = std::io::stdin();
            let mut lock = stdin.lock();
            let mut buf = vec![0u8; 1024 * 1024];
            loop {
                let n = lock
                    .read(&mut buf)
                    .map_err(|e| ProcessingError::with_context("Failed to read stdin", e))?;
                if n == 0 {
                    break;
                }
                out_f.write_all(&buf[..n]).map_err(|e| {
                    ProcessingError::with_context("Failed to write stdin spool file", e)
                })?;
            }
            out_f.flush().map_err(|e| {
                ProcessingError::with_context("Failed to flush stdin spool file", e)
            })?;
        }
        paths.push(spool_path);
        stdin_guard = Some(tmp);
    }
    Ok(InputExpansion { paths, stdin_guard })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_comments_blank_lines_and_relative_paths() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("lists");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("a.fq"), b"@r\nACGT\n+\nIIII\n").unwrap();
        let list_file = sub.join("inputs.txt");
        std::fs::write(&list_file, "# comment line\n\n  a.fq  \n../lists/a.fq\n").unwrap();
        let (paths, stdin) =
            resolve_input_tokens(&[], &[list_file.to_string_lossy().into_owned()]).unwrap();
        assert!(!stdin);
        assert_eq!(paths.len(), 2);
        assert_eq!(paths[0], sub.join("a.fq"));
        assert_eq!(paths[1], sub.join("../lists/a.fq"));
    }

    #[test]
    fn comma_at_list_and_literal_file_priority() {
        let dir = tempfile::tempdir().unwrap();
        let comma_file = dir.path().join("name,with,comma.fq");
        std::fs::write(&comma_file, b"x").unwrap();
        let list_file = dir.path().join("l.txt");
        std::fs::write(&list_file, "a.fq\n").unwrap();

        // Literal file with commas takes precedence over splitting.
        let (p1, _) =
            resolve_input_tokens(&[comma_file.to_string_lossy().into_owned()], &[]).unwrap();
        assert_eq!(p1, vec![comma_file.clone()]);

        // Non-existent comma token splits and trims segments.
        let (p2, _) =
            resolve_input_tokens(&["one.fq, two.fq ,, three.fq".to_string()], &[]).unwrap();
        assert_eq!(
            p2,
            vec![
                PathBuf::from("one.fq"),
                PathBuf::from("two.fq"),
                PathBuf::from("three.fq")
            ]
        );

        // @list works and missing @list fails with rc=4.
        let at_spec = format!("@{}", list_file.display());
        let (p3, _) = resolve_input_tokens(&[at_spec], &[]).unwrap();
        assert_eq!(p3.len(), 1);
        let err = resolve_input_tokens(&["@definitely_missing_list_xyz.txt".to_string()], &[])
            .unwrap_err();
        assert_eq!(err.exit_code(), Some(4));
    }

    #[test]
    fn multiple_stdin_tokens_rejected_as_usage() {
        let err = resolve_input_tokens(&["-".to_string(), "-".to_string()], &[]).unwrap_err();
        assert_eq!(err.exit_code(), Some(2));
        let (_, stdin_flag) = resolve_input_tokens(&["-".to_string()], &[]).unwrap();
        assert!(stdin_flag);
        let missing_list =
            resolve_input_tokens(&[], &["nonexistent_list_file_xyz.txt".to_string()]).unwrap_err();
        assert_eq!(missing_list.exit_code(), Some(4));
    }
}
