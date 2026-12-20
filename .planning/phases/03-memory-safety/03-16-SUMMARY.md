---
phase: 03-memory-safety
plan: 16
subsystem: database
tags: [rust, rkdb, merge, streaming, iterator, termination, wr-03, in-03, wr-06, rss, serialization, sweep, forward-looking, tdd, gap-closure]

# Dependency graph
requires:
  - phase: 03-memory-safety
    provides: "Plan 03-01's fail-closed refill error branch in `StreamingMergeIterator` (pending_error + immediate return) — WR-03 hardens that path's termination contract; the T-03-26 reference and 03-01 silent-truncation history are preserved"
  - phase: 03-memory-safety
    provides: "Plan 03-10's bounded-memory binary (`merge_bounded_memory_tests.rs`, chunk-derived RSS bound) — IN-03 makes its process-global VmRSS gate self-serializing without touching any assertion or the pinned bound"
  - phase: 03-memory-safety
    provides: "Plans 03-06/03-07's D-06 sweep (`temp_lifecycle.rs`: TTL gate, symlink refusal via entry.file_type(), underflow clamp, failure-swallowing) — WR-06 corrects its docs and tests the retained merge-prefix branch; substance unchanged"
  - phase: 03-memory-safety
    provides: "03-REVIEW.md findings WR-03 (latent post-error continuation), IN-03 (unenforced --test-threads=1), WR-06 (false sweep-coverage doc claim) that this plan closes"
provides:
  - "WR-03 CLOSED: `StreamingMergeIterator` termination after a read error is STICKY — private `terminated` flag (false in new()/empty()), error branch stores the first failure in `pending_error` and LEAVES it set, clears heap/current state, returns a reconstructed immediate Err (ProcessingError is not Clone); the top-of-next() guard reports the stored first failure once then None forever. No Ok record can ever follow an Err, for any consumer"
  - "WR-03 CLOSED (gate): in-file `iterator_emits_no_records_after_a_read_error` — directory-as-chunk (Linux EISDIR, not UnexpectedEof) run pops first via MergeItem's reversed-Ord min-heap; observed RED pre-fix (healthy run emitted Ok((0x2000,10)) and Ok((0x3000,7)) AFTER the first Err); healthy control `healthy_iterator_emits_all_records_then_none` green pre- and post-fix"
  - "IN-03 CLOSED: `static SERIAL: Mutex<()>` taken as the first statement of all six bounded-memory tests (poison-recovering into_inner), held for the whole body incl. the RSS sampler spawn/join — the process-global VmRSS gate passes under bare `cargo test` at default 20-thread parallelism (26/26); --test-threads=1 remains recommended, not required"
  - "WR-06 CLOSED (documentation corrected, branch retained + tested): temp_lifecycle docs no longer claim the streaming path leaves rustkmer_merge_*.chunk (the only production writer uses operation=\"sort\"); MERGE_CHUNK_PREFIX and its sweep branch are labelled forward-looking and exercised by the new in-file `sweep_reclaims_stale_merge_prefix_chunk_and_refuses_symlinks` (selection + sort-branch co-reclaim + symlink refusal)"
  - "D-06 substance UNCHANGED: TTL gate, symlink refusal, underflow clamp, failure-swallowing, RAII coverage all intact; valid-input merges byte-identical (terminated is never set on the happy path)"
affects: [merge-routing, MERGE-01, MERGE-03, T-03-61, T-03-62, T-03-63, future-merge-operation-chunk-writer]

# Actuals (#2632) — pairs with the plan's `estimate` to calibrate future estimates.
# Same estimateTokens scale (chars/4 over the realized diff), never a harness token count.
actuals:
  tokens: 6706
  tasks: 2
  commits: 4

# Commit ledger — MEASURED with `git rev-list --count`, never narrated (#3968).
commits: 4
plan_head_before: 235f273
# Post-TASK state (RED/GREEN/refactor/task-2 commits). The plan-metadata commit
# carrying this file is its child; a commit cannot contain its own hash.
plan_head_after: 31db3e2

# Tech tracking
tech-stack:
  added: []
  patterns:
    - "Sticky iterator termination: a private `terminated` flag set by the error branch together with a heap/current-state clear; the top-of-next() guard keys on the flag (not on pending_error.take()), reports the stored FIRST failure once, then None forever. The immediate return reconstructs the error (ProcessingError derives only Debug) while the stored copy stays set — no Ok can follow an Err for ANY consumer"
    - "Binary-wide test serialization via `static SERIAL: Mutex<()>` (const Mutex::new) taken as the first statement of every #[test], poison-recovering via unwrap_or_else(|e| e.into_inner()) — makes a process-global measurement (VmRSS) valid under default parallelism without new deps or file moves"
    - "Forward-looking selector labelling: a sweep branch with no current writer is RETAINED as defense for a future writer, explicitly labelled forward-looking in module/constant/sweep docs, and exercised by a selection + symlink-refusal unit test so it is not phantom"
    - "Directory-as-damaged-chunk fixture: on Linux File::open(dir) succeeds but read fails EISDIR (IsADirectory), NOT UnexpectedEof — hits the error branch, not the normal-end arm; no chmod/non-root dependency (mirrors the prefix_cache_merge directory-shard technique)"

key-files:
  created: []
  modified:
    - "src/database/streaming_merge.rs — `terminated: bool` field (init false in new()/empty()); error branch builds msg once, stores a copy in pending_error (left SET), sets terminated, clears heap/current_kmer/current_count, returns reconstructed Some(Err(io_error(msg))); sticky top-of-next() guard; updated pending_error/guard docs (T-03-26 + 03-01 history kept); NEW in-file tests iterator_emits_no_records_after_a_read_error + healthy_iterator_emits_all_records_then_none"
    - "src/database/temp_lifecycle.rs — module/constant/sweep docs + inline loose-chunk comment corrected (merge-prefix selector labelled forward-looking; false claim removed); NEW in-file #[cfg(test)] mod tests with sweep_reclaims_stale_merge_prefix_chunk_and_refuses_symlinks"
    - "tests/merge_bounded_memory_tests.rs — static SERIAL + guard as first statement of all six tests; running doc (:49-54) and RSS-test doc updated (self-serializing; --test-threads=1 recommended not required); no assertion or pinned bound changed"

key-decisions:
  - "WR-03 fixed despite the review's LATENT classification (production callers abort via `?`): the documented 'the iterator is then finished' contract was false on the error path, and any non-`?` consumer would silently truncate the failed run while healthy runs kept emitting. The fix makes the contract true for any consumer; valid-input merges are byte-identical (terminated is never set)"
  - "Reconstruct, don't clone: ProcessingError derives only Debug, so the error branch builds the message once, stores Some(io_error(msg.clone())) in pending_error and returns Some(Err(io_error(msg))) — the stored copy survives for the guard's one-time report"
  - "WR-06 RETAIN-and-document, not remove: deleting MERGE_CHUNK_PREFIX + its branch would narrow future sweep coverage (a future operation=\"merge\" writer would need a second change here); the false doc claim is the real defect and is corrected, and the retained branch is now tested (selection + symlink refusal) so it is not phantom. The review's drop-the-branch alternative was considered and rejected for that reason"
  - "IN-03 shared binary-wide guard chosen over moving the RSS test to a separate binary: ~7 lines, no new deps, no file moves, and it removes sibling-allocation contamination completely (every test serialized, not just the measurement)"
  - "Healthy control seeded exactly like merge_sorted_chunks (first record READ from each reader to seed the heap) so refill never re-reads a head; the damaged-run fixture keeps the plan-prescribed seeding (head 0x2000 count 5 duplicated by the chunk's first record), so the pre-fix post-error Ok count is 10 — immaterial to the no-Ok-after-Err assertion"

patterns-established:
  - "A termination contract is only real once OBSERVED RED: the post-error test was run against the unfixed iterator and its failure recorded (.gsd/tdd-evidence/03-16/, self-ignored) — healthy-run Ok((0x2000,10)), Ok((0x3000,7)) emitted after the first Err — before the fix landed"
  - "Characterization tests for retained forward-looking branches are GREEN-on-arrival by design: the WR-06 test was added BEFORE the doc corrections and passed against the untouched sweep (the defect closed is the doc claim, whose RED is the claim's presence at :26/:112 pre-fix)"
  - "Probabilistic gates get structural RED evidence: the IN-03 flake did not reproduce in a single pre-fix bare run (26/26); the recorded RED is the structural absence of any guard (grep SERIAL = 0) plus the unenforced --test-threads=1 mandate, with the probe result reported honestly"

requirements-completed: [MERGE-01, MERGE-03]

# Coverage metadata (#1602) — one entry per shipped deliverable.
coverage:
  - id: D1
    description: "Streaming merge iterator termination after a read error is sticky: no Ok record is ever emitted after the first Err; the stored first failure is reported once then None; valid-input merges unchanged (WR-03 / T-03-61)"
    requirement: "MERGE-01"
    verification:
      - kind: unit
        ref: "src/database/streaming_merge.rs#tests::iterator_emits_no_records_after_a_read_error"
        status: pass
      - kind: unit
        ref: "src/database/streaming_merge.rs#tests::healthy_iterator_emits_all_records_then_none"
        status: pass
      - kind: other
        ref: "RED proof: pre-fix `cargo test --lib streaming_merge` -> FAILED exit 101, panic 'no Ok record may be emitted after the first Err ... result 1 was Ok(Some((8192, 10)))' at streaming_merge.rs:784 (healthy run continued after the failed run was silently truncated); post-fix 8/8; grep terminated = 5"
        status: pass
      - kind: integration
        ref: "cargo test --test merge_bounded_memory_tests -- --test-threads=1 (26/26) and cargo test --test merge_route_parity_tests (5/5) — valid-input merges unchanged"
        status: pass
    human_judgment: false
  - id: D2
    description: "Bounded-memory RSS gate self-serializes via a shared SERIAL mutex in all six tests, so the process-global VmRSS measurement is valid under bare cargo test at default parallelism (IN-03 / T-03-62)"
    requirement: "MERGE-01"
    verification:
      - kind: integration
        ref: "cargo test --test merge_bounded_memory_tests (bare, default 20-thread parallelism) -> 26 passed; 0 failed"
        status: pass
      - kind: other
        ref: "grep SERIAL.lock() = 6, static SERIAL = 1; no assertion or pinned chunk-derived bound changed; pre-fix structural RED: grep SERIAL = 0 + unenforced --test-threads=1 mandate (bare pre-fix probe passed 26/26 — flake is probabilistic, reported honestly)"
        status: pass
    human_judgment: false
  - id: D3
    description: "Sweep docs tell the truth (streaming path leaves rustkmer_sort_*.chunk only; merge-prefix selector forward-looking) and the retained MERGE_CHUNK_PREFIX branch is tested for selection + symlink refusal; D-06 substance unchanged (WR-06 / T-03-63)"
    requirement: "MERGE-03"
    verification:
      - kind: unit
        ref: "src/database/temp_lifecycle.rs#tests::sweep_reclaims_stale_merge_prefix_chunk_and_refuses_symlinks"
        status: pass
      - kind: other
        ref: "grep forward-looking = 4 (>= 2); false claim gone from module/constant/sweep docs + inline comment; writer verified sort-only (streaming_merge.rs:266); constant + branch RETAINED; TTL gate/symlink refusal/clamp/failure-swallowing untouched"
        status: pass
      - kind: other
        ref: "full gate: cargo test (bare) -> 37 binaries, 564 passed, 0 failed, 3 ignored; cargo clippy --all-targets -- -D warnings -> exit 0"
        status: pass
    human_judgment: false

# Metrics
duration: 12min
completed: 2026-12-20
status: complete
---

# Phase 03 Plan 16: Gap Closure (WR-03 / IN-03 / WR-06) Summary

**Sticky post-error termination for the streaming merge iterator (no Ok after Err, proven RED pre-fix), a self-serializing RSS gate valid under bare cargo test, and truthful forward-looking sweep docs with the retained merge-prefix branch now tested**

## Performance

- **Duration:** 12 min
- **Started:** 2026-12-20T11:37:41Z
- **Completed:** 2026-12-20T11:49:14Z
- **Tasks:** 2 (tracer + auto, both tdd="true")
- **Files modified:** 3 (plan-scoped only)

## Accomplishments

- **WR-03 CLOSED** — `StreamingMergeIterator` termination after a read error is sticky: the error branch stores the first failure in `pending_error` and leaves it set, sets `terminated`, clears the heap/current state, and returns a reconstructed immediate `Err`; the top-of-`next()` guard reports the stored first failure once, then `None` forever. No `Ok` record can ever follow an `Err`, for any consumer. Observed RED pre-fix: the healthy run emitted `Ok((0x2000, 10))` and `Ok((0x3000, 7))` AFTER the first `Err` (silent truncation of the failed run).
- **IN-03 CLOSED** — `static SERIAL: Mutex<()>` taken as the first statement of all six bounded-memory tests (poison-recovering), held for the whole body including the RSS sampler spawn/join. The process-global VmRSS gate now passes under bare `cargo test` at default 20-thread parallelism: **26/26**. `--test-threads=1` remains recommended for clarity, not required for validity. No assertion or pinned bound changed.
- **WR-06 CLOSED** — docs no longer claim the streaming path leaves `rustkmer_merge_*.chunk` (the only production `TempFileManager` writer uses `operation="sort"`, verified at streaming_merge.rs:266). `MERGE_CHUNK_PREFIX` and its sweep branch are RETAINED, labelled forward-looking (4 occurrences), and exercised by the new in-file test: stale merge-prefix chunk reclaimed, sort-prefix chunk co-reclaimed, merge-prefix symlink refused with its victim intact.
- **D-06 substance unchanged** — TTL gate, symlink refusal via `entry.file_type()`, underflow clamp, failure-swallowing, RAII coverage all intact. Valid-input merges byte-identical (`terminated` is never set on the happy path).
- **Full gate green** — `cargo test` (bare): 37 binaries, **564 passed, 0 failed, 3 ignored** (03-12 baseline 561 + 3 new tests); `cargo clippy --all-targets -- -D warnings`: exit 0.

## Task Commits

Each task was committed atomically (author Tao Zhang <forrest_zhang@163.com>, plan-scoped files only, via gsd-tools query commit):

1. **Task 1 RED: failing WR-03 post-error termination test** — `ede617c` (test)
2. **Task 1 GREEN: sticky iterator termination (WR-03)** — `b003172` (fix)
3. **Task 1 REFACTOR: clippy unnecessary_if_let in the WR-03 test** — `3e4e81e` (refactor)
4. **Task 2: self-serialize RSS gate (IN-03) + correct sweep docs + test merge-prefix branch (WR-06)** — `31db3e2` (fix)

**Plan metadata:** the commit carrying this file (child of `31db3e2`).

_TDD note: Task 1 followed the canonical RED → GREEN → REFACTOR cycle. Task 2's changes are test infrastructure + documentation: the sweep test is a GREEN-on-arrival characterization of the existing retained branch (added before the doc corrections), and IN-03's RED is structural (no guard existed) plus an honest probabilistic probe — see Issues Encountered._

## RED / GREEN Evidence

Persisted under `.gsd/tdd-evidence/03-16/` (self-ignored, never committed):

- **Task 1 RED** (`red-task1-streaming-merge.txt`, `red-task1-record.json`): `cargo test --lib streaming_merge` against the UNFIXED iterator → exit 101, `7 passed; 1 failed`. Target panic at streaming_merge.rs:784: *"no Ok record may be emitted after the first Err (WR-03 sticky termination); result 1 was Ok(Some((8192, 10))) — the healthy run continued after the failed run was silently truncated"*. 8192 = 0x2000 (count 5+5 from the plan-prescribed duplicate-head seeding); `Ok((0x3000, 7))` followed. The healthy control passed pre-fix (baseline green). Semantic assessment: VALID_RED — the named target failed on the planned assertion for the intended reason, not a fixture/syntax error.
- **Task 1 GREEN** (`green-task1-streaming-merge.txt`, `green-task1-record.json`): same command post-fix → exit 0, **8 passed; 0 failed** including both new tests. Verify gates: `merge_bounded_memory_tests -- --test-threads=1` 26/26; `merge_route_parity_tests` 5/5.
- **Task 2 IN-03** (`red-task2-in03-bare-probe.txt`, `task2-verify-bare-bounded-memory.txt`, `task2-record.json`): pre-fix structural RED — `grep -c SERIAL` = 0, running doc mandated an unenforced `--test-threads=1`; pre-fix bare probe passed 26/26 (flake is probabilistic, did not reproduce in one run — reported honestly). Post-fix bare run at default 20-thread parallelism: **26/26**, grep `SERIAL.lock()` = 6, `static SERIAL` = 1.
- **Task 2 WR-06** (`task2-sweep-test-pre-doc-fix.txt`, `task2-verify-temp-lifecycle.txt`): pre-fix RED is the false claim's presence (module doc :26, sweep doc :112, inline comment :158). New test added BEFORE doc corrections → GREEN-on-arrival (1/1) against the untouched sweep: the retained branch already works; the defect closed is the doc claim. Post-correction: 1/1, `forward-looking` = 4, false claim gone.
- **Full gates** (`task2-verify-full-suite.txt`, `task2-verify-clippy.txt`): bare `cargo test` at final state → 37 binaries ok, 564 passed / 0 failed / 3 ignored; clippy `-D warnings` → exit 0 (after the refactor commit).

## Files Created/Modified

- `src/database/streaming_merge.rs` — `terminated: bool` field (false in `new()`/`empty()`); error branch reconstructs the immediate Err, leaves `pending_error` set, sets `terminated`, clears heap/current state; sticky top-of-`next()` guard; updated `pending_error`/guard docs (T-03-26 + 03-01 history kept); new in-file tests `iterator_emits_no_records_after_a_read_error` + `healthy_iterator_emits_all_records_then_none`
- `src/database/temp_lifecycle.rs` — module/`MERGE_CHUNK_PREFIX`/sweep docs + inline loose-chunk comment corrected (forward-looking labelling, false claim removed); new in-file `#[cfg(test)] mod tests` with `sweep_reclaims_stale_merge_prefix_chunk_and_refuses_symlinks`
- `tests/merge_bounded_memory_tests.rs` — `static SERIAL` + guard as first statement of all six tests; running doc and RSS-test doc updated; assertions and pinned bound untouched

## Decisions Made

- **WR-03 fixed despite latent classification**: production callers abort via `?`, but the documented "the iterator is then finished" contract was false on the error path and any non-`?` consumer would silently truncate. The fix makes the contract true for any consumer at zero happy-path cost.
- **Reconstruct, don't clone**: `ProcessingError` derives only Debug — build the message once, store `Some(io_error(msg.clone()))`, return `Some(Err(io_error(msg)))`.
- **WR-06 retain-and-document**: removing `MERGE_CHUNK_PREFIX` + branch would narrow future sweep coverage; the false doc claim is the real defect. Retained branch is now tested (selection + symlink refusal), so it is not phantom. The review's drop-the-branch alternative was rejected for that reason.
- **IN-03 binary-wide guard** over moving the RSS test to a separate binary: ~7 lines, no new deps, no file moves, complete contamination removal.
- **Control fixture fidelity**: healthy control seeds the heap by READING each run's first record (exactly like `merge_sorted_chunks`), so refill never re-reads a head; the damaged-run fixture keeps the plan-prescribed seeding.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] Clippy gate failed on the new WR-03 test code**
- **Found during:** Task 2 full-suite gate (`cargo clippy --all-targets -- -D warnings`)
- **Issue:** `clippy::unnecessary_if_let` — the test's Ok-only `for`/`if let` loop (streaming_merge.rs:831) is rejected under `-D warnings`
- **Fix:** iterate `results.iter().flatten()` instead; behaviour identical
- **Files modified:** src/database/streaming_merge.rs
- **Verification:** clippy exit 0; streaming_merge still 8/8; full suite re-run at final state 37 binaries green
- **Committed in:** `3e4e81e` (dedicated refactor commit)

**2. [Rule 2 - Missing Critical] WR-06 inline comment repeated the false claim**
- **Found during:** Task 2 doc correction
- **Issue:** the plan lists module/constant/sweep docs, but the inline loose-chunk comment (:157-161) also claimed a streaming merge leaves `rustkmer_merge_*.chunk` loose — leaving it would fail the acceptance criterion "the false claim is gone"
- **Fix:** corrected the inline comment alongside the three doc sites (same file, same claim)
- **Files modified:** src/database/temp_lifecycle.rs
- **Verification:** grep confirms no remaining claim that the streaming path leaves merge-prefix chunks; `forward-looking` = 4
- **Committed in:** `31db3e2` (Task 2 commit)

---

**Total deviations:** 2 auto-fixed (1 blocking gate fix, 1 doc-completeness fix)
**Impact on plan:** Both necessary to satisfy the plan's own acceptance criteria. No scope creep; no production behaviour beyond the planned WR-03 fix.

## Issues Encountered

- **Healthy-control fixture bug (caught during RED authoring):** the first draft seeded the heap manually while readers sat at position 0, so refill re-read each run's head and double-counted (control failed pre-fix with counts 2/4 instead of 1/2). Fixed to seed from the readers exactly like `merge_sorted_chunks` BEFORE recording the official RED; the recorded RED run shows the control green pre-fix. The damaged-run fixture keeps the plan-prescribed seeding (post-error Ok count 10 is immaterial to the no-Ok-after-Err assertion).
- **IN-03 flake is probabilistic:** a single pre-fix bare run passed 26/26 — the contamination requires sibling allocation inside the ~1 s measurement window. RED evidence is therefore structural (no guard existed; unenforced `--test-threads=1` mandate) plus the honestly-reported probe, not a fabricated deterministic failure. Post-fix the gate is valid by construction at any parallelism.
- **TDD evidence classifier has no cargo-text adapter** (`check tdd-red-evidence` → `format: unknown` / `invalid_record`) — the known Rust gap documented in the 03-12 SUMMARY. This plan is `type: execute` with task-level `tdd="true"`; RED/GREEN is enforced by the commit cycle and the recorded assertion-level evidence (same convention as 03-12).
- **Unrelated uncommitted work present:** the checkout carries many out-of-scope modified/untracked files (profile/smudgeplot/report work). They were neither staged nor modified; all four commits touch only the three plan-scoped files. The full suite compiles and passes with that work present.

## User Setup Required

None - no external service configuration required.

## Next Phase Readiness

- **Triage result: WR-03, IN-03, WR-06 all CLOSED.** No finding deferred by this plan.
- The streaming iterator's termination contract is now true for any consumer; the bounded-memory gate no longer threatens the phase's bare-`cargo test` verification; the sweep docs tell the truth and the forward-looking branch is non-phantom.
- Wave-1 isolation respected: this plan ran parallel to 03-12 with disjoint files (streaming_merge.rs / temp_lifecycle.rs / merge_bounded_memory_tests.rs vs prefix_cache_merge.rs / merge_cleanup_tests.rs). 03-12 was already complete; `prefix_cache_merge.rs` and `merge_cleanup_tests.rs` were read-only references here, never touched.
- STATE.md / ROADMAP.md intentionally NOT updated by this executor (orchestrator instruction); the orchestrator owns state updates for this gaps-only run.
- No blockers. Remaining phase gaps belong to other plans, not this one.

---
*Phase: 03-memory-safety*
*Completed: 2026-12-20*
