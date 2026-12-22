---
phase: 5
slug: counting-throughput-optimization
status: draft
nyquist_compliant: false
wave_0_complete: false
created: 2026-12-22
---

# Phase 5 — Validation Strategy

> Per-phase validation contract for feedback sampling during execution.
> Source: 05-RESEARCH.md §15 (Validation Architecture) + §12 pitfalls + §16 security.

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

| Gate ID | Req | Threat Ref | Secure Behavior | Test Type | Automated Command | File Exists | Status |
|---------|-----|------------|-----------------|-----------|-------------------|-------------|--------|
| 05-V1 | DENSE-03 | V5 | counts byte-identical to DashMap oracle (total/unique/full sorted multiset/get_count/.rkdb SHA) | differential | `cargo test --test dense_differential_tests` | ✅ existing (extend for compact) | ⬜ pending |
| 05-V2 | DENSE-01/02 | V5 | .rkdb v2 byte-identical sorted; 5 golden vectors unchanged | golden | `cargo test --release --test golden_sha256_tests` | ✅ tests/golden_sha256_tests.rs | ⬜ pending |
| 05-V3 | DENSE-03 | V5 | GF(2) home reconstruction exact incl triangular reprobe backtracking | unit | `cargo test --lib hash::compact::tests::reconstruct` | ❌ W0 | ⬜ pending |
| 05-V4 | DENSE-03 | V7 | overflow saturates u32::MAX AND returns Err (no increment); max_count builder honored | unit | `cargo test --lib hash::compact::tests::overflow` | ❌ W0 | ⬜ pending |
| 05-V5 | DENSE-03 | V5 | empty-marker (word 0) vs all-A k-mer (raw 0, count≥1) no collision; probe-to-empty correct | unit | `cargo test --lib hash::compact::tests::empty_marker` | ❌ W0 | ⬜ pending |
| 05-V6 | FOUND-03 | V5 | concurrent insert+increment+get_count: sum(counts)==total windows, unique==oracle distinct, hot-key exact, one unique increment per insert race | concurrency | `cargo test --test parallel_count_tests` | ✅ existing (extend) | ⬜ pending |
| 05-V7 | DENSE-01 | V5 | memory_usage model + dense_memory_tests ratio constants updated deliberately (not silent deletion) | unit | `cargo test --test dense_memory_tests` | ✅ existing (update constants) | ⬜ pending |
| 05-V8 | BENCH-03 | V5 | slice peak RSS measured counting AND write phases (cgroup sampler); end-to-end ≤ today 84.9 GiB | measurement | scope-escaped `/usr/bin/time` + cgroup `memory.peak` sampler (§15.4) | ❌ W0 (sampler script) | ⬜ pending |
| 05-V9 | BENCH-02 | V5 | CRR median-of-3 cold-cache verdict; count_validation agrees; structural verdict guard | measurement | `compare_jellyfish.py` (USER-SCHEDULED, D-04 — not auto-launched) | ✅ harness | ⬜ pending (user) |
| 05-V10 | FOUND-01 | V13 | zero new deps / no C-C++ FFI / no new unsafe; wheel builds | review+build | `cargo tree -e normal` (no new -sys/bindgen) + wheel build | ✅ Cargo.toml | ⬜ pending |

*Status: ⬜ pending · ✅ green · ❌ red · ⚠️ flaky*

---

## Wave 0 Requirements

- [ ] `src/hash/compact.rs` + unit tests — GF(2) reconstruction (05-V3), overflow semantics (05-V4), empty-marker/all-A collision (05-V5), CAS same-slot retry vs probe advance
- [ ] Extend `tests/dense_differential_tests.rs` — compact-vs-DashMap oracle on synthetic + 5000-read micro-slice + 4M slice + forced overflow + small capacity + Wide k=64 alignment (05-V1)
- [ ] Extend `tests/parallel_count_tests.rs` — concurrency stress + insert-race unique-count invariant (05-V6)
- [ ] Update `tests/dense_memory_tests.rs` ratio constants + `memory_usage` model for the new layout, documented (05-V7, pitfall 15)
- [ ] Slice peak-RSS sampler script (cgroup v2 `memory.peak`/`memory.current` ~100ms under `systemd-run --user --scope -p MemoryMax=16G`); cold-cache evict before each repeat (05-V8)
- [ ] Keep DashMap path as test-only cfg/oracle until verdict lands (do not delete)

---

## Manual-Only Verifications

| Behavior | Requirement | Why Manual | Test Instructions |
|----------|-------------|------------|-------------------|
| CRR median-of-3 cold-cache wall/RSS verdict | BENCH-02 | ~3h run, USER-scheduled (D-04); user stopped prior jellyfish leg | User schedules; run compare_jellyfish.py N=3 cold-cache, count_validation must pass before match/beat; yeast stays methodology_validation |
| Wall-clock parity (ratio < 3.04, stretch ≤ 1.0) | BENCH-02 | unmeasured; serial gzip + sorted-write costs remain (MEDIUM/LOW confidence) | Verdict run; optional --no-sort variant reported SEPARATELY to isolate counting |

---

## Validation Sign-Off

- [ ] All tasks have `<automated>` verify or Wave 0 dependencies
- [ ] Sampling continuity: no 3 consecutive tasks without automated verify
- [ ] Wave 0 covers all MISSING references
- [ ] No watch-mode flags
- [ ] Feedback latency < 60s (quick checks)
- [ ] `nyquist_compliant: true` set in frontmatter (after planner task map + checker pass)

**Approval:** pending planner + plan-checker