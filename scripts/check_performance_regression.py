#!/usr/bin/env python3
"""CI performance regression gate (D-04 / D-08; BENCH-01/03/04).

Median-of-N RELATIVE wall-clock gate vs a committed MEASURED baseline
(scripts/bench/baselines/ci-synthetic.json). Gate statistic per workload:
``statistics.median(wall_clock_s.samples)``; regression when
``base > 0 and (curr - base) / base > threshold`` (default 0.10).

- Workload present in baseline but MISSING from current -> FAIL (a
  disappeared gate workload is a coverage regression).
- Workload in current but not baseline -> NOTICE + skip (forward-compat for
  workloads added by 04-02/04-03).
- Peak RSS is ALWAYS reported (printed + included in the summary JSON) but
  gated only with --gate-memory (looser threshold, default 0.20 — RESEARCH
  Open Question 2; D-04 "reportable").
- Writes a machine-readable summary JSON {summary, regressions[], peak_rss[]}
  (the contract the scaffold workflow's github-script PR comment expects).

--self-test is the discrimination proof (a gate that cannot fail is not a
gate; RESEARCH Recommendations, 03-04 precedent): PASS on a normal copy of
the baseline, then FAIL with a named REGRESSION line for EVERY baseline
workload whose wall-clock samples are inflated x1.5 in a TEMP copy under
target/benchmarks/ (gitignored). The committed baseline is never modified;
tampered copies are cleaned up. Prints GATE SELF-TEST OK on success.

Invocation contract (.github/workflows/performance-regression.yml):
    check_performance_regression.py --threshold 0.10 --baseline ... --current ...
"""

import argparse
import copy
import json
import shutil
import statistics
import subprocess
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[1]
DEFAULT_BASELINE = REPO_ROOT / "scripts" / "bench" / "baselines" / "ci-synthetic.json"
DEFAULT_CURRENT = REPO_ROOT / "target" / "benchmarks" / "report.json"
SUPPORTED_SCHEMA = 1


def median_wall(workload):
    return statistics.median(workload["wall_clock_s"]["samples"])


def median_rss(workload):
    return statistics.median(workload["peak_rss_kb"]["samples"])


def evaluate(base, curr, threshold, gate_memory=False, memory_threshold=0.20):
    """Compare reports; return (ok, printed_lines, summary_dict)."""
    lines = []
    regressions = []
    peak_report = []
    ok = True
    curr_by_name = {w["name"]: w for w in curr.get("workloads", [])}
    base_names = {w["name"] for w in base.get("workloads", [])}

    for bw in base.get("workloads", []):
        name = bw["name"]
        cw = curr_by_name.get(name)
        if cw is None:
            ok = False
            lines.append(f"REGRESSION: {name} missing from current report "
                         "(coverage regression)")
            regressions.append({"name": name, "metric": "coverage",
                                "baseline": "present", "current": "missing",
                                "delta": None})
            continue
        b, c = median_wall(bw), median_wall(cw)
        if b > 0:
            delta = (c - b) / b
            if delta > threshold:
                ok = False
                lines.append(f"REGRESSION: {name} base={b:.4f} curr={c:.4f} "
                             f"delta={delta:+.1%}")
                regressions.append({"name": name, "metric": "wall_clock_s",
                                    "baseline": b, "current": c, "delta": delta})
            else:
                lines.append(f"ok: {name} wall base={b:.4f}s curr={c:.4f}s "
                             f"delta={delta:+.1%}")
        else:
            lines.append(f"NOTICE: {name} baseline median is 0 — "
                         "wall-clock gate skipped")
        # Peak RSS: always reported; gated only with --gate-memory.
        try:
            pb, pc = median_rss(bw), median_rss(cw)
            pd = (pc - pb) / pb if pb > 0 else 0.0
            peak_report.append({"name": name, "baseline_kb": pb,
                                "current_kb": pc, "delta": pd})
            lines.append(f"PEAK RSS: {name} base={pb:.0f}KB curr={pc:.0f}KB "
                         f"delta={pd:+.1%}")
            if gate_memory and pb > 0 and pd > memory_threshold:
                ok = False
                lines.append(f"REGRESSION: {name} peak_rss_kb base={pb:.0f} "
                             f"curr={pc:.0f} delta={pd:+.1%} (memory gate)")
                regressions.append({"name": name, "metric": "peak_rss_kb",
                                    "baseline": pb, "current": pc, "delta": pd})
        except (KeyError, TypeError, ValueError):
            lines.append(f"NOTICE: {name} peak RSS unavailable in one report")

    for cw in curr.get("workloads", []):
        if cw["name"] not in base_names:
            lines.append(f"NOTICE: {cw['name']} not in baseline — skipped "
                         "(forward-compat)")

    if ok:
        summary = f"OK: no wall-clock regression > {threshold:.0%}"
    else:
        summary = f"FAIL: {len(regressions)} regression(s) detected"
    return ok, lines, {"summary": summary, "regressions": regressions,
                       "peak_rss": peak_report}


def load_report(path):
    path = Path(path)
    if not path.is_file():
        print(f"ERROR: report not found: {path}", file=sys.stderr)
        sys.exit(2)
    try:
        report = json.loads(path.read_text())
    except json.JSONDecodeError as exc:
        print(f"ERROR: invalid JSON in {path}: {exc}", file=sys.stderr)
        sys.exit(2)
    if report.get("schema_version") != SUPPORTED_SCHEMA:
        print(f"ERROR: {path} schema_version="
              f"{report.get('schema_version')} (expected {SUPPORTED_SCHEMA})",
              file=sys.stderr)
        sys.exit(2)
    return report


def self_test():
    """Prove PASS-on-baseline AND injected-FAIL for every workload."""
    if not DEFAULT_BASELINE.is_file():
        print(f"ERROR: committed baseline missing: {DEFAULT_BASELINE} — "
              "generate it with run_bench.py first", file=sys.stderr)
        return 1
    base = json.loads(DEFAULT_BASELINE.read_text())
    workloads = base.get("workloads", [])
    if not workloads:
        print("ERROR: baseline has no workloads", file=sys.stderr)
        return 1

    tmpdir = REPO_ROOT / "target" / "benchmarks" / "gate-selftest"
    tmpdir.mkdir(parents=True, exist_ok=True)
    script = str(Path(__file__).resolve())
    failures = []

    def run_gate(current_path):
        proc = subprocess.run(
            [sys.executable, script, "--threshold", "0.10",
             "--baseline", str(DEFAULT_BASELINE),
             "--current", str(current_path),
             "--summary-out", str(tmpdir / "summary.json")],
            capture_output=True, text=True)
        return proc.returncode, proc.stdout + proc.stderr

    try:
        # Case 1: normal copy of the baseline -> PASS (exit 0).
        normal = tmpdir / "current_normal.json"
        normal.write_text(json.dumps(base, indent=2) + "\n")
        rc, out = run_gate(normal)
        if rc != 0 or "REGRESSION:" in out:
            failures.append(f"PASS case failed: rc={rc}\n{out}")
        else:
            print("self-test PASS case: normal samples -> exit 0 (no REGRESSION)")

        # Case 2: inflate EACH workload's wall samples x1.5 -> FAIL (exit 1).
        for w in workloads:
            name = w["name"]
            tampered = copy.deepcopy(base)
            for tw in tampered["workloads"]:
                if tw["name"] == name:
                    samples = [s * 1.5 for s in tw["wall_clock_s"]["samples"]]
                    tw["wall_clock_s"]["samples"] = samples
                    tw["wall_clock_s"]["median"] = statistics.median(samples)
                    tw["wall_clock_s"]["min"] = min(samples)
                    tw["wall_clock_s"]["max"] = max(samples)
            path = tmpdir / f"current_inflated_{name}.json"
            path.write_text(json.dumps(tampered, indent=2) + "\n")
            rc, out = run_gate(path)
            if rc != 1 or f"REGRESSION: {name}" not in out:
                failures.append(f"FAIL case for {name}: rc={rc}\n{out}")
            else:
                print(f"self-test FAIL case: {name} samples x1.5 -> exit 1 "
                      f"with named REGRESSION line")

        # Case 3: workload missing from current -> FAIL (coverage regression).
        missing = copy.deepcopy(base)
        dropped = missing["workloads"].pop(0)["name"]
        path = tmpdir / "current_missing_workload.json"
        path.write_text(json.dumps(missing, indent=2) + "\n")
        rc, out = run_gate(path)
        if rc != 1 or f"REGRESSION: {dropped}" not in out:
            failures.append(f"missing-workload case for {dropped}: rc={rc}\n{out}")
        else:
            print(f"self-test coverage case: {dropped} removed -> exit 1 "
                  "with named REGRESSION line")
    finally:
        # Clean up ALL temp copies; the committed baseline was never touched.
        shutil.rmtree(tmpdir, ignore_errors=True)

    if failures:
        for f in failures:
            print(f"GATE SELF-TEST FAIL: {f}", file=sys.stderr)
        return 1
    print("GATE SELF-TEST OK")
    return 0


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--threshold", type=float, default=0.10,
                    help="relative wall-clock regression threshold (default 0.10)")
    ap.add_argument("--baseline", default=str(DEFAULT_BASELINE),
                    help="committed measured baseline JSON")
    ap.add_argument("--current", default=str(DEFAULT_CURRENT),
                    help="fresh measurement report JSON")
    ap.add_argument("--gate-memory", action="store_true",
                    help="also gate peak RSS (default: report only)")
    ap.add_argument("--memory-threshold", type=float, default=0.20,
                    help="relative peak-RSS threshold when --gate-memory (default 0.20)")
    ap.add_argument("--summary-out", default=None,
                    help="summary JSON path (default: <current dir>/regression_summary.json)")
    ap.add_argument("--self-test", action="store_true",
                    help="prove PASS-on-baseline and injected-FAIL discrimination")
    args = ap.parse_args()

    if args.self_test:
        sys.exit(self_test())

    base = load_report(args.baseline)
    curr = load_report(args.current)
    ok, lines, summary = evaluate(base, curr, args.threshold,
                                  gate_memory=args.gate_memory,
                                  memory_threshold=args.memory_threshold)
    for line in lines:
        print(line)
    print(summary["summary"])

    summary_out = Path(args.summary_out) if args.summary_out else \
        Path(args.current).parent / "regression_summary.json"
    summary_out.parent.mkdir(parents=True, exist_ok=True)
    summary_out.write_text(json.dumps(summary, indent=2) + "\n")
    print(f"summary JSON: {summary_out}")
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()