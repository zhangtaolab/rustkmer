//! Merge temp-file lifecycle: process-unique subdirs + orphan sweep.
//!
//! Covers **MERGE-03** — "failed/interrupted streaming merges clean up
//! temporary shard files (RAII guard) — no silent disk exhaustion" — and
//! decision **D-06** from `.planning/phases/03-memory-safety/03-CONTEXT.md`:
//!
//! > RAII on the prefix-cache path + process-unique temp subdir + startup
//! > stale-shard sweep. No signal handler. Not resumable.
//!
//! ## Why RAII alone is not enough (Pitfall 2)
//!
//! The release profile sets `panic = "abort"` (`Cargo.toml`, `[profile.release]`).
//! Under abort the runtime calls `abort()` immediately — **no stack unwinding, so
//! no `Drop`**. SIGKILL, `std::process::exit`, and power loss behave the same.
//! [`TempDir`] relies on `Drop` for cleanup, so under those conditions the shards
//! survive.
//!
//! That makes this module's two halves complementary, not redundant:
//!
//! 1. **RAII** ([`create_merge_temp_subdir`] → `TempDir`) covers the common case:
//!    normal scope exit, early `?` return, and `panic = "unwind"` (which is what
//!    `cargo test` uses).
//! 2. **The startup sweep** ([`sweep_stale_merge_dirs`]) is the real defense
//!    against abort/SIGKILL/power loss: on the *next* merge, any
//!    `rustkmer-merge-*` directory older than a generous TTL is removed, as
//!    are loose `rustkmer_sort_*.chunk` files the streaming path leaves
//!    directly in `temp_dir` (MERGE-03's other half). The sweep also selects
//!    `rustkmer_merge_*.chunk` — a forward-looking selector: no
//!    `operation = "merge"` chunk writer exists today (the only production
//!    writer uses `operation = "sort"`); it is retained so a future
//!    merge-operation chunk writer is swept, and is exercised by an in-file
//!    unit test (WR-06, plan 03-16).
//!
//! ## Naming contract
//!
//! Every merge subdir is `rustkmer-merge-<8 random bytes>` under the configured
//! `temp_dir`. The `rustkmer-merge-` prefix is the sweep's only selector, so it
//! is load-bearing: changing it silently disables orphan cleanup.
//! [`MERGE_TEMP_PREFIX`] is the single source of truth for that string.

use std::path::Path;
use std::time::Duration;

use tempfile::TempDir;

use crate::error::{ProcessingError, ProcessingResult};

/// Prefix on every merge temp subdir.
///
/// The startup sweep selects orphans by this prefix, so it must stay in sync
/// between [`create_merge_temp_subdir`] and [`sweep_stale_merge_dirs`].
pub const MERGE_TEMP_PREFIX: &str = "rustkmer-merge-";

/// Number of random bytes in a merge subdir name (8 bytes = 2^64 namespace).
///
/// Random bytes — not the PID — are what make two *concurrent* merges unable to
/// collide, and what keep a reboot's PID reuse from resurrecting a name.
const MERGE_TEMP_RAND_BYTES: usize = 8;

/// Filename prefix of the streaming path's loose sort chunks.
///
/// `TempFileManager::create_temp_file` (`streaming_merge.rs`) writes
/// `rustkmer_<operation>_<pid>_<micros>_<id>.chunk` with
/// `prefix = format!("rustkmer_{}_{}", operation, std::process::id())` and
/// `operation = "sort"` — i.e. `rustkmer_sort_<pid>_...`. This constant must
/// stay EQUAL to that writer format: the sweep selects by it, so drift
/// silently disables reclamation (the same load-bearing contract as
/// [`MERGE_TEMP_PREFIX`]).
pub const SORT_CHUNK_PREFIX: &str = "rustkmer_sort_";

/// Forward-looking selector for a merge-operation chunk prefix
/// (`operation = "merge"` in the writer's format).
///
/// WR-06 (plan 03-16): no `operation = "merge"` chunk writer exists in the
/// tree today — the only production `TempFileManager` writer uses
/// `operation = "sort"` ([`SORT_CHUNK_PREFIX`]). This constant and its sweep
/// branch are RETAINED as defense for a future merge-operation writer (so a
/// new writer is swept without a second change here), and are exercised by
/// the in-file test `sweep_reclaims_stale_merge_prefix_chunk_and_refuses_symlinks`
/// so the retained branch is tested, not phantom. Same load-bearing contract
/// as [`SORT_CHUNK_PREFIX`]: if a future writer uses this operation string,
/// the sweep selects by it, and drift silently disables reclamation.
pub const MERGE_CHUNK_PREFIX: &str = "rustkmer_merge_";

/// Suffix every `TempFileManager` chunk file carries.
pub const CHUNK_SUFFIX: &str = ".chunk";

/// Default orphan TTL for [`sweep_stale_merge_dirs`]: 7 days.
///
/// Deliberately far longer than any realistic merge (hours). A longer TTL only
/// costs leftover disk for a few more days; a shorter one risks deleting the
/// subdir of a legitimately long-running concurrent merge. This is the
/// conservative side of that trade (D-06).
pub const DEFAULT_MERGE_TEMP_TTL: Duration = Duration::from_secs(60 * 60 * 24 * 7);

/// Create a process-unique merge temp subdirectory under `parent`.
///
/// The returned [`TempDir`] owns the directory: dropping it removes the whole
/// tree recursively, which is what makes RAII cleanup cover every shard written
/// beneath it (normal return, early `?` return, and `panic = "unwind"`).
///
/// `parent` must already exist — callers get `config.temp_dir`, which the CLI's
/// `--temp-dir` flag and [`crate::database::merge_config::MergeConfig::default`]
/// both provide.
///
/// # Errors
///
/// Returns [`ProcessingError::io_error`] if `parent` does not exist, is not a
/// directory, or the filesystem refuses the create.
pub fn create_merge_temp_subdir(parent: &Path) -> ProcessingResult<TempDir> {
    let parent_display = parent.display();
    tempfile::Builder::new()
        .prefix(MERGE_TEMP_PREFIX)
        .rand_bytes(MERGE_TEMP_RAND_BYTES)
        .tempdir_in(parent)
        .map_err(|e| {
            ProcessingError::io_error(format!(
                "Failed to create merge temp subdir in '{}': {}",
                parent_display, e
            ))
        })
}

/// Remove orphaned `rustkmer-merge-*` directories left behind by a merge that
/// could not clean up after itself (SIGKILL, `panic = "abort"`,
/// `std::process::exit`, power loss), plus the loose `rustkmer_sort_*.chunk`
/// files the streaming path leaves directly in `temp_dir`. The
/// `rustkmer_merge_*.chunk` selector is forward-looking (no production writer
/// today; see [`MERGE_CHUNK_PREFIX`]) and is retained + unit-tested so a
/// future merge-operation chunk writer is swept.
///
/// A directory is an orphan candidate when **both** hold:
///   1. its file name starts with [`MERGE_TEMP_PREFIX`], and
///   2. its mtime is strictly older than `SystemTime::now() - ttl`.
///
/// A loose chunk file is an orphan candidate under the same TTL gate when its
/// name starts with [`SORT_CHUNK_PREFIX`] or [`MERGE_CHUNK_PREFIX`] and ends
/// with [`CHUNK_SUFFIX`]. Both branches refuse symlinks via `entry.file_type()`
/// and leave fresh entries alone, so a merge running RIGHT NOW is never
/// corrupted by the sweep.
///
/// Every failure mode is swallowed and, where informative, logged — a stale
/// sweep must never be able to abort the merge that triggered it. In particular
/// a `temp_dir` that does not exist is a no-op, not an error.
pub fn sweep_stale_merge_dirs(temp_dir: &Path, ttl: Duration) {
    use std::time::SystemTime;

    // `now - ttl` can underflow for an absurd TTL; clamp to the epoch rather
    // than panicking, which would abort the merge the sweep exists to protect.
    let cutoff = SystemTime::now()
        .checked_sub(ttl)
        .unwrap_or(SystemTime::UNIX_EPOCH);

    // A missing / unreadable temp_dir is a no-op, not an error: this sweep runs
    // on the merge path and must never be the reason a merge fails.
    let entries = match std::fs::read_dir(temp_dir) {
        Ok(entries) => entries,
        Err(e) => {
            log::debug!(
                "Stale merge temp sweep skipped: cannot read '{}': {}",
                temp_dir.display(),
                e
            );
            return;
        }
    };

    let mut stale_chunks = 0usize;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_lossy = name.to_string_lossy();
        let path = entry.path();

        // Loose streaming chunks (`rustkmer_sort_*.chunk`): a SIGKILLed /
        // `panic = "abort"`ed streaming merge leaves these LOOSE in temp_dir,
        // where the directory branch below cannot reach them (MERGE-03's
        // remaining half). The `rustkmer_merge_*.chunk` selector is
        // forward-looking (no production writer today; see
        // MERGE_CHUNK_PREFIX). Same TTL gate and same symlink refusal as that
        // branch.
        if (name_lossy.starts_with(SORT_CHUNK_PREFIX)
            || name_lossy.starts_with(MERGE_CHUNK_PREFIX))
            && name_lossy.ends_with(CHUNK_SUFFIX)
        {
            // `file_type()` does not follow symlinks: a planted symlink
            // carrying our prefix is NOT ours to delete — refuse it rather
            // than deleting whatever it points at (T-03-07's scope,
            // extended to this branch).
            match entry.file_type() {
                Ok(ft) if ft.is_file() => {}
                Ok(_) => continue,
                Err(e) => {
                    log::warn!(
                        "Stale merge temp sweep: cannot stat '{}': {}",
                        path.display(),
                        e
                    );
                    continue;
                }
            }

            let mtime = match entry.metadata().and_then(|m| m.modified()) {
                Ok(mtime) => mtime,
                Err(e) => {
                    log::warn!(
                        "Stale merge temp sweep: cannot read mtime of '{}': {}",
                        path.display(),
                        e
                    );
                    continue;
                }
            };

            if mtime >= cutoff {
                // A fresh chunk may belong to a merge running RIGHT NOW;
                // deleting it would corrupt that merge (T-03-46).
                continue;
            }

            match std::fs::remove_file(&path) {
                Ok(()) => {
                    stale_chunks += 1;
                    log::info!("Swept stale merge chunk file: {}", path.display());
                }
                Err(e) => log::warn!(
                    "Failed to sweep stale merge chunk file '{}': {}",
                    path.display(),
                    e
                ),
            }
            continue;
        }

        if !name_lossy.starts_with(MERGE_TEMP_PREFIX) {
            continue;
        }

        // `entry.metadata()` follows symlinks; `file_type()` does not. A symlink
        // carrying our prefix is NOT ours to recurse into — refuse it rather
        // than deleting whatever it points at.
        match entry.file_type() {
            Ok(ft) if ft.is_dir() => {}
            Ok(_) => continue,
            Err(e) => {
                log::warn!(
                    "Stale merge temp sweep: cannot stat '{}': {}",
                    path.display(),
                    e
                );
                continue;
            }
        }

        let mtime = match entry.metadata().and_then(|m| m.modified()) {
            Ok(mtime) => mtime,
            Err(e) => {
                log::warn!(
                    "Stale merge temp sweep: cannot read mtime of '{}': {}",
                    path.display(),
                    e
                );
                continue;
            }
        };

        if mtime >= cutoff {
            // Younger than the TTL: assumed to belong to a merge that is still
            // running. Deleting it would corrupt a live merge (T-03-06).
            continue;
        }

        match std::fs::remove_dir_all(&path) {
            Ok(()) => log::info!("Swept stale merge temp dir: {}", path.display()),
            Err(e) => log::warn!(
                "Failed to sweep stale merge temp dir '{}': {}",
                path.display(),
                e
            ),
        }
    }

    // A sweep that silently deletes is indistinguishable from a sweep that
    // does not run: name how many loose chunk files were reclaimed, matching
    // the directory branch's logging style.
    if stale_chunks > 0 {
        log::info!(
            "Swept {} stale loose merge chunk file(s) from {}",
            stale_chunks,
            temp_dir.display()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WR-06 (plan 03-16, threat T-03-63): pin the FORWARD-LOOKING
    /// [`MERGE_CHUNK_PREFIX`] sweep branch. No `operation = "merge"` chunk
    /// writer exists in the tree today — the only production
    /// `TempFileManager` writer uses `operation = "sort"`
    /// (`streaming_merge.rs`, producing `rustkmer_sort_<pid>_<micros>_<id>.chunk`).
    /// The merge-prefix selector is retained as defense for a future
    /// merge-operation writer; this test exercises it so the retained branch
    /// is tested, not phantom.
    ///
    /// The TTL gate itself (stale reclaimed vs fresh spared) is covered by
    /// the existing sweep tests in `tests/merge_cleanup_tests.rs`. With
    /// `Duration::ZERO` the cutoff is `now`, so a just-created file (mtime
    /// strictly before now) is reclaimed — this test pins SELECTION by the
    /// merge prefix, not the TTL gate.
    #[test]
    fn sweep_reclaims_stale_merge_prefix_chunk_and_refuses_symlinks() {
        let dir = TempDir::new().unwrap();

        // A regular file matching MERGE_CHUNK_PREFIX + CHUNK_SUFFIX, and a
        // sort-prefix chunk the LIVE branch must reclaim in the same sweep.
        let merge_chunk = dir.path().join("rustkmer_merge_123_456_0.chunk");
        std::fs::write(&merge_chunk, b"merge chunk bytes").unwrap();
        let sort_chunk = dir.path().join("rustkmer_sort_123_456_0.chunk");
        std::fs::write(&sort_chunk, b"sort chunk bytes").unwrap();

        sweep_stale_merge_dirs(dir.path(), Duration::ZERO);

        assert!(
            !merge_chunk.exists(),
            "the forward-looking merge-prefix branch must reclaim a stale \
             rustkmer_merge_*.chunk (WR-06: the retained branch is not phantom)"
        );
        assert!(
            !sort_chunk.exists(),
            "the live sort-prefix branch must still reclaim rustkmer_sort_*.chunk \
             in the same sweep"
        );

        // Symlink refusal (mirrors the sort-prefix symlink test in
        // tests/merge_cleanup_tests.rs): a planted symlink carrying the merge
        // prefix is NOT ours to delete — the branch refuses it via
        // entry.file_type() and the victim it points at must survive.
        #[cfg(unix)]
        {
            let sentinel_dir = TempDir::new().unwrap();
            let sentinel = sentinel_dir.path().join("sentinel.txt");
            std::fs::write(&sentinel, b"do not delete").unwrap();

            let link = dir.path().join("rustkmer_merge_999_999_0.chunk");
            std::os::unix::fs::symlink(&sentinel, &link).unwrap();
            // Age the symlink past the `now - 0` cutoff so the refusal is
            // proven at the file_type() gate, not by TTL freshness (std
            // cannot set a symlink's own mtime without following it, so age
            // it by wall clock across a timer tick).
            std::thread::sleep(Duration::from_millis(20));

            sweep_stale_merge_dirs(dir.path(), Duration::ZERO);

            assert!(
                std::fs::symlink_metadata(&link)
                    .unwrap()
                    .file_type()
                    .is_symlink(),
                "a symlink carrying the merge chunk prefix must be refused, \
                 not deleted"
            );
            assert!(
                sentinel.exists(),
                "the sweep must not follow the symlink to delete its target"
            );
            assert_eq!(
                std::fs::read(&sentinel).unwrap(),
                b"do not delete",
                "the victim's contents must be untouched"
            );
        }
    }
}
