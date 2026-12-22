---
gsd_state_version: "1.0"
milestone: v1.0
current_phase: 05
current_phase_name: Counting Throughput Optimization
status: verified
stopped_at: Phase 05 verified + CRR rustkmer-only MEASURED (option 2) — procRSS 36.752 GiB beats jellyfish ref 45.19 (0.813×), wall 1.841×; BENCH-02 formal closure still pending fair both-tools verdict (D-04)
last_updated: "2026-12-22T11:16:21.000Z"
last_activity: 2026-12-22
last_activity_desc: Phase 05 CRR rustkmer-only measurement (option 2) — real procRSS 36.752 GiB (0.813× jellyfish ref), wall 1659.68s (1.841×); projection 36.116 HOLDS; memory criterion empirically supported, formal fair verdict still user-scheduled
state_head: 1e5c22c16326a89577df65d6ba373821abaf1df8
progress:
  total_phases: 5
  completed_phases: 4
  total_plans: 16
  completed_plans: 13
  percent: 81
milestone_name: milestone
---

# Project State

## Project Reference

See: .planning/PROJECT.md (updated 2026-06-30)

**Core value:** Count, query, and merge k-mers at genome scale within practical memory — fast and lean enough to compete with best-in-class tools, from both the CLI and Python.
**Current focus:** Phase 5 — Counting Throughput Optimization

## Current Position

Phase: 05 (Counting Throughput Optimization) — EXECUTED + VERIFIED (BENCH-02 human_needed)
Plan: 4/4 executed
Total Plans in Phase: 4
Status: Phase 05 implementation complete + verified (gsd-verifier 14/15 must-haves, 0 gaps, 0 overrides; SECURED threats_open 0; VALIDATED nyquist_compliant; code review 0 crit/high, 1 med P5-M1 + 4 low deferred). Compact A1' lock-free table replaces sharded DashMap (Dense k≤32) + 256-prefix-bucketed sorted write (gate FIRED). Full suite 639/0/3, golden 5/5 unchanged, differential 18/0, clippy 0, byte-identity micro sha 9c3c20a6. 4M slice: counting peak 9.309 GiB (validates 9 B/slot×2^30 model), bucketed process RSS 9.082 GiB, wall 79.28s (keys-only 122.24s). CRR1936095 rustkmer-only MEASURED (option 2, user-scheduled; 05-CRR-MEASUREMENT.md): real process peak RSS 36.752 GiB (GNU time, median of 3 cold-cache repeats) = 0.813× jellyfish ref 45.19 (BEATS memory), wall 1659.68s = 1.841× jellyfish ref 901.34 (0.607× pre-Phase-5 2735.79, −39.3%); temp-spill 25.352 GiB; count_validation PASS (24827078404/2268474698); projection 36.116 HOLDS (+1.76%); RSS −56.7% vs pre-Phase-5 84.91. NOT a fair same-conditions verdict (jellyfish not re-run, D-04). BENCH-02/SC2 formal closure still pending fair both-tools run (closure needs peak RSS ≤45.19 GiB AND wall ratio<3.04/stretch≤1.0; wall 1.841 meets the <3.04 improvement bar but not ≤1.0 parity). Route: /gsd-verify-work 05.
Last activity: 2026-12-22 — Phase 05 CRR rustkmer-only measured (option 2): procRSS 36.752 GiB beats jellyfish ref, wall 1.841×; BENCH-02 formal fair verdict still user-scheduled

Progress: [████████░░] 13/16 plans executed (81%); 4/4 prior phases complete; Phase 05 implementation verified but BENCH-02 milestone closure pending user action

## Performance Metrics

**Velocity:**

- Total plans completed: 30
- Average duration: - min
- Total execution time: 0.0 hours

**By Phase:**

| Phase | Plans | Total | Avg/Plan |
|-------|-------|-------|----------|
| 1. Foundation & Quality | 0/4 | - | - |
| 2. Parallel Counting | 0/4 | - | - |
| 3. Memory Safety | 0/5 | - | - |
| 4. Benchmark & Validation | 0/4 | - | - |
| 01 | 4 | - | - |
| 02 | 5 | - | - |
| 03 | 16 | - | - |
| 04 | 5 | - | - |

**Recent Trend:**

- Last 5 plans: -
- Trend: -

*Updated after each plan completion*
| Phase 01 P01 | 25 | - tasks | - files |
| Phase 01 P02 | 16 | 2 tasks | 16 files |
| Phase 01 P03 | 23m | 3 tasks | 27 files |
| Phase 01 P04 | ~26 min | 2 tasks | 3 files |
| Phase 02 P01 | 8min | - tasks | - files |
| Phase 02 P01 | 8min | 2 tasks | 3 files |
| Phase 02 P04 | ~6min | 1 tasks | 7 files |
| Phase 02 P02 | ~12 min | 2 tasks | 3 files |
| Phase 02 P03 | ~10 min | 1 tasks | 2 files |
| Phase 02 P05 | ~25 min | 2 tasks | 3 files |
**Per-Plan Metrics:**

| Plan | Duration | Tasks | Files |
|------|----------|-------|-------|
| Phase 03 P01 | 42min | 2 tasks | 6 files |
| Phase 03 P02 | 38min | 2 tasks | 7 files |
| Phase 03 P03 | 10min | 2 tasks | 7 files |
| Phase 03 P04 | 10min | 1 tasks | 4 files |
| Phase 03 P05 | 35min | 2 tasks | 5 files |
| Phase 03 P06 | 20 min | 3 tasks | 7 files |
| Phase 03 P07 | 34min | 3 tasks | 3 files |
| Phase 03 P07 | 34 min | 3 tasks | 3 files |
| Phase 03 P08 | 4 min | 1 tasks | 2 files |
| Phase 03 P09 | 12 min | 3 tasks | 6 files |
| Phase 04 P04-01 | 784 | 2 tasks | 7 files |
| Phase 04 P04-02 | 474 | 2 tasks | 2 files |
| Phase 04 P04-04 | 604 | 2 tasks | 2 files |
| Phase 04 P04-03 | 1102 | 2 tasks | 1 files |
| Phase 04 P04-05 | 655 | 2 tasks | 2 files |

## Accumulated Context

### Roadmap Evolution

- Phase 5 added: Counting Throughput Optimization (close BENCH-02/SC2 via compact lock-free k-mer table; Chorus3 memory-optimization reference)

### Decisions

Decisions are logged in PROJECT.md Key Decisions table.
Recent decisions affecting current work:

- [Initial planning]: Performance (not features, not broad tech debt) is this milestone's focus
- [Initial planning]: Both CLI and Python are first-class surfaces — shared core wins flow to both
- [Initial planning]: Breaking format/API changes are deferred to the point of decision
- [Initial planning]: Reference comparator is Jellyfish2 for v1 (KMC3 comparison deferred to v2)
- [Phase ?]: 01-01: Established .github/workflows/ci.yml as the FOUND-01 merge gate (fmt/clippy/test/pyo3-wheel-build on PR+push to dev/main)
- [Phase ?]: 01-01: Cleared all 85 pre-existing clippy warnings (68 root + 17 pyo3) so -D warnings is green on both crates
- [Phase ?]: 01-01: Distinct cargo cache keys per crate (cargo-root- / cargo-pyo3-) to prevent cache stampede across separate lockfiles
- [Phase ?]: 01-02: Library code (src/ excl cli/ + pyo3/src/ live modules) now emits via log:: facade; clippy #![deny(print_stdout/print_stderr/dbg_macro)] in src/lib.rs + pyo3/src/lib.rs makes the gate self-enforcing; src/cli/mod.rs has the paired #![allow] exempting legitimate CLI output
- [Phase ?]: 01-02: Channel-only migration per SPEC R2 - message text and format args preserved verbatim; CJK translation deferred to plan 01-04. pyo3 stays silent by default (no env_logger init, D-17); CLI users see log::info! diagnostics at the preserved info default filter (P2)
- [Phase ?]: D-10 honored: golden fixtures captured BEFORE refactor (12caa42 precedes 68f3d31)
- [Phase ?]: count.rs delegates to KmerEntry::write_to; data_offset clamp replaced with loud Err in both readers
- [Phase ?]: P3 byte-identity proven: 12 golden sha256s match post-refactor (k in {21,32,64} x canonical x sorted)
- [Phase ?]: D-07 delivered: tests/cjk_check.rs uses syn::visit::Visit overriding visit_lit + visit_macro (+ visit_attribute for #[doc] skip)
- [Phase ?]: FOUND-04 complete: src/ CJK literals translated to English; pyo3/src/ has zero non-comment CJK quoted strings
- [Phase ?]: 02-01: Added --threads Option<usize> to Commands::Count (Option not default_value so 'unset' is distinguishable from '0' - required by D-07 precedence chain)
- [Phase ?]: 02-01: Split resolve_thread_count_from (pure, testable) from resolve_thread_count (env-reading wrapper) to avoid env-var races; used rayon::current_num_threads() for num_cpus fallback
- [Phase ?]: 02-01: Centralized build_global in execute_count (let _ = discards Err); merge.rs both .expect() sites made Err-tolerant (Pitfall 3 count->merge panic mitigated)
- [Phase ?]: 02-04: Captured 6 pre-refactor count MAPS as committed JSON baselines (D-10 golden-capture-first; k in {21,32,64} x canonical) BEFORE 02-02 dashmap swap — ground truth for 02-05 differential
- [Phase ?]: 02-02: Swapped KmerCounter.table from parking_lot::RwLock<HashMap<u128,u32>> to dashmap::DashMap<u128,u32> (D-04/D-05) with atomic per-key entry().and_modify(flag-then-check).or_insert_with() increment; public API byte-identical; dashmap 6.2.1 pins hashbrown ^0.14.5 (no version dup)
- [Phase ?]: 02-02: Parallelized process_fasta_file/process_fastq_file via rayon chunked par_iter (CHUNK_SIZE=4096, D-01); bypassed the process_file callback (W-3: &Record borrow tied to reader) by reading owned records directly via bio::io::Reader::records() into a bounded Vec; gzip stays single-threaded (D-02)
- [Phase ?]: 02-02: D-09 default-sort flip landed (should_sort = !*no_sort); --sort retained as backward-compatible alias; sharded DashMap iteration is non-deterministic so default-sort restores run-to-run reproducibility
- [Phase ?]: 02-03: Used py.detach (NOT py.allow_threads) for GIL release — pyo3 0.27.2 source confirms allow_threads is #[deprecated(since=0.26.0)] and delegates to detach; RESEARCH note claiming detach is 0.28+ only was factually inverted
- [Phase ?]: 02-03: Added rayon as direct dep to pyo3/Cargo.toml (Rule 3 — plan wrongly assumed rayon was accessible by name; it is only transitive via rustkmer path dep); used std::thread::available_parallelism() for None->all-cores (no num_cpus dep)
- [Phase ?]: 02-05: PCOUNT-04 gate GREEN — 4 un-ignored asserting Rust tests (differential_threads_1_vs_n, baseline_matches_current, deterministic_sorted_output, test_thread_resolution) + 4 Python tests prove parallel counting == sequential counting (1-vs-N identical across D-13 matrix), post-refactor counts == committed pre-refactor baselines (D-10), output is deterministic run-to-run (D-09), D-07 precedence chain works (PCOUNT-01), PyCounter(threads=1)==(threads=N) at the Python layer (PCOUNT-03)
- [Phase ?]: 02-05: Drove the 1-vs-N differential via std::thread::scope against a shared Arc<KmerCounter> (DashMap interior mutability) instead of CLI subprocess — build_global is one-call-per-process; thread::scope exercises the same entry().and_modify().or_insert_with() atomicity path the CLI's rayon workers rely on
- [Phase ?]: 02-05: Made resolve_thread_count_from pub in src/cli/commands/count.rs (was private fn) so the integration test binary can call it directly (pub(crate) insufficient — integration tests are external crates); one-line visibility change authorized by plan 02-05 Task 1 action (d)
- [Phase 03]: 03-01: estimate_total_kmers is a pub associated fn on RKDatabase (not a free fn) so the integration test can assert the D-01 header-only property from an external test crate; mirrors the 02-05 resolve_thread_count_from precedent — Integration tests are external crates - a private/free fn would be unassertable, leaving MERGE-02 without a direct proof
- [Phase 03]: 03-01: A corrupt/unreadable .rkdb header falls back to the file-size estimate instead of erroring, so the merge still routes conservatively to streaming and surfaces real corruption during the streaming path's own per-chunk validation — Returning Err would fail the merge before a strategy is chosen - a worse failure mode than over-estimating. Fallback only over-estimates (threat T-03-01)
- [Phase 03]: 03-01: Merge path selection is observed in tests via a nonexistent temp_dir probe (streaming writes chunk files there, in-memory does not) rather than adding a public strategy-returning API or capturing logs — merge_databases returns an RKDatabase, not a strategy tag; the probe is a deterministic side-effect discriminator that needs no public API change
- [Phase 03]: 03-01: estimated_memory uses saturating_mul instead of the original `total_kmers as usize * 24` — The old form could overflow into a panic in debug builds given a large header value
- [Phase 03]: 03-01: Fixed two latent streaming-merge data-loss bugs (StreamingMergeIterator heap-refill strand; TempFileManager chunk-name collision) as part of this plan — MERGE-01 promotes that exact path to hard-route default. Measured 200 k-mers in -> 5 out. Shipping the hard route on top of a truncating merge would have turned a latent bug into guaranteed data corruption for every over-budget merge
- [Phase 03]: 03-01: Fixed 4 pre-existing clippy useless_borrows_in_formatting errors in src/io/{fasta,fastq}.rs (toolchain drift) to unblock the plan's -D warnings gate — Plan acceptance criteria list `cargo clippy --all-targets -- -D warnings` as blocking; logged to deferred-items.md before fixing
- [Phase 03]: 03-01: estimate_total_kmers is a pub associated fn on RKDatabase (not a free fn) so the integration test can assert the D-01 header-only property from an external test crate; mirrors the 02-05 resolve_thread_count_from precedent — Integration tests are external crates - a private/free fn would be unassertable, leaving MERGE-02 without a direct proof
- [Phase 03]: 03-01: A corrupt/unreadable .rkdb header falls back to the file-size estimate instead of erroring, so the merge still routes conservatively to streaming and surfaces real corruption during the streaming path's own per-chunk validation — Returning Err would fail the merge before a strategy is chosen - a worse failure mode than over-estimating. The fallback only over-estimates (threat T-03-01)
- [Phase 03]: 03-01: Merge path selection is observed in tests via a nonexistent temp_dir probe (streaming writes chunk files there, in-memory does not) rather than adding a public strategy-returning API or capturing logs — merge_databases returns an RKDatabase, not a strategy tag; the probe is a deterministic side-effect discriminator needing no public API change
- [Phase 03]: 03-01: estimated_memory uses saturating_mul instead of the original `total_kmers as usize * 24` — The old form could overflow into a panic in debug builds given a large header value
- [Phase 03]: 03-01: Fixed two latent streaming-merge data-loss bugs (StreamingMergeIterator heap-refill strand; TempFileManager chunk-name collision) as part of this plan — MERGE-01 promotes that exact path to hard-route default. Measured 200 k-mers in -> 5 out. Shipping the hard route on top of a truncating merge would have turned a latent bug into guaranteed corruption for every over-budget merge
- [Phase 03]: 03-01: Fixed 4 pre-existing clippy useless_borrows_in_formatting errors in src/io/{fasta,fastq}.rs (toolchain drift) to unblock the plan's -D warnings gate — Plan acceptance criteria list `cargo clippy --all-targets -- -D warnings` as blocking; logged to deferred-items.md before fixing

- [Phase 03]: 03-02: The sweep's single call site is the top of RKDatabase::merge_databases (not ExternalSortMerger::new), so one placement covers all three merge strategies — the plan's key_links asked for exactly one site in the shared dispatch
- [Phase 03]: 03-02: The per-bucket best-effort shard delete was de-gated from `result.is_ok() &&` rather than deleted outright. It is a peak-disk optimization, not the cleanup guarantee; Drop is the guarantee. Removing it would have made a long merge retain every bucket's shards until the end
- [Phase 03]: 03-02: MERGE_TEMP_PREFIX is a pub const, not a repeated literal — subdir creation and the sweep must agree on the string or orphan cleanup silently stops working
- [Phase 03]: 03-02: The sweep refuses symlinks carrying the prefix (entry.file_type(), not entry.metadata()) so a planted symlink in a shared temp dir cannot redirect remove_dir_all at an arbitrary tree — T-03-07 was accepted, escalating it to arbitrary-target deletion was not
- [Phase 03]: 03-02: Two pre-existing prefix-cache bugs were logged to deferred-items.md, not fixed — external_sort_merge_output.tmp is written outside the subdir and never removed (T-03-05/T-03-06), and merge_prefix_buckets returns Ok(()) after bucket failures, producing a silent partial merge. Neither is caused by this plan and fixing the second would change merge outcomes
- [Phase 03]: 03-02: Subdir uniqueness uses rand_bytes(8), not the PID — random bytes also survive PID reuse after a reboot, which PID-based naming does not
- [Phase 03]: 03-03: KmerKey's narrowing debug_assert lives in KmerKey::from_u128 rather than in increment (the plan's location) — get_count and merge narrow at the same boundary, so one assertion covers all three call sites; increment still trips it because it routes through from_u128
- [Phase 03]: 03-03: No use_u64 field on KmerCounter — width is derived from the immutable kmer_length on demand. kmer_length cannot change for a counter's lifetime, so a cached flag could only ever be redundant state capable of disagreeing with the length it came from
- [Phase 03]: 03-03: DENSE-01's 'roughly half' is asserted on the keyed PAYLOAD (20B -> 12B, ratio 0.6), not the overhead-inclusive total (36/44 = 0.818). The plan's own formula mandates the same 24-byte modelled overhead on both widths, which makes its proposed [0.4,0.7] band unreachable on the total — the band brackets the payload ratio
- [Phase 03]: 03-03: The dense differential uses THREE independent references per cell (counter-free u128 oracle, production u128-encoder counter, committed golden .rkdb) rather than two — a single two-way comparison would not localize a failure to 'the counter' vs 'the shared encoders'
- [Phase 03]: 03-03: The D-10 golden baseline caught a 2-character transcription drift in the differential's hand-copied GOLDEN_INPUT (all 6 tests failed, one entry off by 2). Fix was to splice the generator's array in programmatically instead of by transcription — evidence that reusing committed baselines rather than regenerating them is the right discipline
- [Phase 03]: 03-04: The u128 arm of the cross-plan composition differential is the committed Phase 1/2 golden .rkdb (D-10), not a second KmerCounter run — The plan allowed either; 03-03 exposed no forced-u128 constructor, and the fixture is the better reference anyway - it is what production emitted BEFORE any of Phase 3, so it is independent of the code under test. A pre-merge equality assertion then turns an ambiguous two-plan failure into 'count stage or merge stage'
- [Phase 03]: 03-04: A plan's 'streaming route' arm is only proven if the route ITSELF is asserted - the budget must be derived from the estimator, not hard-coded — The plan text and first draft used max_memory_usage: 1024, but the golden fixture's 20 unique k-mers estimate to only 960 bytes, so every 'streaming' arm silently ran the IN-MEMORY path and the entire cross-plan composition claim was vacuous. Only a mutation test caught it. tests/dense_merge_integration_tests.rs now derives the budget from RKDatabase::estimate_total_kmers and proves the route with 03-01's nonexistent-temp_dir probe
- [Phase 03]: 03-04: The in-memory test arm pairs HUGE_BUDGET_BYTES with merge_mode 'auto', never 'memory' — With merge_mode 'memory' an over-budget merge returns Err from the D-02 REJECT, which is indistinguishable by outcome alone from a temp-file failure, so the route probe would misreport the route. 03-01 already owns merge_mode 'memory' behavior
- [Phase 03]: 03-04: Composition is asserted as a 4-WAY decoded-map equality (u64/u128 x in-memory/streaming), not pairwise — 03-01 made route selection budget-dependent, so a claim covering one route is half a claim; cross-arm equality also catches route-specific regressions that per-arm exactness assertions would miss
- [Phase 03]: 03-04: Added header-accounting + total-count-conservation cross-validation to merge_routing_tests.rs (the only 03-01 edit this plan made) — 03-01 deferred nothing explicitly, but auditing its four routing tests showed a real gap: each pins union size and spot-checked counts, none pins the invariants a merge can break without changing either. The live prefix-cache defect 03-02 logged (merge_prefix_buckets returns Ok(()) after bucket failures -> valid .rkdb with undercounted total_kmers) is exactly this shape and would pass every existing routing test
- [Phase 03]: 03-04: Every merge assertion pins exact k-mer COUNTS and header accounting; none asserts merely 'non-empty' — The direct lesson of 03-01's two data-loss bugs, which survived because test_merge_streaming_basic asserted only non-emptiness (200 k-mers in, 5 out)
- [Phase 03]: 03-04: The new integration test binary mutates production code to prove it can fail, and reverted it — Four defects injected (streaming k-mer drop, in-memory k-mer drop, dense widening high bit, header undercount); each is caught by a specific named assertion. For a verification-only plan the deliverable is not 'tests pass' but 'tests CAN fail' - a GREEN gate that cannot fail reports the phase verified while proving nothing
- [Phase 03]: 03-05: max_memory is REUSED from src/cli/commands/merge.rs::parse_memory_size (made pub) rather than copied into the binding — a duplicated parser would accept different strings on the two surfaces, and the drift would surface only as a user's budget behaving differently in Python than in the shell, the exact failure MERGE-04 exists to prevent
- [Phase 03]: 03-05: Both new kwargs are keyword-only (* in the pyo3 signature), mirroring PyCounter(threads=...) from 02-03. This narrows accepted call shapes but cannot regress an existing caller — the pre-MERGE-04 signature accepted only two positional args
- [Phase 03]: 03-05: MergeConfig is assembled with struct-update syntax, not the field-by-field form the plan spelled out, because clippy::field_reassign_with_default (denied by the pyo3 crate's own -D warnings gate, which the plan lists as a blocking criterion) rejects that exact shape
- [Phase 03]: 03-05: No new public API for route observation — merge still returns None. TMPDIR pointed at a nonexistent directory turns MergeConfig::temp_dir's existing default into a side-effect discriminator, so 03-01's probe reached the Python surface with zero new API and no log capture
- [Phase 03]: 03-05: The over-budget test budget is 1024 (parse_memory_size's floor) and is usable only because the helper ASSERTS the derived estimate exceeds it first — that assertion turns a shrunken fixture from a silently vacuous routing test into a loud failure (inherited from 03-04's finding)
- [Phase 03]: 03-05: Pre-existing pyo3 breakage reported, not fixed — maturin's python-source pairing (breaks the CI pyo3-build job's maturin build step) and the --cov-fail-under=80 addopts gate (makes every pyo3 pytest run exit 1). Both are one-line config fixes outside MERGE-04, recorded in deferred-items.md + WINDOWS.md with open status so a human decides at ship time
- [Phase 03]: 03-06: The dense/wide width lives on the TABLE (a private two-variant CounterTable enum), not on the KEY — an enum key with a u128 variant costs 32 bytes whichever variant is populated, because layout is fixed at compile time, which is why plan 03-03's density claim was inverted — 03-06: The dense/wide width lives on the TABLE (a private two-variant CounterTable enum), not on the KEY — an enum key with a u128 variant costs 32 bytes whichever variant is populated, because layout is fixed at compile time, which is why plan 03-03's density claim was inverted
- [Phase 03]: 03-06: stored_key_bytes()/uses_dense_storage() match the LIVE CounterTable variant and never re-derive from kmer_length — that single rule is what makes the DENSE-01 assertions observations rather than restatements, and what turns them red under the 'always Wide' mutation — 03-06: stored_key_bytes()/uses_dense_storage() match the LIVE CounterTable variant and never re-derive from kmer_length — that single rule is what makes the DENSE-01 assertions observations rather than restatements, and what turns them red under the 'always Wide' mutation
- [Phase 03]: 03-06: The entry chain is one bump_entry! macro invoked once per arm with modify/insert blocks passed in — increment and merge genuinely differ in overflow predicate and fresh-insert bookkeeping, so forcing them into one parameterised shape would hide a real semantic difference — 03-06: The entry chain is one bump_entry! macro invoked once per arm with modify/insert blocks passed in — increment and merge genuinely differ in overflow predicate and fresh-insert bookkeeping, so forcing them into one parameterised shape would hide a real semantic difference
- [Phase 03]: 03-06: dense_narrowing_rejects_high_bits_on_the_u64_path was REWRITTEN against the public increment(), not deleted — the type it named was deleted, but dropping the test would have silently removed the only coverage of threat T-03-09's detection path — 03-06: dense_narrowing_rejects_high_bits_on_the_u64_path was REWRITTEN against the public increment(), not deleted — the type it named was deleted, but dropping the test would have silently removed the only coverage of threat T-03-09's detection path
- [Phase 03]: 03-06: The RSS measurement holds each counter alive while measuring its sibling. An RSS delta after a drop measures allocator free-list reuse, not footprint — a clean 4M-entry dense counter read 2.51 B/entry, below its own 16-byte slot, which is physically impossible and was the tell — 03-06: The RSS measurement holds each counter alive while measuring its sibling. An RSS delta after a drop measures allocator free-list reuse, not footprint — a clean 4M-entry dense counter read 2.51 B/entry, below its own 16-byte slot, which is physically impossible and was the tell
- [Phase 03]: 03-06: Deliberate deferral — the dense width is applied to KmerCounter's table only, NOT to merge_databases_inmemory's HashMapBrown<u128,u32> accumulator (src/database/format.rs:912) or the Vec<KmerEntry> read path. DENSE-01 names COUNTING memory; the in-memory route only runs when already under budget, and narrowing those structures needs its own width-selection point and its own decoded-level differential — 03-06: Deliberate deferral — the dense width is applied to KmerCounter's table only, NOT to merge_databases_inmemory's HashMapBrown<u128,u32> accumulator (src/database/format.rs:912) or the Vec<KmerEntry> read path. DENSE-01 names COUNTING memory; the in-memory route only runs when already under budget, and narrowing those structures needs its own width-selection point and its own decoded-level differential
- [Phase 03]: 03-07: KmerEntry::read_from is now the exact inverse of write_to with NO endianness heuristic — the count is a plain u32::from_le_bytes, matching write_to's write_u32::<LittleEndian>. The pre-fix heuristic byte-swapped every valid count above 1,000,000 (2_000_000 -> 2_156_142_080, 16_777_216 -> 1), and because the in-memory merge swapped once while the streaming merge swapped twice, the two routes produced DIFFERENT DATA for the same input under the same budget. Observed RED against the restored pre-fix reader at 1_094_848_256 before the fix
- [Phase 03]: 03-07: UnexpectedEof at a streaming run refill is the NORMAL end of that run, not damage — treating it as an error dropped the final k-mer of every merge (a 3-record chunk merged to 2 results plus an error). Mid-record chunk truncation is instead caught by a len % RECORD_SIZE check in merge_sorted_chunks, the last site that still holds the file length, because chunk files carry no record count
- [Phase 03]: 03-07: Route parity is asserted on decoded (String, u32) maps plus an EXACT expected count. Map equality alone stayed green while both routes were equally wrong for 16_777_216 — 2^24 byte-swaps to 1, a small plausible-looking value
- [Phase 03]: 03-07: The parity fixture's two inputs are built from different bases and asserted DISJOINT, because the in-memory route accumulates with saturating_add — an overlapping fixture would merge to 2x the value under test and could no longer distinguish 'read correctly' from 'summed twice'
- [Phase 03]: 03-07: No per-k-mer admission constant is pinned in tests/merge_route_parity_tests.rs. Arm B uses n*96*4 = 384 bytes/k-mer, which exceeds both today's 24 and plan 03-09's incoming 96, so the in-memory arm survives the wave boundary. A whole-file grep for the admission-constant identifier prints 0
- [Phase 03]: 03-07: pyo3/tests/test_database_merge.py is deliberately untouched — the installed pyrustkmer.so is a prebuilt artifact, so a pytest run would assert against code no longer on disk. RECORDED RESIDUAL: plan 03-10 changes PyDatabase::merge semantics (the save is folded into the merge and the 'Failed to save merged database to {}' path disappears) and that change ships with ZERO Python-level verification, because no plan in this phase may run pytest
- [Phase 03]: 03-08: The DENSE-02 guard's reference arm is a BYTE STRING the test assembles with to_le_bytes(), not a second from_kmer_pairs call - the plan's earlier shape compared one pure function with itself on the same input and stayed GREEN under the injected u64 -> u128 widening
- [Phase 03]: 03-08: Both new write-path tests were observed RED under `v as u128 ^ (1u128 << 96)` while the committed-fixture re-hash stayed GREEN. A single catching test would not have been the same claim as a differential that catches it - and the committed-fixture re-hash is exactly the blind spot WR-03 named
- [Phase 03]: 03-08: The k=32 tight-bound test drives the counter with canonical:false, because no CANONICAL k-mer encodes to u64::MAX (a 32-base T k-mer's reverse complement is 32 bases of A, which encodes to 0). The non-canonical path is a real production path (count --no-canonical) and the claim under test - how a dense u64 key is widened - is independent of the flag
- [Phase 03]: 03-08: An input fixture's claimed property is asserted, not commented. table_is_already_canonical runs canonical_kmer_u128 over every literal table entry, so a canonicalization change fails loudly instead of silently counting a different k-mer set. Same discipline as 03-06's stored_key_bytes: observe, never restate
- [Phase 03]: 03-08: tests/golden_tests.rs deliberately unchanged. It shares the static-fixture property, its own file comment is already candid that both binaries read the same manifest, and a duplicated DIFFERENTIAL is worse than a duplicated guard because independence is the property most easily lost by accident
- [Phase 03]: 03-08: A test that hashes COMMITTED artifacts proves those artifacts are unchanged; it says nothing about the code that produced them. Any file whose mandate is 'no docstring may claim something false' must also drive the production path, or its own green is the tautology it accuses others of
- [Phase 03]: 03-09: read_header_of is the single door through which every merge route learns an input's shape, and it applies from_file_path's identical data_offset != 42 rejection and error text - one rejection, two readers that cannot disagree. Routing estimate_total_kmers through it is a real behaviour change: a header carrying an unaccepted data_offset now falls back to the file-size bound with a log::warn!, which is the SAFE direction because from_file_path always refused such a file outright
- [Phase 03]: 03-09: INMEMORY_BYTES_PER_KMER = 96 is DERIVED from the three structures the in-memory route holds live (32 for the input Vec<KmerEntry> + 32 for the hashbrown (u128,u32) bucket + 32 for the Vec drained from it), and size_of::<KmerEntry>() == size_of::<(u128,u32)>() == 32 is asserted so the derivation cannot quietly become false. The source comment makes NO direction claim about the true peak: the real peak is 32N + 64U .. 32N + 68U and 96 sits at neither end, because hashbrown's control bytes are not modelled. A false direction claim in admission-control source is the same class of error 03-06 found in key.rs
- [Phase 03]: 03-09: the admission estimate is computed ONCE in merge_databases and handed to should_use_streaming, which is now a pure comparison. should_use_streaming previously re-derived it from a second copy of the per-k-mer constant - two sites computing the same quantity with two literals is exactly how they drifted
- [Phase 03]: 03-09: the total_kmers sum SATURATES. .iter().sum() panicked with 'attempt to add with overflow' on two crafted headers in a debug build, i.e. the one component whose entire job is surviving hostile input was where a panic was least acceptable. Observed RED before the fix
- [Phase 03]: 03-09: a streaming route proof is only as strong as the error it matches. 'contains("temp") || contains("No such file")' is satisfied by a k-mer-size mismatch, a bad input path and a corrupt input alike; the replacement asserts the chunk-creation operation AND the nonexistent directory's own file name, the same pair the Python test already used. Three Rust tests now use it
- [Phase 03]: 03-09: the Python copy of the admission model was not cosmetic to repair - with BYTES_PER_KMER_ESTIMATE left at 24, _within_budget returns 5760 against the core's new 11520, so test_inmemory_route_never_touches_temp_dir would have raised the D-02 RuntimeError outright and the streaming/in-memory parity test would have silently taken the streaming route on BOTH arms. The two copies are now paired BEHAVIOURALLY by parsing the figures the core echoes in its own rejection, because two comments cannot be shown to agree
- [Phase 03]: 03-09: WR-07's use_streaming is DOCUMENTED, not deprecated and not removed. Deprecating a public field with five construction sites would fail -D warnings in three files this plan has no business touching; removal is a breaking public-API change. IN-03's two total_kmers meanings are named at both sites for the same reason - a silent trap is now a labelled one
- [Phase 03]: 03-09: the external-sort compatibility error strings are byte-identical by construction, but nothing asserted it - test_validate_compatibility_kmer_size_mismatch exercises the IN-MEMORY validator, not the external-sort one. Found by checking a claim the SUMMARY was about to make rather than asserting it, then closed with a real test

### Pending Todos

[From .planning/todos/pending/ — ideas captured during sessions]

None yet.

### Blockers/Concerns

[Issues that affect future work]

- No pyo3 test in phase 3 can be EXECUTED: pyo3/pyproject.toml sets python-source="." with module-name="pyrustkmer" while pyo3/pyrustkmer/ has never existed, so maturin build/develop both refuse (and CI's pyo3-build job runs maturin build, so that job cannot be green as configured); addopts also hard-codes --cov-fail-under=80 against a compiled extension, so every pytest run exits 1 even when green; and .github/workflows/ci.yml has no pyo3 pytest job at all. Consequence: 03-09's admission-model change and 03-10's PyDatabase::merge semantics change both ship with ZERO Python-level verification. One-line fix that would unblock all of it: delete the python-source key from [tool.maturin] (a pure-Rust extension has no Python sources to package). Carried in deferred-items.md + WINDOWS.md with open status.
- deferred-items.md's IN-02 clippy entry is STALE and should be marked closed: the 4 `useless_borrows_in_formatting` sites it names no longer exist (src/io/fastq.rs:216 writes `self.file_path`, :343 writes `path`, src/io/fasta.rs:56 writes `self.file_path`, and fasta.rs:153 is not a `format!` at all), and `cargo clippy --all-targets -- -D warnings` — the entry's own reproduction command — exits 0. Verified by plan 03-09; the file itself was outside that plan's scope.

## Deferred Items

Items acknowledged and carried forward from previous milestone close:

| Category | Item | Status | Deferred At |
|----------|------|--------|-------------|
| *(none)* | | | |

## Session Continuity

Last session: 2026-12-21T11:43:02.494Z
Stopped at: Phase 04 verified (agent-driven UAT — 10/10 pass, 0 issues) + complete; verification canonicalized human_needed→passed (#4663, UAT predicate passed). BENCH-02 CRR1936095 match/beat verdict DEFERRED D-01 (methodology/harness delivered, verdict not measured; tracked 04-UAT.md test 11 + Deferred Follow-Ups). GitHub CI live run waived by user — gate verified by local rehearsal rc 0. All 4 phases executed. Next: milestone close pending the BENCH-02 verdict on a data-equipped machine OR explicit acceptance of the deferral. Post-UAT (user 「用本地已有的数据」): installed jellyfish v2.3.1 user-level (pinned tarball 1151250 bytes) + ran the REAL yeast comparison on clean SRR3265401 — rustkmer 96.31s/3.78GB vs jellyfish 128.47s/3.99GB = 1.33× faster + 5.35% less peak RSS, count_validation + decoded_set_equality pass (36843075 pairs), verdict methodology_validation (NOT CRR milestone). Fixed mem-budget lowercase-8g bug exposed by the first real run (d8b642f). Report: target/benchmarks/jellyfish-compare/report.json (gitignored).
Post-UAT CRR milestone (user 「那么你就去下载 CRR1936095」→ replaced by local path /home/forrest/Data/tmp/CRR1936095_r1.fq.gz.split, 6 R1 parts ~15.6GiB): ran the FULL human-scale comparison on this host. Verdict `slower` — rustkmer wall median 2735.79s / peak RSS 84.9GiB vs jellyfish 901.34s / 45.2GiB (wall ratio 3.0352, RSS ratio 1.879); count_validation pass (total 24827078404 / unique 2268474698 agree both tools); decoded_set_equality deferred WR-04; R1-only coverage (R2 absent). The yeast 1.33× win does NOT generalize to human scale. Three OOM fixes were needed to finish (each found via journalctl + live cgroup memory.stat monitoring, NOT systemd's unreliable 'memory peak'): (1) 691a3d2 write-streaming — output_binary_format materialized Vec<(u128,u32)> 32B/entry ~72GiB; now keys-only Vec<u64> + streaming callback (golden 34/34 byte-identical). (2) 03d6626 cold-cache evict OUTPUT databases between repeats (residual 45GiB rkdb cache + upfront with_capacity(3B) DashMap OOM'd repeat 2); evict skips missing files. (3) d3f3b06 get_filtering_stats streams entry counts — it called get_all_counts() (72GiB Vec) post-write even with filter=None. Real memory profile: counting anon stable 68GiB, sorted-write keys +17GiB=85GiB peak (fits 100G scope). Hermes background jobs are hard-capped at 4GiB (gateway/systemd_scope.py _WORKER_MEMORY_MAX_CAP_BYTES); >4GiB benchmarks MUST run in a self-made `systemd-run --user --scope -p MemoryMax=100G` (escape verified). Coverage-note placeholder fixed 31ef7fd. Report: target/benchmarks/jellyfish-compare-crr/report.{json,md} (git SHA d3f3b06, gitignored). BENCH-02 criterion (match/beat) NOT met → stays open; candidate for a counting-throughput optimization phase. Next: user decision — accept the negative human-scale result, or open an optimization phase (DashMap counting throughput is the bottleneck vs jellyfish's lock-free hash).
Phase 05 execution (2026-12-22, user 「根据建议执行」): 4 waves executed serially in shared checkout (ISOLATION=none), each orchestrator-verified PASS. Wave 1 compact A1' lock-free core (8ff3d22/b5d9319/e821290, 0 unsafe/FFI, tracer 11/0 unit 8/0). Wave 2 facade Dense(k≤32)→CompactTable (10d5f76/755aba2/ef36a7a/b607ab2/155dde5, differential 15/0, golden 5/0, memory ratio 0.2727). Wave 3 concurrency stress + cgroup RSS measurement + CRR runbook (3b406c1/74ed58f/0e85290/02c374d/8cfee75/de0932c, suite 636/0/3, clippy 0, micro sha byte-identical, 4M counting peak 9.309 GiB). Wave 4 gated 256-prefix-bucketed write — gate FIRED (keys-only CRR projection 52.901 GiB > jellyfish 45.19) (b46f5df/797dcac/23375e1, suite 639/0/3, differential 18/0, golden 5/0 unchanged, mmap 0, bucketed process RSS 9.082 GiB / wall 79.28s vs keys-only 10.955/122.24, temp-spill 2.927 GiB). Close-out audits committed 70dad0c (SECURED threats_open 0, VALIDATED V1–V10, REVIEW 0 crit/high 1 med+4 low deferred) + VERIFICATION 3e18bd0 (human_needed 14/15, digest v4:sha256:de0c89d7…). Cargo.toml/lock BYTE-UNCHANGED; 0 new deps/unsafe/FFI/mmap. BENCH-02 NOT claimed — bucketed CRR projection 36.116 GiB = 0.7992× jellyfish (BEATS memory) is methodology_validation only; fair CRR1936095 verdict USER-SCHEDULED (D-04, never auto-launched; jellyfish 2.3.1 present). Next: user schedules the fair CRR verdict run (scripts/bench/CRR_VERDICT.md §2b, median-of-3 cold-cache, >4GiB systemd-run MemoryMax escape) → /gsd-verify-work 05 → reconcile BENCH-02 on measured result. P5-M1 (builder max_count merge ceiling, niche custom-max_count path, production u32::MAX unaffected) deferred for future >= + clamp hardening.
Phase 05 CRR rustkmer-only measurement (2026-12-22, user 「2」= option 2 single-side, NOT restarting jellyfish D-04): ran scripts/bench/crr_rk_only.py (commit 38d1a5c, unit-fix 1e5c22c) — REAL full CRR1936095 read-1 (6 parts), k=31 canonical threads 8 --size 3e9 (2^32 slots), median of 3 cold-cache repeats under systemd-run --user --scope MemoryMax=100G (scope self-test 6/6 PASS), fresh_build + cold_cache.evict before each. count_validation PASS all 3 (total 24827078404 / unique 2268474698 exact). MEASURED process peak RSS (GNU time, FAIR) median 36.752 GiB [36.752,36.753] = 0.813× jellyfish ref 45.19 (BEATS memory); wall median 1659.68s [1654.44,1663.17] = 1.841× jellyfish ref 901.34 / 0.607× pre-Phase-5 2735.79 (−39.3%); RSS −56.7% vs pre-Phase-5 84.91; cgroup counting peak 51.674 GiB (page-cache inclusive), cgroup e2e 100.0 GiB (MemoryMax-capped upper bound, disclosed); bucketed temp-disk spill 25.352 GiB (=2268474698×12B, Plan-04 bucketed write ran at human scale, RAII no mmap). Projection 36.116 GiB HOLDS (measured +1.76%, within 10%). Binary sha256 7e216fa2… identical across repeats. LABEL rustkmer_only_measurement — NOT a fair same-conditions verdict (jellyfish prior baseline reference only). BENCH-02 memory criterion empirically SUPPORTED (36.752≤45.19); wall improved (3.0352→1.841) but not ≤1.0 parity; formal closure still needs fair both-tools run (option 1, D-04 user-scheduled). Evidence: 05-CRR-MEASUREMENT.md (committed) + target/benchmarks/crr-rk-only/report.{json,md} + repeat{1,2,3}.timeline.json (gitignored). bench proc_25746960a1dc exit 0. Next: user decides — schedule fair both-tools verdict (option 1) to formally close BENCH-02, or accept single-side evidence; P5-M1 hardening still deferred.
Resume file: None
