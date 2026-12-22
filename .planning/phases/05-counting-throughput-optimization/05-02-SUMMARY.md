---
phase: 05-counting-throughput-optimization
plan: 02
subsystem: hash
tags: [rust, kmer, compact-table, lock-free, facade, differential-oracle, memory-model, pyo3]

# Dependency graph
requires:
  - phase: 05-counting-throughput-optimization
    provides: "05-01 CompactTable pure-safe lock-free core (src/hash/compact.rs): CountOutcome{Inserted,Incremented}, add_count, increment_no_total->ProcessingResult<CountOutcome>, reconstruct, for_each_sorted/for_each_unsorted/for_each_entry, memory_usage, capacity, stored_key_bytes"
provides:
  - "Dense (k<=32) production counting routed to CompactTable via the KmerCounter facade, every public signature / CLI flag / Python binding preserved"
  - "DashMap retained as (a) independent differential oracle (new_dashmap_oracle) and (b) below-capacity-floor fallback (decision 6)"
  - "Compact capacity memory model (capacity*9, occupancy-independent) wired into memory_usage(); dense_memory_tests deliberately updated (05-V7)"
  - "Differential extension (05-V1): compact == independent DashMap oracle == independent u128 reference across canonical/non-canonical, k boundaries, overflow, small-capacity, Wide, fallback, sorted .rkdb sha"
affects: [05-03, BENCH-02, DENSE-01, DENSE-02, DENSE-03, FOUND-03, pyo3, memory-model-baselines]

# Actuals (#2632) — chars/4 over the realized net diff (74434 chars / 4).
actuals:
  tokens: 18608
  tasks: 3
  commits: 4

# Tech tracking
tech-stack:
  added: []   # D-05: zero new deps; Cargo.toml + Cargo.lock byte-unchanged; sha2 already a production dep
  patterns:
    - "facade width-dispatch: CounterTable::Compact{table, spill:OnceLock<DashMap<u64,u32>>, key_limit} | Dense(DashMap<u64,u32>) | Wide(DashMap<u128,u32>)"
    - "unique-kmer count bumped ONLY on CountOutcome::Inserted / AddOutcome::Inserted (pitfall 16); totals batched upstream; overflow returns Err before any total counted (WR-03)"
    - "capacity sizing next_pow2(max(1024, ceil(n/0.7))) via exact u128::div_ceil; below floor lsize>=2k-32 -> DashMap fallback"
    - "independent differential oracle (never compact-vs-itself): new_dashmap_oracle + pure u128 BTreeMap reference"

key-files:
  created: []
  modified:
    - src/hash/table.rs
    - pyo3/src/counter.rs
    - tests/dense_differential_tests.rs
    - tests/dense_memory_tests.rs

key-decisions:
  - "Route Dense k<=32 to CompactTable in the facade (table.rs), NOT by modifying compact.rs; compact core untouched (05-01 surface consumed as-is)"
  - "Lazy OnceLock<DashMap> spill only for out-of-range (>=2^(2k)) legacy/test keys; production encoder always in-range so the CLI/Python hot path never touches it and for_each_entry delegates straight to the core (byte-identity)"
  - "--size is now an expected-distinct hint mapped to pow2 slots at load ~0.7 (documented semantic shift, anti-pattern 7); compact pre-allocates capacity*9 up front"
  - "Builder max_count now honored via with_max_count (was silently dropped -> always u32::MAX); enables the forced-overflow differential test"
  - "memory_usage() compact arm = capacity*9 (real pre-allocation, occupancy-independent); sharded fallback + Wide keep the 24+key+4 per-entry model"
  - "Deliberate, documented memory-test update (pitfall 15 / 05-V7), never silent deletion; three pre-existing dense_memory_tests retained green"

patterns-established:
  - "Facade preserves every public signature while swapping the storage engine; width stays on the TABLE not the KEY"
  - "Differential tests assert compact_capacity().is_some() (engagement, non-vacuous) and compare against TWO independent references"

requirements-completed: [BENCH-02, DENSE-01, DENSE-02, DENSE-03, FOUND-03]

# Coverage metadata (#1602) — deterministic UAT routing.
coverage:
  - id: D1
    description: "Dense k<=32 facade swapped to CompactTable preserving counting semantics and byte-identical .rkdb v2 output"
    requirement: "DENSE-02"
    verification:
      - kind: unit
        ref: "cargo test --lib hash:: (40 passed / 0 failed)"
        status: pass
      - kind: integration
        ref: "cargo test --release --test golden_sha256_tests (5 passed / 0 failed)"
        status: pass
    human_judgment: false
  - id: D2
    description: "Differential agreement: compact == independent DashMap oracle == independent u128 reference across canonical/non-canonical, k boundaries, overflow, small-capacity, Wide, fallback, sorted .rkdb sha (05-V1)"
    requirement: "DENSE-03"
    verification:
      - kind: integration
        ref: "cargo test --test dense_differential_tests (15 passed / 0 failed)"
        status: pass
      - kind: integration
        ref: "cargo test --test dense_proptest_tests (3 passed / 0 failed)"
        status: pass
    human_judgment: false
  - id: D3
    description: "DENSE-01 memory halving realized and the compact capacity memory model deliberately documented/pinned (05-V7)"
    requirement: "DENSE-01"
    verification:
      - kind: integration
        ref: "cargo test --test dense_memory_tests -- --test-threads=1 (4 passed / 0 failed; k21/k64 RSS ratio A=0.2727 B=0.3562, k21=18.88 vs k64=69.21 B/entry)"
        status: pass
    human_judgment: false
  - id: D4
    description: "Public API / CLI / Python binding preservation (FOUND-03): every signature unchanged, pyo3 compiles, get_stats surface intact"
    requirement: "FOUND-03"
    verification:
      - kind: other
        ref: "cargo check --workspace (exit 0) && cargo check --manifest-path pyo3/Cargo.toml (exit 0)"
        status: pass
      - kind: integration
        ref: "cargo test --release --test golden_sha256_tests (5/0 byte-identity)"
        status: pass
    human_judgment: false
  - id: D5
    description: "BENCH-02 facade prerequisite: the compact path now runs for k<=32 (CRR1936095 is k=31); the fair verdict run itself is NOT executed here"
    requirement: "BENCH-02"
    verification: []
    human_judgment: true
    rationale: "The BENCH-02 verdict run (CRR1936095 median-of-3 cold-cache, ~3h) is USER-scheduled per D-04 and owned by Plan 05-03; this plan delivers and test-proves the compact facade prerequisite only. No benchmark verdict is claimed."

# Metrics
duration: 31min
completed: 2026-12-22
status: complete
---

# Phase 05 Plan 02: FACADE integration (Dense→Compact swap) Summary

**Dense k≤32 counting now runs on the pure-Rust lock-free CompactTable through the KmerCounter facade — every public signature, CLI flag and Python binding preserved, .rkdb v2 output byte-identical, and differential-identical to two independent oracles; DashMap kept as oracle + below-floor fallback.**

## Performance

- **Duration:** 31 min
- **Started:** 2026-12-22T06:12:42Z
- **Completed:** 2026-12-22T06:44:07Z
- **Tasks:** 3 (T1 facade swap, T2 differential extension 05-V1, T3 deliberate memory-model update 05-V7)
- **Files modified:** 4 (`src/hash/table.rs`, `pyo3/src/counter.rs`, `tests/dense_differential_tests.rs`, `tests/dense_memory_tests.rs`)

## Accomplishments

- **T1 — Facade swap:** `CounterTable::Compact { table: CompactTable, spill: OnceLock<DashMap<u64,u32>>, key_limit }` routes the Dense path (k≤32) to the compact core when capacity meets the floor `lsize >= 2k-32`; below floor (or >2^32) it falls back to the retained sharded `DashMap<u64,u32>` (decision 6). Wide (k>32) is untouched (D-02). Every public method signature is unchanged; `unique_kmers` bumps only on `Inserted` (pitfall 16); overflow returns `Err(HashTableOverflow)` with the verbatim message, never panics; WR-02 partial-merge atomics and WR-03 total-exclusion preserved.
- **T2 — Differential extension (05-V1):** 9 new tests (15 total) prove compact == independent `new_dashmap_oracle()` DashMap == independent u128 `BTreeMap` reference — never compact-vs-itself (`compact_capacity().is_some()` asserts engagement). Covers k∈{1,5,15,21}×canonical{on,off} over a seeded synthetic corpus (invalid bases, lowercase, short reads, empty records, palindromic-rich, long records), forced overflow (`max_count(3)`), forced small-capacity HashFull, below-floor fallback k=31/32, Wide k=64 alignment, and sorted `.rkdb` byte+sha256 equality.
- **T3 — Deliberate memory-model update (05-V7 / pitfall 15):** `memory_usage()` compact arm reports the real pre-allocation `capacity*9` (occupancy-independent); `dense_memory_tests.rs` header + slot-constant docs updated and a new `compact_memory_usage_follows_capacity_model` test added. All three pre-existing tests retained green. DENSE-01 realized: k21/k64 RSS bytes-per-entry ratio **0.2727 / 0.3562** (both orders) vs the pre-fix inverted **1.487**.

## Task Commits

Each task committed atomically (plan-scoped files only; author Tao Zhang <forrest_zhang@163.com>):

1. **Task 1: facade Dense→Compact swap (API + oracle + memory model)** — `10d5f76` (feat)
2. **Task 2: differential oracle extension (05-V1) + Wide alignment** — `755aba2` (test)
3. **Task 3: deliberate dense_memory_tests update (05-V7)** — `ef36a7a` (test)
4. **Wave gate: clippy div_ceil + doc-list fixes, rustfmt** — `b607ab2` (style)

**Plan metadata:** this SUMMARY commit (docs: complete plan).

_Cargo.toml + Cargo.lock byte-unchanged across e821290→HEAD (D-05, zero new deps). No `unsafe` added; facade is safe Rust._

## Files Created/Modified

- `src/hash/table.rs` — Compact variant + routing (`compact_target_capacity`, `new`→`with_max_count`, `compact_capacity`), all accessor/mutator/merge/emit arms, `memory_usage` capacity model, builder honors `max_count`, `seed_saturated` via public `add_count(key,u32::MAX)`; in-file memory test deliberately rewritten to `dense_counter_memory_usage_follows_compact_capacity_model`.
- `pyo3/src/counter.rs` — `PyCounter.inner` doc comment only (compact interior mutability); **no signature change**.
- `tests/dense_differential_tests.rs` — +9 tests / helpers (synthetic corpus, independent references, overflow/HashFull/fallback/Wide/sorted-sha).
- `tests/dense_memory_tests.rs` — header + slot-constant docs updated to the compact model; +`compact_memory_usage_follows_capacity_model`; three existing tests unchanged.

## API-preservation evidence

- **Signatures:** `new`, `with_max_count`, `KmerCounterBuilder::{new,canonical,capacity,max_count,threads,build}`, `increment`, `increment_no_total`, `get_count`, `get_all_counts`, `filter_by_count`, `filtered_entry_count`, `for_each_entry`, `reset`, `memory_usage`, `merge`, `stored_key_bytes`, `uses_dense_storage`, `total_kmers`, `unique_kmers` — all unchanged. Two new `#[doc(hidden)]` test-only helpers added (`compact_capacity`, `new_dashmap_oracle`); no existing signature altered.
- **Python:** `cargo check --manifest-path pyo3/Cargo.toml` exit 0; `get_stats`/`add_kmer`/`PyCounter` surface intact (doc-only edit).
- **Byte-identity:** `cargo test --release --test golden_sha256_tests` **5/0** (incl. `golden_rkdb_sha256_unchanged_post_dense`, `dense_write_path_bytes_match_a_hand_built_reference`, `write_read_write_is_byte_idempotent`).
- **Workspace:** `cargo check --workspace` exit 0 (parallel genome-profiling/smudgeplot code compiles).

## Real test counts (dev profile unless noted)

| Gate | Result |
|---|---|
| `cargo test --lib hash::` | **40 passed / 0 failed** (230 filtered) |
| `cargo test --test dense_differential_tests` | **15 passed / 0 failed** (6 pre-existing + 9 new) |
| `cargo test --test dense_memory_tests -- --test-threads=1` | **4 passed / 0 failed** (3 retained + 1 new) |
| `cargo test --test dense_proptest_tests` | **3 passed / 0 failed** |
| `cargo test --release --test golden_sha256_tests` | **5 passed / 0 failed** |
| `cargo check --workspace` / `pyo3` | exit 0 / exit 0 |
| `cargo fmt --check` | clean |
| `cargo clippy --lib --tests` | plan files clean (4 pre-existing out-of-scope warnings remain) |

**Differential agreement:** compact == DashMap oracle == u128 reference on decoded multiset + total + unique for every cell; overflow saturates at the ceiling with the verbatim message; small-capacity returns typed HashFull ("raise --size"); fallback k=31/32 and Wide k=64 agree; sorted `.rkdb` bytes + sha256 identical.

**Memory (DENSE-01):** k21 = **18.88 B/entry**, k64 = **69.21 B/entry** (order A); ratio A=**0.2727**, B=**0.3562** (both < 1.0). Compact capacity model: 4M entries → 2^23 slots → `memory_usage = 8388608*9 = 75497472`, occupancy-independent.

## Memory-test update rationale (pitfall 15 / 05-V7)

The dense path no longer stores a sharded `(u64,u32)` slot per entry; it pre-allocates `capacity` slots of **8 B packed word + 1 B reprobe sidecar = 9 B/slot**, `capacity = next_pow2(max(1024, ceil(entries/0.7)))`. So `memory_usage()` reports `capacity*9`, **occupancy-independent**, not the old ~37 B/entry sharded amortization. This is a **DELIBERATE, DOCUMENTED** update, not a silent deletion:
- In-file test renamed `dense_counter_memory_usage_halved_for_k21` → `dense_counter_memory_usage_follows_compact_capacity_model`; the obsolete `0.4..=0.7` payload-ratio band and `wide-dense == N*8` assertions are explicitly declared obsolete in the doc and replaced by the exact capacity model (k=21, N=4096 → 8192 slots → 73728 B vs wide 180224 B).
- `dense_memory_tests.rs`: header + `DENSE_SLOT_BYTES` doc updated; new `compact_memory_usage_follows_capacity_model` observes live `compact_capacity()` and pins `capacity*9` + occupancy-independence. The three pre-existing tests are retained **unchanged and green**: `slot_layout_is_pinned_for_both_widths` (language constants 16/32 B), `real_counter_reports_the_width_it_actually_stores` (8 B for k≤32 incl. below-floor k=32 fallback), `k21_counting_memory_is_below_k64_over_the_same_entry_count` (RSS ratio < 1.0 both orders).
- Non-vacuity guard held: `grep -c 'DashMap' tests/dense_memory_tests.rs == 0`; all three fn guards present.

## Decisions Made

- Width stays on the TABLE, not the KEY (a `KmerKey` enum's u128 variant forced 48-byte slots → ratio 1.487 in the pre-fix tree).
- Lazy `OnceLock<DashMap>` spill preserves pre-refactor semantics for out-of-range (≥2^(2k)) keys that legacy/facade tests feed to small-k counters; production `encode_kmer_bytes_u128` always yields key < 2^(2k), so the hot path never touches the spill and `for_each_entry` delegates straight to the core (byte-identity). Compact/spill key ranges are disjoint (`compact < key_limit <= spill`), so no key collides.
- `--size` semantic shift documented (anti-pattern 7): expected-distinct hint → pow2 slots at load ~0.7; compact pre-allocates up front. Default `--size 1000000` at k=31 maps to 2^21 < floor 2^30 → stays sharded (documented; engaging compact at k=31 needs `--size ≳ 7.5e8`).
- Builder `max_count` honored via `with_max_count` (fixes a latent drop; enables the forced-overflow test). `new()` keeps `u32::MAX`.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 2 — Missing Critical] Builder `max_count` was silently dropped**
- **Found during:** Task 1 (facade swap), needed for Task 2 forced-overflow test.
- **Issue:** `KmerCounterBuilder::build()` ignored `self.max_count` (always `u32::MAX`), so a forced-overflow differential test could not engage a finite ceiling.
- **Fix:** route `build()` through `with_max_count(..., self.max_count)`; `with_max_count` passes and stores `max_count`.
- **Files modified:** `src/hash/table.rs`
- **Verification:** `forced_overflow_compact_matches_oracle` (max_count=3 → Err + saturated count 3, verbatim message, WR-03 total exclusion).
- **Committed in:** `10d5f76`.

**2. [Rule 2 — Correctness] clippy lints introduced by the new facade/test code**
- **Found during:** wave gate (`cargo clippy`).
- **Issue:** `manual_div_ceil` in `compact_target_capacity` + the capacity-model test; `doc_list_item_without_indentation` in the `memory_usage` doc (a line starting `+ ` read as a markdown list item); rustfmt churn.
- **Fix:** use `u128::div_ceil(7)` (semantically identical exact ceil); reword the doc line; rustfmt the two files.
- **Files modified:** `src/hash/table.rs`, `tests/dense_memory_tests.rs`, `tests/dense_differential_tests.rs`
- **Verification:** re-ran lib hash:: 40/0, differential 15/0, memory 4/0, proptest 3/0, golden(release) 5/0; `cargo fmt --check` clean; plan files clippy-clean.
- **Committed in:** `b607ab2`.

### Documented cross-plan handoff (NOT fixed here — outside `files_modified`)

The capacity-based `memory_usage()` deliberately changes the memory model, so two tests that pin the **old per-entry model** now fail and belong to **Plan 05-03 Task 3** (full-workspace suite + wheel gate; "update the recorded baseline deliberately… document, don't silently drift"):
- `tests/dense_merge_integration_tests.rs:488` (`dense_count_then_merge_matches_u128_merge_k21`): `modelled_bytes = counter.memory_usage()` now **73728** (capacity*9) vs the old pin **720** (unique*36). **Confirmed failing** (real run). The other two merge tests PASS — merge logic and `.rkdb` v2 layout are preserved; only the memory-model pin needs Plan 03's deliberate update.
- `pyo3/tests/test_counter.py:875` (`test_memory_usage_increases_with_kmers`): asserts `memory_after > memory_before`, but compact `memory_usage` is occupancy-independent (pre-allocated) → expected to fail. Not run here (wheel build is Plan 03 scope); inferred from the capacity model + code.

### Out-of-scope pre-existing clippy lints (left untouched)

- `src/cli/commands/count.rs:750,755` + `src/kmer/encoding.rs:465` — **Plan 03 scope** (per task hard constraint).
- `tests/compact_table_tests.rs:70` (`byte_str`) — pre-existing **wave-1 / 05-01** lint, outside 05-02 `files_modified`; left untouched.

---

**Total deviations:** 2 auto-fixed (1 missing-critical, 1 correctness/lint) + 1 documented cross-plan handoff + pre-existing out-of-scope lints.
**Impact on plan:** All auto-fixes necessary for correctness/testability and the wave gate. No scope creep; compact core (`src/hash/compact.rs`) untouched; no files outside the plan's `files_modified` committed.

## Issues Encountered

- `execute_code` is blocked unattended → used tracked `patch` / `terminal` tools instead.
- rustfmt auto-lint skipped for this workspace on every `patch` → ran `cargo fmt --check` + `rustfmt --edition 2021` explicitly on the two flagged plan files (no parallel-session files touched).
- Shared checkout with an active parallel session (genome-profiling/smudgeplot): committed ONLY plan-scoped files via explicit `--files` paths; never `git add -A`/`.`/`-a`. Verified each commit with `git show --stat`.

## User Setup Required

None — no external service configuration required. (The BENCH-02 verdict run is user-scheduled per D-04, not auto-launched.)

## Next Phase Readiness

- Compact facade live for k≤32; Wide unchanged; DashMap retained as independent oracle + below-floor fallback. Ready for **Plan 05-03**.
- **Plan 03 must:** deliberately update the two memory-model baselines above (`dense_merge_integration_tests.rs:488`, `pyo3/tests/test_counter.py:875`); run the full workspace suite + wheel gate (FOUND-01); fix the 3 Plan-03 clippy lints; and schedule the **BENCH-02 verdict** (CRR1936095 median-of-3 cold-cache) — **user-scheduled per D-04**, iterate on the 4M-record slice, do not auto-launch.
- No BENCH-02 verdict is claimed by this plan; yeast remains `methodology_validation` only.

---
*Phase: 05-counting-throughput-optimization*
*Completed: 2026-12-22*
