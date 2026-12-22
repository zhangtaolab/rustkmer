---
phase: 05-counting-throughput-optimization
type: code-review
role: gsd-code-reviewer
status: advisory
blocking: false
head: 23375e1
branch: dev
reviewed_commits:
  - 8ff3d22
  - b5d9319
  - 10d5f76
  - 755aba2
  - ef36a7a
  - b607ab2
  - 3b406c1
  - 0e85290
  - 02c374d
  - b46f5df
  - 797dcac
scope:
  - src/hash/compact.rs
  - src/hash/table.rs
  - pyo3/src/counter.rs
  - tests/compact_table_tests.rs
  - tests/dense_differential_tests.rs
  - tests/dense_memory_tests.rs
  - tests/parallel_count_tests.rs
  - tests/dense_merge_integration_tests.rs
  - scripts/bench/measure_rss.py
  - scripts/bench/make_crr_slice.py
excluded:
  - "PARALLEL SESSION: genome-profiling src/tests + .planning/{config,state,STATE,ROADMAP}"
counts:
  critical: 0
  high: 0
  medium: 1
  low: 4
  info: 3
orchestrator_verified:
  full_suite: "639/0/3"
  differential: "18/0"
  golden: "5/5"
  clippy: 0
  micro_sha: "byte-identical"
  bucketed_multibucket_span: "19-21 (non-vacuous)"
  raii_cleanup: "success/error/empty verified"
---

# Phase 05 Code Review — Compact Lock-Free Table + Facade + Bucketed Write

**Advisory only — this review never blocks.** Findings are reported for the
orchestrator to triage; no source was edited, no commits made, no full cargo
suite re-run (target lock respected). Review is read-only static reasoning +
targeted greps against the Phase 5 source, cross-checked against the
orchestrator-verified gates above (full suite 639/0/3, differential 18/0,
golden 5/5, clippy 0, micro sha byte-identical, multi-bucket span 19–21,
RAII success/error/empty).

## Verdict

The six key correctness invariants hold. No critical or high-severity defect
was found in the Phase 5 changes. One medium and four low advisory observations
follow; all are narrow, mostly pre-existing-and-mirrored or documented-caveat
class, and none corrupts counts or breaks byte-identity on the production
CLI/Python path.

### Invariant verification (what was checked, and why it passes)

1. **A1′ reconstruction under collisions/aliasing — CORRECT.**
   `home = M·key` (GF(2)), `raw = key >> lsize`; `(home, raw)` is injective on
   the `2k`-bit key space because `M_low` is invertible by construction
   (`HashMatrix::new` retries until `pseudo_inverse().is_some()`,
   compact.rs:354-361). Same-raw/different-key occupants are disambiguated by
   the sidecar home-compare `occ_home = (s − T_{jw−1}) & mask`
   (compact.rs:797-803, 843-848, 890-895) — **integer** modular subtraction,
   matching the probe's integer addition `(home + T_j) & mask`
   (compact.rs:767). Reconstruction `low = Inv·(home | raw<<lsize)`,
   `key = raw<<lsize | low` (compact.rs:504-516) is algebraically exact:
   `Inv = [M_low⁻¹ | M_low⁻¹·M_high]` ⇒ `Inv·(M_low·low ⊕ M_high·raw | raw) = low`.
   The sidecar pins `j` directly (no j-search); `jw ∈ [1,127]` so `jw−1` is
   always in `TRIANGULAR` bounds. Non-vacuous proof:
   `tracer_same_raw_aliasing_keeps_distinct_counts` crafts 700 keys sharing two
   raw values and asserts distinct counts + absent-same-raw never false-hits +
   byte-identity (compact_table_tests.rs:422-494); all-A raw=0 case at
   compact_table_tests.rs:327-367.

2. **Concurrency — CORRECT.** Insert linearizes on `compare_exchange(0, new,
   AcqRel, Acquire)` (compact.rs:777, 877); only the CAS winner publishes the
   sidecar (Release, compact.rs:780) and bumps `occupied` (Relaxed,
   compact.rs:781); the facade bumps `unique_kmers` ONLY on
   `CountOutcome::Inserted` (table.rs:457-460) — no double-count (pitfall 16).
   A CAS loser re-reads the winner's word and falls through to the occupied
   branch (compact.rs:786), never blind-inserts; no-delete invariant means an
   existing key is always found before any empty slot, so a key cannot land in
   two slots. Hot-key contention retries the SAME slot
   (compact.rs:806-819, 896-907), never advances the probe (pitfall 7).
   Ordering is sound on aarch64: AcqRel CAS (LSE `casal` / `ldaxr+stlxr`),
   Release sidecar store (`stlr`), Acquire word/sidecar loads (`ldar`) form a
   correct publish/consume pair; a reader that sees an occupied word with
   `jw==0` spins/yields until publication (`await_sidecar`,
   compact.rs:723-736), which always converges because the winner publishes
   unconditionally with no fallible op between CAS and store. Relaxed
   `occupied`/totals are monotone counters where lag is benign (probe
   exhaustion is the full backstop). Stress gates:
   `stress_compact_hot_key_exact` (8×25000 == 200000),
   `stress_compact_insert_race_unique_once` (unique==96, each count==8),
   `stress_compact_sidecar_publication_readers` (monotonic, in-range, absent
   key never present), `stress_compact_conservation_under_contention`,
   `stress_compact_threads_1_vs_n_matrix` (parallel_count_tests.rs:573-897).

3. **Byte-identity — CORRECT.** Bucket `b` covers `[b<<shift, (b+1)<<shift)`
   with `shift = 2k−8` (compact.rs:1109-1110, 1143); ascending bucket order +
   `sort_unstable_by_key` within bucket (compact.rs:1223) ⇒ globally ascending
   ⇒ the emitted `(u128,u32)` stream equals the keys-only sorted stream; the
   canonical `.rkdb` writer callback is unchanged (count.rs:778-781). Filter
   applied identically at spill scan (compact.rs:1137-1141) and keys-only scan
   (compact.rs:950-954). Proven by
   `bucketed_sorted_write_bytes_equal_keys_only_and_golden` (== keys-only ==
   DashMap oracle == committed golden, sha256 equal, multi-bucket non-vacuity)
   and `bucketed_sorted_write_multibucket_synthetic_and_filtered`
   (dense_differential_tests.rs:954-1072); orchestrator golden 5/5 + micro sha
   byte-identical.

4. **RAII temp cleanup — CORRECT.** `TempFileManager` Drop removes registered
   chunk files; `create_merge_temp_subdir` returns a `TempDir` whose Drop
   removes the whole tree; both drop on normal return AND every early `?`
   (compact.rs:1101-1105, 1231-1232). `panic = "abort"` (release) bypasses
   Drop, but the startup `sweep_stale_merge_dirs` (compact.rs:1100,
   temp_lifecycle.rs:145) reclaims `rustkmer-merge-*` orphans + loose
   `rustkmer_sort_*.chunk` on the next write (MERGE-03/D-06); naming matches
   the sweep selectors (temp_lifecycle.rs:52,69). Verified by
   `bucketed_temp_files_raii_cleanup_success_and_error` (success / emit-error /
   empty all leave the root empty, dense_differential_tests.rs:1079-1165).

5. **u32 overflow saturation → Err verbatim — CORRECT.** Increment at
   `cnt == max_count` returns Err `"K-mer count overflow reached maximum value
   {}"` WITHOUT incrementing (compact.rs:808-813); merge predicate
   `cnt > u32::MAX − count` returns Err `"Count overflow during merge"`
   WITHOUT change (compact.rs:898-900); `cnt + count <= u32::MAX` by the
   predicate so no u32 wrap into the raw bits (compact.rs:901-902).
   `count == 0` rejected (`ZeroCount`, compact.rs:863-865) preserving the
   occupied ⇒ count≥1 ⇒ word≠0 empty-marker invariant (pitfall 3). Facade
   bumps total only after success (WR-03, table.rs:398-404). Proven by
   `tracer_overflow_max_count_3_stays_saturated` (verbatim message, stays 3,
   no new key, compact_table_tests.rs:369-420) and the u32::MAX-default unit
   gate (compact.rs:1457-1493).

6. **No new unsafe / FFI / mmap — CONFIRMED.** `grep unsafe|mmap|memmap` over
   all Phase 5 source/tests returns only doc comments; the core is pure safe
   Rust atomics (D-05). Bucket reads are bounded `read_exact` into a `Vec`
   (compact.rs:1204-1222), never mmap (anti-pattern 5); `as_chunks::<12>().0`
   is remainder-free because `bytes` is a multiple of the record size.

## Critical

None.

## High

None.

## Medium

### P5-M1: Builder `max_count` ceiling can be silently exceeded after a merge

- **File:** `src/hash/compact.rs:808` (equality ceiling check),
  `src/hash/compact.rs:876,898` (`add_count` inserts/adds against `u32::MAX`,
  not `max_count`); mirrored sharded arms `src/hash/table.rs:471,495,518`.
- **Rationale:** Increment saturates with `if cnt == self.max_count`
  (compact.rs:808). The merge path `add_count` uses the `u32::MAX` predicate
  (`cnt > u32::MAX - count`, compact.rs:898) and inserts `count` directly
  (compact.rs:876) with **no** `max_count` clamp. When a counter is built via
  `KmerCounterBuilder::max_count(M)` with `M < u32::MAX` (newly honoured in
  Phase 5 — table.rs:1289-1305 routes through `with_max_count`), a key can
  saturate at `M`, then a `merge` adds another counter's count and pushes it to
  `M + c` (≤ u32::MAX, so no merge Err). Subsequent increments then test
  `cnt == M`, which is now false (`cnt > M`), so they keep incrementing past
  the ceiling — neither saturating nor returning Err. This violates the
  documented "saturating at max_count" contract for the builder+merge combo.
- **Mitigating context (why not High):** (a) the increment-vs-merge predicate
  divergence is explicitly documented (table.rs:85-88) and faithfully mirrored
  from the pre-existing sharded arm, so the differential oracle agrees — this
  is a preserved quirk, not a compact-specific regression; (b) the production
  CLI and PyO3 paths use `new()` ⇒ `max_count = u32::MAX`, where `cnt ==
  u32::MAX` and `cnt > u32::MAX - count` coincide and the breach is impossible;
  (c) reachability requires the library builder with `M ≤ u32::MAX/2` plus a
  merge of overlapping keys.
- **Recommendation (advisory):** harden the ceiling check to `cnt >=
  self.max_count` in both the compact core (compact.rs:808) and the sharded
  arms (table.rs:471,495,518), and clamp/validate `count` against `max_count`
  in `add_count` (or document that merge intentionally bypasses the builder
  ceiling). Orchestrator decides; no change required for Phase 5 acceptance.

## Low

### P5-L1: Full-guard can return a spurious `HashTableOverflow` for an existing key at exactly 100% load

- **File:** `src/hash/compact.rs:773` and `src/hash/compact.rs:873`.
- **Rationale:** The genuine-full guard runs after a stale `w == 0` load:
  `if self.occupied.load(Relaxed) >= capacity { return Err(full_error()) }`.
  Trace: threads A and B insert the same fresh key X with one empty slot left;
  B loads `w == 0` at X's probe slot before A's CAS; A wins the CAS and bumps
  `occupied` to `capacity`; B's subsequent Relaxed `occupied` load observes
  `capacity` and returns Err — even though X now exists and B should have
  fallen through to increment it. The comment "Never a false positive —
  occupied == live slots" (compact.rs:772) is true about occupancy but not
  about this operation: the increment could have succeeded.
- **Impact/severity:** loud Err (counting aborts with "raise --size"), **no
  count corruption or double-count**. Requires the table to reach literally
  100% occupancy, which the bounded triangular probe (limit 126, T_126=8001)
  practically precludes for hashed genomic keys — probe exhaustion fires well
  before full at the load-0.7 sizing. Hence Low.
- **Recommendation:** on a failed insert CAS, re-load the word and attempt the
  occupied/increment branch before honoring the full guard (or move the guard
  to only fire after probe exhaustion). Optional hardening; not a blocker.

### P5-L2: Compact core public API lacks a key-range `debug_assert` (release silently truncates out-of-range keys)

- **File:** `src/hash/compact.rs:762-764` (`increment_no_total`),
  `src/hash/compact.rs:866-867` (`add_count`), `src/hash/compact.rs:829-831`
  (`get_count`).
- **Rationale:** `raw = key >> self.lsize` is unmasked and there is no
  `debug_assert!(key < 1 << (2*k))`. For a valid key (`< 2^(2k)`) `raw <
  2^(2k−lsize) ≤ 2^32` and `raw << 32` fits the word. A direct caller of the
  pub core API passing an out-of-range key (`≥ 2^(2k)`) would, in release,
  silently truncate via `raw << 32` (debug: shift overflow panic) and place a
  corrupt word. The facade guards this at the boundary
  (`key_limit` spill routing, table.rs:454,462-487; `narrow_to_dense`
  debug_assert, table.rs:374-383), so production is safe — this is a
  defense-in-depth gap for future direct core callers, mirroring the existing
  T-03-09 release-truncation posture.
- **Recommendation:** add `debug_assert!(key < (1u64 << (2*self.k)))` (or mask)
  at the core entry points to fail fast under test. Advisory.

### P5-L3: Disk precheck aggregates all local filesystems and is blind to tmpfs

- **File:** `src/hash/compact.rs:1069-1097` (precheck),
  `src/hash/compact.rs:766-770` facade passes `std::env::temp_dir()`.
- **Rationale:** `sys_info::disk_info()` sums `f_bavail·f_bsize` over
  deduplicated `/dev/*` mounts (verified in sys-info-0.9.1 `c/linux.c`
  `device_space`), then the code converts decimal-KB→bytes via `×1000`
  (correct — sys-info divides by 1000). Two caveats: (a) on multi-filesystem
  hosts the aggregate can overestimate free space on the filesystem actually
  backing `TMPDIR`, so the precheck may pass yet the spill fails mid-write
  (error surfaces + RAII cleans — graceful); (b) tmpfs is excluded from the
  aggregate (non-`/dev/*`), so a tmpfs `TMPDIR` turns the spill into RAM
  (defeating the memory gate) and is invisible to the precheck. The code
  documents the single-filesystem caveat (compact.rs:1052-1053). This host's
  `/tmp` is ext4 on nvme0n1p2 (verified), so the production measurement is
  unaffected.
- **Recommendation:** optionally statvfs the specific `temp_dir` filesystem
  (and reject/warn on tmpfs) for an exact precheck. Advisory; documented
  limitation, not a defect on the target host.

### P5-L4: Bucket "uniformity premise" overstates balance for canonical keys (peak bucket ~2× estimate)

- **File:** `src/hash/compact.rs:1037-1038` (doc),
  `src/hash/compact.rs:1031` (~106 MB estimate); RESEARCH §10.8.
- **Rationale:** Canonical keys (`min(kmer, revcomp)`) are **not** uniform over
  the top-8-bit prefix space: the canonical constraint biases the leading
  bases, so roughly half the 256 prefix buckets are sparse/near-empty and the
  dense buckets hold ~2× the uniform share. Peak bucket at CRR is therefore
  ~213 MB rather than the documented ~106 MB. This is harmless against the
  45.19 GiB gate (orchestrator measured ~36.1 GiB end-to-end; one bucket
  resident at a time, compact.rs:1204,1228) and does not affect byte-identity
  or ordering — only the doc's memory estimate is optimistic.
- **Recommendation:** correct the doc estimate to "~0.2 GiB peak bucket
  (canonical prefix skew)" for accuracy. Advisory; no functional impact.

## Info / verified-correct notes (not findings)

- **P5-I1: Correct deviation from RESEARCH pitfall-6 sketch.** The research
  sketch proposed "linear decomposition `Inv·(s−T_j) = Inv·s ⊕ Inv·T_j` +
  j-search". The implementation instead uses **integer** modular subtraction
  `(s − T_j) & mask` and a direct sidecar `j` (no j-search), explicitly noting
  "NOT GF(2) XOR — there is no `Inv·T_j` linearity shortcut"
  (compact.rs:500-501). This is mathematically correct (the sketch's GF(2)
  linearity shortcut would be wrong for integer subtraction) and superior;
  verified by the exhaustive per-slot reconstruction unit gates
  (compact.rs:1331-1430) and the differential suite.
- **P5-I2: `await_sidecar` "bounded retry" wording.** The spin count is bounded
  (64) then yields, but retries are unbounded until publication
  (compact.rs:723-736). This always converges (winner publishes
  unconditionally, no fallible op between CAS and store; no deletions), so it
  is not a livelock bug — only the doc word "bounded" is loose.
- **P5-I3: `make_crr_slice.py` partial temp on early-error paths.** The
  FASTQ-validation early returns (make_crr_slice.py:116,124,131) leave the
  partial `.gz.tmp` on disk; only the records-mismatch path unlinks
  (make_crr_slice.py:142). Self-healing (the next run truncates the same path)
  and bench-only; the integrity gate, allowlist-only read, read-only source,
  atomic `replace`, and `mtime=0` byte-stability are all correct.

## Scope / method notes

- Reviewed only the Phase 5 files listed in frontmatter; PARALLEL SESSION
  genome-profiling source/tests and `.planning/{config,state,STATE,ROADMAP}`
  excluded. The 6-line clippy fix in `src/cli/commands/count.rs` and 2-line
  `src/kmer/encoding.rs` change within commit 02c374d were inspected as Phase 5
  context (redundant-cast removal + byte-string literal; behavior-preserving).
- No full cargo suite re-run (target lock); relied on orchestrator-verified
  gates plus targeted static reasoning and greps. sys-info unit semantics
  confirmed against the vendored crate C source; `/tmp` filesystem confirmed
  via `df -T`.
- All four SUMMARY deviations reviewed and judged consistent with the source
  (builder max_count now honoured; memory model capacity×9 deliberate update;
  bucketed write measurement-gated; keys-only path retained for differential).