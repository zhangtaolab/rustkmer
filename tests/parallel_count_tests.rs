//! Phase 2 differential correctness test (PCOUNT-04) — commutativity of integer
//! addition makes 1-vs-N divergence a definitive concurrency bug.
//!
//! Plan 02-04 (decision D-10): this binary owns the pre-refactor count MAP
//! baseline capture. The capture generator (`capture_parallel_count_baseline`)
//! is `#[ignore]`d and run-once — it materialized the committed JSON
//! baselines under `tests/fixtures/parallel_count_baseline/` from the
//! pre-DashMap `KmerCounter` BEFORE plan 02-02 swapped `src/hash/table.rs`
//! to DashMap. The committed JSON is the D-10 ground truth; do NOT regenerate
//! it, or the differential loses its reference.
//!
//! Plan 02-05 (this file): the four differential/baseline/determinism/
//! precedence tests below are UN-ignored and asserting. Together they form the
//! PCOUNT-04 gate:
//!   - `differential_threads_1_vs_n` — 1-worker vs N-worker count-map equality
//!     across the D-13 matrix (the commutativity differential — any divergence
//!     is a lost-update / double-count bug).
//!   - `baseline_matches_current` — D-10 cross-check: post-refactor counts
//!     equal the committed pre-refactor JSON baselines.
//!   - `deterministic_sorted_output` — D-09: default-sorted output is
//!     byte-identical run-to-run despite sharded DashMap iteration
//!     non-determinism.
//!   - `test_thread_resolution` — PCOUNT-01: the D-07 precedence chain
//!     (`--threads > RUSTKMER_THREADS > RAYON_NUM_THREADS > num_cpus`).
//!
//! Baseline format contract (captured by 02-04):
//!   each cell's count map is serialized as a `BTreeMap<u128, u32>` via
//!   `serde_json::to_string_pretty`, which stringifies the u128 keys. This
//!   file deserializes with `serde_json::from_str::<BTreeMap<String, u32>>()`
//!   and parses the keys back to u128. Keep this exact.

// `mod common;` was omitted by 02-04 (the differential stubs did not yet need
// the shared factories). 02-05 still does not need them — the differential
// compares BTreeMap<u128, u32> directly (the order-independent ground truth,
// per the plan-checker W-2 note), not via `databases_have_same_kmers` (which
// takes an `RKDatabase`). Left out so `clippy -D warnings` stays green.

use rustkmer::cli::commands::count::resolve_thread_count_from;
use rustkmer::error::ProcessingError;
use rustkmer::error::ProcessingResult;
use rustkmer::hash::table::KmerCounter;
use rustkmer::kmer::canonical::canonical_kmer_u128;
use rustkmer::kmer::encoding::encode_kmer_bytes_u128;
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier};

/// Fixed, deterministic DNA input used to seed every baseline cell.
///
/// Hardcoded on purpose (D-10 / D-13): the bytes must be reproducible across
/// machines and across the refactor, so the input cannot depend on the OS PRNG
/// or wall clock. The sequences are short, exercise distinct 2-bit codes
/// (A/C/G/T), and produce a handful of collisions (so some count values are
/// \> 1). This is the same input shape as `golden_generate.rs::GOLDEN_INPUT`
/// but kept as a single owned `&str` so the sliding-window loop is
/// straightforward.
const BASELINE_INPUT: &str = "\
ACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTAC\
TTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTT\
ACACACACACACACACACACACACACACACACACACACACACACACACACACACACACACACACAC\
GTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGT\
AAAACCCCGGGGTTTTAAAACCCCGGGGTTTTAAAACCCCGGGGTTTTAAAACCCCGGGGTTTTAA\
GATTACAGATTACAGATTACAGATTACAGATTACAGATTACAGATTACAGATTACAGATTACAGATT";

/// D-13 matrix cell: (k, canonical). Sorted is intentionally NOT a capture
/// axis — the baseline is a count MAP, which is order-independent by
/// construction (Pitfall 5: byte comparison of unsorted sharded output would
/// flake; comparing count maps sidesteps it entirely).
struct Cell {
    k: usize,
    canonical: bool,
}

fn all_cells() -> Vec<Cell> {
    let mut out = Vec::new();
    for &k in &[21usize, 32, 64] {
        for &canonical in &[true, false] {
            out.push(Cell { k, canonical });
        }
    }
    out
}

fn canon_str(canonical: bool) -> &'static str {
    if canonical {
        "canon"
    } else {
        "noncanon"
    }
}

/// Count the fixed input with the given (k, canonical) via the current
/// `KmerCounter` (single-threaded — used by the baseline capture in 02-04
/// and by `baseline_matches_current` here).
///
/// Mirrors the per-record encode/canonicalize loop in
/// `golden_generate.rs::count_input`: for each overlapping k-mer window,
/// encode → optionally canonicalize → `counter.increment`. The returned
/// BTreeMap is sorted by u128 key, so the serialized JSON is byte-stable
/// run-to-run regardless of the HashMap's iteration order.
fn count_input_to_map(
    k: usize,
    canonical: bool,
    input: &str,
) -> ProcessingResult<BTreeMap<u128, u32>> {
    let counter = KmerCounter::new(k, canonical, 4096, 1)?;
    let bytes = input.as_bytes();
    if bytes.len() >= k {
        for window in bytes.windows(k) {
            let kmer = encode_kmer_bytes_u128(window)
                .map_err(|e| ProcessingError::new(format!("encode failure: {}", e)))?;
            let final_kmer = if canonical {
                canonical_kmer_u128(kmer, k)
                    .map_err(|e| ProcessingError::new(format!("canonical failure: {}", e)))?
            } else {
                kmer
            };
            counter.increment(final_kmer)?;
        }
    }
    Ok(counter
        .get_all_counts()
        .into_iter()
        .collect::<BTreeMap<_, _>>())
}

/// Count `input` with N worker threads sharing one `Arc<KmerCounter>` via
/// `std::thread::scope`. Returns the count map as a `BTreeMap<u128, u32>`.
///
/// This is the 1-vs-N differential harness: each of the `num_workers` scoped
/// threads runs the encode/canonicalize/increment loop over a disjoint slice
/// of the input bytes (chunked by index range, NOT by re-slicing mid-k-mer —
/// each thread owns `[i*chunk_len .. (i+1)*chunk_len)` windows). DashMap's
/// sharded `entry().and_modify().or_insert_with()` gives atomic per-key
/// upserts, so concurrent increments from different threads cannot lose
/// updates or double-count (PCOUNT-04 invariant — RESEARCH Pattern 1).
///
/// `build_global` is one-call-per-process (rayon returns Err on a second
/// `ThreadPoolBuilder::build_global`), so we cannot drive the 1-vs-N
/// parallelism through `execute_count` in a single test process. Forcing it
/// at the unit level via `thread::scope` against the same `Arc<KmerCounter>`
/// exercises the exact same DashMap atomicity path the CLI's rayon workers
/// rely on — making this a real commutativity differential, not a subprocess
/// approximation.
///
/// IN-01: the `ScopedJoinHandle`s are now collected and joined so that a
/// worker `Err` (e.g. an `increment` failure or a future failure mode) is
/// propagated instead of silently swallowed. Previously the scope block
/// waited for threads to finish but discarded their results, so a worker
/// failure would produce a false-PASS on the differential.
fn count_input_with_workers(
    k: usize,
    canonical: bool,
    input: &str,
    num_workers: usize,
) -> ProcessingResult<BTreeMap<u128, u32>> {
    let counter = Arc::new(KmerCounter::new(k, canonical, 4096, 1)?);
    let bytes = input.as_bytes();

    if bytes.len() >= k {
        let total_windows = bytes.len() - k + 1;
        // At least 1 worker; clamp to total_windows so we don't spawn idle
        // threads when the input is tiny.
        let workers = num_workers.max(1).min(total_windows);
        let per_worker = total_windows.div_ceil(workers);

        std::thread::scope(|s| -> ProcessingResult<()> {
            let mut handles: Vec<std::thread::ScopedJoinHandle<ProcessingResult<()>>> = Vec::new();
            for worker_idx in 0..workers {
                let start = worker_idx * per_worker;
                let end = ((worker_idx + 1) * per_worker).min(total_windows);
                if start >= end {
                    continue;
                }
                let counter_ref = &counter;
                let bytes_ref = bytes;
                handles.push(s.spawn(move || -> ProcessingResult<()> {
                    for i in start..end {
                        let window = &bytes_ref[i..i + k];
                        let kmer = encode_kmer_bytes_u128(window)
                            .map_err(|e| ProcessingError::new(format!("encode failure: {}", e)))?;
                        let final_kmer = if canonical {
                            canonical_kmer_u128(kmer, k).map_err(|e| {
                                ProcessingError::new(format!("canonical failure: {}", e))
                            })?
                        } else {
                            kmer
                        };
                        counter_ref.increment(final_kmer)?;
                    }
                    Ok(())
                }));
            }

            // IN-01: join every handle inside the scope so the first worker
            // Err propagates. A panic inside a worker is surfaced via
            // `join().expect(..)` (no reasonable recovery from a panic in the
            // differential harness).
            for h in handles {
                h.join()
                    .expect("worker thread panicked in count_input_with_workers")?;
            }
            Ok(())
        })?;
    }

    Ok(counter
        .get_all_counts()
        .into_iter()
        .collect::<BTreeMap<_, _>>())
}

// =====================================================================
// D-10 baseline capture (run-once, #[ignore]d — mirrors golden_generate.rs)
// =====================================================================

/// One-shot pre-refactor baseline capture (D-10). Run with:
///   `cargo test --test parallel_count_tests -- --ignored capture_parallel_count_baseline`
///
/// Writes one JSON file per D-13 cell to
/// `tests/fixtures/parallel_count_baseline/`. Each file is a pretty-printed
/// JSON object mapping the stringified u128 k-mer encoding to its u32 count,
/// with keys in sorted numeric order (BTreeMap).
///
/// DO NOT regenerate this baseline after plan 02-02 lands the dashmap swap.
/// The committed JSON is the ground truth the 02-05 differential asserts
/// against; regenerating it from post-refactor code would silently mask any
/// count regression (T-02-04).
#[test]
#[ignore = "one-shot pre-refactor baseline capture (D-10); run with --ignored"]
fn capture_parallel_count_baseline() -> Result<(), Box<dyn std::error::Error>> {
    let dir = Path::new("tests/fixtures/parallel_count_baseline");
    fs::create_dir_all(dir)?;

    for cell in all_cells() {
        let map = count_input_to_map(cell.k, cell.canonical, BASELINE_INPUT)?;

        // Serialize the BTreeMap<u128, u32> directly. serde_json emits each
        // u128 key as a JSON string (JSON object keys MUST be strings), and
        // because the map is a BTreeMap, keys land in NUMERIC order — not
        // lexicographic string order. That numeric ordering is the
        // acceptance-criterion contract and keeps the baseline
        // human-auditable. 02-05's deserialize path
        // (`serde_json::from_str::<BTreeMap<String, u32>>()` then parse keys
        // back to u128) is unaffected by the source-map ordering — it
        // rebuilds its own BTreeMap either way — but numeric order here
        // makes diffing two baselines trivial.
        let fname = format!("k{}_{}.json", cell.k, canon_str(cell.canonical));
        let path = dir.join(&fname);
        let json = serde_json::to_string_pretty(&map)?;
        fs::write(&path, json)?;
        eprintln!("wrote {} ({} kmers)", path.display(), map.len());
    }

    Ok(())
}

// =====================================================================
// PCOUNT-04 / D-10 / D-09 / PCOUNT-01 differential gate (02-05)
// ======================================================================

/// PCOUNT-04: `count --threads 1` vs `count --threads N` must produce
/// identical count maps. k-mer counting is integer addition (commutative +
/// associative), so ANY per-k-mer divergence is, by construction, a
/// concurrency bug (lost update or double count) — never benign ordering.
///
/// Because `rayon::ThreadPoolBuilder::build_global` is one-call-per-process,
/// the 1-vs-N parallelism is driven at the unit level via `thread::scope`
/// against a shared `Arc<KmerCounter>` (see `count_input_with_workers`).
/// DashMap's sharded `entry().and_modify().or_insert_with()` is the exact
/// atomicity path the CLI's rayon workers rely on, so this is a real
/// commutativity differential, not a subprocess approximation.
#[test]
fn differential_threads_1_vs_n() -> anyhow::Result<()> {
    let n_workers = std::thread::available_parallelism()
        .map(|v| v.get())
        .unwrap_or(2);

    for cell in all_cells() {
        let map_1 = count_input_with_workers(cell.k, cell.canonical, BASELINE_INPUT, 1)?;
        let map_n = count_input_with_workers(cell.k, cell.canonical, BASELINE_INPUT, n_workers)?;

        assert_eq!(
            map_1,
            map_n,
            "divergence at k={} canonical={} (concurrency bug): \
             1-worker map has {} entries, {}-worker map has {} entries",
            cell.k,
            cell.canonical,
            map_1.len(),
            n_workers,
            map_n.len(),
        );
    }

    Ok(())
}

/// D-10 cross-check: post-refactor counts MUST equal the committed
/// pre-refactor JSON baselines. For each D-13 cell, load the committed JSON
/// from `tests/fixtures/parallel_count_baseline/k{k}_{canon|noncanon}.json`
/// via `serde_json::from_str::<BTreeMap<String, u32>>()`, parse the stringified
/// u128 keys back to u128, and assert equality with the current
/// single-threaded count map. Catches any count drift introduced by the
/// DashMap swap.
#[test]
fn baseline_matches_current() -> Result<(), Box<dyn std::error::Error>> {
    let dir = Path::new("tests/fixtures/parallel_count_baseline");

    for cell in all_cells() {
        let fname = format!("k{}_{}.json", cell.k, canon_str(cell.canonical));
        let path = dir.join(&fname);
        let json = fs::read_to_string(&path)
            .map_err(|e| format!("failed to read baseline {}: {}", path.display(), e))?;

        // 02-04 serialized BTreeMap<u128, u32>; serde_json stringifies the
        // u128 keys. Deserialize as BTreeMap<String, u32> then parse keys
        // back to u128 (the keys are decimal integer strings).
        let raw: BTreeMap<String, u32> = serde_json::from_str(&json)?;
        let expected: BTreeMap<u128, u32> = raw
            .into_iter()
            .map(|(k_str, v)| {
                let k_u128 = k_str
                    .parse::<u128>()
                    .expect("baseline JSON keys are decimal u128 strings");
                (k_u128, v)
            })
            .collect();

        let actual = count_input_to_map(cell.k, cell.canonical, BASELINE_INPUT)?;

        assert_eq!(
            actual, expected,
            "baseline drift at k={} canonical={}: current counts do not match \
             committed pre-refactor baseline (D-10 regression)",
            cell.k, cell.canonical,
        );
    }

    Ok(())
}

/// D-09: default-sort must produce deterministic output run-to-run even
/// though sharded DashMap iteration order is otherwise non-deterministic.
///
/// Counts the fixed input twice with two independent `KmerCounter` instances
/// (two independent sharded-iteration orderings), applies the default-sort
/// path (sort the `get_all_counts` Vec by kmer key — mirroring the
/// `should_sort = !*no_sort` path in `count.rs::output_binary_format`), and
/// asserts the two sorted `Vec<(u128, u32)>` are byte-identical.
#[test]
fn deterministic_sorted_output() -> ProcessingResult<()> {
    for cell in all_cells() {
        // Two independent counter instances -> two independent DashMap
        // iteration orderings from `get_all_counts`. The default-sort path
        // (sort by kmer key) must absorb that nondeterminism so the on-disk
        // output is reproducible run-to-run.
        let counter_a = KmerCounter::new(cell.k, cell.canonical, 4096, 1)?;
        let counter_b = KmerCounter::new(cell.k, cell.canonical, 4096, 1)?;

        for window in BASELINE_INPUT.as_bytes().windows(cell.k) {
            let kmer = encode_kmer_bytes_u128(window)?;
            let final_kmer = if cell.canonical {
                canonical_kmer_u128(kmer, cell.k)?
            } else {
                kmer
            };
            counter_a.increment(final_kmer)?;
            counter_b.increment(final_kmer)?;
        }

        let mut sorted_a = counter_a.get_all_counts();
        let mut sorted_b = counter_b.get_all_counts();
        // Mirror `count.rs::output_binary_format`'s sort key: `*a` (the u128
        // kmer). The default-sort path is `should_sort = !*no_sort`.
        sorted_a.sort_by_key(|(kmer, _)| *kmer);
        sorted_b.sort_by_key(|(kmer, _)| *kmer);

        assert_eq!(
            sorted_a, sorted_b,
            "non-deterministic sorted output at k={} canonical={} (D-09 regression): \
             default-sort must absorb sharded DashMap iteration nondeterminism",
            cell.k, cell.canonical,
        );
    }

    Ok(())
}

/// PCOUNT-01: `count --threads N` uses N threads; default uses num_cpus;
/// precedence `--threads > RUSTKMER_THREADS > RAYON_NUM_THREADS > num_cpus`.
///
/// Exercises `resolve_thread_count_from` (the pure, env-mutation-free resolver
/// in `src/cli/commands/count.rs`) across the full D-07 precedence chain.
/// Testing the pure helper avoids `env::set_var` in-test (CONCERNS.md flags
/// the unsafe soundness issue on multi-threaded test runners). The helper
/// takes the env values as `Option<usize>` params, so the precedence is
/// verifiable without touching the process environment.
#[test]
fn test_thread_resolution() {
    // `--threads` wins over everything (highest precedence).
    assert_eq!(
        resolve_thread_count_from(Some(4), Some(8), Some(6), 12),
        4,
        "--threads must take precedence over env vars and num_cpus"
    );

    // `RUSTKMER_THREADS` wins when `--threads` is unset.
    assert_eq!(
        resolve_thread_count_from(None, Some(8), Some(6), 12),
        8,
        "RUSTKMER_THREADS must win over RAYON_NUM_THREADS and num_cpus"
    );

    // `RAYON_NUM_THREADS` is the lowest-precedence env tier.
    assert_eq!(
        resolve_thread_count_from(None, None, Some(6), 12),
        6,
        "RAYON_NUM_THREADS must be honored when both higher tiers are unset"
    );

    // All-cores fallback when nothing is set.
    assert_eq!(
        resolve_thread_count_from(None, None, None, 12),
        12,
        "default must be num_cpus when no flag/env is set"
    );

    // Invalid `--threads 0` falls through to the next tier (does not panic).
    assert_eq!(
        resolve_thread_count_from(Some(0), Some(8), None, 12),
        8,
        "--threads 0 must fall through to the next precedence tier, not panic"
    );

    // `num_cpus::get()` returning 0 (unsupported platform) clamps to 1.
    assert_eq!(
        resolve_thread_count_from(None, None, None, 0),
        1,
        "num_cpus=0 (unsupported platform) must clamp to 1"
    );
}

// =====================================================================
// Phase 05 plan 05-03 Task 1 — compact-core concurrency stress (05-V6)
// =====================================================================
//
// Waves 1+2 landed the compact lock-free core (`src/hash/compact.rs`) behind
// the `KmerCounter` facade (`src/hash/table.rs`). The five tests above predate
// it: their 4096 hint engages compact only at k=21 (k=32 falls below the
// `lsize >= 2k - 32` floor -> DashMap fallback; k=64 is Wide). The stress
// tests below drive the COMPACT core under real contention at compact-engaged
// capacities, asserting exact invariants against an independent
// single-threaded `BTreeMap` oracle (never the table compared to itself):
//
//   - conservation: sum(counts) == total windows == total_kmers, and
//     unique_kmers == oracle distinct (pitfalls 4 / 16).
//   - hot-key exactness: N*M concurrent increments of ONE key land exactly
//     (same-slot CAS retry, pitfall 7).
//   - insert-race unique: concurrent first-inserts bump unique exactly once
//     per key (winner-only, pitfall 16).
//   - sidecar publication: concurrent readers never observe a wrong count
//     (reprobe-index Release/Acquire publication, RESEARCH §10.6).
//   - threads-1-vs-N on a generated corpus at compact-engaged capacities.
//   - deterministic sorted output across independent concurrent runs.
//
// Every test asserts `compact_capacity().is_some()` so it CANNOT pass
// vacuously on the DashMap fallback (the W1 anti-vacuity lesson). Wide
// (k > 32) stays DashMap and is NOT stress-modified here (D-02). Modest N/M
// keep the whole binary < 60 s and CI-safe.

/// Deterministic xorshift64 DNA reads (fixed seed; ACGT only, no OS PRNG).
/// `*b"ACGT"` (not `[b'A', ...]`) avoids the `byte_char_slices` lint.
fn stress_reads(n_reads: usize, read_len: usize, seed: u64) -> Vec<String> {
    let mut state = seed;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let bases = *b"ACGT";
    (0..n_reads)
        .map(|_| {
            (0..read_len)
                .map(|_| bases[(next() % 4) as usize] as char)
                .collect()
        })
        .collect()
}

/// Independent single-threaded oracle: per-read windows (encoder reset
/// between reads, mirroring production), encode + optional canonicalize,
/// plain `BTreeMap` accumulation — NO `KmerCounter` involved. Returns
/// (count map, total valid windows).
fn oracle_count_reads(
    reads: &[String],
    k: usize,
    canonical: bool,
) -> ProcessingResult<(BTreeMap<u128, u32>, u64)> {
    let mut map: BTreeMap<u128, u32> = BTreeMap::new();
    let mut total: u64 = 0;
    for read in reads {
        let bytes = read.as_bytes();
        if bytes.len() < k {
            continue;
        }
        for window in bytes.windows(k) {
            let kmer = encode_kmer_bytes_u128(window)?;
            let final_kmer = if canonical {
                canonical_kmer_u128(kmer, k)?
            } else {
                kmer
            };
            *map.entry(final_kmer).or_insert(0) += 1;
            total += 1;
        }
    }
    Ok((map, total))
}

/// Drive `counter` with `num_workers` scoped threads, each owning a disjoint
/// round-robin subset of reads; per-read window loop. Worker `Err`s propagate
/// via joined handles (the IN-01 pattern from `count_input_with_workers`).
fn count_reads_with_workers(
    counter: &Arc<KmerCounter>,
    reads: &[String],
    num_workers: usize,
) -> ProcessingResult<()> {
    let k = counter.get_kmer_length();
    let canonical = counter.canonical_mode();
    let workers = num_workers.max(1).min(reads.len().max(1));
    std::thread::scope(|s| -> ProcessingResult<()> {
        let mut handles: Vec<std::thread::ScopedJoinHandle<ProcessingResult<()>>> = Vec::new();
        for worker_idx in 0..workers {
            let counter_ref = counter;
            let reads_ref = reads;
            handles.push(s.spawn(move || -> ProcessingResult<()> {
                let mut idx = worker_idx;
                while idx < reads_ref.len() {
                    let bytes = reads_ref[idx].as_bytes();
                    if bytes.len() >= k {
                        for window in bytes.windows(k) {
                            let kmer = encode_kmer_bytes_u128(window)?;
                            let final_kmer = if canonical {
                                canonical_kmer_u128(kmer, k)?
                            } else {
                                kmer
                            };
                            counter_ref.increment(final_kmer)?;
                        }
                    }
                    idx += workers;
                }
                Ok(())
            }));
        }
        for h in handles {
            h.join()
                .expect("worker thread panicked in count_reads_with_workers")?;
        }
        Ok(())
    })
}

/// 05-V6 conservation: 8 workers counting a shared generated corpus through
/// the compact core conserve total/unique exactly and match the independent
/// oracle per-key. Capacity hint = oracle distinct -> target load ~0.7, so
/// triangular reprobing is exercised (not just the home slot).
#[test]
fn stress_compact_conservation_under_contention() -> ProcessingResult<()> {
    let k = 21usize;
    let reads = stress_reads(240, 150, 0x5EED_0503_0001);
    let (oracle, total_windows) = oracle_count_reads(&reads, k, true)?;
    assert!(oracle.len() > 1000, "corpus must be non-trivial");

    let counter = Arc::new(KmerCounter::new(k, true, oracle.len(), 1)?);
    assert!(
        counter.compact_capacity().is_some(),
        "compact core must be engaged (anti-vacuity: a DashMap fallback would \
         make this stress test prove nothing about the lock-free table)"
    );

    count_reads_with_workers(&counter, &reads, 8)?;

    let stats = counter.get_stats();
    assert_eq!(stats.total_kmers, total_windows, "total_kmers conservation");
    assert_eq!(
        stats.unique_kmers,
        oracle.len() as u64,
        "unique_kmers must equal oracle distinct (pitfall 16: no double-count)"
    );
    let actual: BTreeMap<u128, u32> = counter.get_all_counts().into_iter().collect();
    assert_eq!(
        actual, oracle,
        "per-key counts must match the oracle exactly"
    );
    let sum: u64 = actual.values().map(|c| *c as u64).sum();
    assert_eq!(sum, total_windows, "sum(counts) == total valid windows");
    Ok(())
}

/// 05-V6 hot-key exactness (pitfall 7): 8 threads x 25000 increments of ONE
/// key must land exactly 200000 — a CAS retry that advanced the probe instead
/// of retrying the same slot would lose or misplace updates.
#[test]
fn stress_compact_hot_key_exact() -> ProcessingResult<()> {
    let k = 21usize;
    let key = canonical_kmer_u128(encode_kmer_bytes_u128(b"ACGTACGTACGTACGTACGTA")?, k)?;
    let counter = Arc::new(KmerCounter::new(k, true, 4096, 1)?);
    assert!(
        counter.compact_capacity().is_some(),
        "compact must be engaged"
    );

    const N: usize = 8;
    const M: usize = 25_000;
    let barrier = Arc::new(Barrier::new(N));
    std::thread::scope(|s| -> ProcessingResult<()> {
        let mut handles = Vec::new();
        for _ in 0..N {
            let counter_ref = &counter;
            let barrier_ref = &barrier;
            handles.push(s.spawn(move || -> ProcessingResult<()> {
                barrier_ref.wait();
                for _ in 0..M {
                    counter_ref.increment(key)?;
                }
                Ok(())
            }));
        }
        for h in handles {
            h.join().expect("hot-key worker panicked")?;
        }
        Ok(())
    })?;

    let expected = (N * M) as u32;
    assert_eq!(
        counter.get_count(key),
        Some(expected),
        "hot-key count must be exactly N*M (same-slot CAS retry, pitfall 7)"
    );
    let stats = counter.get_stats();
    assert_eq!(stats.total_kmers, (N * M) as u64);
    assert_eq!(stats.unique_kmers, 1, "one hot key -> unique == 1");
    assert_eq!(counter.get_all_counts(), vec![(key, expected)]);
    Ok(())
}

/// 05-V6 insert-race unique (pitfall 16): 8 threads each first-insert the SAME
/// 96 fresh keys (rotated order, barrier start) -> unique incremented exactly
/// once per key (winner-only), every key count == 8, total == 8*96.
#[test]
fn stress_compact_insert_race_unique_once() -> ProcessingResult<()> {
    let k = 21usize;
    let reads = stress_reads(16, 150, 0x5EED_0503_0002);
    let (oracle, _) = oracle_count_reads(&reads, k, true)?;
    let keys: Vec<u128> = oracle.keys().copied().take(96).collect();
    assert_eq!(keys.len(), 96, "need 96 distinct fresh keys");

    let counter = Arc::new(KmerCounter::new(k, true, 4096, 1)?);
    assert!(
        counter.compact_capacity().is_some(),
        "compact must be engaged"
    );

    const N: usize = 8;
    let barrier = Arc::new(Barrier::new(N));
    std::thread::scope(|s| -> ProcessingResult<()> {
        let mut handles = Vec::new();
        for t in 0..N {
            let counter_ref = &counter;
            let barrier_ref = &barrier;
            let keys_ref = &keys;
            handles.push(s.spawn(move || -> ProcessingResult<()> {
                barrier_ref.wait();
                // Rotated insertion order varies which thread wins each race.
                let offset = (t * 13) % keys_ref.len();
                for i in 0..keys_ref.len() {
                    let key = keys_ref[(offset + i) % keys_ref.len()];
                    counter_ref.increment(key)?;
                }
                Ok(())
            }));
        }
        for h in handles {
            h.join().expect("insert-race worker panicked")?;
        }
        Ok(())
    })?;

    let stats = counter.get_stats();
    assert_eq!(
        stats.unique_kmers, 96,
        "unique must be incremented exactly once per key (winner-only, pitfall 16)"
    );
    assert_eq!(stats.total_kmers, (N * 96) as u64);
    let actual: BTreeMap<u128, u32> = counter.get_all_counts().into_iter().collect();
    let expected: BTreeMap<u128, u32> = keys.iter().map(|key| (*key, N as u32)).collect();
    assert_eq!(
        actual, expected,
        "every racing key must hold exactly N counts"
    );
    Ok(())
}

/// 05-V6 sidecar publication under contention (RESEARCH §10.6): 4 writers
/// count a load-~0.7 corpus twice while 4 readers concurrently `get_count`
/// sampled keys. A reader may see `None` (not yet published) but NEVER a
/// wrong count: every observed count is in [1, 2*oracle] and monotonic
/// per-key, and a never-inserted key always reads `None`. A wrong reprobe
/// index would surface as an out-of-range or phantom count. Final map ==
/// oracle x2 exactly.
#[test]
fn stress_compact_sidecar_publication_readers() -> ProcessingResult<()> {
    let k = 21usize;
    let reads = stress_reads(200, 150, 0x5EED_0503_0003);
    let (oracle, total_windows) = oracle_count_reads(&reads, k, true)?;
    let counter = Arc::new(KmerCounter::new(k, true, oracle.len(), 1)?);
    assert!(
        counter.compact_capacity().is_some(),
        "compact must be engaged"
    );

    let sample: Vec<(u128, u32)> = oracle.iter().take(64).map(|(a, b)| (*a, *b)).collect();
    // A never-inserted key: the first poly-X 21-mer absent from the oracle.
    let absent = b"ACGT"
        .iter()
        .map(|b| {
            let seq = vec![*b; k];
            canonical_kmer_u128(encode_kmer_bytes_u128(&seq).unwrap(), k).unwrap()
        })
        .find(|key| !oracle.contains_key(key))
        .expect("a poly-X 21-mer absent from the random corpus must exist");

    let done = Arc::new(AtomicBool::new(false));
    let observations = std::thread::scope(|s| -> ProcessingResult<u64> {
        let mut writer_handles = Vec::new();
        for w in 0..4usize {
            let counter_ref = &counter;
            let reads_ref = &reads;
            writer_handles.push(s.spawn(move || -> ProcessingResult<()> {
                let shard: Vec<String> = reads_ref
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| i % 4 == w)
                    .map(|(_, r)| r.clone())
                    .collect();
                // Two passes: first inserts, second increments existing keys.
                count_reads_with_workers(counter_ref, &shard, 1)?;
                count_reads_with_workers(counter_ref, &shard, 1)
            }));
        }
        let mut reader_handles = Vec::new();
        for _ in 0..4usize {
            let counter_ref = &counter;
            let done_ref = &done;
            let sample_ref = &sample;
            reader_handles.push(s.spawn(move || -> u64 {
                let mut last_seen: HashMap<u128, u32> = HashMap::new();
                let mut obs: u64 = 0;
                while !done_ref.load(Ordering::Acquire) {
                    for (key, final_count) in sample_ref {
                        if let Some(c) = counter_ref.get_count(*key) {
                            assert!(
                                c >= 1 && c <= 2 * final_count,
                                "reader observed out-of-range count {} for a key \
                                 whose final count is {} (wrong slot / sidecar index)",
                                c,
                                2 * final_count
                            );
                            let prev = last_seen.insert(*key, c).unwrap_or(0);
                            assert!(
                                c >= prev,
                                "counts must be monotonic (no deletes): {} -> {}",
                                prev,
                                c
                            );
                            obs += 1;
                        }
                    }
                    assert_eq!(
                        counter_ref.get_count(absent),
                        None,
                        "a never-inserted key must never read as present"
                    );
                }
                obs
            }));
        }
        for h in writer_handles {
            h.join().expect("sidecar writer panicked")?;
        }
        done.store(true, Ordering::Release);
        let mut total_obs = 0u64;
        for h in reader_handles {
            total_obs += h.join().expect("sidecar reader panicked");
        }
        Ok(total_obs)
    })?;

    assert!(
        observations > 0,
        "readers must have observed concurrent state"
    );
    let stats = counter.get_stats();
    assert_eq!(stats.total_kmers, 2 * total_windows);
    assert_eq!(stats.unique_kmers, oracle.len() as u64);
    let expected: BTreeMap<u128, u32> = oracle.iter().map(|(a, b)| (*a, 2 * b)).collect();
    let actual: BTreeMap<u128, u32> = counter.get_all_counts().into_iter().collect();
    assert_eq!(actual, expected, "final map must equal oracle x2 exactly");
    Ok(())
}

/// 05-V6 threads-1-vs-N differential extended to compact-engaged capacities
/// on a generated corpus (the existing `differential_threads_1_vs_n` only
/// reaches compact at k=21 with a tiny input). k in {17, 21} x canonical
/// {true, false}; 1-worker and 8-worker maps must agree with each other AND
/// with the independent oracle.
#[test]
fn stress_compact_threads_1_vs_n_matrix() -> ProcessingResult<()> {
    let reads = stress_reads(120, 120, 0x5EED_0503_0004);
    for &k in &[17usize, 21] {
        for &canonical in &[true, false] {
            let (oracle, total_windows) = oracle_count_reads(&reads, k, canonical)?;
            let hint = oracle.len();

            let counter_1 = Arc::new(KmerCounter::new(k, canonical, hint, 1)?);
            let counter_n = Arc::new(KmerCounter::new(k, canonical, hint, 1)?);
            assert!(
                counter_1.compact_capacity().is_some() && counter_n.compact_capacity().is_some(),
                "compact must be engaged at k={} canonical={} (hint={})",
                k,
                canonical,
                hint
            );

            count_reads_with_workers(&counter_1, &reads, 1)?;
            count_reads_with_workers(&counter_n, &reads, 8)?;

            let map_1: BTreeMap<u128, u32> = counter_1.get_all_counts().into_iter().collect();
            let map_n: BTreeMap<u128, u32> = counter_n.get_all_counts().into_iter().collect();
            assert_eq!(
                map_1, map_n,
                "1-vs-N divergence at k={} canonical={} (concurrency bug)",
                k, canonical
            );
            assert_eq!(map_1, oracle, "1-worker map must equal the oracle");
            assert_eq!(map_n, oracle, "N-worker map must equal the oracle");
            assert_eq!(counter_1.get_stats().total_kmers, total_windows);
            assert_eq!(counter_n.get_stats().total_kmers, total_windows);
            assert_eq!(counter_1.get_stats().unique_kmers, oracle.len() as u64);
            assert_eq!(counter_n.get_stats().unique_kmers, oracle.len() as u64);
        }
    }
    Ok(())
}

/// 05-V6 / D-09 deterministic sorted output under concurrency: three
/// independent 8-worker compact runs must produce byte-identical sorted
/// count vectors (the default-sort path absorbs compact iteration-order
/// nondeterminism), each equal to the oracle.
#[test]
fn stress_compact_deterministic_sorted_output() -> ProcessingResult<()> {
    let k = 21usize;
    let reads = stress_reads(160, 130, 0x5EED_0503_0005);
    let (oracle, _) = oracle_count_reads(&reads, k, true)?;
    let mut expected: Vec<(u128, u32)> = oracle.into_iter().collect();
    expected.sort_by_key(|(kmer, _)| *kmer);

    let mut runs: Vec<Vec<(u128, u32)>> = Vec::new();
    for _ in 0..3 {
        let counter = Arc::new(KmerCounter::new(k, true, expected.len(), 1)?);
        assert!(
            counter.compact_capacity().is_some(),
            "compact must be engaged"
        );
        count_reads_with_workers(&counter, &reads, 8)?;
        let mut sorted = counter.get_all_counts();
        sorted.sort_by_key(|(kmer, _)| *kmer);
        runs.push(sorted);
    }
    assert_eq!(runs[0], expected, "run 1 must equal the oracle (sorted)");
    assert_eq!(
        runs[0], runs[1],
        "sorted output must be deterministic (run 1 vs 2)"
    );
    assert_eq!(
        runs[0], runs[2],
        "sorted output must be deterministic (run 1 vs 3)"
    );
    Ok(())
}
