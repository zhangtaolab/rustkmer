---
phase: 03-memory-safety
verified: 2026-12-20T08:56:38Z
status: gaps_found
score: 7/8 must-haves verified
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
covered_digest: "v4:sha256:0cd2b2c6c66decf4ca78be572357d22d5bee199a35f48ad325a5640b38ee0581"
gaps:
  - truth: "03-11 WR-04 closure: a failed prefix bucket aborts the merge loudly AND its shards remain on disk for recovery"
    status: failed
    reason: >
      CR-03 (new in 03-11). The loud abort is real, but the preservation
      promise is false on every public path. merge_prefix_buckets logs
      "PRESERVING ... shard file(s) for recovery" (prefix_cache_merge.rs:473-484)
      and the Err text at :573-580 points the user at those shards — yet
      `impl Drop for ExternalSortMerger` (:1229-1262) deletes every shard and
      closes the TempDir whenever keep_intermediate is false, with no
      preserve-on-failure flag. Reproduced through the public CLI: a planted
      failing bucket yields exit 1 with the preservation message, and the
      shard directory is GONE afterwards; with --keep-intermediate it
      survives. The unit test failed_bucket_aborts_the_merge_with_err
      (:1334-1376) asserts shard.exists() while the merger is still alive
      (never dropped), so it cannot detect this.
    artifacts:
      - path: "src/database/prefix_cache_merge.rs"
        issue: "Drop at :1229-1262 unconditionally removes shard_paths + dir.close() when !keep_intermediate; the WR-04 preservation branch at :473-484 has no effect on any public path."
      - path: "src/database/prefix_cache_merge.rs"
        issue: "Err message at :573-580 promises recoverable shards that Drop then deletes — the recovery claim is falsified."
      - path: "src/database/prefix_cache_merge.rs"
        issue: "failed_bucket_aborts_the_merge_with_err (:1334-1376) checks shard existence before Drop runs; vacuous for the preservation claim."
    missing:
      - "A preserve-on-failure flag (or equivalent) consulted by Drop, set when error_count > 0, so the logged recovery paths actually exist after the public call returns Err."
      - "A regression test that drops the merger (or calls the public to-path entry) and THEN asserts the failed bucket's shards still exist."
  - truth: "Prefix-cache per-bucket streaming merge preserves the input data (any shard larger than one ~4 MB batch)"
    status: failed
    reason: >
      CR-01 (pre-existing, origin ad08b29, but reachable through phase-03's
      own routing: --merge-mode streaming, or auto when a bucket exceeds
      merge_buffer_mb). read_batch_from_file_sync (prefix_cache_merge.rs:859-890)
      calls data.clear() at :864 and reads in 8192-byte units up to
      BATCH_BYTES = 4_000_000; 489 reads = 4,005,888 bytes, % 20 = 8, so each
      batch parses whole records and DISCARDS the partial-record tail while
      the BufReader has already advanced — the next batch starts mid-record.
      Reproduced through the public CLI on valid input (300,000 distinct
      21-mers concentrated in one bucket, two 6,000,000-byte shards):
      streaming output has 299,999 header records but only 200,295 unique
      k-mers — 99,706 input k-mers MISSING, 1 foreign k-mer — and the merge
      exits 0 (success). The memory route on the identical inputs is
      byte-perfect (300,000 unique, every count doubled). The 03-11
      integrity counter is fed from the writer's own count
      (merge_single_prefix_hashmap doc, :586-588), so it agrees with the
      corrupted stream and cannot fire. A bounded-memory claim is not
      satisfied by a route that silently corrupts valid input.
    artifacts:
      - path: "src/database/prefix_cache_merge.rs"
        issue: "read_batch_from_file_sync :859-890 — data.clear() at :864 discards the partial-record tail between ~4 MB batches; misalignment then corrupts every subsequent record."
      - path: "src/database/prefix_cache_merge.rs"
        issue: "Per-bucket dispatch :442-452 selects this reader for explicit streaming and for auto over-budget buckets — the corruption is on a reachable, advertised path."
    missing:
      - "Carry the partial tail across batches (parse floor(len/20)*20 bytes, drain only that prefix, remove data.clear())."
      - "A conservation test that forces the per-bucket STREAMING route on a shard > 4 MB (the existing conservation test uses auto+64MB, which selects hashmap and misses this)."
  - truth: "Mixed-canonical prefix-cache merge output is correctly canonicalized and its canonical label is truthful"
    status: failed
    reason: >
      CR-02 (pre-existing). split_files_by_prefix buckets by the CANONICAL
      prefix (processed_kmer, prefix_cache_merge.rs:282) but writes the RAW
      entry.kmer/entry.count (:285-286); per-bucket dedup keys on the raw
      value (:659), while final_canonical = has_canonical (format.rs:137)
      labels the output canonical=true. Reproduced through the public CLI:
      merging a canonical DB containing S=AAAACCCCGGGGTTTTAAAAA with a raw DB
      containing RC(S)=TTTTTAAAACCCCGGGGTTTT exits 0 and produces a
      canonical=true header with BOTH orientations as separate count-1
      records, instead of one canonical record with count 2. The CLI
      deliberately skips canonical compatibility validation for
      --use-prefix-cache (cli/commands/merge.rs:275), so this is the
      advertised mixed-canonical path.
    artifacts:
      - path: "src/database/prefix_cache_merge.rs"
        issue: ":282 buckets by canonical prefix but :285-286 writes raw k-mers; dedup at :659 keys on raw values, so a k-mer and its reverse complement never merge."
      - path: "src/cli/commands/merge.rs"
        issue: ":275 skips canonical validation under --use-prefix-cache, exposing the mislabeled output as a supported workflow."
    missing:
      - "Canonicalize the stored k-mer when final_canonical is true (write processed_kmer, not entry.kmer), or reject mixed-canonical inputs on this route."
      - "A mixed-canonical regression test asserting one collapsed record with summed count and a truthful header."
  - truth: "Streaming route validates cross-input compatibility (k size / canonical) before merging"
    status: partial
    reason: >
      WR-01 (warning). merge_databases_streaming_to_path reads only
      input_paths[0]'s header (format.rs:1356) and performs no cross-input
      validation; the memory route does validate. Reproduced against the
      public core API: streaming merge of a k=21 DB with a k=31 DB returns
      Ok(kmer_size=21, total_kmers=4) — incompatible sizes merged silently
      under the first input's k — while the memory route returns
      Err("Database 2 has k-mer size 31, expected 21"). Python's
      PyDatabase.merge (pyo3/src/database.rs:1381-1467) validates only the
      empty list, file existence and merge_mode, then calls this core entry
      directly, so Python users are exposed. The CLI is protected by its own
      validation loop. Warning-level: no plan must-have promises this
      validation, but it is a silent-data-integrity hole on a public surface.
    artifacts:
      - path: "src/database/format.rs"
        issue: ":1356 header-only read of input_paths[0] with no compatibility check across inputs on the streaming route."
      - path: "pyo3/src/database.rs"
        issue: ":1381-1467 no k-size/canonical cross-input validation before merge_databases_to_path at :1457."
    missing:
      - "Header-only compatibility validation (k size + canonical policy) shared by all routes, before any merge work."
  - truth: "A failed streaming to-path merge does not leave a destination that reads as a valid database"
    status: partial
    reason: >
      WR-02 (warning). merge_databases_streaming_to_path writes a
      placeholder header (total_kmers=0, file_size=0) and then
      File::create(output_path) TRUNCATES the destination up front
      (format.rs:1377-1392); records stream in afterwards (:1402-1406).
      Reproduced against the public core API with a deterministic mid-merge
      write failure (RLIMIT_FSIZE=4096, SIGXFSZ ignored): the merge returns
      Err("File too large (os error 27)"), the destination remains at 4096
      bytes, and RKDatabase::from_file_path accepts it as a VALID database
      with total_kmers=0, unique_kmers=0 — a partial file that reads as a
      successful empty merge. Any pre-existing output at the destination was
      already destroyed by the truncation. The prefix-cache route is atomic
      by rename (format.rs:1689) except the EXDEV fs::copy fallback
      (:1691-1700). Warning-level, but it converts a failed merge into
      silent data loss at the destination.
    artifacts:
      - path: "src/database/format.rs"
        issue: ":1392 File::create truncates the destination before merging; on Err (:1402-1406) a partial file with a valid-looking empty header remains."
    missing:
      - "Write to a temp file in the destination directory and rename on success (the prefix-cache route's pattern), or remove/restore the destination on failure."
deferred:
  - truth: "CLI merge validation materializes whole inputs before the bounded merge runs"
    addressed_in: "Pre-existing; not a phase-03 must-have. Surface to Phase 4 benchmarking (BENCH-03 peak memory)."
    evidence: >
      cli/commands/merge.rs execute_merge loads reference_db (input[0]) in
      full and materializes each remaining input via from_file_path in its
      validation loops (:165-299), including under --use-prefix-cache. Peak
      is ~2x the largest input before the bounded to-path merge starts, so
      "human-scale merges no longer OOM" is not yet end-to-end true for the
      CLI even though the merge core is bounded. The in-RAM merge_databases
      shim also still materializes by documented design; both public
      surfaces (CLI :455, Python :1457) now use merge_databases_to_path.
  - truth: "Remaining review warnings WR-03/WR-04(review)/WR-05/WR-06 and info IN-01..IN-05"
    addressed_in: "03-REVIEW-DISPOSITION.md — all 14 findings still disposition: open"
    evidence: >
      WR-03 (StreamingMergeIterator takes pending_error immediately, so
      iteration after an error silently truncates) is correctness-adjacent
      and should be triaged with CR-01. WR-05/WR-06 and the info items are
      robustness/hygiene. None is a phase must-have; all remain open.
human_verification:
  - item: "Execute the pyo3 merge contract tests against a freshly built extension"
    reason: >
      MERGE-04 parity is verified at code level (both surfaces call
      merge_databases_to_path with the same MergeConfig) and via the Rust
      suite, but the Python behavioral tests cannot run against the current
      build: the installed .so predates 03-10/03-11 and maturin packaging is
      broken (WINDOWS.md #4/#5/#11: python-source/module-name mismatch,
      --cov-fail-under=80 against a compiled extension). Fix packaging, then
      run pyo3/tests/test_database_merge.py (with -o addopts="") to confirm
      the Python surface end-to-end.
  - item: "Security follow-up: security_enforcement is enabled but no 03-SECURITY.md exists"
    reason: >
      .planning/config.json:46 security_enforcement=true; the phase directory
      contains no 03-SECURITY.md. Produce the phase security artifact or
      record an explicit waiver before ship.
  - item: "Refresh 03-VALIDATION.md — its evidence predates the gap-closure work"
    reason: >
      VALIDATION.md is audited 2026-10-07 (status validated,
      nyquist_compliant=false) and still records BLOCKER-1 (DENSE-01
      vacuous/inverted) as ESCALATED with DENSE-01 PARTIAL. 03-06 closed that
      blocker (independently re-measured here: ratio 0.5152), and 03-07..03-11
      changed the merge surface substantially. The per-requirement map and
      sign-off no longer match the shipped code; re-audit and update
      nyquist_compliant accordingly. deferred-items.md likewise still lists
      BLOCKER-1 as status: open.
  - item: "Triage the 14 open review findings; CR-01/CR-02/CR-03 need fix plans before phase acceptance"
    reason: >
      03-REVIEW-DISPOSITION.md records all 14 findings as open. The three
      criticals are reproduced in this verification and block a truthful
      declaration that the phase-03 merge routes are correct/safe.
---

# Phase 03: Memory Safety — Verification Report (Re-verification)

**Phase Goal:** Bounded-memory merge operations and dense k-mer storage for the common k ≤ 32 case
**Verified:** 2026-12-20T08:56:38Z
**Status:** gaps_found
**Re-verification:** Yes — supersedes the 2026-10-07 report (gaps_found, 4/7). This pass covers gap-closure plans 03-06..03-11 and the 2026-12-20 advisory code review (commit 327da22) plus its disposition.
**Score:** 7/8 must-haves verified (1 failed; 3 critical goal-level blockers, 2 warning-level gaps)

## Goal Achievement

**The dense half is now genuinely delivered. The merge half is bounded in
substance but not yet correct/safe, so the phase goal cannot be truthfully
declared achieved.**

All three gaps from the 2026-10-07 verification are closed and independently
re-verified (G1 DENSE-01 inversion, G2 unbounded streaming, G3 route-dependent
count corruption). The full Rust suite is green (557 passed / 0 failed across
37 binaries, run serially). But the new advisory review's three critical
findings are all real in the current tree, and I reproduced each through the
public API rather than inheriting the reviewer's numbers:

- **CR-01** — the per-bucket streaming reader silently corrupts any shard
  larger than one ~4 MB batch. My CLI probe lost **99,706 of 300,000** input
  k-mers while the merge reported **success (exit 0)**.
- **CR-02** — mixed-canonical prefix-cache merge writes raw k-mers under a
  `canonical=true` header; a k-mer and its reverse complement stay split.
- **CR-03** (new in 03-11) — failed-bucket shards promised "for recovery" are
  deleted by RAII Drop on every public path; the recovery claim is false.

A bounded-memory claim is not sufficient when reachable merge paths silently
corrupt data or recovery claims are false. CR-03 additionally falsifies
03-11's own WR-04 closure must-have.

## Re-verification of the Previous Gaps (all closed)

| Prev gap | Claim | Closure evidence (this pass) |
|----------|-------|------------------------------|
| G1 (DENSE-01 inverted) | KmerKey enum padded to 32 B; ratio 1.487 | `src/hash/key.rs` deleted; width now lives on the table (`CounterTable::Dense(DashMap<u64,u32>)` / `Wide`, table.rs:37-43, chosen once in `new` :163/:165). `stored_key_bytes()` (:188) matches the LIVE variant. Re-measured RSS at 4M entries: k21 = 35.66–35.80 B/entry vs k64 = 69.21–69.34 → **ratio 0.5152** (order A 0.5164), both allocation orders. `dense_memory_tests` (3) pass and are non-vacuous (real KmerCounter, live-variant accessor, /proc/self/status VmRSS). |
| G2 (streaming unbounded) | input[0] loaded in full; output accumulated in a Vec | `merge_databases_streaming_to_path` (format.rs:1337-1445) reads headers only (`read_header_of` :514/:1356) and writes one entry at a time (:1402-1406) — O(chunk), no Vec. `INMEMORY_BYTES_PER_KMER = 96` (:81, was 24) with per-route estimation (:925-951). `streaming_merge_peak_memory_is_bounded_by_chunk_not_dataset` derives its budget from the real estimator, proves the route before measuring, and caps RSS delta at 4×CHUNK_ENTRIES×32 B = 6.4 MB vs the 64 MB pre-fix body; passes. CLI (:455) and Python (:1457) both call `merge_databases_to_path`. |
| G3 (route parity / endianness) | read_from swapped counts > 1M | `KmerEntry::read_from` (format.rs:381-389) is now plain `u32::from_le_bytes` — heuristic deleted. `merge_route_parity_tests` (5) pass, including `routes_agree_and_are_exact_at_count_two_million` and `..._sixteen_million`; `record_layout_is_exactly_twenty_bytes_little_endian` pins the layout. 03-08 mutation evidence file shows genuine RED (2 golden tests FAILED under a dense-widening mutation). |

## Per-Requirement Verdicts

| Requirement | Verdict | Basis |
|-------------|---------|-------|
| MERGE-01 (streaming default, no OOM) | **PASS with critical caveat** | Merge core is bounded on the to-path route (G2 closed; chunk-derived RSS witness). BUT the reachable per-bucket streaming path silently corrupts (CR-01), and the CLI's pre-merge validation still materializes inputs (deferred; Phase 4 must measure end-to-end peak). Bounded ≠ correct. |
| MERGE-02 (admission control) | **PASS** | Header-only estimator, 96 B/k-mer per-route model, hard route + D-02 over-budget reject (format.rs:1237-1240); `merge_routing_tests` (13) pass with behavioral route probes. |
| MERGE-03 (RAII cleanup + sweep) | **PASS** | `merge_cleanup_tests` (29) pass: process-unique subdir, single sweep call site in `merge_prologue` (format.rs:1145), orphan/loose-chunk sweep, panic-unwind cleanup, concurrent-merge isolation. CR-03 is scored separately as the failed 03-11 recovery must-have, not a cleanup regression. |
| MERGE-04 (Python parity) | **PASS (code-level)** | Both surfaces call `merge_databases_to_path` with the same MergeConfig; Python reuses the CLI's `parse_memory_size` and validates merge_mode. Behavioral Python execution is blocked by pre-existing packaging defects → human_verification item. Inherits WR-01 (no cross-input validation on streaming). |
| DENSE-01 (u64, ~halved memory) | **PASS** | G1 closed; ratio 0.5152 measured independently; live-variant accessor; mutation-discriminating tests. |
| DENSE-02 (.rkdb v2 byte identity) | **PASS** | `golden_sha256_tests` (5) + `golden_tests` (34) pass; write-path byte reference and idempotence tests green; 03-08 RED evidence confirms the gates discriminate. |
| DENSE-03 (canonicalization correctness) | **PASS** | `dense_differential_tests` (6) + `dense_proptest_tests` (3) + `dense_merge_integration_tests` (3) pass on decoded maps. NOTE: this covers the counter path; the MERGE surface's mixed-canonical handling is broken separately (CR-02). |

## Observable Truths

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| 1 | k ≤ 32 stored as u64, ~halving counting memory (DENSE-01) | ✓ VERIFIED | ratio 0.5152 (was 1.487); live-variant `stored_key_bytes` 8 vs 16 |
| 2 | Streaming route is memory-bounded (MERGE-01) | ✓ VERIFIED | to-path writer O(chunk); chunk-derived RSS bound test passes |
| 3 | Routes produce identical data | ✓ VERIFIED | plain LE read_from; parity exact at 2M and 16M counts |
| 4 | Temp shards cleaned on any exit incl. sweep (MERGE-03) | ✓ VERIFIED | 29 cleanup tests; single sweep site; RAII subdir |
| 5 | u64/u128 counts + canonicalization match (DENSE-03) | ✓ VERIFIED | differential + proptest green on decoded maps |
| 6 | PyDatabase merge shares the CLI path (MERGE-04) | ✓ VERIFIED | both call merge_databases_to_path; Python execution pending (human item) |
| 7 | .rkdb v2 byte-identity preserved (DENSE-02) | ✓ VERIFIED | golden sha256 + write-path reference tests green |
| 8 | 03-11 WR-04: failed buckets abort loudly AND shards stay recoverable | ✗ FAILED | CR-03 reproduced: loud abort ✓, shards deleted by Drop ✗ |

**Score:** 7/8 must-haves verified. Goal-level blockers CR-01 and CR-02 are
additional failed correctness truths on reachable merge paths (pre-existing,
but they prevent the phase goal from being truthfully achieved).

## Independent Reproductions (this pass, public API only — no source modified)

Fixtures and probes live in the verifier scratch dir
(`~/.hermes/profiles/coder/cache/scratch/phase03-verify/`); the repo was not
modified. Encoding note: `encode_kmer_bytes_u128` is `(encoded << 2) | base`
(encoding.rs:233), so `get_prefix_4mer` (`kmer & 0xFF`) buckets on the LAST
four bases — the CR-01 fixture therefore fixes a CCCC suffix to concentrate
300,000 distinct 21-mers in one bucket.

### CR-01 — silent corruption on per-bucket streaming (CLI)

```
rustkmer count -k 21 -i big.fa -o big.rkdb          # 300,000 records, 6,000,042 B
rustkmer merge -i big.rkdb big.rkdb -o out_stream.rkdb \
    --use-prefix-cache --merge-mode streaming --max-memory 64MB   # exit 0
rustkmer merge -i big.rkdb big.rkdb -o out_mem.rkdb \
    --use-prefix-cache --merge-mode memory   --max-memory 64MB   # exit 0
```

| Route | Header records | Unique k-mers | Missing from input | Foreign | Counts |
|-------|----------------|---------------|--------------------|---------|--------|
| memory (control) | 300,000 | 300,000 | 0 | 0 | all exactly doubled |
| streaming | 299,999 | 200,295 | **99,706** | 1 | mismatched |

Both shards are exactly 6,000,000 B (> one 4 MB batch). Mechanism confirmed at
prefix_cache_merge.rs:859-890 (`data.clear()` + 8192-byte reads → 8-byte tail
discarded per batch, next batch misaligned). The merge reports success.

### CR-02 — mixed-canonical mislabel (CLI)

```
rustkmer count -k 21 -C -i canon.fa -o canon.rkdb   # S  = AAAACCCCGGGGTTTTAAAAA
rustkmer count -k 21    -i raw.fa   -o raw.rkdb     # RC = TTTTTAAAACCCCGGGGTTTT
rustkmer merge -i canon.rkdb raw.rkdb -o out_mixed.rkdb --use-prefix-cache  # exit 0
```

Output header: `Canonical: true`, `Total k-mers: 2`. Records: BOTH S and RC(S)
as separate count-1 entries. Correct result: one canonical record, count 2.

### CR-03 — recovery promise falsified (CLI, planted failing bucket)

A directory planted at an empty bucket's shard path
(`ext_sort_AAAA_file_000.tmp`) during bucketing forces that bucket to fail
(directory metadata len > 0 on ext4 selects it as non-empty; read fails).

| Case | Exit | "preserved … for recovery" logged | Subdir after merge | Planted shard after merge |
|------|------|-----------------------------------|--------------------|---------------------------|
| default | 1 | yes | **deleted** | **deleted** |
| --keep-intermediate | 1 | yes | survives | survives |

No partial .rkdb is written in either case (the mitigating half of WR-04
holds). The recovery half does not.

### WR-01 / WR-02 — core API probe crate (scratch, path-dep on the repo)

```
WR01 streaming: Ok kmer_size=21 total_kmers=4 canonical=false  <-- k21+k31 merged silently
WR01 memory:    Err Database 2 has k-mer size 31, expected 21
WR02 merge:     Err File too large (os error 27)        # RLIMIT_FSIZE=4096, SIGXFSZ ignored
WR02 destination file size after failed merge: 4096 bytes
WR02 read-back: Ok — VALID database: k=21 total_kmers=0 unique_kmers=0  <-- partial file reads as empty success
```

## Regression Evidence

`cargo test -- --test-threads=1` (serial, so the /proc/self/status RSS tests
are valid — review IN-03): **EXIT=0, 557 passed / 0 failed, 37 binaries.**
Phase-relevant binaries: lib 247; golden_tests 34; merge_cleanup 29;
merge_bounded_memory 26; merge_routing 13; dense_differential 6;
golden_sha256 5; merge_route_parity 5; dense_memory 3;
dense_merge_integration 3; dense_proptest 3; legacy_readback 3.
`cargo check --lib` clean. `src/hash/key.rs` confirmed deleted.

## Validation / Security / Ledger Follow-ups

- **03-VALIDATION.md is stale.** Audited 2026-10-07, status `validated`,
  `nyquist_compliant: false`; it still records BLOCKER-1 (DENSE-01) as
  ESCALATED and DENSE-01 as PARTIAL — both superseded by 03-06 (re-measured
  here). Its per-requirement map and sign-off predate 03-07..03-11 and no
  longer match the shipped code. Re-audit required (human item).
- **deferred-items.md** still lists BLOCKER-1 as `status: open` — stale.
- **Security:** `security_enforcement: true` (config.json:46) but no
  03-SECURITY.md exists in the phase directory → verification/security
  follow-up (human item).
- **WINDOWS.md `open_count: 5`** — pyo3 packaging/coverage defects (#4/#5/#11)
  remain open and block `/gsd-ship`; they also block Python behavioral
  verification of MERGE-04.
- **Decision-coverage gate:** `check decision-coverage-verify` → skipped
  (no CONTEXT.md), non-blocking.
- **Review disposition:** all 14 findings `open`; CR-01/CR-02 pre-existing,
  CR-03 new in 03-11.

## Recommended Next Steps

1. Fix CR-03 (preserve-on-failure flag consulted by Drop + a post-Drop
   regression test) — it falsifies a shipped gap-closure claim.
2. Fix CR-01 (carry the partial record tail across batches) and CR-02
   (canonicalize stored k-mers or reject mixed-canonical on this route), each
   with a route-forcing regression test.
3. Triage WR-01/WR-02 (shared header-only compatibility validation; atomic
   streaming destination) and the remaining open warnings.
4. Refresh 03-VALIDATION.md + deferred-items.md; produce or waive
   03-SECURITY.md; fix pyo3 packaging and run the Python contract tests.
5. Re-verify after fixes; do not advance to Phase 4 / ship while the three
   criticals are open.
