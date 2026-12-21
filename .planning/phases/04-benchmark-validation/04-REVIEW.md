---
phase: 04-benchmark-validation
reviewed: 2026-12-21T10:22:01Z
depth: standard
files_reviewed: 8
files_reviewed_list:
  - scripts/bench/gen_synthetic.py
  - scripts/bench/cold_cache.py
  - scripts/bench/measure.py
  - scripts/bench/report.py
  - scripts/bench/run_bench.py
  - scripts/check_performance_regression.py
  - scripts/bench/compare_jellyfish.py
  - .github/workflows/performance-regression.yml
findings:
  critical: 0
  warning: 4
  info: 4
  total: 8
  necessity: 0
status: issues_found
---

# Phase 4: Code Review Report

**Reviewed:** 2026-12-21T10:22:01Z
**Depth:** standard
**Files Reviewed:** 8
**Status:** issues_found

## Summary

Advisory standard-depth review of the Phase 4 Python-stdlib benchmark harness and the
repaired CI performance-regression workflow (no Rust source in scope). Reference context:
`scripts/bench/PROTOCOL.md`, `scripts/bench/README.md`,
`scripts/bench/baselines/ci-synthetic.json`, plans/summaries 04-01…04-05, 04-CONTEXT,
04-SECURITY.

**Overall assessment: the core deliverable is sound.** The measurement-integrity chain,
the verdict guard, the data-integrity gates, and the CI security posture all hold up
under adversarial inspection AND empirical verification (all six harness self-tests were
executed during this review and pass; targeted probes confirmed both the sound paths and
the findings below). No Critical issues. Nothing found affects the correctness or
security of the CI synthetic gate. The four Warnings concentrate on (a) one fresh-clone
edge case in a self-check, and (b) the DEFERRED Jellyfish2/CRR1936095 milestone path in
`compare_jellyfish.py`, which cannot be executed on this host (tool + data absent, D-01)
and carries naming/scaling/quoting gaps that should be closed before the data-equipped
machine run.

Verified sound (evidence-backed):

- **Release-binary guard** — `measure._check_release_binary` (measure.py:35-45) resolves
  symlinks and refuses any argv[0] other than `target/release/rustkmer`; every workload
  path rebuilds via `cargo build --release` first (run_bench.py:365,695,941;
  compare_jellyfish.py:522).
- **Cold-cache eviction** — `fsync` + `posix_fadvise(DONTNEED)` per file before EVERY
  repeat, fds closed in `finally` (cold_cache.py:26-35); self-test re-run here:
  mincore residency 1024/1024 → 0/1024 pages. mmap/munmap cleanup correct
  (cold_cache.py:60-76, MAP_FAILED check included).
- **Median-of-N + exit validation** — `run_repeated` fail-fasts on any non-zero exit
  BEFORE trusting timings (measure.py:100-103); the Jellyfish twin does the same
  (compare_jellyfish.py:419-422). `exit_status: 0` in reports is earned, not assumed.
- **Conservation assertions (no fabricated metrics)** — exact counts, never
  non-emptiness: synthetic 280000/140000/max_count 2 + merge==combined-count
  (run_bench.py:160-187,964-972); real 885923194/36843075 + per-mate sum
  (run_bench.py:391-398,461-494); slice validated against an independent Python re-count
  whose window-validity logic (`last_bad < j`, run_bench.py:659-666) was traced and is
  correct. Peak-RSS > 0 hard gates present (run_bench.py:184-187,491-494).
- **Data integrity** — exact-name allowlists, never globs, for yeast in BOTH modules
  (run_bench.py:73-82,310-315; compare_jellyfish.py:80-87,191-196); MD5+size gate
  (run_bench.py:254-279); fragment rejection recorded and never selected
  (run_bench.py:301-309); corrupt/incomplete = hard error exit 2 vs absent = NOTICE +
  synthetic fallback exit 0 (run_bench.py:316-327,1091-1094) — proven by
  `--integrity-self-test` (re-run, cases A-F pass).
- **Verdict guard** — `verdict_status` (compare_jellyfish.py:108-131) structurally
  prevents a fabricated CRR1936095 match/beat: milestone verdicts require
  `input_scope == "CRR1936095"` AND `actually_measured`, and the ONLY call site passing
  `True` (line 581) sits after both workloads exited 0 and every validation passed;
  yeast → `methodology_validation`, absent → `deferred`. Belt-and-braces
  `_assert_verdict_guard` at emit time; 24-case truth-table self-test re-run here: OK.
  `--yeast` on this host re-run: NOTICE + `verdict_status=deferred` + exit 0, no
  measurement, no fabrication.
- **CI workflow** — `pull_request` (NOT `_target`), least privilege (`contents: read`
  top-level; `pull-requests: write` only on perf-gate for the comment; `issues: write`
  only on notify), no secrets, synthetic-only, no `continue-on-error` / `|| true` /
  existence-guarded skip on any substantive step (grep-verified); gate step fails the
  job on regression; comment step fail-closed (`core.setFailed`) when the summary JSON
  is missing; artifacts uploaded `if: always()`; both jobs have `timeout-minutes`;
  action tags match ci.yml conventions; cargo cache namespaced `cargo-perf-` (CR-04).
- **Gate discrimination** — `check_performance_regression.py --self-test` re-run: PASS
  on baseline copy, injected ×1.5 FAIL with named REGRESSION for EVERY workload, plus
  missing-workload coverage FAIL. Malformed/empty-sample reports crash to exit 1
  (fail-closed, no bypass). Baseline is measured (git SHA/host/rustc recorded), never
  auto-updated; self-test tampering confined to gitignored `target/` copies.
- **Python correctness** — argparse validation (repeats/threads ≥ 1, slice ≥ 1,
  exactly-one mode), JSON schema_version gate, chunked streaming hashes, deterministic
  gzip (mtime=0, empty filename), resource cleanup in `finally`/context managers
  throughout. CLI argv forms verified against `src/cli/args.rs` (count `-i`
  `num_args=1..` :227; merge `-i` `num_args=2..` :451) and stats JSON `sorted` field
  (src/cli/commands/stats.rs:257) — the harness's command lines are valid.

### Findings register (per-finding rows)

| Severity | File | Line(s) | Description | Suggestion |
|---|---|---|---|---|
| Warning | scripts/bench/gen_synthetic.py | 152-153 | `--self-check` crashes with unhandled FileNotFoundError on a fresh clone (no `target/` yet) | `mkdir` the temp-dir parent first |
| Warning | scripts/bench/compare_jellyfish.py | 99-100, 197-216 | CRR split-part naming (PROJECT.md:58 `part_001`/`part_006`) collides with fragment markers / suffix filter / scope-name check — milestone path likely unreachable or mislabeled | Verify real part names on the data-equipped machine; pin a CRR clean-part allowlist |
| Warning | scripts/bench/compare_jellyfish.py | 303-304 | Jellyfish generator lines built with unquoted paths (executed via shell by jellyfish) | `shlex.quote` each path |
| Warning | scripts/bench/compare_jellyfish.py | 468-496 | Decoded-set equality fully in-memory — infeasible at CRR milestone scale (~2.5-3B pairs) | External sort + streaming/normalized comparison before the milestone run |
| Info | .github/workflows/performance-regression.yml | 123-124 | KNOWN documented residual: %e 0.01s quantization flap + local-host baseline vs CI runner (not a new bug) | Follow-up per README: larger fixtures / higher-res timing / CI-like baseline regen |
| Info | scripts/bench/run_bench.py | 916-922 | Integrity self-test case F exercises the corrupt-size branch, not the labeled incomplete-pair branch (branch itself correct) | Pin the spec to the fixture so the present mate passes verification |
| Info | scripts/bench/measure.py | 62-63 | No subprocess timeouts (also compare_jellyfish.py:416-417); local hang possible, CI backstopped by job timeout | Optional per-workload timeout |
| Info | scripts/check_performance_regression.py | 85-87 | Zero-median baseline silently skips the wall gate for that workload | Consider fail-closed on a zero/degenerate baseline |

## Narrative Findings (AI reviewer)

No `<structural_findings>` substrate was provided for this review; all findings below
are from direct per-file analysis at standard depth, each verified against source and
(where marked) by an executed probe or self-test. No external-reviewer evidence was
provided.

**Verification performed during this review** (read-only; probes wrote only to the
agent scratch dir or gitignored `target/`, all self-cleaned; `git status` confirms no
scoped file was modified):

1. `gen_synthetic.py --self-check` → FIXTURE OK (280000/140000, all counts == 2).
2. `cold_cache.py --self-test` → COLD-CACHE OK (1024/1024 → 0/1024 pages).
3. `check_performance_regression.py --self-test` → GATE SELF-TEST OK (PASS + per-workload
   injected FAIL + coverage case).
4. `compare_jellyfish.py --guard-self-test` → GUARD SELF-TEST OK (24 cases).
5. `run_bench.py --integrity-self-test` → INTEGRITY SELF-TEST OK (cases A-F).
6. `compare_jellyfish.py --yeast` → NOTICE (jellyfish absent) + deferred report + exit 0.
7. Scratch probes: tempfile-with-missing-parent behavior; integrity-gate branch
   isolation (valid-mate+absent-mate vs corrupt-mate+absent-mate); CRR part-naming
   scenarios through `resolve_inputs`; `generators_lines` quoting.
8. Pattern sweeps over all 8 files: no hardcoded secrets, no eval/exec, no TODO/FIXME
   debug artifacts, no gate bypass constructs; the single `except OSError: pass`
   (measure.py:141-142) is the documented non-Linux `/proc/meminfo` fallback, not a
   swallowed workload error.

## Warnings

### WR-01: `gen_synthetic.py --self-check` crashes on a fresh clone (no `target/` yet)

**File:** `scripts/bench/gen_synthetic.py:152-153`
**Issue:** `self_check()` creates its temp directory with
`tempfile.TemporaryDirectory(dir=REPO_ROOT / "target")`. `tempfile` requires the parent
to exist; on a fresh checkout before the first `cargo build`, `target/` is absent and
the self-check dies with an unhandled `FileNotFoundError` traceback instead of running.
Empirically confirmed (probe: `TemporaryDirectory(dir=<nonexistent>)` →
`FileNotFoundError`). Every other module handles this (`cold_cache.self_test` mkdirs at
cold_cache.py:80-81; `generate()` mkdirs at gen_synthetic.py:88); only this path assumes
a prior build. The plan's acceptance invocation (`--self-check` standalone) is plausible
before any build.
**Fix:**
```python
def self_check():
    target_dir = REPO_ROOT / "target"
    target_dir.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="gen_synthetic_selfcheck_",
                                     dir=target_dir) as tmp:
        ...
```

### WR-02: CRR split-part naming can make the milestone path unreachable or mislabeled

**File:** `scripts/bench/compare_jellyfish.py:99-100, 170-179, 197-216`
**Issue:** The deferred BENCH-02 milestone input is, per PROJECT.md:58 and PROTOCOL §6b,
"two split parts of read 1 (`part_001`, `part_006`)" inside
`CRR1936095_r1.fq.gz.split/`. Three filters interact badly with plausible part namings
(probes executed against `resolve_inputs`):
- `…CRR1936095_r1.fq.gz.part_001` → suffix `.part_001` is not in `SEQ_SUFFIXES`, so a
  `--dataset <dir>` scan silently selects nothing ("no sequence files found" → deferred);
  passed as an explicit file it hits `_reject_fragments` (`.part` marker) → uncaught
  `ValueError` traceback.
- `part_001.fq.gz` → passes the fragment check but the scope test
  (`all("CRR1936095" in name)`, lines 213-215) yields `"other"` →
  `methodology_validation`, so a milestone verdict is unreachable even with real data.
- Only namings like `CRR1936095_r1_part_001.fq.gz` (probe D3) pass all three filters.
The actual Mac filenames are not verifiable from this host (controlled-access data,
D-01/D-06), so this is a potential blocker for the deferred milestone run, not a
confirmed failure. Note the tension is inherent: T-04-05's `.part` fragment markers must
NOT be loosened (they protect the yeast gate); legitimate split parts need an explicit
allowlist instead.
**Fix:** Before the data-equipped-machine run, enumerate the EXACT part filenames
(PROTOCOL §6b already requires this) and check them against the three filters. If they
collide, add a pinned CRR clean-part allowlist (name + size + MD5/SHA-256 recorded at
acquisition, mirroring `YEAST_CLEAN_FILES`/`YEAST_EXPECTED_MD5`) that bypasses the
generic fragment heuristic for those exact files only; also catch `ValueError` from
`_reject_fragments` in `main()` for a clean error message instead of a traceback.

### WR-03: Jellyfish generator lines use unquoted input paths

**File:** `scripts/bench/compare_jellyfish.py:303-304`
**Issue:** `generators_lines()` emits `f"gunzip -c {p}"` with no quoting. Jellyfish
executes each generator line through the shell, so an input path containing spaces
(common on macOS, the milestone machine) or shell metacharacters breaks decompression
(`gunzip` receives split arguments → workload fails) or executes injected shell syntax
from a filename. Probe confirmed: `generators_lines([Path("/data/My Reads/…")])` →
`gunzip -c /data/My Reads/…` (unquoted). The same module already quotes correctly in
`decompressed_size` (shlex_quote, line 269-277), and the dry-run display (lines 339-340)
shows the same unquoted form. Current allowlisted yeast paths and the documented Mac
path contain no spaces, so today's runs are unaffected — this bites arbitrary
`--dataset` paths on the milestone machine.
**Fix:**
```python
def generators_lines(inputs):
    return [f"gunzip -c {shlex_quote(str(p))}" for p in inputs]
```
(and use the quoted form in the dry-run generator-list display).

### WR-04: Decoded-set equality is fully in-memory — infeasible at CRR milestone scale

**File:** `scripts/bench/compare_jellyfish.py:468-496`
**Issue:** `_parse_pairs` does `Path.read_text()` on each dump, builds a Python list of
tuples, and `sorted()`s it; `decoded_set_equality` holds both lists simultaneously. At
yeast scale (36.8M pairs) this is fine on this 121 GB host. At the milestone scale the
module exists for (~2.5-3B distinct k-mers, PROTOCOL §3), the dump files alone are
~100+ GB and the in-memory pair lists need hundreds of GB — the validation step will
OOM on any practical machine (including the Mac), so the milestone comparison cannot
complete as written. This is a feasibility/correctness limit of the present-path, not a
style preference; the milestone run is deferred, so it is fixable before execution.
**Fix:** Stream the comparison at scale: rustkmer's dump is already sorted; externally
sort the Jellyfish dump (`LC_ALL=C sort -o jf.sorted jf.pairs`), normalize whitespace
(tabs vs spaces), then compare with `cmp`/streaming line-by-line (or a two-file merge
walk) instead of materializing pairs in Python. Keep the in-memory path for yeast-size
inputs if desired, selected by pair-count/size threshold.

## Info

### IN-01: Known documented residual — timer quantization flap + cross-host baseline (NOT a new bug)

**File:** `.github/workflows/performance-regression.yml:123-124` (also
`scripts/bench/README.md:264-273`, `scripts/bench/baselines/ci-synthetic.json:6-10`)
**Issue:** Recorded per review instructions as the documented out-of-scope residual:
GNU time `%e` has 0.01 s resolution; the ~0.04 s synthetic workloads straddle the
0.04/0.05 boundary, so one tick is +25 % (> 10 % threshold) and median-of-5 can flap
(observed in the 04-05 rehearsal). Additionally the committed baseline was measured on
the local 20-core/121.6 GB host while the gate runs on 4-vCPU ubuntu-latest, so the
first CI runs may fail until the baseline is regenerated on a CI-like runner. Both are
already documented (README baseline policy + troubleshooting, workflow comments,
04-05-SUMMARY) with the correct follow-up direction (larger fixtures and/or
higher-resolution timing and/or CI-like baseline regeneration — NOT lowering the
threshold or auto-rewriting the baseline on a PR).
**Fix:** No action required in this phase; track the documented follow-up.

### IN-02: Integrity self-test case F does not exercise the branch it labels

**File:** `scripts/bench/run_bench.py:916-922`
**Issue:** Case F ("incomplete pair") copies the CORRUPT case-C fixture as the present
mate, so `_verify_clean_file` raises the size-mismatch error (run_bench.py:260-264)
before the incomplete-pair logic (run_bench.py:316-321) is ever reached. Probes
confirmed: valid-mate+absent-mate → "incomplete … pair" message; corrupt-mate+absent-mate
→ "size=… expected …" message (what case F actually triggers). The production
incomplete-pair branch is correct (probe-verified), and the self-test still proves a
hard error — but the labeled coverage claim is weaker than stated.
**Fix:** For case F, temporarily pin `REAL_CLEAN_FILES` to the small fixture's actual
size/MD5 (as this review's probe did) so the present mate PASSES verification and the
absent mate triggers the genuine incomplete-pair branch; restore the constant after.

### IN-03: No subprocess timeouts in the measurement core

**File:** `scripts/bench/measure.py:62-63` (also `scripts/bench/compare_jellyfish.py:416-417`, setup/stats/cargo calls)
**Issue:** `subprocess.run` is used without `timeout=` throughout. A deadlocked or
runaway CLI would hang a local harness invocation indefinitely; in CI the job-level
`timeout-minutes: 20` is the backstop, so the gate cannot hang forever. Defense-in-depth
only — not a correctness bug today.
**Fix:** Optionally add a generous per-workload `timeout=` (e.g. derived from fixture
size) and convert `TimeoutExpired` into the same fail-fast RuntimeError path.

### IN-04: Zero-median baseline silently skips the wall gate for that workload

**File:** `scripts/check_performance_regression.py:85-87`
**Issue:** When a baseline workload's median wall-clock is 0, the gate prints NOTICE and
skips the comparison (relative delta is undefined at 0). Mathematically reasonable and
documented in the README gate semantics, but a degenerate/zero baseline would silently
disable gating for that workload. Current measured baselines are 0.04 s, so this is
hypothetical hardening.
**Fix:** Consider fail-closed validation at baseline load (reject a baseline workload
with median ≤ 0 or too few samples), since the baseline is a deliberately committed
artifact and a zero median indicates a broken measurement, not a fast workload.

---

_Reviewed: 2026-12-21T10:22:01Z_
_Reviewer: Hermes (gsd-code-reviewer)_
_Depth: standard_