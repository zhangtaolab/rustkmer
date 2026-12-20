---
phase: 03-memory-safety
verified: 2026-12-20T12:54:26Z
status: human_needed
score: 12/12 must-haves verified
covered_files:
  - ".planning/REQUIREMENTS.md"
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
  - ".planning/phases/03-memory-safety/03-08-mutation-evidence.md"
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
  - ".planning/phases/03-memory-safety/03-CONTEXT.md"
  - ".planning/phases/03-memory-safety/03-REVIEW-DISPOSITION.md"
  - ".planning/phases/03-memory-safety/03-REVIEW.md"
  - ".planning/phases/03-memory-safety/03-VALIDATION.md"
  - ".planning/phases/03-memory-safety/deferred-items.md"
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
covered_digest: "v4:sha256:84acea528a36d1c310b32de7ff5c117e3266aaf7212e2bbd6d9ccba1ed2d2065"
behavior_unverified: 0
overrides_applied: 0
re_verification:
  previous_status: gaps_found
  previous_score: 7/8
  gaps_closed:
    - "03-11 WR-04 closure: a failed prefix bucket aborts the merge loudly AND its shards remain on disk for recovery (CR-03)"
    - "Prefix-cache per-bucket streaming merge preserves the input data (any shard larger than one ~4 MB batch) (CR-01)"
    - "Mixed-canonical prefix-cache merge output is correctly canonicalized and its canonical label is truthful (CR-02)"
    - "Streaming route validates cross-input compatibility (k size / canonical) before merging (WR-01)"
    - "A failed streaming to-path merge does not leave a destination that reads as a valid database (WR-02)"
  gaps_remaining: []
  regressions: []
deferred:
  - truth: "CLI merge validation materializes whole inputs before the bounded merge runs"
    addressed_in: "Phase 4 (BENCH-03 peak memory)"
    evidence: >
      Still true at HEAD: src/cli/commands/merge.rs:165 loads reference_db
      (input[0]) in full and :177/:242 materialize each remaining input via
      from_file_path in the validation loops, including under
      --use-prefix-cache. The merge CORE is bounded and both public surfaces
      call merge_databases_to_path (CLI :455, Python :1457), but end-to-end
      CLI peak is ~2x the largest input before the bounded merge starts.
      Carried from the previous verification; Phase 4 benchmarking must
      measure end-to-end peak.
  - truth: "WR-07: hashmap per-bucket reader is fail-OPEN on a damaged shard tail (streaming reader is fail-closed)"
    addressed_in: "Deferred per 03-REVIEW-DISPOSITION.md (no phase assigned; triage before ship)"
    evidence: >
      Confirmed still present at HEAD: prefix_cache_merge.rs:703
      `while offset + RECORD_SIZE <= buffer.len()` silently skips a damaged
      partial tail (<= 1 incomplete k-mer per damaged shard, corrupt input
      only). The disposition defers it as non-blocking; the asymmetry with
      the now fail-closed streaming reader (batch_reader_rejects_shard_truncated_at_eof)
      is real and should be closed or explicitly waived.
  - truth: "IN-06: Drop close-failure warning names the parent temp dir instead of the failing subdir"
    addressed_in: "Deferred per 03-REVIEW-DISPOSITION.md (log accuracy only)"
    evidence: >
      Confirmed at HEAD: prefix_cache_merge.rs:1358-1362 logs shard_dir()
      AFTER the TempDir is taken, so the fallback parent path is named.
      Pre-existing, cosmetic.
  - truth: "IN-07: atomic writer fsyncs the output file but not the parent directory after rename"
    addressed_in: "Deferred per 03-REVIEW-DISPOSITION.md (durability edge)"
    evidence: >
      Confirmed at HEAD: format.rs:1546 sync_all() on the file; tmp.persist()
      at :1551 renames without a parent-dir fsync. Crash-consistency edge,
      not a correctness gap for the phase goal.
human_verification:
  - test: "Fix pyo3 packaging (WINDOWS.md #4/#5/#11), rebuild the extension, and run pyo3/tests/test_database_merge.py against it"
    expected: >
      maturin develop/build succeeds; pytest tests/test_database_merge.py
      -o addopts="" passes (11 tests at the 2026-10-07 audit), confirming
      MERGE-04 end-to-end on the Python surface (kwargs -> MergeConfig ->
      merge_databases_to_path, budget model, streaming proof).
    why_human: >
      MERGE-04 parity is verified at code level (both surfaces call
      merge_databases_to_path with the same MergeConfig; Python reuses the
      CLI's parse_memory_size and validates merge_mode) and the shared core
      is behaviorally exercised by the Rust suite, but the Python behavioral
      tests cannot execute against the current build: python-source='.'
      with module-name='pyrustkmer' while pyo3/pyrustkmer/ has never existed
      (maturin refuses), and addopts forces --cov-fail-under=80 against a
      compiled extension (structurally 0%). Packaging repair is a decision
      outside this verification's no-source-modification scope.
  - test: "Produce 03-SECURITY.md or record an explicit waiver"
    expected: >
      A phase security artifact exists (threat model coverage for the merge
      surface: hostile headers, damaged shards, temp-file races, RLIMIT/
      disk-exhaustion paths) or a recorded waiver accepted by the owner.
    why_human: >
      .planning/config.json:46 security_enforcement=true but the phase
      directory contains no 03-SECURITY.md. Whether the phase's threat
      mitigations (T-03-xx in the plans) suffice for ship is a human
      risk decision; the verifier cannot waive a security gate.
  - test: "Re-audit and refresh 03-VALIDATION.md and deferred-items.md"
    expected: >
      VALIDATION.md's BLOCKER-1 (DENSE-01) is re-audited against the shipped
      CounterTable::Dense/Wide design and closed; the per-requirement map,
      sampling gates and sign-off match the post-gap-closure code;
      nyquist_compliant is re-evaluated. deferred-items.md entries already
      fixed (clippy gate, fixed-name temp output, fail-open bucket tally,
      BLOCKER-1) are marked closed with evidence.
    why_human: >
      Both documents are stale: VALIDATION.md is audited 2026-10-07 and
      still records BLOCKER-1 as ESCALATED with DENSE-01 PARTIAL, although
      the previous verification independently re-measured the ratio (0.5152)
      and this pass confirms the fix in code and tests. deferred-items.md
      still lists as open several items the gap-closure work demonstrably
      fixed. Updating the Nyquist sign-off is an audit decision, not a
      code check.
  - test: "Triage the deferred review items (WR-07/IN-06/IN-07) and the rustfmt drift before ship"
    expected: >
      Each deferred item is fixed, scheduled, or explicitly waived.
      rustfmt drift is cleared: prefix_cache_merge.rs has 4 drift hunks
      (introduced by b4855c46, the 03-11 round; e.g. the buckets_seen
      line-wrap at :1016), plus the pre-existing count.rs /
      parallel_count_tests.rs drift already tracked in deferred-items.md.
      cargo fmt --all --check (Phase 1 CI gate) passes.
    why_human: >
      The disposition defers WR-07/IN-06/IN-07 without assigning a phase;
      accepting that deferral is an owner decision. The fmt drift is
      deterministic but cosmetic and outside the must-have set; fixing it
      would modify source, which this verification is not permitted to do.
---

# Phase 03: Memory Safety — Verification Report (Re-verification after gap closure)

**Phase Goal:** Bounded-memory merge operations and dense k-mer storage for the common k ≤ 32 case
**Verified:** 2026-12-20T12:54:26Z
**Status:** human_needed
**Re-verification:** Yes — supersedes the 2026-12-20T08:56:38Z report (gaps_found, 7/8). This pass covers gap-closure plans 03-12..03-16 (commits through 3183ad5), the post-execution review (03-REVIEW.md, commit 1328755) and its disposition (commit 3703706 = HEAD).
**Score:** 12/12 must-haves verified (8 core truths + 4 additional gap truths; 0 failed, 0 behavior-unverified)

## Goal Achievement

**The phase goal is achieved in the current tree.** All five gaps from the
previous verification (CR-01, CR-02, CR-03, WR-01, WR-02) are closed, and I
reproduced each closure independently through the public API — not inherited
from the review or the summaries. The seven previously-verified truths show
no regression. The full Rust suite is green (598 passed / 0 failed /
3 ignored, exit 0) and clippy `-D warnings` is clean.

The status is `human_needed`, not `passed`, because four phase-level
follow-ups remain that are human/process decisions rather than code gaps:
Python behavioral execution of MERGE-04 is blocked by pre-existing pyo3
packaging defects; `security_enforcement=true` with no 03-SECURITY.md;
03-VALIDATION.md / deferred-items.md are stale; and the disposition's three
deferred items (WR-07/IN-06/IN-07) plus rustfmt drift need owner triage
before ship. None of these falsifies a must-have.

**Tree caveat (honesty note):** the working tree carries unrelated
uncommitted work (new profile/smudgeplot modules and 18 untracked test
binaries, ~106 of the 598 tests). Every phase-03 source and test file is
byte-identical to HEAD (`git status` clean on those paths), so the phase
verdicts attach to HEAD code; the suite count simply includes the unrelated
additions. HEAD ancestry of b82a228 (review base), 3183ad5, 1328755 and
2826254 was confirmed.

## Re-verification of the Previous Gaps (all 5 closed)

| Prev gap | Claim | Closure evidence (this pass, independent) |
|----------|-------|-------------------------------------------|
| CR-01 (failed) | Per-bucket streaming discards the partial-record tail between ~4 MB batches; 99,706/300,000 k-mers lost while reporting success | `read_batch_from_file_sync` (prefix_cache_merge.rs:919-990) now carries the tail (`hit_eof`/floor-to-record logic, no `data.clear()`) and rejects a damaged EOF tail fail-closed. Probe: 300,000 distinct 21-mers pinned to one bucket (two 6,000,000 B shards > 4 MB batch, boundary mid-record): streaming output **300,000 records / 300,000 unique / sum_counts 600,000**, exact multiset equality with the memory control AND the top-level streaming route. Gate tests `batch_reader_carries_partial_tail_across_batches` + `batch_reader_rejects_shard_truncated_at_eof` green. |
| CR-02 (failed) | Mixed-canonical prefix-cache merge writes raw k-mers under a canonical=true header; orientations stay split | `split_files_by_prefix` (prefix_cache_merge.rs:283-304) canonicalizes ONCE and uses the value for BOTH bucket and written record. Probe: canonical DB (S,3) + raw DB (RC(S),4) → **1 record (canonical(S), 7), header canonical=true**, on per-bucket auto, streaming AND memory modes. Gate test `prefix_cache_mixed_canonical_merge_stores_canonical_and_collapses_orientations` green. |
| CR-03 (failed, truth 8) | Failed-bucket shards promised "for recovery" are deleted by Drop on every public path | `preserve_on_failure` set at prefix_cache_merge.rs:618 when the bucket tally errors; `impl Drop` (:1328) consults it and `keep()`s the subdir. Probe (public `merge_databases_to_path`, merger dropped inside before inspection): planted failing bucket → loud Err naming the preserved subdir; **subdir + failed-bucket shard survive Drop**; successful bucket's data recoverable in `ext_sort_CCCC_merged.tmp` (100,000 records, all count 2 verified byte-level); no partial output. Second probe variant truncates a DATA shard mid-record: the failed bucket's input shards survive post-Drop (file_000 intact 2 MB, file_001 at the damaged 1,000,010 B). Control: success still cleans up fully. Gate test `failed_bucket_shards_survive_drop` green. |
| WR-01 (partial) | Streaming route performs no cross-input validation; memory route does | Shared `validate_headers_strict` (format.rs:759-830) called by the streaming to-path route before any merge work. Probe: k21+k31 and canonical-mismatch pairs → streaming returns Err with **byte-identical messages** to the memory route ("Database 2 has k-mer size 31, expected 21" / "Database 2 has canonical mode true, expected false"); no output file, no temp artifacts left. Gate tests `streaming_route_rejects_k_size_mismatch_with_memory_route_message` + `..._mixed_canonical_...` green. |
| WR-02 (partial) | Streaming to-path truncates the destination up front; a mid-merge failure leaves a partial file that reads as a valid empty database | `write_streaming_output_atomic` (format.rs:1497-1559): temp file in the destination dir, one-entry-at-a-time write, header rewrite, `sync_all`, atomic `persist` rename — the destination is touched only on success. Probe (RLIMIT_FSIZE=4096, SIGXFSZ ignored, output 9042 B): merge fails EFBIG (os error 27); **pre-existing 200-byte sentinel destination preserved byte-for-byte**, no temp residue; absent destination stays absent. Gate tests `atomic_writer_preserves_destination_on_mid_merge_error` + `atomic_writer_creates_no_destination_on_error_when_absent` + `incompatible_streaming_merge_preserves_destination_and_leaves_no_temp` green. |

## Regression Check on the 7 Previously-Verified Truths

| Truth | Regression evidence (this pass) |
|-------|----------------------------------|
| DENSE-01 u64 storage ~halved | `CounterTable::Dense(DashMap<u64,u32>)` / `Wide(DashMap<u128,u32>)` (table.rs:37-43), chosen once in `new` (:163/:165); `stored_key_bytes()` (:188) reads the LIVE variant; `src/hash/key.rs` still deleted. `dense_counter_memory_usage_halved_for_k21` + `dense_narrowing_*` guards green. Prior pass independently measured RSS ratio 0.5152 at 4M entries; design unchanged since. |
| MERGE-01 bounded streaming | `merge_databases_streaming_to_path` reads headers only, writes one entry at a time; `streaming_merge_peak_memory_is_bounded_by_chunk_not_dataset` (chunk-derived RSS budget, route proven before measuring) green; `bounded_merge_completes_on_synthetic_over_budget_input` green. |
| Route parity / plain LE | `routes_agree_and_are_exact_at_count_two_million` and `..._sixteen_million` green; probe confirms exact multiset equality across per-bucket streaming, per-bucket memory and top-level streaming on 300k records. |
| MERGE-03 cleanup + sweep | `merge_cleanup_tests` green incl. `sweep_reclaims_stale_merge_prefix_chunk_and_refuses_symlinks`, `in_memory_route_still_sweeps_stale_orphans`, `merge_databases_sweeps_stale_orphans`; CR-03 control probe confirms success-path Drop cleanup; WR-06 sticky-termination guard (streaming_merge.rs:455-472, :520-537) keeps the iterator finished after an error. |
| DENSE-03 canonicalization/count correctness | `dense_differential_tests`, `dense_proptest_tests`, `dense_merge_integration_tests` green on decoded maps; CR-02 probe adds merge-surface canonical correctness. |
| MERGE-04 Python parity (wiring) | CLI merge.rs:455 and pyo3/src/database.rs:1457 both call `merge_databases_to_path`; Python validates merge_mode against the same 3-value set and reuses the CLI's `parse_memory_size` (database.rs:1404-1423). Behavioral Python execution remains a human item (packaging). |
| DENSE-02 .rkdb v2 byte identity | `golden_rkdb_sha256_unchanged_post_dense` + all 12 `golden_*_matches_manifest` tests green; `dense_merge_output_preserves_rkdb_v2_layout` green. |

## Per-Requirement Verdicts

| Requirement | Verdict | Basis |
|-------------|---------|-------|
| MERGE-01 (streaming default, no OOM) | **PASS** | Bounded to-path writer; chunk-derived RSS witness; CR-01 corruption closed (conservation exact on multi-batch shards). CLI pre-merge materialization remains deferred to Phase 4 (end-to-end peak). |
| MERGE-02 (admission control) | **PASS** | Header-only saturating estimator; 96 B/k-mer per-route model; hard route + D-02 reject reproduced by probe (1 KB budget vs 57.6 MB estimate → loud rejection naming streaming alternative); `merge_over_budget_hard_routes_to_streaming` + `model_change_routes_a_budget_the_old_model_admitted_to_streaming` green. |
| MERGE-03 (RAII cleanup + sweep) | **PASS** | Cleanup tests green; single sweep site in `merge_prologue`; preserve-on-failure scoped to bucket-failure recovery with success cleanup intact (probe control); WR-05 fail-closed None arm (format.rs:1796-1803) removes the flat fixed-name fallback. |
| MERGE-04 (Python parity) | **PASS (code-level)** | Same core entry point + same config grammar on both surfaces; core behavior exercised by the Rust suite and probes. Python end-to-end execution blocked by packaging → human item. WR-01 closure now protects the Python surface too (it calls the validating core entry). |
| DENSE-01 (u64, ~halved memory) | **PASS** | Concrete-map enum design; live-variant accessor; ratio 0.5152 (prior independent measurement, design unchanged); mutation-discriminating tests green. |
| DENSE-02 (.rkdb v2 byte identity) | **PASS** | Golden sha256 + manifest + layout tests green; 03-08 RED evidence on file. |
| DENSE-03 (canonicalization correctness) | **PASS** | Differential/proptest/integration green; CR-02 merge-surface collapse independently reproduced. |

## Observable Truths

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| 1 | k ≤ 32 stored as u64, ~halving counting memory (DENSE-01) | ✓ VERIFIED | Dense/Wide concrete maps; live `stored_key_bytes` 8 vs 16; ratio 0.5152 (prior pass); halving test green |
| 2 | Streaming route is memory-bounded (MERGE-01) | ✓ VERIFIED | O(chunk) to-path writer; chunk-derived RSS bound test green |
| 3 | Routes produce identical data | ✓ VERIFIED | Probe: exact multiset equality across 3 routes at 300k records; parity tests at 2M/16M green |
| 4 | Temp shards cleaned on any exit incl. sweep (MERGE-03) | ✓ VERIFIED | Cleanup/sweep tests green; probe control: success leaves zero temp entries |
| 5 | u64/u128 counts + canonicalization match (DENSE-03) | ✓ VERIFIED | Differential + proptest green on decoded maps |
| 6 | PyDatabase merge shares the CLI path (MERGE-04) | ✓ VERIFIED | Both surfaces call merge_databases_to_path with the same config grammar; Python execution pending (human item) |
| 7 | .rkdb v2 byte-identity preserved (DENSE-02) | ✓ VERIFIED | Golden sha256 + manifest + layout tests green |
| 8 | 03-11 WR-04: failed buckets abort loudly AND shards stay recoverable (CR-03) | ✓ VERIFIED | Probe: loud Err + failed-bucket shards survive Drop (both empty-bucket and data-bucket variants); no partial output; success cleanup intact |
| 9 | Per-bucket streaming preserves input data on multi-batch shards (CR-01) | ✓ VERIFIED | Probe: 300,000/300,000/600,000 exact; tail-carry + fail-closed EOF tests green |
| 10 | Mixed-canonical output canonicalized with truthful label (CR-02) | ✓ VERIFIED | Probe: 1 record (canon,7), canonical=true, on auto/streaming/memory |
| 11 | Streaming validates cross-input compatibility before merging (WR-01) | ✓ VERIFIED | Probe: byte-identical rejection messages to memory route; no artifacts |
| 12 | Failed streaming merge never leaves a valid-looking destination (WR-02) | ✓ VERIFIED | Probe: EFBIG mid-output; sentinel destination byte-preserved; absent stays absent; atomic-writer tests green |

**Score:** 12/12 must-haves verified. No failed truths, no behavior-unverified
truths. Remaining items are human/process follow-ups (see Human Verification).

## Independent Reproductions (this pass, public API only — no source modified)

Probe crate: `~/.hermes/profiles/coder/cache/scratch/phase03-reverify/probe/`
(path-dep on the repo; bins `main_probe`, `cr03_probe`, `wr02_probe`; debug
profile; fixtures via `from_kmer_pairs`/`to_file_path`, merges via
`merge_databases_to_path`, read-back via `from_file_path`/`all_kmers`).
Encoding note: `get_prefix_4mer` = `kmer & 0xFF` buckets on the LAST four
bases, so fixtures fix a CCCC suffix to pin records into one bucket.

### CR-01 — conservation on multi-batch shards (300k distinct 21-mers, one bucket)

```
[PASS] CR-01 per-bucket streaming conservation :: header_records=300000 unique=300000 sum_counts=600000
[PASS] CR-01 streaming == memory multiset :: stream=300000 memory=300000
[PASS] CR-01 top-level streaming == memory multiset :: top=300000 memory=300000
```

Each input shard is 6,000,000 B (> one ~4 MB batch; 4,194,304 % 20 = 4, so
the batch boundary lands mid-record). Pre-fix this fixture lost 99,706
k-mers while exiting 0; post-fix the multiset is exact on all three routes.

### CR-02 — mixed-canonical collapse (S count 3 canonical + RC(S) count 4 raw)

```
[PASS] CR-02 mixed-canonical collapse (prefix-cache auto)      :: canonical_header=true records=1 got=[(5749079040, 7)]
[PASS] CR-02 mixed-canonical collapse (prefix-cache streaming) :: canonical_header=true records=1 got=[(5749079040, 7)]
[PASS] CR-02 mixed-canonical collapse (prefix-cache memory)    :: canonical_header=true records=1 got=[(5749079040, 7)]
```

### WR-01 — rejection parity + MERGE-02 D-02

```
[PASS] WR-01 streaming rejects k-size mismatch with memory parity ::
       memory_err="Database 2 has k-mer size 31, expected 21"
       streaming_err="Database 2 has k-mer size 31, expected 21"
[PASS] WR-01 streaming rejects canonical mismatch with memory parity ::
       memory_err="Database 2 has canonical mode true, expected false"
       streaming_err="Database 2 has canonical mode true, expected false"
[PASS] WR-01 rejection leaves no temp artifacts :: temp_dir entries after rejections: []
[PASS] MERGE-02 D-02 over-budget memory rejection :: err=merge_mode='memory' rejected:
       estimated memory (57600000 bytes for 600000 k-mers) exceeds max_memory (1024 bytes);
       use merge_mode='streaming' (or 'auto') to merge within the memory budget
```

### CR-03 — post-Drop survival (merger dropped inside the public call before inspection)

```
[PASS] CR-03 failed merge returns loud Err :: err=Prefix bucket merge failed: 1 of 2 non-empty
       buckets failed. Their shard files are preserved under '.../rustkmer-merge-JwPBCWIH'
       (paths logged above) for recovery; no partial .rkdb is written.
[PASS] CR-03 failed-bucket evidence survives Drop :: subdir=true planted_AAAA_shard=true
       survivors=["ext_sort_CCCC_merged.tmp", "ext_sort_AAAA_file_000.tmp"]
[PASS] CR-03 successful bucket's data recoverable :: CCCC_merged.tmp 100k records, all count 2 (byte-verified)
[PASS] CR-03 no partial output written
[PASS] CR-03 data-bucket failure: loud Err (mid-record truncation of a DATA shard)
[PASS] CR-03 failed DATA bucket keeps its input shards post-Drop :: file_000 intact (2,000,000 B),
       file_001 present at the damaged 1,000,010 B
[PASS] CR-03 control: success cleans up, conservation holds :: records=100000 all_counts_2=true temp_leftovers=[]
```

Note the designed lifecycle (WR-04 rule, prefix_cache_merge.rs:493-515): a
SUCCESSFUL bucket releases its input shards (peak-disk optimization) but its
data lives on in `ext_sort_<DNA>_merged.tmp`; a FAILED bucket keeps its
shards. Both halves verified above.

### WR-02 — destination preservation under RLIMIT_FSIZE=4096 (SIGXFSZ ignored)

```
[PASS] WR-02 mid-output failure preserves destination bytes :: err=I/O error: File too large (os error 27)
       dest_len_before=200 dest_len_after=200 bytes_equal=true leftovers=[]
[PASS] WR-02 absent destination stays absent, no temp residue :: exists=false leftovers=[]
```

Fixture: 3 inputs × 150 records (sort chunks 3000 B < limit; merged output
9042 B > limit) forces the failure INSIDE the output write. Pre-fix the
destination was truncated up front and read back as a valid empty database;
post-fix the destination is untouched until the atomic rename.

## Regression Evidence (suite + gates, run by this verifier)

- `cargo test` (repo root, working tree): **exit 0, 598 passed / 0 failed /
  3 ignored** across 38 result lines (37 binaries + doctests). Matches the
  orchestrator's gate exactly. The 3 ignored are intentional D-10 one-shots
  (`generate_golden_fixtures`, `capture_parallel_count_baseline`) plus one
  doctest. ~106 of the 598 tests belong to 18 untracked binaries from
  unrelated uncommitted work; all phase-03 files are identical to HEAD.
  IN-03's SERIAL mutex makes the RSS gates valid under default parallelism.
- `cargo clippy --all-targets -- -D warnings`: **exit 0** (the deferred-items
  clippy entry is stale — the gate is clean on rustc 1.99.0).
- `check decision-coverage-verify <phaseDir> <CONTEXT.md>`: **6/6 decisions
  honored**, non-blocking. (The previous report's "skipped — no CONTEXT.md"
  was incorrect: 03-CONTEXT.md exists and the gate passes.)
- `verify artifacts` / `verify key-links` on plans 03-12..16: the verbs
  returned **0 parseable items** (these plans declare must_haves as annotated
  prose strings, not structured path/from/to records), so Steps 4–5 were
  evaluated manually at Levels 1–4 below. Not a gate failure of the code.
- Anti-pattern scan (TBD/FIXME/XXX/HACK/todo!/unimplemented! in phase-modified
  src/database + phase test files): **clean** — the only hit is a legitimate
  corrupt-magic test fixture (`b"XXXX"`, format.rs:2481).
- rustfmt: 4 drift hunks in prefix_cache_merge.rs (from b4855c46, the 03-11
  round); all other phase files checked are fmt-clean. Cosmetic; tracked as
  a human follow-up (CI fmt gate), not a must-have.

## Required Artifacts (manual Levels 1–3; gate verbs parsed 0 items)

| Artifact | Expected | Status | Details |
|----------|----------|--------|---------|
| `src/database/prefix_cache_merge.rs` | tail-carry reader, canonical bucketing, preserve-on-failure + Drop, saturating folds, WR-04 tally | ✓ present/substantive/wired | :919-990, :283-304, :618+:1328, :711, :560-634; exercised by probes + unit tests |
| `src/database/format.rs` | shared strict validator, atomic streaming writer, fail-closed None arm, truthful floor log | ✓ present/substantive/wired | :759-830, :1497-1559, :1796-1803; exercised by probes + atomic_writer tests |
| `src/database/streaming_merge.rs` | sticky termination after first error | ✓ present/substantive/wired | :455-472 guard + :520-537 error branch; unit tests green |
| `src/database/temp_lifecycle.rs` | RAII subdir + TTL sweep | ✓ present/substantive/wired | sweep tests green incl. symlink refusal |
| `src/hash/table.rs` | Dense/Wide concrete maps + live accessor | ✓ present/substantive/wired | :37-43, :163/:165, :188; halving + narrowing tests green |
| `tests/merge_cleanup_tests.rs`, `tests/merge_streaming_route_tests.rs`, `tests/merge_bounded_memory_tests.rs` | post-Drop, parity, atomic-writer, RSS gates | ✓ present/substantive/wired | all green in the suite; non-vacuity anchors intact (`merge_over_budget_hard_routes_to_streaming`, route-proving RSS test) |

## Key Link Verification (manual; gate verbs parsed 0 items)

| From | To | Via | Status | Details |
|------|----|-----|--------|---------|
| CLI `execute_merge` | bounded core | `merge_databases_to_path` (merge.rs:455) | ✓ WIRED | same entry as Python |
| Python `PyDatabase.merge` | bounded core | `merge_databases_to_path` (database.rs:1457) | ✓ WIRED | config from defaults + kwargs; CLI's parse_memory_size reused |
| bucket error tally | Drop preservation | `preserve_on_failure` (:618 → :1328) | ✓ WIRED | probe observes post-Drop survival on the public path |
| streaming to-path | destination | temp+`persist` rename (:1508-1557) | ✓ WIRED | probe observes byte-preservation under EFBIG |
| strict validator | streaming route | `validate_headers_strict` call before merge work | ✓ WIRED | probe observes message parity + zero artifacts |
| canonical normalization | bucket + record | `stored` used for both (:296-304, :317) | ✓ WIRED | probe observes collapse + truthful header |

## Data-Flow Trace (Level 4)

| Artifact | Data Variable | Source | Produces Real Data | Status |
|----------|---------------|--------|--------------------|--------|
| per-bucket streaming | shard records → merged bucket file | 6 MB shards, mid-record batch boundary | 300k records, counts exactly doubled, multiset == memory route | ✓ |
| mixed-canonical merge | (S,3)+(RC(S),4) | canonical + raw DBs | 1 canonical record count 7 | ✓ |
| atomic streaming writer | 450 records → destination | 3×150-record DBs under RLIMIT_FSIZE | success path writes readable exact output (atomic_writer_success_is_readable_and_exact); failure path leaves destination untouched | ✓ |
| failed-bucket recovery | shard files | planted directory / truncated shard | files observable AFTER the public call returns Err and Drop runs | ✓ |
| dense counter | 4M entries | KmerCounter k21 vs k64 | VmRSS ratio 0.5152 (prior pass, design unchanged); live-variant accessor | ✓ |

## Behavioral Spot-Checks

Executed (not skipped): full `cargo test` (598/0/3), clippy gate, and the
five public-API probe reproductions above plus the D-02 rejection probe.
Python behavioral spot-check is blocked by packaging (human item 1); the
Rust core it would exercise is covered by the suite and probes.

## Deferred Items

| # | Item | Addressed In | Evidence |
|---|------|-------------|----------|
| 1 | CLI pre-merge validation materializes inputs (end-to-end peak ~2x largest input) | Phase 4 (BENCH-03) | merge.rs:165/:177/:242 still load full DBs; core merge bounded; carried from prior verification |
| 2 | WR-07 hashmap per-bucket fail-open damaged tail | Deferred per disposition (triage before ship) | prefix_cache_merge.rs:703 confirmed unchanged; ≤1 k-mer per damaged shard, corrupt input only |
| 3 | IN-06 Drop close-failure log names parent dir | Deferred per disposition | prefix_cache_merge.rs:1358-1362 |
| 4 | IN-07 no parent-dir fsync after rename | Deferred per disposition | format.rs:1546 file fsync only |

## Advisory (New Scope, Unevidenced)

None. (The rustfmt drift and the stale ledger entries are deterministic
observations recorded under Human Verification, not unevidenced concerns.)

## Validation / Security / Ledger Follow-ups

- **03-VALIDATION.md is stale** (audited 2026-10-07): BLOCKER-1 (DENSE-01)
  still ESCALATED/PARTIAL although the fix is shipped and was independently
  re-measured (0.5152) in the prior pass and re-confirmed in code/tests here.
  Re-audit required (human item 3).
- **deferred-items.md is stale**: clippy gate (now clean), fixed-name temp
  output (now inside the RAII subdir, format.rs:1796-1803), fail-open bucket
  tally (now loud Err, :560-634) and BLOCKER-1 are all still listed `open`.
- **Security:** `security_enforcement: true` (config.json:46), no
  03-SECURITY.md → human item 2.
- **WINDOWS.md `open_count: 5`**: #4/#5/#11 (pyo3 packaging/coverage) block
  `/gsd-ship` and MERGE-04 behavioral verification; #12/#13 are 03-09
  grep-gate bookkeeping deviations (code as intended, discriminating gates
  used) — still open, non-blocking.
- **Review disposition:** 14/14 prior findings closed (empirically
  re-examined by the post-execution review, commit 1328755); 3 new items
  deferred (WR-07/IN-06/IN-07). This pass independently confirms the five
  must-have-level closures and the continued presence of the three deferrals.

## Human Verification

1. **Fix pyo3 packaging and run the Python merge contract tests** (WINDOWS
   #4/#5/#11): `maturin develop --release` then
   `~/.cache/rustkmer-venv/bin/python -m pytest tests/test_database_merge.py -o addopts="" -q`
   → expect 11 passed, confirming MERGE-04 end-to-end.
2. **Produce or waive 03-SECURITY.md** (security_enforcement=true).
3. **Re-audit 03-VALIDATION.md + refresh deferred-items.md** against the
   shipped code; re-evaluate nyquist_compliant.
4. **Triage WR-07/IN-06/IN-07 and clear rustfmt drift** (prefix_cache_merge.rs
   4 hunks from b4855c46; pre-existing count.rs/parallel_count_tests.rs) so
   the Phase 1 CI fmt gate passes before ship.

## Recommended Next Steps

1. Accept the gap-closure: all 12 must-haves verified, no regressions.
2. Work the four human follow-ups (packaging + Python tests, security
   artifact, validation/ledger refresh, deferred-item triage + fmt).
3. Do not `/gsd-ship` while WINDOWS open_count > 0; Phase 4 may proceed
   once the orchestrator accepts the human_needed follow-ups (BENCH-03 must
   measure end-to-end CLI peak, including the deferred pre-merge
   materialization).