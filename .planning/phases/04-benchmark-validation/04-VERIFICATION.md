---
phase: 04-benchmark-validation
verified: 2026-12-21T10:39:49Z
status: human_needed
score: 17/18 must-haves verified
covered_files:
  - .planning/phases/04-benchmark-validation/04-01-PLAN.md
  - .planning/phases/04-benchmark-validation/04-01-SUMMARY.md
  - .planning/phases/04-benchmark-validation/04-02-PLAN.md
  - .planning/phases/04-benchmark-validation/04-02-SUMMARY.md
  - .planning/phases/04-benchmark-validation/04-03-PLAN.md
  - .planning/phases/04-benchmark-validation/04-03-SUMMARY.md
  - .planning/phases/04-benchmark-validation/04-04-PLAN.md
  - .planning/phases/04-benchmark-validation/04-04-SUMMARY.md
  - .planning/phases/04-benchmark-validation/04-05-PLAN.md
  - .planning/phases/04-benchmark-validation/04-05-SUMMARY.md
  - scripts/bench/gen_synthetic.py
  - scripts/bench/cold_cache.py
  - scripts/bench/measure.py
  - scripts/bench/report.py
  - scripts/bench/run_bench.py
  - scripts/bench/compare_jellyfish.py
  - scripts/check_performance_regression.py
  - scripts/bench/PROTOCOL.md
  - scripts/bench/README.md
  - scripts/bench/baselines/ci-synthetic.json
  - .github/workflows/performance-regression.yml
covered_digest: "v4:sha256:536ec8224f53f0d5871b5c87d98cd0c7aef07e1f8b99857dcfede06fc55902bb"
behavior_unverified: 0
---

# Phase 4: Benchmark & Validation Verification Report

**Phase Goal:** Reproducible performance measurement and validation against Jellyfish2 on human-scale data
**Verified:** 2026-12-21T10:39:49Z
**Status:** human_needed
**Mode:** INITIAL (no prior 04-VERIFICATION.md on disk; Convergence Evidence Gate #3304 not applicable)
**Branch / HEAD:** dev @ c988f67c72fc58955e65848ef053017f6d20a994 (matches dispatch)

> **Adversarial stance applied.** SUMMARY claims were NOT trusted. Every must-have was
> re-derived goal-backward from the ROADMAP success criteria + PLAN `must_haves`, then
> checked against disk, git history, and the verifier's OWN re-runs (build, full test
> suite, harness self-tests, a real-data re-run, and 26 independent adversarial probes
> written by the verifier). One probe initially "failed" because the verifier inflated
> the wrong side of the gate (baseline↑ makes current look faster → correctly no
> regression); after correcting the probe direction, all 26 pass. The gate genuinely
> discriminates.

## Goal Achievement

### Observable Truths

Roadmap SCs are the contract (T1–T4); plan-level behavioral truths that add detail
beyond the SCs are T5–T18 (deduplicated against the SCs per Step 2c).

| # | Truth | Status | Evidence (command → real output) |
|---|-------|--------|----------------------------------|
| 1 | **SC1** — Reproducible harness measures count + merge wall-clock AND peak memory, runnable in CI as a regression gate | ✓ VERIFIED | `run_bench.py --synthetic --repeats 3 --threads 2` → rc 0, `SYNTHETIC BENCH OK`; count wall median 0.04s / peak 16956KB, merge wall 0.04s / peak 38088KB, both workloads carry `wall_clock_s`+`peak_rss_kb`. CI gate step unguarded (workflow:127-133); live gate rc 0. |
| 2 | **SC2 (MILESTONE)** — rustkmer matches/beats Jellyfish2 on CRR1936095 human-scale data under fair methodology | ? UNCERTAIN (deferred — manual-only, D-01) | NOT measurable on this host: `command -v jellyfish` → rc 1 (absent); `find data -iname '*CRR*'` → empty (CRR1936095 lives on the user's Mac, PROJECT.md:58). `compare_jellyfish.py` default → `verdict_status=deferred input_scope=CRR1936095`, rc 0, NO fabricated verdict. ROADMAP:142 + 04-CONTEXT D-01/D-06/D-09 explicitly defer the verdict to a data-equipped machine. Methodology deliverables (T14–T16) ARE verified. See Human Verification #1. |
| 3 | **SC3** — Peak memory visible alongside wall-clock in reports (memory wins visible + validated) | ✓ VERIFIED | `report.md:13` and `report-real.md:13` table header: `Wall-clock median (s) … Peak RSS (KB) median … Peak RSS (KB) max` in the SAME row. Real run: count peak 3960264KB, merge peak 6482608KB beside wall 79.1s / 8.76s. Peak from GNU time `%M` (kernel ru_maxrss), end-to-end. |
| 4 | **SC4** — Graceful degradation to slice/synthetic when full data absent; CI runs without full 5.2GB | ✓ VERIFIED | `run_bench.py --real --data-root …no-such-data` → `NOTICE: SRR3265401 absent — falling back to synthetic (BENCH-04)` + `SYNTHETIC BENCH OK`, rc 0. `--slice 5000` → `SLICE BENCH OK … 340062/24102`, rc 0. CI workflow is synthetic-only (no CRR/Jellyfish/yeast needed). |
| 5 | Gate DISCRIMINATES — exit 0 on baseline, exit 1 with named REGRESSION on >10% injected, per workload + coverage | ✓ VERIFIED | `check_performance_regression.py --self-test` → rc 0 (`GATE SELF-TEST OK`: PASS normal, FAIL count×1.5, FAIL merge×1.5, FAIL coverage). Verifier's EXTERNAL injection probes (scratch copies, committed baseline untouched): count×1.5→rc 1 named, merge×1.5→rc 1 named, missing-workload→rc 1 coverage, inflated-baseline→rc 0 (correct direction), missing-current→rc 2 fail-closed. |
| 6 | Cold cache without root — page residency evicted to 0 | ✓ VERIFIED | `cold_cache.py --self-test` → rc 0, `mincore residency: warm=1024/1024 → after posix_fadvise(DONTNEED)=0/1024`, `COLD-CACHE OK`. |
| 7 | Fixture byte-deterministic (seed 42, mtime=0); 280000 observations / 140000 distinct | ✓ VERIFIED | `gen_synthetic.py --self-check` → rc 0, `2000 reads × 70 windows × 2 mates = 280000; 140000 distinct canonical (all counts == 2)`, `FIXTURE OK`. |
| 8 | Release rebuild before measurement; provenance (git SHA/rustc/profile/host); peak from time %M not stats memory_peak_bytes; non-release binary refused | ✓ VERIFIED | measure.py:35 `_check_release_binary` resolves symlinks; verifier probes: `target/debug/rustkmer`, `/bin/true`, `rustkmer-stale` → ValueError; `target/release/rustkmer` accepted. Baseline provenance git_sha=f4c588d… present. report.md:24 peak from `%M`. |
| 9 | CLI end-to-end merge peak captured (closes Phase 3 deferred BENCH-03); merge conservation exact, max_count 2 | ✓ VERIFIED | Synthetic merge peak 38088KB > count 16956KB; conservation 280000/140000, max_count=2. report.md:28-30 documents merge.rs materialization (:165/:177/:242/:396) vs bounded core (:455). Real merge peak 6482608KB (12.45× largest input — observation, not gate). |
| 10 | Two-workload MEASURED baseline; gate self-test iterates both | ✓ VERIFIED | `baselines/ci-synthetic.json` (108 lines) workloads = {count.synthetic.k31.canonical, merge.synthetic.k31}; samples n≥3 each; provenance git_sha/rustc/host present (measured, not hand-written). Self-test FAIL cases name BOTH workloads. |
| 11 | Real SRR3265401 count+merge, MD5-verified clean inputs, EXACT conservation 885923194/36843075, real-scale merge peak | ✓ VERIFIED | Verifier re-run `run_bench.py --real --repeats 1` → rc 0: `integrity gate OK (size + whole-file MD5; 35 bad fragments rejected)`; count wall 79.1s / peak 3960264KB / total 885923194 / unique 36843075; merge wall 8.76s / peak 6482608KB / same conservation. Matches orchestrator (78.93s/3960620KB) within run variance. |
| 12 | Absent→NOTICE+synthetic exit 0; corrupt/MD5-mismatch→HARD error; slice self-consistent; synthetic gate independent of real data | ✓ VERIFIED | `--integrity-self-test` → rc 0, 6 cases (A absent→fallback, B fragments rejected, C corrupt→hard, D MD5-mismatch→hard, E size-mismatch→hard, F incomplete-pair→hard), `INTEGRITY SELF-TEST OK`. Degradation + slice rc 0 (T4). |
| 13 | Yeast labeled methodology_validation NOT CRR milestone; clean-file allowlist (never fragments); data dir never committed | ✓ VERIFIED | Real run banner: `methodology-validation, NOT the BENCH-02 CRR1936095 milestone`. compare_jellyfish.py:80 YEAST_CLEAN_FILES exact-name allowlist; `_reject_fragments`. `git log --all -- data/` → empty; `git check-ignore data/SRR3265401/input/…` → .gitignore:237; `git status --porcelain data/` → empty. |
| 14 | Fair protocol documented with exact matched command lines (k=31, -C both, threads 8, sized hash no-spill, decompression counted both, cold cache, median N) | ✓ VERIFIED | PROTOCOL.md §1 fair-settings table (k31/-C/threads8/u32/decompression/cold-cache/median N/decoded-set-not-bytes); §3 hash-size fairness; §4 terminology (unique==Distinct NOT Unique); §5 sort-order disclosure. `--yeast --dry-run` → rc 0 prints `jellyfish count -m 31 -s 1G -t 8 -C` ↔ rustkmer matched argv + cold-cache evict + validation mapping. |
| 15 | Compare skips-with-notice exit 0 when tool/data absent; NO fabricated verdict; verdict_status structurally guarded | ✓ VERIFIED | `--yeast` → rc 0 `verdict_status=deferred input_scope=SRR3265401`; default → rc 0 `deferred input_scope=CRR1936095`. `--guard-self-test` → rc 0 (24 cases). Verifier probes: yeast+measured+medians→methodology_validation (NOT beat); CRR+unmeasured→deferred; CRR+measured+both medians→beat/match/slower reachable ONLY there; `_assert_verdict_guard` raises on forged beat for yeast/unmeasured; `resolve_inputs` yeast file→scope=other (not CRR). |
| 16 | Pinned acquisition protocol (Jellyfish v2.3.1 / commit 005774a / 1151250-byte tarball; GSA-human Mac path); never executed on this host | ✓ VERIFIED | PROTOCOL.md §6a:225 `tag v2.3.1, commit 005774a, asset jellyfish-2.3.1.tar.gz = 1151250 bytes`; §6b GSA-human controlled access. compare_jellyfish.py:95 MAC_CRR_PATH=/Users/forrest/Data/data/illumina/CRR1936095_r1.fq.gz.split/. No jellyfish built (rc 1), no CRR data present. |
| 17 | Workflow GENUINELY gates — no skip guards, dev/main triggers, pull_request NOT _target, least privilege, no continue-on-error/||true; ci.yml unchanged | ✓ VERIFIED | grep: `not found, skipping`=0, `pull_request_target`=0, `continue-on-error`=0, `|| true`=0, `develop`=0; `branches: [dev, main]`=2, `contents: read`=3, `run_bench.py`=2. Gate step (workflow:127-133) plain `run:` no `if:`; `if:` only on upload-artifact(always)/PR-comment(same-repo)/notify(failure). permissions contents:read + pull-requests:write(comment only). ci.yml last touched in Phase 1 (e392ed6/b7a4672), unchanged here. |
| 18 | Exact CI sequence rehearsed locally; gate script at scaffold path; baseline committed | ✓ VERIFIED | Local rehearsal: build rc 0 → synthetic rc 0 → live gate rc 0 (`OK: no wall-clock regression > 10%`, count +0.0%, merge +0.0%, PEAK RSS reported). Gate at scripts/check_performance_regression.py (scaffold path). Baseline tracked in git (11/11 artifacts tracked, worktree clean). |

**Score:** 17/18 truths verified (0 present-behavior-unverified). The single non-verified
truth (T2 / SC2 milestone) is **? UNCERTAIN — deferred/manual-only (D-01)**, NOT ✗ FAILED:
its deferral is an explicit, documented part of the phase contract (ROADMAP:142,
04-CONTEXT D-01/D-06/D-09), and the harness structurally prevents a fabricated milestone
verdict. It routes to Human Verification #1.

### Required Artifacts

All 11 Wave-0 artifacts exist, are substantive (no stubs/placeholders), are tracked in
git at HEAD, and the worktree is clean for them (`git status --porcelain scripts/ …` = 0).

| Artifact | Expected | Status | Details |
|----------|----------|--------|---------|
| `scripts/bench/gen_synthetic.py` | Deterministic synthetic fixture generator | ✓ EXISTS + SUBSTANTIVE + WIRED | 223 lines; seed 42, mtime=0; `--self-check` rc 0 (280000/140000). |
| `scripts/bench/cold_cache.py` | Rootless cold-cache eviction | ✓ EXISTS + SUBSTANTIVE + WIRED | 130 lines; posix_fadvise(DONTNEED)+mincore; `--self-test` rc 0 (1024→0). |
| `scripts/bench/measure.py` | Stable timed-measurement core | ✓ EXISTS + SUBSTANTIVE + WIRED | 142 lines; release guard, GNU time `-f`, median-of-N, fail-fast; only commit d7a204e touches it. |
| `scripts/bench/report.py` | JSON+Markdown report emitter | ✓ EXISTS + SUBSTANTIVE + WIRED | 90 lines; peak RSS beside wall; only d7a204e. |
| `scripts/bench/run_bench.py` | Harness orchestrator (synthetic/real/slice/degrade/integrity) | ✓ EXISTS + SUBSTANTIVE + WIRED | 1100 lines; all modes re-run rc 0; conservation asserted before emit. |
| `scripts/bench/compare_jellyfish.py` | Availability-detecting fair comparison + verdict guard | ✓ EXISTS + SUBSTANTIVE + WIRED | 790 lines; verdict_status sole producer; 24-case guard; WR-01/03 fixed (13ef79b). |
| `scripts/check_performance_regression.py` | CI regression gate | ✓ EXISTS + SUBSTANTIVE + WIRED | 253 lines; median-relative gate, coverage FAIL, summary JSON; self-test + external probes discriminate. |
| `scripts/bench/PROTOCOL.md` | Fair-comparison + acquisition protocol | ✓ EXISTS + SUBSTANTIVE | 325 lines; §1 fair table, §6a pin v2.3.1/005774a/1151250, §6b GSA-human, §7 verdict template. |
| `scripts/bench/README.md` | Harness + baseline usage/policy | ✓ EXISTS + SUBSTANTIVE | 277 lines; baseline measured-only, never auto-updated on PR. |
| `scripts/bench/baselines/ci-synthetic.json` | Committed MEASURED CI baseline | ✓ EXISTS + SUBSTANTIVE | 108 lines; 2 workloads, samples n≥3, provenance git_sha=f4c588d. |
| `.github/workflows/performance-regression.yml` | Real CI performance gate | ✓ EXISTS + SUBSTANTIVE + WIRED | 231 lines; unguarded gate step, dev/main+schedule, least privilege, PR-comment contract. |

**Artifacts:** 11/11 verified.

### Key Link Verification (Level 4 data-flow trace)

| From | To | Via | Status | Details |
|------|----|----|--------|---------|
| run_bench.py | report.json / report.md | report.py emit (wall+peak per workload) | ✓ WIRED | Re-run produced both files with `wall_clock_s`+`peak_rss_kb`; conservation asserted first. |
| report.json | check_performance_regression.py | `--current target/benchmarks/report.json` | ✓ WIRED | Live gate read the fresh report; median-of-samples comparison; rc 0. |
| gate | regression_summary.json | `--summary-out` {summary, regressions[], peak_rss[]} | ✓ WIRED | Summary written; workflow PR-comment reads exactly this path (core.setFailed if absent). |
| workflow gate step | job pass/fail | plain `run:` (no if/continue-on-error/||true) | ✓ WIRED | Non-zero gate exit fails the job; external injection → rc 1 confirmed. |
| compare_jellyfish.py | verdict_status | sole producer; actually_measured=True ONLY post-validation (line 583) | ✓ WIRED | run_repeated fail-fast + stats checks + decoded-set equality precede the True call; `_assert_verdict_guard` at emit. |
| measure.py | release binary | `_check_release_binary(argv[0])` before timing | ✓ WIRED | Debug/arbitrary binaries refused (ValueError probes). |
| real inputs | run_bench --real | clean-file allowlist + size + whole-file MD5 | ✓ WIRED | Integrity gate OK, 35 fragments rejected; corrupt→hard error (self-test C/D/E/F). |

**Wiring:** 7/7 connections verified.

## Requirements Coverage

| Requirement | Status | Blocking Issue |
|-------------|--------|----------------|
| BENCH-01: reproducible harness count+merge wall+peak, CI regression gate | ✓ SATISFIED | - (T1/T5/T8/T9/T10/T17/T18) |
| BENCH-02: match/beat Jellyfish2 on CRR1936095 under fair methodology | ? NEEDS HUMAN | Milestone verdict deferred/manual-only (D-01). Methodology + guarded harness SATISFIED (T14/T15/T16); the CRR match/beat measurement requires the data-equipped machine. NOT a hidden failure; NOT fabricated. |
| BENCH-03: peak memory alongside wall-clock | ✓ SATISFIED | - (T3/T9; report.md + report-real.md columns) |
| BENCH-04: graceful degradation to slice/synthetic; CI without full data | ✓ SATISFIED | - (T4/T12; synthetic-only CI) |

**Coverage:** 3/4 requirements satisfied; BENCH-02 methodology satisfied, milestone verdict NEEDS HUMAN (deferred D-01).

## must_haves truths / prohibitions assessment

- **truths:** All 5 PLANs declare `must_haves.truths` (1 block each). Every declared truth
  maps to a verified row above (T5–T18 consolidate the plan-level behavioral truths;
  T1–T4 are the roadmap SCs they serve). No declared truth is FAILED.
- **prohibitions:** `grep prohibitions *-PLAN.md` → no matches. **No `must_haves.prohibitions`
  blocks are declared in any Phase 4 plan**, so there are no judgment-tier prohibitions to
  assess (N/A). The security threat model (`<threat_model>` T-04-03…T-04-10 + T-04-SC) is
  the operative constraint set and is fully closed — see below.

## Security / Validation / Review cross-checks (disk-verified, not SUMMARY-trusted)

- **04-SECURITY.md:** frontmatter `status: verified`, `threats_open: 0`, `asvs_level: 1`.
  Register T-04-03…T-04-10 + T-04-SC = **9 threats, all `closed`**, no accepted risks.
  Mitigations independently re-confirmed: release guard (T-04-03), measured baseline +
  conservation (T-04-04), MD5/allowlist integrity (T-04-05), least-privilege/no pr_target
  (T-04-06), unguarded discriminating gate (T-04-07), gitignored data (T-04-08), bounded
  runtime/timeout (T-04-09), structurally guarded verdict (T-04-10), stdlib-only/no new
  deps + pinned Jellyfish (T-04-SC).
- **04-VALIDATION.md:** `status: validated`, `nyquist_compliant: true`, `wave_0_complete: true`.
  Task table 04-01-01…04-05-02 = **10/10 ✅ green**; Wave-0 **11/11** artifacts present.
  Coverage-by-requirement matches this report (BENCH-02 milestone manual-only/deferred).
- **04-REVIEW.md:** frontmatter `critical: 0, warning: 4, info: 4, total: 8, necessity: 0`,
  `status: issues_found`, 8 files reviewed. **04-REVIEW-DISPOSITION.md:** WR-01/WR-03 fixed
  via **13ef79b** (verified: `git show --stat 13ef79b` = compare_jellyfish.py + gen_synthetic.py,
  6 insertions — fresh-clone mkdir + shlex.quote); WR-02/WR-04 + IN-01 deferred; IN-02/03/04
  open (minor/hypothetical). **04-REVIEW-FIXES.md** present. All 11 phase commits
  (d7a204e…13ef79b) confirmed ancestors of HEAD.
- **Decision Coverage Gate (#2492):** `check.decision-coverage-verify` →
  `{skipped:false, blocking:false, total:9, honored:9, not_honored:[], message:"All
  trackable CONTEXT.md decisions are honored by shipped artifacts."}` (config key absent =
  enabled). Non-blocking; appended below.

### Decision Coverage

All trackable CONTEXT.md decisions are honored by shipped artifacts. (9/9 honored, 0 not-honored; non-blocking.)

## Anti-Patterns Found

| File | Line | Pattern | Severity | Impact |
|------|------|---------|----------|--------|
| (none) | - | `grep -E 'TBD\|FIXME\|XXX'` over 8 impl files + PROTOCOL/README/workflow → 0 | - | No debt markers |
| (none) | - | `grep -iE 'TODO\|HACK\|PLACEHOLDER\|not yet implemented\|coming soon'` → 0 | - | No stubs |

**Anti-patterns:** 0 found (0 blockers, 0 warnings). No empty implementations / console-log-only
paths; the harness self-tests are real behavioral probes (re-run green).

## Behavioral Spot-Checks (verifier's OWN re-runs — exit codes)

| Check | Command | Exit |
|-------|---------|------|
| Release build | `cargo build --release` | 0 |
| Full correctness suite | `cargo test --workspace` | 0 (38 suites; `--list` = 601 tests = 598 run + 3 ignored; 0 failed) |
| Fixture determinism | `gen_synthetic.py --self-check` | 0 |
| Cold cache | `cold_cache.py --self-test` | 0 |
| Synthetic harness | `run_bench.py --synthetic --repeats 3 --threads 2` | 0 |
| Gate discrimination | `check_performance_regression.py --self-test` | 0 |
| Live gate (fresh report) | `check_performance_regression.py --threshold 0.10 …` | 0 |
| Integrity (6 cases) | `run_bench.py --integrity-self-test` | 0 |
| Verdict guard (24 cases) | `compare_jellyfish.py --guard-self-test` | 0 |
| Degradation (absent) | `run_bench.py --real --data-root …no-such-data` | 0 |
| Slice | `run_bench.py --slice 5000 --threads 2` | 0 |
| Compare yeast (skip) | `compare_jellyfish.py --yeast` | 0 (deferred) |
| Compare default (skip) | `compare_jellyfish.py` | 0 (deferred) |
| Compare dry-run | `compare_jellyfish.py --yeast --dry-run` | 0 |
| Real-data re-run | `run_bench.py --real --repeats 1` | 0 (conservation EXACT 885923194/36843075) |
| Adversarial probes (26) | verifier scratch script (external gate injection, release-guard refusal, verdict forgery, scope derivation) | 0 (ALL PASS) |

**Automated checks:** 16/16 re-run groups passed (0 failed). The full workspace test command
was run exactly once (per role); `--list` (no execution) confirmed the 598+3 count.

## Human Verification Required

### 1. CRR1936095 milestone match/beat verdict (SC2 / BENCH-02 — D-01 deferral)
**Test:** On the data-equipped machine (user's Mac, CRR1936095 at
`/Users/forrest/Data/data/illumina/CRR1936095_r1.fq.gz.split/`), build pinned Jellyfish2
v2.3.1 (commit 005774a, 1151250-byte tarball) per PROTOCOL.md §6a, then run
`compare_jellyfish.py --dataset <CRR paths>` under the fair protocol (k=31, -C both,
threads 8, sized hash no-spill, decompression counted both, cold-cache per repeat,
median of N). Confirm exact count + decoded-set equality, then record the verdict.
**Expected:** `verdict_status` ∈ {beat, match, slower} emitted ONLY because
input_scope==CRR1936095 AND actually_measured AND both medians present (the structural
guard permits it solely here). The milestone SC is satisfied iff beat/match.
**Why human:** CRR1936095 is GSA-human controlled-access data absent on this Linux host,
and Jellyfish2 is not built here (`command -v jellyfish` → rc 1). This is an explicit,
documented scope deferral (D-01/D-06/D-09; ROADMAP:142), NOT an implementation gap. The
phase DELIVERS the fair methodology + availability-detecting guarded harness + graceful
degradation; the actual human-scale verdict is a manual data-equipped-machine step. The
yeast SRR3265401 real run IS measured (conservation exact) but is methodology_validation,
NOT the CRR milestone — no fabricated milestone verdict was or can be emitted here.

### 2. Observe a live GitHub PR performance-gate run (post-commit/push)
**Test:** After the orchestrator commits/pushes, open a PR against dev/main; confirm the
performance-regression job runs the real harness + unguarded gate (no all-skip guards),
posts the summary comment, and that a forced >10% regression FAILS the gate.
**Expected:** Job exercises `run_bench.py --synthetic --repeats 5 --threads 2` →
`check_performance_regression.py` (gate step has no `if:`); regression fails the job.
**Why human:** A live GitHub run is a post-commit/push step (no push performed in this
session; verifier is read-only on impl). 04-05 rehearses the exact CI command sequence
locally (rc 0) and validates YAML/wiring statically; the live observation completes it.

## Gaps Summary

**No critical gaps (blockers) found.** Every automatable must-have is VERIFIED against
disk/git/re-runs. The phase goal's measurement-and-validation machinery is fully delivered
and genuinely functional (the gate discriminates; the verdict guard cannot fabricate a
milestone result).

The single outstanding item is the **SC2 milestone verdict**, which is **deferred/manual-only
by explicit decision D-01** — a documented part of the phase contract, not a hidden failure
and not a fabricated pass. It is tracked as Human Verification #1 (and in 04-VALIDATION.md
Manual-Only). Overall status is therefore **human_needed** (automated checks pass; human
verification required), NOT gaps_found and NOT passed.

### Non-Critical Residuals (Can Defer — already tracked, non-blocking)

1. **W-01 — GNU time `%e` 0.01s quantization flap** (⚠️ Warning, documented)
   - Issue: ~0.04s synthetic workloads quantize to 0.01s ticks; a +0.01s tick = +25% > 10%
     can flap the CI wall gate on slower hosts.
   - Impact: limited — the gate is REAL and discriminates (self-test + external probes);
     baseline NOT masked, threshold NOT lowered. The verifier's own live gate passed (+0.0%).
   - Recommendation: defer (out of 04-05 scope) — larger fixture / higher-resolution timing /
     CI-host baseline. Tracked in 04-05-SUMMARY.md + README + workflow comments + IN-01.
2. **WR-02 / WR-04 — deferred-milestone-path concerns** (ℹ️ Info, deferred D-01)
   - CRR part-name collision; in-memory decoded-set at CRR scale. Not exercised on this host
     (no CRR data); deferred to the data-equipped machine alongside Human Verification #1.
3. **IN-02 / IN-03 / IN-04 — minor/hypothetical hardening** (ℹ️ Info, open)
   - IN-02 self-test case-F label nuance (production branch verified correct by review);
     IN-03 no subprocess timeout (CI backstopped by timeout-minutes:20); IN-04 zero-median
     baseline skips wall gate (hypothetical — committed baseline medians are non-zero,
     confirmed in code `if b > 0 … else NOTICE`). Open in DISPOSITION; non-blocking.

## Verification Metadata

**Verification approach:** Goal-backward, adversarial (derived from ROADMAP SCs + PLAN must_haves; SUMMARY claims not trusted)
**Must-haves source:** ROADMAP.md:130-133 SCs + 04-0{1..5}-PLAN.md frontmatter must_haves.truths (no prohibitions declared)
**Mode:** INITIAL (no prior VERIFICATION.md; #3304 Convergence Evidence Gate N/A)
**Automated checks:** 16 re-run groups passed, 0 failed; 26/26 verifier adversarial probes passed
**Human checks required:** 2 (CRR1936095 milestone verdict D-01; live GitHub PR gate observation)
**Decision coverage:** 9/9 honored (non-blocking)
**Security:** threats_open 0 (9/9 closed, ASVS L1) · **Validation:** validated, nyquist_compliant, 10/10 tasks, 11/11 artifacts · **Review:** 0 critical (WR-01/03 fixed 13ef79b)
**Read-only compliance:** no impl modified, no commits, no push, no git config changes; only 04-VERIFICATION.md written; unrelated parallel-session files (src/*, .gitignore, docs/*, .planning/config.json) untouched; data/ never committed (gitignored .gitignore:237).

---
*Verified: 2026-12-21T10:39:49Z*
*Verifier: Hermes (gsd-verifier subagent)*