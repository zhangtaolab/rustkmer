---
phase: 03-memory-safety
plan: 13
subsystem: database-merge
tags: [merge, canonicalization, prefix-cache, saturation, gap-closure]
requires: ["03-12"]
provides:
  - canonicalize-before-bucket-and-write invariant in split_files_by_prefix
  - truthful canonical=true header for mixed canonical+raw prefix-cache merges
  - four-site saturating count-fold parity across all merge routes
affects:
  - src/database/prefix_cache_merge.rs
  - tests/merge_cleanup_tests.rs
  - PyDatabase.merge (inherits fix by construction; no pyo3 source change)
actuals:
  tokens: 3218
  tasks: 2
  commits: 4
tech-stack:
  added: []
  patterns:
    - canonicalize-once-use-for-bucket-and-write
    - saturating_add count folds at u32::MAX across all merge routes
    - impossible-state guards removed with documented invariant + forward explicit-error requirement
key-files:
  created: []
  modified:
    - src/database/prefix_cache_merge.rs
    - tests/merge_cleanup_tests.rs
key-decisions:
  - Canonicalize ONCE in split_files_by_prefix when self.canonical; use the canonical value for BOTH bucket prefix and written record (CR-02).
  - Remove the always-true `if prefix < self.num_buckets` guard; document the arithmetic invariant and require an explicit error (never silent drop) if granularity becomes configurable (WR-04, MINIM-03 v2).
  - Hashmap count fold uses saturating_add, matching format.rs:1518, streaming_merge.rs:509 and the 03-12 streaming folds (IN-05).
patterns-established:
  - Mixed-canonical regression + pure-raw control pair pins canonicalization to the advertised output, not a blanket behaviour change.
  - Symmetric saturation pins per fold site (03-12 streaming, 03-13 hashmap).
requirements-completed: [MERGE-01, MERGE-04]
coverage:
  - id: cr-02-mixed-canonical-collapse
    description: Mixed canonical+raw prefix-cache merge stores canonical k-mers and collapses both orientations to ONE record with the summed count under a truthful canonical=true header; pure-raw merges unchanged.
    requirement: MERGE-01
    verification:
      - kind: integration
        ref: tests/merge_cleanup_tests.rs::prefix_cache_mixed_canonical_merge_stores_canonical_and_collapses_orientations
        status: pass
      - kind: integration
        ref: tests/merge_cleanup_tests.rs::prefix_cache_pure_raw_merge_does_not_force_canonicalization
        status: pass
    human_judgment: false
  - id: wr-04-guard-removed
    description: Impossible-state silent-drop guard removed; invariant documented at the site with forward explicit-error requirement for configurable granularity.
    requirement: MERGE-01
    verification:
      - kind: other
        ref: "grep -c 'if prefix < self.num_buckets' src/database/prefix_cache_merge.rs == 0; invariant comment present; full suite green (no behaviour change on any current input)"
        status: pass
    human_judgment: false
  - id: in-05-hashmap-saturation
    description: Per-bucket hashmap count fold saturates at u32::MAX like every other route (four-site parity).
    requirement: MERGE-01
    verification:
      - kind: unit
        ref: src/database/prefix_cache_merge.rs::tests::hashmap_per_bucket_count_saturates_like_the_other_routes
        status: pass
      - kind: other
        ref: "grep -c 'saturating_add' src/database/prefix_cache_merge.rs == 6 (4 production folds at :687/:820/:843/:857 + 2 test-doc mentions)"
        status: pass
    human_judgment: false
  - id: full-suite-and-golden-gate
    description: Full cargo suite and golden sha256 baselines green; same-canonical output bytes unchanged; clippy -D warnings clean.
    requirement: MERGE-01
    verification:
      - kind: other
        ref: "cargo test: 37 binaries, 567 passed / 0 failed / 3 ignored (incl. golden_sha256_tests 5 passed, lib 254 passed, merge_cleanup_tests 32 passed)"
        status: pass
      - kind: other
        ref: "cargo clippy --all-targets -- -D warnings: exit 0, zero warnings"
        status: pass
    human_judgment: false
duration: 9m
completed: 2026-12-20
status: complete
---

# Plan 03-13 Summary — CR-02 mixed-canonical corruption + WR-04 silent-drop guard + IN-05 hashmap saturation

**Mixed canonical+raw prefix-cache merges now store canonical k-mers and collapse both orientations of a k-mer into one summed-count record under a truthful `canonical=true` header; the impossible-state bucket guard is gone and all four merge-route count folds saturate identically.**

## Performance

- **Duration:** ~9m (task execution + verification)
- **Started:** 2026-12-20T11:50:55Z
- **Completed:** 2026-12-20T11:59:46Z (all verifications green; summary committed immediately after)
- **Tasks:** 2/2 (Task 1 tracer + Task 2 expansion; tracer feedback gate re-run green before expansion, auto mode)
- **Files modified:** 2 (`src/database/prefix_cache_merge.rs`, `tests/merge_cleanup_tests.rs`); 199 insertions, 14 deletions across 4 commits

## Accomplishments

- **CR-02 CLOSED (Task 1):** `split_files_by_prefix` now canonicalizes ONCE when `self.canonical` and uses that value for BOTH the bucket prefix AND the written record (`stored.to_le_bytes()`). Both orientations of one k-mer land in one bucket where the existing per-bucket dedup collapses them with summed counts. The header's `canonical=true` promise (format.rs:1799 "Mixed canonical modes detected - converting all to canonical mode") is now truthful. Pure-raw merges unchanged (raw bucket, raw write); same-canonical merges byte-identical (idempotent canonicalization — golden sha256 baselines green).
- **WR-04 CLOSED (Task 2):** removed `if prefix < self.num_buckets` — `get_prefix_4mer` returns `kmer & 0xFF` (0..=255) and `num_buckets` is hardcoded `1 << 8 = 256` (`prefix_bits: 8`), so the guard held for EVERY input including adversarial ones; its else-less branch could only silently drop records if granularity became configurable. Invariant documented at the site with the forward requirement: if granularity is ever made configurable (MINIM-03, v2), an out-of-range prefix MUST return an explicit error, never a silent drop. No configurable `num_buckets` introduced.
- **IN-05 hashmap site CLOSED (Task 2):** per-bucket hashmap count fold now `entry.saturating_add(count)`, matching `format.rs:1518`, `streaming_merge.rs:509`, and the per-bucket streaming folds fixed in 03-12. All four production folds saturate identically at `u32::MAX` (grep: 4 production sites at :687/:820/:843/:857).
- **MERGE-04 inheritance:** `PyDatabase.merge` → `merge_databases_to_path` (pyo3/src/database.rs:1457) inherits the fix by construction; no pyo3 source change. pyo3 behavioural verification remains blocked by the recorded packaging defects (out of scope this phase).

## TDD RED/GREEN evidence

Evidence records persisted under `.gsd/tdd-evidence/03-13/` (self-ignored, never committed). This plan is `type: execute` with task-level `tdd="true"`; the TDD evidence classifier has no cargo-text adapter (known Rust gap, same convention as 03-12), so RED/GREEN is enforced by the commit cycle and recorded assertion-level failures, not classifier verdicts.

**Task 1 RED** (`cargo test --test merge_cleanup_tests prefix_cache_mixed_canonical`, unfixed code, exit 101):

```text
thread '...collapses_orientations' panicked at tests/merge_cleanup_tests.rs:742:5:
assertion `left == right` failed: CR-02: both orientations must collapse to ONE canonical record with the summed count
  left: [(5749079040, 3), (4393757158143, 4)]
 right: [(5749079040, 7)]
test result: FAILED. 0 passed; 1 failed; ... 31 filtered out
```

Two orientation records — S=(5749079040, count 3) and RC(S)=(4393757158143, count 4) — survived under a `canonical=true` header (the preceding `header.canonical` assertion passed), exactly the mislabeled, double-counted defect. Control `prefix_cache_pure_raw_merge_does_not_force_canonicalization` was GREEN pre-fix (1 passed, exit 0), pinning that pure-raw behaviour is untouched.

**Task 1 GREEN** (commit `0b8a987`): regression 1 passed; control 1 passed; `merge_cleanup_tests` 32 passed; `--lib prefix_cache` 9 passed (03-12 tail-carry/conservation/saturation tests unaffected). Tracer `<verify>` re-run end-to-end green before Task 2 expansion.

**Task 2 RED** (`cargo test --lib hashmap_per_bucket_count_saturates_like_the_other_routes`, unfixed fold, exit 101):

```text
thread '...hashmap_per_bucket_count_saturates_like_the_other_routes' panicked at src/database/prefix_cache_merge.rs:672:17:
attempt to add with overflow
test result: FAILED. 0 passed; 1 failed; ... 253 filtered out
```

Debug-build overflow panic at the bare `+= count` hashmap fold (release would silently wrap) — the cross-route divergence at the u32 ceiling.

**Task 2 GREEN** (commit `51b7092`): saturation pin 1 passed (ONE record `(kmer, u32::MAX)`); `--lib prefix_cache` 10 passed; `merge_cleanup_tests` 32 passed; **full `cargo test`: 37 binaries, 567 passed / 0 failed / 3 ignored** (lib 254, golden_sha256_tests 5, merge_cleanup_tests 32, merge_route_parity_tests 5, merge_routing_tests 33); `cargo clippy --all-targets -- -D warnings` exit 0, zero warnings.

## Task Commits

| Commit | Type | Scope |
|--------|------|-------|
| `128b1a8` | test | RED: CR-02 mixed-canonical regression + pure-raw control (tests/merge_cleanup_tests.rs) |
| `0b8a987` | fix | GREEN: canonicalize shard writes before bucket AND write (CR-02) |
| `c1363db` | test | RED: IN-05 hashmap count-saturation pin (in-file #[cfg(test)]) |
| `51b7092` | fix | GREEN: WR-04 guard removal + IN-05 saturating hashmap fold |

All commits authored inline `Tao Zhang <forrest_zhang@163.com>` via `gsd-tools query commit --files <explicit paths>`; no `git add -A`, no git config changes, no `--no-verify`. SUMMARY committed separately as the plan's docs commit. Base: `97da0aab` (03-12 and 03-16 already complete at HEAD; built on top, nothing reverted).

## Files Created/Modified

- `src/database/prefix_cache_merge.rs` — canonicalize-before-bucket-and-write in `split_files_by_prefix` (CR-02 comment + `stored` value); WR-04 guard removed with invariant + forward explicit-error comment; hashmap fold `saturating_add` (IN-05 comment); NEW `#[cfg(test)]` `hashmap_per_bucket_count_saturates_like_the_other_routes`.
- `tests/merge_cleanup_tests.rs` — NEW `prefix_cache_mixed_canonical_merge_stores_canonical_and_collapses_orientations` (S vs RC(S) built with production encoders, counts 3+4 → one `(CANON,7)` record) and `prefix_cache_pure_raw_merge_does_not_force_canonicalization` control.

No new files; no new dependencies (reuses production `canonical_kmer_u128`; package-legitimacy gate not triggered, T-03-SC).

## Decisions Made

- Kept the existing `.unwrap_or(entry.kmer)` fallback on `canonical_kmer_u128` instead of the plan's `?` pseudocode: `canonical_kmer_u128` is infallible in practice (always `Ok(min(kmer, rc))`, canonical.rs:72-82), so behaviour is identical and the diff stays minimal.
- WR-04 resolved by REMOVAL (not repair): the guarded state is arithmetically impossible today; the forward explicit-error requirement for configurable granularity is recorded at the site per the plan.

## Deviations

1. **[Rule 1 — plan assertion bug] `header.total_kmers` expected value.** The plan's Task 1 action says assert `header.total_kmers == 7`. That contradicts the IN-03 record-count semantics locked by 03-16: `concatenate_final_output` sets `total_kmers = data_size / RECORD_SIZE` (RECORD count, not sum of counts), and `MergeSummary` documents the same. After collapse there is ONE record, so the test asserts `header.total_kmers == 1` and `summary.total_kmers == 1`, with the summed count 7 asserted via `all_kmers() == [(CANON, 7)]`. The deviation is commented at the assertion site. No production behaviour changed to accommodate it.
2. **[Observation — stale plan line refs] "per-bucket merged-record canonicalization (:663-668, :815-818)".** At current HEAD (post-03-12) those lines are logging/streaming code; `canonical_kmer_u128` appears only at the import and the `split_files_by_prefix` site — there is no separate merged-record canonicalization step in `merge_single_prefix_hashmap` to preserve. Nothing was added or removed there; with canonical shards the hashmap keys are already canonical, so the intended idempotence holds by construction.

Total deviations: 1 auto-fixed (Rule 1), 1 observation. No scope creep; k-size rejection (format.rs:738-777) untouched; no configurable bucket granularity introduced.

## Issues Encountered

- None blocking. `execute_code`/heredoc parsing was unavailable in this unattended session; aggregate test counts were computed with grep/awk instead (same numbers).

## Behaviour change (explicit flag)

**Mixed-canonical prefix-cache merge output BYTES change:** the two orientation records collapse to one canonical record with the summed count. This is the CORRECTION of a mislabeled, double-counted output — but artifacts produced under the old behaviour are **not recovered by a revert; they must be re-merged from inputs**. Same-canonical merges are byte-identical (golden sha256 baselines green); pure-raw merges unchanged. No format bump, no public signature change.

## Review-finding triage

- **CR-02** → CLOSED by Task 1 (regression RED→GREEN + pure-raw control).
- **WR-04** → CLOSED by Task 2 (guard removed, invariant documented; configurable granularity deferred to v2/MINIM-03 with explicit-error requirement recorded at the site).
- **IN-05 (hashmap site)** → CLOSED by Task 2; streaming sites closed by 03-12. All four folds saturate identically.
- No finding deferred by this plan.

## Next Phase Readiness

- Gap-closure wave 2 complete for 03-13; 03-12 and 03-16 remain intact at HEAD.
- Remaining phase gaps (if any) are owned by their own plans; STATE.md/ROADMAP.md intentionally NOT updated by this executor (orchestrator instruction).
- pyo3 behavioural verification of `PyDatabase.merge` still blocked by recorded packaging defects — out of scope this phase; the fix is inherited by construction.