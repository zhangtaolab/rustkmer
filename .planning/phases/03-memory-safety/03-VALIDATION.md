---
phase: 3
slug: memory-safety
status: validated
nyquist_compliant: false
wave_0_complete: true
created: 2026-07-02
validated: 2026-12-20
---

# Phase 3 — Validation Strategy

> Per-phase validation contract for feedback sampling during execution.
> Sourced from `03-RESEARCH.md` §"Validation Architecture".
>
> **Status note (2026-12-20):** re-audited post gap-closure execution (plans 03-01…03-16,
> HEAD `e51b2d9`). The stale 2026-10-07 **BLOCKER-1 (DENSE-01)** is **RESOLVED** by plan
> 03-06 (concrete `CounterTable::Dense/Wide` tables + live-variant accessors), mutation-proven
> non-vacuous. The Per-Requirement / Per-Task maps are rebuilt across all 16 plans.
> `nyquist_compliant` remains **false** only because MERGE-04's Python boundary is
> manual-only this phase (pyo3 packaging defects WINDOWS #4/#5/#11); the Rust core is
> fully covered. 6 of 7 requirements are fully automated-covered.

---

## Test Infrastructure

| Property | Value |
|----------|-------|
| **Framework** | `cargo test` (built-in) + `proptest 1.5` (Rust property tests); `pytest >=7.0` (Python contract tests for pyrustkmer — **blocked this phase**, see below) |
| **Config file** | Root: none (cargo defaults). pyo3: `pyo3/pyproject.toml` `[tool.pytest.ini_options]` (coverage gate `--cov-fail-under=80`) |
| **Quick run command** | `cargo test --lib` |
| **Full suite command (this phase, cargo-only)** | `cargo test` (598 passed / 0 failed / 3 ignored across 38 targets) |
| **Estimated runtime** | ~10–60 seconds (Rust lib + integration; pyo3 wheel build + pytest excluded) |

**Verified 2026-12-20.** `cargo test` exits 0 (598 passed, 0 failed, 3 ignored).
`cargo clippy --all-targets -- -D warnings` clean on the root crate.

> ⚠️ **pyo3 packaging defects make the Python full-suite command unrunnable this phase**
> (03-05 Deviations 2/4, logged in `deferred-items.md` + `.planning/WINDOWS.md` #4/#5/#11;
> not caused by Phase 3):
> 1. `pyo3/pyproject.toml` sets `python-source = "."`, but `pyo3/pyrustkmer/` has never existed —
>    `maturin develop` / `maturin build` both exit 1.
> 2. `addopts` forces `--cov=pyrustkmer --cov-fail-under=80`, structurally 0% for a compiled
>    extension, so every `pytest` invocation exits 1.
>
> **MERGE-04 Python boundary is manual-only** until packaging is fixed. Last known green
> (2026-10-07 workaround): `~/.cache/rustkmer-venv/bin/python -m pytest tests/test_database_merge.py -o addopts="" -q` → 11 passed.
> The bounded core entry point (`pyo3/src/database.rs:1457` → `RKDatabase::merge_databases_to_path`)
> is covered by construction via the Rust suites.

---

## Sampling Rate

- **After every task commit:** Run `cargo test --lib`
- **After every plan wave:** Run `cargo test` (full Rust suite; pyo3 excluded this phase)
- **Before `/gsd-verify-work`:** Full Rust suite green; `cargo clippy --all-targets -- -D warnings` clean; MERGE-04 Python boundary deferred to packaging fix
- **Max feedback latency:** ~60 seconds

---

## Per-Requirement Verification Map

> Every requirement maps to at least one automated test. Status is the **measured** post-execution
> result (2026-12-20, cargo-only): ✅ covered / ⚠️ partial / ❌ missing.

| Req ID | Behavior | Test Type | Automated Command | Test File | Status |
|--------|----------|-----------|-------------------|-----------|--------|
| MERGE-01 | Merge defaults to streaming; oversized estimate routes to streaming; bounded entry-by-entry writer; multi-batch conservation | unit + integration | `cargo test --test merge_routing_tests`; `cargo test --test merge_bounded_memory_tests`; `cargo test --test dense_merge_integration_tests` | `tests/merge_routing_tests.rs` (33), `tests/merge_bounded_memory_tests.rs` (26, RSS peak Δ 1,617,920 B < 6,400,000 B), `tests/dense_merge_integration_tests.rs` (3), `tests/merge_streaming_route_tests.rs` (26) | ✅ covered |
| MERGE-02 | Admission control: estimate > budget hard-routes to streaming; header-only read (NO entry materialization); per-route 96 B/k-mer model | unit + integration | `cargo test --test merge_routing_tests estimator`; `cargo test --lib merge_admission_control` | `tests/merge_routing_tests.rs` (2 estimator) + `src/database/format.rs` mod `merge_admission_control` (6) | ✅ covered |
| MERGE-03 | Failed/interrupted merge cleans up temp shards; failed-bucket shards survive post-Drop for recovery; atomic output; startup sweep | integration + unit | `cargo test --test merge_cleanup_tests`; `cargo test --lib prefix_cache_merge`; `cargo test --lib atomic_writer`; `cargo test --lib temp_lifecycle` | `tests/merge_cleanup_tests.rs` (32), lib `prefix_cache_merge` (12), `atomic_writer` (3), `temp_lifecycle` (1) | ✅ covered |
| MERGE-04 | `PyDatabase.merge` threads `max_memory`/`merge_mode` kwargs through to the bounded core | Python contract + core | core: cargo commands above; Python: **unrunnable this phase** (WINDOWS #4/#5/#11) | core: all Rust suites; Python: `pyo3/tests/test_database_merge.py` (10 fns / 12 items) | ⚠️ **PARTIAL — core covered by construction; Python boundary manual-only** |
| DENSE-01 | k ≤ 32 counter uses u64 internally; `memory_usage()`/`stored_key_bytes()` reflect live variant; real RSS ~halved vs u128 | unit + integration (RSS) | `cargo test --lib hash::table`; `cargo test --test dense_memory_tests`; `cargo test --test dense_differential_tests` | `src/hash/table.rs` tests (16), `tests/dense_memory_tests.rs` (3, RSS ratio **0.5152**), `tests/dense_differential_tests.rs` (6) | ✅ covered — **BLOCKER-1 RESOLVED** |
| DENSE-02 | `.rkdb` v2 byte-identity preserved post-dense; golden sha256 baselines unchanged; cross-route header parity | integration (golden) | `cargo test --test golden_sha256_tests`; `cargo test --test golden_tests`; `cargo test --test merge_route_parity_tests` | `tests/golden_sha256_tests.rs` (5), `tests/golden_tests.rs` (34), `tests/merge_route_parity_tests.rs` (5) | ✅ covered |
| DENSE-03 | u64 path canonicalization + counts == u128 path (decoded-level differential, D-04/D-05); mixed-canonical collapse | integration + property | `cargo test --test dense_differential_tests`; `cargo test --test dense_proptest_tests` | `tests/dense_differential_tests.rs` (6), `tests/dense_proptest_tests.rs` (3), `dense_merge_integration_tests.rs::dense_count_then_merge_matches_u128_merge_k21` | ✅ covered |

### Measured Results (2026-12-20)

| Suite | Result |
|-------|--------|
| `cargo test` (full) | **exit 0** — 598 passed, 0 failed, 3 ignored (38 targets) |
| `cargo test --test merge_routing_tests` | 33 passed, 0 failed |
| `cargo test --test merge_cleanup_tests` | 32 passed, 0 failed |
| `cargo test --test merge_bounded_memory_tests` | 26 passed, 0 failed (default parallelism; SERIAL RSS gate) |
| `cargo test --test merge_streaming_route_tests` | 26 passed, 0 failed |
| `cargo test --test dense_differential_tests` | 6 passed, 0 failed |
| `cargo test --test dense_proptest_tests` | 3 passed, 0 failed |
| `cargo test --test dense_memory_tests` | 3 passed, 0 failed (RSS ratio 0.5152) |
| `cargo test --test golden_sha256_tests` | 5 passed, 0 failed |
| `cargo test --test golden_tests` | 34 passed, 0 failed |
| `cargo test --test merge_route_parity_tests` | 5 passed, 0 failed |
| `cargo test --lib hash::table` | 16 passed, 0 failed |
| `cargo test --lib dense_counter_memory` | 1 passed (`dense_counter_memory_usage_halved_for_k21`, live-variant assertions) |
| `cargo clippy --all-targets -- -D warnings` (root) | **clean** |

### Per-Task Verification Map

> 34 tasks across 16 plans. Status: ✅ green · ⚠️ partial/manual-only · ❌ red.
> Threat refs are carried in each PLAN's `<threat_model>`; secure-behavior summaries below.

| Task ID | Plan | Wave | Requirement | Secure Behavior | Automated Command | Status |
|---------|------|------|-------------|-----------------|-------------------|--------|
| 03-01-01 | 01 | 0 | MERGE-01, MERGE-02 | Wave-0 RED stubs scaffold the routing contract | `cargo test --test merge_routing_tests` | ✅ green |
| 03-01-02 | 01 | 1 | MERGE-01, MERGE-02 | Header-only estimator; hard-route; D-02 reject branch | `cargo test --test merge_routing_tests` | ✅ green |
| 03-02-01 | 02 | 0 | MERGE-03 | Wave-0 RED stubs for temp lifecycle | `cargo test --test merge_cleanup_tests` | ✅ green |
| 03-02-02 | 02 | 1 | MERGE-03 | RAII on prefix-cache path + process-unique subdir + startup sweep | `cargo test --test merge_cleanup_tests` | ✅ green |
| 03-03-01 | 03 | 0 | DENSE-01/02/03 | Wave-0 RED stubs: 3 test binaries | `cargo test --test dense_differential_tests` | ✅ green |
| 03-03-02 | 03 | 1 | DENSE-01/02/03 | Width-aware counter (superseded by 03-06 concrete tables) | `cargo test --lib dense_counter_memory`; `cargo test --test golden_sha256_tests` | ✅ green (BLOCKER-1 resolved by 03-06) |
| 03-04-01 | 04 | 2 | MERGE-01, MERGE-02, DENSE-02, DENSE-03 | Cross-plan composition: u64 count → .rkdb → bounded merge → decode, 4-way equality | `cargo test --test dense_merge_integration_tests` | ✅ green |
| 03-05-01 | 05 | 0 | MERGE-04 | Wave-0 RED stubs for the Python merge contract | `pytest tests/test_database_merge.py` | ⚠️ manual-only (packaging blocked; last green 2026-10-07) |
| 03-05-02 | 05 | 1 | MERGE-04 | `max_memory`/`merge_mode` kwargs threaded into `MergeConfig` | `pytest tests/test_database_merge.py -o addopts=""` | ⚠️ manual-only (core inherited by construction) |
| 03-06-01 | 06 | 1 | DENSE-01 | Width on TABLE not KEY; concrete Dense/Wide DashMaps; KmerKey deleted | `cargo test --lib hash::table` (16) | ✅ green |
| 03-06-02 | 06 | 1 | DENSE-01 | Live-variant observation + real RSS measurement replace self-fulfilling assertions | `cargo test --lib dense_counter_memory` (1); `cargo test --test dense_memory_tests` (3) | ✅ green (M1/M2 mutation RED) |
| 03-06-03 | 06 | 1 | DENSE-01/02/03 | Full-suite gate, no regression | `cargo test` (598/0/3) | ✅ green |
| 03-07-01 | 07 | 1 | DENSE-02, MERGE-01 | Endianness heuristic deleted; read_from exact inverse of write_to | `cargo test --test merge_route_parity_tests` (5) | ✅ green |
| 03-07-02 | 07 | 1 | DENSE-02 | Threshold round-trip table pins formerly-corrupted counts | `cargo test --test merge_route_parity_tests`; `cargo test --lib kmer_entry_round_trips` (1) | ✅ green |
| 03-07-03 | 07 | 1 | MERGE-01, DENSE-02 | Routes identical above old 1M threshold (2M & 16M exact) | `cargo test --test merge_route_parity_tests routes_agree` (2) | ✅ green |
| 03-08-01 | 08 | 1 | DENSE-02 | Real write-path differential vs hand-built reference bytes; k=32 high bytes zero on disk | `cargo test --test golden_sha256_tests` (5) | ✅ green |
| 03-09-01 | 09 | 2 | MERGE-02 | Header-only read at 3 call sites; no input materialization | `cargo test --lib merge_admission_control` (6); `cargo test --test merge_routing_tests estimator` (2) | ✅ green |
| 03-09-02 | 09 | 2 | MERGE-03, MERGE-02 | Prefix-cache intermediate in RAII subdir; 1 GB floor no longer overrides budget | `cargo test --test merge_routing_tests prefix_cache_intermediate` (1); `cargo test --test merge_cleanup_tests` (32) | ✅ green |
| 03-09-03 | 09 | 2 | MERGE-02 | Each route charged its actual peak (24→96 B); model discriminates | `cargo test --test merge_routing_tests model_change` (1) | ✅ green |
| 03-10-01 | 10 | 3 | MERGE-01 | `merge_databases_to_path`; streaming writes entry-by-entry | `cargo test --test merge_bounded_memory_tests` (26) | ✅ green |
| 03-10-02 | 10 | 3 | MERGE-01, MERGE-04 | CLI + pyo3 front-ends point at bounded path | `cargo test --test merge_bounded_memory_tests to_path_and_in_ram` (1); pyo3:1457 inspection | ✅ core (Python manual-only) |
| 03-10-03 | 10 | 3 | MERGE-01, DENSE-02 | RSS bounded by pinned chunk (1.62 MB < 6.4 MB); header field-parity incl. file_size=0 | `cargo test --test merge_bounded_memory_tests streaming_merge_peak` (1); header-parity (1) | ✅ green |
| 03-11-01 | 11 | 3 | MERGE-03 | Failed bucket aborts loudly; shards stay recoverable | `cargo test --lib failed_bucket` (2) | ✅ green |
| 03-11-02 | 11 | 3 | MERGE-03, MERGE-01 | Block concatenation; sweep reclaims loose chunks | `cargo test --test merge_cleanup_tests sweep_reclaims_stale_loose` (1); `cargo test --lib temp_lifecycle` (1) | ✅ green |
| 03-11-03 | 11 | 3 | MERGE-03 | Conservation check replaces tautological warning | `cargo test --test merge_cleanup_tests prefix_cache_merge_conserves` (1) | ✅ green |
| 03-12-01 | 12 | 1 | MERGE-01, MERGE-03 | CR-01: partial-tail carried across batches; >4 MB multi-batch conservation | `cargo test --test merge_cleanup_tests prefix_cache_streaming_conserves_multi_batch_shard` (1); `cargo test --lib batch_reader` (2) | ✅ green |
| 03-12-02 | 12 | 1 | MERGE-01 | IN-05 streaming saturating folds + full-suite gate | `cargo test --lib streaming_per_bucket_count_saturates` (1); `cargo test` | ✅ green |
| 03-13-01 | 13 | 2 | DENSE-03, MERGE-01 | CR-02: mixed-canonical collapse to ONE canonical record, summed count | `cargo test --test merge_cleanup_tests prefix_cache_mixed_canonical` (1); `cargo test --test merge_streaming_route_tests prefix_cache_route_still_allows` (1) | ✅ green |
| 03-13-02 | 13 | 2 | MERGE-03 | WR-04 impossible guard removed; IN-05 hashmap fold saturates; pure-raw not forced canonical | `cargo test --lib hashmap_per_bucket_count_saturates` (1); `cargo test --test merge_cleanup_tests prefix_cache_pure_raw` (1) | ✅ green |
| 03-14-01 | 14 | 3 | MERGE-03 | CR-03: shards survive AFTER Drop on failure; success still releases | `cargo test --lib failed_bucket_shards_survive_drop` (1); `successful_bucket_releases` (1); `successful_merge_drop_removes_subdir` (1); `cargo test --test merge_cleanup_tests successful_prefix_merge_releases` (1) | ✅ green |
| 03-14-02 | 14 | 3 | MERGE-03 | WR-05 fail-closed None arm; IN-02 truthful floor log; overflow-safe budget parser | `cargo test --lib should_remove_shards_truth_table` (1); `cargo test --lib parse_memory_size` (1) | ✅ green |
| 03-15-01 | 15 | 4 | MERGE-01, MERGE-04 | WR-01: one strict validator; cross-route message parity (k + canonical, verbose appendix) | `cargo test --test merge_streaming_route_tests` (26; 6 specific) | ✅ green |
| 03-15-02 | 15 | 4 | MERGE-01, MERGE-03 | WR-02: atomic temp+rename; destination preserved on rejection & mid-merge failure | `cargo test --lib atomic_writer` (3); `cargo test --test merge_streaming_route_tests incompatible_streaming` + `streaming_to_path_failure` (2) | ✅ green |
| 03-15-03 | 15 | 4 | MERGE-01 | IN-01 dead accumulator removed; IN-04 double prologue documented intentional | `cargo test` (598); structural | ✅ green |
| 03-16-01 | 16 | 1 | MERGE-01 | WR-03: sticky iterator termination; no records after read error (EISDIR repro) | `cargo test --lib streaming_merge` (8) | ✅ green |
| 03-16-02 | 16 | 1 | MERGE-01, MERGE-03 | IN-03 SERIAL mutex RSS gate; WR-06 sweep docs + merge-prefix branch tested | `cargo test --test merge_bounded_memory_tests` (26, default parallelism); `cargo test --lib temp_lifecycle` (1) | ✅ green |

---

## Wave 0 Requirements

- [x] `tests/merge_routing_tests.rs` — MERGE-01/02 — **33 tests green**
- [x] `tests/merge_cleanup_tests.rs` — MERGE-03 — **32 tests green**
- [x] `tests/dense_differential_tests.rs` — DENSE-03 — **6 tests green**
- [x] `tests/dense_proptest_tests.rs` — DENSE-03 — **3 tests green**
- [x] `tests/golden_sha256_tests.rs` — DENSE-02 — **5 tests green**
- [x] `tests/dense_memory_tests.rs` — DENSE-01 real RSS — **3 tests green** (added by 03-06)
- [x] `tests/merge_bounded_memory_tests.rs` — MERGE-01 bounded writer/RSS — **26 tests green** (03-10/03-16)
- [x] `tests/merge_streaming_route_tests.rs` — WR-01/WR-02 streaming validation/atomic writer — **26 tests green** (03-15)
- [x] Inline `#[cfg(test)]` in `src/hash/table.rs` — DENSE-01 live-variant — **16 tests green, non-vacuous (BLOCKER-1 resolved)**
- [ ] `pyo3/tests/test_database_merge.py` — MERGE-04 Python contract — **manual-only this phase** (packaging blocked; last green 2026-10-07: 11 passed)

*Framework check: `cargo test` configured; `proptest 1.5` dev-dep. No new framework install needed.*

---

## Manual-Only Verifications

| Behavior | Requirement | Why Manual | Test Instructions |
|----------|-------------|------------|-------------------|
| Python boundary contract (`PyDatabase.merge` kwargs → bounded core) | MERGE-04 | pyo3 packaging defects (WINDOWS #4/#5/#11) make maturin/pytest unrunnable this phase; core covered by construction (`pyo3/src/database.rs:1457` → `merge_databases_to_path`). `human_judgment: true`. | After packaging fix: `~/.cache/rustkmer-venv/bin/python -m pytest tests/test_database_merge.py -o addopts="" -q` — expect 12 items green. |

> DENSE-01's real per-entry memory cost is **no longer manual-only**: `tests/dense_memory_tests.rs`
> measures real RSS (ratio 0.5152 at 4M entries, both orders). Human-scale no-OOM behavior on
> CRR1936095 remains a **Phase 4** benchmark concern; Phase 3 proves routing/cleanup/correctness
> logic on synthetic inputs (estimator `total_kmers × 96 > budget`, size-independent).

---

## BLOCKER-1 — DENSE-01 storage-width assertion (RESOLVED 2026-12-20)

**Severity:** was BLOCKER (vacuous assertion). **Status:** RESOLVED by plan 03-06; closed by this re-audit.

### Resolution evidence

1. **Code:** `KmerKey` enum deleted. `CounterTable::Dense(DashMap<u64,u32>)` / `Wide(DashMap<u128,u32>)`
   concrete tables; width selected once in `KmerCounter::new` (`src/hash/table.rs:162`).
   `stored_key_bytes()` / `uses_dense_storage()` / `memory_usage()` all `match &self.table` —
   they read the **live variant**, never re-derive from `kmer_length`.
2. **Green run:** `dense_counter_memory_usage_halved_for_k21` asserts `stored_key_bytes()==8` +
   `uses_dense_storage()` for k=21 (and 16/false for k=64) before the arithmetic; payload ratio
   pinned 0.4–0.7, exact saving `N*8`. Differential + integration tests assert the live width too.
3. **Mutation probes** (scratch copy, repo impl untouched; logs in `cache/scratch/nyquist03/`):
   - **M1 "always build Wide"** (the exact BLOCKER-1 revert): **9 tests RED** across 3 binaries —
     incl. `dense_counter_memory_usage_halved_for_k21` (`left: 16, right: 8`), the RSS test, and
     all 4 `dense_u64_matches_u128_*` differential tests. k=64 wide-side controls stayed green.
   - **M2 "always build Dense"**: RED on the wide side — k=64 width assertions (`left: 8, right: 16`)
     + narrowing-guard panics.
4. **Measurement:** k21/k64 bytes-per-entry ratio **0.5152** (order A 0.5164 / B 0.5152);
   pre-fix baseline was 1.487 (inverted). "Roughly halved" confirmed on real counters.

DENSE-03 correctness and DENSE-02 on-disk bytes were never affected (decoded-level differential
and golden sha256 remain sound and green).

---

## Validation Sign-Off

- [x] All tasks have `<automated>` verify or justified manual-only — 34/34 tasks (32 automated-green, 2 MERGE-04 Python manual-only)
- [x] Sampling continuity: no 3 consecutive tasks without automated verify
- [x] Wave 0 covers all MISSING references — all planned Rust test files exist and run green
- [x] No watch-mode flags
- [x] Feedback latency < 120s (full `cargo test` measured well under)
- [ ] `nyquist_compliant: true` — **NOT set**: MERGE-04 Python boundary is manual-only (documented exception); 6/7 requirements fully automated-covered

**Coverage summary:** 6 of 7 requirements fully covered (MERGE-01, MERGE-02, MERGE-03, DENSE-01,
DENSE-02, DENSE-03). **MERGE-04 is PARTIAL** — Rust core covered by construction; Python boundary
manual-only pending packaging fix. **BLOCKER-1 (DENSE-01) is RESOLVED** (mutation-proven non-vacuous).

**Non-vacuity audit result.** Mutation probes M1/M2 prove the DENSE-01 width assertions discriminate.
Routing tests use behavioral probes (nonexistent temp_dir → streaming Err / in-memory Ok); bounded-memory
RSS gate self-serializes via SERIAL mutex (26/26 at default parallelism); gap-closure conservation /
mixed-canonical / post-Drop / atomic-writer tests each have a failing-capable RED predecessor.

**Deferred review findings (not Nyquist gaps):** WR-07 (damaged-shard fail-open asymmetry), IN-06
(Drop log mislabel), IN-07 (parent-dir fsync) remain deferred per `03-REVIEW-DISPOSITION.md`.

**Out-of-scope notes:** default-parallelism `cargo test` can flake
`config::manager::tests::test_config_file_operations` (Phase 1 env-override race; passes isolated/serialized)
— recommend a WINDOWS entry, not a Phase 3 blocker. `tests/dense_merge_integration_tests.rs:441` still
derives budget with the old 24 B/k-mer constant (behaviourally safe; recommend syncing to 96 B model).

**Approval:** validated 2026-12-20 — **PARTIAL** (MERGE-04 Python manual-only; 6 requirements fully verified; BLOCKER-1 resolved)

## Validation Audit 2026-12-20

| Metric | Count |
|---|---|
| requirements_covered | 6 |
| requirements_partial | 1 |
| tasks_green | 32 |
| tasks_manual_only | 2 |
| blockers_resolved | 1 |
| new_tests | 0 |
| full_suite_passed | 598 |
| full_suite_failed | 0 |
