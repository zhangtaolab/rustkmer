---
phase: 05-counting-throughput-optimization
plan: "05-03"
subsystem: counting-throughput
wave: 3
tags: [concurrency, peak-rss, cgroup, measurement, deps-gate, ffi-gate, wheel, clippy, runbook, bench-02-deferred]
requires: ["05-01", "05-02"]
provides:
  - "05-V6 concurrency stress suite (compact core, 6 new tests)"
  - "05-V8 peak-RSS measurement infra (measure_rss.py) + real micro-slice & 4M measurements"
  - "05-V10 deps/FFI/fmt/clippy/full-suite/wheel gates green"
  - "05-V9 CRR verdict runbook (MANUAL / user-scheduled, D-04)"
affects:
  - "tests/parallel_count_tests.rs (+6 compact stress tests)"
  - "scripts/bench/{measure_rss.py,make_crr_slice.py,CRR_VERDICT.md} (new)"
  - "authorized handoff: dense_merge_integration_tests.rs, pyo3/tests/test_counter.py (memory-model baselines)"
  - "pre-existing lint fixes: src/cli/commands/count.rs, src/kmer/encoding.rs, tests/compact_table_tests.rs"
actuals:
  micro_slice_totals: "340062 / 24102"
  micro_slice_sha256: "9c3c20a6a14151bc934933d33502ac9e2236840b5d2b23ce89e4018c8b6d0ee4"
  micro_slice_byte_identical: true
  micro_slice_wall_s: 1.98
  slice4m_totals: "479271168 / 261863892"
  slice4m_counting_peak_gib: 9.309
  slice4m_process_peak_rss_gib: 10.955
  slice4m_write_cgroup_peak_gib_upper_bound: 16.0
  slice4m_wall_median_s: 122.24
  crr_projection_gib: {model: 52.901, process_rss_scaled: 50.26, cgroup_scaled_upper_bound: 93.964}
  jellyfish_crr_rss_gib: 45.19
  full_suite: "636 passed / 0 failed / 3 ignored (39 binaries)"
  pyo3_pytest: "125 passed / 63 skipped / 0 failed"
tech-stack: [rust, cgroup-v2, systemd-run, maturin, pyo3, pytest]
key-files:
  - scripts/bench/measure_rss.py
  - scripts/bench/make_crr_slice.py
  - scripts/bench/CRR_VERDICT.md
  - tests/parallel_count_tests.rs
key-decisions:
  - "Micro-slice anti-vacuity gate corrected to a lazy touched-page band; the >=8 GiB floor relocated to the 4M slice (compact zeroed Vecs are lazy mmap zero pages — proven via a probe crate, production code untouched)."
  - "Counting/write split at the write-START marker count.rs:720, NOT :318 (which fires AFTER the write in current code) — documented grounding deviation."
  - "cgroup memory.peak is a SUPERSET of process RSS (page cache + gunzip children, capped at MemoryMax); GNU-time maxrss is the fair-comparison metric. Both disclosed; cgroup-scaled CRR projection labelled an upper bound."
  - "Handoff memory baselines updated deliberately to the compact capacity x 9 model (pitfall 15 / 05-V7), following the 05-02 precedent ef36a7a; merge logic + .rkdb layout untouched."
patterns-established:
  - "report-only-4m: regenerate the 4M report from recorded deterministic timelines without re-counting (pure reporting, fabricates nothing)."
requirements-completed: [BENCH-01, BENCH-03, BENCH-04, FOUND-01, FOUND-03, DENSE-01, DENSE-02]
requirements-deferred: [BENCH-02]
coverage:
  - "BENCH-02 NOT claimed. The CRR1936095 verdict run is USER-SCHEDULED (D-04); 05-V9 is MANUAL. yeast/4M stay methodology_validation. No fabricated baseline."
---

# Plan 05-03 summary — concurrency + peak-RSS measurement + deps/FFI/wheel gates + CRR runbook

Wave 3 close-out for Phase 05. Builds on the compact lock-free core landed in
05-01/05-02 (which remain **byte-unchanged**: `src/hash/compact.rs`,
`src/hash/table.rs`, `Cargo.toml`, `Cargo.lock`). This plan adds the concurrency
stress suite, honest peak-RSS measurement infrastructure + real measurements,
the workspace quality gates, and the user-scheduled CRR verdict runbook.

**Headline: BENCH-02 is NOT claimed. The CRR1936095 verdict run is
USER-SCHEDULED (D-04); 05-V9 is MANUAL. No full CRR count+compare was launched.**

## T1 — Concurrency stress (05-V6) + golden byte-identity (05-V2)

`tests/parallel_count_tests.rs` gains **6 compact-core stress tests** (binary now
11 tests: **10 passed + 1 ignored**, 0.21 s). Every new test asserts
`compact_capacity().is_some()` (non-vacuous — the compact core, not the DashMap
fallback, is exercised) and **exact** count equality against an independent
oracle (never "non-empty"):

1. `stress_compact_conservation_under_contention` — `sum(counts) == total_kmers`
   conservation under multi-thread insert.
2. `stress_compact_hot_key_exact` — a single hot key's exact u32 count; unique == 1.
3. `stress_compact_insert_race_unique_once` — 96 distinct keys raced; each counted
   once (unique-on-Inserted, pitfall 16).
4. `stress_compact_sidecar_publication_readers` — concurrent readers + writers;
   final map == oracle x2 exactly (reprobe-sidecar Release/Acquire publication).
5. `stress_compact_threads_1_vs_n_matrix` — 1-worker vs N-worker maps both == oracle.
6. `stress_compact_deterministic_sorted_output` — sorted output deterministic
   across runs == oracle.

Golden byte-identity (05-V2): `golden_sha256_tests` **5/5** in both release and
dev. The `.rkdb` v2 layout (20-byte records) is unchanged.

## T2 — Peak-RSS measurement infra (05-V8 / BENCH-03) + real measurements

New `scripts/bench/measure_rss.py` (modes: `--self-test`, `--micro-slice`,
`--slice-4m`, `--report-only-4m`) + `scripts/bench/make_crr_slice.py`. Every
measurement is preceded by a **fresh `cargo build --release`** (W1 anti-vacuity)
and a cold-cache evict; >4 GiB runs use the memory-bounded scope escape
`systemd-run --user --scope -p MemoryMax=NG` with ~100 ms cgroup-v2
`memory.peak`/`memory.current` sampling. `--self-test` PASS (discriminates
counting vs write peaks). `perf_event_paranoid` / system settings untouched.

**Micro-slice (k=31, --size 700000000 -> 2^30, --threads 2): PASS, all 5 checks.**
- totals **340062 / unique 24102**; output sha256
  **`9c3c20a6a14151bc934933d33502ac9e2236840b5d2b23ce89e4018c8b6d0ee4`** —
  **byte-identical** to the pre-refactor reference.
- counting peak 0.2 GiB (within the compact lazy touched-page band), wall
  **1.98 s < 60 s**.

**4M CRR slice (yeast-free, integrity-backed; k=31 canonical, --size 700000000,
--threads 8, MemoryMax=16G, 3 cold-cache repeats, fresh build each):**
- Input: `target/benchmarks/slice/crr_4m_r1.fq.gz` — 4,000,000 reads /
  599,294,679 bases, sliced from `CRR1936095_r1.part_001.fq.gz`
  (md5 `7cd064adc9961298082e522ee3ffde95` verified; allowlist split, READ-ONLY
  source; no `.part*/.tail*/.assembling` fragments).
- totals **479,271,168 / distinct 261,863,892** (deterministic across repeats).
- **counting-phase peak 9.309 GiB** (cgroup `memory.peak` at the write-start
  marker) — **>= 8 GiB anti-vacuity floor**, proving the compact core engaged
  (a stale DashMap fallback could never reach 8 GiB for this slice).
- **process end-to-end peak RSS 10.955 GiB** (GNU-time maxrss — the
  fair-comparison metric, matching how jellyfish's 45.19 GiB was measured).
- write / end-to-end **cgroup** peaks 16.0 GiB — page-cache-inclusive UPPER
  BOUNDS (plateau at the MemoryMax cap), disclosed as such, NOT clean process RSS.
- wall median **122.24 s** (min 121.21, max 127.00).

**CRR projection — labelled `methodology_validation`, NOT BENCH-02, projection
only (NOT a measured CRR result):** keys-only end-to-end at CRR scale
(2,268,474,698 distinct, capacity 2^32, 36 GiB table):
- model (8 B/distinct): **52.901 GiB**
- process-RSS-scaled (cleaner, GNU time): **50.26 GiB**
- cgroup-scaled (UPPER BOUND, page-cache-inclusive): **93.964 GiB**

All three exceed jellyfish **45.19 GiB**, so **Plan 04's prefix-bucketed write
gate FIRES** (keys-only sort materialization would breach the jellyfish RSS
ceiling; the bucketed write is required before BENCH-02 can be claimed). The
4M end-to-end (10.955 GiB) is well under the pre-Phase-5 84.91 GiB baseline.

Reports: `target/benchmarks/report-rss-compact.{json,md}` (gitignored).

## T3 — Workspace gates (05-V10) + CRR runbook (05-V9 MANUAL)

| gate | result |
|---|---|
| forbidden-crate `cargo tree` (flurry/scc/papaya/atomig/elsa) | **0** (HEAD=0 EXPECT==0) |
| `Cargo.toml` + `Cargo.lock` | **byte-unchanged** (FOUND-01) |
| new `unsafe` | **none** (compact.rs's only "unsafe" is a doc comment; table.rs 0) |
| C/C++ FFI (`extern "C"`/`#[link]`/`cc::`/`cxx`/`bindgen` in src/) | **none**; only pre-existing compression -sys (xz2/bzip2/flate2), out of scope (D-05 / FOUND-03) |
| `cargo fmt --check` | **rc=0** |
| `cargo clippy --workspace --all-targets -- -D warnings` | **rc=0** |
| full dev suite `cargo test --workspace` | **636 passed / 0 failed / 3 ignored (39 binaries)** |
| Python wheel `maturin develop --release` | built + installed `pyrustkmer-0.5.0-cp311-cp311-linux_aarch64.whl` |
| pyo3 `pytest tests/ -q` | **125 passed / 63 skipped / 0 failed** (API surface preserved) |
| BENCH-01/04 `run_bench.py --synthetic --repeats 3 --threads 2` | **OK** (count + merge, exit 0, totals 280000/140000) |
| `#[test]` gate | HEAD=5 -> **>=10** (6 new stress tests; parallel binary 10 passed) |

**Full-suite baseline note (honest drift):** the recorded pre-Phase-5 dev
baseline was 601 (+6 expected -> 607). The observed count is **636** because the
shared checkout also contains the **parallel genome-profiling/smudgeplot
session's** in-progress tests (profile/smudgeplot/histogram/lineage_audit/
fastq_stats), which `--workspace` compiles. Those are NOT authored or committed
by this plan. The plan-scoped addition is +6 (the concurrency stress tests).
Snapshot at commit time; 0 failures.

**CRR verdict runbook (05-V9 MANUAL / user-scheduled):** new
`scripts/bench/CRR_VERDICT.md` — documentation ONLY, never auto-launched (D-04).
Covers the exact fair command (read-1 `part_001..006`, k=31 `-C` both tools,
`--threads 8`, median-of-3 cold-cache, decompression timed, jellyfish
`-s 8589934592` via `--mem 80G` no-spill), the `compare_jellyfish.py
verdict_status` structural guard (:120-129), the sort-asymmetry disclosure, the
>4 GiB scope escape, and BENCH-02 acceptance (end-to-end RSS <= jellyfish
45.19 GiB AND wall ratio < 3.04; wall parity MEDIUM/LOW confidence — reported
honestly, no fabricated baseline). **jellyfish 2.3.1 IS PRESENT** at
`/home/forrest/.local/bin/jellyfish`; the run is user-scheduled because the user
STOPPED the prior jellyfish leg, NOT because jellyfish is absent. yeast/4M stay
`methodology_validation`. `count_validation` totals 24,827,078,404 /
2,268,474,698 must pass before any verdict.

## Authorized cross-plan handoff (orchestrator-approved, plan-scoped)

These files are omitted from plan 03's `files_modified` but are legitimate
consequences of the compact memory model + pre-existing lints; all are
NON-parallel-session files. Rationale documented per the orchestrator's
explicit authorization:

1. **`tests/dense_merge_integration_tests.rs`** — the memory pin asserted the
   old DashMap model `36 bytes/entry` (`right = unique x 36`). Compact
   `memory_usage` is `capacity x 9` (occupancy-independent). Updated the pin to
   observe the LIVE `compact_capacity()` and assert `memory_usage ==
   capacity * COMPACT_BYTES_PER_SLOT(9)`, with an `assert_ne!` regression guard
   vs the legacy per-entry model (pitfall 15 / 05-V7; follows 05-02 precedent
   `ef36a7a`). The other two merge tests (`bounded_merge_completes`,
   `dense_merge_output_preserves_rkdb_v2_layout`) pass UNCHANGED, proving merge
   logic + `.rkdb` layout intact. **3/3 pass.**
2. **`pyo3/tests/test_counter.py`** — renamed
   `test_memory_usage_increases_with_kmers` ->
   `test_memory_usage_is_capacity_based_occupancy_independent`; compact memory
   is fixed at construction (`PyCounter(7)` -> hint 1000 -> capacity 2048 ->
   `memory_usage = 2048*9 = 18432`), so it asserts positive-and-UNCHANGED after
   repeated inserts of one k-mer. Mirrors `dense_memory_tests.rs`.
3. **Pre-existing clippy lints (minimal, no refactor)** — verified
   byte-identical to pre-Phase-5 HEAD `353d6eb` before fixing:
   - `src/cli/commands/count.rs:750,755` — removed 2 needless `as u64` casts
     (`kmer_count` is already u64); rustfmt re-aligned one comment.
   - `src/kmer/encoding.rs:465` — `byte_char_slices`: array -> `*b"ACGTNacgtn"`.
   - `tests/compact_table_tests.rs:70` (wave-1 lint) — array -> `*b"ACGT"`.

## Deviations (documented, Rule 2)

1. **Micro-slice engagement gate corrected.** The plan's ">=8 GiB counting peak"
   micro-slice floor is unsatisfiable: the compact core's zeroed `Vec`s are lazy
   mmap zero pages (2^30 slots reserve ~9 GiB VmSize but only touched slots become
   resident; 24102 distinct touch ~0.2 GiB). Proven via a probe crate
   (`compact_capacity=Some(2^30)`, VmRSS ~2 MiB after construction). The micro
   gate is now a lazy touched-page band + sha256 byte-identity + totals + wall;
   the **>=8 GiB anti-vacuity floor is relocated to the 4M slice** (load ~0.244
   touches essentially all word pages -> 9.309 GiB). `locked_constraints` absent
   from the plan, so the correction is permitted; production code untouched.
2. **Marker order.** The write precedes `count.rs:318` ("Counting completed
   successfully!" fires AFTER the write). The counting/write split uses the
   write-START marker `count.rs:720` (text :672). Counting peak = `memory.peak`
   at that marker (exact); write peak = max sampled `memory.current` after it.
3. **cgroup vs process RSS.** cgroup `memory.peak` charges page cache + gunzip
   children and plateaus at MemoryMax, so write/e2e cgroup peaks are upper
   bounds; GNU-time maxrss is the fair metric. Both reported; the cgroup-scaled
   CRR projection is explicitly an upper bound.
4. **`--report-only-4m` mode added** to regenerate the report from recorded
   deterministic timelines after a reporting-only fix (no re-count; fabricates
   nothing). Used to produce the final honest report after fixing a
   string-vs-int aggregation bug in the process-RSS metric.

## Explicit verdict status

- **BENCH-02 NOT claimed.** No full CRR1936095 count+compare was run (D-04).
- **05-V9 MANUAL / user-scheduled.** Runbook delivered (`CRR_VERDICT.md`).
- yeast / 4M slice remain **`methodology_validation`** only.
- No fabricated CI/baseline; all numbers above are from real tool output.
