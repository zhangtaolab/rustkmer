---
status: complete
phase: 04-benchmark-validation
source: [04-01-SUMMARY.md, 04-02-SUMMARY.md, 04-03-SUMMARY.md, 04-04-SUMMARY.md, 04-05-SUMMARY.md]
started: 2026-12-21T11:35:56Z
updated: 2026-12-21T11:42:02.423Z
---

## Current Test

[testing complete]

## Tests

### 1. Synthetic benchmark — count + merge wall-clock AND peak RSS (BENCH-01/03, SC1)
expected: `run_bench.py --synthetic --repeats 3 --threads 2` exits 0 (SYNTHETIC BENCH OK); report.json/report.md carry wall_clock_s + peak_rss_kb for BOTH count.synthetic.k31.canonical and merge.synthetic.k31; merge conservation exact.
result: pass
evidence: "EXIT=0; merge.synthetic.k31 wall median=0.04s peak RSS median=38088KB exit=0 total_kmers=280000 unique_kmers=140000 max_count=2; end-to-end merge peak 38088KB vs count peak 16516KB; report.json + report.md written"

### 2. Regression gate DISCRIMINATES (SC1, T-04-04)
expected: `check_performance_regression.py --self-test` exits 0 proving PASS-on-baseline AND per-workload injected-FAIL (count×1.5, merge×1.5) AND coverage-FAIL via real subprocess exit codes.
result: pass
evidence: "EXIT=0; GATE SELF-TEST OK; FAIL case merge.synthetic.k31 ×1.5 -> exit 1 named REGRESSION; coverage case count.synthetic.k31.canonical removed -> exit 1 named REGRESSION"

### 3. Cold-cache eviction without root (A2)
expected: `cold_cache.py --self-test` exits 0; libc mincore page residency evicted warm→0 via posix_fadvise(DONTNEED), no root.
result: pass
evidence: "EXIT=0; mincore residency warm=1024/1024 -> after posix_fadvise(DONTNEED)=0/1024; COLD-CACHE OK"

### 4. Deterministic fixture + conservation (T-04-05)
expected: `gen_synthetic.py --self-check` exits 0; byte-deterministic (seed 42, mtime=0), 280000 observations / 140000 distinct canonical, all counts == 2.
result: pass
evidence: "EXIT=0; 2000 reads × 70 windows × 2 mates = 280000 observations; 140000 distinct canonical (all counts == 2); FIXTURE OK"

### 5. Real-data count + merge exact conservation + real-scale peak (BENCH-01/03)
expected: `run_bench.py --real --repeats 1` exits 0 on MD5-verified clean SRR3265401; count AND merge conservation EXACTLY 885923194 / 36843075; real-scale end-to-end merge peak recorded; labeled methodology-validation NOT CRR milestone.
result: pass
evidence: "EXIT=0; REAL BENCH OK (methodology-validation, NOT BENCH-02 CRR1936095); count.real wall 79.06s peak 3960752KB total 885923194 unique 36843075; merge.real wall 8.89s peak 6482584KB same conservation"

### 6. Graceful degradation — absent / slice / corrupt (BENCH-04, SC4)
expected: absent data → NOTICE + synthetic fallback exit 0; `--slice 5000` → SLICE BENCH OK self-consistent (340062/24102); `--integrity-self-test` → 6 cases (corrupt/MD5-mismatch/size/fragments/incomplete-pair HARD, absent degrades).
result: pass
evidence: "absent: EXIT=0 NOTICE SRR3265401 absent falling back to synthetic + SYNTHETIC BENCH OK; slice: EXIT=0 SLICE BENCH OK records=5000 total 340062 unique 24102; integrity: EXIT=0 INTEGRITY SELF-TEST OK 6 cases incl F incomplete-pair HARD"

### 7. Report shows peak memory beside wall-clock (SC3)
expected: report.md AND report-real.md table header carries Wall-clock median (s) and Peak RSS (KB) median/max in the SAME row — memory wins visible alongside speed.
result: pass
evidence: "both reports header: | Workload | Repeats | Wall-clock median (s) | Wall-clock min (s) | Wall-clock max (s) | Peak RSS (KB) median | Peak RSS (KB) max | Exit | total_kmers | unique_kmers |"

### 8. Jellyfish2 comparison — honest verdict guard, no fabricated milestone (BENCH-02 methodology, T-04-10)
expected: `--guard-self-test` exits 0 (24-case truth table); default → verdict_status=deferred input_scope=CRR1936095 (jellyfish+data absent); `--yeast` → deferred input_scope=SRR3265401 skip-with-notice; `--dry-run` prints the exact matched protocol command lines. No match/beat verdict fabricated.
result: pass
evidence: "guard EXIT=0 GUARD SELF-TEST OK (24 cases); default EXIT=0 verdict_status=deferred input_scope=CRR1936095 (NOTICE jellyfish absent + CRR absent); yeast EXIT=0 verdict_status=deferred input_scope=SRR3265401; dry-run EXIT=0 prints jellyfish mem -m 31 + rustkmer count -k 31 -C --threads 8"

### 9. CI perf-gate is REAL + unguarded (BENCH-01/04, D-08) — local rehearsal, NOT GitHub
expected: performance-regression.yml gate step has no skip guard / continue-on-error / || true / pull_request_target; least privilege; local rehearsal of the exact CI sequence (synthetic repeats 5 threads 2 → gate threshold 0.10) exits 0. Live GitHub run NOT triggered (user waived).
result: pass
evidence: "continue-on-error=0, ||true=0, pull_request_target=0, contents:read=3, run_bench refs=2, gate refs=3; GATE step (line 127/133) has no if guard (the if: lines are PR-comment/notify); sole hashFiles match is a cache key (line 104); rehearsal BENCH_EXIT=0 GATE_EXIT=0 'OK: no wall-clock regression > 10%'"

### 10. Full workspace test suite green (regression gate)
expected: `cargo test --workspace` exits 0 with no failures; counts match the Phase 3/4 baseline (598 passed / 0 failed / 3 ignored, 38 suites).
result: pass
evidence: "CARGO_EXIT=0; aggregate passed=598 failed=0 ignored=3; suites=38; no FAILED/error[/panicked"

### 11. CRR1936095 milestone verdict — rustkmer matches/beats Jellyfish2 (SC2 / BENCH-02)
expected: On a data-equipped machine with CRR1936095 + pinned Jellyfish2 v2.3.1, the fair-methodology comparison yields a measured match/beat verdict (input_scope=CRR1936095, actually_measured).
result: skipped
reason: "Deferred follow-up (D-01/D-06/D-09): not measurable on this host — jellyfish absent (command -v rc 1) and CRR1936095 absent (GSA-human controlled access, on the user's Mac). Methodology (PROTOCOL.md) + harness (compare_jellyfish.py) + structural verdict guard delivered and verified (test 8); the milestone verdict itself is deferred to the data-equipped machine. NOT claimed passed."

### 12. Live GitHub PR performance-gate run observation
expected: After push, a real GitHub PR triggers performance-regression.yml and the perf-gate job runs green on the runner (observed in the Actions UI).
result: skipped
reason: "Deferred follow-up: user instruction 「不跑GitHub CI」 — live GitHub CI observation waived this session; no push/PR triggered. The gate was verified by local rehearsal of its exact command sequence (test 9, rc 0) and static structure; the live-runner observation remains a post-push step."

## Summary

total: 12
passed: 10
issues: 0
pending: 0
skipped: 2
blocked: 0

## Gaps

[none — zero issues; the two skipped items are deferred follow-ups with reasons, not blocking gaps]

## Deferred Follow-Ups

- test: 11
  idea: "CRR1936095 milestone verdict (SC2/BENCH-02): run the fair-methodology rustkmer-vs-Jellyfish2 v2.3.1 comparison on the data-equipped Mac (CRR1936095 present, build pinned v2.3.1 per PROTOCOL.md §6a). Structural verdict guard already ensures match/beat only when input_scope=CRR1936095 AND actually_measured."
  deferred_at: 2026-12-21
- test: 12
  idea: "Live GitHub PR performance-gate run: push dev + open a PR to observe performance-regression.yml green on the real runner (user waived GitHub CI this session; local rehearsal already rc 0). Watch for GNU-time %e 0.01s quantization flap on sub-0.1s synthetic workloads (IN-01)."
  deferred_at: 2026-12-21