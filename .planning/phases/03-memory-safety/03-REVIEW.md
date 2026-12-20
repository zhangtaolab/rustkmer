---
phase: 03-memory-safety
reviewed: 2026-12-20T12:36:20Z
reviewed_base: b82a228
depth: standard
files_reviewed: 7
files_reviewed_list:
  - src/database/prefix_cache_merge.rs
  - src/database/format.rs
  - src/database/streaming_merge.rs
  - src/database/temp_lifecycle.rs
  - tests/merge_cleanup_tests.rs
  - tests/merge_bounded_memory_tests.rs
  - tests/merge_streaming_route_tests.rs
findings:
  critical: 0
  warning: 1
  info: 2
  total: 3
  necessity: 0
prior_findings:
  examined: 14
  closed: 14
  open: 0
status: issues_found
---

# Phase 03: Code Review Report (gap-closure execution)

**Reviewed:** 2026-12-20T12:36:20Z
**Base → HEAD:** `b82a228` → `3183ad5` (26 commits; gap-closure plans **03-12 … 03-16**)
**Depth:** standard (advisory `execute:post`; per-file analysis + empirical public-API probes)
**Files Reviewed:** 7 (the scoped diff surface; `git diff b82a228..HEAD` = 1700 insertions, 133 deletions)
**Status:** issues_found

## Summary

This review re-examines the **14 findings** of the prior review
(`03-REVIEW.md`, 2026-12-20T08:35:44Z: CR-01/02/03, WR-01..06, IN-01..05) against the
gap-closure execution commits `b82a228..HEAD`, and hunts for **new** bugs introduced by
the fixes. Every prior finding was verified **empirically** where feasible — public-API
probes in a scratch crate (no source modifications) plus the repository's own test
suites — not merely by reading the diff.

**All 14 prior findings are CLOSED.** The three Critical silent-corruption / data-loss
bugs (CR-01 batch-tail loss, CR-02 mixed-canonical collapse, CR-03 post-`Drop` shard
deletion) are genuinely fixed and reproduced-as-fixed through the public API. The six
Warnings and five Info items are closed (WR-06 via the documented retain-and-test
alternative; IN-04 closed-as-documented).

**One new Warning and two new Info items** are raised. None is a Critical, and none
affects valid-input merges:

- **WR-07** — the CR-01 fix hardened the *streaming* per-bucket reader to fail closed on
  a damaged shard, but the sibling *hashmap* reader (the default per-bucket route) still
  silently discards a mid-record shard tail. Same damage, divergent outcomes across
  routes; reproduced empirically (Probe L).
- **IN-06** — pre-existing: the `Drop` close-failure warning names the parent temp dir,
  not the subdir whose removal failed.
- **IN-07** — the new atomic writer syncs the file but not the parent directory; a
  power-loss rename durability nuance, consistent with the existing prefix-cache route.

## Verdict

**Accept the gap-closure.** CR-01/02/03 and WR-01..06 / IN-01..05 are verified closed;
no Critical remains. **WR-07 is a non-blocking follow-up** (damaged-input fail-open
asymmetry, ≤1 incomplete k-mer per damaged shard, only on already-corrupt input). IN-06
and IN-07 are minor/optional. The parent/orchestrator owns the blocking decision; this
review is advisory.

## Scope and Method

- **Diff surface:** `git diff b82a228..HEAD -- <7 scoped files>`; full current-file reads
  of all four source files (standard depth), not diff-only pattern matching.
- **Empirical probes** (scratch crate `review-probe`, public API only, fresh tempdirs,
  built `--release` against the repo target; saturation also run in **debug**):
  - **A–D** (prior probes re-run post-fix): A shard survival vs `Drop`; B multi-batch
    conservation streaming-vs-memory; C mixed-canonical collapse; D streaming rejection.
  - **E** exact `(kmer,count)` multiset conservation through `merge_databases_to_path`,
    per-bucket streaming **and** memory, single- and two-input (300k distinct k-mers in
    one bucket ⇒ 6 MB shard > 4 MB batch).
  - **E2/J1, J2, G, G-control** preserve-flag scope: split failure, handoff failure,
    bucket failure (watcher damages the last 16 of 256 bucket shards once the bucket
    phase starts), and successful cleanup.
  - **H** WR-01 message parity (base + verbose appendix), no merge artifacts before
    rejection, canonical parity, prefix-cache policy boundary.
  - **I1–I4** WR-02 destination preservation / absence / atomic success (0600) /
    persist-failure temp cleanup.
  - **K** IN-05 u32-ceiling saturation on both per-bucket routes (debug + release).
  - **L** damaged-shard fail-open asymmetry (hashmap vs streaming).
- **Repository suites (all green):** `cargo test --lib database::` **62 passed**;
  `merge_cleanup_tests` **32**, `merge_streaming_route_tests` **26** (incl. all 6 new
  route tests), `merge_route_parity_tests` **33**, `merge_routing_tests` **26**;
  `merge_bounded_memory_tests` **26 passed at DEFAULT parallelism** (IN-03 witness);
  `golden_sha256_tests` **5** (valid-input byte identity preserved). The specific
  fix-gate tests were confirmed to have run (not filtered): `batch_reader_carries_…`,
  `batch_reader_rejects_shard_truncated_at_eof`, `…saturates_like_the_other_routes`
  (hashmap + streaming), `failed_bucket_shards_survive_drop`,
  `iterator_emits_no_records_after_a_read_error` + healthy control,
  `sweep_reclaims_stale_merge_prefix_chunk_and_refuses_symlinks`, the three
  `atomic_writer_*` tests, and the conservation / mixed-canonical / pure-raw gates.

## New Findings

### WR-07 — Hashmap per-bucket route is fail-OPEN on a damaged shard tail (asymmetry with the fixed streaming reader)

**Severity:** Warning (robustness / fail-closed inconsistency; **not** valid-input corruption)
**Site:** `src/database/prefix_cache_merge.rs:703` (parse loop), `:698` (`read_to_end`), `:646`/`:693` (floor log)
**Contrast:** streaming `read_batch_from_file_sync` fail-closed at `:974-980`

`merge_single_prefix_hashmap` reads the whole shard (`reader.read_to_end`, `:698`) and
parses `while offset + RECORD_SIZE <= buffer.len()` (`:703`), **silently discarding a
1..19-byte partial tail**. Plan 03-12 made the *streaming* batch reader reject exactly
this damage (`if hit_eof && !data.is_empty() { return Err("Shard ended mid-record …") }`,
`:974-980`) and route it to bucket-failure preservation — but left the hashmap reader
(the default per-bucket route under `auto` for sub-threshold shards) fail-open. The
plan's "fail-closed shard decoding" pattern is therefore only half-applied.

**Empirical (Probe L):** 256 buckets × 5,000 records; a watcher truncates the last 16
shards by 7 bytes once the bucket phase starts.
- `merge_mode="memory"` ⇒ **Ok**, output 1,280,000 → **1,279,984** (16 k-mers silently
  lost), merge reports success.
- `merge_mode="streaming"` ⇒ **Err** "Prefix bucket merge failed: 16 of 256 non-empty
  buckets failed. Their shard files are preserved … for recovery; no partial .rkdb is
  written."

**Why Warning, not Critical:** requires *already-damaged* input (external corruption /
partial write); valid-input merges are unaffected (Probe E exact multiset, the
conservation gate, and golden-sha256 all pass). It loses only the incomplete tail
fragment (≤1 k-mer per damaged shard), and the hardened streaming route catches the same
damage. The writer-fed integrity check is structurally blind here (both sides derive
from the same parsed stream), so the failure is silent — the same blindness class as the
original CR-01, but on damaged input only.

**Fix:** apply the same `buffer.len() % RECORD_SIZE != 0 → Err` fail-closed check to the
hashmap route's buffer before the parse loop (mirror `:974-980`), so both per-bucket
routes reject a damaged shard identically and trigger preservation. Add a damaged-shard
hashmap gate mirroring `batch_reader_rejects_shard_truncated_at_eof`.

### IN-06 — `Drop` close-failure warning names the wrong directory (pre-existing)

**Severity:** Info (error-path log mislabel; no functional impact)
**Site:** `src/database/prefix_cache_merge.rs:1358-1362`; `shard_dir()` None-fallback `:186`

In the cleanup branch, `Drop` calls `self.merge_temp_subdir.take()` and then, on
`dir.close()` failure, logs `self.shard_dir().display()`. Because the subdir was just
taken, `shard_dir()` returns its `None` fallback — the **parent** `temp_dir` (`:186`) —
so the warning names the parent, not the subdir whose removal actually failed. Verified
present at base `b82a228` (`git show`), i.e. **not introduced by this scope**. Fix:
capture `dir.path()` before `close()`/`take()` and log that path.

### IN-07 — Atomic writer does not fsync the parent directory after rename (durability nuance)

**Severity:** Info (power-loss durability; optional hardening; not a regression)
**Site:** `src/database/format.rs:1546` (`file.sync_all()`), `:1551` (`tmp.persist`)

`write_streaming_output_atomic` syncs the file's data+metadata (`:1546`) before the
same-dir rename (`:1551`), but does not fsync the **parent directory** afterwards. On
power loss the rename dirent may not be durable, so the output can be absent even though
its contents were synced; the doc claim "a crash after the rename still finds a complete
file" holds only once the rename is journaled. This matches the prefix-cache route's
existing behavior (also no parent fsync), so it is **not a regression**, and the
process-level failure-preservation property (WR-02) is unaffected and verified (Probes
I1–I4). Optional: open the parent dir and `sync_all` after `persist`.

## Prior Findings — Re-Examination (all 14 CLOSED)

| ID | Prior sev | Disposition | Evidence (empirical + site) |
|----|-----------|-------------|------------------------------|
| **CR-01** batch-tail loss | Critical | **Closed** (03-12) | Probe B post-fix: streaming 300,000/300,000, missing=0 foreign=0 (pre-fix 299,999, ~99k corrupt). Probe E exact multiset both routes + two-input. Tail-carry `data.drain(..complete)` + fail-closed EOF `prefix_cache_merge.rs:974-980`; gates `batch_reader_carries_partial_tail_across_batches`, `batch_reader_rejects_shard_truncated_at_eof`, `prefix_cache_streaming_conserves_multi_batch_shard`. |
| **CR-02** mixed-canonical collapse | Critical | **Closed** (03-13) | Probe C post-fix: `[(1,3),(canon,12)]` — one canonical record, counts summed (pre-fix both orientations 5+7). Normalize-before-bucket/write `:298-304`; gates `prefix_cache_mixed_canonical_merge_stores_canonical_and_collapses_orientations` + pure-raw control. Fallback `.unwrap_or(entry.kmer)` (`:302`) is **unreachable** — `canonical_kmer_u128` is infallible (see New-bug checks). |
| **CR-03** post-`Drop` shard deletion | Critical | **Closed** (03-14) | Probe A post-fix: keep=false ⇒ shard_after_drop=**true**, subdir_after_drop=**true** (pre-fix false/false). Probe G full public path: **16/16** damaged shards + subdir survive the internal `Drop`; successful buckets release shards; no partial output. `preserve_on_failure=true` `:618`; widened `Drop` guard; gate `failed_bucket_shards_survive_drop` (drops merger before asserting). |
| **WR-01** streaming no validation | Warning | **Closed** (03-15) | Probe D/H: streaming ⇒ Err, **byte-identical** message to memory (base + verbose appendix); no merge artifacts before rejection; canonical parity; prefix-cache boundary still Ok. Shared `validate_headers_strict` `format.rs:759`, called `:1406` before any merge work; gates `streaming_route_rejects_k_size_mismatch_with_memory_route_message`, `…mixed_canonical…`. |
| **WR-02** destination truncation | Warning | **Closed** (03-15) | Probes I1 (dest bytes preserved), I2 (absent stays absent), I3 (atomic success, 0600, no leftovers), I4 (persist-failure temp cleanup). `write_streaming_output_atomic` `format.rs:1497` (temp sibling + `sync_all` `:1546` + `persist` `:1551`); `File::create` placeholder removed; gates `atomic_writer_*` (3) + `…preserves_destination_and_leaves_no_temp`, `streaming_to_path_failure_preserves_pre_existing_output`. |
| **WR-03** iterator termination latent | Warning | **Closed** (03-16) | Sticky `terminated` flag `streaming_merge.rs:418/:467`; error branch stores `pending_error` and **leaves it set** `:520-522`, returns reconstructed Err; guard reports stored error once then `None` — no `Ok` after `Err`. Gates `iterator_emits_no_records_after_a_read_error` + `healthy_iterator_emits_all_records_then_none`. (Public API cannot inject a mid-run IO error — `MergeItem` private; unit tests are the empirical vehicle.) |
| **WR-04** impossible guard (necessity) | Warning | **Closed** (03-13) | `if prefix < self.num_buckets` removed; invariant documented `prefix_cache_merge.rs:306-316` (`get_prefix_4mer` returns `kmer & 0xFF` ∈ 0..=255, `num_buckets = 1<<8`). No residual guard. |
| **WR-05** `None`-arm flat-name fallback (necessity) | Warning | **Closed** (03-14) | `None` arm now fail-closed `Err` `format.rs:1798-1802`; rationale documented (`panic="abort"` rejects `unreachable!()`), TTL sweep backstop. |
| **WR-06** phantom sweep branch (necessity) | Warning | **Closed** (03-16, retain-and-document) | False doc claim corrected (forward-looking label); `MERGE_CHUNK_PREFIX` branch **retained + tested** rather than deleted (deleting would narrow future sweep coverage). Gate `sweep_reclaims_stale_merge_prefix_chunk_and_refuses_symlinks`. |
| **IN-01** dead accumulator | Info | **Closed** (03-15) | `_total_input_kmers` accumulator removed (diff confirms deletion). |
| **IN-02** misleading floor log | Info | **Closed** (03-14) | Wording corrected `format.rs:1739-1746`: "constant floor … the user's max_memory budget sets the pre-floor value". |
| **IN-03** RSS `--test-threads=1` unenforced | Info | **Closed** (03-16) | Binary-wide `SERIAL` mutex acquired by all 6 tests; `merge_bounded_memory_tests` **26 passed at default parallelism**. |
| **IN-04** double prologue | Info | **Closed-as-documented** (03-15) | Documented intentional: shim prologue required for the InMemory/Hybrid branches. |
| **IN-05** non-saturating per-bucket fold | Info | **Closed** (03-12 + 03-13) | All four fold sites `saturating_add` (hashmap `:711`; streaming `:844/:867/:881`), plus `format.rs:1631`, `streaming_merge.rs:547`. Probe K both routes **debug + release** ⇒ `(kmer, u32::MAX)`, no overflow panic; gates `hashmap/streaming_per_bucket_count_saturates_like_the_other_routes`. |

Older deferred items from the `d467dc5` lineage (D-02 `merge_mode` reorder; shim
materialization) are **unchanged by this scope** — the D-02 warn is still present
(`format.rs:1248-1256`) and remains deferred.

## New-Bug Checks Requested by the Task

- **Atomic writer temp cleanup — CLEAN.** RAII `NamedTempFile` reclaims the temp on every
  `?`; Probes I1–I4 + the three `atomic_writer_*` unit tests confirm no leftovers on
  mid-merge error, absent-destination error, success, or persist failure. (IN-07 is a
  separate parent-dir durability nuance, not a cleanup leak.)
- **Preserve flag scope — CLEAN.** `preserve_on_failure` is set **only** on the aggregated
  bucket-failure `Err` (`:618`): split failure (E2/J1) and handoff/rename failure (J2)
  clean up the subdir; bucket failure (G) preserves 16/16 shards + subdir through the
  public path's internal `Drop`; success (G-control) and `keep_intermediate=true` (A)
  behave correctly. No over- or under-preservation.
- **Canonicalization fallback — CLEAN (no silent path).** `canonical_kmer_u128`
  (`src/kmer/canonical.rs:72`) is infallible: `reverse_complement_u128` returns `u128`
  (0 for k>64) and the function always returns `Ok`. Hence `.unwrap_or(entry.kmer)`
  (`prefix_cache_merge.rs:302`) is **unreachable** — there is no silent fallback to the
  raw orientation. k>64 is unreachable via the encoder (`encode_kmer_u128` rejects
  length>64). The prior open question "should it error out" is moot.
- **Saturating folds — CLEAN.** All four per-bucket fold sites use `saturating_add`
  (hashmap `:711`; streaming `:844/:867/:881`), matching `format.rs:1631` and
  `streaming_merge.rs:547`. Probe K saturates to `u32::MAX` on both routes in **debug**
  (where the pre-fix `+=` would panic) and release; both saturation unit tests pass.

## Deliberately Not Raised

- **Hashmap `read_to_end` whole-shard memory** — performance only, out of v1 scope; not a
  correctness issue (the bounded-memory witness covers the streaming route).
- **`n += 1` / `records_emitted` u64 counters non-saturating** — 2^64 records is
  unreachable; not the u32-count IN-05 class.
- **`ExternalSortMerger::new` indexes `input_files[0]`** (panics on an empty vec) —
  pre-existing, guarded upstream by `merge_prologue` on every production path; not
  introduced by this scope.
- **Chinese comments; test `unwrap()`** — contract exclusions.
- **D-02 `merge_mode` reorder / shim materialization** — older deferred items, unchanged.

---
_Reviewed: 2026-12-20T12:36:20Z_
_Reviewer: gsd-code-reviewer (advisory `execute:post`)_
_Base → HEAD: b82a228 → 3183ad5 · Depth: standard · 14/14 prior findings closed · 1 new Warning + 2 new Info_
