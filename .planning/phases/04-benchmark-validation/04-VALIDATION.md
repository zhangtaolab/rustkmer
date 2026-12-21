---
phase: "4"
slug: "benchmark-validation"
# status lifecycle: draft (seeded by plan-phase) → validated (set by validate-phase §6)
status: draft
nyquist_compliant: false
wave_0_complete: false
created: "2026-12-21"
---

# Phase 4 — Validation Strategy

> Per-phase validation contract for feedback sampling during execution.
> Sourced from `04-RESEARCH.md` §"Validation Architecture" (line 662).
>
> **Status note (2026-12-21):** seeded by plan-phase step 5.5 across the 5-plan tracer-first
> set (04-01…04-05, 2 tasks each). `status: draft`, `nyquist_compliant: false` until
> `/gsd-validate-phase 4` audits the executed evidence. All harness scripts are Wave-0
> (created by the plans); the Rust correctness suite (`cargo test`, 598 passed) is unchanged.
> **BENCH-02 milestone verdict is structurally deferred** (D-01): no CRR1936095 / Jellyfish2
> on this host — the full match/beat comparison is a manual data-equipped-machine step.

---

## Test Infrastructure

| Property | Value |
|----------|-------|
| **Framework** | Rust `cargo test` (in-tree, 38 targets / 598 passed) + Python 3 stdlib harness self-checks (`scripts/bench/`) |
| **Config file** | none for harness (stdlib only); existing `tests/` for Rust; PyYAML 6.0.4 available for the 04-05 YAML gate |
| **Quick run command** | `cargo test --lib` + `python3 scripts/bench/run_bench.py --synthetic --repeats 3 --threads 2` |
| **Full suite command** | `cargo test` + `python3 scripts/bench/run_bench.py --synthetic --repeats 5 --threads 2` + `python3 scripts/check_performance_regression.py --threshold 0.10 --baseline scripts/bench/baselines/ci-synthetic.json --current target/benchmarks/report.json` |
| **Estimated runtime** | ~10–60 s Rust; synthetic harness ~5–30 s; real-data SRR3265401 count+merge ~minutes (8 threads, ~3 GB decompressed) |

**Measurement contract (D-02/D-07):** always `cargo build --release` before measuring; record git SHA + rustc + build profile; GNU `/usr/bin/time -f 'elapsed_s=%e maxrss_kb=%M exit=%x'` (measurement-equivalent to `-v`, RESEARCH-verified) for end-to-end wall-clock + peak RSS; `/proc/self/status` VmRSS pattern for in-process. Reports under `target/benchmarks/` (gitignored); committed baseline at `scripts/bench/baselines/ci-synthetic.json`.

---

## Sampling Rate

- **After every task commit:** `cargo test --lib` (fast) + harness synthetic quick run (`run_bench.py --synthetic --repeats 3`).
- **After every plan wave:** `cargo test` + full harness synthetic run + `check_performance_regression.py` regression check.
- **Before `/gsd-verify-work`:** full suite green + CI perf gate functional (no all-skip guards, D-08).
- **Max feedback latency:** ~60 seconds (quick path).

---

## Per-Task Verification Map

| Task ID | Plan | Wave | Requirement | Threat Ref | Secure Behavior | Test Type | Automated Command | File Exists | Status |
|---------|------|------|-------------|------------|-----------------|-----------|-------------------|-------------|--------|
| 04-01-01 | 01 | 1 | BENCH-01/03/04 | T-04-03/04/09 | clean synthetic input; valid metrics (exit 0 before trusting) | integration | `python3 scripts/bench/run_bench.py --synthetic --repeats 3 --threads 2` → `target/benchmarks/report.json`+`.md` contain `peak_rss_kb`/`Peak RSS`; `cold_cache.py --self-test` | ❌ W0 | ⬜ pending |
| 04-01-02 | 01 | 1 | BENCH-01/04 | T-04-09 | gate PASSES on baseline AND FAILS on injected regression | integration | `python3 scripts/check_performance_regression.py --threshold 0.10 --baseline scripts/bench/baselines/ci-synthetic.json --current target/benchmarks/report.json` + `--self-test` | ❌ W0 | ⬜ pending |
| 04-02-01 | 02 | 2 | BENCH-01/03 | T-04-03/04 | merge end-to-end peak captured (Phase 3 deferred ~2× materialization) | integration | `run_bench.py --synthetic` → report contains `merge.synthetic.k31` + `peak_rss_kb` | ❌ W0 | ⬜ pending |
| 04-02-02 | 02 | 2 | BENCH-01/03 | T-04-09 | two-workload baseline; regression gate + self-test | integration | `check_performance_regression.py --threshold 0.10 …` + `--self-test` | ❌ W0 | ⬜ pending |
| 04-03-01 | 03 | 3 | BENCH-01/03 | T-04-05/08 | real-data MD5 integrity + conservation (clean files only) | integration | `run_bench.py --real --repeats 1` → `report-real.json` contains `885923194`/`36843075`/`merge.real.SRR3265401` | ❌ W0 | ⬜ pending |
| 04-03-02 | 03 | 3 | BENCH-04 | T-04-08 | absent data → NOTICE + synthetic gate still runs; slice fallback | integration | `run_bench.py --real --data-root target/benchmarks/no-such-data` → `NOTICE` + `count.synthetic.k31.canonical`; `run_bench.py --slice 5000` → `count.slice` | ❌ W0 | ⬜ pending |
| 04-04-01 | 04 | 2 | BENCH-02/03 | T-04-05/10 | fair protocol documented (matched k/canonical/threads, cold cache, decompression) | integration | `test -f scripts/bench/PROTOCOL.md` + grep `jellyfish count -m 31`/`v2.3.1`/`GSA-human`/`unique_kmers`/`posix_fadvise` ≥1 each | ❌ W0 | ⬜ pending |
| 04-04-02 | 04 | 2 | BENCH-02 | T-04-10 | availability-detecting skip-with-notice; verdict structurally guarded | integration | `compare_jellyfish.py --yeast` → `NOTICE`+`jellyfish`; `--yeast --dry-run` → matched `jellyfish count -m 31 -C -t 8` + `rustkmer count --threads 8` | ❌ W0 | ⬜ pending |
| 04-05-01 | 05 | 4 | BENCH-01/04 | T-04-06/07 | CI gate REAL: all-skip guards removed, least privilege, correct triggers | integration | grep `not found, skipping`=0 / `run_bench.py`≥1 / `012-python-bindings-complete`=0 / `branches: [dev, main]`≥1; `python3 -c "import yaml; yaml.safe_load(...)"`; `cargo build --release` + local gate rehearsal | ❌ W0 | ⬜ pending |
| 04-05-02 | 05 | 4 | BENCH-01 | T-04-09 | README documents harness + baseline usage | integration | `test -f scripts/bench/README.md` + grep `run_bench.py`/`ci-synthetic.json` ≥1 | ❌ W0 | ⬜ pending |

*Status: ⬜ pending · ✅ green · ❌ red · ⚠️ flaky*

---

## Wave 0 Requirements

All harness artifacts are created by the plans (none exist pre-phase):

- [ ] `scripts/bench/gen_synthetic.py` — deterministic fixed-seed fixtures (BENCH-04)
- [ ] `scripts/bench/cold_cache.py` — `posix_fadvise(DONTNEED)` helper + self-test (D-03 cold cache)
- [ ] `scripts/bench/measure.py` — GNU time wrapper, stable measurement core (D-02/D-07)
- [ ] `scripts/bench/report.py` — JSON schema + Markdown, peak RSS beside wall-clock (BENCH-03)
- [ ] `scripts/bench/run_bench.py` — end-to-end harness, count+merge workloads (BENCH-01/03)
- [ ] `scripts/check_performance_regression.py` — relative ~10% median-of-N gate + self-test (BENCH-01/04, D-08; at scripts/ root, the exact scaffold path)
- [ ] `scripts/bench/baselines/ci-synthetic.json` — committed deterministic baseline
- [ ] `scripts/bench/compare_jellyfish.py` — fair protocol + availability detection (BENCH-02)
- [ ] `scripts/bench/PROTOCOL.md` — fair-methodology + acquisition runbook (BENCH-02, D-05/D-06)
- [ ] `scripts/bench/README.md` — harness usage (BENCH-01)
- [ ] Repair `.github/workflows/performance-regression.yml` — remove all-skip guards, wire real scripts (D-08)

---

## Manual-Only Verifications

| Behavior | Requirement | Why Manual | Test Instructions |
|----------|-------------|------------|-------------------|
| Full CRR1936095 + Jellyfish2 match/beat counting-speed verdict | BENCH-02 (milestone SC) | CRR1936095 (GSA-human, on user's Mac per D-06/PROJECT.md:58) and Jellyfish2 are ABSENT on this Linux host; D-01 defers execution to a data-equipped machine. Cannot be automated here without fabricating a result. | On a data-equipped machine: build Jellyfish v2.3.1 from release tarball (record `jellyfish --version`); acquire/verify CRR1936095 (record which parts present + checksums + decompressed size + input_scope); run `compare_jellyfish.py` with matched k=31/canonical/threads=8, cold cache, decompression counted; record verdict only when input_scope==CRR1936095 AND actually measured. |
| Observe a real GitHub PR performance-gate run | BENCH-01/04 (D-08) | A live PR run is a post-commit/push step (orchestrator commits; not pushed in this session). 04-05 rehearses the exact CI command sequence locally + validates YAML/wiring statically. | After commit/push, open a PR against dev/main; confirm the performance-regression job runs the real harness + gate (no all-skip guards) and posts a summary; verify a forced regression fails the gate. |

---

## Validation Sign-Off

- [x] All tasks have `<automated>` verify or Wave 0 dependencies (16/16 commands; failing-direction probe severity none)
- [x] Sampling continuity: no 3 consecutive tasks without automated verify (every task has ≥1)
- [ ] Wave 0 covers all MISSING references (scripts created during execution)
- [x] No watch-mode flags
- [x] Feedback latency < 60 s (quick path)
- [ ] `nyquist_compliant: true` set in frontmatter (set by `/gsd-validate-phase 4` after execution)

**Approval:** pending
