#!/usr/bin/env python3
"""Phase 19 end-to-end per-core throughput regression gate (plan P19 item: L2 per-core guardrail).

Metric: `per_core_throughput_m_windows_per_cpu_s = total_observations / (count_segment_cpu_s) / 1e6`
(or end-to-end CPU-normalized `total_observations / (user_s + sys_s)` when `count_segment_cpu_s`
is not present). Normalizing by CPU seconds instead of wall seconds makes the metric independent of
thread-count parallelism efficiency, measuring per-core pipeline efficiency directly.

Frozen baseline semantics (plan: "端到端每核吞吐为 P19 标定基线 + 回退 >5% 红灯"):
- `calibrate` mode writes a baseline JSON containing measured per-core throughput and provenance.
- `check` mode exits 0 if `current >= 0.95 * baseline`, else exits 1 (red regression >5%).
Pure stdlib; deterministic; never relaxes the 5% threshold.
"""
from __future__ import annotations

import argparse
import json
from pathlib import Path

REGRESSION_TOLERANCE = 0.05  # frozen: >5% drop is RED


def extract_per_core_throughput(d: dict) -> dict:
    """Extract end-to-end CPU-normalized throughput (M windows per CPU second) from run/benchmark JSON.

    End-to-end per-core throughput uses GNU time `user_s + sys_s` over the whole process lifetime
    (parsing + counting + sort + merge/writeback), independent of thread-count parallel efficiency.
    """
    if "user_s" in d and "sys_s" in d and d.get("user_s") is not None:
        total_obs = d.get("total_observations") or d.get("total_kmers") or d.get("total_kmers_observations")
        cpu_s = float(d["user_s"]) + float(d.get("sys_s") or 0.0)
        if total_obs and cpu_s > 0:
            per_core = (float(total_obs) / 1e6) / cpu_s
            return {
                "per_core_throughput_m_windows_per_cpu_s": round(per_core, 6),
                "scope": "end_to_end_user_plus_sys_cpu_s",
                "total_observations": total_obs,
                "cpu_s": round(cpu_s, 6),
            }
    # Fallback for count-segment timing JSON objects:
    total_obs = d.get("total_observations") or d.get("total_kmers") or d.get("total_kmers_observations")
    cpu_s = d.get("count_segment_cpu_s")
    if total_obs and cpu_s and cpu_s > 0:
        per_core = (float(total_obs) / 1e6) / float(cpu_s)
        return {
            "per_core_throughput_m_windows_per_cpu_s": round(per_core, 6),
            "scope": "count_segment_cpu_s",
            "total_observations": total_obs,
            "cpu_s": round(float(cpu_s), 6),
        }
    rr = d.get("raw_runs", {}).get("rk") if isinstance(d.get("raw_runs"), dict) else None
    if rr:
        # Median over recorded RK runs of per-run end-to-end throughput for stable baseline:
        vals = [extract_per_core_throughput(r)["per_core_throughput_m_windows_per_cpu_s"] for r in rr]
        vals.sort()
        med = vals[len(vals) // 2] if len(vals) % 2 == 1 else 0.5 * (vals[len(vals)//2 - 1] + vals[len(vals)//2])
        return {
            "per_core_throughput_m_windows_per_cpu_s": round(med, 6),
            "scope": "end_to_end_user_plus_sys_cpu_s_median_over_runs",
            "n_runs": len(vals),
        }
    raise ValueError("cannot extract total_observations and CPU seconds from provided JSON object")


def check_against_baseline(current_val: float, baseline_val: float) -> dict:
    if baseline_val <= 0:
        raise ValueError("baseline per-core throughput must be positive")
    ratio = current_val / baseline_val
    return {
        "current": current_val,
        "baseline": baseline_val,
        "ratio": round(ratio, 6),
        "regression_pct": round((1.0 - ratio) * 100.0, 4),
        "tolerance": REGRESSION_TOLERANCE,
        "pass": bool(ratio >= 1.0 - REGRESSION_TOLERANCE),
    }


def main() -> int:
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    c = sub.add_parser("calibrate")
    c.add_argument("--run-json", required=True)
    c.add_argument("--out", required=True)
    k = sub.add_parser("check")
    k.add_argument("--run-json", required=True)
    k.add_argument("--baseline", required=True)
    args = ap.parse_args()

    d = json.loads(Path(args.run_json).read_text())
    m = extract_per_core_throughput(d)
    if args.cmd == "calibrate":
        payload = {
            "benchmark": "p19_per_core_throughput_baseline",
            "frozen_tolerance": REGRESSION_TOLERANCE,
            "metric": m,
        }
        Path(args.out).parent.mkdir(parents=True, exist_ok=True)
        Path(args.out).write_text(json.dumps(payload, indent=2) + "\n")
        print(json.dumps(payload, indent=2))
        return 0
    b = json.loads(Path(args.baseline).read_text())
    bval = b["metric"]["per_core_throughput_m_windows_per_cpu_s"]
    res = check_against_baseline(m["per_core_throughput_m_windows_per_cpu_s"], bval)
    print(json.dumps(res, indent=2))
    return 0 if res["pass"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
