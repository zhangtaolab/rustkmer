#!/usr/bin/env python3
"""Workload orchestration for the rustkmer benchmark harness (D-02).

04-01 TRACER: --synthetic count workload only
(``count.synthetic.k31.canonical``). This is the EVOLVING module: plans
04-02 (merge) and 04-03 (real data) extend it; the stable measurement core
(measure.py / cold_cache.py / report.py) is imported without editing.

Pipeline: cargo build --release FIRST (always rebuild — RESEARCH pitfall 7)
-> deterministic fixtures (gen_synthetic) -> sequential timed repeats with
cold-cache eviction (measure.run_repeated) -> exact conservation validation
via `rustkmer stats -f json` -> JSON + Markdown report under target/benchmarks/
(gitignored; the committed baseline lives at scripts/bench/baselines/).

Peak RSS comes from GNU time %M end-to-end (D-07) — never from the stats
command's own memory field, which is not the count process's peak.
"""

import argparse
import json
import subprocess
import sys
from pathlib import Path

import gen_synthetic
import measure
import report

REPO_ROOT = measure.REPO_ROOT
DEFAULT_OUT_DIR = REPO_ROOT / "target" / "benchmarks"

K = 31
READS = 2000
READ_LEN = 100
SEED = 42
HASH_SIZE = 200000  # initial DashMap capacity; > 140000 distinct avoids regrowth


def run_synthetic(repeats, threads, out_dir):
    out_dir = Path(out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)

    # (a) ALWAYS rebuild the release binary before measuring (pitfall 7).
    print("building release binary (cargo build --release)...", flush=True)
    subprocess.run(["cargo", "build", "--release"], cwd=str(REPO_ROOT),
                   check=True)
    sha = measure.git_sha()

    # (b) Deterministic fixtures (regenerated each run: cheap, byte-stable).
    r1, r2 = gen_synthetic.generate(out_dir / "fixtures", reads=READS,
                                    read_len=READ_LEN, seed=SEED, k=K)

    # (c) Count workload under GNU time, sequential repeats, cold cache.
    db_path = out_dir / "syn.rkdb"
    workload_name = "count.synthetic.k31.canonical"
    argv = [
        str(measure.RELEASE_BIN), "count",
        "-k", str(K), "-C",
        "--threads", str(threads),
        "--size", str(HASH_SIZE),
        "--format", "binary",
        "-i", str(r1), str(r2),
        "-o", str(db_path),
    ]
    log_dir = out_dir / "logs" / workload_name
    stats = measure.run_repeated(argv, repeats, [r1, r2], log_dir)

    # (d) Validate output: EXACT conservation counts, never non-emptiness.
    proc = subprocess.run(
        [str(measure.RELEASE_BIN), "stats", "-f", "json", str(db_path)],
        cwd=str(REPO_ROOT), capture_output=True, text=True, check=True)
    s = json.loads(proc.stdout)
    expected_total = READS * (READ_LEN - K + 1) * 2
    expected_unique = READS * (READ_LEN - K + 1)
    if s["total_kmers"] != expected_total or s["unique_kmers"] != expected_unique:
        print(f"VALIDATION FAIL: total_kmers={s['total_kmers']} "
              f"(expected {expected_total}), unique_kmers={s['unique_kmers']} "
              f"(expected {expected_unique})", file=sys.stderr)
        sys.exit(1)

    workload = {
        "name": workload_name,
        "input": "synthetic",
        "k": K,
        "canonical": True,
        "sorted": True,
        "repeats": repeats,
        "wall_clock_s": stats["wall_clock_s"],
        "peak_rss_kb": stats["peak_rss_kb"],
        "exit_status": stats["exit_status"],
        "output_validation": {
            "total_kmers": s["total_kmers"],
            "unique_kmers": s["unique_kmers"],
        },
        "notes": [
            f"fixture: {READS} paired reads x {READ_LEN} bp, seed {SEED}, "
            "gzip mtime=0 (byte-deterministic); R2 = revcomp(R1)",
            "every canonical k-mer observed exactly twice (count-2 spectrum)",
            "cold-cache evict (posix_fadvise DONTNEED, no root) before each "
            "repeat; one CLI process at a time",
            "peak RSS from GNU time %M (kernel ru_maxrss), end-to-end incl. "
            "in-process gzip decompression",
            f"raw time logs: {log_dir}",
        ],
    }

    # (e) Reports (JSON for the CI gate, Markdown for humans).
    rep = report.build_report(
        [workload], threads=threads, git_sha=sha,
        rustc_version=measure.rustc_version(), host=measure.host_specs(),
        build_profile=measure.BUILD_PROFILE)
    json_path, md_path = report.write_reports(rep, out_dir)

    # (f) Summary.
    wall = stats["wall_clock_s"]
    rss = stats["peak_rss_kb"]
    print("SYNTHETIC BENCH OK")
    print(f"  {workload_name}: wall median={wall['median']}s "
          f"(min={wall['min']}s max={wall['max']}s, n={repeats}), "
          f"peak RSS median={rss['median']}KB (max={rss['max']}KB), "
          f"exit={stats['exit_status']}, "
          f"total_kmers={s['total_kmers']}, unique_kmers={s['unique_kmers']}")
    print(f"  reports: {json_path} + {md_path}")
    return 0


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--synthetic", action="store_true",
                    help="run the deterministic synthetic count workload")
    ap.add_argument("--repeats", type=int, default=5,
                    help="timed repeats per workload (default 5)")
    ap.add_argument("--threads", type=int, default=8,
                    help="CLI thread count (default 8 local; CI uses 2)")
    ap.add_argument("--out-dir", default=str(DEFAULT_OUT_DIR),
                    help="report/output directory (default target/benchmarks)")
    args = ap.parse_args()

    if not args.synthetic:
        ap.error("04-01 supports --synthetic only "
                 "(merge/real-data workloads land in 04-02/04-03)")
    if args.repeats < 1:
        ap.error("--repeats must be >= 1")
    if args.threads < 1:
        ap.error("--threads must be >= 1")
    sys.exit(run_synthetic(args.repeats, args.threads, args.out_dir))


if __name__ == "__main__":
    main()