//! Atomic file output helper.
//!
//! Writes to a unique temporary file in the destination's parent directory,
//! flushes and `sync_data`s explicitly, closes the file handle, and only then
//! renames it into place. On any error or early drop before `commit()`, the
//! temporary file is removed and a pre-existing destination is left untouched.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::ProcessingError;

/// Policy for handling an already-existing destination path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverwritePolicy {
    /// Atomically replace an existing destination (default for `.rkdb` DB files).
    AllowOverwrite,
    /// Fail with exit code 3 (`OUTPUT_EXISTS`) if the destination exists at commit.
    NoClobber,
}

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);
const BUFFER_CAPACITY: usize = 64 * 1024;
/// 16 MiB buffer capacity for large database streaming writers.
pub const LARGE_BUFFER_CAPACITY: usize = 16 * 1024 * 1024;

/// Buffered writer writing to a staging temporary file until `commit()`.
pub struct AtomicFileWriter {
    dest_path: PathBuf,
    tmp_path: PathBuf,
    inner: Option<BufWriter<File>>,
    policy: OverwritePolicy,
    committed: bool,
}

impl AtomicFileWriter {
    /// Create a new staging writer for `dest_path` according to `policy`.
    pub fn new(dest_path: &Path, policy: OverwritePolicy) -> Result<Self, ProcessingError> {
        Self::with_capacity(dest_path, policy, BUFFER_CAPACITY)
    }

    /// Create a staging writer with an explicit `BufWriter` capacity in bytes.
    pub fn with_capacity(
        dest_path: &Path,
        policy: OverwritePolicy,
        buffer_capacity: usize,
    ) -> Result<Self, ProcessingError> {
        let parent = match dest_path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => PathBuf::from("."),
        };
        if !parent.exists() {
            return Err(ProcessingError::invalid_input(format!(
                "Output directory does not exist: {}",
                parent.display()
            )));
        }
        if policy == OverwritePolicy::NoClobber && dest_path.exists() {
            return Err(ProcessingError::output_exists(format!(
                "Output file already exists: {}",
                dest_path.display()
            )));
        }

        let base_name = dest_path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "output".to_string());
        let pid = std::process::id();

        for _ in 0..128 {
            let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let tmp_name = format!(".{}.tmp.{}.{}", base_name, pid, seq);
            let tmp_path = parent.join(tmp_name);
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp_path)
            {
                Ok(file) => {
                    return Ok(Self {
                        dest_path: dest_path.to_path_buf(),
                        tmp_path,
                        inner: Some(BufWriter::with_capacity(buffer_capacity.max(1), file)),
                        policy,
                        committed: false,
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => {
                    return Err(ProcessingError::with_context(
                        format!("Failed to create temporary output in {}", parent.display()),
                        e,
                    ));
                }
            }
        }
        Err(ProcessingError::new(
            "Failed to allocate unique temporary output filename",
        ))
    }

    /// Flush buffered bytes and return a duplicated OS file handle for positional writes
    /// (`pwrite` / `seek_write`) into the staging file. Caller must drop all returned handles
    /// (and any clones of them) before calling [`Self::commit`] so Windows rename sees no open
    /// handles to the staging file.
    pub fn duplicate_file_handle(&mut self) -> Result<File, ProcessingError> {
        match self.inner.as_mut() {
            Some(buf) => {
                buf.flush().map_err(Self::io_err)?;
                buf.get_ref().try_clone().map_err(Self::io_err)
            }
            None => Err(ProcessingError::new(
                "AtomicFileWriter staging file handle unavailable",
            )),
        }
    }

    /// Flush, fsync, close, and atomically move the staging file to the destination.
    pub fn commit(mut self) -> Result<(), ProcessingError> {
        let mut writer = self
            .inner
            .take()
            .expect("inner writer present before commit");
        writer.flush().map_err(Self::io_err)?;
        writer.get_ref().sync_data().map_err(Self::io_err)?;
        // Close underlying OS file handle before renaming (required on Windows).
        drop(writer.into_inner());

        if self.policy == OverwritePolicy::NoClobber {
            // Atomically fail if destination exists: hard_link + unlink staging
            // uses POSIX link(2) semantics (never replaces an existing name).
            fs::hard_link(&self.tmp_path, &self.dest_path).map_err(|e| {
                if e.kind() == io::ErrorKind::AlreadyExists {
                    ProcessingError::output_exists(format!(
                        "Output file already exists: {}",
                        self.dest_path.display()
                    ))
                } else {
                    Self::io_err(e)
                }
            })?;
            fs::remove_file(&self.tmp_path).map_err(Self::io_err)?;
        } else {
            Self::rename_overwrite(&self.tmp_path, &self.dest_path).map_err(Self::io_err)?;
        }

        self.committed = true;
        Ok(())
    }

    #[cfg(unix)]
    fn rename_overwrite(from: &Path, to: &Path) -> io::Result<()> {
        fs::rename(from, to)
    }

    #[cfg(windows)]
    fn rename_overwrite(from: &Path, to: &Path) -> io::Result<()> {
        // std::fs::rename on Windows refuses to replace an existing file; close
        // handles above, then replace destination if present.
        if to.exists() {
            fs::remove_file(to)?;
        }
        fs::rename(from, to)
    }

    fn io_err(e: io::Error) -> ProcessingError {
        ProcessingError::with_context("Atomic output write failed", e)
    }
}

impl Write for AtomicFileWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self.inner.as_mut() {
            Some(w) => w.write(buf),
            None => Err(io::Error::other("writer already committed")),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self.inner.as_mut() {
            Some(w) => w.flush(),
            None => Ok(()),
        }
    }
}

impl Drop for AtomicFileWriter {
    fn drop(&mut self) {
        if !self.committed {
            if let Some(w) = self.inner.take() {
                drop(w);
            }
            let _ = fs::remove_file(&self.tmp_path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn commit_writes_exact_bytes_and_leaves_no_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("out.rkdb");
        let mut w = AtomicFileWriter::new(&dest, OverwritePolicy::AllowOverwrite).unwrap();
        w.write_all(b"hello atomic world").unwrap();
        w.commit().unwrap();

        assert_eq!(fs::read(&dest).unwrap(), b"hello atomic world");
        let entries: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(
            entries.len(),
            1,
            "staging temp file must be gone after commit"
        );
    }

    #[test]
    fn overwrite_replaces_old_file_only_after_commit() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("existing.rkdb");
        fs::write(&dest, b"OLD CONTENT").unwrap();

        {
            let mut w = AtomicFileWriter::new(&dest, OverwritePolicy::AllowOverwrite).unwrap();
            w.write_all(b"NEW PARTIAL").unwrap();
            // Drop before commit simulates error/panic mid-write.
        }
        assert_eq!(fs::read(&dest).unwrap(), b"OLD CONTENT");
        let entries: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(entries.len(), 1, "aborted staging file must be cleaned up");

        let mut w = AtomicFileWriter::new(&dest, OverwritePolicy::AllowOverwrite).unwrap();
        w.write_all(b"NEW CONTENT").unwrap();
        w.commit().unwrap();
        let mut s = String::new();
        File::open(&dest).unwrap().read_to_string(&mut s).unwrap();
        assert_eq!(s, "NEW CONTENT");
    }

    #[test]
    fn no_clobber_fails_with_exit_code_3_and_preserves_existing() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("protected.rkdb");
        fs::write(&dest, b"KEEP ME").unwrap();

        let err = match AtomicFileWriter::new(&dest, OverwritePolicy::NoClobber) {
            Ok(_) => panic!("NoClobber must fail when destination already exists"),
            Err(e) => e,
        };
        assert_eq!(err.exit_code(), Some(3));
        assert_eq!(err.error_code(), "OUTPUT_EXISTS");

        // Race window: two writers opened when destination didn't exist yet.
        let dest2 = dir.path().join("race.rkdb");
        let mut first = AtomicFileWriter::new(&dest2, OverwritePolicy::NoClobber).unwrap();
        first.write_all(b"FIRST").unwrap();
        let mut second = AtomicFileWriter::new(&dest2, OverwritePolicy::NoClobber).unwrap();
        second.write_all(b"SECOND").unwrap();
        first.commit().unwrap();
        let err2 = second
            .commit()
            .expect_err("second NoClobber commit must fail");
        assert_eq!(err2.exit_code(), Some(3));
        assert_eq!(fs::read(&dest2).unwrap(), b"FIRST");
    }

    #[test]
    fn missing_parent_dir_returns_input_error_code() {
        let dir = tempfile::tempdir().unwrap();
        let bad = dir.path().join("no_such_subdir").join("out.rkdb");
        let err = match AtomicFileWriter::new(&bad, OverwritePolicy::AllowOverwrite) {
            Ok(_) => panic!("expected missing parent directory to fail"),
            Err(e) => e,
        };
        assert_eq!(err.exit_code(), Some(4));
    }
}
