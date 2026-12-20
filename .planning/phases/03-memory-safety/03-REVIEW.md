---
phase: 03-memory-safety
reviewed: 2026-12-20T08:35:44Z
depth: standard
files_reviewed: 8
files_reviewed_list:
  - src/database/format.rs
  - src/database/streaming_merge.rs
  - src/cli/commands/merge.rs
  - pyo3/src/database.rs
  - src/database/prefix_cache_merge.rs
  - src/database/temp_lifecycle.rs
  - tests/merge_bounded_memory_tests.rs
  - tests/merge_cleanup_tests.rs
findings:
  critical: 3
  warning: 6
  info: 5
  total: 14
  necessity: 3
status: issues_found
---

# Phase 03: Code Review Report

**Reviewed:** 2026-12-20T08:35:44Z
**Depth:** standard (advisory `execute:post` review of gap-closure plans 03-10 / 03-11)
**Files Reviewed:** 8
**Status:** issues_found

## Summary

This is an advisory post-execution review of the files changed by gap-closure plans
**03-10** (bounded `merge_databases_to_path` / `MergeSummary`, WR-05 overflow fix) and
**03-11** (WR-04 loud bucket failure, WR-08 block-copy concatenate, MERGE-03 loose-chunk
sweep). It supersedes the 2026-10-07 review (commit `d467dc5`), which remains in git
history; that review's findings are re-examined below.

**The good news is real and verified.** 03-10's streaming-to-path writer is genuinely
memory-bounded (the chunk-derived RSS bound in `tests/merge_bounded_memory_tests.rs`
is a sound witness, not a tautology). 03-11's integrity check is non-tautological:
`merged_records_recorded` (summed in the rayon closure) and `non_empty_buckets_recorded`
are independent of the copied-byte count, and the WR-08 block copy accumulates
`data_size` from bytes actually written. The MERGE-03 sweep is sound (TTL-gated,
symlink-refusing via `entry.file_type()`, underflow-clamped, reclaim-count logged).
WR-05's `checked_mul` chain and WR-06's empty-input guard are correctly closed.

**But three Critical findings remain**, and the adversarial mandate is to report them
plainly:

- **CR-01 / CR-02** are *pre-existing* silent-corruption bugs in a scoped file
  (`prefix_cache_merge.rs`) that the phase's own verification **structurally cannot
  detect**. Both were reproduced empirically through the public API (see Method).
- **CR-03** is *new in 03-11*: the headline WR-04 recovery claim — "failed buckets'
  shards stay recoverable" — is **false through both frontends under default
  settings**, because the RAII `Drop` deletes the "preserved" shards one frame after
  the error message promises them. The unit test that asserts recovery never drops
  the merger, so it cannot see this.

Six Warnings (three of them necessity findings) and five Info items follow. Nothing
here was fixed — this review is read-only.

## Verdict (advisory)

**Recommendation: do not accept the 03-10 / 03-11 gap-closure claims as-is.**

- **CR-03 should block** acceptance of plan 03-11's WR-04 closure: the plan's central
  recovery property does not hold through any public entry point unless
  `--keep-intermediate` is set. Either fix the `Drop` interaction (small, sketch below)
  or re-defer with a corrected error message and a corrected SUMMARY claim.
- **CR-01 / CR-02 should block** any declaration that the phase-03 merge routes are
  safe for production data: both silently corrupt valid inputs on reachable paths,
  and no existing test exercises them. They are pre-existing, so the honest options
  are (a) fix now, or (b) record them as explicit known-deferred items with a threat
  assessment — not leave them implicit while the phase reports "memory safety closed."
- The **Warnings** should be fixed but are not individually merge-blocking; the
  **Info** items are optional cleanups.

This is advisory: the parent/orchestrator owns the blocking decision.

## Scope and Method

- **Scope:** the 8 files explicitly listed in the task (the 03-10 / 03-11 changed-file
  set). Diff base `6cc4f66..0094324` (03-10 + 03-11 task commits); repo HEAD `10a4414`.
  `git diff --stat` over that range: 7 files, 1829 insertions(+), 141 deletions(-).
  `src/database/streaming_merge.rs` is **unchanged** in that range but is in scope, so
  its latent issues are reported and labelled pre-existing.
- **Method:** full read of every scoped file, cross-checked against the two SUMMARYs
  (claims were *not* trusted). Key claims were then **reproduced empirically** with a
  throwaway probe crate (`review-probe`, path-dependency on the repo, built `--release`
  against the repo's `target/`, exercising **only public API** and writing only into
  fresh tempdirs — no repo source touched). Four probes, all confirmed:
  - **Probe A** (CR-03): plant a directory at a failed bucket's shard path, call
    `external_sort_merge`, observe `Err`, then `drop(merger)`.
    `keep_intermediate=false → shard_before_drop=true, shard_after_drop=false,
    subdir_after_drop=false`; `keep_intermediate=true → survives`.
  - **Probe B** (CR-01): 300,000 k-mers in one bucket (6 MB shard), per-bucket
    `streaming` vs `memory`. `streaming → 299,999 records, 99,706 input k-mers missing,
    99,705 foreign k-mers, first corrupt record at index 200,294` (exactly the computed
    batch boundary); `memory → 300,000/300,000 exact`.
  - **Probe C** (CR-02): mixed-canonical prefix-cache merge. Output
    `header.canonical=true` yet contains **both** orientations of one k-mer as separate
    records with split counts (5 and 7) instead of one canonical record with count 12.
  - **Probe D** (WR-01): `merge_databases_to_path` on k=21 + k=31 inputs.
    `streaming → Ok(kmer_size=21, total_kmers=4)` (silent); `memory → Err("Database 2
    has k-mer size 31, expected 21")`.
- **Necessity** assessed at `standard`; rubric
  (`gsd-core/references/necessity-review.md`) read. Three necessity findings, all
  provable from the repo, all Warning, each with a `**Category:** necessity` line.

## Narrative Findings (AI reviewer)

All findings below are this reviewer's own adversarial analysis; no external-reviewer
lane or structural pre-pass was provided. Grouped Critical > Warning > Info.

## Critical Issues

### CR-01: Per-bucket streaming merge silently corrupts any shard larger than one ~4 MB batch

**File:** `src/database/prefix_cache_merge.rs:859-890` (`read_batch_from_file_sync`),
specifically `:864` (`data.clear()`), `:869-878` (8192-byte reads up to
`BATCH_BYTES = 4_000_000`), `:883-888` (parse `floor(len/20)`, discard tail).
**Pre-existing** (origin `ad08b29`; 03-02 only reformatted, 03-09 swapped the literal
`20` for `RECORD_SIZE`); raised because the file is in scope and the corruption is
silent on valid input — the same class as the prior review's CR-01.

**Issue:** Each call clears `data`, reads ~4 MB in 8192-byte units (489 reads =
4,005,888 bytes; `4,005,888 % 20 = 8`), parses the 200,294 whole records, and
**discards the trailing 8 bytes**. The `BufReader` has already advanced past those
bytes, and the `entries` queue holds parsed records, not raw bytes — so the tail is
never carried over. The next batch therefore starts **mid-record**, and every
subsequent record in that shard is parsed misaligned (k-mer/count fields straddle
record boundaries). Reachable whenever `merge_single_prefix_streaming` is selected
(`:442-452`): explicit `--merge-mode streaming`, or `auto` when a bucket exceeds
`merge_buffer_mb * 1_000_000` (small `--max-memory`). Any shard > ~4 MB (~200k records)
triggers it.

**Empirical evidence (Probe B):** `streaming → 299,999 records, 99,706 missing,
99,705 foreign, first_bad at index 200,294` — the exact batch boundary; the same input
via `memory` is byte-perfect. The merge reports **success**.

**Why the phase's checks miss it:** 03-11's integrity check compares the writer's
emitted count against copied bytes — both derive from the *same misparsed stream*, so
they agree. The conservation test uses `auto` + 64 MB → hashmap path. No test exercises
per-bucket streaming above one batch.

**Fix:** carry the partial-record tail across calls instead of clearing it:
```rust
// `data` persists across calls; parse only whole records, retain the remainder.
let whole = (data.len() / RECORD_SIZE) * RECORD_SIZE;
for offset in (0..whole).step_by(RECORD_SIZE) {
    let (kmer, count) = read_record_at(data, offset);
    entries.push(KmerEntry::new(kmer, count));
}
data.drain(..whole);                 // keep the 0..19-byte partial record
// then APPEND the next ~4 MB into `data` (remove the `data.clear()` at :864).
```
(Equivalently: read in exact multiples of `RECORD_SIZE`.) Add a regression test with a
single >4 MB shard in `streaming` mode asserting the output k-mer set equals the input.

### CR-02: Mixed-canonical prefix-cache merge stores raw k-mers but labels the output canonical

**File:** `src/database/prefix_cache_merge.rs:276-286` (bucketing canonicalizes for the
prefix but writes `entry.kmer` raw at `:285-286`), `:659` (dedup on raw k-mer), `:137`
(`final_canonical = has_canonical`); the conversion claim is logged at
`src/database/format.rs:1799` ("Mixed canonical modes detected - converting all to
canonical mode"). **Pre-existing**; raised because it is silent incorrectness on the
advertised mixed-canonical path.

**Issue:** `split_files_by_prefix` computes `processed_kmer` (the canonical form) to
choose the bucket, but writes the **raw** `entry.kmer` into the shard. Per-bucket dedup
then keys on the raw value, so a k-mer and its reverse complement survive as two
records with split counts, and non-canonical k-mers land in an output whose header says
`canonical=true`. The CLI deliberately skips canonical validation for
`--use-prefix-cache` (`src/cli/commands/merge.rs:275`) precisely to allow mixed modes,
and the constructor logs that it is "converting all to canonical mode" — but no
conversion happens.

**Empirical evidence (Probe C):** output `header.canonical=true`, records
`[(1,3), (2717015400176,7), (4128051128137,5)]` — both orientations of one k-mer kept
separately (5+7) instead of a single canonical record with count 12.

**Fix:** store the canonical form when the merge is canonical:
```rust
let stored_kmer = if self.canonical { processed_kmer } else { entry.kmer };
bucket_buffers[prefix].extend_from_slice(&stored_kmer.to_le_bytes());
bucket_buffers[prefix].extend_from_slice(&entry.count.to_le_bytes());
```
Also decide whether `canonical_kmer_u128(...).unwrap_or(entry.kmer)` (`:277`) should
error instead of silently keeping the raw k-mer on canonicalization failure. Add a
mixed-canonical regression asserting reverse-complement pairs collapse to one record.

### CR-03: Failed-bucket shard "preservation" is deleted by RAII Drop on every public path (new in 03-11)

**File:** `src/database/prefix_cache_merge.rs:44-46` (`should_remove_shards`),
`:473-481` (PRESERVING log), `:568-578` (aggregated `Err` promising preservation),
`:1230-1259` (`Drop` removes `shard_paths` + `dir.close()` when `!keep_intermediate`);
the public drop site is `src/database/format.rs:1672`
(`merger.external_sort_merge(&temp_output)?` — the `?` returns and drops `merger`).

**Issue:** 03-11's headline WR-04 closure is that a failed bucket aborts loudly **and
keeps its shards recoverable**. The preservation decision (`should_remove_shards`) and
the error message ("Their shard files are preserved under '<dir>' … for recovery") are
correct *locally*, but the public entry point drops the `ExternalSortMerger` immediately
on `Err`, and `Drop` (default `keep_intermediate=false`) removes every shard and the
whole subtree. The recovery artifact the message points to is deleted milliseconds
after the message is emitted.

**Empirical evidence (Probe A):** `keep_intermediate=false → err contains "preserved",
shard_before_drop=true, shard_after_drop=false, subdir_after_drop=false`;
`keep_intermediate=true → survives`. So the claim holds **only** with `--keep-intermediate`.

**Why the test misses it:** `failed_bucket_aborts_the_merge_with_err`
(`prefix_cache_merge.rs:1335-1376`) asserts `shard.exists()` **while the merger is still
alive** — it never drops the merger before asserting. The integration file explicitly
declines to duplicate the failed-bucket case (`tests/merge_cleanup_tests.rs:502-508`).

**Mitigating facts (stated honestly):** the merge fails loudly, no partial `.rkdb` is
written, and the original input databases are intact — so this is not irreversible loss
of user data by itself. The risk is that an operator who acts on the error message's
recovery promise (e.g. deletes inputs to free disk, believing shards are preserved)
loses data. The defect is that the shipped feature does not do what it explicitly
promises at the moment of failure.

**Fix:** preserve the subtree on a bucket-failure exit, reusing the existing
`keep_intermediate` leak path (the TTL sweep reclaims it later, consistent with D-06's
abort-orphan lifecycle):
```rust
// new field, init false in new():  preserve_on_drop: bool
// in merge_prefix_buckets, just before `return Err(...)` at :573:
self.preserve_on_drop = true;
// in Drop, widen the guard at :1231:
if self.keep_intermediate || self.preserve_on_drop {
    if let Some(dir) = self.merge_temp_subdir.take() { let _ = dir.keep(); }
    return;
}
```
Alternatively, copy the failed bucket's shards to a durable recovery location before
returning `Err`; or, if preservation is not intended by default, correct the error
message and the SUMMARY claim. Extend the unit test to `drop(merger)` before asserting.

## Warnings

### WR-01: Streaming route performs no cross-input compatibility validation; Python silently merges incompatible k-mer sizes

**File:** `src/database/format.rs:1350-1356` (streaming reads only the first header; no
`validate_*` call in `merge_databases_streaming_to_path`, `:1337-1445`);
`pyo3/src/database.rs:1381-1464` (Python `merge` checks existence / `merge_mode` /
`max_memory` but never compatibility). The CLI guards k-mer size unconditionally
(`src/cli/commands/merge.rs:241-272`); the in-memory route validates
(`format.rs:1501`) and prefix-cache validates k-mer size (`:1637`, ctor `:123-128`).
**Pre-existing gap inherited by the unified entry point.**

**Issue:** `merge_databases_to_path` on the streaming route accepts inputs with
different k-mer sizes and silently produces garbage labelled with the first input's k.
The CLI is protected, but `PyDatabase.merge` calls the core directly with no validation,
so Python users get silent corruption where the in-memory route would error.
**Probe D:** `streaming → Ok(k=21, total=4)` on k21+k31; `memory → Err`.

**Fix:** add a header-only compatibility pass to `merge_databases_to_path` before
dispatch — read every input's 42-byte header via `read_header_of`, assert equal
`kmer_size`, and apply the route's canonical policy. Cheap (42 B/input) and makes the
core self-enforcing for both frontends.

### WR-02: Streaming to-path truncates the destination up front; a mid-merge failure leaves a partial file that reads as a valid empty database

**File:** `src/database/format.rs:1390-1395` (`File::create(output_path)` + placeholder
header with `total_kmers=0`), `:1402-1406` (`Err` propagates, partial file remains),
`:1412-1424` (header rewrite only on success). The prefix-cache route is atomic via
rename (`:1681-1700`) except the EXDEV `fs::copy` fallback (`:1691-1692`), which can
also leave a partial destination. **New failure-path behavior in 03-10** (the old
accumulating body never touched the destination on failure).

**Issue:** the T-03-40 comment claims "a partial output can never be mistaken for a
previous merge's," but the placeholder header is a *valid-looking empty database*
(magic/version OK, `total_kmers=0`), so a truncated file can be mistaken for a
successful empty merge. Any pre-existing output at `-o` is destroyed before success.
This violates CONVENTIONS.md's write-temp-then-persist principle and is inconsistent
with the prefix-cache route's atomicity.

**Fix:** stream into a process-unique temp sibling (the RAII-subdir machinery already
exists), then rename onto the destination after the final header rewrite + `sync_all`;
reuse the EXDEV fallback for the rename. At minimum, remove the partial destination on
the error path.

### WR-03: `StreamingMergeIterator` takes `pending_error` immediately, so its termination guard is unreachable and iteration after an error silently truncates

**File:** `src/database/streaming_merge.rs:440-445` (top-of-`next` guard) vs
`:484-499` (error branch sets then immediately `.take()`s `pending_error`).
**Pre-existing (03-01); latent** — production callers abort via `?`
(`format.rs:1403`), so no current impact.

**Issue:** after returning `Err`, `pending_error` is `None` and the heap / `current_kmer`
are untouched, so the next `next()` resumes draining the other runs and silently
excludes the failed run's remaining records. The documented termination ("The iterator
is then finished", `:437-439`) never happens; the guard at `:440-445` is dead code.

**Fix:** leave `pending_error` set (return a reconstructed/cloned error) and add a
`terminated` flag so subsequent calls observe termination and the existing guard fires;
or remove the dead guard and document that callers must stop on the first `Err`.

### WR-04: Impossible-state guard `if prefix < self.num_buckets` (and a silent-drop else)

**File:** `src/database/prefix_cache_merge.rs:284`.
**Category:** necessity

**Issue:** `get_prefix_4mer` (`:892-895`) returns `kmer & 0xFF` ∈ [0,255];
`num_buckets = 1 << 8 = 256` (`:98`) with `prefix_bits: 8` hardcoded (`:150`). The
guard is therefore **always true for any input** — the mask is arithmetic, so it holds
even for adversarial k-mers (not a trust-boundary guard). The guarded state cannot
occur. Worse, there is no `else`: if `num_buckets` ever became configurable below 256,
k-mers would be **silently dropped**.

**Fix:** remove the branch (keep the invariant in a comment), or turn the `else` into an
explicit error if `num_buckets` is ever made configurable.

### WR-05: Impossible `None` arm of `merge_temp_subdir_path()` reintroduces the flat fixed-name collision it was meant to remove

**File:** `src/database/format.rs:1668-1670`; `src/database/prefix_cache_merge.rs:181-187`
(the function's own doc: "or `None` once it has been taken") and `:1236` (the only
`.take()`, in `Drop`'s `keep_intermediate` branch).
**Category:** necessity

**Issue:** `merge_temp_subdir` is `Some` from construction (`:150`) and is only taken in
`Drop`. During a live merge `merge_temp_subdir_path()` is always `Some`, so the `None`
arm is an impossible-state guard. Its fallback writes a fixed-name
`external_sort_merge_output.tmp` into the shared `temp_dir` — exactly the T-03-06
collision class D-06 removed — in a state that cannot occur.

**Fix:** replace the `None` arm with `unreachable!()`/`expect()` documenting the
invariant, or restructure to borrow the subdir path directly.

### WR-06: `MERGE_CHUNK_PREFIX` sweep branch has no writer in the tree or history (phantom requirement)

**File:** `src/database/temp_lifecycle.rs:66-68` (`MERGE_CHUNK_PREFIX`) and `:162-163`
(sweep branch); module doc claims at `:26-27` and `:112-113`.
**Category:** necessity

**Issue:** the doc asserts the streaming path leaves both `rustkmer_sort_*.chunk` and
`rustkmer_merge_*.chunk` files, but the only production `TempFileManager::new` call uses
`operation="sort"` (`src/database/streaming_merge.rs:266`); the only other is `"test"`
(`:581`, test-only). `git log --all -S '"merge"' -- src/database/streaming_merge.rs` is
empty — a `"merge"` operation never existed. The sweep branch guards against orphans
that cannot occur (generality without instantiation).

**Fix:** drop the `MERGE_CHUNK_PREFIX` constant + branch half and correct the module
doc, or explicitly document it as forward-looking for a planned writer. Low harm, but
the doc claim is currently false.

## Info

### IN-01: Dead, non-saturating accumulator `_total_input_kmers`

**File:** `src/database/format.rs:1474`, `:1519`.
**Issue:** accumulated with `+= count as u64` but never read; non-saturating (a
debug-overflow panic is theoretically reachable with crafted counts summing past 2^64,
while other routes use `saturating_add`). Pre-existing, unchanged.
**Fix:** remove the accumulator, or use `saturating_add` for consistency.

### IN-02: Misleading floor log "(set by the user's max_memory budget)"

**File:** `src/database/format.rs:1626-1632`.
**Issue:** the log says the per-bucket buffer floor is "set by the user's max_memory
budget," but the floor is the constant `PREFIX_CACHE_MIN_BUFFER_MB` (`:36`), not
user-set; the budget sets the pre-floor value.
**Fix:** reword to "(constant floor; the user's max_memory budget sets the pre-floor value)".

### IN-03: RSS measurement validity depends on an unenforced `--test-threads=1`

**File:** `tests/merge_bounded_memory_tests.rs:49-54`, `:292-396`.
**Issue:** `VmRSS` is process-global; the test's doc requires `--test-threads=1` but
nothing enforces it. `cargo test`'s default parallelism lets sibling tests' allocations
contaminate the 6.4 MB peak bound → flake risk. (Test-reliability note, permitted by the
contract.)
**Fix:** isolate the measurement in its own test binary, or add a shared serial guard.

### IN-04: Redundant double `merge_prologue` in the `merge_databases` shim

**File:** `src/database/format.rs:991-1049` → `:1079-1124`.
**Issue:** the shim calls `merge_prologue`, then delegates to `merge_databases_to_path`
which calls it again — two orphan sweeps + two empty guards per shim merge, and the
shim creates its own RAII subdir in addition to the merger's. Documented as harmless
(TTL protects fresh dirs); the second sweep cannot reclaim anything the first did not.
**Fix:** drop the shim's own prologue (to-path re-guards), or note the redundancy is
intentional.

### IN-05: Per-bucket count accumulation is non-saturating, unlike the other routes

**File:** `src/database/prefix_cache_merge.rs:659` (`*kmer_counts.entry(kmer).or_insert(0)
+= count`) and `:788` (`current_count += top.count`, `current_count: u32` at `:781`).
**Issue:** the in-memory route (`format.rs:1518`) and the streaming iterator
(`streaming_merge.rs:509`) use `saturating_add`, but the per-bucket paths use plain `+=`
on `u32`. A single k-mer whose summed count exceeds `u32::MAX` would wrap (release) or
panic (debug) here while other routes saturate — a cross-route divergence at an extreme
threshold (~4.29e9 observations of one k-mer). Pre-existing, unchanged by 03-11.
**Fix:** use `saturating_add` in both per-bucket paths for consistency.

## Prior Findings — Re-Examination

Re-examined against current source (prior review `d467dc5`, 2026-10-07):

| Prior ID | Status now | Evidence |
|---|---|---|
| CR-01 (endianness heuristic) | **Closed** (03-07, pre-this-scope) | `read_from` is plain LE, `format.rs:381-389`; regression test `:1974-1993` pins counts ≥ 1M. |
| CR-02 (no bounded route) | **Substantive half closed** by 03-10 | Streaming writer `format.rs:1337-1445` is O(chunk); chunk-derived RSS bound test; header-only reads; prefix-cache rename handoff. Residual: `merge_databases` shim materializes by documented design. |
| WR-01 (admission model ~3–4× low) | **Addressed** | `INMEMORY_BYTES_PER_KMER = 96` (`format.rs:81`) with documented `32N+64U..32N+68U` band, pinned by `merge_routing_tests`. |
| WR-02 (`merge_mode` ignored under prefix-cache) | **Deferred, now surfaced** | `log::warn!` `format.rs:1207-1215` + deferral comment `:1190-1206`. D-02 re-ordering still open (acknowledged). |
| WR-03 (golden sha256 drift) | **Not re-examined** | `tests/golden_sha256_tests.rs` outside this scope. |
| WR-04 (bucket failure swallowing) | **Swallowing closed; recovery broken** | Loud `Err` `prefix_cache_merge.rs:568-578`, but preservation defeated by Drop → **CR-03**. |
| WR-05 (`parse_memory_size` overflow) | **Closed** | `checked_mul` `merge.rs:516-535`; boundary tests `:656-697`. |
| WR-06 (empty-input guard) | **Closed** | `merge_prologue` `format.rs:1124-1145`, first statement of both entry points. |
| WR-07 (`use_streaming` dead field) | **Addressed by documentation** | `merge_config.rs:14-31` "ACCEPTED AND IGNORED" with retention rationale. |
| WR-08 (whole-bucket read) | **Closed** | 2 MB block copy `prefix_cache_merge.rs:928`, `:950-969`; `data_size` from bytes written. |
| IN-01 (1 GB floor) | **Closed** | `PREFIX_CACHE_MIN_BUFFER_MB = 1` `format.rs:36` (residual wording → IN-02). |
| IN-02 (stale clippy entry) | Out of source scope | Planning artifact. |
| IN-03 (`total_kmers` two meanings) | **Carried** | Unchanged by 03-10/03-11; `MergeSummary.total_kmers` is record count. |

## Deliberately Not Raised

- **Per-bucket hashmap `read_to_end`** (whole shard into RAM): performance, explicitly
  out of WR-08 scope in 03-11; not a correctness issue.
- **Chinese comments** in `prefix_cache_merge.rs`: the CJK gate (`tests/cjk_check.rs`)
  excludes comments.
- **`unwrap()` in test files:** excluded by the reviewer contract.
- **`Hybrid` match arms** in `merge_databases` / `to_path`: required by enum
  exhaustiveness, not cargo-cult.
- **Python `merge` accepting a single input** (CLI requires ≥ 2): degenerate but valid;
  the core handles it.
- **`resolve_depth` `not_an_array` tooling deviation** noted in the prior review: a GSD
  bug, not a source issue; depth was supplied as `standard` by the task.

---

_Reviewed: 2026-12-20T08:35:44Z_
_Reviewer: gsd-code-reviewer (advisory execute:post)_
_Depth: standard_
