//! Streaming-route compatibility parity + fail-closed destination tests
//! (Phase 3, plan 03-15 — gap closure for code-review findings WR-01 / WR-02).
//!
//! Requirements covered:
//!   - **MERGE-01** — the default bounded route must be correct AND fail-closed.
//!   - **MERGE-03** — failure must leave a recoverable, non-misleading state.
//!   - **MERGE-04** — `PyDatabase.merge` calls `merge_databases_to_path`
//!     (pyo3/src/database.rs:1457), so it inherits both fixes by construction.
//!
//! ## WR-01 — the gap these parity tests exist for
//!
//! `merge_databases_streaming_to_path` read only `input_paths[0]`'s 42-byte
//! header and never validated the other inputs, while the memory route
//! validated every input through `validate_compatibility_verbose`. The
//! verifier reproduced the silent incompatible-k merge through the public
//! core API (k=21 + k=31 → Ok under the first input's k). The fix extracts
//! ONE header-based strict validator (`validate_headers_strict`) that both
//! routes call, so cross-route message equality is STRUCTURAL: every message
//! string lives in one place. The two parity tests below merge the SAME
//! incompatible inputs through both routes and assert the `Err` messages are
//! EQUAL (verbose appendix included). Pre-fix the streaming route returned
//! Ok — observed RED.
//!
//! The prefix-cache route's DELIBERATE mixed-canonical allowance is a policy
//! boundary, not a gap: `prefix_cache_route_still_allows_mixed_canonical`
//! pins that WR-01's strictness is scoped to the streaming/memory routes.
//!
//! ## WR-02 — destination preservation at the public API
//!
//! `incompatible_streaming_merge_preserves_destination_and_leaves_no_temp`
//! guards the destination contract on the rejection path, and
//! `streaming_to_path_failure_preserves_pre_existing_output` (Task 2) guards
//! it on a mid-merge I/O failure: a pre-existing output keeps its bytes, and
//! no merge scratch is left behind. The unit-level RED control for the
//! atomic writer lives in format.rs's in-file `#[cfg(test)]` module; the
//! verifier's RLIMIT_FSIZE=4096 + ignored-SIGXFSZ repro (03-VERIFICATION.md
//! §gaps WR-02) is the public-API red evidence.
//!
//! No `unsafe`, no pyo3, no new dependencies.

mod common;

use common::{create_database_from_kmers, create_test_database};
use rustkmer::database::format::RKDatabase;
use rustkmer::database::merge_config::MergeConfig;
use rustkmer::database::temp_lifecycle::MERGE_TEMP_PREFIX;
use rustkmer::kmer::canonical::canonical_kmer_u128;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

/// k-mer size for the compatible fixtures (inside the D-13 matrix).
const K: u8 = 21;
/// A budget every fixture in this binary fits (64 MiB), so `merge_mode`
/// alone selects the route and the admission model never interferes.
const BUDGET_BYTES: usize = 64 * 1024 * 1024;
/// Sentinel bytes a pre-existing destination must keep across a failed merge.
const SENTINEL: &[u8] = b"SENTINEL-OUTPUT-BYTES-03-15\n";

/// A config that selects `mode` explicitly, with a temp_dir inside the test's
/// own TempDir so leftover-scratch assertions are scoped to this test.
fn route_config(dir: &Path, mode: &str, verbose: bool) -> MergeConfig {
    MergeConfig {
        max_memory_usage: BUDGET_BYTES,
        merge_mode: mode.to_string(),
        use_prefix_cache: false,
        temp_dir: dir.to_path_buf(),
        verbose,
        ..Default::default()
    }
}

/// Write a small synthetic `.rkdb` input and return its path.
fn write_input(dir: &Path, name: &str, k: u8, canonical: bool, n: usize) -> PathBuf {
    let db = create_test_database(n, k, canonical, true).expect("test database");
    let path = dir.join(name);
    db.write_to_file(&path).expect("write input database");
    path
}

/// Entries in `dir` that look like merge scratch: the RAII subdir prefix or
/// the atomic writer's temp-output prefix. A failed merge must leave neither.
fn merge_scratch(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with(MERGE_TEMP_PREFIX) || n.starts_with(".rustkmer-merge-out-"))
                .unwrap_or(false)
        })
        .collect();
    found.sort();
    found
}

/// WR-01 parity, k-size axis: the streaming route must reject a k=21 + k=31
/// merge with the SAME message the memory route produces — base text and
/// verbose appendix byte-identical. Pre-fix the streaming route returned Ok
/// (silent incompatible-k merge) → RED.
#[test]
fn streaming_route_rejects_k_size_mismatch_with_memory_route_message() {
    let dir = TempDir::new().unwrap();
    let a = write_input(dir.path(), "k21.rkdb", K, false, 8);
    let b = write_input(dir.path(), "k31.rkdb", 31, false, 8);
    let inputs = [a, b];

    // verbose=true so the parity covers the multi-line diagnostic appendix,
    // not just the base message.
    let memory_err = RKDatabase::merge_databases_to_path(
        &inputs,
        &route_config(dir.path(), "memory", true),
        &dir.path().join("out_memory.rkdb"),
    )
    .expect_err("memory route must reject the k-size mismatch")
    .to_string();

    let streaming_err = RKDatabase::merge_databases_to_path(
        &inputs,
        &route_config(dir.path(), "streaming", true),
        &dir.path().join("out_streaming.rkdb"),
    )
    .expect_err("WR-01: the streaming route must reject the SAME k-size mismatch")
    .to_string();

    assert_eq!(
        streaming_err, memory_err,
        "cross-route rejection messages must be byte-identical (one validator)"
    );
    // Pin the shared text itself so a future edit that changes BOTH routes
    // identically still trips the memory-route text tests' expectations.
    assert!(
        streaming_err.contains("Database 2 has k-mer size 31, expected 21"),
        "base message must name the mismatch; got: {}",
        streaming_err
    );
    assert!(
        streaming_err.contains("Hint: All databases must have the same k-mer size to merge"),
        "verbose appendix must survive on the streaming route; got: {}",
        streaming_err
    );
}

/// WR-01 parity, canonical axis: k=21 inputs with mixed canonical modes must
/// be rejected by the streaming route with the memory route's exact message
/// (including the prefix-cache hint lines). Pre-fix streaming Ok → RED.
#[test]
fn streaming_route_rejects_mixed_canonical_with_memory_route_message() {
    let dir = TempDir::new().unwrap();
    let a = write_input(dir.path(), "canon.rkdb", K, true, 8);
    let b = write_input(dir.path(), "noncanon.rkdb", K, false, 8);
    let inputs = [a, b];

    let memory_err = RKDatabase::merge_databases_to_path(
        &inputs,
        &route_config(dir.path(), "memory", true),
        &dir.path().join("out_memory.rkdb"),
    )
    .expect_err("memory route must reject mixed canonical modes")
    .to_string();

    let streaming_err = RKDatabase::merge_databases_to_path(
        &inputs,
        &route_config(dir.path(), "streaming", true),
        &dir.path().join("out_streaming.rkdb"),
    )
    .expect_err("WR-01: the streaming route must reject the SAME mixed-canonical inputs")
    .to_string();

    assert_eq!(
        streaming_err, memory_err,
        "cross-route rejection messages must be byte-identical (one validator)"
    );
    assert!(
        streaming_err.contains("Database 2 has canonical mode false, expected true"),
        "base message must name the mismatch; got: {}",
        streaming_err
    );
    assert!(
        streaming_err.contains("Note: Use --use-prefix-cache for flexible canonical mode merging"),
        "verbose hint lines must survive on the streaming route; got: {}",
        streaming_err
    );
}

/// No over-rejection: compatible inputs (same k, same canonical) still merge
/// on the streaming route, with correct header and summed counts.
#[test]
fn streaming_route_still_merges_compatible_inputs() {
    let dir = TempDir::new().unwrap();
    // Two IDENTICAL inputs: the union is the same 8 unique k-mers with every
    // count doubled — a precise expectation, not just "Ok".
    let a = write_input(dir.path(), "a.rkdb", K, true, 8);
    let b = write_input(dir.path(), "b.rkdb", K, true, 8);
    let out = dir.path().join("merged.rkdb");

    let summary = RKDatabase::merge_databases_to_path(
        &[a, b],
        &route_config(dir.path(), "streaming", false),
        &out,
    )
    .expect("compatible inputs must still merge on the streaming route");
    assert_eq!(summary.kmer_size, K as usize);
    assert_eq!(summary.total_kmers, 8);
    assert!(summary.canonical);
    assert!(summary.sorted);

    let merged = RKDatabase::from_file_path(&out).expect("output must read back");
    assert_eq!(merged.header().kmer_size, K);
    assert!(merged.header().canonical);
    assert!(merged.header().sorted);
    assert_eq!(merged.header().total_kmers, 8);
    assert_eq!(merged.header().unique_kmers, 8);
    let records: std::collections::HashMap<u128, u32> =
        merged.all_kmers().unwrap().into_iter().collect();
    assert_eq!(records.len(), 8);
    for i in 0..8u64 {
        let kmer = common::encode_test_kmer(i, K);
        assert_eq!(
            records.get(&kmer).copied(),
            Some(2 * (i as u32 + 1)),
            "k-mer {} must carry the summed count of both inputs",
            i
        );
    }
}

/// WR-01 + WR-02 at the public API: an incompatible streaming merge must Err
/// BEFORE any merge work, leave a pre-existing destination's bytes untouched,
/// and leave no merge scratch in temp_dir. Pre-fix the streaming route
/// returned Ok and OVERWROTE the sentinel → RED.
#[test]
fn incompatible_streaming_merge_preserves_destination_and_leaves_no_temp() {
    let dir = TempDir::new().unwrap();
    let a = write_input(dir.path(), "k21.rkdb", K, false, 8);
    let b = write_input(dir.path(), "k31.rkdb", 31, false, 8);
    let out = dir.path().join("pre_existing.rkdb");
    std::fs::write(&out, SENTINEL).unwrap();

    let result = RKDatabase::merge_databases_to_path(
        &[a, b],
        &route_config(dir.path(), "streaming", false),
        &out,
    );
    assert!(
        result.is_err(),
        "WR-01: incompatible inputs must be rejected, not merged silently"
    );
    assert_eq!(
        std::fs::read(&out).unwrap(),
        SENTINEL,
        "WR-02: a rejected merge must not touch the pre-existing destination"
    );
    assert!(
        merge_scratch(dir.path()).is_empty(),
        "a rejected merge must leave no scratch behind: {:?}",
        merge_scratch(dir.path())
    );
}

/// WR-02 regression guard at the public API: a streaming merge that fails
/// mid-input must Err and leave a pre-existing destination's bytes
/// untouched. The damaged input's body ends mid-record, so `sort_database`'s
/// iterator errors — a failure that occurs BEFORE the write section even
/// pre-fix. This guards the whole entry point (admission → sort → atomic
/// write); the RED gate for the writer itself is the old-behaviour control
/// in format.rs's in-file `atomic_writer` tests, and the verifier's
/// RLIMIT_FSIZE=4096 + ignored-SIGXFSZ repro (03-VERIFICATION.md §gaps
/// WR-02) is the public-API red evidence.
#[test]
fn streaming_to_path_failure_preserves_pre_existing_output() {
    let dir = TempDir::new().unwrap();
    let good = write_input(dir.path(), "good.rkdb", K, true, 8);
    // A valid DB whose body is truncated mid-record: the header still
    // declares 4 records, but only 1.5 records' worth of bytes remain.
    let damaged = write_input(dir.path(), "damaged.rkdb", K, true, 4);
    let full_len = std::fs::metadata(&damaged).unwrap().len();
    assert!(full_len > 42 + 30, "premise: the fixture must have a body");
    std::fs::OpenOptions::new()
        .write(true)
        .open(&damaged)
        .unwrap()
        .set_len(42 + 30) // header + one record + half a record
        .unwrap();

    let out = dir.path().join("pre_existing.rkdb");
    std::fs::write(&out, SENTINEL).unwrap();

    let result = RKDatabase::merge_databases_to_path(
        &[good, damaged],
        &route_config(dir.path(), "streaming", false),
        &out,
    );
    assert!(result.is_err(), "a damaged input must fail the merge");
    assert_eq!(
        std::fs::read(&out).unwrap(),
        SENTINEL,
        "WR-02: a failed streaming merge must preserve the pre-existing output"
    );
    assert!(
        merge_scratch(dir.path()).is_empty(),
        "a failed merge must leave no scratch behind: {:?}",
        merge_scratch(dir.path())
    );
}

/// Policy boundary: the prefix-cache route DELIBERATELY allows mixed
/// canonical modes (the CLI's advertised --use-prefix-cache path). After
/// 03-13 the orientations collapse: a k-mer and its reverse complement merge
/// into ONE canonical record with summed count, and the header says
/// canonical=true. WR-01's strictness must NOT leak onto this route.
#[test]
fn prefix_cache_route_still_allows_mixed_canonical() {
    let dir = TempDir::new().unwrap();
    // all-T k-mer (every base = 3): its reverse complement is all-A (= 0),
    // so canonical(all-T) != all-T — a genuine orientation pair.
    let all_t: u128 = (1u128 << (2 * K as u32)) - 1;
    let canon = canonical_kmer_u128(all_t, K as usize).unwrap();
    assert_ne!(
        canon, all_t,
        "premise: the fixture k-mer must be non-canonical"
    );

    let noncanon_db = create_database_from_kmers(vec![(all_t, 3)], K, false, true).unwrap();
    let canon_db = create_database_from_kmers(vec![(canon, 5)], K, true, true).unwrap();
    let a = dir.path().join("noncanon.rkdb");
    let b = dir.path().join("canon.rkdb");
    noncanon_db.write_to_file(&a).unwrap();
    canon_db.write_to_file(&b).unwrap();

    let config = MergeConfig {
        use_prefix_cache: true,
        ..route_config(dir.path(), "auto", false)
    };
    let out = dir.path().join("merged.rkdb");
    let summary = RKDatabase::merge_databases_to_path(&[a, b], &config, &out)
        .expect("prefix-cache route must still accept mixed canonical modes");
    assert!(
        summary.canonical,
        "mixed-canonical prefix-cache output must be canonical (03-13 collapse)"
    );

    let merged = RKDatabase::from_file_path(&out).unwrap();
    assert!(merged.header().canonical);
    let records = merged.all_kmers().unwrap();
    assert_eq!(
        records,
        vec![(canon, 8)],
        "the orientation pair must collapse into ONE canonical record with summed count"
    );
}
