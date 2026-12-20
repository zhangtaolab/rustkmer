---
phase: 03-memory-safety
plan: 15
subsystem: database
tags: [rust, merge, validation, atomic-write, tempfile, fail-closed, gap-closure]

# Dependency graph
requires:
  - phase: 03-memory-safety (plans 03-12, 03-13, 03-14, 03-16)
    provides: RAII temp lifecycle + canonical collapse + preserve-on-failure + serialization guard this plan builds on (HEAD c9d584c8)
provides:
  - validate_headers_strict — ONE header-based strict compatibility validator shared by the memory and streaming routes (WR-01 closed)
  - streaming route rejects incompatible k-size/canonical inputs with byte-identical memory-route messages before any merge work (42B × N header-only admission, T-03-31 preserved)
  - write_streaming_output_atomic — temp-in-destination-dir + sync_all + rename writer; mid-merge failure leaves the destination untouched (WR-02 closed)
  - cross-route parity / destination-preservation / prefix-cache policy-boundary test binary (tests/merge_streaming_route_tests.rs)
  - dead _total_input_kmers accumulator removed (IN-01 closed); double merge_prologue documented as intentional (IN-04 closed-as-documented)
affects: [03-verify-work, merge-recovery, phase-04-bench, pyo3-merge]

# Actuals (#2632) — chars/4 over the realized diff (37356 chars), same scale as estimateTokens
actuals:
  tokens: 9339
  tasks: 3
  commits: 6

plan_head_before: c9d584c8b4f0588a8ead9db4718159dadb0fd0de
plan_head_after: 9fb9d744dd145a89660c324e2a69a2e1a18d2e2d

# Tech tracking
tech-stack:
  added: []
  patterns:
    - "single-source validator: one header-based strict validator both routes call, so cross-route message equality is structural, not asserted-by-coincidence"
    - "atomic destination write: temp file in the destination's own directory, sync_all before rename, RAII temp cleanup on any Err — failure is fail-closed"
    - "old-behaviour control for RED: a temporary helper body replicating the pre-fix sequence verbatim, driven by scripted-iterator unit tests, swapped for the real implementation at GREEN"

key-files:
  created:
    - tests/merge_streaming_route_tests.rs
    - .planning/phases/03-memory-safety/03-15-SUMMARY.md
  modified:
    - src/database/format.rs

key-decisions:
  - "validate_headers_strict operates on DatabaseHeader (42B fields) — db.kmer_size() is header.kmer_size as usize and db.is_canonical() is header.canonical, so header-derived message formatting is byte-identical to the old database-derived formatting; validate_compatibility_verbose keeps its public signature and delegates"
  - "Streaming admission reads EVERY input header (42B × N) and validates BEFORE ExternalMerger::new/sort_database — boundedness (T-03-31/G2a) preserved on the over-budget path; the prefix-cache route's deliberate mixed-canonical allowance (validate_header_compatibility) is untouched and pinned by a policy-boundary test"
  - "Atomic writer uses tempfile::Builder prefix .rustkmer-merge-out- in output_path.parent() (empty parent falls back to '.'); persist() renames only after the final header is written and sync_all-ed; same-dir temp ⇒ atomic rename, no EXDEV fallback needed"
  - "Output permissions become 0600 (NamedTempFile default, preserved by persist) instead of umask-dependent 0644 — intentional least-privilege outcome per the plan's reversibility note"
  - "IN-04 resolved as documented-intentional (the review's explicit alternative): the shim's prologue is required for InMemory/Hybrid branches that bypass to-path; the sweep is idempotent + TTL-gated; removing either call orphans a route or breaks the 03-02 one-call-site invariant — no code change"

patterns-established:
  - "Cross-route parity test: merge the SAME incompatible inputs through both routes and assert_eq! the Err messages (verbose appendix included) — pins structural message equality"
  - "Scripted-iterator injection: drive the production write helper with [Ok, Ok, Err] and assert destination preservation/absence + no leftover temp — no signals or rlimits needed for unit-level RED"

requirements-completed: [MERGE-01, MERGE-03, MERGE-04]

# Coverage metadata (#1602)
coverage:
  - id: D1
    description: "WR-01: streaming route rejects incompatible k-size and mixed-canonical inputs with byte-identical memory-route messages (base + verbose appendix), before any merge work"
    requirement: "MERGE-01"
    verification:
      - kind: integration
        ref: "tests/merge_streaming_route_tests.rs#streaming_route_rejects_k_size_mismatch_with_memory_route_message"
        status: pass
      - kind: integration
        ref: "tests/merge_streaming_route_tests.rs#streaming_route_rejects_mixed_canonical_with_memory_route_message"
        status: pass
      - kind: integration
        ref: "tests/merge_routing_tests.rs (33 passed — memory-route message texts unchanged)"
        status: pass
    human_judgment: false
  - id: D2
    description: "WR-01 scope: compatible inputs still merge (no over-rejection); prefix-cache route's deliberate mixed-canonical allowance unchanged (orientations collapse, header canonical=true)"
    requirement: "MERGE-01"
    verification:
      - kind: integration
        ref: "tests/merge_streaming_route_tests.rs#streaming_route_still_merges_compatible_inputs"
        status: pass
      - kind: integration
        ref: "tests/merge_streaming_route_tests.rs#prefix_cache_route_still_allows_mixed_canonical"
        status: pass
    human_judgment: false
  - id: D3
    description: "WR-02: atomic temp+rename writer — mid-merge failure preserves a pre-existing destination, keeps an absent destination absent, leaves no temp; successful output byte-identical to from_kmer_pairs"
    requirement: "MERGE-03"
    verification:
      - kind: unit
        ref: "src/database/format.rs#atomic_writer_preserves_destination_on_mid_merge_error"
        status: pass
      - kind: unit
        ref: "src/database/format.rs#atomic_writer_creates_no_destination_on_error_when_absent"
        status: pass
      - kind: unit
        ref: "src/database/format.rs#atomic_writer_success_is_readable_and_exact"
        status: pass
      - kind: integration
        ref: "tests/merge_streaming_route_tests.rs#incompatible_streaming_merge_preserves_destination_and_leaves_no_temp"
        status: pass
      - kind: integration
        ref: "tests/merge_streaming_route_tests.rs#streaming_to_path_failure_preserves_pre_existing_output"
        status: pass
      - kind: integration
        ref: "tests/merge_bounded_memory_tests.rs#to_path_and_in_ram_entry_points_agree_byte_for_byte (26 passed, --test-threads=1)"
        status: pass
    human_judgment: false
  - id: D4
    description: "IN-01: dead non-saturating _total_input_kmers accumulator removed from merge_databases_inmemory (live saturating fold unchanged)"
    requirement: "MERGE-01"
    verification:
      - kind: other
        ref: "grep -c '_total_input_kmers' src/database/format.rs == 0"
        status: pass
      - kind: other
        ref: "cargo test — 598 passed / 0 failed / 3 ignored across 38 targets"
        status: pass
    human_judgment: false
  - id: D5
    description: "IN-04: double merge_prologue annotated as INTENTIONAL redundancy at the shim call site (InMemory/Hybrid need it; to-path re-guards; idempotent TTL-gated sweep; 03-02 one-call-site invariant) — comment-only, no code change"
    verification:
      - kind: other
        ref: "grep -c 'IN-04 (plan 03-15)' src/database/format.rs == 1 (shim prologue comment)"
        status: pass
    human_judgment: false
  - id: D6
    description: "MERGE-04: PyDatabase.merge inherits both fixes by construction — it calls merge_databases_to_path (pyo3/src/database.rs:1457), which now validates strictly and writes atomically; no pyo3 source change"
    requirement: "MERGE-04"
    verification:
      - kind: other
        ref: "code inspection: pyo3/src/database.rs:1457 RKDatabase::merge_databases_to_path(&input_paths, &config, ...) — confirmed at HEAD"
        status: pass
    human_judgment: true
    rationale: "pyo3 behavioural execution remains blocked by the recorded packaging defects (WINDOWS.md #4/#5/#11: python-source misconfiguration, prebuilt pyrustkmer.so); inheritance is verified at the code level only, so a human must sign off the MERGE-04 claim until the packaging blockers are resolved"

# Metrics
duration: 12min
completed: 2026-12-20
status: complete
---

# Phase 03 Plan 15: Streaming Validation + Atomic Output Gap Closure (WR-01 / WR-02 / IN-01 / IN-04) Summary

**The streaming to-path route now rejects incompatible inputs with byte-identical memory-route messages through ONE shared header validator (parity tests observed RED pre-fix), writes its output atomically via temp+rename so a mid-merge failure leaves the destination untouched (old-behaviour control observed destroying the sentinel), the dead accumulator is gone, and the double prologue is documented as intentional**

## Performance

- **Duration:** 12 min
- **Started:** 2026-12-20T12:09:03Z
- **Completed:** 2026-12-20T12:21:00Z
- **Tasks:** 3 (1 tracer+tdd, 1 auto+tdd, 1 auto)
- **Files modified:** 2 source files (+ this SUMMARY)

## Accomplishments

- **WR-01 CLOSED** — new private `validate_headers_strict(headers, verbose)` is the ONE source of every strict-validation message (base text, verbose appendix, hints, log lines). `validate_compatibility_verbose` maps `databases.iter().map(|db| db.header().clone())` and delegates (public signature unchanged); the streaming route reads EVERY input's 42-byte header and calls the same validator BEFORE `ExternalMerger::new`/`sort_database`. Cross-route message equality is STRUCTURAL: `db.kmer_size()` is `header.kmer_size as usize` and `db.is_canonical()` is `header.canonical`, so header-derived formatting is byte-identical. T-03-31/G2a boundedness preserved (42B × N, never a materialized input). The verifier's silent incompatible-k merge (k=21 + k=31 → Ok) is gone.
- **WR-02 CLOSED** — new private `write_streaming_output_atomic(output_path, placeholder, records)` writes to a `tempfile::Builder` temp (prefix `.rustkmer-merge-out-`) in the DESTINATION'S directory, writes placeholder + records + seek-back final header, `sync_all`s, and only then `persist()`s (atomic same-dir rename, no EXDEV). On ANY Err before persist, the `NamedTempFile`'s RAII deletes the temp: a pre-existing destination keeps its bytes, an absent destination stays absent, no leftover temp. The old up-front `File::create` truncation — which left a partial file whose `total_kmers=0` placeholder header read as a VALID EMPTY database — is removed; the misleading T-03-40 comment is replaced with the atomicity rationale. Successful output stays byte-identical (`file_size: 0` convention intact, DENSE-02). Output permissions are now 0600 (NamedTempFile default, preserved by persist) — intentional least-privilege outcome.
- **IN-01 CLOSED** — the never-read, non-saturating `_total_input_kmers` accumulator (declaration + bare `+=` beside the live saturating fold in `merge_databases_inmemory`) is deleted; `grep -c` returns 0. No behaviour change.
- **IN-04 CLOSED (documented intentional)** — the shim's `merge_prologue` call carries an explicit INTENTIONAL-redundancy annotation: InMemory/Hybrid branches call `merge_databases_inmemory` directly (no prologue inside), Streaming/PrefixCache re-guard via to-path; the sweep is idempotent + TTL-gated; dropping either call orphans a route from the sweep or breaks the 03-02 one-call-site invariant. Comment-only, per the review's explicit alternative.
- **MERGE-04 inherited by construction** — `PyDatabase.merge` calls `merge_databases_to_path` (pyo3/src/database.rs:1457, confirmed at HEAD), so Python inherits both the strict rejection and the atomic write with no pyo3 source change. pyo3 behavioural verification remains out of scope this phase (packaging blockers below).

## TDD Evidence

### Task 1 (WR-01, tracer + tdd)

**RED** — command: `cargo test --test merge_streaming_route_tests`, exit 101, against the UNFIXED streaming route (full report: `.gsd/tdd-evidence/03-15/red-wr01-parity.txt`):

```text
test result: FAILED. 22 passed; 3 failed; 0 ignored; 0 measured; 0 filtered out
```

- `streaming_route_rejects_k_size_mismatch_with_memory_route_message` — panicked at the `expect_err`: the streaming route returned `Ok(MergeSummary { kmer_size: 21, total_kmers: 8, canonical: false, sorted: true })` for k=21 + k=31 inputs (the silent incompatible-k merge the verifier reproduced).
- `streaming_route_rejects_mixed_canonical_with_memory_route_message` — same: streaming `Ok` on mixed-canonical inputs.
- `incompatible_streaming_merge_preserves_destination_and_leaves_no_temp` — streaming `Ok` OVERWROTE the sentinel destination.
- Controls green pre-fix (as designed): `streaming_route_still_merges_compatible_inputs`, `prefix_cache_route_still_allows_mixed_canonical`.

Semantic assessment: all three targets executed and failed on the PLANNED assertions (expect_err/is_err receiving Ok), not on compile/fixture/unrelated assertions. Valid RED.

**GREEN** — after extracting `validate_headers_strict` + delegation + all-header streaming admission: `merge_streaming_route_tests` 25 passed / 0 failed; `merge_routing_tests` 33 passed / 0 failed (memory-route texts unchanged by construction); `merge_route_parity_tests` 5 passed / 0 failed. Tracer feedback gate re-ran the full verify end-to-end post-commit: same results.

### Task 2 (WR-02, auto + tdd)

**RED** — command: `cargo test --lib atomic_writer`, exit 101, against the old-behaviour control helper (a verbatim replica of the pre-fix `File::create` truncating sequence; full report: `.gsd/tdd-evidence/03-15/red-wr02-control.txt`):

```text
test result: FAILED. 1 passed; 2 failed; 0 ignored; 0 measured; 256 filtered out
```

- `atomic_writer_preserves_destination_on_mid_merge_error` — the sentinel was REPLACED by a partial `.rkdb`: the assertion's left-hand bytes are literally `RKDB` magic + placeholder header (`total_kmers=0`) + 2 records — the exact partial-file-readable-as-valid-empty-DB failure mode.
- `atomic_writer_creates_no_destination_on_error_when_absent` — an absent destination was CREATED on error.
- Control green pre-fix: `atomic_writer_success_is_readable_and_exact` (byte-identical success output).

Semantic assessment: both error-path targets failed on the PLANNED assertions against the control. Valid RED. **Public-API red evidence:** the verifier's `RLIMIT_FSIZE=4096` + ignored-SIGXFSZ repro (03-VERIFICATION.md §gaps WR-02) forced a deterministic mid-merge EFBIG (`File too large (os error 27)`) that left a 4096-byte destination accepted by `RKDatabase::from_file_path` as a valid DB with `total_kmers=0, unique_kmers=0`.

**GREEN** — after the real temp+rename implementation: `cargo test --lib atomic_writer` 3 passed / 0 failed; `streaming_to_path_failure_preserves_pre_existing_output` 1 passed; full `merge_streaming_route_tests` 26 passed / 0 failed; `merge_bounded_memory_tests -- --test-threads=1` 26 passed / 0 failed (byte-parity + header-equality intact).

### Classifier note

`gsd-tools check tdd-red-evidence` was run on the WR-01 record and returned `invalid_record` / `format: unknown`: cargo's libtest console output is not among the classifier's supported report formats (TAP/JUnit/SwiftTesting/unittest/go), and no supported reporter exists for stable cargo without new dependencies (out of scope). RED was therefore assessed semantically — target tests executed and failed on the planned assertions, raw unmodified reports preserved under `.gsd/tdd-evidence/03-15/` (self-ignored) — following the 03-13/03-14 phase precedent. No classifier verdict is claimed.

## Task Commits

Each task was committed atomically (TDD tasks: test → fix):

1. **Task 1 RED: cross-route parity tests** — `3ac46c4` (test)
2. **Task 1 GREEN: shared strict header validator (WR-01)** — `16d82de` (fix)
3. **Task 2 RED: atomic-writer tests + old-behaviour control** — `bb28d91` (test)
4. **Task 2 GREEN: atomic temp+rename writer (WR-02)** — `6b3f372` (fix)
5. **Task 3: IN-01 removal + IN-04 annotation + full-suite gate** — `9fb9d74` (refactor)

**Plan metadata:** this SUMMARY's commit (docs: complete plan)

All commits authored inline as Tao Zhang <forrest_zhang@163.com> via GIT_AUTHOR_*/GIT_COMMITTER_* env (no git config changes); staged exclusively through `gsd-tools query commit --files <explicit paths>` — unrelated uncommitted/untracked profile/smudgeplot/docs work was never staged or modified.

## Files Created/Modified

- `tests/merge_streaming_route_tests.rs` (NEW, 348 lines) — 6 plan tests: two cross-route parity tests (k-size + canonical, verbose appendix, `assert_eq!` on Err messages), compatible-input control (exact summed counts), incompatible-merge destination preservation + no-scratch, prefix-cache mixed-canonical policy boundary (orientation collapse to one canonical record), public-API mid-input-failure sentinel preservation. Plus the shared `mod common` helper tests (20) that every binary in this suite carries.
- `src/database/format.rs` — `validate_headers_strict` (new private, single message source); `validate_compatibility_verbose` delegates; streaming route all-header admission + strict validation before merge work; `write_streaming_output_atomic` (new private, temp+rename) replaces the truncating write section; T-03-40 comment replaced with atomicity rationale; `_total_input_kmers` deleted; IN-04 intentional-redundancy comment at the shim prologue; new in-file `#[cfg(test)] mod atomic_writer` (3 tests).

## Gate Results (real cargo output)

| Gate | Result |
|------|--------|
| `cargo test --test merge_streaming_route_tests` | 26 passed / 0 failed (6 plan tests + 20 common-helper tests) |
| `cargo test --lib atomic_writer` | 3 passed / 0 failed (256 filtered out) |
| `cargo test --test merge_streaming_route_tests streaming_to_path_failure_preserves` | 1 passed / 0 failed |
| `cargo test --test merge_routing_tests` | 33 passed / 0 failed |
| `cargo test --test merge_route_parity_tests` | 5 passed / 0 failed |
| `cargo test --test merge_bounded_memory_tests -- --test-threads=1` | 26 passed / 0 failed |
| `cargo test` (full suite) | **598 passed / 0 failed / 3 ignored** across 38 targets (lib: 259 incl. the 3 new atomic_writer tests); no flakes — 03-16's SERIAL guard is in place |
| `cargo clippy --all-targets -- -D warnings` | exit 0, no warnings |
| `grep -c 'fn validate_headers_strict'` | 1; delegation confirmed at the verbose validator + streaming call site |
| `grep -c 'fn write_streaming_output_atomic'` / `grep -c 'tempfile_in'` | 1 / 1; `File::create(output_path)` gone from the streaming write section |
| `grep -c '_total_input_kmers'` | 0 |

Raw reports preserved under `.gsd/tdd-evidence/03-15/` (red-wr01-parity.txt, red-wr02-control.txt, green-wr01.txt, green-wr02-unit.txt, green-bounded-memory.txt, full-suite.txt, clippy.txt + JSON records).

## Decisions Made

- Single-source validator over headers (not databases) so the streaming route stays header-only bounded AND message equality is structural.
- Atomic writer temp lives in the destination's directory (not config.temp_dir): guarantees same-device atomic rename, no EXDEV copy fallback, and the destination is touched only at the final rename.
- 0600 output permissions accepted as an intentional least-privilege behaviour change (plan reversibility note).
- IN-04 closed as documented-intentional rather than refactored — the review's explicit alternative; any code change would orphan a route from the sweep or break the 03-02 one-call-site invariant.

## Deviations from Plan

**1. [Procedural, behaviour-preserving] Task 2 control wired into the route at RED time**
- **Found during:** Task 2 step 1 (RED control)
- **Issue:** The plan sequences "implement control helper" (step 1) before "wire into the streaming route" (step 3). An unwired private helper would be dead code in non-test builds.
- **Fix:** The control (a verbatim replica of the old inline sequence) was wired into the route at RED time — behaviour identical to pre-fix, so the RED evidence is unaffected — and GREEN swapped only the helper body. The step-3 wiring was thereby already in place; the T-03-40 comment replacement happened at GREEN as planned.
- **Verification:** RED unit tests failed on the planned assertions against the control; GREEN byte-parity test confirms successful output unchanged.
- **Committed in:** bb28d91 (RED), 6b3f372 (GREEN)

**2. [Evidence methodology] TDD classifier format gap**
- cargo libtest console output is unsupported by the `tdd-red-evidence` classifier adapters; the classifier was attempted (returned `invalid_record`/`format: unknown`) and RED was assessed semantically with raw reports preserved, per the 03-13/03-14 precedent. No unsupported-format classifier pass is claimed.

**3. [Orchestrator directive] STATE.md / ROADMAP.md not updated**
- The delegation explicitly instructed "Do NOT update STATE.md/ROADMAP.md", overriding the workflow's default close-out step. SUMMARY.md is written and committed; state/roadmap updates are left to the orchestrator.

---

**Total deviations:** 3 (1 procedural behaviour-preserving, 1 evidence-methodology note, 1 orchestrator directive)
**Impact on plan:** None change scope or behaviour beyond the plan's must-haves. All acceptance criteria verified.

## Issues Encountered

- None blocking. The bounded-memory binary ran clean under default parallelism in the full suite (03-16's in-code SERIAL serialization guard has landed); the plan's `--test-threads=1` convention was still used for the targeted Task-2 run.

## Behaviour Changes (explicit)

1. **Incompatible inputs now rejected on the streaming route.** Any artifact produced by a prior silent incompatible-k/canonical merge under the old behaviour is INVALID and is not recovered by a revert — re-merge from compatible inputs. Compatible merges are unchanged.
2. **Failed streaming merges no longer touch the destination.** A pre-existing output keeps its bytes; an absent destination stays absent; no partial-empty-DB artifact is fabricated. (Previously: up-front truncation destroyed the destination and left a partial file readable as a valid empty DB.)
3. **Output file permissions are 0600** (was umask-dependent, typically 0644) — intentional least-privilege outcome of the NamedTempFile-based writer.
4. `PyDatabase.merge` inherits changes 1–3 by construction (calls `merge_databases_to_path`); pyo3 behavioural verification remains out of scope this phase.

## Review-Finding Triage

- **WR-01** → CLOSED (Task 1: shared strict header validator + cross-route parity tests, RED observed).
- **WR-02** → CLOSED (Task 2: atomic temp+rename writer + fail-closed unit/public-API tests, RED control observed).
- **IN-01** → CLOSED (Task 3: dead accumulator removed).
- **IN-04** → CLOSED as DOCUMENTED INTENTIONAL (Task 3: the review's explicit alternative; rationale annotated at the shim prologue).
- **Deferred (pre-existing, out of scope):** CLI validation-time materialization (`from_file_path` per input in cli/commands/merge.rs) remains a Phase-4 BENCH-03 concern; pyo3 behavioural verification remains blocked by the recorded packaging defects (WINDOWS.md #4/#5/#11 — python-source misconfiguration, prebuilt pyrustkmer.so). The core fixes are inherited by `PyDatabase.merge` by construction.

## User Setup Required

None - no external service configuration required.

## Next Phase Readiness

- All four assigned findings closed; the merge surface's default bounded route is now correct AND fail-closed on both admission and output.
- Ready for 03-verify-work: coverage block routes D1–D5 to deterministic auto-pass; D6 (MERGE-04) is flagged for human sign-off because pyo3 behavioural execution is packaging-blocked.
- Blockers carried forward (not this plan's scope): pyo3 packaging defects (WINDOWS.md #4/#5/#11); CLI materialization (Phase-4 BENCH-03); 03-VALIDATION.md refresh (audited stale, nyquist_compliant=false).

## Self-Check: PASSED

- ✓ Task 1 acceptance: all five plan tests green; routing (33) + parity (5) binaries green; `validate_headers_strict` present and delegated; streaming route reads every header before `ExternalMerger::new`; RED recorded.
- ✓ Task 2 acceptance: three atomic_writer unit tests green; public-API preservation test green (1 passed); bounded-memory binary green (26, `--test-threads=1`); helper + `tempfile_in` present, truncating `File::create(output_path)` gone; RED control recorded.
- ✓ Task 3 acceptance: `_total_input_kmers` count 0; IN-04 rationale present at the shim prologue; full suite 598 passed / 0 unsuccessful / 3 ignored across 38 targets; clippy `-D warnings` clean.
- ✓ Plan-level verification items 1–6 all satisfied; commits exist in git history; only plan-scoped files staged.

---
*Phase: 03-memory-safety*
*Completed: 2026-12-20*
