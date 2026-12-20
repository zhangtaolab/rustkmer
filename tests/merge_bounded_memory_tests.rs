//! Bounded-memory proof for the streaming merge route — closes the
//! substantive half of **CR-02** (gap **G2b**, plan 03-10).
//!
//! ## The gap
//!
//! The streaming route existed precisely for inputs that do not fit in RAM,
//! yet its pre-fix body drained the whole merged stream into
//! `sorted_kmers: Vec<(u128, u32)>` and then called `from_kmer_pairs`, which
//! built a THIRD full copy as a `Vec<KmerEntry>`. At N = 1,000,000 records
//! that is 32,000,000 B + 32,000,000 B = **64,000,000 B resident at peak** —
//! roughly 2x the dataset, on the path chosen because the dataset did not
//! fit. Plan 03-10 replaced the accumulation with an entry-by-entry writer
//! (`merge_databases_streaming_to_path`); this binary is the executable
//! evidence that the replacement is actually bounded.
//!
//! ## The measurement method — and why the bound comes from the CHUNK, not N
//!
//! `streaming_merge_peak_memory_is_bounded_by_chunk_not_dataset` reads
//! `VmRSS` from `/proc/self/status` before the merge, samples it on a
//! 500 us poll thread WHILE `merge_databases_to_path` runs, and asserts the
//! PEAK resident delta is below `RSS_BOUND_BYTES` (the endpoint delta is
//! printed alongside). Peak, not endpoint: the pre-fix accumulator is
//! dropped before the function returns, so only a during-merge sample can
//! observe the moment both full-dataset copies are alive.
//! **The bound is derived from the `chunk_size` this test
//! PINS, not from the dataset size N** — that is the whole design:
//!
//! - Post-fix working set is O(chunk): `DatabaseStreamIterator::next`
//!   allocates `Vec::with_capacity(min(chunk_size, remaining))` of
//!   `KmerEntry`, and `size_of::<KmerEntry>()` is 32 (a 16-byte `u128` at
//!   align 16, a 4-byte `u32`, 4 bytes tail padding). With the pinned
//!   `CHUNK_ENTRIES = 50_000` that is 1,600,000 B per chunk load, plus one
//!   `BufWriter` and the run-head heap (one entry + one 8 KB `BufReader` per
//!   chunk file). `RSS_BOUND_BYTES = 4 * CHUNK_BYTES = 6,400,000 B` gives 4x
//!   headroom over a single chunk load.
//! - Pre-fix peak was O(N): 64,000,000 B at N = 1,000,000 — **10x the
//!   threshold**, on the far side of it. The two implementations land on
//!   opposite sides of the bound, which is the only property that makes this
//!   test a discriminator.
//!
//! An earlier revision of the plan asserted an N-relative threshold (a
//! fifth of the dataset bytes) while never pinning `chunk_size`, inheriting
//! `MergeConfig::default().chunk_size = 50_000_000` — a 32 MB chunk Vec,
//! 6.4x over its own threshold. That bound could not pass on a correct
//! implementation. It is withdrawn; the bound here is a property of the
//! pinned chunk size and must never be loosened to accommodate a smaller
//! fixture.
//!
//! ## Running this binary
//!
//! The RSS measurement is PROCESS-GLOBAL. IN-03 (plan 03-16): the binary now
//! SERIALIZES ITSELF in-code — every `#[test]` takes the shared `SERIAL`
//! mutex as its first statement and holds it for the whole body (including
//! the RSS sampler spawn/join), so no sibling test can allocate during the
//! measurement window and the gate is valid under bare `cargo test` (default
//! parallelism). `--test-threads=1`
//! (`cargo test --test merge_bounded_memory_tests -- --test-threads=1`)
//! remains recommended for clarity but is no longer required for validity.
//! The measurement body is gated on `#[cfg(target_os = "linux")]` because it
//! reads `/proc/self/status`.
//!
//! The remaining tests guard the refactor's contracts: the streaming
//! header equals the `from_kmer_pairs` header field for field (DENSE-02,
//! including `file_size == 0`), the two public entry points agree byte for
//! byte on all three routes, the 03-01 nonexistent-`temp_dir` route probe
//! still flips outcomes through the new entry point, the in-memory route
//! still sweeps stale orphans (MERGE-03), and the prefix-cache rename
//! handoff leaves no intermediate behind.
//!
//! No `unsafe`, no pyo3, no new dependencies.

mod common;

use common::create_test_database;
use rustkmer::database::format::{KmerEntry, RKDatabase};
use rustkmer::database::merge_config::{MergeConfig, MergeStrategy};
use rustkmer::database::temp_lifecycle::{DEFAULT_MERGE_TEMP_TTL, MERGE_TEMP_PREFIX};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tempfile::TempDir;

/// IN-03 (plan 03-16, threat T-03-62): binary-wide serialization guard.
/// VmRSS is PROCESS-GLOBAL, so any sibling test allocating during the
/// measurement window inflates the peak and can flake the bounded-memory
/// gate under bare `cargo test` (default parallelism). Every `#[test]` in
/// this binary takes this lock as its FIRST statement and holds it for the
/// whole body, so the measurement is valid without `--test-threads=1`.
/// `Mutex::new` is const; a poisoned lock is recovered via `into_inner()` so
/// one panicking test does not wedge the rest.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The chunk size this binary PINS on every measured config. The bound below
/// is derived from it — never from N, never from `MergeConfig::default()`.
const CHUNK_ENTRIES: usize = 50_000; // 50k KmerEntry per chunk Vec
/// `size_of::<KmerEntry>()`: 16-byte u128 (align 16) + 4-byte u32 + 4 padding.
const KMER_ENTRY_BYTES: usize = 32;
/// One pinned chunk load: 50,000 * 32 = 1,600,000 B.
const CHUNK_BYTES: u64 = (CHUNK_ENTRIES * KMER_ENTRY_BYTES) as u64;
/// 4x headroom over one chunk load: 6,400,000 B. The pre-fix O(N) peak at
/// N = 1,000,000 was 64,000,000 B — 10x this bound.
const RSS_BOUND_BYTES: u64 = CHUNK_BYTES * 4;
/// Dataset size for the measurement: 20 pinned chunks' worth of records.
const N: usize = 1_000_000;
// The fixture must be larger than one pinned chunk, or the bound is not
// being tested at all. Enforced at COMPILE time (clippy::assertions_on_constants
// rejects the runtime form under -D warnings, and a const gate is stronger).
const _: () = assert!(CHUNK_ENTRIES < N);
/// k for every fixture in this binary (inside the D-13 matrix).
const K: u8 = 21;
/// A budget no fixture in this binary approaches (1 GiB).
const HUGE_BUDGET_BYTES: usize = 1 << 30;

/// Read the process's resident set size in bytes from `/proc/self/status`.
#[cfg(target_os = "linux")]
fn vm_rss_bytes() -> u64 {
    let status =
        std::fs::read_to_string("/proc/self/status").expect("read /proc/self/status for VmRSS");
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            let kb: u64 = rest
                .trim()
                .trim_end_matches("kB")
                .trim()
                .parse()
                .expect("parse VmRSS kB value");
            return kb * 1024;
        }
    }
    panic!("VmRSS line not found in /proc/self/status");
}

/// A temp directory path that does not exist — the 03-01 route probe.
/// Same shape as `tests/merge_routing_tests.rs::missing_temp_dir`.
fn missing_temp_dir(root: &Path) -> PathBuf {
    root.join("this_temp_dir_does_not_exist")
}

/// Assert `err` is the streaming route's temp-chunk-creation failure — BOTH
/// halves of the real signature, inherited from
/// `tests/merge_routing_tests.rs::assert_streaming_route_proved` (the 03-07
/// fix of the weak `contains("temp")` form).
fn assert_streaming_route_proved(err: &rustkmer::ProcessingError, missing: &Path) {
    let msg = err.to_string();
    let missing_name = missing
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    assert!(
        msg.contains("Failed to create temp file"),
        "expected the streaming route's chunk-creation failure; the message must name the \
         operation that only the streaming path performs. Got: {}",
        msg
    );
    assert!(
        !missing_name.is_empty() && msg.contains(&missing_name),
        "the failure must name the nonexistent temp dir '{}' we pointed the route probe at, \
         proving the streaming path was entered rather than some other failure. Got: {}",
        missing_name,
        msg
    );
}

/// Which merge implementation a config dispatches to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    InMemory,
    Streaming,
    PrefixCache,
}

/// Observe — never assume — which route a config takes, using the
/// nonexistent-`temp_dir` probe exactly as
/// `tests/dense_merge_integration_tests.rs::assert_route` does. The
/// in-memory path never touches `temp_dir` (Ok); the streaming path must
/// create a chunk file there (Err with the chunk-creation signature); the
/// prefix-cache path must create its RAII subdir / output there (Err naming
/// the missing directory).
fn assert_route(label: &str, inputs: &[PathBuf], config: &MergeConfig, expected: Route) {
    let probe = MergeConfig {
        temp_dir: missing_temp_dir(&config.temp_dir),
        ..config.clone()
    };
    let outcome = RKDatabase::merge_databases(inputs, &probe);
    match expected {
        Route::InMemory => {
            assert!(
                outcome.is_ok(),
                "{}: the in-memory route never touches temp_dir, so the probe must succeed; \
                 got {:?} — every assertion below would be vacuous on the wrong path",
                label,
                outcome.err().map(|e| e.to_string())
            );
        }
        Route::Streaming => {
            let err = outcome.expect_err(&format!(
                "{}: the streaming route must fail to create a chunk in the nonexistent \
                 temp_dir — an Ok means the probe observed the in-memory path",
                label
            ));
            assert_streaming_route_proved(&err, &probe.temp_dir);
        }
        Route::PrefixCache => {
            let err = outcome.expect_err(&format!(
                "{}: the prefix-cache route must fail to create its temp subdir/output in \
                 the nonexistent temp_dir — an Ok means the probe observed the in-memory path",
                label
            ));
            let msg = err.to_string();
            let missing_name = probe
                .temp_dir
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            assert!(
                !missing_name.is_empty() && msg.contains(&missing_name),
                "{}: the prefix-cache failure must name the nonexistent temp dir '{}'. Got: {}",
                label,
                missing_name,
                msg
            );
        }
    }
}

/// Backdate `path`'s mtime by `age` — the same 6-line `File::set_times`
/// technique `tests/merge_cleanup_tests.rs:150` proves works, duplicated
/// here rather than shared because a `tests/common` helper would be a
/// cross-wave coupling for six lines.
fn backdate(path: &Path, age: Duration) {
    let handle = std::fs::File::open(path).expect("open for mtime update");
    let modified = std::time::SystemTime::now() - age;
    handle
        .set_times(std::fs::FileTimes::new().set_modified(modified))
        .unwrap_or_else(|e| panic!("backdate {}: {}", path.display(), e));
}

/// Write a sorted, canonical `.rkdb` from explicit pairs and return its path.
fn write_pairs_db(dir: &Path, name: &str, pairs: &[(u128, u32)]) -> anyhow::Result<PathBuf> {
    let db = RKDatabase::from_kmer_pairs(pairs.to_vec(), K, true, true)?;
    let path = dir.join(name);
    db.to_file_path(&path)?;
    Ok(path)
}

/// Two small overlapping inputs with varied counts, so count-summing is
/// observable (the `merge_route_parity_tests.rs` fixture shape: deterministic
/// k-mers, literal counts at the call site).
fn small_inputs(dir: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let a: Vec<(u128, u32)> = (0..200u64)
        .map(|i| (common::encode_test_kmer(i, K), (i % 97 + 1) as u32))
        .collect();
    let b: Vec<(u128, u32)> = (100..300u64)
        .map(|i| (common::encode_test_kmer(i, K), (i % 53 + 1) as u32))
        .collect();
    let mut a = a;
    let mut b = b;
    a.sort_by_key(|(k, _)| *k);
    b.sort_by_key(|(k, _)| *k);
    Ok(vec![
        write_pairs_db(dir, "a.rkdb", &a)?,
        write_pairs_db(dir, "b.rkdb", &b)?,
    ])
}

/// A `merge_mode: "auto"` config whose budget is provably BELOW the estimate
/// for `inputs` — the 03-04 discipline: derive the budget from
/// `RKDatabase::estimate_total_kmers` + the production per-k-mer model, then
/// ASSERT the estimate exceeds it, so a shrunken fixture fails loudly
/// instead of silently measuring the in-memory path.
fn over_budget_config(temp_dir: &Path, inputs: &[PathBuf]) -> anyhow::Result<MergeConfig> {
    let mut estimated_kmers: u64 = 0;
    for path in inputs {
        estimated_kmers = estimated_kmers.saturating_add(RKDatabase::estimate_total_kmers(path)?);
    }
    let estimated_bytes =
        RKDatabase::estimated_bytes_for_route(MergeStrategy::InMemory, estimated_kmers);
    assert!(
        estimated_bytes > 0,
        "inputs must hold k-mers for the MERGE-02 hard route to be reachable"
    );
    let budget = (estimated_bytes - 1) as usize;
    assert!(
        estimated_bytes > budget as u64,
        "the derived estimate ({} B) must EXCEED the budget ({} B), or the hard route \
         never fires and the measurement would silently cover the in-memory path",
        estimated_bytes,
        budget
    );
    Ok(MergeConfig {
        max_memory_usage: budget,
        chunk_size: 8,
        temp_dir: temp_dir.to_path_buf(),
        merge_mode: "auto".to_string(),
        ..Default::default()
    })
}

/// THE measurement (CR-02 / G2b, threat T-03-38).
///
/// A 1,000,000-k-mer streaming merge with `chunk_size` PINNED to 50,000
/// entries must add less than `4 * CHUNK_ENTRIES * size_of::<KmerEntry>()`
/// = 6,400,000 B of resident memory. The pre-fix accumulating body added
/// `2 * 1_000_000 * size_of::<(u128, u32)>()` = 64,000,000 B — ten times the
/// bound. This test was observed RED against that restored body (see the
/// plan-03-10 SUMMARY for the measured number).
///
/// VmRSS is process-global; the binary-wide `SERIAL` guard (IN-03) makes the
/// measurement valid under bare `cargo test` — `--test-threads=1` is
/// recommended for clarity, not required.
#[test]
#[cfg(target_os = "linux")]
fn streaming_merge_peak_memory_is_bounded_by_chunk_not_dataset() -> anyhow::Result<()> {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // CHUNK_ENTRIES < N is enforced at compile time (see the const gate above).
    // Pin the layout the bound arithmetic assumes.
    assert_eq!(
        std::mem::size_of::<KmerEntry>(),
        KMER_ENTRY_BYTES,
        "KmerEntry must stay 32 bytes or the chunk-derived bound is wrong"
    );

    let dir = TempDir::new()?;
    let input = dir.path().join("big_input.rkdb");

    // Build the fixture, write it, and DROP the in-memory structure before
    // the baseline so the fixture build does not contaminate the reading.
    let db = create_test_database(N, K, true, true)
        .map_err(|e| anyhow::anyhow!("fixture build failed: {}", e))?;
    db.to_file_path(&input)?;
    drop(db);

    let inputs = vec![input.clone()];
    // PIN the chunk size — the bound is derived from it, never inherited
    // from MergeConfig::default() (whose 50,000,000-entry chunks would make
    // the measurement meaningless).
    let config = MergeConfig {
        chunk_size: CHUNK_ENTRIES,
        ..over_budget_config(dir.path(), &inputs)?
    };

    // Prove the route BEFORE measuring: the probe must observe streaming.
    assert_route("measurement", &inputs, &config, Route::Streaming);

    let baseline = vm_rss_bytes();

    // Sample VmRSS WHILE the merge runs and keep the maximum. An
    // endpoint-only read cannot observe the pre-fix peak: the accumulating
    // body's `sorted_kmers` + `from_kmer_pairs` Vec are dropped before the
    // function returns, so a post-read sees only allocator-retained residue
    // (observed: 16,773,120 B RED, not the ~64,000,000 B true peak). The
    // claim this test guards is about PEAK resident memory — the moment
    // both full-dataset copies are alive inside `from_kmer_pairs` — so the
    // sampler must be running during the merge. Polling every 500 us over a
    // ~1 s merge gives ~2000 samples; the both-copies-alive window lasts
    // milliseconds and is captured many times over.
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let sampler_stop = stop.clone();
    let sampler = std::thread::spawn(move || {
        let mut peak = vm_rss_bytes();
        while !sampler_stop.load(std::sync::atomic::Ordering::Relaxed) {
            let current = vm_rss_bytes();
            if current > peak {
                peak = current;
            }
            std::thread::sleep(std::time::Duration::from_micros(500));
        }
        peak
    });

    let output = dir.path().join("merged.rkdb");
    let summary = RKDatabase::merge_databases_to_path(&inputs, &config, &output)?;

    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let peak = sampler.join().expect("RSS sampler thread panicked");
    let after = vm_rss_bytes();
    let rss_delta_bytes = peak.saturating_sub(baseline);
    let endpoint_delta_bytes = after.saturating_sub(baseline);

    // Always print the figures — a passing run that printed nothing would
    // mean the measurement never executed.
    println!(
        "rss_delta_bytes={} rss_endpoint_delta_bytes={} rss_bound_bytes={} chunk_size={} budget_bytes={} n={}",
        rss_delta_bytes, endpoint_delta_bytes, RSS_BOUND_BYTES, CHUNK_ENTRIES, config.max_memory_usage, N
    );

    assert!(
        rss_delta_bytes < RSS_BOUND_BYTES,
        "streaming merge resident growth {} B must stay under the chunk-derived bound \
         rss_bound={} B (4 * {} entries * {} B/entry; chunk_size pinned to {}, budget {} B, \
         N {}): the route is accumulating the dataset again (pre-fix peak was ~64,000,000 B)",
        rss_delta_bytes,
        RSS_BOUND_BYTES,
        CHUNK_ENTRIES,
        KMER_ENTRY_BYTES,
        CHUNK_ENTRIES,
        config.max_memory_usage,
        N
    );

    // The merge must actually have processed the dataset — a no-op merge
    // would trivially satisfy any memory bound.
    assert_eq!(
        summary.total_kmers, N as u64,
        "the measured merge must have written all N records"
    );
    let header = RKDatabase::read_header_of(&output)?;
    assert_eq!(header.total_kmers, N as u64);
    assert_eq!(
        std::fs::metadata(&output)?.len(),
        42 + (N as u64) * 20,
        "output must be the 42-byte header plus N 20-byte records"
    );

    Ok(())
}

/// DENSE-02 guard (threat T-03-37): the streaming writer's
/// placeholder-then-seek-back header must equal, FIELD BY FIELD, the header
/// `from_kmer_pairs` produces for the same pairs — including `file_size == 0`.
///
/// This replaces the inert `grep -c 'file_size: 0'` criterion: that literal
/// already occurs multiple times in `format.rs`, so no source grep can see a
/// streaming writer that populates a field `from_kmer_pairs` leaves alone.
#[test]
fn streaming_to_path_header_equals_the_from_kmer_pairs_header_field_for_field() -> anyhow::Result<()>
{
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = TempDir::new()?;

    // A few hundred k-mers with varied counts, sorted by k-mer value.
    let mut pairs: Vec<(u128, u32)> = (0..300u64)
        .map(|i| (common::encode_test_kmer(i, K), (i % 97 + 1) as u32))
        .collect();
    pairs.sort_by_key(|(k, _)| *k);
    let input = write_pairs_db(dir.path(), "input.rkdb", &pairs)?;
    let inputs = vec![input];

    // Force streaming explicitly; small chunks so the chunk writer engages.
    let config = MergeConfig {
        max_memory_usage: HUGE_BUDGET_BYTES,
        chunk_size: 8,
        temp_dir: dir.path().to_path_buf(),
        merge_mode: "streaming".to_string(),
        ..Default::default()
    };
    assert_route("header-parity", &inputs, &config, Route::Streaming);

    let output = dir.path().join("streamed.rkdb");
    RKDatabase::merge_databases_to_path(&inputs, &config, &output)?;

    let written = RKDatabase::read_header_of(&output)?;
    let reference_db = RKDatabase::from_kmer_pairs(pairs, K, true, true)?;
    let reference = reference_db.header();

    assert_eq!(written.magic, reference.magic, "magic");
    assert_eq!(written.version, reference.version, "version");
    assert_eq!(written.kmer_size, reference.kmer_size, "kmer_size");
    assert_eq!(written.total_kmers, reference.total_kmers, "total_kmers");
    assert_eq!(written.unique_kmers, reference.unique_kmers, "unique_kmers");
    assert_eq!(written.sorted, reference.sorted, "sorted");
    assert_eq!(written.canonical, reference.canonical, "canonical");
    assert_eq!(written.data_offset, reference.data_offset, "data_offset");
    assert_eq!(written.index_offset, reference.index_offset, "index_offset");
    assert_eq!(written.file_size, reference.file_size, "file_size");
    // Every writer in this crate has always left file_size zero on this
    // route; populating it while streaming would be a silent on-disk format
    // change that the golden fixtures would catch only by accident.
    assert_eq!(written.file_size, 0, "file_size must stay 0 (DENSE-02)");

    Ok(())
}

/// The two public entry points must produce BYTE-IDENTICAL `.rkdb` files on
/// all three routes (threat T-03-39).
///
/// **Actual scope, stated honestly:** after plan 03-10's Part D,
/// `merge_databases`' streaming and prefix-cache branches both delegate to
/// `merge_databases_to_path` and then `from_file_path`/`to_file_path`, so for
/// those two routes this test verifies that the compatibility shim's
/// READ-WRITE ROUND TRIP is lossless. It cannot compare against the pre-plan
/// header, because the pre-plan header is no longer produced by any code
/// path — that header is guarded by
/// `streaming_to_path_header_equals_the_from_kmer_pairs_header_field_for_field`
/// against `from_kmer_pairs`. The in-memory arm is the one where the two
/// entry points genuinely run different code, so it is the one that would
/// catch a shim that stopped delegating.
#[test]
fn to_path_and_in_ram_entry_points_agree_byte_for_byte() -> anyhow::Result<()> {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = TempDir::new()?;
    let inputs = small_inputs(dir.path())?;

    let arms: [(&str, MergeConfig, Route); 3] = [
        (
            "in-memory",
            MergeConfig {
                max_memory_usage: HUGE_BUDGET_BYTES,
                chunk_size: 8,
                temp_dir: dir.path().to_path_buf(),
                merge_mode: "memory".to_string(),
                ..Default::default()
            },
            Route::InMemory,
        ),
        (
            "streaming",
            MergeConfig {
                max_memory_usage: HUGE_BUDGET_BYTES,
                chunk_size: 8,
                temp_dir: dir.path().to_path_buf(),
                merge_mode: "streaming".to_string(),
                ..Default::default()
            },
            Route::Streaming,
        ),
        (
            "prefix-cache",
            MergeConfig {
                max_memory_usage: HUGE_BUDGET_BYTES,
                chunk_size: 8,
                temp_dir: dir.path().to_path_buf(),
                use_prefix_cache: true,
                ..Default::default()
            },
            Route::PrefixCache,
        ),
    ];

    for (label, config, expected) in arms {
        // Prove the route before asserting anything about its output.
        assert_route(label, &inputs, &config, expected);

        let via_to_path = dir.path().join(format!("{}_to_path.rkdb", label));
        let via_in_ram = dir.path().join(format!("{}_in_ram.rkdb", label));

        RKDatabase::merge_databases_to_path(&inputs, &config, &via_to_path)?;
        let merged = RKDatabase::merge_databases(&inputs, &config)?;
        merged.to_file_path(&via_in_ram)?;

        let left = std::fs::read(&via_to_path)?;
        let right = std::fs::read(&via_in_ram)?;
        assert_eq!(
            left,
            right,
            "{}: merge_databases_to_path and merge_databases must produce byte-identical \
             .rkdb output, 42-byte header included ({} vs {} bytes)",
            label,
            left.len(),
            right.len()
        );
    }

    Ok(())
}

/// The 03-01 route probe must survive the refactor: `merge_databases_to_path`
/// with a nonexistent `temp_dir` and a budget that selects streaming must
/// return Err naming the missing directory. If this fails, plan 03-09 and
/// 03-07's route discriminators are broken and `tests/merge_routing_tests.rs`
/// is now vacuous — that is the alarm this test exists to raise.
#[test]
fn streaming_route_probe_survives_the_to_path_entry_point() -> anyhow::Result<()> {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = TempDir::new()?;
    let inputs = small_inputs(dir.path())?;

    // Over-budget under "auto": the MERGE-02 hard route must fire through
    // the NEW entry point, not just through the old shim.
    let mut config = over_budget_config(dir.path(), &inputs)?;
    let missing = missing_temp_dir(dir.path());
    config.temp_dir = missing.clone();

    let output = dir.path().join("never_written.rkdb");
    let err = RKDatabase::merge_databases_to_path(&inputs, &config, &output)
        .expect_err("a streaming merge into a nonexistent temp_dir must fail");
    assert_streaming_route_proved(&err, &missing);

    Ok(())
}

/// MERGE-03's W6 observable: an IN-MEMORY merge through
/// `merge_databases_to_path` still sweeps a stale orphan out of `temp_dir`.
///
/// WHY this test exists: `merge_prologue` is what keeps the in-memory route
/// inside MERGE-03's orphan reclamation. Without this test, a refactor that
/// moved the sweep into `merge_databases_to_path` alone would silently drop
/// it for one of the three routes while the source-shape grep still read 1.
#[test]
fn in_memory_route_still_sweeps_stale_orphans() -> anyhow::Result<()> {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = TempDir::new()?;
    let inputs = small_inputs(dir.path())?;

    // Plant a backdated orphan WITH a file inside, so it is not trivially
    // empty and the sweep must actually remove a non-empty tree.
    let orphan = dir.path().join(format!("{}orphan", MERGE_TEMP_PREFIX));
    std::fs::create_dir_all(&orphan)?;
    std::fs::write(orphan.join("ext_sort_AAAA_file_000.tmp"), b"shard")?;
    backdate(&orphan, DEFAULT_MERGE_TEMP_TTL + Duration::from_secs(60));

    let config = MergeConfig {
        max_memory_usage: HUGE_BUDGET_BYTES,
        chunk_size: 8,
        temp_dir: dir.path().to_path_buf(),
        merge_mode: "memory".to_string(),
        use_prefix_cache: false,
        ..Default::default()
    };
    assert_route("orphan-sweep", &inputs, &config, Route::InMemory);

    let output = dir.path().join("merged.rkdb");
    let summary = RKDatabase::merge_databases_to_path(&inputs, &config, &output)?;
    assert!(
        output.exists(),
        "the in-memory merge must have written output"
    );
    assert!(summary.total_kmers > 0);

    assert!(
        !orphan.exists(),
        "the in-memory route must still sweep a stale orphan: merge_prologue runs the \
         MERGE-03 sweep for EVERY route, and this test is the only thing that observes it"
    );

    Ok(())
}

/// The prefix-cache rename handoff must leave NOTHING behind: after
/// `merge_databases_to_path` returns, neither the shared `temp_dir` nor any
/// `rustkmer-merge-*` RAII subdir may hold an `external_sort_merge_output.tmp`.
/// Extends plan 03-09's reclamation assertion to the new O(1) handoff — after
/// the rename there is nothing left to reclaim, and this test proves it.
#[test]
fn prefix_cache_to_path_leaves_no_intermediate_behind() -> anyhow::Result<()> {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = TempDir::new()?;
    let inputs = small_inputs(dir.path())?;

    let config = MergeConfig {
        max_memory_usage: HUGE_BUDGET_BYTES,
        chunk_size: 8,
        temp_dir: dir.path().to_path_buf(),
        use_prefix_cache: true,
        ..Default::default()
    };
    assert_route("no-intermediate", &inputs, &config, Route::PrefixCache);

    let output = dir.path().join("merged.rkdb");
    let summary = RKDatabase::merge_databases_to_path(&inputs, &config, &output)?;
    assert!(output.exists());
    assert!(summary.total_kmers > 0);

    assert!(
        !dir.path().join("external_sort_merge_output.tmp").exists(),
        "no flat intermediate may remain in the shared temp_dir"
    );
    let mut leftover_subdirs: Vec<String> = Vec::new();
    for entry in std::fs::read_dir(dir.path())? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with(MERGE_TEMP_PREFIX) {
            assert!(
                !entry.path().join("external_sort_merge_output.tmp").exists(),
                "no intermediate may remain in RAII subdir {}",
                entry.path().display()
            );
            leftover_subdirs.push(name);
        }
    }
    // Stronger: the RAII subdir itself must be gone after the merge returns
    // — the rename moved the only file worth keeping out, and Drop reclaimed
    // the rest.
    assert!(
        leftover_subdirs.is_empty(),
        "the prefix-cache RAII subdirs must be dropped when the merge returns; found: {:?}",
        leftover_subdirs
    );

    Ok(())
}
