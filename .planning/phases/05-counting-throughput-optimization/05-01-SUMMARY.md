---
phase: 05-counting-throughput-optimization
plan: 01
subsystem: counting-core
tags: [compact-table, lock-free, atomics, gf2, open-addressing, triangular-probing, byte-identity, tracer, pure-rust]
requires: []
provides:
  - "src/hash/compact.rs — CompactTable: corrected Design A1' lock-free counting core (AtomicU64 [raw:30|count:32] word + AtomicU8 reprobe sidecar), GF(2) store-high/imply-low hash + pseudo-inverse, triangular reprobing, CAS insert/increment/get_count/add_count, stored-j reconstruction, sorted/unsorted streaming iteration, capacity-floor guard"
  - "HashMatrix / InvMatrix / reconstruct_key public math helpers (k=31/32 provable without 8/32 GiB allocation)"
  - "CountOutcome / AddOutcome / CompactError public types for facade wiring"
  - "tests/compact_table_tests.rs — end-to-end tracer: encode -> count -> sort -> format.rs writer -> SHA-256 vs an INDEPENDENT BTreeMap oracle (stays non-vacuous after Plan 02 facade swap)"
  - "8 unit regression gates (V3 reconstruct / V4 overflow / V5 empty_marker + aliasing/floor/clamp/contention/sidecar-publication/env-seed)"
affects:
  - "05-02: facade wiring consumes CompactTable + CountOutcome (unique bumped ONLY on Inserted); below-floor regimes route to DashMap"
  - "05-03: phase gates (full workspace + release golden + wheel) run over the wired facade"
  - "05-04: prefix-bucketed write measurement (36.1 GiB model) builds on the sorted key-array path"
tech-stack:
  added: []
  patterns:
    - "A1' packed word (raw<<32)|count + dense AtomicU8 reprobe sidecar (j+1, 0=empty/unpublished); empty <=> word==0 (count>=1 invariant, no tombstones, monotone counts => no ABA)"
    - "GF(2) store-high/imply-low: home=M·key, raw=key>>lsize, low=Inv·(home|raw<<lsize); Inv=[M_low^-1 | M_low^-1·M_high] via jellyfish-style column Gauss-Jordan (rectangular_binary_matrix.cc:160-210 port, pure Rust)"
    - "Hot-path lookup verification by HOME-COMPARE ((s - T[jw-1]) & mask == home), no inverse multiply; inverse only in reconstruct/iteration"
    - "Triangular reprobing s=(home+T_j)&mask is INTEGER addition mod 2^lsize (NOT GF(2) XOR) => reconstruct uses integer subtraction, no Inv·T_j linearity shortcut"
    - "Insert CAS-from-0 AcqRel; winner publishes sidecar Release AFTER CAS then bumps occupied Relaxed; readers Acquire; jw==0 bounded retry-on-same-slot (spin then yield) converges (no deletes)"
    - "Increment contention retries the SAME slot (never advances probe, pitfall 7); facade owns unique on the Inserted winner (pitfall 16)"
    - "Independent-oracle tracer: BTreeMap accumulator + per-window encode family (NOT KmerCounter, NOT the table under test) — the 03-06 self-fulfilling-oracle lesson"
key-files:
  created:
    - src/hash/compact.rs
    - tests/compact_table_tests.rs
  modified:
    - src/hash/mod.rs
key-decisions:
  - "Implement corrected A1' (word + reprobe sidecar), NOT RESEARCH Design A1: A1's vacuous j-search mis-reconstructed 553/3000 entries (executed probe, seed 7, k=21, lsize=13, load 0.366); A1's own 5000/5000 probe ran at load ~5.8e-7 so reprobing was never exercised. jellyfish stores the reprobe count inside the key word, unaffordable alongside a full u32 count."
  - "increment_no_total returns ProcessingResult<CountOutcome> (Inserted/Incremented); Overflow/Full are Err variants. The facade bumps unique ONLY on Inserted. (step-8 outcome-enum requirement supersedes the step-7 '()' signature sketch.)"
  - "add_count(key,0) rejected with CompactError::ZeroCount (Rule 2 input validation): compact counts are >=1 by construction; a 0-count word with raw==0 would collide with the empty marker. Production merge sources (get_all_counts) never yield 0."
  - "Fixed reproducible GF(2) seed DEFAULT_HASH_SEED=0x525553544B4D4552 (ASCII 'RUSTKMER'); env override RUSTKMER_COMPACT_HASH_SEED (hex/decimal, invalid->default, never panics) for differential fuzzing ONLY — no CLI flag."
  - "Capacity floor raw_bits=2k-lsize<=32 enforced in validate_capacity (pure math, no allocation): k=31 needs lsize>=30, k=32 needs lsize>=32, k=21 needs lsize>=10. Below floor => typed CompactError::BelowCapacityFloor; facade keeps DashMap (Plan 02). Never a silent failure."
  - "Reprobe limit clamped while T[limit]>=capacity (jellyfish storage.cc:13-42): 1024->44, 2048->63, 4096->90, 8192+->126; sidecar j+1<=127 fits u8."
  - "Overflow message VERBATIM 'K-mer count overflow reached maximum value {}' (max_count), Err WITHOUT incrementing; add_count merge predicate existing>u32::MAX-count => Err 'Count overflow during merge' (mirrors table.rs bump_entry)."
patterns-established:
  - "Prove the counting core at the TABLE BOUNDARY (encode->count->sort->write->hash vs independent oracle) BEFORE facade wiring, so the tracer stays a real regression gate after the swap."
  - "Math-only unit gates for k=31/32 (HashMatrix + reconstruct_key + simulated occupancy HashMap) exercise the full 62/64-bit key space and j>0 reprobing WITHOUT allocating 8/32 GiB."
  - "Crafted same-home collision group (fixed home h, varying raw, low=Inv·(h|raw<<lsize)) deterministically forces j>0 AND directly validates M·Inv=identity."
requirements-completed: [BENCH-02, DENSE-01, DENSE-02, DENSE-03, FOUND-03]
coverage:
  - id: D1
    description: "CompactTable A1' core: GF(2) hash + triangular probing + CAS insert/increment/get_count/add_count + stored-j reconstruction + streaming iteration, pure safe std atomics, zero new deps"
    requirement: "DENSE-01"
    verification:
      - kind: unit
        ref: "cargo test --lib hash::compact -> 8 passed; 0 failed (reconstruct/overflow/empty_marker/aliasing_same_raw/capacity_floor_and_clamp/hot_key_contention/sidecar_publication/env_seed_override)"
        status: pass
      - kind: other
        ref: "grep -v '^[[:space:]]*//' src/hash/compact.rs | grep -c unsafe = 0; grep -cE 'std::ffi|extern \"C\"|bindgen|libc::' = 0; git diff 353d6eb HEAD -- Cargo.toml Cargo.lock = empty"
        status: pass
    human_judgment: false
  - id: D2
    description: "End-to-end tracer: compact path .rkdb output BYTE-IDENTICAL to an independent BTreeMap oracle (encode->count->sort->format.rs writer->SHA-256), canonical+non-canonical, k=1/21, loads to 0.68, same-raw aliasing, all-A raw=0"
    requirement: "DENSE-02"
    verification:
      - kind: integration
        ref: "cargo test --test compact_table_tests -> 11 passed; 0 failed (sha256(compact)==sha256(BTreeMap oracle) + full byte equality + decoded/raw multiset + total/unique conservation)"
        status: pass
      - kind: integration
        ref: "cargo test --release --test golden_sha256_tests -> 5 passed; 0 failed (golden fixtures stay green)"
        status: pass
    human_judgment: false
  - id: D3
    description: "V3 reconstruction exact for EVERY occupied slot incl j>0 at k in {21,31,32}, lsize in {10,13,30,32} (math-only for k=31/32); the gate that fails against A1's vacuous j-search"
    requirement: "DENSE-01"
    verification:
      - kind: unit
        ref: "cargo test --lib hash::compact::tests::reconstruct -> pass (recon_bad=0 across 7 configs; crafted same-home group forces j>0; M·key==h validated; absent keys never false-hit)"
        status: pass
    human_judgment: false
  - id: D4
    description: "V4 overflow saturates at max_count (and u32::MAX default), returns Err WITHOUT incrementing, verbatim message; add_count merge overflow predicate mirrors table.rs"
    requirement: "DENSE-03"
    verification:
      - kind: unit
        ref: "cargo test --lib hash::compact::tests::overflow -> pass (max_count=3: 4th Err, count stays 3; u32::MAX: saturates, no wrap; merge existing>MAX-count Err unchanged)"
        status: pass
    human_judgment: false
  - id: D5
    description: "V5 empty sentinel: all-A k-mer (key 0, raw 0) occupies a NON-zero word (count>=1), inserts/looks up/iterates; word==0 reads absent; clear() resets"
    requirement: "FOUND-03"
    verification:
      - kind: unit
        ref: "cargo test --lib hash::compact::tests::empty_marker -> pass; tracer_all_a_raw_zero_kmer -> pass (key 0 count 20, iterates, byte-identical)"
        status: pass
    human_judgment: false
  - id: D6
    description: "Aliasing/floor/clamp/contention/publication guards: same-raw distinct counts preserved, capacity floor typed error + clamp arithmetic, N-thread hot key exact N*M, winner-only unique, sidecar jw==0 bounded-retry convergence"
    requirement: "DENSE-01"
    verification:
      - kind: unit
        ref: "cargo test --lib hash::compact::tests::{aliasing_same_raw,capacity_floor_and_clamp,hot_key_contention,sidecar_publication} -> pass (8 threads x 10000 hot increments == 80000 exact; 8000 concurrent distinct inserts unique==8000)"
        status: pass
    human_judgment: false
  - id: D7
    description: "BENCH-02 memory MODEL: 9 B/slot => 36 GiB counting at 2^32 (load 0.528), ~52.9 GiB keys-only sorted write, ~36.1 GiB prefix-bucketed; vs DashMap 84.91 GiB (40.2 B/distinct). Core built + floor proven; the CRR1936095 verdict MEASUREMENT is user-scheduled (D-04) / Plan 03, NOT run here."
    requirement: "BENCH-02"
    verification:
      - kind: other
        ref: "memory_usage() = words.len()*8 + reprobe.len()*1 (9 B/slot) asserted by construction; capacity floor k=31=>lsize>=30 proven math-only. Actual peak-RSS/wall verdict deferred."
        status: unknown
    human_judgment: true
    rationale: "D-04: the BENCH-02 median-of-3 cold-cache CRR1936095 verdict (~3h) is scheduled by the USER and must not be auto-launched; this plan delivers the core + memory model, not the measured match/beat verdict."
duration: 24m
completed: 2026-12-22
status: complete
actuals:
  tokens: 20427
  tasks: 2
  commits: 2
plan_head_before: 353d6eb6d89bb13ad4d7126090dd6de6c94631a7
plan_head_after: b5d9319b3d0d74320a0170a436868e884c7ad0e5
---

# Phase 5 Plan 01: Compact Lock-Free Counting-Table Core Summary

**Built the corrected Design A1′ compact lock-free counting core (`CompactTable`: GF(2) store-high/imply-low hash + triangular reprobing + `AtomicU64` `[raw|count]` word + `AtomicU8` reprobe sidecar) in pure safe Rust with zero new dependencies, and proved it end-to-end at the table boundary — 11 tracer tests show the compact path's sorted `.rkdb` output is byte-identical (SHA-256 + full bytes) to an independent `BTreeMap` oracle, and 8 unit gates (V3/V4/V5 + aliasing/floor/clamp/contention/publication/env-seed) pass; facade wiring is deferred to Plan 02.**

## Performance

- **Duration:** 24 min
- **Started:** 2026-12-22T05:39:01Z
- **Completed:** 2026-12-22T06:03:25Z
- **Tasks:** 2/2
- **Files modified:** 3 (2 created, 1 modified)

## Accomplishments

- **Compact core (`src/hash/compact.rs`, 1541 lines):** `CompactTable` with the A1′ layout — `words: Vec<AtomicU64>` (`(raw<<32)|count`, `raw=key>>lsize`), `reprobe: Vec<AtomicU8>` (`j+1`, `0`=empty/unpublished), `occupied: AtomicU64`. GF(2) `HashMatrix` (`r=lsize` rows, `c=2k` cols, SplitMix64 random columns + retry until low `r` invertible; identity embedding when `2k<=lsize`) and `pseudo_inverse()` porting jellyfish `rectangular_binary_matrix.cc:160-210` column Gauss-Jordan. Triangular reprobing `s=(home+T_j)&mask`, `T_j=j(j+1)/2`, limit clamped `<=126`. CAS insert/increment (`increment_no_total`), lookup (`get_count`), merge (`add_count`), stored-`j` reconstruction (`reconstruct`/`reconstruct_key`), sorted + unsorted streaming iteration (`for_each_sorted`/`for_each_unsorted`/`for_each_entry`), O(1)-extra `filtered_entry_count`, `clear`, `memory_usage`. **No `unsafe`, no FFI, no new crate** — only `std::sync::atomic`.
- **Byte-identity proven (tracer, 11 tests):** encode via production `RollingKmerEncoder` → count through `CompactTable` → reconstruct+sort → `format.rs` canonical writer (`RKDatabase::from_kmer_pairs`/`KmerEntry::write_to`) → SHA-256, asserted equal to an **independent `BTreeMap<u64,u32>` oracle** (per-window `encode_kmer_bytes_u128`+`canonical_kmer_u128`, NOT `KmerCounter`, NOT the table under test). Covers canonical/non-canonical k=21, k=1 degenerate identity, high-load reprobing (load ~0.58), same-raw aliasing (700 keys), all-A raw=0, forced overflow, unsorted slot scan, filtered output. Decoded `(string,count)` AND raw `u64` multisets + total/unique conservation all asserted.
- **Unit gates (8 tests):** V3 `reconstruct` (math-only k=31/32, every occupied slot exact incl j>0, crafted same-home group validates `M·Inv=identity`), V4 `overflow` (verbatim message, saturates without incrementing, merge predicate), V5 `empty_marker` (key 0 non-zero word), `aliasing_same_raw`, `capacity_floor_and_clamp`, `hot_key_contention` (8×10000 == 80000 exact; 8000 concurrent distinct unique==8000), `sidecar_publication` (concurrent writers+readers, jw==0 convergence), `env_seed_override`.
- **No regression:** full lib suite 270 passed (262 pre-existing + 8 new); `dense_differential_tests` 6, `dense_memory_tests` 3, `parallel_count_tests` 4 (+1 ignored) all green; release `golden_sha256_tests` 5 green; `cargo check --workspace` exit 0 (parallel session's code intact).

## Task Commits

Each task was committed atomically (plan-scoped files only, via `gsd-tools query commit --files`):

1. **Task 1: compact core + end-to-end tracer** — `8ff3d22` (feat) — `src/hash/compact.rs`, `src/hash/mod.rs`, `tests/compact_table_tests.rs` (+1546)
2. **Task 2: unit gates V3/V4/V5 + aliasing/floor/clamp/contention** — `b5d9319` (test) — `src/hash/compact.rs` (+550)

**Plan metadata:** this SUMMARY (docs commit, plan-scoped).

## Files Created/Modified

- `src/hash/compact.rs` (created) — `CompactTable` A1′ core + `HashMatrix`/`InvMatrix`/`reconstruct_key` + `CountOutcome`/`AddOutcome`/`CompactError` + `#[cfg(test)]` unit gates.
- `src/hash/mod.rs` (modified) — `pub mod compact;` + re-export `{AddOutcome, CompactError, CompactTable, CountOutcome}` alongside `KmerCounter`.
- `tests/compact_table_tests.rs` (created) — end-to-end tracer vs independent `BTreeMap` oracle (11 tests).

## A1′ Layout + GF(2) Inverse Approach (plan `<output>`)

- **Word:** `(raw << 32) | count`, `raw = key >> lsize` (high `2k-lsize <= 32` bits), `count` exact `u32`. Empty ⇔ `word == 0` (occupied ⇒ `count >= 1`, so all-A `raw=0` still non-zero). No deletes ⇒ no tombstones, monotone counts ⇒ no ABA.
- **Sidecar:** `reprobe[s] = j+1` (`AtomicU8`, `0`=empty/unpublished). Pins the reprobe step so lookup verifies by **home-compare** `(s - T[jw-1]) & mask == home` (no inverse multiply in the hot path) and iteration reconstructs from stored `j` directly (no vacuous j-search). This is the correction over A1 (which mis-reconstructed 553/3000 reprobed entries).
- **Hash:** `home = M·key` (XOR of selected columns). Low `r` columns invertible ⇒ `low = M_low⁻¹·(home XOR M_high·raw) = Inv·(home | (raw<<lsize))`, `Inv = [M_low⁻¹ | M_low⁻¹·M_high]`. `key = (raw<<lsize)|low`. `(home,raw)` injective ⇒ exact lookup.
- **Reprobe:** integer addition mod `2^lsize` (NOT GF(2) XOR) ⇒ reconstruct uses integer subtraction `(s - T_j) & mask`; **no `Inv·T_j` shortcut**.
- **Ordering:** insert CAS-from-0 AcqRel → winner stores sidecar Release → bumps occupied Relaxed; readers Acquire; `jw==0` bounded retry-on-same-slot (spin→yield) converges; increment contention retries SAME slot.

## Capacity-Floor Arithmetic (plan `<output>`)

`raw_bits = 2k - lsize <= 32` ⇒ `lsize >= 2k - 32`:
- k=31 ⇒ lsize >= 30 (2^30 slots); k=32 ⇒ lsize >= 32 (2^32 slots); k=21 ⇒ lsize >= 10 (1024 slots).
- Below floor ⇒ `CompactError::BelowCapacityFloor` (typed, never silent); facade keeps DashMap (Plan 02 routing, D-01 layout discretion). Proven math-only via `validate_capacity` (no 8/32 GiB allocation).
- Clamp: `while T[limit] >= capacity { limit -= 1 }` ⇒ 1024→44, 2048→63, 4096→90, 8192+→126; `j+1 <= 127` fits `u8`.

## Memory Math (plan `<output>`)

- **9 B/slot** (8 B `AtomicU64` word + 1 B `AtomicU8` sidecar). At `2^32` slots: **36 GiB counting** (words 32 + sidecar 4), ≈17.06 B/distinct at load 0.528 (2.27B distinct on CRR1936095 k=31).
- Keys-only sorted write: one `8 B/entry` key array ⇒ **≈52.9 GiB** end-to-end peak.
- Prefix-bucketed write (Plan 04, measurement-gated): **≈36.1 GiB**.
- DashMap baseline: **≈84.91 GiB** (40.2 B/distinct); jellyfish measured ≈45.2 GiB.
- `memory_usage()` returns the real layout (`words.len()*8 + reprobe.len()*1`), not a per-entry model. **These are model figures; the measured CRR verdict is user-scheduled (D-04) / Plan 03 — not run here.**

## Seed + Env Override (plan `<output>`)

- `DEFAULT_HASH_SEED = 0x5255_5354_4B4D_4552` (ASCII `"RUSTKMER"`), fixed/reproducible.
- `HASH_SEED_ENV = "RUSTKMER_COMPACT_HASH_SEED"` — hex (`0x…`) or decimal `u64`; unset/unparseable ⇒ default (never panics). Fuzzing only; no CLI flag. Exercised once by `env_seed_override`.

## Exact Public Surface for Plan 02 (plan `<output>`)

- `CompactTable::new(k, capacity, max_count) -> Result<Self, CompactError>`; `::with_seed(k, capacity, max_count, seed)`; `::validate_capacity(k, capacity) -> Result<u32, CompactError>` (pure math floor check).
- `increment_no_total(key: u64) -> ProcessingResult<CountOutcome>` (**facade bumps unique ONLY on `CountOutcome::Inserted`**; `Incremented` otherwise; Overflow/Full are `Err`).
- `get_count(key: u64) -> Option<u32>`; `add_count(key, count: u32) -> ProcessingResult<AddOutcome>` (`Inserted`/`Added`; merge overflow `Err`; `count==0` ⇒ `Err`).
- `reconstruct(slot, raw) -> u64`; `for_each_sorted(filter, emit) / for_each_unsorted(filter, emit) / for_each_entry(filter, sorted, emit) -> ProcessingResult<u64>` (emit `FnMut(u128,u32)->ProcessingResult<()>`); `filtered_entry_count(filter) -> u64`.
- `clear()`; `memory_usage() -> usize`; `capacity() -> usize`; `len() -> u64`; `is_empty()`; `load_factor()`; `kmer_length()`; `max_count()`; `lsize()`; `reprobe_limit()`; `stored_key_bytes() -> 8`; `uses_dense_storage() -> true`; `matrix()/inverse()` (fuzz).
- Types: `CountOutcome{Inserted,Incremented}`, `AddOutcome{Inserted,Added}`, `CompactError{InvalidKmerSize,InvalidCapacity,BelowCapacityFloor,SingularMatrix,ZeroCount}`; `HashMatrix`, `InvMatrix`, `reconstruct_key`.
- **Facade ownership:** `total_kmers`/`unique_kmers` stay in the facade; the table is free of facade atomics. Below-floor ⇒ DashMap fallback (Plan 02). `table.rs` untouched (DashMap kept as test-only oracle until the verdict).

## Decisions Made

See `key-decisions` frontmatter. Highlights: A1′ over A1 (executed counterexample); outcome-enum + facade-owned unique; `add_count(0)` rejection (Rule 2); fixed seed + env override; home-compare hot path; integer-subtraction reconstruct; verbatim overflow/merge messages mirroring `table.rs`.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 2 — Missing Critical Input Validation] `add_count(key, 0)` rejected**
- **Found during:** Task 1 (core).
- **Issue:** The plan says "insert publishes count directly"; a 0-count word with `raw==0` would collide with the empty marker (`word==0`), breaking the `count>=1` invariant.
- **Fix:** `add_count` returns `Err(CompactError::ZeroCount)` for `count==0`. Production merge sources (`get_all_counts`) never yield 0, so this is defensive only.
- **Rationale:** Preserves the empty-sentinel invariant (FOUND-03) without changing any production path.

**2. [Rule 1 — Signature Clarification] `increment_no_total` returns an outcome enum**
- **Found during:** Task 1.
- **Issue:** Step 7 sketches `ProcessingResult<()>`, but step 8 (locked design) requires insert/increment outcomes so the facade bumps unique only on the winner.
- **Fix:** Returns `ProcessingResult<CountOutcome>` (`Inserted`/`Incremented`); Overflow/Full are `Err`. Step 8 supersedes the step-7 sketch (the plan explicitly permits "an outcome enum").

**3. [Rule 3 — Scope Restriction] STATE/ROADMAP not updated; clippy pre-existing debt**
- **Found during:** close-out.
- **Issue:** The dispatch's shared-checkout exclusion forbids touching `.planning/STATE.md`, `ROADMAP.md`, `state.json`, `config.json` (parallel genome-profiling session owns them). Separately, workspace-wide `cargo clippy -D warnings` fails on **3 pre-existing lints in untouched files** (`src/cli/commands/count.rs:750,755` unnecessary_cast; `src/kmer/encoding.rs:465` byte_char_slices) — `git diff` confirms these files are byte-identical to HEAD `353d6eb`.
- **Fix:** Close-out limited to production commits + this SUMMARY (no STATE/ROADMAP mutation). The new module is **clippy-clean (0 diagnostics under `-D warnings`)**; the pre-existing debt is out of 05-01's commit scope and is flagged for Plan 03's phase gate to scope/address.
- **Rationale:** Respect the parallel session's ownership; do not introduce or silently "fix" out-of-scope files.

**4. [TDD note] Task 2 gates are GREEN regression guards**
- Task 2 is `tdd=true`, but the behavior already exists correctly from Task 1, so the gates pass immediately (no fresh RED). The RED evidence is the plan's **executed A1 counterexample** (553/3000 mis-reconstructed, seed 7/k=21/lsize=13/load 0.366), cited as `design_correction_evidence`; the `reconstruct` gate is precisely the assertion that fails against A1's vacuous j-search. No assertion was weakened or deleted.

## Issues Encountered

- Two `move`-closure capture errors in the thread tests (`t`/`d` moved into `scope.spawn(move ||…)`) — fixed by shadowing with `&CompactTable` references (Copy) before the scope. No production impact.
- 5 clippy lints in the **test helpers** (needless_range_loop / map_entry / int_plus_one) — fixed by iterating `TRIANGULAR` directly, `Entry::Vacant`, and `< u8::MAX`. Production core had zero clippy diagnostics throughout.
- No blockers. All locked constraints (D-01..D-05) satisfied.

## Next Phase Readiness

- **Plan 02 (facade wiring):** consume the public surface above; route below-floor regimes to DashMap; bump `unique_kmers` only on `CountOutcome::Inserted`; keep `total_kmers` batching upstream; add the explicit `new_dashmap_oracle` differential on top of this tracer. `table.rs` is untouched and remains the test-only oracle.
- **Plan 03 (phase gates):** full workspace + release golden + wheel; address/scope the 3 pre-existing clippy lints; the BENCH-02 CRR1936095 verdict measurement is **user-scheduled (D-04)** — do not auto-launch.
- **Plan 04:** prefix-bucketed write (36.1 GiB model) builds on the sorted `8 B/entry` key-array path.
- `dense_memory_tests.rs` payload-ratio constants (0.4..=0.7 at `table.rs:1544-1564`) intentionally NOT changed here — that is the facade-swap plan's deliberate, documented update (gate 05-V7), never a silent deletion.
