---
phase: 04
review: 04-REVIEW.md
titles: json
findings:
  - id: WR-01
    severity: warning
    disposition: fixed
    title: "`gen_synthetic.py --self-check` crashes on a fresh clone (no `target/` yet)"
  - id: WR-02
    severity: warning
    disposition: deferred
    title: "CRR split-part naming can make the milestone path unreachable or mislabeled"
  - id: WR-03
    severity: warning
    disposition: fixed
    title: "Jellyfish generator lines use unquoted input paths"
  - id: WR-04
    severity: warning
    disposition: deferred
    title: "Decoded-set equality is fully in-memory — infeasible at CRR milestone scale"
  - id: IN-01
    severity: info
    disposition: deferred
    title: "Known documented residual — timer quantization flap + cross-host baseline (NOT a new bug)"
  - id: IN-02
    severity: info
    disposition: open
    title: "Integrity self-test case F does not exercise the branch it labels"
  - id: IN-03
    severity: info
    disposition: open
    title: "No subprocess timeouts in the measurement core"
  - id: IN-04
    severity: info
    disposition: open
    title: "Zero-median baseline silently skips the wall gate for that workload"
open: 3
total: 8
recorded: 2026-12-21T18:30:00+08:00
---

# Phase 04: Code Review Disposition

| Finding | Severity | Disposition | Source |
|---------|----------|-------------|--------|
| WR-01 | warning | fixed | 04-REVIEW-FIXES.md (13ef79b): mkdir(parents=True, exist_ok=True) before TemporaryDirectory; fresh-clone probe rc 0 |
| WR-02 | warning | deferred | Deferred to data-equipped machine (D-01 milestone path): verify real CRR1936095 part names (PROJECT.md:58 part_001/part_006) vs .part fragment markers + scope check; pin a CRR clean-part allowlist without loosening fragment markers. Not exercised on this host (no CRR data). |
| WR-03 | warning | fixed | 04-REVIEW-FIXES.md (13ef79b): generators_lines now shlex_quote(str(p)); quoting probe shlex.split round-trip recovers exact paths |
| WR-04 | warning | deferred | Deferred to milestone run (D-01): decoded-set equality must move to external sort + streaming/normalized comparison at CRR scale (~2.5-3B pairs). Yeast scale (SRR3265401) is fine and was measured. Not exercised here. |
| IN-01 | info | deferred | Documented out-of-scope follow-up (04-05-SUMMARY/README/workflow comments): GNU time %e 0.01s quantization flap on ~0.04s workloads + baseline measured on local 20-core host vs 4-vCPU CI runner. Gate is real and discriminates; baseline NOT masked. |
| IN-02 | info | open | Minor test-spec pin: integrity self-test case F hits the corrupt-size branch rather than the labeled incomplete-pair branch; production branch itself correct (verified). Optional: pin fixture to prove the labeled branch. |
| IN-03 | info | open | Optional hardening: no per-subprocess timeouts in measure.py/compare_jellyfish.py; local hang possible, CI backstopped by timeout-minutes: 20. Optional per-workload timeout. |
| IN-04 | info | open | Hypothetical hardening: zero-median baseline silently skips the wall gate for that workload; consider fail-closed baseline validation. Not reachable with the measured non-zero baseline. |

Dispositions: `open` (recorded, not yet triaged), `fixed`, `skipped`, `deferred`.
Set `deferred` by hand and put the reason in the Source cell; both are preserved. A `|` in the reason is kept as prose and escaped on the next run.

**Summary:** 8 findings — 0 critical, 4 warning, 4 info. 2 fixed (WR-01, WR-03 via 13ef79b, independently re-verified), 3 deferred (WR-02/WR-04 milestone-path concerns under D-01; IN-01 documented quantization follow-up), 3 open (IN-02/03/04 minor/hypothetical hardening). No critical findings; advisory review does not block. Core deliverable sound: measurement integrity, data integrity, verdict guard, and CI security posture all verified by inspection AND execution (6 harness self-tests re-run green).
