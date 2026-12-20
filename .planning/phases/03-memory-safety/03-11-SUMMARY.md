---
phase: 03-memory-safety
plan: 11
subsystem: database
tags: [rust, rkdb, merge, prefix-cache, wr-04, wr-08, merge-03, integrity, cleanup, orphan-sweep, tdd]

# Dependency graph
requires:
  - phase: 03-memory-safety
    provides: "Plan 03-09's `estimate_total_kmers` / `read_header_of` and the `merge_databases` dispatch (`use_prefix_cache: true` -> PrefixCache route) that the conservation test drives end-to-end"
  - phase: 03-memory-safety
    provides: "Plan 03-02's `create_merge_temp_subdir` / `sweep_stale_merge_dirs` / `DEFAULT_MERGE_TEMP_TTL` / `MERGE_TEMP_PREFIX`, the RAII subdir + `Drop` cleanup, and the `backdate()` test helper this plan reuses"
  - phase: 03-memory-safety
    provides: "03-REVIEW.md findings WR-04 / WR-08 and the deferred-items streaming-chunk sweep gap (narrowed by 03-04 to sweep coverage only) that this plan closes"
provides:
  - "WR-04 CLOSED: a failed prefix bucket's shards are PRESERVED and their paths logged (`should_remove_shards(result, keep_intermediate)` is the single decision point); `merge_prefix_buckets` returns `Err` naming failed/total when any bucket failed, so a partial `.rkdb` is never concatenated or reported as success"
  - "WR-04 CLOSED: the can-never-fire `total_kmers != total_kmers_in_files` tautology is deleted and replaced by TWO independent in-band signals on `ExternalSortMerger` — `merged_records_recorded: AtomicU64` (records the bucket merge WRITERS emitted, `fetch_add`ed inside the rayon closure) and `non_empty_buckets_recorded: Mutex<BTreeSet<usize>>` (prefixes merged, inserted before any fallible work) compared against a local `buckets_seen: BTreeSet<usize>` in `concatenate_final_output`. The COUNT catches a zero-length/truncated merged bucket; the SET catches a merged file missing from disk at concatenation. Neither side derives from a merged file's `metadata().len()`, so neither can cancel itself"
  - "WR-08 CLOSED: `concatenate_final_output` copies each merged bucket in fixed `RECORD_SIZE * 100_000` blocks (one reused allocation) instead of `read_to_end`, so peak is one block, not the largest bucket; `data_size` accumulates bytes actually written"
  - "MERGE-03 CLOSED: `sweep_stale_merge_dirs` gains a loose-file branch reclaiming stale `rustkmer_sort_*.chunk` / `rustkmer_merge_*.chunk` files (new `pub const SORT_CHUNK_PREFIX` / `MERGE_CHUNK_PREFIX` / `CHUNK_SUFFIX`), TTL-gated and symlink-refusing via `entry.file_type()`, with a reclaim-count `log::info!`; the directory branch is byte-for-byte intact"
  - "Three integration tests in `tests/merge_cleanup_tests.rs` (disjoint-input count conservation, loose-chunk sweep stale/fresh/symlink, public-entry shard release) plus three unit tests next to the private decision (`should_remove_shards` truth table, failed-bucket abort + shard preservation, successful-bucket shard release)"
  - "The in-band integrity check OBSERVED FIRING: perturbing its operand to `recorded - 1` turned the conservation test RED (exit 101) with the off-by-one named in the message; reverted to GREEN"
affects: [merge-routing, MERGE-01, MERGE-03, T-03-42, T-03-43, T-03-44, T-03-45, T-03-46, T-03-47, deferred-items, phase-04-benchmark]

# Actuals (#2632) — pairs with the plan's `estimate` to calibrate future estimates.
# Same estimateTokens scale (chars/4 over the realized diff), never a harness token count.
actuals:
  tokens: 9904
  tasks: 3
  commits: 3

# Commit ledger — MEASURED with `git rev-list --count`, never narrated (#3968).
commits: 3
plan_head_before: e1953508
# Post-TASK state (all three task commits). The plan-metadata commit carrying
# this file is its child; a commit cannot contain its own hash.
plan_head_after: 0094324

# Tech tracking
tech-stack:
  added: []
  patterns:
    - "Writer-fed integrity counter: the bucket-phase record count is incremented in the merge WRITER (`sorted_kmers.len()` / the streaming write-loop counter) and `fetch_add`ed into an `AtomicU64` on the merger — never read back from a merged file's size, which is the tautology it replaces"
    - "Two-phase conservation check: compare the BUCKET phase against the CONCATENATION (different phases, so neither side can cancel the other), not input against output; valid for OVERLAPPING inputs because per-bucket dedup is correct behaviour"
    - "Single decision point for cleanup vs recovery: `should_remove_shards(result, keep_intermediate)` decides the D-06 peak-disk release and the WR-04 failed-bucket preservation together, so a future edit cannot silently re-merge them"
    - "Closure-safe shared state: only the two `Sync` fields (`AtomicU64`, `Mutex<BTreeSet>`) are borrowed into the rayon closure, never `self` as a whole; the set insert happens BEFORE any fallible work so a failed bucket is still recorded"
    - "Sweep selector constants as a load-bearing contract: `SORT_CHUNK_PREFIX` / `MERGE_CHUNK_PREFIX` / `CHUNK_SUFFIX` must stay equal to `TempFileManager::create_temp_file`'s writer format, the same way `MERGE_TEMP_PREFIX` is the single source of truth for the directory sweep"

key-files:
  created: []
  modified:
    - "src/database/prefix_cache_merge.rs — `should_remove_shards`; `merged_records_recorded` + `non_empty_buckets_recorded` fields updated inside the rayon closure; failed-bucket shard preservation + path logging; `Err` return when `error_count > 0`; both merge steps return their emitted-record count; `concatenate_final_output` block copy + `buckets_seen` + the two integrity checks replacing the tautology; three new unit tests"
    - "src/database/temp_lifecycle.rs — `SORT_CHUNK_PREFIX` / `MERGE_CHUNK_PREFIX` / `CHUNK_SUFFIX` consts; loose-chunk file branch in `sweep_stale_merge_dirs` (TTL-gated, symlink-refusing, reclaim-count log); module + fn docs updated; directory branch unchanged"
    - "tests/merge_cleanup_tests.rs — `prefix_cache_merge_conserves_the_total_kmer_count`, `sweep_reclaims_stale_loose_chunk_files`, `successful_prefix_merge_releases_its_shards`, plus the `walk_tmp_shards` helper; imports extended"

key-decisions:
  - "BEHAVIOUR CHANGE (the point of this gap-closure plan): a prefix-cache merge in which any bucket fails now returns `Err` and writes NO output, where it previously returned `Ok(())` and concatenated a partial `.rkdb`. This reverses 03-02's deliberate 'delete shards on the failure path too' cleanup rule for FAILED buckets only — successful buckets still release their shards (the D-06 peak-disk optimization is preserved). deferred-items.md had deferred exactly this outcome-changing decision to a gap-closure plan"
  - "The in-band check is a CONSERVATION check between the bucket phase and the concatenation and HOLDS FOR OVERLAPPING INPUTS (per-bucket `HashMap<u128,u32>` dedup is correct, not loss). It deliberately does NOT compare against the Phase-1 input record total, which legitimately exceeds the merged total on any overlapping merge. The end-to-end input==output claim lives ONLY in the DISJOINT-inputs conservation test, whose docstring states that requirement"
  - "The two signals have distinct jobs and neither is redundant: `merged_records_recorded` catches a zero-length/truncated merged bucket; `non_empty_buckets_recorded` vs `buckets_seen` catches a merged file MISSING from disk. The SET does NOT catch the zero-length case because that prefix is pushed into `buckets_seen` before the `continue`"
  - "CONSIDERED-BUT-REJECTED alternative (recorded for a future plan): routing `ExternalMerger`'s streaming chunks into the process-unique RAII subdir would reclaim them with the directory and close the gap more thoroughly. NOT taken: 03-02 deliberately scoped the subdir to the prefix-cache path, and moving the streaming chunks changes `ExternalMerger::new(chunk_size, temp_dir)`'s contract and the nonexistent-`temp_dir` route probe that three test binaries depend on. The sweep-extension approach closes the disk-leak without touching that contract"
  - "The failed-bucket unit test forces failure with a DIRECTORY planted at the shard path (not `chmod 000`): a directory's non-zero `metadata().len()` selects the bucket as non-empty, and `File::open`/`read_to_end` on it fails with EISDIR regardless of platform, so the test does not depend on running as a non-root user (a root-run chmod gate would pass vacuously)"

patterns-established:
  - "An integrity check is only real once it has been OBSERVED FIRING: the in-band comparison was deliberately perturbed (`recorded - 1`), the conservation test went RED with the off-by-one named in the message, then the mutation was reverted to GREEN — a check that has never fired is the exact defect this plan removed"
  - "A grep acceptance gate must be scoped to the function it targets: the whole-bucket `read_to_end` is gone from `concatenate_final_output`, while the pre-existing bounded per-shard reader in `merge_single_prefix_hashmap` legitimately remains (see Deviations)"
  - "Disjointness is ASSERTED, not assumed: the conservation test compares the canonical key sets of its two inputs before writing, so canonicalization cannot silently collapse a k-mer across inputs and fake a loss"

requirements-completed: [MERGE-01, MERGE-03]

# Coverage metadata (#1602) — one entry per shipped deliverable.
coverage:
  - id: D1
    description: "A failed prefix bucket aborts the merge with a loud Err naming failed/total, and its shards survive on disk with their paths logged (WR-04 recovery path)"
    requirement: "MERGE-01"
    verification:
      - kind: unit
        ref: "src/database/prefix_cache_merge.rs#tests::failed_bucket_aborts_the_merge_with_err"
        status: pass
      - kind: unit
        ref: "src/database/prefix_cache_merge.rs#tests::should_remove_shards_truth_table"
        status: pass
    human_judgment: false
  - id: D2
    description: "The tautological integrity warning is replaced by two writer-fed signals (record count + bucket-set equality) that can actually fire; observed RED under a perturbed operand"
    requirement: "MERGE-01"
    verification:
      - kind: integration
        ref: "tests/merge_cleanup_tests.rs#prefix_cache_merge_conserves_the_total_kmer_count"
        status: pass
      - kind: other
        ref: "RED proof: operand perturbed to `recorded - 1`, `cargo test --test merge_cleanup_tests prefix_cache_merge_conserves_the_total_kmer_count` -> FAILED exit 101 ('emitted 400 ... copied 400'), then reverted to GREEN"
        status: pass
    human_judgment: false
  - id: D3
    description: "concatenate_final_output copies merged buckets in fixed RECORD_SIZE*100_000 blocks (one reused allocation) instead of read_to_end, bounding peak to one block (WR-08)"
    requirement: "MERGE-01"
    verification:
      - kind: other
        ref: "grep: no read_to_end(&mut buffer) in concatenate_final_output; RECORD_SIZE*100_000 block reused; `cargo test` full suite exit 0"
        status: pass
    human_judgment: false
  - id: D4
    description: "The orphan sweep reclaims stale loose rustkmer_sort_*.chunk / rustkmer_merge_*.chunk files, leaves fresh ones alone, and refuses symlinks (MERGE-03's remaining half)"
    requirement: "MERGE-03"
    verification:
      - kind: integration
        ref: "tests/merge_cleanup_tests.rs#sweep_reclaims_stale_loose_chunk_files"
        status: pass
    human_judgment: false
  - id: D5
    description: "A successful prefix-cache merge with keep_intermediate=false releases every shard through the public entry point (D-06 peak-disk optimization still works)"
    requirement: "MERGE-03"
    verification:
      - kind: integration
        ref: "tests/merge_cleanup_tests.rs#successful_prefix_merge_releases_its_shards"
        status: pass
      - kind: unit
        ref: "src/database/prefix_cache_merge.rs#tests::successful_bucket_releases_its_shards"
        status: pass
    human_judgment: false
  - id: D6
    description: "A real prefix-cache merge over DISJOINT inputs conserves total_kmers exactly (output header == sum of input headers from the production estimator)"
    requirement: "MERGE-01"
    verification:
      - kind: integration
        ref: "tests/merge_cleanup_tests.rs#prefix_cache_merge_conserves_the_total_kmer_count"
        status: pass
    human_judgment: false

# Metrics
duration: 26min
completed: 2026-12-20
status: complete
---

# Phase 03 / Plan 11: Cleanup-Lifecycle Gap Closure Summary

**A failed prefix bucket now aborts the merge with a loud `Err` and keeps its shards recoverable, the can-never-fire integrity tautology is replaced by two writer-fed signals that were observed firing, bucket concatenation is block-bounded, and the orphan sweep reclaims loose streaming chunks.**

## Performance

- **Duration:** 26 min
- **Started:** 2026-12-20T07:46:25Z
- **Completed:** 2026-12-20T08:13:00Z
- **Tasks:** 3
- **Files modified:** 3

## Accomplishments

- **WR-04 closed (recovery + loud failure):** `should_remove_shards(result, keep_intermediate)` is the single decision point — a successful bucket releases its shards (D-06 peak-disk), a failed bucket KEEPS them and logs their paths. `merge_prefix_buckets` returns `Err` naming failed/total when any bucket failed, so `concatenate_final_output` never writes a partial `.rkdb`.
- **WR-04 closed (real integrity check):** the `total_kmers != total_kmers_in_files` tautology is deleted. Two independent in-band signals replace it — `merged_records_recorded: AtomicU64` (writer-emitted record count) and `non_empty_buckets_recorded: Mutex<BTreeSet<usize>>` vs a local `buckets_seen` — both updated inside the rayon closure, neither derived from a merged file's size. The count catches zero-length/truncated buckets; the set catches a merged file missing from disk.
- **WR-08 closed:** `concatenate_final_output` copies each merged bucket in fixed `RECORD_SIZE * 100_000` blocks (one reused allocation); peak is one block, not the largest bucket.
- **MERGE-03 closed:** the orphan sweep reclaims stale loose `rustkmer_sort_*.chunk` / `rustkmer_merge_*.chunk` files (TTL-gated, symlink-refusing, reclaim-count logged); the directory branch is unchanged.
- **End-to-end conservation proven:** a real prefix-cache merge over disjoint inputs conserves `total_kmers` exactly; the in-band check was observed RED under a perturbed operand and reverted to GREEN.

## Task Commits

Each task was committed atomically (only plan-scoped files staged):

1. **Task 1: WR-04 failure handling + writer-fed integrity signals** - `b4855c4` (feat)
2. **Task 2: block-copy concatenation (WR-08) + loose-chunk sweep (MERGE-03)** - `fb34f79` (feat)
3. **Task 3: conservation / sweep / shard-release tests + RED proof** - `0094324` (test)

The plan-metadata commit carrying this SUMMARY is the child of `0094324` (a commit cannot contain its own hash).

## Files Created/Modified

- `src/database/prefix_cache_merge.rs` — `should_remove_shards`; the two integrity fields updated inside the rayon closure; failed-bucket shard preservation + path logging; `Err` on `error_count > 0`; both merge steps return their emitted-record count; block-copy concatenation + `buckets_seen` + the two integrity checks; three new unit tests.
- `src/database/temp_lifecycle.rs` — `SORT_CHUNK_PREFIX` / `MERGE_CHUNK_PREFIX` / `CHUNK_SUFFIX` consts; the loose-chunk file branch in `sweep_stale_merge_dirs`; docs updated; directory branch intact.
- `tests/merge_cleanup_tests.rs` — three new integration tests + `walk_tmp_shards` helper; imports extended.

## Decisions Made

- **Behaviour change (intended):** partial prefix-cache merges now FAIL with `Err` and write no output, reversing 03-02's "delete shards on the failure path too" rule for FAILED buckets only. Successful buckets still release shards (D-06 peak-disk preserved). This is the outcome-changing decision deferred-items.md reserved for a gap-closure plan.
- **Overlapping vs disjoint:** the in-band check is a bucket-phase→concatenation CONSERVATION check and HOLDS FOR OVERLAPPING INPUTS (per-bucket dedup is correct). It does NOT compare against the Phase-1 input total. The input==output claim lives only in the DISJOINT-inputs conservation test, whose docstring states the requirement.
- **Distinct signal jobs:** the count catches zero-length/truncated buckets; the set catches a merged file missing from disk. The set does NOT catch the zero-length case (that prefix enters `buckets_seen` before the `continue`).
- **Rejected alternative (recorded):** moving `ExternalMerger`'s streaming chunks into the RAII subdir would close the gap more thoroughly but changes `ExternalMerger::new`'s contract and the nonexistent-`temp_dir` route probe three test binaries depend on. The sweep extension closes the disk-leak without touching that contract.
- **Deterministic failure injection:** the failed-bucket test plants a DIRECTORY at the shard path (not `chmod 000`) so it fails with EISDIR regardless of platform and does not pass vacuously under root.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 2 - Correctness] Clippy `-D warnings` rejected redundant references in the new set comparison**
- **Found during:** Task 2 verification (`cargo clippy --all-targets -- -D warnings`).
- **Issue:** `if &buckets_seen != &*declared` and the `format!` args `&*declared` / `&buckets_seen` triggered `needlessly taken reference of both operands` and two `redundant reference in format! argument` errors.
- **Fix:** rewrote to `if buckets_seen != *declared` and `format!(..., *declared, buckets_seen)`.
- **Files modified:** `src/database/prefix_cache_merge.rs`.
- **Verification:** `cargo clippy --all-targets -- -D warnings` exit 0 (root and pyo3).
- **Committed in:** `fb34f79` (Task 2 commit).

**2. [Clarification, not a code change] Acceptance grep `read_to_end(&mut buffer) == 0` over-matches a pre-existing bounded read**
- **Found during:** Task 2 acceptance check.
- **Issue:** the plan's criterion greps the WHOLE file for `read_to_end(&mut buffer)` and expects 0. The whole-bucket read in `concatenate_final_output` IS gone (0 within that function), but a pre-existing, legitimately-bounded per-shard reader in `merge_single_prefix_hashmap` (line ~652) also uses `&mut buffer`, so the whole-file literal count is 1.
- **Resolution:** kept the per-shard reader — it is bounded by the merge-buffer threshold, inherent to the hashmap strategy (the HashMap, not the read buffer, dominates peak), and outside WR-08's concatenate-only scope. Did NOT rename the variable to dodge the grep. Verified the targeted function specifically has no `read_to_end`.
- **Impact:** the criterion's INTENT ("the whole-bucket read is gone") is satisfied; the literal whole-file count is 1 due to the out-of-scope bounded read. No scope creep.

---

**Total deviations:** 1 auto-fix (clippy correctness) + 1 acceptance-grep clarification.
**Impact on plan:** the clippy fix was required for the `-D warnings` gate; the grep clarification respects WR-08's stated scope. No scope creep.

## Issues Encountered

- The plan's `read_to_end(&mut buffer)` acceptance grep is scoped to the whole file but only the concatenate read is in WR-08's scope; resolved by verifying the targeted function and documenting the pre-existing bounded per-shard read (see Deviations #2).
- The symlink-refusal test must make the symlink definitively older than the sweep's `now - 0` cutoff so it reaches the `file_type()` gate rather than being skipped as fresh; `std` cannot set a symlink's own mtime without following it, so the test ages it across a 20 ms timer tick.

## Required Evidence (per plan `<output>`)

- **Behaviour change:** partial prefix-cache merges now return `Err` and write no output (previously `Ok(())` + a partial `.rkdb`).
- **RED result (primary proof — the in-band check firing):** with the comparison operand perturbed to `recorded - 1`, `cargo test --test merge_cleanup_tests prefix_cache_merge_conserves_the_total_kmer_count` went **FAILED, exit 101**:
  `prefix-cache merge over disjoint inputs must succeed: ProcessingError { message: "Merge integrity check failed: bucket writers emitted 400 records but concatenation copied 400 (256 buckets). Possible zero-length or truncated merged bucket.", source: None }`
  — emitted == copied (400 == 400) yet the check fired, i.e. the off-by-one named in the message. The conservation test's RED is the second witness that the failure surfaces at the public entry point. Mutation reverted; test GREEN again (29 passed).
- **Sweep results:** stale backdated chunk + TTL 0 → RECLAIMED; fresh chunk + one-year TTL → SURVIVES; symlink `rustkmer_sort_*.chunk` + TTL 0 → REFUSED (link and its out-of-dir sentinel both still exist). All asserted in `sweep_reclaims_stale_loose_chunk_files` (pass).
- **Bucket-failure test's `Err` message + preserved shard path:** `failed_bucket_aborts_the_merge_with_err` (pass) asserts the message contains `"1 of 1"` and the shard survives. The message is: `"Prefix bucket merge failed: 1 of 1 non-empty buckets failed. Their shard files are preserved under '<merger RAII subdir>' (paths logged above) for recovery; no partial .rkdb is written."` The preserved shard is the planted `ext_sort_AAAA_file_000.tmp` inside the merger's `rustkmer-merge-<rand>` subdir; the failure branch also `log::error!`s the preserved shard paths.
- **Overlapping vs disjoint (explicit):** the in-band check HOLDS FOR OVERLAPPING INPUTS; the conservation test REQUIRES DISJOINT INPUTS (disjointness asserted on the canonical key sets before writing).
- **Considered-but-rejected alternative:** moving streaming chunks into the RAII subdir (see Decisions Made).

## Verification (real command results)

- `cargo test --lib prefix_cache` → **6 passed, 0 failed** (3 pre-existing + 3 new unit tests).
- `cargo test --test merge_cleanup_tests` → **29 passed, 0 failed** (26 pre-existing + 3 new integration tests).
- `cargo test` (full suite) → **exit 0, 37 binaries green** (lib 247, merge_cleanup 29, merge_routing 33, merge_bounded_memory 26, golden 34, round_trip 23, dense_* and all others pass).
- `cargo clippy --all-targets -- -D warnings` (root) → **exit 0**.
- `cargo clippy --manifest-path pyo3/Cargo.toml --all-targets -- -D warnings` → **exit 0**.
- RED proof → **exit 101** under the perturbed operand, then GREEN after revert (see Required Evidence).
- Acceptance greps: tautology (non-comment) = 0; `merged_records_recorded` = 7 (≥4); `buckets_seen` = 7 (≥3); `non_empty_buckets_recorded` = 6 (≥4); `RECORD_SIZE * 100_000` = 3 (≥2); `file_type()` in temp_lifecycle = 5 (≥2); `fn backdate` = 1 (existing helper reused, not reimplemented); `estimate_total_kmers` in tests = 2 (≥1).

## User Setup Required

None - no external service configuration required.

## Next Phase Readiness

- The prefix-cache merge path now fails loudly on any bucket failure, preserves the recovery shards, and carries an integrity check that can actually fire — closing the last silent-loss gap before a release claims bounded merges.
- MERGE-01 / MERGE-03 gap-closure complete; the phase's remaining work is the end-of-phase human verification and the benchmark phase (phase-04).
- STATE.md / ROADMAP.md intentionally NOT touched here — the orchestrator owns those writes after the wave.

---
*Phase: 03-memory-safety*
*Completed: 2026-12-20*