---
phase: 03-memory-safety
plan: 12
subsystem: database
tags: [rust, rkdb, merge, prefix-cache, cr-01, in-05, streaming, batch-tail, conservation, saturating-add, tdd]

# Dependency graph
requires:
  - phase: 03-memory-safety
    provides: "Plan 03-11's writer-fed integrity counter (`merged_records_recorded`) and failed-bucket preservation path — the fail-closed mid-record EOF Err relies on that path to preserve and name the damaged shard"
  - phase: 03-memory-safety
    provides: "Plan 03-09's `estimate_total_kmers` production estimator, which the conservation test sums over the inputs instead of a literal"
  - phase: 03-memory-safety
    provides: "03-REVIEW.md findings CR-01 (batch-tail loss) and IN-05 (cross-route count divergence), and 03-VERIFICATION.md §gaps' 489-reads / 8-byte-tail arithmetic that this plan closes"
provides:
  - "CR-01 CLOSED: `read_batch_from_file_sync` carries the partial-record tail across ~4 MB batches (`data.clear()` deleted; only whole records drained via `data.drain(..complete)`), so a multi-batch shard merges to exactly its input records on the per-bucket streaming route"
  - "CR-01 CLOSED (fail-closed): a shard ending mid-record at EOF returns a loud Err naming the truncation (`hit_eof && !data.is_empty()`); non-Interrupted read errors propagate as `ProcessingError::io_error` instead of the old `Err(_) => break` swallow; Interrupted retries"
  - "CR-01 CLOSED (gate): `prefix_cache_streaming_conserves_multi_batch_shard` forces the per-bucket STREAMING route (`use_prefix_cache: true` + `merge_mode: \"streaming\"`) on a 6,000,000-byte single-bucket shard (300,000 distinct k=21 k-mers pinned to bucket 85/CCCC) and differentials against BOTH the input multiset and the memory route; observed RED pre-fix (300,199 vs 300,200; 99,706 missing / 99,705 foreign k-mers)"
  - "IN-05 (streaming sites) CLOSED: the three per-bucket streaming count folds (old :788/:809/:821) use `saturating_add`, matching format.rs:1518 and streaming_merge.rs:509; pinned by `streaming_per_bucket_count_saturates_like_the_other_routes`, observed RED pre-fix as a debug overflow panic at :821"
  - "The 03-11 writer-fed integrity counter is UNCHANGED in shape and still fed from the merge writer's emitted-record count; with CR-01 fixed it now agrees with a CORRECT stream. Concatenation and `should_remove_shards` untouched"
affects: [merge-routing, MERGE-01, MERGE-04, T-03-48, T-03-49, T-03-50, plan-03-13]

# Actuals (#2632) — pairs with the plan's `estimate` to calibrate future estimates.
# Same estimateTokens scale (chars/4 over the realized diff), never a harness token count.
actuals:
  tokens: 4649
  tasks: 2
  commits: 4

# Commit ledger — MEASURED with `git rev-list --count`, never narrated (#3968).
commits: 4
plan_head_before: b82a228
# Post-TASK state (all four RED/GREEN task commits). The plan-metadata commit
# carrying this file is its child; a commit cannot contain its own hash.
plan_head_after: 2536ba7

# Tech tracking
tech-stack:
  added: []
  patterns:
    - "Tail-carry invariant: the per-file `Vec<u8>` buffer persists across `read_batch_from_file_sync` calls; only whole records are drained (`data.drain(..complete)`), so the BufReader's advanced position and the retained 0..19-byte tail stay aligned. The batch budget counts NEW bytes only; a carried tail is not charged again"
    - "Fail-closed shard decoding: `hit_eof` is set on `Ok(0)` and, after draining, a non-empty remainder is a loud `Err` naming the mid-record truncation; `Interrupted` retries, every other read error propagates — a damaged shard can no longer exit 0"
    - "Forced-route conservation differential: a conservation gate must SELECT the defective route explicitly (`merge_mode: \"streaming\"` under `use_prefix_cache: true` is the PER-BUCKET selector because `resolve_merge_route` returns PrefixCache before the merge_mode check); auto+64MB selects the hashmap and cannot see CR-01"
    - "Cross-route u32-ceiling parity: every count fold saturates (`saturating_add`) so debug-panic / release-wrap divergence between routes is impossible at extreme counts"

key-files:
  created: []
  modified:
    - "src/database/prefix_cache_merge.rs — `read_batch_from_file_sync` rewritten (tail carry, `hit_eof` mid-record rejection, Interrupted retry + error propagation); three `merge_single_prefix_streaming` count folds converted to `saturating_add`; three new in-file tests (`batch_reader_carries_partial_tail_across_batches`, `batch_reader_rejects_shard_truncated_at_eof`, `streaming_per_bucket_count_saturates_like_the_other_routes`)"
    - "tests/merge_cleanup_tests.rs — new `prefix_cache_streaming_conserves_multi_batch_shard` (300,000 k-mers pinned to bucket 85 via `(encode_test_kmer(i,17) << 8) | 0x55`, canonical=false, 200 disjoint k-mers in buckets 170..176, streaming-vs-memory differential)"

key-decisions:
  - "BEHAVIOUR CHANGE (the point of this gap-closure plan): a shard truncated mid-record at EOF now returns `Err` ('Shard ended mid-record: N trailing bytes are not a whole 20-byte record') instead of a silent short read, and non-Interrupted read errors propagate instead of being swallowed as end-of-batch. On VALID whole-record shards the merged output is byte-identical before and after — the tail carry only changes what happens to bytes the old code threw away (golden sha256 suite stays green)"
  - "The hashmap count site (:659, `*kmer_counts.entry(kmer).or_insert(0) += count`) is deliberately NOT touched — it is plan 03-13's scope (CR-02 neighbourhood); keeping the sites in separate plans avoids a same-wave edit collision"
  - "The conservation fixture's small input uses low bytes 0xAA..0xB0 (buckets 170..176) rather than `generate_kmer_sequence`, guaranteeing raw-key disjointness from the big bucket-85 set; a collision would legitimately SUM counts and break the exact-multiset assertion. Disjointness and bucket pinning are ASSERTED in the test, not assumed"
  - "EOF-test shape clarification (see Deviations): a 47-byte shard fits in one 4 MB batch, so post-fix the fail-closed Err fires on the FIRST call (it already sees EOF). The test accepts either shape — Err on the first call, or Ok(2 whole entries) then Err — and both are fail-closed; pre-fix RED (silent Ok(empty)) is unchanged"

patterns-established:
  - "A conservation gate is only real once it has been OBSERVED RED against the unfixed code: all four new tests were run pre-fix and their failure output recorded (`.gsd/tdd-evidence/03-12/`, self-ignored) before the fix landed"
  - "Route selection is part of the test fixture: the existing auto+64MB conservation test selects the per-bucket hashmap and cannot see a streaming-reader defect; the new test's docstring states why `merge_mode: \"streaming\"` under `use_prefix_cache` is the per-bucket selector"
  - "Quantified RED: the conservation failure is recorded with missing/foreign k-mer counts (99,706 / 99,705), not just a failed assertion, so the gate's sensitivity is auditable"

requirements-completed: [MERGE-01, MERGE-04]

# Coverage metadata (#1602) — one entry per shipped deliverable.
coverage:
  - id: D1
    description: "A multi-batch shard (>4 MB) merges to exactly its input records on the per-bucket streaming route — partial tail carried across batches, no missing or foreign k-mer (CR-01)"
    requirement: "MERGE-01"
    verification:
      - kind: unit
        ref: "src/database/prefix_cache_merge.rs#tests::batch_reader_carries_partial_tail_across_batches"
        status: pass
      - kind: integration
        ref: "tests/merge_cleanup_tests.rs#prefix_cache_streaming_conserves_multi_batch_shard"
        status: pass
      - kind: other
        ref: "RED proof: pre-fix `cargo test --lib batch_reader_` -> FAILED exit 101 (left=249999 right=250000); pre-fix conservation test -> FAILED exit 101 (left=300199 right=300200); probe on identical fixture: missing=99706 foreign=99705 wrong_count=0"
        status: pass
    human_judgment: false
  - id: D2
    description: "A shard ending mid-record at EOF is a loud Err naming the truncation (fail-closed); non-Interrupted read errors propagate, Interrupted retries (CR-01 / T-03-49)"
    requirement: "MERGE-01"
    verification:
      - kind: unit
        ref: "src/database/prefix_cache_merge.rs#tests::batch_reader_rejects_shard_truncated_at_eof"
        status: pass
      - kind: other
        ref: "RED proof: pre-fix second call returned Ok(empty) — expect_err panicked 'a non-empty partial tail at EOF must be a loud Err, not Ok(empty): []', exit 101; grep: 0 non-comment `Err(_) => break`, hit_eof count 3"
        status: pass
    human_judgment: false
  - id: D3
    description: "Per-bucket streaming counts saturate at u32::MAX exactly like the in-memory route (format.rs:1518) and the streaming iterator (streaming_merge.rs:509) (IN-05 streaming sites)"
    requirement: "MERGE-01"
    verification:
      - kind: unit
        ref: "src/database/prefix_cache_merge.rs#tests::streaming_per_bucket_count_saturates_like_the_other_routes"
        status: pass
      - kind: other
        ref: "RED proof: pre-fix debug overflow panic 'attempt to add with overflow' at prefix_cache_merge.rs:821:21, exit 101; grep: 3 `current_count = current_count.saturating_add` folds; hashmap site :659 untouched (03-13 scope)"
        status: pass
    human_judgment: false
  - id: D4
    description: "No regression on valid input: full suite (routing, parity, bounded-memory, golden sha256) and clippy -D warnings stay green; 03-11 integrity counter / concatenation / should_remove_shards untouched"
    requirement: "MERGE-01"
    verification:
      - kind: other
        ref: "cargo test: 37 binaries, 561 passed, 0 failed, 3 ignored (exit 0); cargo clippy --all-targets -- -D warnings exit 0; grep: 0 non-comment data.clear() in the file"
        status: pass
    human_judgment: false
  - id: D5
    description: "PyDatabase.merge inherits the fix by construction — it calls the same core entry (merge_databases_to_path); no pyo3 source change needed"
    requirement: "MERGE-04"
    verification:
      - kind: other
        ref: "pyo3/src/database.rs:1457 `RKDatabase::merge_databases_to_path(&input_paths, &config, ...)` (code-path verified). pyo3 BEHAVIOURAL verification remains blocked by the recorded packaging defects (WINDOWS.md #4/#5/#11: maturin python-source mismatch, pytest --cov-fail-under=80 against a compiled extension) and is out of scope this phase"
        status: pass
    human_judgment: false

# Metrics
duration: 12min
completed: 2026-12-20
status: complete
---

# Phase 03 / Plan 12: CR-01 Batch-Tail Loss + IN-05 Streaming Saturation Summary

**The per-bucket streaming batch reader now carries its partial-record tail across ~4 MB batches and fails closed on a truncated shard, so a multi-batch shard merges to exactly its input records — proven by a conservation test that forces the streaming route, was observed RED (99,706 missing / 99,705 foreign k-mers), and differentials against the memory route; the three streaming count folds now saturate at u32::MAX like every other route.**

## Performance

- **Duration:** 12 min
- **Started:** 2026-12-20T11:23:00Z
- **Completed:** 2026-12-20T11:35:04Z
- **Tasks:** 2
- **Files modified:** 2

## Accomplishments

- **CR-01 closed (tail carry):** `read_batch_from_file_sync` no longer calls `data.clear()`. On entry the buffer may hold a partial tail from the previous call; the batch budget counts NEW bytes only; only whole records are decoded and drained (`data.drain(..complete)`), leaving the 0..19-byte tail for the next call. The BufReader position and the retained tail stay aligned — the exact invariant the old code broke.
- **CR-01 closed (fail-closed):** `hit_eof` is set on `Ok(0)`; after draining, a non-empty remainder returns `Err("Shard ended mid-record: N trailing bytes are not a whole 20-byte record")`. `Err(_) => break` is replaced by an `Interrupted` retry plus `ProcessingError::io_error` propagation for every other read error. The 03-11 bucket-failure path preserves and names the shard for recovery.
- **CR-01 closed (gate):** `prefix_cache_streaming_conserves_multi_batch_shard` forces the per-bucket streaming route on a 6,000,000-byte bucket-85 shard (300,000 distinct k=21 k-mers, canonical=false) plus 200 disjoint k-mers in buckets 170..176, and asserts (i) header total == production-estimator sum == 300,200, (ii) exact (kmer,count) multiset conservation, (iii) equality with the memory route on identical inputs.
- **IN-05 streaming sites closed:** all three `current_count += ...` folds in `merge_single_prefix_streaming` are now `current_count = current_count.saturating_add(...)`, matching format.rs:1518 and streaming_merge.rs:509. The hashmap site (:659) is untouched — plan 03-13's scope.
- **No regression:** full suite 37 binaries / 561 passed / 0 failed / 3 ignored; clippy `--all-targets -- -D warnings` clean; golden sha256 tests green (valid-input output bytes unchanged). The 03-11 writer-fed integrity counter, concatenation, and `should_remove_shards` are untouched; the counter now agrees with a CORRECT stream.

## RED Evidence (pre-fix, real cargo output)

All four tests were run against the UNFIXED code and failed on their planned assertions (reports persisted in `.gsd/tdd-evidence/03-12/`, self-ignored):

1. **`batch_reader_carries_partial_tail_across_batches`** — `cargo test --lib batch_reader_` exit 101:
   `assertion left == right failed: every input record must survive the batch boundaries (CR-01 tail loss) — left: 249999, right: 250000` (250,000 records / 5,000,000 bytes; the 4,005,888-byte first batch's 8-byte tail was discarded).
2. **`batch_reader_rejects_shard_truncated_at_eof`** — same run, exit 101:
   `a non-empty partial tail at EOF must be a loud Err, not Ok(empty): []` — the 47-byte truncated shard (2 whole records + 7-byte tail) ended in a SILENT `Ok(empty)`.
3. **`prefix_cache_streaming_conserves_multi_batch_shard`** — `cargo test --test merge_cleanup_tests prefix_cache_streaming_conserves_multi_batch_shard` exit 101:
   `assertion left == right failed: streaming merge must conserve the total k-mer count (CR-01 batch-tail loss) — left: 300199, right: 300200` while the merge exited Ok. A measurement probe on the identical fixture quantified the corruption: **output_records=300199, input_unique=300200, output_unique=300199, missing=99706, foreign=99705, wrong_count=0** (the probe was deleted before commit; it is evidence, not the gate).
4. **`streaming_per_bucket_count_saturates_like_the_other_routes`** — `cargo test --lib streaming_per_bucket_count_saturates` exit 101:
   `panicked at src/database/prefix_cache_merge.rs:821:21: attempt to add with overflow` — the bare `+=` fold on counts u32::MAX + 1 (debug panic; release would silently wrap).

## GREEN Evidence (post-fix, real cargo output)

- `cargo test --lib batch_reader_` → **2 passed; 0 failed** (247 filtered out).
- `cargo test --test merge_cleanup_tests prefix_cache_streaming_conserves_multi_batch_shard` → **1 passed; 0 failed** (11.10s).
- `cargo test --test merge_cleanup_tests` (full binary) → **30 passed; 0 failed** — existing conservation/cleanup tests unaffected.
- `cargo test --lib prefix_cache` → **9 passed; 0 failed** (includes all three new in-file tests).
- `cargo test` (full suite) → **37 binaries, 561 passed, 0 failed, 3 ignored**, exit 0 — including `merge_route_parity_tests` (5), `merge_routing_tests` (33), `merge_bounded_memory_tests` (26), `golden_sha256_tests` (5), `golden_tests` (34).
- `cargo clippy --all-targets -- -D warnings` → exit 0, no warnings.
- Acceptance greps: non-comment `data.clear()` = **0**; `hit_eof` = **3** (≥2); non-comment `Err(_) => break` = **0**; `current_count = current_count.saturating_add` = **3**; hashmap site :659 unchanged.

## Task Commits

Each RED/GREEN step was committed atomically (only plan-scoped files staged; author Tao Zhang <forrest_zhang@163.com>):

1. **Task 1 RED: CR-01 conservation + fail-closed EOF tests** — `34e4150` (test)
2. **Task 1 GREEN: tail-carrying reader, fail-closed EOF, error propagation** — `368d933` (fix)
3. **Task 2 RED: IN-05 streaming count-saturation test** — `7f35e9e` (test)
4. **Task 2 GREEN: saturating per-bucket streaming folds** — `2536ba7` (fix)

The plan-metadata commit carrying this SUMMARY is the child of `2536ba7` (a commit cannot contain its own hash). `git rev-list --count b82a228..2536ba7` = 4 (measured).

## Files Created/Modified

- `src/database/prefix_cache_merge.rs` — `read_batch_from_file_sync` rewritten (tail carry + `hit_eof` rejection + Interrupted retry/error propagation); three streaming count folds → `saturating_add`; three new in-file tests.
- `tests/merge_cleanup_tests.rs` — new `prefix_cache_streaming_conserves_multi_batch_shard` (forced streaming route, input-multiset + memory-route differential).

## Decisions Made

- Fail-closed is a deliberate behaviour change on DAMAGED shards only: mid-record EOF and read errors now surface as `Err`; valid whole-record shards merge byte-identically (golden suite confirms).
- The conservation fixture's second input uses buckets 170..176 (low bytes 0xAA..0xB0) to guarantee raw-key disjointness from the bucket-85 set — a collision would sum counts and break exact-multiset conservation. Disjointness and bucket pinning are asserted in the test.
- The hashmap count site (:659) stays non-saturating for plan 03-13 (CR-02 neighbourhood) to avoid a same-wave edit collision.
- `PyDatabase.merge` inherits the fix by construction: pyo3/src/database.rs:1457 calls `RKDatabase::merge_databases_to_path` (verified). pyo3 behavioural verification remains blocked by the recorded packaging defects (WINDOWS.md #4/#5/#11 — maturin python-source mismatch; pytest `--cov-fail-under=80` against a compiled extension) and is out of scope this phase, per the plan.

## Deviations from Plan

**Total deviations:** 1 (test-shape clarification; no behaviour change)

1. **EOF-test call shape (Task 1b):** the plan describes "first call returns the 2 whole entries; the SECOND call hits EOF". A 47-byte shard fits inside one 4 MB batch, so the post-fix reader sees EOF on the FIRST call and the fail-closed Err fires there. The test accepts either shape (Err on the first call, or Ok(2 entries) then Err on the next) — both are fail-closed, and the pre-fix RED (silent `Ok(empty)`) is exactly as the plan predicted. The implemented behaviour matches the plan's fail-closed specification verbatim.

**Impact on plan:** none — every acceptance criterion met as written. (Normal TDD iteration also fixed a fixture type error — u64 vs u128 in the small-input generator — and qualified `crate::error::ProcessingError` to match the file's convention before the recorded RED/GREEN runs; neither changes plan behaviour.)

## Issues Encountered

- None blocking. The worktree carries ~40 unrelated uncommitted/untracked entries (in-progress profile/report/smudgeplot work); they were neither staged nor modified, and the full suite compiles and passes with them present. All four commits contain only the two plan-scoped files (verified via `git show --stat`).
- The TDD evidence classifier has no cargo-text adapter (known Rust gap); this plan is `type: execute` with task-level `tdd="true"`, so RED/GREEN was enforced by the commit cycle and the recorded assertion-level failures above. Evidence records persist in `.gsd/tdd-evidence/03-12/` (self-ignored, never committed).

## Next Phase Readiness

- **Plan 03-13 (CR-02, hashmap site :659)** can proceed: the streaming sites are closed and the hashmap fold is untouched, so no same-file collision remains from this plan.
- Full suite + clippy green on `dev` @ `2536ba7`; the streaming default route (D-01) now conserves valid input, satisfying MERGE-01's bounded-memory promise without silent corruption.
- pyo3 behavioural verification of MERGE-04 stays blocked on WINDOWS.md #4/#5/#11 (packaging), unchanged by this plan.

---
*Phase: 03-memory-safety*
*Completed: 2026-12-20*
