---
phase: 05-counting-throughput-optimization
plan: "05-04"
subsystem: counting-throughput
wave: 4
tags: [prefix-bucketing, sorted-write, peak-rss, byte-identity, raii-temp, never-mmap, bounded-read-exact, measurement, bench-02-deferred]
requires: ["05-01", "05-02", "05-03"]
provides:
  - "Prefix-bucketed sorted write (256 top-8-bit buckets, ONE resident, RAII temp spill, NEVER mmap, bounded read_exact) — byte-identical .rkdb"
  - "Write-phase extra cut from ~16.9 GiB (keys-only sort Vec) to ~0.1 GiB (one bucket) at CRR scale"
  - "05-V8 bucketed re-measurement (micro-slice byte-identity + 4M slice x3) + honest keys-only-vs-bucketed report"
  - "Revised CRR end-to-end projection ~36.1 GiB (0.80x jellyfish 45.19) — methodology_validation, NOT BENCH-02"
affects:
  - "src/hash/compact.rs (for_each_sorted_bucketed + bucket constants + disk precheck)"
  - "src/hash/table.rs (Compact sorted branch delegates to bucketed writer; test-only keys-only reference)"
  - "tests/dense_differential_tests.rs (+3 bucketed tests, +3 helpers; 18 total)"
  - "scripts/bench/measure_rss.py (temp-disk sampling, bucketed projection, keys-only baseline comparison)"
actuals:
  tokens: 14240
  tasks: 2
  commits: 2
  precondition_gate: FIRES
  gate_keys_only_crr_e2e_gib: {model: 52.901, process_rss_scaled: 50.26, cgroup_scaled_upper_bound: 93.964}
  gate_threshold_jellyfish_gib: 45.19
  micro_slice_totals: "340062 / 24102"
  micro_slice_sha256: "9c3c20a6a14151bc934933d33502ac9e2236840b5d2b23ce89e4018c8b6d0ee4"
  micro_slice_byte_identical: true
  micro_slice_wall_s: 1.99
  slice4m_totals: "479271168 / 261863892"
  slice4m_counting_peak_gib: 9.309
  slice4m_process_peak_rss_gib: 9.082
  slice4m_keys_only_process_peak_rss_gib_baseline: 10.955
  slice4m_process_rss_drop_gib: 1.873
  slice4m_write_cgroup_peak_gib_upper_bound: 16.0
  slice4m_temp_spill_peak_gib: 2.927
  slice4m_wall_median_s: 79.28
  slice4m_keys_only_wall_median_s_baseline: 122.24
  crr_bucketed_projection_gib: {model: 36.116, process_rss_scaled: 36.0, cgroup_scaled_upper_bound: 93.963}
  crr_bucketed_vs_jellyfish_ratio_model: 0.7992
  jellyfish_crr_rss_gib: 45.19
  full_suite: "639 passed / 0 failed / 3 ignored (39 binaries)"
  dense_differential: "18 passed / 0 failed (incl 3 new bucketed tests)"
  golden_sha256: "5/5 release + 5/5 dev (UNCHANGED)"
  compact_lib: "8 passed / 0 failed"
  clippy: "-D warnings clean (0)"
  fmt: "--check clean (0)"
  mmap_count_compact_rs: 0
  bucket_count_compact_rs: 45
  cargo_toml_lock_byte_unchanged: true
tech-stack: [rust, cgroup-v2, systemd-run, sys-info, tempfile]
key-files:
  - src/hash/compact.rs
  - src/hash/table.rs
  - tests/dense_differential_tests.rs
  - scripts/bench/measure_rss.py
key-decisions:
  - "Precondition gate FIRES: keys-only CRR-projected end-to-end 52.901 GiB (model) / 50.26 GiB (process-RSS-scaled) BOTH > jellyfish 45.19 GiB -> implement prefix-bucketed write (D-03 measure-first, decision 3)."
  - "Bucketing confined to for_each_entry's pure-compact SORTED branch; ONE slot scan -> 12-byte (u64 key,u32 count) LE records spilled to 256 top-8-bit prefix buckets under TempFileManager RAII + temp_lifecycle startup sweep; per-bucket ascending bounded read_exact -> sort_unstable -> emit through the SAME format.rs canonical writer. Ascending bucket order => globally ascending => byte-identical. Public API + count.rs:778 call pattern UNCHANGED; Wide path untouched (D-02); window-spill stays DEFERRED (D-03)."
  - "12-byte spill records (compact native widths), NOT the 20-byte on-disk .rkdb record — the canonical writer callback still emits the on-disk format, so output bytes are unchanged."
  - "Disk precheck via the existing sys_info::disk_info dependency (free in decimal KB, x1000 -> bytes; VERIFIED against sys-info-0.9.1 c/linux.c get_disk_info/device_space); clear Err if insufficient, warn+skip if undeterminable. Zero new deps (D-05)."
  - "cgroup memory.peak is a page-cache-inclusive UPPER BOUND (capped at MemoryMax); GNU-time process maxrss is the fair metric. Bucketed process RSS 9.082 GiB < keys-only 10.955 GiB baseline (drop 1.873 GiB); temp-disk spill 2.927 GiB is direct evidence the bucketed path ran."
patterns-established:
  - "Prefix-bucketed sorted write: spill sort buffers (not counting) to RAII temp files, one bucket resident, never mmap, bounded read_exact — reusable for any large sorted gather."
  - "Keys-only-vs-bucketed comparison sourced from the RECORDED prior baseline (not recomputed from the new run) so projection labels stay honest."
requirements-completed: [BENCH-03, DENSE-03, FOUND-03]
requirements-deferred: [BENCH-02]
coverage:
  - id: D1
    description: "Prefix-bucketed sorted write byte-identical to keys-only + golden (ascending bucket order => globally ascending; RAII temp, never mmap, bounded read_exact)"
    requirement: "DENSE-03"
    verification:
      - kind: unit
        ref: "tests/dense_differential_tests.rs#bucketed_sorted_write_bytes_equal_keys_only_and_golden"
        status: pass
      - kind: unit
        ref: "tests/dense_differential_tests.rs#bucketed_sorted_write_multibucket_synthetic_and_filtered"
        status: pass
      - kind: unit
        ref: "tests/dense_differential_tests.rs#bucketed_temp_files_raii_cleanup_success_and_error"
        status: pass
      - kind: integration
        ref: "cargo test --release --test golden_sha256_tests (5/5) + dev (5/5)"
        status: pass
    human_judgment: false
  - id: D2
    description: "Pure-Rust gates: mmap==0 in compact.rs, Cargo.toml+lock byte-unchanged (zero new deps), clippy -D warnings + fmt clean, full suite green"
    requirement: "FOUND-03"
    verification:
      - kind: other
        ref: "grep -cE 'mmap|memmap' src/hash/compact.rs == 0; git diff --name-only Cargo.toml Cargo.lock empty"
        status: pass
      - kind: other
        ref: "cargo clippy --all-targets -- -D warnings (exit 0); cargo fmt --check (exit 0); cargo test (639/0/3)"
        status: pass
    human_judgment: false
  - id: D3
    description: "Bucketed slice re-measurement + honest keys-only-vs-bucketed report + revised CRR projection (methodology_validation); micro-slice byte-identity preserved"
    requirement: "BENCH-03"
    verification:
      - kind: integration
        ref: "python3 scripts/bench/measure_rss.py --micro-slice (sha 9c3c20a6..., totals 340062/24102, all 5 checks pass)"
        status: pass
      - kind: integration
        ref: "python3 scripts/bench/measure_rss.py --slice-4m --repeats 3 (all 5 checks pass: counting>=8GiB, temp_spill>0, procRSS<keys-only baseline, totals deterministic)"
        status: pass
    human_judgment: false
  - id: D4
    description: "BENCH-02 closure on peak RSS — the fair CRR1936095 verdict run"
    requirement: "BENCH-02"
    verification: []
    human_judgment: true
    rationale: "The CRR1936095 verdict run is USER-SCHEDULED (D-04, 05-V9 MANUAL) and was NOT auto-launched. The bucketed CRR projection (~36.1 GiB model, 0.80x jellyfish 45.19) is a projection from the 4M methodology_validation slice, NOT a measured CRR result. BENCH-02 cannot be auto-claimed; wall parity remains MEDIUM/LOW confidence until the user-scheduled verdict run."
duration: 33min
completed: 2026-12-22
status: complete
---

# Plan 05-04 summary — GATED prefix-bucketed sorted write (byte-identical) + honest bucketed re-measurement

**The precondition gate FIRED (keys-only CRR-projected end-to-end 52.901 GiB model / 50.26 GiB process-RSS-scaled, both > jellyfish 45.19 GiB), so the prefix-bucketed sorted write was implemented: 256 top-8-bit prefix buckets, ONE bucket resident at a time (~0.1 GiB at CRR), RAII temp spill, NEVER mmap, bounded read_exact — byte-identical .rkdb. The bucketed CRR end-to-end projection is now ~36.1 GiB (0.80x jellyfish), down from ~52.9 GiB (1.17x).**

**Headline: BENCH-02 is STILL NOT claimed. The CRR1936095 verdict run is USER-SCHEDULED (D-04); 05-V9 is MANUAL. No full CRR count+compare was launched. The bucketed projection beats jellyfish but is a projection (methodology_validation), NOT a measured CRR result.**

## Precondition gate evaluation (evaluated FIRST, from Plan 03's report)

Read `target/benchmarks/report-rss-compact.md` (Plan 05-03 measured, git `155dde5`):

| keys-only CRR-projected end-to-end | GiB | vs jellyfish 45.19 |
|---|---|---|
| model (8 B/distinct sort Vec) | **52.901** | > 45.19 |
| process-RSS-scaled (GNU time, cleaner) | **50.26** | > 45.19 |
| cgroup-scaled (page-cache-inclusive upper bound) | 93.964 | > 45.19 |

Both fair estimates (52.901 model, 50.26 process-RSS-scaled) exceed jellyfish
**45.19 GiB** → **the gate FIRES** → implement the prefix-bucketed write (D-03
measure-first, decision 3). Had it been <= 45.19 GiB this plan would have been
recorded satisfied-without-change; it is NOT, so T1+T2 were executed.

## T1 — Prefix-bucketed sorted write (gated) + byte-identity

`CompactTable::for_each_sorted_bucketed(filter, emit, temp_dir)` in
`src/hash/compact.rs`:

1. **Disk precheck** (T-05-08): worst-case spill `len() x 12 B` vs free local
   disk via the existing `sys_info::disk_info` dependency (free reported in
   decimal KB, `x1000` -> bytes — VERIFIED against sys-info-0.9.1
   `c/linux.c` `get_disk_info`/`device_space`: `f_bavail x f_bsize / 1000`).
   Clear `Err` if insufficient; warn+skip if undeterminable (write errors still
   surface). **Zero new deps** (D-05).
2. **RAII temp lifecycle** (MERGE-03): `sweep_stale_merge_dirs` startup sweep +
   process-unique `create_merge_temp_subdir` + `TempFileManager::new(subdir, "sort")`
   (the real types — RESEARCH §11's "TempPolicy" label is a misnomer). Drop
   cleanup on success/error; the startup sweep covers `panic="abort"`/SIGKILL
   where Drop never runs.
3. **ONE slot scan** reconstructing `(key,count)` for filter-passing occupants,
   appended as **12-byte LE records** (`u64` key + `u32` count — compact native
   widths, NOT the 20-byte on-disk record) to the per-bucket temp file selected
   by the **top 8 key bits** (`shift = 2k - 8`, 256 buckets), via 64 KiB buffered
   writers (256 x 64 KiB = 16 MiB resident).
4. **Per bucket b in 0..=255 ASCENDING**: bounded `read_exact` (1 MiB BufReader,
   8192-record = 96 KiB record-aligned chunks) into a `Vec` (~106 MB at CRR;
   never all buckets at once), `sort_unstable` by key, emit `(u128, u32)` through
   the **SAME `format.rs` canonical writer callback** used by keys-only.
   Ascending bucket order + ascending within-bucket => **globally ascending =>
   byte-identical**. Temp files **NEVER mmapped** (anti-pattern 5).

`src/hash/table.rs`: the `for_each_entry` **pure-compact SORTED branch**
(`spill.get().is_none()`) now delegates to `for_each_sorted_bucketed(filter,
emit, &std::env::temp_dir())`. Unsorted slot-scan branch unchanged; Dense/Wide/
spill-present sorted stay keys-only; **Wide path untouched (D-02)**. Public
`for_each_entry` signature + `count.rs:778` call pattern **UNCHANGED** (verified
sole caller). Added `#[doc(hidden)] compact_for_each_sorted_keys_only` test-only
reference so differential tests compare bucketed vs keys-only on the SAME live
table. `filtered_entry_count`/`get_filtering_stats` stay O(1) streaming.

**Byte-identity proof (real test counts):**
- `tests/dense_differential_tests.rs`: **18 passed / 0 failed** (15 prior + 3 new):
  - `bucketed_sorted_write_bytes_equal_keys_only_and_golden` (k=21 canonical;
    asserts `compact_capacity().is_some()`, >= 2 distinct prefix buckets, bytes
    == keys-only == DashMap oracle == `tests/fixtures/golden_k21_canon_sorted.rkdb`).
  - `bucketed_sorted_write_multibucket_synthetic_and_filtered` (multi-bucket
    synthetic corpus + filtered subset; non-vacuous bucket span 19-21 verified
    by a probe before coding).
  - `bucketed_temp_files_raii_cleanup_success_and_error` (RAII cleanup on
    success, on emit-error at the 5th record, and on empty table; asserts the
    temp parent dir is empty afterwards — no leaks).
- `golden_sha256_tests`: **5/5 release + 5/5 dev UNCHANGED** (05-V2; goldens NOT
  regenerated, D-10).
- `cargo test --lib hash::compact`: **8 passed / 0 failed**.

**T1 acceptance gates (real outputs):**
- `grep -c 'bucket' src/hash/compact.rs` = **45** (>= 1) ✓
- `grep -cE 'mmap|memmap' src/hash/compact.rs` = **0** (EXPECT==0; grep exit 1) ✓
- `git diff --name-only Cargo.toml Cargo.lock` = **empty** (byte-unchanged) ✓
- dense_differential bucketed==keys-only==golden ✓; golden 5/5 ✓

## T2 — Bucketed slice re-measurement + honest end-to-end report

`scripts/bench/measure_rss.py` updated: temp-disk high-water sampling
(`rustkmer-merge-*` `.chunk` under TMPDIR, ~4x/s), bucketed projection constants
(256 buckets, 12 B/record, one resident + fixed buffers), recorded keys-only
05-03 baseline comparison, and two new anti-vacuity checks
(`bucketed_temp_spill_observed`, `process_peak_below_keys_only_baseline`).
`--self-test` PASS. Every measurement preceded by a fresh `cargo build --release`
+ cold-cache evict; >4 GiB runs use the `systemd-run --user --scope MemoryMax=16G`
escape. `perf_event_paranoid` / system settings untouched.

**Micro-slice (k=31, --size 700000000 -> 2^30, --threads 2): PASS, all 5 checks.**
- totals **340062 / unique 24102**; output sha256
  **`9c3c20a6a14151bc934933d33502ac9e2236840b5d2b23ce89e4018c8b6d0ee4`** —
  **byte-identical** to the pre-refactor reference (exact full-sha match).
- counting peak 0.2 GiB (compact lazy touched-page band), wall **1.99 s < 60 s**.
- temp_spill sampled 0 B — the 289 KB micro spill is created+deleted between
  0.25 s samples (sampling artifact, NOT a fallback); the sha is the real proof.

**4M CRR slice (k=31 canonical, --size 700000000, --threads 8, MemoryMax=16G,
3 cold-cache repeats, fresh build each):**

| metric | keys-only (05-03 baseline) | bucketed (05-04) |
|---|---|---|
| **process peak RSS GiB (GNU time — fair metric)** | 10.955 | **9.082** (drop 1.873) |
| counting peak GiB (cgroup, >= 8 engagement) | 9.309 | 9.309 |
| write peak GiB (cgroup, capped upper bound) | 16.0 | 16.0 |
| end-to-end GiB (cgroup, capped upper bound) | 16.0 | 16.0 |
| temp-disk spill GiB (sampled) | 0 (in-memory sort) | **2.927** |
| wall median s | 122.24 | **79.28** (min 79.05, max 85.46) |

- totals **479,271,168 / distinct 261,863,892** — deterministic across all 3 repeats.
- counting peak **9.309 GiB >= 8 GiB** anti-vacuity floor (compact core engaged).
- **temp-disk spill 2.927 GiB** = 261,863,892 x 12 B — direct evidence the
  bucketed spill path ran (not a silent keys-only fallback).
- **process peak RSS 9.082 GiB < keys-only 10.955 GiB** — the full sort Vec
  (~1.95 GiB) is no longer resident; only ONE bucket (~12 MB) + buffers.
- wall improved 122.24 -> 79.28 s (bucketed write avoids the keys-only path's
  261M random `get_count` probes; counts travel in the spill records).
- All 5 checks pass: `counting_peak_ge_8GiB_engagement`,
  `write_peak_exceeds_counting_peak`, `totals_deterministic_across_repeats`,
  `bucketed_temp_spill_observed`, `process_peak_below_keys_only_baseline`.

**Metric caveat (honest reporting):** cgroup `memory.peak`/`memory.current` are a
SUPERSET of process RSS (page cache from input `.gz` + output `.rkdb` + temp
`.chunk` spill, plus `gunzip` children), plateauing at the MemoryMax cap (16 GiB)
— page-cache-inclusive UPPER BOUNDS, NOT clean process RSS. **GNU-time process
maxrss is the fair-comparison metric** (matches how jellyfish's 45.19 GiB was
measured). Both disclosed in the report.

**Revised CRR projection — labelled `methodology_validation`, projection only
(NOT a measured CRR result), NOT BENCH-02:** at CRR scale (2,268,474,698 distinct,
capacity 2^32, 36 GiB table):
- **BUCKETED end-to-end: 36.116 GiB (model) / 36.0 GiB (process-RSS-scaled) /
  93.963 GiB (cgroup-scaled upper bound, page-cache-inclusive).**
  - one resident bucket sort Vec = ceil(distinct/256) x 12 B = 0.099 GiB; fixed
    spill/read buffers 0.017 GiB; total bucketed write extra **0.116 GiB**.
  - **36.116 GiB model = 0.7992x jellyfish 45.19 -> BEATS jellyfish** (vs keys-only
    52.901 GiB = 1.17x, which missed).
- Keys-only comparison (recorded 05-03, retained): 52.901 / 50.26 / 93.964 GiB —
  all > 45.19 -> gate fired.

Reports: `target/benchmarks/report-rss-compact.{json,md}` (gitignored),
`grep -c 'methodology_validation'` = 2 (>= 1). **No CRR verdict auto-launched (D-04).**

## Workspace quality gates (real outputs)

- Full suite `cargo test`: **639 passed / 0 failed / 3 ignored** (39 binaries;
  636 baseline + 3 new bucketed tests).
- `cargo clippy --all-targets -- -D warnings`: **clean (exit 0)**.
- `cargo fmt --check`: **clean (exit 0)** (only plan-touched files formatted;
  shared checkout — parallel-session files untouched).
- `cargo build` (dev + release): clean; workspace compiles incl parallel code.
- `Cargo.toml` + `Cargo.lock`: **byte-unchanged** (zero new deps, D-05).
- No new `unsafe`; compact core stays safe `std` atomics (D-05).

## Task Commits

Each task committed atomically (plan-scoped files only; shared checkout — no
`git add -A`/`.`/`-a`; author Tao Zhang <forrest_zhang@163.com>):

1. **Task 1: Prefix-bucketed sorted write (gated) + byte-identity** — `b46f5df`
   (feat) — `src/hash/compact.rs`, `src/hash/table.rs`,
   `tests/dense_differential_tests.rs` (+580/-24).
2. **Task 2: Re-measure bucketed slice + honest report** — `797dcac` (test) —
   `scripts/bench/measure_rss.py` (+257/-40).

**Plan metadata:** this SUMMARY (docs commit, below).

Base HEAD `de0932c` (05-03 summary); branch `dev` (no branch create/rename/switch).
Reports live in gitignored `target/benchmarks/` (data hygiene; yeast-clean
CRR1936095 slice only).

## Files Created/Modified

- `src/hash/compact.rs` — `for_each_sorted_bucketed` + bucket constants
  (`BUCKET_PREFIX_BITS=8`, `BUCKET_RECORD_BYTES=12`, `BUCKET_SPILL_BUF_BYTES=64KiB`,
  `BUCKET_READ_BUF_BYTES=1MiB`, 8192-record chunks) + disk precheck + module docs.
- `src/hash/table.rs` — Compact sorted branch delegates to bucketed writer;
  `#[doc(hidden)] compact_for_each_sorted_keys_only` test reference; doc updates.
- `tests/dense_differential_tests.rs` — +3 helpers, +3 bucketed tests (18 total).
- `scripts/bench/measure_rss.py` — temp-disk sampling, bucketed projection,
  keys-only baseline comparison, 2 new checks, bucketed report markdown.
- `.planning/phases/05-counting-throughput-optimization/05-04-SUMMARY.md` — this file.

## Decisions Made

- Gate fires -> implement bucketing (measure-first D-03); window-spill stays
  DEFERRED (D-03), Wide untouched (D-02).
- 12-byte spill records (compact native widths), canonical writer unchanged ->
  byte-identity preserved.
- Reuse existing RAII temp infra (TempFileManager + temp_lifecycle sweep) —
  never mmap, bounded read_exact (MERGE-03 / anti-pattern 5).
- Disk precheck via existing sys-info dep (no new crate); unit conversion verified.
- Keys-only comparison projections sourced from the RECORDED 05-03 baseline, not
  recomputed from the bucketed run (honest labels).

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 2 - Blocking/lint] clippy `as_chunks` instead of constant-size `chunks_exact`**
- **Found during:** Task 1 (clippy -D warnings gate)
- **Issue:** rust-1.99 clippy flagged `chunk[..bytes].chunks_exact(BUCKET_RECORD_BYTES)`
  (constant-size chunks_exact lint).
- **Fix:** switched to `chunk[..bytes].as_chunks::<BUCKET_RECORD_BYTES>().0`
  (cleaner — iterates `&[u8;12]` directly, no manual `copy_from_slice`; remainder
  empty since `bytes` is a multiple of 12).
- **Files modified:** src/hash/compact.rs
- **Verification:** clippy -D warnings exit 0; differential 18/18 still green.
- **Committed in:** b46f5df

**2. [Rule 2 - Reporting honesty] keys-only projection labels sourced from recorded baseline**
- **Found during:** Task 2 (report review)
- **Issue:** the keys-only process-RSS-scaled / cgroup-scaled projections were
  initially recomputed from the BUCKETED run's write delta (showing 36.0 GiB
  instead of the recorded keys-only 50.26 GiB) — mislabeled.
- **Fix:** keys-only proc/cgroup-scaled projections now sourced verbatim from the
  recorded 05-03 baseline (50.26 / 93.964); current-run scaled values renamed to
  `crr_bucketed_*` and shown in the bucketed section.
- **Files modified:** scripts/bench/measure_rss.py
- **Verification:** report-only-4m regenerated; keys-only section shows
  52.901/50.26/93.964, bucketed shows 36.116/36.0/93.963.
- **Committed in:** 797dcac

**3. [Rule 2 - Test strength] test-only keys-only reference on the same live table**
- **Found during:** Task 1 (differential test design)
- **Issue:** comparing bucketed output only against an independent DashMap oracle
  would not directly prove bucketed == keys-only on the SAME compact table.
- **Fix:** added `#[doc(hidden)] compact_for_each_sorted_keys_only` so the
  differential test asserts bucketed == keys-only == oracle == golden bytes.
- **Files modified:** src/hash/table.rs, tests/dense_differential_tests.rs
- **Verification:** bucketed_sorted_write_bytes_equal_keys_only_and_golden passes.
- **Committed in:** b46f5df

**Grounding note (not a code deviation):** RESEARCH §11's "TempPolicy" is a
misnomer (flagged in the plan read_first); the real types `TempFileManager`
(streaming_merge.rs) + `temp_lifecycle.rs` were used, as instructed.

---

**Total deviations:** 3 auto-fixed (1 lint-blocking, 1 reporting-honesty, 1 test-strength).
**Impact on plan:** All auto-fixes necessary for correctness/honesty/test strength. No scope creep; D-01..D-05 preserved.

## Issues Encountered

- clippy `as_chunks` lint (resolved, deviation 1).
- Micro-slice temp_spill sampled 0 B: the sub-second 289 KB micro spill is
  created+deleted between 0.25 s samples — a sampling artifact, NOT a keys-only
  fallback. The byte-identity sha is the real micro proof; the 4M temp spill
  (2.927 GiB) confirms bucketed engagement at scale. Documented in the report.
- A 900 s foreground test timeout exceeded the 600 s cap and auto-backgrounded the
  golden+lib test run; waited via process_manage (no re-run). Resolved.

## User Setup Required

None - no external service configuration required.

## Next Phase Readiness

- Phase 05 implementation waves complete: compact core (05-01/02), measurement
  infra + concurrency (05-03), and the gated prefix-bucketed write (05-04).
- The bucketed CRR end-to-end projection (~36.1 GiB, 0.80x jellyfish) beats the
  jellyfish RSS ceiling; byte-identity, RAII temp, never-mmap, pure-Rust gates all green.
- **BENCH-02 NOT claimed / CRR verdict USER-SCHEDULED (D-04, 05-V9 MANUAL).** The
  fair CRR1936095 count+compare run must be launched by the user to convert the
  projection into a measured BENCH-02 result; wall parity remains MEDIUM/LOW
  confidence until then. Ready for `/gsd-verify-work` (05-V2 golden re-run,
  05-V8 bucketed write-peak) and the user-scheduled 05-V9 verdict.

---
*Phase: 05-counting-throughput-optimization*
*Completed: 2026-12-22*
