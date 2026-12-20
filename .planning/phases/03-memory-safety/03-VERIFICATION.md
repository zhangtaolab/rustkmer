---
phase: 03-memory-safety
verified: 2026-12-20T15:55:01Z
status: passed
score: 12/12 must-haves verified
covered_files:
  - ".planning/phases/03-memory-safety/03-01-PLAN.md"
  - ".planning/phases/03-memory-safety/03-01-SUMMARY.md"
  - ".planning/phases/03-memory-safety/03-02-PLAN.md"
  - ".planning/phases/03-memory-safety/03-02-SUMMARY.md"
  - ".planning/phases/03-memory-safety/03-03-PLAN.md"
  - ".planning/phases/03-memory-safety/03-03-SUMMARY.md"
  - ".planning/phases/03-memory-safety/03-04-PLAN.md"
  - ".planning/phases/03-memory-safety/03-04-SUMMARY.md"
  - ".planning/phases/03-memory-safety/03-05-PLAN.md"
  - ".planning/phases/03-memory-safety/03-05-SUMMARY.md"
  - ".planning/phases/03-memory-safety/03-06-PLAN.md"
  - ".planning/phases/03-memory-safety/03-06-SUMMARY.md"
  - ".planning/phases/03-memory-safety/03-07-PLAN.md"
  - ".planning/phases/03-memory-safety/03-07-SUMMARY.md"
  - ".planning/phases/03-memory-safety/03-08-PLAN.md"
  - ".planning/phases/03-memory-safety/03-08-SUMMARY.md"
  - ".planning/phases/03-memory-safety/03-09-PLAN.md"
  - ".planning/phases/03-memory-safety/03-09-SUMMARY.md"
  - ".planning/phases/03-memory-safety/03-10-PLAN.md"
  - ".planning/phases/03-memory-safety/03-10-SUMMARY.md"
  - ".planning/phases/03-memory-safety/03-11-PLAN.md"
  - ".planning/phases/03-memory-safety/03-11-SUMMARY.md"
  - ".planning/phases/03-memory-safety/03-12-PLAN.md"
  - ".planning/phases/03-memory-safety/03-12-SUMMARY.md"
  - ".planning/phases/03-memory-safety/03-13-PLAN.md"
  - ".planning/phases/03-memory-safety/03-13-SUMMARY.md"
  - ".planning/phases/03-memory-safety/03-14-PLAN.md"
  - ".planning/phases/03-memory-safety/03-14-SUMMARY.md"
  - ".planning/phases/03-memory-safety/03-15-PLAN.md"
  - ".planning/phases/03-memory-safety/03-15-SUMMARY.md"
  - ".planning/phases/03-memory-safety/03-16-PLAN.md"
  - ".planning/phases/03-memory-safety/03-16-SUMMARY.md"
  - "pyo3/src/database.rs"
  - "pyo3/tests/test_database_merge.py"
  - "src/cli/commands/merge.rs"
  - "src/database/format.rs"
  - "src/database/merge_config.rs"
  - "src/database/mod.rs"
  - "src/database/prefix_cache_merge.rs"
  - "src/database/streaming_merge.rs"
  - "src/database/temp_lifecycle.rs"
  - "src/hash/mod.rs"
  - "src/hash/table.rs"
  - "src/kmer/canonical.rs"
  - "src/kmer/encoding.rs"
  - "tests/dense_differential_tests.rs"
  - "tests/dense_memory_tests.rs"
  - "tests/dense_merge_integration_tests.rs"
  - "tests/dense_proptest_tests.rs"
  - "tests/golden_sha256_tests.rs"
  - "tests/golden_tests.rs"
  - "tests/merge_bounded_memory_tests.rs"
  - "tests/merge_cleanup_tests.rs"
  - "tests/merge_route_parity_tests.rs"
  - "tests/merge_routing_tests.rs"
  - "tests/merge_streaming_route_tests.rs"
covered_digest: "v4:sha256:53d20f1d90465a817c76a5806d0815198f862684c3404bdae775e7c71448db17"
behavior_unverified: 0
overrides_applied: 0
re_verification:
  previous_status: human_needed
  previous_score: 12/12
  gaps_closed:
    - "Human item (a) RESOLVED: pyo3 packaging repaired (python-source removed, addopts=[-v], pyo3 0.30 adaptation); extension rebuilt and importable; pytest tests/test_database_merge.py re-run by this verifier = 12 passed / 0 failed (MERGE-04 now behaviorally verified end-to-end on the Python surface)"
    - "Human item (b) RESOLVED: 03-SECURITY.md exists — frontmatter status verified, threats_open 0, asvs_level 1; 77/77 threat rows closed (gsd-security-auditor SECURED verdict, commit e92affb)"
    - "Human item (c) RESOLVED: 03-VALIDATION.md re-audited — status validated, nyquist_compliant true, BLOCKER-1 (DENSE-01) resolved, 7/7 requirements automated-covered; deferred-items.md re-triaged — 0 open (4 resolved, 3 closed, 2 deferred to Phase 4/follow-up, 1 waived)"
    - "Human item (d) RESOLVED: rustfmt drift cleared (commit 73d4b90; cargo fmt --all --check exit 0 re-run by this verifier); 03-REVIEW-DISPOSITION.md open 0 / total 17 — WR-07/IN-06/IN-07 are recorded DEFERRED dispositions, independently judged non-blocking by the security audit (all below block_on=high); owner acceptance timed out, conservative recorded decision is defer"
  gaps_remaining: []
  regressions: []
deferred:
  - truth: "CLI merge validation materializes whole inputs before the bounded merge runs"
    addressed_in: "Phase 4 (BENCH-03 peak memory)"
    evidence: >
      Re-confirmed at HEAD e92affb: src/cli/commands/merge.rs:165 loads
      reference_db (input[0]) in full and :177/:242/:396 materialize each
      remaining input via from_file_path in the validation loops, including
      under --use-prefix-cache. The merge CORE is bounded and both public
      surfaces call merge_databases_to_path (CLI :455, Python :1458), but
      end-to-end CLI peak is ~2x the largest input before the bounded merge
      starts. ROADMAP Phase 4 success criteria 1 and 3 require the benchmark
      harness to measure peak memory alongside wall-clock; BENCH-03 must
      measure end-to-end CLI peak including this pre-merge materialization.
  - truth: "WR-07: hashmap per-bucket reader is fail-OPEN on a damaged shard tail (streaming reader is fail-closed)"
    addressed_in: "Deferred per 03-REVIEW-DISPOSITION.md (recorded triage decision; no phase assigned)"
    evidence: >
      Re-confirmed at HEAD: prefix_cache_merge.rs:703
      `while offset + RECORD_SIZE <= buffer.len()` silently skips a damaged
      partial tail (<= 1 incomplete k-mer per damaged shard, corrupt input
      only). Recorded DEFERRED disposition (warning severity, below
      block_on=high); security audit judged it non-blocking. The asymmetry
      with the fail-closed streaming reader (:974-980,
      batch_reader_rejects_shard_truncated_at_eof green) is real; advisory
      follow-up hardening, not a phase gap.
  - truth: "IN-06: Drop close-failure warning names the parent temp dir instead of the failing subdir"
    addressed_in: "Deferred per 03-REVIEW-DISPOSITION.md (recorded triage decision; log accuracy only)"
    evidence: >
      Re-confirmed at HEAD: prefix_cache_merge.rs:1357-1363 logs shard_dir()
      AFTER the TempDir is taken, so the fallback parent path is named.
      Pre-existing, cosmetic; recorded DEFERRED disposition (info severity).
  - truth: "IN-07: atomic writer fsyncs the output file but not the parent directory after rename"
    addressed_in: "Deferred per 03-REVIEW-DISPOSITION.md (recorded triage decision; durability edge)"
    evidence: >
      Re-confirmed at HEAD: format.rs:1540 sync_all() on the file;
      tmp.persist() at :1545 renames without a parent-dir fsync.
      Crash-consistency edge consistent with the existing route, not a
      correctness gap for the phase goal; recorded DEFERRED disposition
      (info severity).
---

# Phase 03: Memory Safety — Verification Report (Re-verification after human-item resolution)

**Phase Goal:** Bounded-memory merge operations and dense k-mer storage for the common k ≤ 32 case
**Verified:** 2026-12-20T15:55:01Z
**Status:** passed
**Re-verification:** Yes — supersedes the 2026-12-20T12:54:26Z report (human_needed, 12/12). This pass re-verifies all 12 must-haves against HEAD `e92affb` (branch `dev`) and closes the four human-verification items with independently re-confirmed evidence (commits `5f72d8e` pyo3 repair, `73d4b90` fmt cleanup, `240a048`/`35d95af`/`cfc62b2` ledger triage, `ffc61a0` deps refresh, `e92affb` security artifact).
**Score:** 12/12 must-haves verified (8 core truths + 4 gap-closure truths; 0 failed, 0 behavior-unverified)

## Goal Achievement

**The phase goal is achieved and all prior human follow-ups are resolved.**
Every must-have was re-checked against the current code (not inherited from
SUMMARY claims), and every behavior-dependent truth has a passing behavioral
test from a run executed by THIS verifier:

- Full `cargo test` (run once, this pass): **598 passed / 0 failed / 3 ignored
  across 38 suites, exit 0** — exact match to the orchestrator's gate; the 3
  ignored are the intentional D-10 one-shot generators plus one doctest.
- `pytest tests/test_database_merge.py` (this pass, against the rebuilt
  extension): **12 passed / 0 failed, exit 0** — MERGE-04 is now behaviorally
  verified on the Python surface, not just wired.
- `cargo fmt --all --check`: **exit 0**. `cargo clippy --all-targets -- -D warnings`:
  **exit 0 on both crates** (root and pyo3, re-run by this verifier).
- Decision coverage gate: **6/6 CONTEXT.md decisions honored** (non-blocking).

The previous `human_needed` status came from four process/artifact items, all
since addressed by the orchestrator and re-confirmed here (table below). No
NEW human items arose: the three deferred review findings (WR-07/IN-06/IN-07)
are recorded, triaged DEFERRED dispositions in 03-REVIEW-DISPOSITION.md
(open 0 / total 17), independently judged non-blocking by the security audit
(all below `block_on=high`); owner acceptance was solicited and timed out, so
the conservative recorded decision is defer. They are carried as deferred
advisory items, not untriaged human work.

**Tree caveat (honesty note):** the working tree carries unrelated
uncommitted work (profile/smudgeplot modules, CLI args/lib/main edits, new
test binaries). Every Phase-03 source and test file is byte-identical to HEAD
(`git status --porcelain` clean on all phase paths), so the verdicts attach to
HEAD code; the 598-test count includes the unrelated additions, exactly as in
the orchestrator's gate.

## Resolution of the Four Previous Human Items

| Prev item | Resolution evidence (re-confirmed by this verifier at HEAD e92affb) |
|-----------|----------------------------------------------------------------------|
| (a) pyo3 packaging + rebuild + Python merge tests (WINDOWS #4/#5/#11) | `pyo3/pyproject.toml`: `python-source` intentionally absent (pure-Rust extension comment cites WINDOWS #4/#11), `module-name = "pyrustkmer"`, `addopts = ["-v"]` (coverage gate removed, WINDOWS #5). Installed extension importable (`pyrustkmer` exposes `PyDatabase`, built 2026-12-20 23:29 local). **This pass ran `pytest tests/test_database_merge.py` → 12 passed in 0.02s, exit 0.** Tests are value/behavior-level: exact decoded count maps, D-02 rejection with byte-level message assertions, budget-model-tracks-core assertion, streaming route proven by its chunk files, in-memory route never touches temp dir. pyo3 0.30 adaptation present (`Python::attach`, `Py<PyAny>`, `PyRef<LoadMode>`); clippy clean on pyo3. |
| (b) 03-SECURITY.md or waiver | File exists; frontmatter `status: verified`, `threats_open: 0`, `asvs_level: 1`. Register: **77/77 rows closed** (61 numbered threats + 16 per-plan T-03-SC rows); audit trail 2026-12-20 gsd-security-auditor + orchestrator spot-check; commit `e92affb`. |
| (c) Re-audit 03-VALIDATION.md + deferred-items.md | 03-VALIDATION.md: `status: validated`, `nyquist_compliant: true`, `validated: 2026-12-20`; BLOCKER-1 (DENSE-01) recorded RESOLVED by plan 03-06 (mutation-proven); 7/7 requirements automated-covered; records the 598/0/3 suite and 12-passed pytest. deferred-items.md: triage 2026-12-20 — **0 `status: open` entries** (4 resolved, 3 closed, 2 deferred → Phase 4/follow-up; triage table additionally waives item 2 as cosmetic). |
| (d) Triage WR-07/IN-06/IN-07 + rustfmt drift | **`cargo fmt --all --check` exit 0 re-run by this verifier** (drift cleared by `73d4b90`, formatting-only). 03-REVIEW-DISPOSITION.md frontmatter `open: 0`, `total: 17`; all 14 prior findings `fixed`, WR-07 (warning) / IN-06 (info) / IN-07 (info) recorded `deferred` with reasons. Security audit judged all three non-blocking (below `block_on=high`). Owner acceptance timed out → conservative recorded defer. Treated as triaged deferred decisions (advisory), not new human items. |

## Observable Truths

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| 1 | k ≤ 32 stored as u64, ~halving counting memory (DENSE-01) | ✓ VERIFIED | `CounterTable::Dense(DashMap<u64,u32>)` / `Wide(DashMap<u128,u32>)` (table.rs:37-42), single width-selection point in `new` (:162-166, `MAX_KMER_SIZE_IN_U64`=32, encoding.rs:13-14); live-variant `stored_key_bytes` (:188-193); `dense_counter_memory_usage_halved_for_k21` green in this pass's run (real 4M-entry VmRSS measurement, layout-pinned); prior independent ratio 0.5152, design unchanged; narrowing `debug_assert` guard tests green (rejects high bits on u64 path, silent on u128 path) |
| 2 | Streaming route is memory-bounded (MERGE-01) | ✓ VERIFIED | `merge_databases_streaming_to_path` (format.rs:1372-1462) reads 42-byte headers only, writes one entry at a time via `write_streaming_output_atomic`; `streaming_merge_peak_memory_is_bounded_by_chunk_not_dataset` (chunk-derived RSS budget, route proven before measuring) + `bounded_merge_completes_on_synthetic_over_budget_input` green this pass |
| 3 | Routes produce identical data | ✓ VERIFIED | `routes_agree_and_are_exact_at_count_two_million` and `..._sixteen_million` green this pass; plain `u32::from_le_bytes` reader (format.rs:381-389), endianness heuristic deleted, `kmer_entry_round_trips_counts_above_the_old_threshold` green |
| 4 | Temp shards cleaned on any exit incl. sweep (MERGE-03) | ✓ VERIFIED | `merge_cleanup_tests` 32/32 green this pass incl. `sweep_reclaims_stale_merge_prefix_chunk_and_refuses_symlinks`, `in_memory_route_still_sweeps_stale_orphans`, `merge_databases_sweeps_stale_orphans`; exactly ONE production sweep call site (format.rs:1180 in `merge_prologue`, both entry points); RAII subdir rand_bytes(8) (temp_lifecycle.rs:58/:114), 7-day TTL (:94); Drop delete branch removes shards + reports close errors (prefix_cache_merge.rs:1350-1364); sticky iterator termination after first error (streaming_merge.rs:467-472/:520-537, `iterator_emits_no_records_after_a_read_error` green) |
| 5 | u64/u128 counts + canonicalization match (DENSE-03) | ✓ VERIFIED | `dense_differential_tests` 6/6, `dense_proptest_tests` 3/3, `dense_merge_integration_tests` 3/3 green this pass on decoded maps; canonicalize-once uses `stored` for BOTH bucket and record (prefix_cache_merge.rs:298-318); lossless zero-extension back to u128 (table.rs:342-345/:377-384) |
| 6 | PyDatabase merge shares the CLI path (MERGE-04) | ✓ VERIFIED | CLI merge.rs:455 and pyo3/src/database.rs:1458 both call `merge_databases_to_path`; Python validates merge_mode against the same 3-value set (:1405) and reuses the CLI's `parse_memory_size` (:1417); **behavioral proof now present: pytest tests/test_database_merge.py 12 passed this pass** (default merge, boundary rejections, D-02 reject, budget-model parity, route data parity, streaming chunk-file proof) |
| 7 | .rkdb v2 byte-identity preserved (DENSE-02) | ✓ VERIFIED | `golden_sha256_tests` 5/5 green this pass incl. `golden_rkdb_sha256_unchanged_post_dense`, `dense_write_path_bytes_match_a_hand_built_reference` (independent oracle), `dense_k32_high_bytes_are_zero_on_disk`, `write_read_write_is_byte_idempotent`; 12 `golden_*_matches_manifest` green; `dense_merge_output_preserves_rkdb_v2_layout` green |
| 8 | 03-11 WR-04: failed buckets abort loudly AND shards stay recoverable (CR-03) | ✓ VERIFIED | `error_count > 0` → `preserve_on_failure = true` + loud Err naming the preserved subdir (prefix_cache_merge.rs:593-627); Drop keep branch (:1327-1348) `keep()`s the subdir; `failed_bucket_shards_survive_drop` green this pass; prior-pass public-API probes observed post-Drop survival (both empty-bucket and data-bucket variants), no partial output, success cleanup intact — code unchanged since (fmt-only edits) |
| 9 | Per-bucket streaming preserves input data on multi-batch shards (CR-01) | ✓ VERIFIED | `read_batch_from_file_sync` (prefix_cache_merge.rs:919-983): persistent buffer, no `data.clear()`, floor-to-record drain, tail carried, fail-closed on mid-record EOF, read errors propagate (Interrupted-only retry); `batch_reader_carries_partial_tail_across_batches` + `batch_reader_rejects_shard_truncated_at_eof` green this pass; prior-pass 300k-record conservation probe exact on all three routes |
| 10 | Mixed-canonical output canonicalized with truthful label (CR-02) | ✓ VERIFIED | Canonicalize ONCE, `stored` used for bucket prefix (:304) AND written record (:317); `prefix_cache_mixed_canonical_merge_stores_canonical_and_collapses_orientations` green this pass; prior-pass probe: (S,3)+(RC(S),4) → 1 record (canonical(S),7), canonical=true on auto/streaming/memory |
| 11 | Streaming validates cross-input compatibility before merging (WR-01) | ✓ VERIFIED | Shared `validate_headers_strict` (format.rs:758-855) called at :1400 BEFORE `ExternalMerger::new`/`sort_database`; `streaming_route_rejects_k_size_mismatch_with_memory_route_message` + `..._mixed_canonical_...` green this pass (byte-identical messages to memory route, no artifacts) |
| 12 | Failed streaming merge never leaves a valid-looking destination (WR-02) | ✓ VERIFIED | `write_streaming_output_atomic` (format.rs:1491-1553): same-dir temp, one-entry writes, header rewrite, `sync_all`, atomic `persist` — destination touched only on success; `atomic_writer_preserves_destination_on_mid_merge_error` + `atomic_writer_creates_no_destination_on_error_when_absent` + `atomic_writer_success_is_readable_and_exact` green this pass; prior-pass RLIMIT_FSIZE probe byte-preserved a sentinel destination |

**Score:** 12/12 truths verified (0 present, behavior-unverified). Every
behavior-dependent truth (cleanup/preservation invariants 4/8/9, ordering
invariant 11, failure-path invariant 12, runtime memory bounds 1/2) has a
passing behavioral test executed by this verifier.

## Regression Evidence (run by this verifier, this pass)

- `cargo test` (repo root, run ONCE): **exit 0, 598 passed / 0 failed /
  3 ignored, 38 result lines**. Per-binary phase results: lib 259p/0f;
  dense_differential 6p; dense_memory 3p; dense_merge_integration 3p;
  dense_proptest 3p; golden_sha256 5p; golden_tests 34p; merge_bounded_memory
  26p; merge_cleanup 32p; merge_route_parity 5p; merge_routing 33p;
  merge_streaming_route 26p. The 3 ignored: `generate_golden_fixtures`,
  `capture_parallel_count_baseline` (D-10 one-shots) + one doctest.
- `cargo clippy --all-targets -- -D warnings`: exit 0 (root, cached) and
  exit 0 (pyo3, re-checked this pass).
- `cargo fmt --all --check`: exit 0 (drift cleared by 73d4b90).
- `pytest tests/test_database_merge.py` (pyo3 dir, rustkmer-venv): 12 passed, exit 0.
- `check decision-coverage-verify`: 6/6 decisions honored, non-blocking.
- All phase source/test files byte-identical to HEAD e92affb (`git status`
  clean on those paths); unrelated uncommitted work excluded from scope.

## Required Artifacts (manual Levels 1–3; gate verbs parse 0 structured items on these plans)

| Artifact | Expected | Status | Details |
|----------|----------|--------|---------|
| `src/database/format.rs` | header-only estimator, shared route resolver, strict validator, atomic streaming writer, fail-closed None arm, plain LE reader | ✓ present/substantive/wired | :514-537 read_header_of; :908 estimate_total_kmers; :1197-1336 resolve_merge_route (saturating fold, D-02 reject, hard route); :758-855 validate_headers_strict; :1491-1553 atomic writer; :1790-1798 fail-closed None arm; :381-389 plain LE |
| `src/database/prefix_cache_merge.rs` | canonicalize-once bucketing, loud bucket-failure Err + preservation, tail-carry batch reader, Drop keep/delete | ✓ present/substantive/wired | :298-318, :593-627, :919-983, :1321-1366; WR-07 fail-open hashmap tail :703 remains (recorded deferral) |
| `src/database/streaming_merge.rs` | sticky termination after first error | ✓ present/substantive/wired | :467-472 guard + :520-537 error branch; unit test green |
| `src/database/temp_lifecycle.rs` | RAII process-unique subdir + 7-day TTL sweep, symlink refusal | ✓ present/substantive/wired | :58 rand 8 bytes, :94 TTL, :145 sweep, :184/:237 symlink refusal; sweep tests green |
| `src/hash/table.rs` | Dense/Wide concrete maps, single width choice, live accessor, narrowing guard, zero-extension | ✓ present/substantive/wired | :37-42, :162-166, :188-193, :223-231, :342-345; halving + guard tests green |
| `src/cli/commands/merge.rs` | CLI points at bounded core; parse_memory_size shared | ✓ present/substantive/wired | :455 merge_databases_to_path; :483 parse_memory_size; pre-merge validation materialization :165/:177/:242/:396 (deferred to Phase 4) |
| `pyo3/src/database.rs` + `pyo3/pyproject.toml` | Python kwargs → MergeConfig → bounded core; packaging repaired | ✓ present/substantive/wired | :1373 signature, :1405 mode validation, :1417 parse_memory_size reuse, :1434-1437 config, :1458 core call; python-source absent, addopts=[-v]; pytest 12 passed |
| Phase test binaries (11 files) | discriminating gates for all 7 requirements | ✓ present/substantive/wired | all green in this pass's single full run; non-vacuity anchors intact (route-proving RSS test, chunk-file streaming proof, hand-built golden reference) |

## Key Link Verification

| From | To | Via | Status | Details |
|------|----|-----|--------|---------|
| CLI `execute_merge` | bounded core | `merge_databases_to_path` (merge.rs:455) | ✓ WIRED | same entry as Python |
| Python `PyDatabase.merge` | bounded core | `merge_databases_to_path` (database.rs:1458) | ✓ WIRED | config from defaults + kwargs; CLI's parse_memory_size reused; behaviorally exercised (12 pytest) |
| both public entry points | orphan sweep + empty-input guard | `merge_prologue` (format.rs:1120/:1159-1186) | ✓ WIRED | single production sweep site :1180 |
| bucket error tally | Drop preservation | `preserve_on_failure` (:618 → :1327) | ✓ WIRED | `failed_bucket_shards_survive_drop` green |
| streaming to-path | destination | temp + `persist` rename (:1502-1551) | ✓ WIRED | atomic-writer test trio green |
| strict validator | streaming route | `validate_headers_strict` call at :1400 before merge work | ✓ WIRED | rejection-parity tests green |
| canonical normalization | bucket + record | `stored` used for both (:298-318) | ✓ WIRED | mixed-canonical collapse test green |
| width selection | memory observation | `stored_key_bytes` reads live variant (:188-193) | ✓ WIRED | mutation-discriminating halving test green |

## Data-Flow Trace (Level 4)

| Artifact | Data Variable | Source | Produces Real Data | Status |
|----------|---------------|--------|--------------------|--------|
| per-bucket streaming | shard records → merged bucket file | multi-batch shards (>4 MB), mid-record boundary | tail-carry + fail-closed EOF tests green; prior 300k conservation probe exact | ✓ |
| mixed-canonical merge | (S,3)+(RC(S),4) | canonical + raw DBs | 1 canonical record count 7 (test + prior probe) | ✓ |
| atomic streaming writer | records → destination | 3-input merges under injected mid-output failure | success output readable/exact; failure leaves destination untouched/absent (tests green) | ✓ |
| failed-bucket recovery | shard files | planted failing bucket | files observable after public Err + Drop (test green; prior probe byte-verified) | ✓ |
| dense counter | 4M entries | KmerCounter k21 vs k64 | real VmRSS ratio < 1.0 (test green; prior measurement 0.5152) | ✓ |
| Python merge | kwargs → MergeConfig → core | two fixture DBs | exact decoded count maps on both routes; D-02 message bytes pinned (12 pytest green) | ✓ |

## Behavioral Spot-Checks

| Behavior | Command | Result | Status |
|----------|---------|--------|--------|
| Full regression gate (run once) | `cargo test` | exit 0; 598 passed / 0 failed / 3 ignored, 38 suites | ✓ PASS |
| MERGE-04 Python end-to-end | `cd pyo3 && ~/.cache/rustkmer-venv/bin/python -m pytest tests/test_database_merge.py -q` | 12 passed in 0.02s, exit 0 | ✓ PASS |
| fmt gate | `cargo fmt --all --check` | exit 0 | ✓ PASS |
| clippy gate (both crates) | `cargo clippy --all-targets -- -D warnings` (root + pyo3) | exit 0 / exit 0 | ✓ PASS |
| CR-01 tail carry / fail-closed | in-suite: `batch_reader_carries_partial_tail_across_batches`, `batch_reader_rejects_shard_truncated_at_eof` | ok / ok | ✓ PASS |
| CR-03 post-Drop preservation | in-suite: `failed_bucket_shards_survive_drop` | ok | ✓ PASS |
| WR-02 destination preservation | in-suite: `atomic_writer_preserves_destination_on_mid_merge_error` (+ absent/success variants) | ok | ✓ PASS |
| DENSE-01 halving | in-suite: `dense_counter_memory_usage_halved_for_k21` | ok | ✓ PASS |
| MERGE-01 RSS bound | in-suite: `streaming_merge_peak_memory_is_bounded_by_chunk_not_dataset` | ok | ✓ PASS |

## Probe Execution

N/A — no conventional `scripts/*/tests/probe-*.sh` probes exist and no PLAN
declares probe scripts. The prior pass's ad-hoc public-API probe crate
(scratch) established the CR-01/02/03 and WR-01/02 reproductions; the
underlying code is unchanged since (fmt-only edits), and every corresponding
gate test re-ran green in this pass's suite.

## Requirements Coverage

| Requirement | Source Plans | Description | Status | Evidence |
|-------------|--------------|-------------|--------|----------|
| MERGE-01 | 03-01/04/07/09/10/11/12 | Streaming default, no OOM | ✓ SATISFIED | Bounded to-path writer; chunk-derived RSS witness green; CR-01 conservation closed. CLI pre-merge materialization deferred to Phase 4 (end-to-end peak) |
| MERGE-02 | 03-01/04/07/09/10 | Budget admission control | ✓ SATISFIED | Header-only saturating estimator; 96 B/k-mer in-memory model; hard route + D-02 reject tests green (`merge_over_budget_hard_routes_to_streaming`, `model_change_routes_a_budget_the_old_model_admitted_to_streaming`); Python D-02 reject pytest green |
| MERGE-03 | 03-02/09/11/14/16 | RAII cleanup + sweep | ✓ SATISFIED | 32 cleanup tests green; single sweep site in merge_prologue; preserve-on-failure scoped to bucket recovery with success cleanup intact; WR-05 fail-closed None arm |
| MERGE-04 | 03-05/10/15 | Python parity | ✓ SATISFIED | Same core entry + config grammar on both surfaces; **12 pytest passed this pass** (behavioral, not just wiring) |
| DENSE-01 | 03-03/06 | u64 storage, ~halved memory | ✓ SATISFIED | Concrete Dense/Wide maps; live-variant accessor; VmRSS halving test green; prior ratio 0.5152; mutation-discriminating guards |
| DENSE-02 | 03-03/04/06/07/08 | .rkdb v2 byte identity | ✓ SATISFIED | Golden sha256 + hand-built write-path reference + 12 manifest tests + layout test green; 03-08 RED/mutation evidence on file |
| DENSE-03 | 03-03/04/06/13 | Canonicalization/count correctness | ✓ SATISFIED | Differential/proptest/integration green on decoded maps; mixed-canonical collapse test green |

No orphaned requirements: REQUIREMENTS.md maps exactly these 7 IDs to Phase 3
and all appear in plan `requirements` fields. (Ledger note: REQUIREMENTS.md's
status column still reads "Gaps Found" from the earlier round — orchestrator
bookkeeping to refresh after this passed verdict; not a phase artifact gap.)

## Test Quality Audit

| Test File | Linked Req | Active | Skipped | Circular | Assertion Level | Verdict |
|-----------|-----------|--------|---------|----------|-----------------|---------|
| tests/merge_routing_tests.rs | MERGE-01/02 | 33 | 0 (2 `#[ignore]` grep hits are doc prose) | no | value (exact rejection messages, route outcomes) | PASS |
| tests/merge_bounded_memory_tests.rs | MERGE-01/02 | 26 | 0 | no | behavioral (route-proven RSS budget) | PASS |
| tests/merge_cleanup_tests.rs | MERGE-03 | 32 | 0 | no | behavioral (post-Drop/sweep filesystem state, symlink refusal) | PASS |
| tests/merge_streaming_route_tests.rs | MERGE-01/03, WR-01/02 | 26 | 0 | no | behavioral (rejection parity, destination preservation) | PASS |
| tests/merge_route_parity_tests.rs | MERGE-01, DENSE-02 | 5 | 0 | no | value (exact multiset equality at 2M/16M) | PASS |
| tests/dense_memory_tests.rs | DENSE-01 | 3 | 0 | no | behavioral (real VmRSS ratio + layout pin) | PASS |
| tests/dense_differential_tests.rs / dense_proptest_tests.rs / dense_merge_integration_tests.rs | DENSE-03 | 6/3/3 | 0 | no (u128 path is the pre-existing reference the requirement names) | value (decoded-map equality) | PASS |
| tests/golden_sha256_tests.rs / golden_tests.rs | DENSE-02 | 5/34 | 0 real (D-10 generator intentionally ignored, not a requirement proof) | no — write-path differential uses a HAND-BUILT reference; manifest fixtures pre-date the dense change (03-08 RED evidence) | value (sha256 / byte equality) | PASS |
| pyo3/tests/test_database_merge.py | MERGE-04 | 12 | 0 | no (budget model parsed from the core's own rejection message AND cross-checked against fixture k-mer counts) | behavioral (exact count maps, route proof via chunk files) | PASS |

**Disabled tests on requirements:** 0. **Circular patterns detected:** 0.
**Insufficient assertions:** 0.

## Decision Coverage

All trackable CONTEXT.md decisions are honored by shipped artifacts:
**6/6 honored**, 0 not_honored (gate `check.decision-coverage-verify`,
non-blocking).

## Anti-Patterns Found

| File | Line | Pattern | Severity | Impact |
|------|------|---------|----------|--------|
| src/database/format.rs | 2478 | `b"XXXX"` | ℹ️ Info | Legitimate corrupt-magic test fixture, not a debt marker |
| tests/merge_routing_tests.rs | 510 | `b"XXXX"` | ℹ️ Info | Same — corrupt-magic fixture |

No TBD/FIXME/XXX debt markers, no TODO/HACK/PLACEHOLDER, no
`unimplemented!`/`todo!`, no stubs in any phase-modified file.

## Deferred Items

| # | Item | Addressed In | Evidence |
|---|------|-------------|----------|
| 1 | CLI pre-merge validation materializes inputs (end-to-end peak ~2x largest input) | Phase 4 (BENCH-03) | merge.rs:165/:177/:242/:396 still load full DBs; core merge bounded; ROADMAP Phase 4 SC 1/3 require peak-memory measurement |
| 2 | WR-07 hashmap per-bucket fail-open damaged tail | Recorded DEFERRED disposition (triaged; advisory follow-up hardening) | prefix_cache_merge.rs:703 confirmed unchanged; ≤1 k-mer per damaged shard, corrupt input only; security audit non-blocking |
| 3 | IN-06 Drop close-failure log names parent dir | Recorded DEFERRED disposition (log accuracy only) | prefix_cache_merge.rs:1357-1363 |
| 4 | IN-07 no parent-dir fsync after rename | Recorded DEFERRED disposition (durability edge) | format.rs:1540 file fsync only; :1545 persist |

Deferred items are informational and do not affect the status. Items 2–4 are
triaged deferred decisions (owner acceptance solicited, timed out;
conservative recorded defer), NOT untriaged human items.

## Advisory (New Scope, Unevidenced)

None. WR-07/IN-06/IN-07 are evidenced, recorded, triaged deferrals (see
Deferred Items) — advisory follow-up hardening only, not new-scope unevidenced
findings. No other new-scope concerns arose in this pass.

## Human Verification

None remaining. All four previous human items are resolved with independently
re-confirmed evidence (see resolution table). The phase's CLI/Python surfaces
are fully exercised programmatically (598-test Rust suite + 12-test Python
contract suite, both run by this verifier); no visual, real-time, or
external-service behavior is left unexercised, and no truth is
present-but-behavior-unverified.

## Gaps Summary

No gaps. All 12 must-haves verified with behavioral evidence at HEAD e92affb;
all six ROADMAP success criteria hold; all seven requirements satisfied; no
regressions across phases 01/02 suites; fmt/clippy gates clean on both crates;
security/validation/disposition ledgers closed. The only carried items are
the four recorded deferrals above (Phase 4 benchmark scope + three triaged
non-blocking hardening deferrals).

**Recommended next steps:** accept the phase as passed; proceed to Phase 4
(BENCH-03 must measure end-to-end CLI peak memory including the deferred
pre-merge materialization); refresh REQUIREMENTS.md status column; optionally
schedule the WR-07/IN-06/IN-07 hardening follow-ups.

---

_Verified: 2026-12-20T15:55:01Z_
_Verifier: Hermes (gsd-verifier)_
