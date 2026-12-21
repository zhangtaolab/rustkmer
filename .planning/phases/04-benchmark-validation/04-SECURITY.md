---
phase: "4"
slug: "benchmark-validation"
status: verified
threats_open: 0
asvs_level: 1
created: "2026-12-21"
---

# Phase 4 — Security

> Per-phase security contract: threat register, accepted risks, and audit trail.
> Register authored at plan time (all five PLANs carry `<threat_model>`); ASVS L1 grep-depth verification. Orchestrator independently re-ran the harness/gate/verdict self-tests rather than trusting SUMMARY claims.

---

## Trust Boundaries

| Boundary | Description | Data Crossing |
|----------|-------------|---------------|
| harness ↔ release binary | `measure.py` refuses non-release builds; `cargo build --release` before every run | timing/RSS metrics (integrity-sensitive) |
| harness ↔ real dataset | `data/SRR3265401/` gitignored, read-only, exact-name allowlist + MD5/size gate | yeast FASTQ (public, integrity-gated); never committed |
| CI workflow ↔ untrusted PR | `performance-regression.yml` runs fork PR code read-only, synthetic-only, least privilege | untrusted code; no secrets, no real data |
| compare ↔ Jellyfish2 | `compare_jellyfish.py` availability-detecting; build DEFERRED + pinned v2.3.1 | external tool verdict (fabrication-guarded) |

---

## Threat Register

| Threat ID | Category | Component | Severity | Disposition | Mitigation | Status |
|-----------|----------|-----------|----------|-------------|------------|--------|
| T-04-03 | Tampering | measure.py / run_bench.py timing path | medium | mitigate | Release-only binary guard (measure.py release refs=8); cold-cache `posix_fadvise(DONTNEED)` evict (cold_cache.py=4); median-of-N (run_bench.py median=19); git SHA + rustc + profile + raw time logs recorded. Self-test: cold-cache mincore 1024→0. | closed |
| T-04-04 | Repudiation | report.py / baselines / conservation | medium | mitigate | Baseline MEASURED never hand-written (ci-synthetic.json provenance git_sha/rustc/build_profile/host=4); harness asserts CLI exit 0 + exact conservation (280000/140000 synthetic; 885923194/36843075 real) before emitting metrics; gate validates schema_version + workload coverage; baseline never auto-updated on PR (workflow + README). Tampered reports only under gitignored target/. | closed |
| T-04-05 | Tampering | run_bench.py --real input selection | medium | mitigate | Exact-name clean-file allowlist (never glob); whole-file MD5 (184b0c1a…/1b5051707…, md5 refs=36) + byte-size gate (421392234/419670791); rejects .part/.tail/.assembling/.attempt/.prefix fragments; corrupt → hard error exit 2. `--integrity-self-test` 6 cases PASS (independently re-run). | closed |
| T-04-06 | Elevation of privilege | performance-regression.yml permissions/trigger | high | mitigate | `pull_request` NOT `pull_request_target` (pr_target=0); least privilege contents:read top-level (=3), pull-requests:write only comment, issues:write only notify; no secrets in perf jobs (secrets.=0); fork PRs read-only. YAML safe_load + structure validated. | closed |
| T-04-07 | Tampering | untrusted PR code in perf workflow | medium | mitigate | Read-only fork checkout; synthetic-only gate (no data download); gate step has NO continue-on-error (=0) / `|| true` (=0) / if-guarded skip (skip-guards 6→0); namespaced cargo cache. Gate genuinely discriminates (self-test: ×1.5 → exit 1 named REGRESSION). | closed |
| T-04-08 | Information disclosure | data path / outputs in git / CI artifacts | low | mitigate | Data dir gitignored (.gitignore:237=1), referenced by path only; `git status --porcelain data/`=0; outputs under gitignored target/benchmarks/; CI synthetic-only (no real-data paths/secrets in artifacts). | closed |
| T-04-09 | Denial of service | run_bench repeats/fixture / perf-gate runtime | low | mitigate | Bounded fixture (2000×100bp) + repeats (default 5) + CI threads 2; workflow timeout-minutes (=2) + concurrency cancel-in-progress (=1); outputs ephemeral under gitignored target/. | closed |
| T-04-10 | Repudiation | compare_jellyfish.py verdict_status | medium | mitigate | verdict_status structurally guarded (refs=33): milestone match/beat ONLY when input_scope==CRR1936095 AND actually_measured; yeast → methodology_validation; absent → deferred. `--guard-self-test` 24-case truth table PASS; default + --yeast invocations independently confirmed NOTICE + deferred (no fabricated verdict). Upstream README figures omitted. | closed |
| T-04-SC | Tampering | package installs / Jellyfish2 build | high | mitigate | No new dependencies — harness Python stdlib only (imports verified: local modules + stdlib; PyYAML only in 04-05 static verify); GNU time OS-present; criterion dev-dep untouched. Jellyfish2 build DEFERRED (D-01) + pinned official v2.3.1 / commit 005774a / 1151250-byte tarball (PROTOCOL.md pin refs=6); CI no new pip/cargo/npm packages. Package-legitimacy gate not triggered. | closed |

*Status: open · closed · open — below high threshold (non-blocking)*
*Severity: critical > high > medium > low — only open threats at or above workflow.security_block_on (high) count toward threats_open*
*Disposition: mitigate (implementation required) · accept (documented risk) · transfer (third-party)*
*Threat IDs start at T-04-03 to avoid collision with Phase 1's legacy T-04-01/T-04-02 (cross-phase numbering note in 04-01-PLAN.md:172).*

---

## Accepted Risks Log

| Risk ID | Threat Ref | Rationale | Accepted By | Date |
|---------|------------|-----------|-------------|------|

No accepted risks. All nine threats are mitigated (none accepted/transferred).

*Non-security residuals tracked elsewhere (not STRIDE accepted risks):*
- *BENCH-02 CRR1936095 match/beat verdict is a scope deferral (D-01/D-06/D-09), structurally guarded by T-04-10 — not a security risk acceptance.*
- *CI gate quantization-flap on ~0.04s synthetic workloads (GNU time %e 0.01s resolution) is a measurement-quality residual documented in 04-05-SUMMARY.md / README / workflow comments; the gate is real and discriminates (T-04-07), baseline NOT masked.*

---

## Security Audit Trail

| Audit Date | Threats Total | Closed | Open | Run By |
|------------|---------------|--------|------|--------|
| 2026-12-21 | 9 | 9 | 0 | orchestrator (L1 grep-depth + independent self-test re-runs: cold-cache, integrity 6-case, gate, verdict 24-case) |

---

## Sign-Off

- [x] All threats have a disposition (mitigate / accept / transfer)
- [x] Accepted risks documented in Accepted Risks Log (none)
- [x] `threats_open: 0` confirmed
- [x] `status: verified` set in frontmatter

**Approval:** verified 2026-12-21
