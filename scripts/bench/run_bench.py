#!/usr/bin/env python3
"""Workload orchestration for the rustkmer benchmark harness (D-02).

04-01 TRACER: --synthetic count workload
(``count.synthetic.k31.canonical``).
04-02: --synthetic ALSO runs ``merge.synthetic.k31`` — per-mate .rkdb
fixtures -> time-wrapped CLI merge measuring the END-TO-END CLI peak
(the Phase 3 deferred BENCH-03/D-07 observation), pinned by EXACT
conservation against the combined count. This is the EVOLVING module:
plan 04-03 (real data) extends it; the stable measurement core
(measure.py / cold_cache.py / report.py) is imported without editing.

Pipeline: cargo build --release FIRST (always rebuild — RESEARCH pitfall 7)
-> deterministic fixtures (gen_synthetic) -> sequential timed repeats with
cold-cache eviction (measure.run_repeated) -> exact conservation validation
via `rustkmer stats -f json` -> JSON + Markdown report under target/benchmarks/
(gitignored; the committed baseline lives at scripts/bench/baselines/).

Peak RSS comes from GNU time %M end-to-end (D-07) — never from the stats
command's own memory field, which is not the measured process's peak.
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


def _stats_json(db_path):
    """Exact stats for a .rkdb via `rustkmer stats -f json`."""
    proc = subprocess.run(
        [str(measure.RELEASE_BIN), "stats", "-f", "json", str(db_path)],
        cwd=str(REPO_ROOT), capture_output=True, text=True, check=True)
    return json.loads(proc.stdout)


def run_merge_workload(r1, r2, count_stats, repeats, threads, out_dir):
    """merge.synthetic.k31: per-mate counts -> time-wrapped CLI merge.

    BENCH-03 / D-07 (Phase 3 deferred, 03-VERIFICATION.md:76-88): GNU time
    %M around the WHOLE `rustkmer merge` CLI process captures the peak
    INCLUDING the pre-merge materialization in src/cli/commands/merge.rs
    (:165 reference_db, :177/:242 per-input validation loops, :396
    --check-compatibility Vec) BEFORE the bounded core at :455
    (merge_databases_to_path). This is NOT the bounded library core peak
    that tests/merge_bounded_memory_tests.rs proves chunk-bounded via
    VmRSS + poll; it complements that test with the end-to-end CLI view.
    """
    out_dir = Path(out_dir)

    # (a) Fixture prep: count EACH mate separately with the release CLI at
    # the SAME k/canonical/threads/size as the count workload. These per-mate
    # counts are SETUP (stats recorded below); the timed merge is the workload.
    mates = []
    for mate, fq in (("m1", r1), ("m2", r2)):
        db = out_dir / f"{mate}.rkdb"
        subprocess.run(
            [str(measure.RELEASE_BIN), "count",
             "-k", str(K), "-C",
             "--threads", str(threads),
             "--size", str(HASH_SIZE),
             "--format", "binary",
             "-i", str(fq),
             "-o", str(db)],
            cwd=str(REPO_ROOT), check=True, stdout=subprocess.DEVNULL)
        mates.append(db)
    m1, m2 = mates
    mate_stats = [_stats_json(db) for db in mates]

    # (b) Time the merge END-TO-END: sequential repeats (measure.run_repeated),
    # cold-cache evict of both .rkdb inputs before EACH repeat. merge has no
    # --threads flag; its thread count is --num-threads (merge.rs:122-128,
    # default 0 = all cores, also RAYON_NUM_THREADS) — pass T to match the
    # count workload's --threads T (D-03 matched threads).
    merged_path = out_dir / "merged.rkdb"
    workload_name = "merge.synthetic.k31"
    argv = [
        str(measure.RELEASE_BIN), "merge",
        "-i", str(m1), str(m2),
        "-o", str(merged_path),
        "--num-threads", str(threads),
    ]
    log_dir = out_dir / "logs" / workload_name
    stats = measure.run_repeated(argv, repeats, [m1, m2], log_dir)

    # (c) Validate by EXACT conservation (03-04 lesson: exact counts, never
    # non-emptiness). R2 = revcomp(R1): each mate holds the same 140000
    # canonical k-mers at count 1; merge sums counts -> max_count 2, total
    # observations 280000, distinct 140000. ALSO assert equality with the
    # combined-count workload's stats: merge(per-mate) == count(both mates),
    # so the invariant is computed, not just hardcoded. Exit non-zero on any
    # mismatch.
    s = _stats_json(merged_path)
    expected_total = READS * (READ_LEN - K + 1) * 2
    expected_unique = READS * (READ_LEN - K + 1)
    checks = [
        ("merged total_kmers", s["total_kmers"], expected_total),
        ("merged unique_kmers", s["unique_kmers"], expected_unique),
        ("merged max_count", s["max_count"], 2),
        ("merged total_kmers == combined count",
         s["total_kmers"], count_stats["total_kmers"]),
        ("merged unique_kmers == combined count",
         s["unique_kmers"], count_stats["unique_kmers"]),
        ("merged max_count == combined count",
         s["max_count"], count_stats["max_count"]),
    ]
    for name, ms in zip(("m1", "m2"), mate_stats):
        checks.append((f"{name} total_kmers", ms["total_kmers"], expected_unique))
        checks.append((f"{name} unique_kmers", ms["unique_kmers"], expected_unique))
        checks.append((f"{name} max_count", ms["max_count"], 1))
    for label, got, want in checks:
        if got != want:
            print(f"MERGE VALIDATION FAIL: {label}={got} (expected {want})",
                  file=sys.stderr)
            sys.exit(1)
    # Hard gates: exit_status 0 (run_repeated fail-fasts on non-zero) +
    # conservation (above) + peak_rss_kb present and > 0.
    if stats["peak_rss_kb"]["median"] <= 0:
        print("MERGE VALIDATION FAIL: peak_rss_kb median <= 0 "
              "(end-to-end merge peak not captured)", file=sys.stderr)
        sys.exit(1)

    merge_median_kb = stats["peak_rss_kb"]["median"]
    return {
        "name": workload_name,
        "input": "synthetic",
        "inputs": [m1.name, m2.name],
        "k": K,
        "canonical": True,
        "sorted": s.get("sorted", True),
        "repeats": repeats,
        "wall_clock_s": stats["wall_clock_s"],
        "peak_rss_kb": stats["peak_rss_kb"],
        "exit_status": stats["exit_status"],
        "output_validation": {
            "total_kmers": s["total_kmers"],
            "unique_kmers": s["unique_kmers"],
            "max_count": s["max_count"],
        },
        "notes": [
            "END-TO-END CLI merge peak (GNU time %M, kernel ru_maxrss) — NOT "
            "the bounded library core peak: src/cli/commands/merge.rs "
            "materializes whole inputs BEFORE the bounded core — :165 "
            "reference_db, :177/:242 per-input validation loops, :396 "
            "--check-compatibility Vec — then merge_databases_to_path runs "
            "at :455 (the chunk-bounded core proven by "
            "tests/merge_bounded_memory_tests.rs VmRSS+poll, Phase 3)",
            "Phase 3 deferred BENCH-03/D-07 observation "
            "(03-VERIFICATION.md:76-88): net end-to-end CLI peak ~2x the "
            "largest input at real-data scale; on tiny synthetic fixtures "
            "the effect is small — the ~2x claim is a real-data-scale "
            "observation for 04-03, NOT asserted as a gate here",
            "observed merge peak vs count peak on this run: "
            f"merge median={merge_median_kb}KB (RESEARCH probe: "
            "38080 > 16792 KB on synthetic)",
            "conservation: merge(per-mate) == count(both mates): "
            f"total_kmers={s['total_kmers']}, unique_kmers={s['unique_kmers']}, "
            f"max_count={s['max_count']} (each mate: {expected_unique} "
            "observations at count 1; R2 = revcomp(R1))",
            "fixture prep: each mate counted separately (m1.rkdb/m2.rkdb) at "
            "the same k/canonical/threads/size as the count workload; threads "
            "matched via --num-threads (merge has no --threads flag)",
            "cold-cache evict of m1.rkdb + m2.rkdb (posix_fadvise DONTNEED, "
            "no root) before each repeat; one CLI process at a time",
            f"raw time logs: {log_dir}",
        ],
    }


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
    s = _stats_json(db_path)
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

    # (e) Merge workload (04-02): per-mate .rkdb -> time-wrapped CLI merge;
    # conservation validated against the combined count stats `s` above.
    merge_workload = run_merge_workload(r1, r2, s, repeats, threads, out_dir)

    # (f) Reports (JSON for the CI gate, Markdown for humans).
    rep = report.build_report(
        [workload, merge_workload], threads=threads, git_sha=sha,
        rustc_version=measure.rustc_version(), host=measure.host_specs(),
        build_profile=measure.BUILD_PROFILE)
    json_path, md_path = report.write_reports(rep, out_dir)

    # (g) Summary.
    wall = stats["wall_clock_s"]
    rss = stats["peak_rss_kb"]
    mwall = merge_workload["wall_clock_s"]
    mrss = merge_workload["peak_rss_kb"]
    mval = merge_workload["output_validation"]
    print("SYNTHETIC BENCH OK")
    print(f"  {workload_name}: wall median={wall['median']}s "
          f"(min={wall['min']}s max={wall['max']}s, n={repeats}), "
          f"peak RSS median={rss['median']}KB (max={rss['max']}KB), "
          f"exit={stats['exit_status']}, "
          f"total_kmers={s['total_kmers']}, unique_kmers={s['unique_kmers']}")
    print(f"  merge.synthetic.k31: wall median={mwall['median']}s "
          f"(min={mwall['min']}s max={mwall['max']}s, n={repeats}), "
          f"peak RSS median={mrss['median']}KB (max={mrss['max']}KB), "
          f"exit={merge_workload['exit_status']}, "
          f"total_kmers={mval['total_kmers']}, "
          f"unique_kmers={mval['unique_kmers']}, max_count={mval['max_count']}")
    print(f"  end-to-end CLI merge peak vs count peak: "
          f"{mrss['median']}KB vs {rss['median']}KB "
          "(merge materializes inputs pre-core: merge.rs:165/:177/:242/:396 "
          "vs bounded core :455)")
    print(f"  reports: {json_path} + {md_path}")
    return 0


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--synthetic", action="store_true",
                    help="run the deterministic synthetic count + merge "
                         "workloads")
    ap.add_argument("--repeats", type=int, default=5,
                    help="timed repeats per workload (default 5)")
    ap.add_argument("--threads", type=int, default=8,
                    help="CLI thread count (default 8 local; CI uses 2)")
    ap.add_argument("--out-dir", default=str(DEFAULT_OUT_DIR),
                    help="report/output directory (default target/benchmarks)")
    args = ap.parse_args()

    if not args.synthetic:
        ap.error("04-02 supports --synthetic only "
                 "(real-data workloads land in 04-03)")
    if args.repeats < 1:
        ap.error("--repeats must be >= 1")
    if args.threads < 1:
        ap.error("--threads must be >= 1")
    sys.exit(run_synthetic(args.repeats, args.threads, args.out_dir))


if __name__ == "__main__":
    main()
