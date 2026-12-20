---
phase: 03-memory-safety
plan: 14
subsystem: database
tags: [rust, raii, drop, tempfile, external-sort, merge, recovery, fail-closed]

# Dependency graph
requires:
  - phase: 03-memory-safety (plans 03-11, 03-12, 03-13)
    provides: failed-bucket loud abort + preservation log/Err text (03-11 WR-04), CR-01/CR-02/IN-05 fixes and tests this plan builds on
provides:
  - preserve_on_failure flag honored by ExternalSortMerger::Drop — failed-bucket shards survive the default-path exit (CR-03 closed)
  - post-Drop shard-survival regression test + post-Drop success-cleanup control
  - fail-closed None arm of merge_temp_subdir_path() in the prefix-cache to-path route (WR-05 closed)
  - truthful constant-floor log (IN-02 closed)
affects: [03-verify-work, merge-recovery, temp-lifecycle]

# Actuals (#2632) — chars/4 over the realized diff (11557 chars), same scale as estimateTokens
actuals:
  tokens: 2889
  tasks: 2
  commits: 3

plan_head_before: c4e3b465b020e407e76c2b4c273be87d4750084c
plan_head_after: 1d9d9d07ae40c594ba2a284b9bdc0fb76edb1c00

# Tech tracking
tech-stack:
  added: []
  patterns:
    - "promise-honoring RAII: a failure path that promises recovery data sets a flag Drop consults, instead of only logging the promise"
    - "post-Drop regression testing: drop the owner BEFORE asserting artifact survival"
    - "fail-closed impossible-state arms under panic=abort: return Err, never unreachable!()"

key-files:
  created:
    - .planning/phases/03-memory-safety/03-14-SUMMARY.md
  modified:
    - src/database/prefix_cache_merge.rs
    - src/database/format.rs

key-decisions:
  - "Preservation scoped to bucket failures only (error_count > 0); split/concatenate failures keep D-06 delete-on-exit cleanup with the startup TTL sweep as backstop"
  - "WR-05 None arm returns a fail-closed Err rather than unreachable!()/expect(): panic=abort (Cargo.toml release profile) would turn a logic bug into a process kill without cleanup"
  - "Preservation reuses the --keep-intermediate keep() mechanism, whose accumulation is already bounded by the startup TTL sweep (T-03-05 accepted; T-03-56)"
  - "IN-02 rewording keeps both numeric operands and their order so log-parsing stays valid"

patterns-established:
  - "Post-Drop survival test: capture paths, drop(merger), then assert existence — alive-owner assertions cannot see Drop deletion"

requirements-completed: [MERGE-03, MERGE-01]

# Coverage metadata (#1602)
coverage:
  - id: D1
    description: "CR-03: failed-bucket shards survive the merger's Drop on the default public path; successful merges still clean up (D-06 intact)"
    requirement: "MERGE-03"
    verification:
      - kind: unit
        ref: "src/database/prefix_cache_merge.rs#failed_bucket_shards_survive_drop"
        status: pass
      - kind: unit
        ref: "src/database/prefix_cache_merge.rs#successful_merge_drop_removes_subdir"
        status: pass
      - kind: integration
        ref: "tests/merge_cleanup_tests.rs#successful_prefix_merge_releases_its_shards"
        status: pass
    human_judgment: false
  - id: D2
    description: "WR-05: fail-closed None arm replaces the flat fixed-name fallback in merge_databases_prefix_cache_to_path (no reachable behaviour change)"
    requirement: "MERGE-01"
    verification:
      - kind: other
        ref: "grep -c 'internal invariant violated: merge temp subdir' src/database/format.rs == 1"
        status: pass
      - kind: other
        ref: "cargo test — 569 passed / 0 failed across 37 binaries"
        status: pass
    human_judgment: false
  - id: D3
    description: "IN-02: floor log states the constant-floor truth — the user's max_memory budget sets the pre-floor value, PREFIX_CACHE_MIN_BUFFER_MB raises it"
    requirement: "MERGE-01"
    verification:
      - kind: other
        ref: "grep -c \"set by the user's max_memory budget\" src/database/format.rs == 0; constant-floor log present at format.rs:1633"
        status: pass
      - kind: other
        ref: "cargo test — 569 passed / 0 failed across 37 binaries"
        status: pass
    human_judgment: false

# Metrics
duration: 5min
completed: 2026-12-20
status: complete
---

# Phase 03 Plan 14: Preserve-on-Failure Gap Closure (CR-03 / WR-05 / IN-02) Summary

**Failed-bucket shards now survive the merger's Drop on the default path via a preserve-on-failure flag (proven by a post-Drop test observed RED pre-fix), the impossible None arm fails closed instead of reintroducing the flat-name collision, and the floor log tells the constant-floor truth**

## Performance

- **Duration:** 5 min
- **Started:** 2026-12-20T12:01:47Z
- **Completed:** 2026-12-20T12:06:54Z
- **Tasks:** 2 (1 tracer+tdd, 1 auto)
- **Files modified:** 2 source files (+ this SUMMARY)

## Accomplishments

- **CR-03 CLOSED** — `preserve_on_failure: bool` (private, init `false` in `new()`) is set `true` in the `error_count > 0` branch of `merge_prefix_buckets` BEFORE returning the Err, and `impl Drop` now keeps the TempDir when `self.keep_intermediate || self.preserve_on_failure`. The preservation log and the Err text ("Their shard files are preserved under '…' for recovery") are now TRUE on the default public path, not only under `--keep-intermediate`. This closes the falsified 03-11 WR-04 shard-preservation claim identified by the verifier (03-VERIFICATION.md §CR-03: exit 1 + preservation message, shard dir GONE on the default path).
- **Post-Drop regression proof** — `failed_bucket_shards_survive_drop` plants the failing bucket, asserts Err, DROPS the merger, then asserts shard + subdir exist; observed RED against the pre-fix Drop, GREEN after. `successful_merge_drop_removes_subdir` pins that successful merges still clean up (GREEN pre- and post-fix).
- **WR-05 CLOSED** — the `None` arm of `merge_temp_subdir_path()` in `merge_databases_prefix_cache_to_path` returns a fail-closed `Err` ("internal invariant violated: merge temp subdir was taken before the merge completed (only Drop may take it)") instead of the flat fixed-name `external_sort_merge_output.tmp` in the shared temp dir (the T-03-06 collision class). Invariant comment records that the subdir is `Some` from construction until Drop takes it, and that `unreachable!()` was rejected under `panic = "abort"`.
- **IN-02 CLOSED** — floor log reworded to "…raised from {} MB to the {} MB constant floor (the user's max_memory budget sets the pre-floor value)"; both numeric operands and their order preserved.
- **D-06 intact for success** — delete branch (shards + TempDir close) runs only when NEITHER flag is set; `should_remove_shards` and per-bucket release logic untouched; `successful_prefix_merge_releases_its_shards` and all 03-12/03-13 tests stay green.

## TDD Evidence (Task 1, tracer + tdd)

**RED** — command: `cargo test --lib failed_bucket_shards_survive_drop -- --nocapture`, exit 101 (pre-fix Drop):

```text
thread 'database::prefix_cache_merge::tests::failed_bucket_shards_survive_drop' (826756) panicked at src/database/prefix_cache_merge.rs:1530:9:
the failed bucket's shard must survive the merger's Drop for recovery: /home/forrest/.hermes/profiles/coder/cache/scratch/.tmpqBsmDi/rustkmer-merge-tnlg4n0q/ext_sort_AAAA_file_000.tmp
test database::prefix_cache_merge::tests::failed_bucket_shards_survive_drop ... FAILED
test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 255 filtered out; finished in 0.01s
```

Semantic assessment: the named target executed and failed on the PLANNED assertion — `shard.exists()` AFTER `drop(merger)` — because the pre-fix Drop deleted every shard and closed the TempDir on the default path. Not a compile, fixture, or unrelated-assertion failure. Valid RED. The subdir assertion would fail likewise (TempDir `close()` removes the tree).

**Success control pre-fix (GREEN pin):** `cargo test --lib successful_merge_drop_removes_subdir` → exit 0, `1 passed; 0 failed` — pins that the fix must not leak successful merges.

**GREEN** — after the flag + Drop change: `failed_bucket_shards_survive_drop` → exit 0, `1 passed; 0 failed`; success control still `1 passed`. RED commit `393a9ac` precedes GREEN commit `d5e1a7a` (TDD gate sequence satisfied; no REFACTOR needed).

**Tracer feedback gate** (auto mode, `auto_advance: true`): re-ran the tracer `<verify>` end-to-end after the GREEN commit — `cargo test --lib prefix_cache` 12 passed, `cargo test --test merge_cleanup_tests` 32 passed, exit 0 → expanded to Task 2.

Raw reports preserved (self-ignored) under `.gsd/tdd-evidence/03-14/`: `red-survival.txt`, `green-pre-control.txt`, `green-survival.txt`, `full-suite.txt`, `clippy.txt`.

## Task Commits

1. **Task 1 RED: post-Drop survival test + success control** — `393a9ac` (test)
2. **Task 1 GREEN: preserve-on-failure honored by Drop (CR-03)** — `d5e1a7a` (fix)
3. **Task 2: fail-closed None arm (WR-05) + truthful floor log (IN-02)** — `1d9d9d0` (fix)

All commits authored `Tao Zhang <forrest_zhang@163.com>` (repo's existing git identity; no git config modified). Each commit touches only its plan-scoped file; no deletions; unrelated uncommitted/untracked working-tree files were never staged.

## Files Created/Modified

- `src/database/prefix_cache_merge.rs` — `preserve_on_failure` field (declared :62-70, init `false` in `new()`, set in the `error_count > 0` branch with scope-decision comment, consulted by `impl Drop` keep condition `keep_intermediate || preserve_on_failure` with a distinct preservation log naming the subdir); new `#[cfg(test)]` tests `failed_bucket_shards_survive_drop` and `successful_merge_drop_removes_subdir`. `should_remove_shards`, per-bucket release, and success-path deletion unchanged.
- `src/database/format.rs` — fail-closed `None` arm in `merge_databases_prefix_cache_to_path` with the Some-for-lifetime invariant comment and the panic=abort design-choice rationale; reworded constant-floor log (operands/order preserved).
- `.planning/phases/03-memory-safety/03-14-SUMMARY.md` — this summary.

## Verification Results (plan-level)

| # | Check | Result |
|---|-------|--------|
| 1 | `cargo test --lib prefix_cache` incl. both new post-Drop tests | PASS — 12 passed; 0 failed |
| 2 | RED output of post-Drop survival test recorded | PASS — see TDD Evidence (exit 101, planned assertion) |
| 3 | `cargo test --test merge_cleanup_tests` (incl. 03-12/03-13 additions) | PASS — 32 passed; 0 failed |
| 4 | greps: `preserve_on_failure` ≥3 (=5); fail-closed phrase (=1); misleading phrase (=0); flat fallback gone | PASS |
| 5 | `cargo test` every binary; `cargo clippy --all-targets -- -D warnings` | PASS — exit 0, 569 passed / 0 failed across 37 binaries; clippy exit 0, no warnings |

## Decisions Made

- **Preservation scope:** only the bucket-failure promise (`error_count > 0`) sets the flag. Split/concatenate failures keep D-06 delete-on-exit cleanup; the startup TTL sweep is the backstop. Commented at the set site.
- **Drop keep-condition:** `keep_intermediate || preserve_on_failure`; delete branch only when neither is set. Distinct log messages: `--keep-intermediate` keeps its existing message; preserve-only logs "failed-bucket shards preserved for recovery" with the subdir path.
- **WR-05 fail-closed over unreachable!():** under `panic = "abort"` (Cargo.toml release profile, line 119) a logic bug would kill the process without cleanup; a returned Err propagates loudly and the TTL sweep backstops any leak.
- **On-disk lifecycle behaviour change (intended, reversibility: costly):** failed-bucket shards now PERSIST after merge exit on the default path — recovery data the operator can actually use. Accumulation is bounded by the startup TTL sweep (same mechanism as `--keep-intermediate`, T-03-05 accepted; T-03-56). Successful merges still clean up. No format change; no public signature change (flag is private).

## Deviations from Plan

None - plan executed exactly as written.

(Note: plan line references were slightly stale vs the actual tree — Drop at :1298 not :1229, `panic = "abort"` at Cargo.toml:119 not :112; the actual `None`-arm fallback was a fixed name in the shared `config.temp_dir`, matching the WR-05 review. All located by symbol and handled as specified.)

## Issues Encountered

None. The working tree carries unrelated uncommitted/untracked work (profile/smudgeplot/etc.); it compiled and passed as part of the full-suite gate and was left untouched.

## User Setup Required

None - no external service configuration required.

## Next Phase Readiness

- CR-03 / WR-05 / IN-02 closed; no finding deferred by this plan. Ready for phase re-verification (`/gsd-verify-work 3`) — the verifier's CLI repro (default-path failed merge) should now find the shard dir SURVIVING after exit 1.
- Requirement rows MERGE-01/MERGE-03 remain `Gaps Found` in REQUIREMENTS.md until the verifier passes (gap-closure plans do not mark requirements complete).
- STATE.md / ROADMAP.md intentionally not updated by this executor (orchestrator instruction).

## Self-Check: PASSED

- FOUND: commit `393a9ac` (ancestor of HEAD)
- FOUND: commit `d5e1a7a` (ancestor of HEAD)
- FOUND: commit `1d9d9d0` (ancestor of HEAD)
- FOUND: `src/database/prefix_cache_merge.rs`
- FOUND: `src/database/format.rs`
- FOUND: `.planning/phases/03-memory-safety/03-14-SUMMARY.md`
- Measured commits: `git rev-list --count c4e3b465..HEAD` = 3 (matches frontmatter `actuals.commits`)

---
*Phase: 03-memory-safety*
*Completed: 2026-12-20*