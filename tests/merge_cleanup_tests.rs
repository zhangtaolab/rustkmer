//! Merge temp-shard cleanup tests (Phase 3, plan 03-02).
//!
//! Requirement covered:
//!   - **MERGE-03** — "failed/interrupted streaming merges clean up temporary
//!     shard files (RAII guard) — no silent disk exhaustion."
//!
//! Decision honored — **D-06** from
//! `.planning/phases/03-memory-safety/03-CONTEXT.md`: RAII on the prefix-cache
//! path + a process-unique temp subdir + a startup stale-shard sweep. No signal
//! handler. Not resumable.
//!
//! ## The scenario this file exists for
//!
//! `prefix_cache_merge.rs` used to `remove_file` its shards only on the success
//! branch. Any other exit — an early `?` return, a panic, `kill -9`, a power
//! loss — leaked every shard. Because shard names were also flat inside the
//! shared `temp_dir`, an orphan was indistinguishable from a concurrent merge's
//! live scratch space, so nothing could safely clean it up later.
//!
//! ## What RAII can and cannot prove here
//!
//! `cargo test` builds with `panic = "unwind"`, so these tests exercise the
//! unwind half of the defense. The release profile sets `panic = "abort"`,
//! where `Drop` does **not** run — that case is deliberately NOT asserted by a
//! Rust test (it would kill the harness). It is covered instead by the
//! *sweep* test: `orphan_subdir_swept_on_next_start` asserts that whatever an
//! abort left behind is removed on the next merge, which is the property that
//! actually protects the disk.
//!
//! ## Scope note
//!
//! D-06 deliberately does NOT add a `ctrlc`/signal handler, and a failed merge
//! is a clean restart rather than a resumable one (both deferred to v2).
//!
//! No `unsafe`, no pyo3, no new dependencies (`tempfile` was promoted to
//! `[dependencies]` in plan 03-02 Task 1 for production use).

mod common;

use common::{create_database_from_kmers, create_test_database, generate_kmer_sequence};
use rustkmer::database::format::RKDatabase;
use rustkmer::database::merge_config::MergeConfig;
use rustkmer::database::temp_lifecycle::{
    create_merge_temp_subdir, sweep_stale_merge_dirs, DEFAULT_MERGE_TEMP_TTL, MERGE_TEMP_PREFIX,
};
use rustkmer::database::ExternalSortMerger;
use rustkmer::kmer::canonical::canonical_kmer_u128;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tempfile::TempDir;

/// k-mer size for the synthetic merge inputs (inside the D-13 matrix).
const K: u8 = 21;

/// Write two small, compatible `.rkdb` files and return their paths.
///
/// Two inputs (not one) because the prefix-cache merge shards per (bucket,
/// input file) pair — a single input would exercise a fraction of the shard
/// naming scheme.
fn write_merge_inputs(dir: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for idx in 0..2 {
        let db = create_test_database(200, K, true, true).expect("test database");
        let path = dir.join(format!("input_{}.rkdb", idx));
        db.write_to_file(&path).expect("write test database");
        paths.push(path);
    }
    paths
}

/// Directory entries in `parent` whose names carry the merge prefix.
fn merge_subdirs(parent: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(parent)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with(MERGE_TEMP_PREFIX))
                .unwrap_or(false)
        })
        .collect();
    found.sort();
    found
}

/// A merge subdir must be process-unique, or two concurrent merges share shard
/// paths and corrupt each other's output (threat T-03-06).
#[test]
fn subdir_is_process_unique() {
    let parent = TempDir::new().unwrap();

    let first = create_merge_temp_subdir(parent.path()).unwrap();
    let second = create_merge_temp_subdir(parent.path()).unwrap();

    assert_ne!(
        first.path(),
        second.path(),
        "two merge subdirs must not share a path"
    );
    assert_eq!(merge_subdirs(parent.path()).len(), 2);

    for dir in [first.path(), second.path()] {
        let name = dir.file_name().unwrap().to_str().unwrap();
        assert!(
            name.starts_with(MERGE_TEMP_PREFIX),
            "subdir name must carry the sweep prefix, got {:?}",
            name
        );
        // The random suffix keeps two merges apart even when both report the
        // same PID (a restarted process, or two threads in one process).
        let suffix = name.strip_prefix(MERGE_TEMP_PREFIX).unwrap();
        assert!(!suffix.is_empty(), "subdir name must carry a random suffix");
    }
}

/// The startup sweep is the defense against `panic = "abort"` / SIGKILL /
/// power loss, where `Drop` never runs. An orphan older than the TTL is removed
/// on the next merge; a *fresh* one is left alone so a concurrent merge is safe.
#[test]
fn orphan_subdir_swept_on_next_start() {
    let parent = TempDir::new().unwrap();

    let orphan = parent.path().join(format!("{}orphan", MERGE_TEMP_PREFIX));
    std::fs::create_dir_all(&orphan).unwrap();
    std::fs::write(orphan.join("ext_sort_AAAA_file_000.tmp"), b"shard").unwrap();
    backdate(&orphan, DEFAULT_MERGE_TEMP_TTL + Duration::from_secs(60));

    // A live merge's subdir, which must survive the same sweep.
    let live = create_merge_temp_subdir(parent.path()).unwrap();

    sweep_stale_merge_dirs(parent.path(), DEFAULT_MERGE_TEMP_TTL);

    assert!(
        !orphan.exists(),
        "a merge temp dir older than the TTL must be swept"
    );
    assert!(
        live.path().exists(),
        "the 7-day TTL must not remove a live merge subdir"
    );
}

/// Backdate `path`'s mtime by `age`.
///
/// `File::set_times` (stable since Rust 1.75) lets this test age a directory
/// without a `filetime` dev-dependency and without the still-unstable
/// `std::fs::set_modified`.
fn backdate(path: &Path, age: Duration) {
    let handle = std::fs::File::open(path).expect("open for mtime update");
    let modified = std::time::SystemTime::now() - age;
    handle
        .set_times(std::fs::FileTimes::new().set_modified(modified))
        .unwrap_or_else(|e| panic!("backdate {}: {}", path.display(), e));
}

/// RAII on the *merger* must clean up on `panic = "unwind"` — the mode
/// `cargo test` runs in, and therefore the mode in which a real early-return or
/// bug-panic is catchable. This is the MERGE-03 regression guard for the exact
/// gap that shipped: shards used to be removed only on the success branch.
#[test]
fn cleanup_runs_on_panic_unwind() {
    let parent = TempDir::new().unwrap();
    let inputs = write_merge_inputs(parent.path());
    let subdir: std::cell::RefCell<Option<PathBuf>> = std::cell::RefCell::new(None);

    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let merger = ExternalSortMerger::new(
            inputs.clone(),
            parent.path().to_path_buf(),
            1024,
            1,
            "auto".to_string(),
            false,
        )
        .unwrap();
        let owned = merger.merge_temp_subdir_path().unwrap().to_path_buf();
        *subdir.borrow_mut() = Some(owned.clone());

        // Stand in for shards already written mid-merge, so cleanup is proven
        // against a NON-empty subdir rather than an empty one.
        for prefix in ["AAAA", "CCCC"] {
            std::fs::write(
                owned.join(format!("ext_sort_{}_file_000.tmp", prefix)),
                b"shard",
            )
            .unwrap();
        }

        panic!("injected mid-merge panic (MERGE-03 cleanup probe)");
    }));

    assert!(outcome.is_err(), "the injected panic must have unwound");

    let leaked = subdir.borrow().clone().expect("subdir path was captured");
    assert!(
        !leaked.exists(),
        "merge temp subdir must be gone after an unwind: {}",
        leaked.display()
    );
    assert!(
        merge_subdirs(parent.path()).is_empty(),
        "no merge temp subdir may survive an unwind, found {:?}",
        merge_subdirs(parent.path())
    );
}

/// A *successful* merge must also leave nothing behind — the common case, and
/// the one the old success-only cleanup already handled. Asserted separately so
/// a regression in either direction (leak, or over-eager deletion of the
/// merged output) is distinguishable.
#[test]
fn successful_merge_leaves_no_shards() {
    let parent = TempDir::new().unwrap();
    let inputs = write_merge_inputs(parent.path());
    let output = parent.path().join("merged.rkdb");

    let mut merger = ExternalSortMerger::new(
        inputs,
        parent.path().to_path_buf(),
        1024,
        1,
        "auto".to_string(),
        false,
    )
    .unwrap();
    let subdir = merger.merge_temp_subdir_path().unwrap().to_path_buf();
    merger.external_sort_merge(&output).unwrap();

    assert!(output.exists(), "the merge must still produce its output");
    drop(merger);

    assert!(
        !subdir.exists(),
        "merge temp subdir must be gone after a successful merge: {}",
        subdir.display()
    );
    assert!(merge_subdirs(parent.path()).is_empty());
}

/// Two merges running at once must not be able to reach each other's shards
/// (threat T-03-06). Both mergers here are constructed over the *same* inputs
/// and the *same* parent temp dir — the collision the flat naming scheme made
/// possible before D-06.
#[test]
fn two_concurrent_merges_do_not_collide() {
    let parent = TempDir::new().unwrap();
    let inputs = write_merge_inputs(parent.path());

    let (subdir_a, merger_a, subdir_b, merger_b) = std::thread::scope(|scope| {
        let a = scope.spawn({
            let inputs = inputs.clone();
            let parent = parent.path().to_path_buf();
            move || start_merger(inputs, parent)
        });
        let b = scope.spawn({
            let inputs = inputs.clone();
            let parent = parent.path().to_path_buf();
            move || start_merger(inputs, parent)
        });
        let (subdir_a, merger_a) = a.join().unwrap();
        let (subdir_b, merger_b) = b.join().unwrap();
        (subdir_a, merger_a, subdir_b, merger_b)
    });

    assert_ne!(
        subdir_a, subdir_b,
        "concurrent merges must not share a temp subdir"
    );
    assert_eq!(
        merge_subdirs(parent.path()).len(),
        2,
        "both merges must still own a live subdir"
    );
    // Both shards still exist: neither merge clobbered or deleted the other.
    assert!(subdir_a.join("ext_sort_AAAA_file_000.tmp").exists());
    assert!(subdir_b.join("ext_sort_AAAA_file_000.tmp").exists());

    drop(merger_a);
    drop(merger_b);

    assert!(
        !subdir_a.exists() && !subdir_b.exists(),
        "both merge temp subdirs must be cleaned up on drop"
    );
    assert!(merge_subdirs(parent.path()).is_empty());
}

/// Build a merger over `inputs`/`parent` and plant a shard inside its subdir.
///
/// The merger is returned alongside the subdir path so the caller can keep it
/// alive while asserting that neither merge disturbed the other's shards.
fn start_merger(inputs: Vec<PathBuf>, parent: PathBuf) -> (PathBuf, ExternalSortMerger) {
    let merger =
        ExternalSortMerger::new(inputs, parent, 1024, 1, "auto".to_string(), false).unwrap();
    let subdir = merger
        .merge_temp_subdir_path()
        .expect("merger owns a temp subdir")
        .to_path_buf();
    std::fs::write(subdir.join("ext_sort_AAAA_file_000.tmp"), b"shard").unwrap();
    (subdir, merger)
}

/// The sweep is only a defense if something actually calls it. This asserts the
/// wiring: an orphan dropped into `config.temp_dir` is gone after a plain
/// `RKDatabase::merge_databases` call.
///
/// The merge is deliberately routed to the **in-memory** path, which never
/// touches `temp_dir` for anything else — so the orphan's disappearance can
/// only be attributed to the sweep at the top of the dispatch, not to some
/// side effect of the merge strategy.
#[test]
fn merge_databases_sweeps_stale_orphans() {
    let parent = TempDir::new().unwrap();
    let inputs = write_merge_inputs(parent.path());

    let orphan = parent.path().join(format!("{}orphan", MERGE_TEMP_PREFIX));
    std::fs::create_dir_all(&orphan).unwrap();
    std::fs::write(orphan.join("ext_sort_ACGT_file_000.tmp"), b"orphan").unwrap();
    backdate(&orphan, DEFAULT_MERGE_TEMP_TTL + Duration::from_secs(60));

    let config = MergeConfig {
        temp_dir: parent.path().to_path_buf(),
        merge_mode: "memory".to_string(),
        use_prefix_cache: false,
        keep_intermediate: false,
        // Comfortably above the 200-k-mer input's estimate so the in-memory
        // path is admissible (03-01's D-02 reject does not fire).
        max_memory_usage: 64 * 1024 * 1024,
        ..Default::default()
    };

    RKDatabase::merge_databases(&inputs, &config).expect("merge should succeed");

    assert!(
        !orphan.exists(),
        "merge_databases must sweep stale merge temp dirs on entry ({} left behind)",
        orphan.display()
    );
}

/// Recursively collect `*.tmp` files under `root` — the shard-leftover probe
/// for the public-entry-point release test below.
fn walk_tmp_shards(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let is_dir = entry.file_type().map(|ft| ft.is_dir()).unwrap_or(false);
            if is_dir {
                stack.push(path);
            } else if path.extension().and_then(|e| e.to_str()) == Some("tmp") {
                out.push(path);
            }
        }
    }
    out
}

/// END-TO-END count conservation across a real prefix-cache merge (plan 03-11,
/// the non-tautological version of "possible duplicates or loss").
///
/// **DISJOINT inputs are REQUIRED here.** This test compares the INPUT total
/// against the OUTPUT total, so any k-mer present in both inputs would be
/// collapsed by the per-bucket `HashMap<u128, u32>` and the sum would
/// legitimately shrink — a false "loss". Task 1's in-band check in
/// `concatenate_final_output` (`merged_records_recorded` and
/// `non_empty_buckets_recorded` vs `buckets_seen`) is the one that holds for
/// OVERLAPPING inputs, because it compares the bucket phase against the
/// concatenation rather than input against output. Do not extend this test to
/// overlapping inputs and read the resulting mismatch as a bug.
///
/// **What this does NOT cover:** it is a NECESSARY, not SUFFICIENT, condition.
/// A lost bucket, a truncated copy, or a swallowed error all make the numbers
/// disagree, so this is a genuine end-to-end witness — but it cannot localize
/// the fault, which is exactly why Task 1's in-band check exists alongside it.
#[test]
fn prefix_cache_merge_conserves_the_total_kmer_count() {
    let parent = TempDir::new().unwrap();

    // Two DISJOINT k-mer sets at k=21, canonical. Widely separated index ranges
    // of the base-4 test encoder place the sets in different regions of k-mer
    // space; disjointness is ASSERTED below, not assumed.
    let keys_a: Vec<u128> = generate_kmer_sequence(0, 200, K);
    let keys_b: Vec<u128> = generate_kmer_sequence(1_000_000, 200, K);

    // Prove disjointness at the CANONICAL key level — the level the merge
    // actually deduplicates on — so canonicalization cannot silently collapse
    // a k-mer from one input into the other.
    let canon = |k: u128| canonical_kmer_u128(k, K as usize).unwrap();
    let set_a: std::collections::HashSet<u128> = keys_a.iter().map(|&k| canon(k)).collect();
    let set_b: std::collections::HashSet<u128> = keys_b.iter().map(|&k| canon(k)).collect();
    assert!(
        set_a.is_disjoint(&set_b),
        "conservation test requires DISJOINT canonical k-mer sets"
    );
    assert_eq!(set_a.len(), 200, "input A must hold 200 distinct k-mers");
    assert_eq!(set_b.len(), 200, "input B must hold 200 distinct k-mers");

    let pairs_a: Vec<(u128, u32)> = keys_a.iter().map(|&k| (k, 1)).collect();
    let pairs_b: Vec<(u128, u32)> = keys_b.iter().map(|&k| (k, 1)).collect();
    let db_a = create_database_from_kmers(pairs_a, K, true, true).unwrap();
    let db_b = create_database_from_kmers(pairs_b, K, true, true).unwrap();
    let path_a = parent.path().join("disjoint_a.rkdb");
    let path_b = parent.path().join("disjoint_b.rkdb");
    db_a.write_to_file(&path_a).unwrap();
    db_b.write_to_file(&path_b).unwrap();

    // The expected total comes from the PRODUCTION estimator, not a literal.
    let est_a = RKDatabase::estimate_total_kmers(&path_a).unwrap();
    let est_b = RKDatabase::estimate_total_kmers(&path_b).unwrap();

    let config = MergeConfig {
        temp_dir: parent.path().to_path_buf(),
        merge_mode: "auto".to_string(),
        use_prefix_cache: true,
        keep_intermediate: false,
        max_memory_usage: 64 * 1024 * 1024,
        ..Default::default()
    };
    let merged = RKDatabase::merge_databases(&[path_a, path_b], &config)
        .expect("prefix-cache merge over disjoint inputs must succeed");

    assert_eq!(
        merged.header.total_kmers,
        est_a + est_b,
        "a prefix-cache merge over DISJOINT inputs must conserve the total k-mer count"
    );
}

/// The sweep's NEW loose-chunk file branch (plan 03-11, MERGE-03's other half):
/// a STALE `rustkmer_sort_*.chunk` is reclaimed, a FRESH one is left alone, and
/// a SYMLINK of the same name is refused. The TTL is driven through the
/// parameter so SELECTION and REFUSAL are proven independently of the clock.
/// Uses the file's EXISTING `backdate()` helper — no new time-manipulation
/// dependency.
#[test]
fn sweep_reclaims_stale_loose_chunk_files() {
    let dir = TempDir::new().unwrap();
    let pid = std::process::id();
    let micros = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_micros();
    // The exact shape TempFileManager::create_temp_file writes:
    // rustkmer_<operation>_<pid>_<micros>_<id>.chunk with operation = "sort".
    let chunk = dir
        .path()
        .join(format!("rustkmer_sort_{}_{}_0.chunk", pid, micros));

    // 1. STALE + zero TTL => reclaimed.
    std::fs::write(&chunk, b"stale chunk bytes").unwrap();
    backdate(&chunk, DEFAULT_MERGE_TEMP_TTL + Duration::from_secs(60));
    sweep_stale_merge_dirs(dir.path(), Duration::from_secs(0));
    assert!(!chunk.exists(), "a stale loose chunk must be reclaimed");

    // 2. FRESH + one-year TTL => survives. A sweep that deleted live chunks
    //    would corrupt a merge running RIGHT NOW (T-03-46).
    std::fs::write(&chunk, b"fresh chunk bytes").unwrap();
    sweep_stale_merge_dirs(dir.path(), Duration::from_secs(60 * 60 * 24 * 365));
    assert!(
        chunk.exists(),
        "a fresh loose chunk must survive a one-year TTL"
    );

    // 3. SYMLINK carrying the chunk prefix => refused, target untouched
    //    (T-03-07's refusal extended to the file branch).
    #[cfg(unix)]
    {
        let sentinel_dir = TempDir::new().unwrap();
        let sentinel = sentinel_dir.path().join("sentinel.txt");
        std::fs::write(&sentinel, b"do not delete").unwrap();

        let link = dir
            .path()
            .join(format!("rustkmer_sort_{}_{}_1.chunk", pid, micros));
        std::os::unix::fs::symlink(&sentinel, &link).unwrap();
        // Make the symlink definitively older than the sweep's `now - 0` cutoff
        // so it reaches the file_type() gate (a fresh symlink could be skipped
        // by the TTL instead, which would not prove the refusal). std cannot
        // set a symlink's own mtime without following it, so age it by wall
        // clock across a timer tick.
        std::thread::sleep(Duration::from_millis(20));

        sweep_stale_merge_dirs(dir.path(), Duration::from_secs(0));
        assert!(
            link.exists(),
            "a symlink carrying the chunk prefix must be refused, not deleted"
        );
        assert!(
            sentinel.exists(),
            "the sweep must not follow the symlink to delete its target"
        );
    }
}

/// The D-06 peak-disk optimization through the PUBLIC entry point (plan 03-11):
/// after a SUCCESSFUL prefix-cache merge with `keep_intermediate: false`, no
/// `*.tmp` shard survives. The FAILED-bucket half — shards preserved and an
/// `Err` returned — lives next to the private decision it tests, in
/// `prefix_cache_merge.rs`'s unit module (`failed_bucket_aborts_the_merge_with_err`);
/// an integration binary cannot reach `merge_prefix_buckets`, so it is NOT
/// duplicated here with a weaker assertion.
#[test]
fn successful_prefix_merge_releases_its_shards() {
    let parent = TempDir::new().unwrap();
    let inputs = write_merge_inputs(parent.path());

    let config = MergeConfig {
        temp_dir: parent.path().to_path_buf(),
        merge_mode: "auto".to_string(),
        use_prefix_cache: true,
        keep_intermediate: false,
        max_memory_usage: 64 * 1024 * 1024,
        ..Default::default()
    };
    let merged =
        RKDatabase::merge_databases(&inputs, &config).expect("successful prefix-cache merge");
    assert!(
        merged.header.total_kmers > 0,
        "the merge must produce k-mers"
    );

    // The merger and its RAII subdir are dropped inside merge_databases, so the
    // subdir must be gone — and a fortiori no *.tmp shard anywhere under the
    // shared temp_dir.
    assert!(
        merge_subdirs(parent.path()).is_empty(),
        "no merge temp subdir may survive a successful merge"
    );
    let leftover = walk_tmp_shards(parent.path());
    assert!(
        leftover.is_empty(),
        "no *.tmp shard may survive a successful prefix-cache merge: {:?}",
        leftover
    );
}

/// CR-01 conservation gate (plan 03-12): forces the per-bucket STREAMING
/// route on a >4 MB single-bucket shard and differentials against BOTH the
/// input counts and the memory route on identical inputs.
///
/// The existing `prefix_cache_merge_conserves_the_total_kmer_count` uses
/// auto+64MB, which selects the per-bucket HASHMAP (a 6 MB shard is under the
/// 64 MB auto threshold) and cannot see CR-01. Here `use_prefix_cache: true`
/// selects the PrefixCache route (`resolve_merge_route` returns it BEFORE the
/// merge_mode route check, format.rs) and `merge_mode: "streaming"` forces
/// `merge_single_prefix_streaming` — the route whose batch reader dropped the
/// partial-record tail at every ~4 MB boundary, silently losing k-mers while
/// exiting 0.
#[test]
fn prefix_cache_streaming_conserves_multi_batch_shard() {
    let parent = TempDir::new().unwrap();

    // 300,000 DISTINCT k=21 k-mers pinned to ONE bucket: encode_test_kmer(i,17)
    // fills bits 0..33; <<8 places that varying 17-base prefix above a fixed
    // low byte 0x55 (bases C,C,C,C LSB-first). get_prefix_4mer is kmer & 0xFF,
    // so every key lands in bucket 85 ("CCCC"); 4^17 >> 300,000 guarantees
    // distinctness. canonical=false keeps bucketing the plain mask so no
    // canonicalization moves keys between buckets.
    let big_pairs: Vec<(u128, u32)> = (0..300_000u64)
        .map(|i| {
            let kmer = (common::encode_test_kmer(i, 17) << 8) | 0x55;
            (kmer, (i % 1000 + 1) as u32)
        })
        .collect();
    // Second small input in OTHER buckets (low bytes 0xAA..0xB0 -> buckets
    // 170..176) so concatenation across buckets is exercised. Disjoint from
    // the big set by construction (different low byte); asserted below.
    let small_pairs: Vec<(u128, u32)> = (0..200u64)
        .map(|i| {
            let kmer = (common::encode_test_kmer(i, 17) << 8) | (0xAAu128 + (i % 7) as u128);
            (kmer, (i % 1000 + 1) as u32)
        })
        .collect();

    let big_set: std::collections::HashSet<u128> = big_pairs.iter().map(|&(k, _)| k).collect();
    assert_eq!(
        big_set.len(),
        300_000,
        "big input must hold 300,000 distinct k-mers"
    );
    let small_set: std::collections::HashSet<u128> = small_pairs.iter().map(|&(k, _)| k).collect();
    assert_eq!(
        small_set.len(),
        200,
        "small input must hold 200 distinct k-mers"
    );
    assert!(
        big_set.is_disjoint(&small_set),
        "inputs must be disjoint so counts are conserved, not summed"
    );
    for &(k, _) in &big_pairs {
        assert_eq!((k & 0xFF) as usize, 85, "big input must pin to bucket 85");
    }

    let db_big = create_database_from_kmers(big_pairs.clone(), K, false, true).unwrap();
    let db_small = create_database_from_kmers(small_pairs.clone(), K, false, true).unwrap();
    let path_big = parent.path().join("streaming_big.rkdb");
    let path_small = parent.path().join("streaming_small.rkdb");
    db_big.write_to_file(&path_big).unwrap();
    db_small.write_to_file(&path_small).unwrap();
    // One input file -> one 6,000,000-byte bucket-85 shard (> 4 MB -> multi-batch).
    assert_eq!(
        std::fs::metadata(&path_big).unwrap().len(),
        42 + 300_000 * 20,
        "the big input must produce a >4 MB single-bucket shard"
    );

    // The expected total comes from the PRODUCTION estimator, not a literal.
    let expected_total = RKDatabase::estimate_total_kmers(&path_big).unwrap()
        + RKDatabase::estimate_total_kmers(&path_small).unwrap();

    let mut input_map: std::collections::HashMap<u128, u32> = std::collections::HashMap::new();
    for (k, c) in big_pairs.iter().chain(small_pairs.iter()) {
        *input_map.entry(*k).or_insert(0) += c;
    }

    let config = MergeConfig {
        temp_dir: parent.path().to_path_buf(),
        merge_mode: "streaming".to_string(),
        use_prefix_cache: true,
        keep_intermediate: false,
        max_memory_usage: 64 * 1024 * 1024,
        ..Default::default()
    };
    let out_streaming = parent.path().join("merged_streaming.rkdb");
    RKDatabase::merge_databases_to_path(
        &[path_big.clone(), path_small.clone()],
        &config,
        &out_streaming,
    )
    .expect("streaming prefix-cache merge over valid whole-record shards must succeed");
    let merged = RKDatabase::from_file_path(&out_streaming).unwrap();

    // (i) header total equals the production estimator summed over the inputs.
    assert_eq!(
        merged.header.total_kmers, expected_total,
        "streaming merge must conserve the total k-mer count (CR-01 batch-tail loss)"
    );
    assert_eq!(merged.header.total_kmers, 300_000 + 200);

    // (ii) exact multiset conservation: every input k-mer present with its
    // count, no foreign k-mer.
    let streaming_map: std::collections::HashMap<u128, u32> =
        merged.all_kmers().unwrap().into_iter().collect();
    let missing = input_map
        .keys()
        .filter(|k| !streaming_map.contains_key(k))
        .count();
    let foreign = streaming_map
        .keys()
        .filter(|k| !input_map.contains_key(k))
        .count();
    assert_eq!(
        (missing, foreign),
        (0, 0),
        "CR-01: {} input k-mers missing, {} foreign k-mers in the streaming output",
        missing,
        foreign
    );
    assert_eq!(
        streaming_map, input_map,
        "every (kmer, count) must match the input exactly"
    );

    // (iii) DIFFERENTIAL: the memory route (per-bucket hashmap) on the
    // identical inputs must produce the same (kmer, count) map.
    let mem_config = MergeConfig {
        merge_mode: "memory".to_string(),
        ..config.clone()
    };
    let out_memory = parent.path().join("merged_memory.rkdb");
    RKDatabase::merge_databases_to_path(&[path_big, path_small], &mem_config, &out_memory)
        .expect("memory prefix-cache merge over the identical inputs must succeed");
    let memory_map: std::collections::HashMap<u128, u32> = RKDatabase::from_file_path(&out_memory)
        .unwrap()
        .all_kmers()
        .unwrap()
        .into_iter()
        .collect();
    assert_eq!(
        streaming_map, memory_map,
        "streaming and memory routes must agree on identical inputs"
    );
}

/// CR-02 regression gate (plan 03-13): a MIXED canonical+raw prefix-cache
/// merge must store CANONICAL k-mers and collapse the two orientations of one
/// k-mer into ONE record with the summed count, under a truthful
/// canonical=true header — exactly what format.rs:1799 promises ("Mixed
/// canonical modes detected - converting all to canonical mode").
///
/// Pre-fix defect: `split_files_by_prefix` bucketed by the CANONICAL prefix
/// but WROTE the raw k-mer, so S (from the canonical input) and RC(S) (from
/// the raw input) survived the per-bucket dedup as two distinct raw keys:
/// the output carried BOTH orientations under a header claiming
/// canonical=true — mislabeled and double-counted. Observed RED pre-fix:
/// two records (S,3) and (RC,4) instead of one (CANON,7).
#[test]
fn prefix_cache_mixed_canonical_merge_stores_canonical_and_collapses_orientations() {
    use rustkmer::kmer::encoding::{encode_kmer_bytes_u128, reverse_complement_u128};

    let parent = TempDir::new().unwrap();

    // S and RC(S) built with the PRODUCTION encoders, not hand-computed
    // constants. S is the lexicographically smaller orientation here; the
    // assertion documents that rather than hardcoding it.
    let s = encode_kmer_bytes_u128(b"AAAACCCCGGGGTTTTAAAAA").unwrap();
    let rc = reverse_complement_u128(s, K as usize);
    let canon = canonical_kmer_u128(s, K as usize).unwrap();
    assert_eq!(canon, s.min(rc), "S must be the canonical orientation here");
    assert_ne!(s, rc, "the two orientations must be distinct keys");

    // Input A: canonical DB holding S. Input B: RAW DB holding RC(S).
    let db_a = create_database_from_kmers(vec![(s, 3)], K, true, true).unwrap();
    let db_b = create_database_from_kmers(vec![(rc, 4)], K, false, true).unwrap();
    let path_a = parent.path().join("mixed_canonical_a.rkdb");
    let path_b = parent.path().join("mixed_raw_b.rkdb");
    db_a.write_to_file(&path_a).unwrap();
    db_b.write_to_file(&path_b).unwrap();

    // Small shards -> per-bucket hashmap; the defect lives in the shared
    // `split_files_by_prefix`, so it is route-independent.
    let config = MergeConfig {
        temp_dir: parent.path().to_path_buf(),
        use_prefix_cache: true,
        merge_mode: "auto".to_string(),
        max_memory_usage: 64 * 1024 * 1024,
        keep_intermediate: false,
        ..Default::default()
    };
    let out = parent.path().join("mixed_merged.rkdb");
    let summary = RKDatabase::merge_databases_to_path(&[path_a, path_b], &config, &out)
        .expect("mixed canonical+raw prefix-cache merge must succeed");
    assert!(summary.canonical, "the merge advertises canonical output");

    let merged = RKDatabase::from_file_path(&out).unwrap();
    assert!(
        merged.header.canonical,
        "the output header must claim canonical=true (the format.rs:1799 promise)"
    );
    // EXACTLY ONE record: the canonical k-mer with the SUMMED count (3+4).
    assert_eq!(
        merged.all_kmers().unwrap(),
        vec![(canon, 7)],
        "CR-02: both orientations must collapse to ONE canonical record with the summed count"
    );
    // total_kmers is the RECORD count (IN-03, locked by 03-16), NOT the sum
    // of counts: one collapsed record -> 1. The plan text said 7 here, which
    // contradicts that semantics — see the 03-13 SUMMARY deviation note.
    assert_eq!(merged.header.total_kmers, 1);
    assert_eq!(summary.total_kmers, 1);
}

/// CR-02 control (plan 03-13): a PURE-RAW merge (all inputs canonical=false)
/// must NOT be forced into canonicalization — both orientations survive as
/// separate records under canonical=false. This pins the fix to the
/// advertised canonical output, not a blanket behaviour change. GREEN both
/// pre-fix and post-fix.
#[test]
fn prefix_cache_pure_raw_merge_does_not_force_canonicalization() {
    use rustkmer::kmer::encoding::{encode_kmer_bytes_u128, reverse_complement_u128};

    let parent = TempDir::new().unwrap();
    let s = encode_kmer_bytes_u128(b"AAAACCCCGGGGTTTTAAAAA").unwrap();
    let rc = reverse_complement_u128(s, K as usize);
    assert_ne!(s, rc, "the two orientations must be distinct keys");

    // BOTH inputs raw: no canonical promise is made, none may be forced.
    let db_a = create_database_from_kmers(vec![(s, 3)], K, false, true).unwrap();
    let db_b = create_database_from_kmers(vec![(rc, 4)], K, false, true).unwrap();
    let path_a = parent.path().join("pure_raw_a.rkdb");
    let path_b = parent.path().join("pure_raw_b.rkdb");
    db_a.write_to_file(&path_a).unwrap();
    db_b.write_to_file(&path_b).unwrap();

    let config = MergeConfig {
        temp_dir: parent.path().to_path_buf(),
        use_prefix_cache: true,
        merge_mode: "auto".to_string(),
        max_memory_usage: 64 * 1024 * 1024,
        keep_intermediate: false,
        ..Default::default()
    };
    let out = parent.path().join("pure_raw_merged.rkdb");
    let summary = RKDatabase::merge_databases_to_path(&[path_a, path_b], &config, &out)
        .expect("pure-raw prefix-cache merge must succeed");
    assert!(!summary.canonical, "a pure-raw merge must stay raw");

    let merged = RKDatabase::from_file_path(&out).unwrap();
    assert!(
        !merged.header.canonical,
        "no forced canonicalization on a pure-raw merge"
    );
    // BOTH records survive, sorted by key (the output is always sorted).
    let mut expected = vec![(s, 3u32), (rc, 4u32)];
    expected.sort_by_key(|(k, _)| *k);
    assert_eq!(
        merged.all_kmers().unwrap(),
        expected,
        "a pure-raw merge must keep both orientations as distinct records"
    );
    assert_eq!(merged.header.total_kmers, 2);
    assert_eq!(summary.total_kmers, 2);
}
