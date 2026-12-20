---
phase: 03-memory-safety
plan: 10
subsystem: database
tags: [rust, rkdb, merge, streaming, bounded-memory, cr-02, g2b, wr-05, wr-02, pyo3, tdd]

# Dependency graph
requires:
  - phase: 03-memory-safety
    provides: "Plan 03-09's `read_header_of` (42-byte header read), `estimate_total_kmers`, `estimated_bytes_for_route` with `INMEMORY_BYTES_PER_KMER = 96`, the hoisted empty-input guard, and the RAII-subdir prefix-cache intermediate — the primitives this plan's bounded writer stands on"
  - phase: 03-memory-safety
    provides: "Plans 03-01/03-07's nonexistent-`temp_dir` route probe and its two-part error signature (`Failed to create temp file` + the missing directory's name) — reused verbatim as the route proof in the new binary"
  - phase: 03-memory-safety
    provides: "Plan 03-02's `create_merge_temp_subdir` / `sweep_stale_merge_dirs` / `DEFAULT_MERGE_TEMP_TTL` / `MERGE_TEMP_PREFIX` — the sweep the shared prologue keeps on every route"
  - phase: 03-memory-safety
    provides: "03-VERIFICATION.md gap G2b (= CR-02's substantive half) plus 03-REVIEW.md WR-05 and WR-02 — the findings this plan closes or defers"
provides:
  - "`RKDatabase::merge_databases_to_path(input_paths, config, output_path) -> ProcessingResult<MergeSummary>` — the bounded entry point both front-ends now call; a production merge never holds the merged dataset in RAM"
  - "`pub struct MergeSummary { kmer_size, total_kmers, canonical, sorted }` — exactly the header fields the CLI/Python report, so no materialized database is needed to print four values"
  - "Streaming route writes `.rkdb` bytes entry by entry (placeholder header, then seek-back rewrite with real counts, `file_size` still 0); working set O(chunk_size), measured peak delta 49,152 B at N=1,000,000 with chunk_size pinned to 50,000"
  - "Prefix-cache handoff is an O(1) `std::fs::rename` of the completed `.rkdb` onto the destination (EXDEV falls back to a bounded `fs::copy` + remove), performed while the merger's RAII subdir is still alive"
  - "`merge_prologue` (empty-input guard + orphan sweep) called as the FIRST statement of BOTH public entry points — exactly one sweep call site, and every route sweeps, including in-memory"
  - "`resolve_merge_route` shared by both entry points — a budget cannot select different implementations for the to-path and in-RAM forms (T-03-39); WR-02's dual meaning of `merge_mode` under `use_prefix_cache` is named with a `log::warn!`, the rejection re-ordering explicitly deferred"
  - "`merge_databases` documented as MATERIALIZING; its streaming/prefix-cache branches delegate to the to-path writer into a process-unique temp file and read it back — the read-back is the materialization, not a second merge"
  - "WR-05 closed: `parse_memory_size`'s four unit multipliers are `checked_mul` chains mapping overflow onto the existing `Memory size too large (maximum 1TB)` Err — no panic reachable from Python's `max_memory=`"
  - "`tests/merge_bounded_memory_tests.rs` — 6 behavioural gates incl. the peak-RSS measurement demonstrated RED (48,795,648 B) against the restored accumulating body"
affects: [phase-04-benchmark, merge-routing, MERGE-01, MERGE-02, MERGE-03, MERGE-04, DENSE-02, T-03-37, T-03-38, T-03-39, T-03-40, deferred-items]

# Actuals (#2632) — pairs with the plan's `estimate` to calibrate future estimates.
# Same estimateTokens scale (chars/4 over the realized diff), never a harness token count.
actuals:
  tokens: 18230
  tasks: 3
  commits: 4

# Commit ledger — MEASURED with `git rev-list --count`, never narrated (#3968).
commits: 4
plan_head_before: 6cc4f66
# Post-TASK state (all three task commits). The plan-metadata commit carrying
# this file is its child; a commit cannot contain its own hash.
plan_head_after: 66e6214

# Tech tracking
tech-stack:
  added: []
  patterns:
    - "Path-shaped public entry + materializing shim: `merge_databases_to_path` writes the output as the merge yields it; `merge_databases` keeps its `RKDatabase` contract by delegating and reading the result back. The materialization is documented as the price of the return type, not hidden"
    - "Shared prologue, shared route resolver: startup invariants (guard + sweep) and the route decision each live in ONE private fn called by both public entry points, so no route can opt out and no budget can route the two surfaces differently"
    - "Placeholder-then-seek-back header: the streaming writer emits a zero-count header up front and rewrites the two count fields after the iterator drains; every other field — including `file_size: 0` — is byte-identical to `from_kmer_pairs`"
    - "Rename handoff inside the RAII owner's lifetime: the prefix-cache output is renamed onto the destination BEFORE the merger (and its TempDir) drops; returning first would let Drop reclaim the file"
    - "Peak, not endpoint, memory measurement: a 500 us VmRSS poll thread runs DURING the merge, because an accumulator dropped before return is invisible to a post-read"
    - "The bound is derived from the pinned chunk size, never from N: `RSS_BOUND_BYTES = 4 * CHUNK_ENTRIES * size_of::<KmerEntry>()` with `chunk_size: CHUNK_ENTRIES` pinned on the measured config"

key-files:
  created:
    - "tests/merge_bounded_memory_tests.rs — 6 tests: peak-RSS measurement (linux-gated, --test-threads=1), DENSE-02 header field-by-field parity, three-route byte identity, route-probe survival through to_path, in-memory orphan sweep, prefix-cache no-intermediate"
  modified:
    - "src/database/format.rs — MergeSummary (pre-existing partial work kept/completed); merge_databases_to_path; merge_prologue; resolve_merge_route; merge_databases_streaming_to_path (entry-by-entry writer); merge_databases_prefix_cache_to_path (rename handoff + EXDEV fallback); merge_databases becomes the documented materializing shim"
    - "src/cli/commands/merge.rs — execute_merge calls merge_databases_to_path, reports from MergeSummary, every user-facing label byte-identical, destination announced before the merge; parse_memory_size checked_mul chains (WR-05) + one new overflow test"
    - "pyo3/src/database.rs — PyDatabase::merge calls merge_databases_to_path; the separate save step and its `Failed to save merged database to {}` error path are gone; docstring updated; no new kwarg/class/attribute, both kwargs stay keyword-only"

key-decisions:
  - "The pre-existing 36-line uncommitted `MergeSummary` definition in format.rs matched the plan's Part C spec and was KEPT and completed, not duplicated or reverted (per the dispatch instruction)"
  - "src/database/streaming_merge.rs needed NO change (Part E confirmed by full read): the iterator already yields one (u128, u32) pair at a time; the O(dataset) accumulation lived in format.rs, not in the iterator. It is listed in the plan's files_modified but is byte-identical to HEAD"
  - "The sweep + empty-input guard live in `merge_prologue`, called first by BOTH entry points. The earlier shape (sweep at the top of to_path alone, in-memory on its old body) cannot satisfy 'one sweep call site' and 'every route sweeps' simultaneously; the prologue can. The shim path therefore sweeps twice at runtime (harmless: the second finds nothing stale) while the source keeps exactly one call site"
  - "WR-02 is named, not re-ordered: with `use_prefix_cache`, a non-auto `merge_mode` now emits one `log::warn!` explaining that it selects the PER-BUCKET strategy inside ExternalSortMerger, not the route, and that the D-02 rejection is unreachable on that path. Actually rejecting `merge_mode='memory'` there is a behaviour change for every existing prefix-cache caller and is recorded as a deferral, not acted on"
  - "The prefix-cache rename has an EXDEV-only fallback to `std::fs::copy` + `remove_file`: temp_dir and output may live on different filesystems, the pre-plan read-back-then-write path worked across them, and a bare rename would regress that. The fallback streams with a bounded buffer, so the memory bound and the no-intermediate property both survive"
  - "The shim's temp result lives in a process-unique RAII subdir when one can be created; otherwise a pid+nanos+atomic-seq-unique name directly in config.temp_dir, best-effort removed on success and failure alike (two concurrent shim merges can no longer overwrite each other — T-03-06's class)"
  - "The measurement samples PEAK VmRSS on a poll thread during the merge. The plan's literal before/after endpoint read was tried first and went RED at only 16,773,120 B under the mutation — the accumulator is dropped before return, so the endpoint sees allocator-retained residue, not the ~64 MB true peak. Peak sampling is the measurement that matches the test's name and the plan's ~64,000,000 B expectation (Deviation 1)"
  - "Routing log lines moved into resolve_merge_route with byte-identical text and order (including the explicit-streaming double DEBUG line and the unconditional 'Routing to streaming merge' info), so log-scraping consumers and existing tests see the same output per merge"

patterns-established:
  - "A memory bound is a discriminator only if the two implementations land on opposite sides of it: post-fix O(chunk) ~1.6 MB working set vs pre-fix O(N) 64 MB peak, threshold 6.4 MB derived from the pinned chunk — and the RED run is recorded as a NUMBER"
  - "Route claims are proved by observed side effect (the nonexistent-temp_dir probe with its two-part error signature), never assumed from config flags"
  - "Byte-identity tests state their actual scope: after the shim delegation, the streaming/prefix-cache arms verify the shim's read-write round trip is lossless; the pre-plan header is guarded separately against from_kmer_pairs"

requirements-completed: [MERGE-01, MERGE-02, MERGE-04]

# Coverage metadata (#1602)
coverage:
  - id: D1
    description: "Streaming merge of 1,000,000 k-mers with chunk_size pinned to 50,000 adds < 6,400,000 B peak resident memory; measurement demonstrated RED against the restored accumulating body"
    requirement: "MERGE-01"
    verification:
      - kind: integration
        ref: "tests/merge_bounded_memory_tests.rs#streaming_merge_peak_memory_is_bounded_by_chunk_not_dataset (cargo test --test merge_bounded_memory_tests -- --test-threads=1 --nocapture)"
        status: pass
      - kind: other
        ref: "mutation: accumulating body restored in merge_databases_streaming_to_path -> RED peak delta 48,795,648 B vs 6,400,000 B bound; reverted, git diff src/database/format.rs empty"
        status: pass
    human_judgment: false
  - id: D2
    description: "Streaming output header equals from_kmer_pairs' header field for field, including file_size == 0 (DENSE-02); golden fixtures unchanged"
    requirement: "MERGE-02"
    verification:
      - kind: integration
        ref: "tests/merge_bounded_memory_tests.rs#streaming_to_path_header_equals_the_from_kmer_pairs_header_field_for_field"
        status: pass
      - kind: integration
        ref: "tests/golden_sha256_tests.rs (5 passed; tests/fixtures golden .rkdb files unmodified)"
        status: pass
    human_judgment: false
  - id: D3
    description: "merge_databases_to_path and merge_databases produce byte-identical .rkdb on all three routes (shim round-trip lossless; in-memory arm exercises genuinely different code)"
    requirement: "MERGE-02"
    verification:
      - kind: integration
        ref: "tests/merge_bounded_memory_tests.rs#to_path_and_in_ram_entry_points_agree_byte_for_byte"
        status: pass
    human_judgment: false
  - id: D4
    description: "The 03-01 nonexistent-temp_dir route probe still flips outcomes through merge_databases_to_path (merge_routing_tests not made vacuous)"
    requirement: "MERGE-02"
    verification:
      - kind: integration
        ref: "tests/merge_bounded_memory_tests.rs#streaming_route_probe_survives_the_to_path_entry_point"
        status: pass
      - kind: integration
        ref: "tests/merge_routing_tests.rs (33 passed post-refactor)"
        status: pass
    human_judgment: false
  - id: D5
    description: "In-memory route through merge_databases_to_path still sweeps a backdated stale orphan (MERGE-03 preserved via merge_prologue; one sweep call site)"
    requirement: "MERGE-01"
    verification:
      - kind: integration
        ref: "tests/merge_bounded_memory_tests.rs#in_memory_route_still_sweeps_stale_orphans"
        status: pass
      - kind: integration
        ref: "tests/merge_cleanup_tests.rs (26 passed)"
        status: pass
    human_judgment: false
  - id: D6
    description: "Prefix-cache rename handoff leaves no external_sort_merge_output.tmp in the shared temp_dir or any RAII subdir; the subdir itself is dropped on return"
    requirement: "MERGE-01"
    verification:
      - kind: integration
        ref: "tests/merge_bounded_memory_tests.rs#prefix_cache_to_path_leaves_no_intermediate_behind"
        status: pass
    human_judgment: false
  - id: D7
    description: "parse_memory_size cannot panic on overflow from either surface: four real boundary inputs return the existing 'too large' Err; the over-usize parser path keeps its different 'Invalid number' message; 1KB still Ok(1024) (WR-05)"
    requirement: "MERGE-04"
    verification:
      - kind: unit
        ref: "src/cli/commands/merge.rs#parse_memory_size_rejects_an_overflowing_size_without_panicking (cargo test --lib parse_memory_size: 1 passed)"
        status: pass
    human_judgment: false
  - id: D8
    description: "Python surface routes through the same bounded core (MERGE-04): PyDatabase::merge calls merge_databases_to_path, both crates compile clean under -D warnings; the save-failure semantic change has NO Python-level assertion"
    requirement: "MERGE-04"
    verification:
      - kind: other
        ref: "cd pyo3 && cargo clippy --all-targets -- -D warnings (exit 0); grep gates: merge_databases_to_path present, write_to_file absent outside comments, 'Merge operation failed' prefix preserved, pyo3/tests/ untouched"
        status: pass
    human_judgment: true
    rationale: "The installed pyrustkmer.so is a prebuilt artifact and no plan in this phase may run pytest or maturin, so the semantic change (save folded into merge; 'Failed to save merged database to {}' error path removed) cannot be asserted at the Python level until the extension is rebuilt from source after the deferred pyo3/pyproject.toml python-source fix. Compile gate + Rust-side byte-identity/header tests are the available evidence; a human must sign off on the residual."

# Metrics
duration: 24min
completed: 2026-12-20
status: complete
---

# Phase 03, Plan 10 Summary

**Streaming merge writes the merged `.rkdb` entry by entry through a new bounded `merge_databases_to_path` entry point both front-ends call — peak RSS growth measured at 49,152 B for 1,000,000 k-mers (bound 6,400,000 B, chunk-derived), demonstrated RED at 48,795,648 B against the restored pre-fix accumulator — with the prefix-cache handoff now an O(1) rename and `parse_memory_size` overflow-proof (WR-05)**

## Performance

- **Duration:** 24 min
- **Started:** 2026-12-20T07:21:27Z
- **Completed:** 2026-12-20T07:45:30Z
- **Tasks:** 3
- **Files modified:** 4 (3 modified + 1 created; `src/database/streaming_merge.rs` inspected and confirmed unchanged)

## Accomplishments

- **G2b closed (the substantive half of CR-02):** `merge_databases_streaming_to_path` consumes the merge iterator once, writing each `(kmer, count)` straight to a `BufWriter`; the `sorted_kmers: Vec<(u128, u32)>` accumulator and the third full copy via `from_kmer_pairs` are gone from the streaming route. The header is a placeholder up front, seeked back and rewritten with the real counts after the drain — every other field identical to `from_kmer_pairs`, `file_size` still 0.
- **Both production surfaces are bounded:** CLI `execute_merge` and `PyDatabase::merge` call `merge_databases_to_path` and report from `MergeSummary`; neither materializes the merged dataset. `merge_databases` remains for library callers, loudly documented as MATERIALIZING, its streaming/prefix-cache branches delegating to the to-path writer and reading the result back.
- **Prefix-cache handoff is a rename:** the completed `.rkdb` is moved onto the destination while the merger's RAII subdir is alive; nothing is read into RAM, nothing is left behind (test-proven). EXDEV falls back to a bounded streaming copy.
- **MERGE-03 preserved on every route:** `merge_prologue` (guard + sweep) is the first statement of both entry points — one sweep call site in the source, and the in-memory route's orphan reclamation is now test-observed, not just grep-asserted.
- **WR-05 closed:** all four unit multipliers in `parse_memory_size` are `checked_mul` chains; the four real overflow boundaries (`18446744073709551615KB`, `17592186044416MB`, `17179869184GB`, `16777216TB`) return the existing `too large` Err instead of panicking — the panic was reachable from Python's `max_memory=`.
- **WR-02 named, deferral recorded:** a `log::warn!` now explains the dual meaning of `merge_mode` under `use_prefix_cache`; re-ordering the D-02 rejection is explicitly deferred (behaviour change needing its own decision).
- **Full suite green:** `cargo test` 551 passed / 0 failed / 3 ignored (pre-existing ignores), including the new binary's 26 (6 plan tests + 20 `mod common` tests); clippy `-D warnings` clean on root and `pyo3/`.

## The measurement (recorded as numbers, per the plan's output contract)

- **GREEN (post-fix):** `rss_delta_bytes=49152` (peak) and `rss_endpoint_delta_bytes=49152`, against `rss_bound_bytes=6400000`, `chunk_size=50000` (pinned), `budget_bytes=95999999` (derived: `estimated_bytes_for_route(InMemory, 1_000_000) = 96,000,000`, budget = estimate − 1, asserted to be exceeded), `n=1000000`. Output file verified = 42 + N×20 bytes, header `total_kmers == N`.
- **RED (mutation, accumulating body restored):** peak `rss_delta_bytes=48795648` — **7.6× over the 6,400,000 B bound**, test FAILED as required. The theoretical pre-fix peak is `2 × 1,000,000 × 32 = 64,000,000 B`; the measured 48.8 M is below that because ~16 M of fixture-build residue already sits in the baseline and is reused by the allocator arena (the endpoint-only run under the same mutation showed exactly that residue: 16,773,120 B). Same order, same side of the bound, O(N) not O(chunk).
- **Endpoint-only RED (plan's literal before/after method, tried first):** `rss_delta_bytes=16773120` vs 6,400,000 — RED, but under-reporting the true peak because the accumulator is dropped before the post-read. This is why the measurement samples peak on a 500 µs poll thread during the merge (Deviation 1).
- Mutation reverted afterwards: `git diff src/database/format.rs` empty; plan-scoped `git status --porcelain` clean.

## Task Commits

Each task was committed atomically:

1. **Task 1: bounded entry point + streaming writer + prologue/resolver + rename handoff** - `36972bc` (feat)
2. **Task 2: CLI + PyO3 front-ends on to_path; WR-05 checked_mul parser** - `bbd57d6` (feat)
3. **Task 3: merge_bounded_memory_tests.rs — 6 behavioural gates incl. the RED-proven measurement** - `66e6214` (test)

**Plan metadata:** the commit carrying this SUMMARY (child of `66e6214`).

## Files Created/Modified

- `tests/merge_bounded_memory_tests.rs` (created) — the 6 gates: peak-RSS measurement, DENSE-02 header parity, three-route byte identity, probe survival, in-memory sweep, no-intermediate handoff.
- `src/database/format.rs` — `MergeSummary` (partial work kept), `merge_databases_to_path`, `merge_prologue`, `resolve_merge_route`, `merge_databases_streaming_to_path`, `merge_databases_prefix_cache_to_path`, materializing shim.
- `src/cli/commands/merge.rs` — `execute_merge` on the bounded entry point (labels byte-identical, destination announced pre-merge); `parse_memory_size` `checked_mul`; one new overflow test.
- `pyo3/src/database.rs` — `PyDatabase::merge` on the bounded entry point; save step folded in; docstring updated; kwargs untouched.
- `src/database/streaming_merge.rs` — **unchanged** (Part E: iterator already yields one pair at a time).

## Decisions Made

See frontmatter `key-decisions`. The load-bearing ones: prologue shape (one sweep site AND every route sweeps), rename inside the RAII owner's lifetime with an EXDEV-only bounded fallback, peak-not-endpoint measurement, and WR-02 named-but-not-re-ordered.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 2 - Missing Critical] Peak-sampling measurement instead of endpoint-only before/after**
- **Found during:** Task 3 step 7 (prove the measurement can fail)
- **Issue:** The plan's literal before/after VmRSS read cannot observe the pre-fix peak: the restored accumulator (`sorted_kmers` + `from_kmer_pairs` Vec) is dropped before `merge_databases_streaming_to_path` returns, so the post-read sees only allocator-retained residue. Observed endpoint RED was 16,773,120 B — not the ~64,000,000 B the plan requires the SUMMARY to record, and a weak discriminator.
- **Fix:** Added a 500 µs VmRSS poll thread running DURING the merge; the asserted `rss_delta_bytes` is now peak − baseline (endpoint delta printed alongside). Mutation then went RED at **48,795,648 B** (7.6× the bound; the gap to the theoretical 64 M is ~16 M of baseline fixture residue reused by the arena — recorded above). Post-fix GREEN peak: 49,152 B.
- **Files modified:** tests/merge_bounded_memory_tests.rs
- **Verification:** RED and GREEN runs both recorded with numbers; all 26 tests pass; clippy clean.
- **Committed in:** 66e6214

**2. [Rule 2 - Missing Critical] EXDEV fallback for the prefix-cache rename handoff**
- **Found during:** Task 1 (PrefixCache arm)
- **Issue:** A bare `std::fs::rename` fails with EXDEV when `temp_dir` and `output_path` are on different filesystems (`--temp-dir` on a scratch mount, `-o` elsewhere). The pre-plan read-back-then-write path worked across filesystems; a bare rename would silently regress that configuration.
- **Fix:** Rename first (O(1) common case); on `ErrorKind::CrossesDevices` only, fall back to `std::fs::copy` (bounded streaming buffer, never holds the dataset) + `remove_file` of the source. Other rename errors propagate.
- **Files modified:** src/database/format.rs
- **Verification:** `prefix_cache_to_path_leaves_no_intermediate_behind` + three-route byte identity pass; clippy clean.
- **Committed in:** 36972bc

**3. [Rule 1 - Lint/Quality] Compile-time gate for CHUNK_ENTRIES < N**
- **Found during:** Task 3 verification (clippy root)
- **Issue:** `assert!(CHUNK_ENTRIES < N, ...)` trips `clippy::assertions_on_constants` under `-D warnings` (both operands are consts).
- **Fix:** Moved to a module-level `const _: () = assert!(CHUNK_ENTRIES < N);` — a stronger, compile-time guarantee of the same property.
- **Files modified:** tests/merge_bounded_memory_tests.rs
- **Verification:** clippy root exit 0; binary 26/26 pass.
- **Committed in:** 66e6214

---

**Total deviations:** 3 auto-fixed (2 missing critical, 1 lint/quality)
**Impact on plan:** All three preserve or strengthen the plan's intent — the measurement now actually discriminates (the plan's binding requirement), cross-filesystem merges keep working, and the lint gate is clean. No scope creep; no public API added beyond the plan's artifacts.

## Issues Encountered

- **Pre-existing unrelated working-tree state:** `src/cli/args.rs`, `src/cli/commands/mod.rs`, `src/lib.rs`, `src/main.rs` carry uncommitted unrelated changes, and `tests/fixtures/profile/`, `tests/fixtures/smudgeplot/` are untracked unrelated directories. They were left untouched and uncommitted. Consequently the plan's literal acceptance "`git status --porcelain src/` prints nothing" cannot hold on this shared working tree; the verified equivalent is that the **plan-scoped** files (`format.rs`, `streaming_merge.rs`, `merge.rs`, `pyo3/src/database.rs`) are porcelain-clean after the mutation revert, and the golden `.rkdb` fixtures are unmodified (the two untracked fixture dirs are not golden files).
- **`dev` is the configured protected base branch**, but the orchestrator dispatched ISOLATION=none sequential execution on this working tree (all nine prior plans committed here); commits proceeded on `dev` with the mandated inline author, staging only declared plan paths via `gsd-tools query commit`.
- The plan's line-number references (e.g. `:870`, `:891`, `:447`, `:1443`) predate 03-09's edits; the actual sites were located by symbol search and the changes applied there.

## MERGE-04 residual (recorded, not resolved — per plan Task 2 step 7)

`pyo3/tests/test_database_merge.py` was **not modified and not run**. The installed `pyrustkmer.so` is a prebuilt artifact; a pytest run after this Rust change would assert against code that no longer exists on disk — a green that means nothing. No plan in this phase may run pytest or maturin (03-VALIDATION's two pre-existing pyo3 defects remain in `deferred-items.md`: the `python-source = "."` misconfiguration and the structural `--cov-fail-under=80` failure).

**The semantic change this leaves unasserted at the Python level:** `PyDatabase::merge` previously called `merge_databases` then `write_to_file`, so a save failure raised `Failed to save merged database to {output}`. After this plan the save is inside the merge and that message is gone — a save failure is a merge failure under the single `Merge operation failed: {core message}` prefix. No Python assertion distinguishes the old shape from the new one, and none can until the extension is rebuilt from source. The Rust-side evidence is `to_path_and_in_ram_entry_points_agree_byte_for_byte` and `streaming_to_path_header_equals_the_from_kmer_pairs_header_field_for_field`, plus the pyo3 `-D warnings` compile gate. Coverage D8 carries `human_judgment: true` for this reason.

## User Setup Required

None - no external service configuration required.

## Next Phase Readiness

- G2b closed: a production merge (CLI or Python) never holds the merged dataset in RAM; the bound is measured, not modelled, and the measurement has been seen red.
- Phase 03's merge subsystem now has one bounded core, two front-ends on it, and behavioural gates for every route invariant the source-shape greps could not observe.
- Remaining phase-level item: the MERGE-04 Python-execution validation stays deferred until the pyo3 build defects are fixed (tracked in `deferred-items.md`); 03-VALIDATION's PARTIAL approval reflects that, not this plan's Rust-side work.
- WR-02's rejection re-ordering is an explicit deferral for a future decision, named in the code and in this summary.

---
*Phase: 03-memory-safety*
*Completed: 2026-12-20*
