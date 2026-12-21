---
phase: 04-benchmark-validation
fixed_at: 2026-12-21T18:26:42+08:00
review_path: .planning/phases/04-benchmark-validation/04-REVIEW.md
findings_in_scope: 2
fixed: 2
skipped: 0
status: all_fixed
---

# Phase 4: Code Review Fix Note — WR-01 + WR-03

**Source review:** `04-REVIEW.md` (2026-12-21T10:22:01Z, advisory standard depth)
**Scope:** ONLY WR-01 and WR-03. WR-02 / WR-04 (deferred-milestone-path concerns)
and IN-01…IN-04 intentionally untouched; disposition stays with the orchestrator.
`04-REVIEW.md` not modified.

**Fix commit:** `13ef79baf89941a2be580ccab7fa39f33743e277` (`13ef79b`, branch `dev`)
**Files in fix commit:** `scripts/bench/gen_synthetic.py`, `scripts/bench/compare_jellyfish.py`
(2 files changed, 6 insertions(+), 1 deletion(-); staged by explicit path only)

## Fixed Issues

### WR-01: `gen_synthetic.py --self-check` crashes on a fresh clone (no `target/` yet)

**File:** `scripts/bench/gen_synthetic.py` (`self_check()`, was lines 150–153)
**Applied fix:** create the temp-dir parent before `tempfile.TemporaryDirectory`:

```diff
 def self_check():
     """Regenerate at defaults; prove byte-determinism + conservation counts."""
+    # WR-01: tempfile requires the parent to exist; target/ is absent on a
+    # fresh clone before the first cargo build.
+    (REPO_ROOT / "target").mkdir(parents=True, exist_ok=True)
     with tempfile.TemporaryDirectory(prefix="gen_synthetic_selfcheck_",
                                      dir=REPO_ROOT / "target") as tmp:
```

`dir=REPO_ROOT / "target"` kept — self-check outputs stay inside gitignored `target/`.

### WR-03: Jellyfish generator lines use unquoted input paths

**File:** `scripts/bench/compare_jellyfish.py` (`generators_lines()`, was lines 303–304)
**Applied fix:** quote each path via the module's existing `shlex_quote()` helper
(lines 275–277: lazy `import shlex; return shlex.quote(s)`), exactly as the review's
suggested patch and as `decompressed_size()` already does — no new import needed:

```diff
 def generators_lines(inputs):
-    return [f"gunzip -c {p}" for p in inputs]
+    # WR-03: jellyfish executes generator lines via the shell — quote paths
+    # (spaces/metacharacters), same as decompressed_size above.
+    return [f"gunzip -c {shlex_quote(str(p))}" for p in inputs]
```

Fragment markers (`FRAGMENT_MARKERS`), suffix filter, scope checks and the verdict
guard (`verdict_status` / `_assert_verdict_guard`) untouched.

## Re-verification (all run in the main checkout on `dev`, post-fix; REAL exit codes)

| Check | Result | Exit |
|---|---|---|
| `python3 scripts/bench/gen_synthetic.py --self-check` | FIXTURE OK — byte-determinism + 280000/140000, all counts == 2 | 0 |
| Fresh-clone probe (scratch): real `self_check()` with `REPO_ROOT` pointed at a scratch dir with NO `target/` | rc 0; `target/` created by the fix; temp dirs cleaned; baseline `TemporaryDirectory(dir=<missing>)` → `FileNotFoundError` confirmed first. Real `target/` never deleted | 0 |
| `python3 scripts/bench/compare_jellyfish.py --guard-self-test` | GUARD SELF-TEST OK (24 cases, unchanged) | 0 |
| `python3 scripts/bench/compare_jellyfish.py --yeast --dry-run` | matched protocol cmds printed verbatim; yeast paths contain no spaces so display is byte-identical (quoting proven by probe below) | 0 |
| `python3 scripts/bench/run_bench.py --synthetic --repeats 3 --threads 2` | SYNTHETIC BENCH OK — conservation 280000/140000 both workloads, merge max_count=2, exit=0 | 0 |
| `python3 scripts/check_performance_regression.py --self-test` | GATE SELF-TEST OK (PASS + injected ×1.5 FAIL per workload + coverage FAIL) | 0 |
| WR-03 quoting probe (scratch, real module) | `generators_lines(['/data/My Reads/…', '/data/x;echo pwned$.fq.gz', plain])` → paths with spaces/metacharacters single-quoted; plain path unchanged; `shlex.split` round-trip recovers each exact path | 0 |
| Tier-2 syntax: `ast.parse` both modified files | OK | 0 |

Probe scripts lived only in the agent scratch dir and self-cleaned; no scoped file
outside the two scripts was modified (`git status` parallel-session changes untouched).

---

_Fixer: Hermes (gsd-code-fixer), unattended delegation_
_Fix commit: 13ef79b — this note committed separately as docs_
