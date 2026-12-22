---
phase: 5
slug: counting-throughput-optimization
# status lifecycle: draft (seeded by plan-phase) → validated (set by validate-phase §6)
status: validated
nyquist_compliant: true
wave_0_complete: true
created: 2026-12-22
validated: 2026-12-22
---

# Phase 5 — Validation Strategy

> Per-phase validation contract for feedback sampling during execution.
> Source: 05-RESEARCH.md §15 (Validation Architecture) + §12 pitfalls + §16 security.
>
> **Status note (2026-12-22, validated):** all 4 plans (05-01…05-04) executed across 4 waves
> (commits `8ff3d22..23375e1`, 17 commits) and audited post-execution by the Nyquist auditor
> against real executed tests/gates recorded in the SUMMARYs (orchestrator-verified, not
> SUMMARY-trusted). `status: validated`, `nyquist_compliant: true`, `wave_0_complete: true`.
> **9/10 validation items (V1–V8, V10) are automated-green with executed evidence; 1/10 (V9,
> BENCH-02 CRR verdict) is honestly manual-only / user-scheduled (D-04)** — the runbook +
> structural verdict guard were delivered and verified, but the ~3 h fair CRR1936095
> median-of-3 run is NOT auto-launched and **BENCH-02 is NOT claimed**. This mirrors the
> Phase-4 precedent (guarded harness automated; milestone verdict manual-only, not a
> fabricated green). Realized full suite: `cargo test --workspace` = **639 passed / 0 failed /
> 3 ignored** (39 binaries); release+dev golden 5/5 UNCHANGED; clippy `-D warnings` 0; fmt clean;
> wheel `pyrustkmer-0.5.0-cp311`. See the Post-Execution Coverage Audit below.

---

## Test Infrastructure

| Property | Value |
|----------|-------|
| **Framework** | cargo test (Rust 1.99.0); release golden gate `cargo test --release --test golden_sha256_tests` |
| **Config file** | Cargo.toml (workspace); no new deps (D-05) |
| **Quick run command** | `cargo test --lib hash::compact` (new compact-table unit tests) |
| **Full suite command** | `cargo test --workspace` (baseline dev 601 / release 600, 0 fail, 3 ignored) |
| **Estimated runtime** | ~60-120 seconds full suite; quick compact unit tests < 30s |

---

## Sampling Rate

- **After every task commit:** Run the task's `<verify>` command (compact unit / differential subset) — target < 60s
- **After every plan wave:** Run `cargo test --workspace` green before wave merge
- **Before `/gsd-verify-work`:** Full suite + release golden 5/5 + `cargo fmt --check` + `cargo clippy -D warnings` + pyrustkmer wheel build (FOUND-01) must be green
- **Max feedback latency:** 60 seconds for quick checks; full suite ≤ ~120s

---

## Per-Task Verification Map

> Task IDs finalized by the planner; rows below are the requirement-keyed gates every plan must satisfy.
> Threat refs: see 05-RESEARCH.md §16 (ASVS L1) — V5 input validation / V7 error handling / V13 API.
> **Post-execution statuses audited 2026-12-22 against executed evidence in 05-01…05-04 SUMMARYs.**

| Gate ID | Req | Threat Ref | Secure Behavior | Test Type | Automated Command | File Exists | Status |
|---------|-----|------------|-----------------|-----------|-------------------|-------------|--------|
| 05-V1 | DENSE-03 | V5 | counts byte-identical to DashMap oracle (total/unique/full sorted multiset/get_count/.rkdb SHA) | differential | `cargo test --test dense_differential_tests` | ✅ tests/dense_differential_tests.rs (18 tests) | ✅ green — 18/0; compact==DashMap oracle==u128==golden bytes (05-02 T2 `755aba2` + 05-04 T1 `b46f5df`) |
| 05-V2 | DENSE-01/02 | V5 | .rkdb v2 byte-identical sorted; 5 golden vectors unchanged | golden | `cargo test --release --test golden_sha256_tests` | ✅ tests/golden_sha256_tests.rs (5 tests) | ✅ green — 5/5 release + 5/5 dev UNCHANGED; goldens NOT regenerated (D-10) (05-03 T1 + 05-04 T1) |
| 05-V3 | DENSE-03 | V5 | GF(2) home reconstruction exact incl triangular reprobe backtracking | unit | `cargo test --lib hash::compact::tests::reconstruct` | ✅ src/hash/compact.rs:1337 | ✅ green — compact lib 8/0; recon_bad=0 across 7 configs, crafted same-home forces j>0 (05-01 T2 `b5d9319`) |
| 05-V4 | DENSE-03 | V7 | overflow saturates u32::MAX AND returns Err (no increment); max_count builder honored | unit | `cargo test --lib hash::compact::tests::overflow` | ✅ src/hash/compact.rs:1434 | ✅ green — max_count=3: 4th Err, count stays 3; u32::MAX saturates no wrap; builder fix (05-01 T2 + 05-02 T1 `10d5f76`) |
| 05-V5 | DENSE-03 | V5 | empty-marker (word 0) vs all-A k-mer (raw 0, count≥1) no collision; probe-to-empty correct | unit | `cargo test --lib hash::compact::tests::empty_marker` | ✅ src/hash/compact.rs:1500 | ✅ green — key 0 non-zero word; tracer_all_a_raw_zero_kmer byte-identical (05-01 T2 `b5d9319`) |
| 05-V6 | FOUND-03 | V5 | concurrent insert+increment+get_count: sum(counts)==total windows, unique==oracle distinct, hot-key exact, one unique increment per insert race | concurrency | `cargo test --test parallel_count_tests` | ✅ tests/parallel_count_tests.rs (10+1 ignored) | ✅ green — 10/0 +1 ignored; 6 compact stress tests, `compact_capacity().is_some()` non-vacuous (05-03 T1 `3b406c1`) |
| 05-V7 | DENSE-01 | V5 | memory_usage model + dense_memory_tests ratio constants updated deliberately (not silent deletion) | unit | `cargo test --test dense_memory_tests` | ✅ tests/dense_memory_tests.rs (4 tests) | ✅ green — 4/0; k21/k64 RSS ratio 0.2727/0.3562; capacity*9 model documented (05-02 T3 `ef36a7a` + 05-03 handoff `0e85290`) |
| 05-V8 | BENCH-03 | V5 | slice peak RSS measured counting AND write phases (cgroup sampler); end-to-end ≤ today 84.9 GiB | measurement | `python3 scripts/bench/measure_rss.py --micro-slice / --slice-4m` | ✅ scripts/bench/measure_rss.py + target/benchmarks reports | ✅ green — micro sha 9c3c20a6 byte-identical 340062/24102; 4M counting 9.309 GiB (≥8); bucketed procRSS 9.082 GiB, wall 79.28s, spill 2.927 GiB (05-03 T2 `74ed58f` + 05-04 T2 `797dcac`) |
| 05-V9 | BENCH-02 | V5 | CRR median-of-3 cold-cache verdict; count_validation agrees; structural verdict guard | measurement | `compare_jellyfish.py` (USER-SCHEDULED, D-04 — not auto-launched) | ✅ harness + scripts/bench/CRR_VERDICT.md (226 lines) | 📋 manual-only (D-04) — runbook + `verdict_status` guard delivered/verified; BENCH-02 NOT claimed (05-03 T3 `8cfee75`) |
| 05-V10 | FOUND-01 | V13 | zero new deps / no C-C++ FFI / no new unsafe; wheel builds | review+build | `cargo tree -e normal` (no new -sys/bindgen) + wheel build | ✅ Cargo.toml + Cargo.lock byte-unchanged | ✅ green — deps 0 / FFI 0 / unsafe 0; wheel pyrustkmer-0.5.0-cp311; full suite 639/0/3; clippy 0; fmt clean (05-03 T3 `02c374d` + 05-04) |

*Status: ⬜ pending · ✅ green · ❌ red · ⚠️ flaky · 📋 manual-only (user-scheduled)*

**Coverage by requirement:** DENSE-01 ✅ (V2/V3/V7), DENSE-02 ✅ (V2 byte-identity), DENSE-03 ✅ (V1/V3/V4/V5 + bucketed byte-identity), FOUND-03 ✅ (V6 concurrency + API/pytest 125/63/0 + golden), FOUND-01 ✅ (V10 deps/FFI/wheel), BENCH-03 ✅ (V8 both-phase peak RSS), BENCH-01/04 ✅ (05-03 `run_bench.py --synthetic` OK 280000/140000), **BENCH-02 methodology ✅ with milestone verdict manual-only/user-scheduled (V9, D-04) — NOT claimed**. No MISSING gaps requiring new tests; the one manual item is a locked user decision, honestly deferred, not a fabricated green.

---

## Wave 0 Requirements

All Wave-0 artifacts were created during execution and verified present (read-only grep/ls at HEAD `23375e1`):

- [x] `src/hash/compact.rs` + unit tests — GF(2) reconstruction (05-V3), overflow semantics (05-V4), empty-marker/all-A collision (05-V5), CAS same-slot retry vs probe advance — **8 unit gates present (reconstruct/overflow/empty_marker/aliasing_same_raw/capacity_floor_and_clamp/hot_key_contention/sidecar_publication/env_seed_override), 8/0** (05-01 `8ff3d22`/`b5d9319`)
- [x] Extend `tests/dense_differential_tests.rs` — compact-vs-DashMap oracle on synthetic + micro-slice + forced overflow + small capacity + Wide k=64 alignment (05-V1) — **18 tests, 18/0** (05-02 `755aba2` + 05-04 `b46f5df` +3 bucketed)
- [x] Extend `tests/parallel_count_tests.rs` — concurrency stress + insert-race unique-count invariant (05-V6) — **10 passed + 1 ignored** (05-03 `3b406c1`)
- [x] Update `tests/dense_memory_tests.rs` ratio constants + `memory_usage` model for the new layout, documented (05-V7, pitfall 15) — **4 tests, deliberate capacity*9 update** (05-02 `ef36a7a` + 05-03 `0e85290`)
- [x] Slice peak-RSS sampler script (cgroup v2 `memory.peak`/`memory.current` ~100ms under `systemd-run --user --scope -p MemoryMax=16G`); cold-cache evict before each repeat (05-V8) — **scripts/bench/measure_rss.py + make_crr_slice.py present; reports under target/benchmarks/** (05-03 `74ed58f` + 05-04 `797dcac`)
- [x] Keep DashMap path as test-only cfg/oracle until verdict lands (do not delete) — **`new_dashmap_oracle()` + `compact_capacity()` + below-floor fallback retained in src/hash/table.rs:263/291** (05-02 `10d5f76`)

---

## Manual-Only Verifications

| Behavior | Requirement | Why Manual | Test Instructions |
|----------|-------------|------------|-------------------|
| CRR median-of-3 cold-cache wall/RSS verdict | BENCH-02 | ~3h run, USER-scheduled (D-04); user stopped prior jellyfish leg. jellyfish 2.3.1 IS present (`/home/forrest/.local/bin/jellyfish`); deferred by user timing, NOT absence. | **Runbook delivered: `scripts/bench/CRR_VERDICT.md` (226 lines).** User schedules; run `compare_jellyfish.py` N=3 cold-cache (read-1 part_001..006, k=31 `-C` both tools, `--threads 8`, jellyfish `-s 8589934592` via `--mem 80G` no-spill, decompression timed). `count_validation` totals 24,827,078,404 / 2,268,474,698 must pass before match/beat; `verdict_status` structural guard (compare_jellyfish.py:120-129) is the only verdict producer. yeast/4M stay methodology_validation. |
| Wall-clock parity (ratio < 3.04, stretch ≤ 1.0) | BENCH-02 | unmeasured; serial gzip + sorted-write costs remain (MEDIUM/LOW confidence) | Verdict run; optional --no-sort variant reported SEPARATELY to isolate counting. Bucketed write already cut 4M wall 122.24→79.28s, but CRR-scale wall parity awaits the fair run. |

---

## Validation Sign-Off

- [x] All tasks have `<automated>` verify or Wave 0 dependencies (every 05-01…05-04 task has ≥1 executed verify)
- [x] Sampling continuity: no 3 consecutive tasks without automated verify
- [x] Wave 0 covers all MISSING references (6/6 Wave-0 artifacts created during execution, verified present)
- [x] No watch-mode flags
- [x] Feedback latency < 60s (quick checks; compact lib < 30s)
- [x] `nyquist_compliant: true` set in frontmatter (post-execution Nyquist audit 2026-12-22; 9 automated gates green, V9 honestly manual-only per D-04)

**Approval:** validated 2026-12-22 (gsd-nyquist-auditor post-execution coverage audit; orchestrator-verified executed evidence; full suite 639/0/3, golden 5/5 release+dev, clippy 0, fmt clean, wheel built). BENCH-02 milestone verdict remains user-scheduled (D-04), NOT claimed.

---

## Post-Execution Coverage Audit (2026-12-22, gsd-nyquist-auditor)

**Scope:** audit POST-EXECUTION Nyquist coverage — every validation item V1..V10 must map to a
real executed test/gate with evidence in the SUMMARYs. Read-only + audit-write only; no source
edits, no commits, no full parallel cargo rebuilds (target lock shared). Evidence cross-checked
against the orchestrator-verified results and lightweight read-only greps/ls at HEAD `23375e1`
(branch `dev`, commits `8ff3d22..23375e1`, 17 commits / 4 waves).

**Adversarial stance applied:** each item treated as uncovered until a real executed gate proves
it. Non-vacuity confirmed where it matters (differential/stress tests assert
`compact_capacity().is_some()`; independent BTreeMap/DashMap/u128 oracles, never compact-vs-itself;
4M counting peak ≥8 GiB engagement floor; bucketed temp-spill >0 proves the bucketed path ran).

### Per-item coverage

| Item | Req | Coverage | Executed evidence (plan / commit) | Real result |
|------|-----|----------|-----------------------------------|-------------|
| V1 | DENSE-03 | **COVERED** | 05-02 T2 `755aba2` + 05-04 T1 `b46f5df`; `tests/dense_differential_tests.rs` (18 `#[test]` confirmed) | 18/0; compact==DashMap oracle==u128==golden bytes; k×canonical×{overflow,small-cap,fallback,Wide,sorted-sha,bucketed} |
| V2 | DENSE-01/02 | **COVERED** | 05-03 T1 + 05-04 T1; `tests/golden_sha256_tests.rs` (5 `#[test]` confirmed) | 5/5 release + 5/5 dev UNCHANGED; goldens not regenerated (D-10) |
| V3 | DENSE-03 | **COVERED** | 05-01 T2 `b5d9319`; `src/hash/compact.rs:1337 reconstruct` | compact lib 8/0; recon_bad=0 across 7 configs incl j>0; gate fails vs A1 vacuous j-search |
| V4 | DENSE-03 | **COVERED** | 05-01 T2 `b5d9319` + 05-02 T1 `10d5f76`; `compact.rs:1434 overflow` | max_count=3 → 4th Err, count stays 3; u32::MAX saturates no wrap; verbatim msg; builder max_count honored |
| V5 | DENSE-03 | **COVERED** | 05-01 T2 `b5d9319`; `compact.rs:1500 empty_marker` | key 0 occupies non-zero word (count≥1); word==0 absent; tracer all-A byte-identical |
| V6 | FOUND-03 | **COVERED** | 05-03 T1 `3b406c1`; `tests/parallel_count_tests.rs` (11 `#[test]`, 1 `#[ignore]` confirmed) | 10/0 +1 ignored; conservation/hot-key/insert-race/sidecar-publication/1-vs-N/sorted-determinism, exact vs oracle |
| V7 | DENSE-01 | **COVERED** | 05-02 T3 `ef36a7a` + 05-03 handoff `0e85290`; `tests/dense_memory_tests.rs` (4 `#[test]` confirmed) | 4/0; k21/k64 RSS ratio 0.2727/0.3562; capacity*9 model deliberate+documented (pitfall 15), 3 pre-existing retained |
| V8 | BENCH-03 | **COVERED** | 05-03 T2 `74ed58f` + 05-04 T2 `797dcac`; `scripts/bench/measure_rss.py` + reports | micro sha 9c3c20a6 byte-identical 340062/24102 (5/5 checks); 4M counting 9.309 GiB ≥8; bucketed procRSS 9.082 GiB (<10.955 keys-only), wall 79.28s, temp-spill 2.927 GiB; e2e ≪ 84.9 GiB |
| V9 | BENCH-02 | **COVERED-AS-DESIGNED (manual-only, justified D-04)** | 05-03 T3 `8cfee75`; `scripts/bench/CRR_VERDICT.md` (226 lines confirmed) + `compare_jellyfish.py:120-129 verdict_status` guard | Runbook + structural guard delivered/verified; verdict run USER-scheduled, NOT auto-launched; **BENCH-02 NOT claimed**; yeast/4M methodology_validation |
| V10 | FOUND-01 | **COVERED** | 05-03 T3 `02c374d` + 05-04; Cargo.toml/lock + wheel | deps 0 / FFI 0 / new unsafe 0; Cargo.toml+lock byte-unchanged; wheel pyrustkmer-0.5.0-cp311; full suite 639/0/3; clippy -D warnings 0; fmt clean |

**Tally:** 10 items audited · **9 automated-green (V1–V8, V10)** · **1 manual-only justified (V9)** ·
**0 uncovered gaps requiring new tests · 0 escalations.**

### Findings / caveats (WARNING-level, non-blocking, documented)

1. **V8 metric caveat (honest reporting):** cgroup `memory.peak`/`memory.current` are a SUPERSET of
   process RSS (page cache + gunzip children), plateauing at the MemoryMax=16G cap — the write/e2e
   cgroup peaks (16.0 GiB) are page-cache-inclusive UPPER BOUNDS, not clean process RSS. GNU-time
   process maxrss (9.082 GiB bucketed) is the fair-comparison metric (matches jellyfish 45.19 GiB
   measurement). Both disclosed in `target/benchmarks/report-rss-compact.md`.
2. **V8 micro-slice engagement gate relocated (documented deviation):** the plan's "≥8 GiB counting
   peak" micro-slice floor is unsatisfiable (compact zeroed Vecs are lazy mmap zero pages; 24102
   distinct touch ~0.2 GiB). Proven via a probe crate; the ≥8 GiB anti-vacuity floor was relocated to
   the 4M slice (9.309 GiB, load ~0.244 touches essentially all word pages). Micro proof = sha256
   byte-identity + totals + wall. Production code untouched.
3. **V8 micro temp-spill sampled 0 B:** the 289 KB micro spill is created+deleted between 0.25 s
   samples (sampling artifact, NOT a keys-only fallback); the sha is the real micro proof, and the 4M
   temp-spill 2.927 GiB confirms bucketed engagement at scale.
4. **V9 / BENCH-02 NOT claimed:** the bucketed CRR end-to-end projection (~36.116 GiB model =
   0.7992× jellyfish 45.19) is a **projection from the 4M methodology_validation slice, NOT a measured
   CRR result**. Wall parity remains MEDIUM/LOW confidence until the user-scheduled fair verdict run.
   No fabricated baseline; keys-only projections (52.901/50.26 GiB) correctly sourced from the recorded
   05-03 baseline and fired the Plan-04 bucketed-write gate.
5. **Full-suite baseline drift (honest):** realized 639 vs pre-phase 601 includes the parallel
   genome-profiling/smudgeplot session's in-progress tests compiled by `--workspace` (NOT authored by
   this phase). Plan-scoped addition is +6 stress (05-03) +3 bucketed (05-04). 0 failures.

### Verdict status

- **Phase 5 is Nyquist-compliant for all automatable gates** (V1–V8, V10 executed green with real
  evidence). The sole manual item (V9 / BENCH-02 milestone verdict) is a locked user decision (D-04),
  honestly deferred with a delivered runbook + structural guard — consistent with the Phase-4 precedent.
- **BENCH-02 remains OPEN / NOT claimed** pending the user-scheduled fair CRR1936095 median-of-3
  cold-cache verdict run. No source was modified and no commit was made by this audit.

## Validation Audit 2026-12-22

| Metric | Count |
|---|---|
| Items audited | 10 |
| Automated gates green | 9 |
| Gaps found | 0 |
| Resolved | 0 |
| Escalated | 0 |
| Manual-only (justified, D-04) | 1 |
