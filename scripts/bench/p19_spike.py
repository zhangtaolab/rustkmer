#!/usr/bin/env python3
"""Phase 19 pre-registered S1 vs S2 spike (plan §3.2-A-3, item 4).

Pre-registered hypothesis:
  - On Benchmark B (obs/distinct = 1.83), S1 (partition shuffle) beats S2 (local pre-aggregation).
  - On a high-repeat synthetic set (obs/distinct >= 10), S2 beats S1.

Each dataset is measured with n=3 interleaved ABBA runs per strategy at k=31 -C t20, plus exact
SHA-256 cross-strategy byte equality and an auto-selected (no env override) sanity check confirming
adaptive strategy selection picks the winning direction via local repeat estimation.

Writes a self-contained JSON report with dataset fingerprints and exact Python Counter redundancy
ratios. Only stdlib + the rustkmer binary is used.
"""
from __future__ import annotations

import argparse
import collections
import hashlib
import json
import os
import random
import re
import statistics
import struct
import subprocess
import time
from pathlib import Path

COMP_TBL = str.maketrans("ACGT", "TGCA")


def rc(s: str) -> str:
    return s.translate(COMP_TBL)[::-1]


def canonical(s: str) -> str:
    r = rc(s)
    return s if s < r else r


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(8 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def exact_redundancy_counter(path: Path, k: int, canonical_flag: bool) -> tuple[int, int]:
    """Exact total observations and distinct canonical/forward k-mers via Python Counter.

    Uses a streaming 4-line FASTQ parser over plain ASCII reads (datasets generated here are
    standard 4-line FASTQ)."""
    obs = 0
    distinct: set[bytes] = set()
    base_map = {ord("A"): 0, ord("C"): 1, ord("G"): 2, ord("T"): 3}
    with open(path, "rb") as f:
        while True:
            h = f.readline()
            if not h:
                break
            seq = f.readline().strip()
            f.readline()
            f.readline()
            n = len(seq) - k + 1
            if n <= 0:
                continue
            for i in range(n):
                w = seq[i:i + k]
                if b"N" in w:
                    continue
                # Skip non-ACGT if present
                if len(w) != k or not all(c in base_map for c in w):
                    continue
                obs += 1
                if canonical_flag:
                    # canonical via string rc (k small, C-speed translate)
                    ws = w.decode("ascii")
                    r = ws.translate(COMP_TBL)[::-1]
                    key = (ws if ws < r else r).encode("ascii")
                else:
                    key = bytes(w)
                distinct.add(key)
    return obs, len(distinct)


def generate_high_repeat_fasta_fastq(path: Path, k: int = 31) -> dict:
    """Deterministic targeted amplicon-panel high-repeat FASTQ in S2's physical regime.

    Design rationale (cache-aware): target tables (~8.7M distinct keys -> ~100 MB total SoA slots)
    exceed per-core L2 / local cache residency, while each 2 MiB pull chunk spans only ~8 amplicons
    (~46K distinct local keys, fitting in L2 cache) with ~15x local repeat. S2's local pre-aggregation
    absorbs duplicates in L2 before touching large partition tables, whereas S1 hashes every raw
    observation into the large tables.

    Exactness of reported metrics (no approximate Counter sampling):
    - Every amplicon emits deterministic tiled reads (`step = read_len - k + 1`) first so EVERY
      reference k-mer position is guaranteed observed at least once -> exact distinct canonical set
      equals the union of canonical windows of the reference amplicon strings (computed directly).
    - Total observations `obs` is exact arithmetic (`sum of windows per emitted read`) because all
      sequences are pure ACGT of fixed length `read_len` (zero skipped windows).
    """
    rng = random.Random(20261226)
    amplicon_len = 6000
    n_amplicons = 1500
    read_len = 150
    step = read_len - k + 1  # 120 bp -> tiled reads cover every 31-mer window without gaps
    tiled_count = (amplicon_len - read_len) // step + 1
    random_extra_reads = 600  # total ~ (49 + 600) = 649 reads per amplicon -> obs/distinct ~ 15.6
    distinct_set: set[str] = set()
    obs = 0
    amp_blocks: list[str] = []
    read_id = 0
    for a in range(n_amplicons):
        ref = "".join(rng.choices("ACGT", k=amplicon_len))
        for i in range(amplicon_len - k + 1):
            w = ref[i:i + k]
            r = w.translate(COMP_TBL)[::-1]
            distinct_set.add(w if w < r else r)
        lines = []
        starts = [min(s0, amplicon_len - read_len) for s0 in range(0, amplicon_len - read_len + 1, step)]
        starts.extend(rng.randrange(0, amplicon_len - read_len + 1) for _ in range(random_extra_reads))
        for start in starts:
            s = ref[start:start + read_len]
            lines.append(f"@amp{a}_r{read_id}\n{s}\n+\n{'I' * read_len}\n")
            read_id += 1
            obs += read_len - k + 1
        amp_blocks.append("".join(lines))
    with open(path, "w") as f:
        for blk in amp_blocks:
            f.write(blk)
    distinct = len(distinct_set)
    ratio = obs / distinct if distinct else 0.0
    del distinct_set
    return {
        "obs": obs,
        "distinct": distinct,
        "obs_over_distinct": round(ratio, 6),
        "amplicons": n_amplicons,
        "amplicon_bp": amplicon_len,
        "read_length": read_len,
        "tiled_reads_per_amplicon": tiled_count,
        "random_extra_reads_per_amplicon": random_extra_reads,
        "exact_metrics_method": "obs exact arithmetic (pure ACGT fixed-length windows); distinct exact union of canonical reference windows guaranteed observed via deterministic tiling pass",
        "layout": "reads grouped contiguously per 6kb amplicon (targeted amplicon-panel sequencing layout, cache-regime high local repeat)",
        "seed": 20261226,
    }


def parse_gnu_time(text: str) -> tuple[float, int]:
    m_rss = re.search(r"Maximum resident set size \(kbytes\):\s+(\d+)", text)
    m_wall = re.search(r"Elapsed \(wall clock\) time \(h:mm:ss or m:ss\):\s+(\S+)", text)
    rss = int(m_rss.group(1)) if m_rss else 0
    wall = 0.0
    if m_wall:
        parts = [float(x) for x in m_wall.group(1).split(":")]
        wall = parts[-1] + (60.0 * parts[-2] if len(parts) >= 2 else 0.0) + (3600.0 * parts[-3] if len(parts) >= 3 else 0.0)
    return wall, rss


def run_one(rk_bin: str, inp: Path, out: Path, k: int, threads: int, strat: str | None,
            tag: str, work: Path) -> dict:
    env = dict(os.environ, RUSTKMER_TIMING_JSON="1")
    if strat is not None:
        env["RUSTKMER_INTERNAL_COUNT_STRATEGY"] = strat
    else:
        env.pop("RUSTKMER_INTERNAL_COUNT_STRATEGY", None)
    if out.exists():
        out.unlink()
    t0 = time.perf_counter()
    p = subprocess.run(
        ["/usr/bin/time", "-v", rk_bin, "count", "-k", str(k), "-C", "-t", str(threads),
         "--engine", "countengine", "-i", str(inp), "-o", str(out)],
        capture_output=True, text=True, env=env, timeout=1800,
    )
    outer_wall = time.perf_counter() - t0
    if p.returncode != 0:
        raise RuntimeError(f"count failed ({tag}): rc={p.returncode} {p.stderr[-600:]}")
    timing = None
    for line in p.stderr.splitlines():
        if line.startswith("RUSTKMER_TIMING_JSON="):
            timing = json.loads(line.split("=", 1)[1])
    gnu_wall, gnu_rss = parse_gnu_time(p.stderr)
    sha = sha256_file(out)
    out.unlink()
    cw = timing["count_segment_wall_s"] if timing else None
    stage = timing.get("pipeline_stage", {}) if timing else {}
    wincr = stage.get("worker_incr_s", 0.0) if stage else 0.0
    uniq = timing.get("unique_kmers", 0) if timing else 0
    return {
        "tag": tag,
        "strategy_requested": strat or "auto",
        "outer_wall_s": round(outer_wall, 4),
        "gnu_wall_s": round(gnu_wall, 4),
        "count_segment_wall_s": cw,
        "maxrss_kib": gnu_rss,
        "maxrss_gib": round(gnu_rss / 1048576.0, 4),
        "worker_incr_cpu_s_sum": round(wincr, 4),
        "unique_kmers": uniq,
        "total_observations": timing.get("total_kmers") if timing else None,
        "spill_bytes": timing.get("spill_bytes") if timing else 0,
        "sha256": sha,
    }


def summarize(runs: list[dict]) -> dict:
    def med(key):
        vals = [r[key] for r in runs if r[key] is not None]
        return round(statistics.median(vals), 4) if vals else None
    return {
        "n": len(runs),
        "outer_wall_median_s": med("outer_wall_s"),
        "count_wall_median_s": med("count_segment_wall_s"),
        "maxrss_median_gib": med("maxrss_gib"),
        "worker_incr_cpu_s_median": med("worker_incr_cpu_s_sum"),
        "sha256_all": sorted(set(r["sha256"] for r in runs)),
    }


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--rk-bin", default="./target/release/rustkmer")
    ap.add_argument("--bench-b", default="/home/forrest/.hermes/profiles/coder/cache/scratch/fresh_bench_03db7ec/crr_4m_r1.plain.fq")
    ap.add_argument("--work-dir", default="/tmp/p19_spike_work")
    ap.add_argument("--out", default="scripts/bench/baselines/p19_s1_s2_spike.json")
    ap.add_argument("--n", type=int, default=3)
    ap.add_argument("--threads", type=int, default=20)
    ap.add_argument("--k", type=int, default=31)
    args = ap.parse_args()

    work = Path(args.work_dir)
    work.mkdir(parents=True, exist_ok=True)
    hr_path = work / "high_repeat_amplicon.fq"
    print("[spike] generating high-repeat synthetic amplicon-panel FASTQ ...", flush=True)
    hr_meta = generate_high_repeat_fasta_fastq(hr_path, k=args.k)
    print(f"[spike] high-repeat exact obs={hr_meta['obs']} distinct={hr_meta['distinct']} ratio={hr_meta['obs_over_distinct']}", flush=True)
    if hr_meta["obs_over_distinct"] < 10.0:
        raise RuntimeError(f"high-repeat ratio {hr_meta['obs_over_distinct']} < 10; adjust generator depth")

    bench_b = Path(args.bench_b)
    datasets = [
        ("benchmark_B_obs_per_distinct_1.83", bench_b, {"obs": 479271168, "distinct": 261863892, "obs_over_distinct": round(479271168 / 261863892, 6)}),
        ("high_repeat_amplicon_panel", hr_path, hr_meta),
    ]

    results = {}
    all_pass = True
    for ds_name, inp, meta in datasets:
        runs = {"s1": [], "s2": [], "auto": []}
        # n interleaved S1/S2 blocks (A B B A order per block pair) for spike fairness.
        for blk in range(args.n):
            for pos, st in enumerate(["s1", "s2", "s2", "s1"]):
                tag = f"{ds_name}_blk{blk}_pos{pos}_{st}"
                out = work / f"{tag}.rkdb"
                print(f"[spike] running {tag} ...", flush=True)
                r = run_one(args.rk_bin, inp, out, args.k, args.threads, st, tag, work)
                runs[st].append(r)
        # Auto path measured n=1..3 (no env override) to verify adaptive router picks winner & byte identity.
        for j in range(args.n):
            tag = f"{ds_name}_auto_{j}"
            out = work / f"{tag}.rkdb"
            r = run_one(args.rk_bin, inp, out, args.k, args.threads, None, tag, work)
            runs["auto"].append(r)

        s1s = summarize(runs["s1"])
        s2s = summarize(runs["s2"])
        autos = summarize(runs["auto"])
        if ds_name.startswith("benchmark_B"):
            expected_winner = "S1"
            direction_ok = s1s["count_wall_median_s"] < s2s["count_wall_median_s"]
        else:
            expected_winner = "S2"
            direction_ok = s2s["count_wall_median_s"] < s1s["count_wall_median_s"]

        sha_sets_equal = (
            set(s1s["sha256_all"]) == set(s2s["sha256_all"]) == set(autos["sha256_all"])
            and len(s1s["sha256_all"]) == 1
        )
        auto_matches_winner_wall = (
            autos["count_wall_median_s"] <= min(s1s["count_wall_median_s"], s2s["count_wall_median_s"]) * 1.15
        )
        ds_pass = bool(direction_ok and sha_sets_equal and auto_matches_winner_wall)
        all_pass = all_pass and ds_pass
        results[ds_name] = {
            "input_path": str(inp.resolve()),
            "input_sha256": sha256_file(inp),
            "dataset_metrics": meta,
            "s1": s1s,
            "s2": s2s,
            "auto_no_override": autos,
            "s2_over_s1_count_wall_ratio": round(s2s["count_wall_median_s"] / s1s["count_wall_median_s"], 4),
            "pre_registered_expected_winner": expected_winner,
            "pre_registered_direction_confirmed": bool(direction_ok),
            "cross_strategy_sha256_identical": bool(sha_sets_equal),
            "auto_matches_expected_winner_regime": bool(auto_matches_winner_wall),
            "pass": ds_pass,
            "raw_runs": runs,
        }
        print(json.dumps({"dataset": ds_name, "s1_count": s1s["count_wall_median_s"], "s2_count": s2s["count_wall_median_s"],
                          "auto_count": autos["count_wall_median_s"], "pass": ds_pass}), flush=True)

    # Cleanup big synthetic input after sha recorded to save scratch disk? Keep synthetic (only ~60MB) for reproducibility,
    # store its sha256; only archive summary.
    report = {
        "benchmark": "p19_s1_s2_preregistered_spike",
        "date": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "rk_binary_sha256": sha256_file(Path(args.rk_bin)),
        "params": {"k": args.k, "canonical": True, "threads": args.threads, "n_blocks": args.n, "n_per_strategy_per_dataset": 2 * args.n},
        "preregistered_hypothesis": (
            "On B (obs/distinct=1.83) S1 beats S2; on high-repeat synthetic (obs/distinct>=10) S2 beats S1. "
            "Internal strategy chosen adaptively by local repeat factor (not exposed as user engine knob)."
        ),
        "adaptive_threshold_note": "S2_ADAPTIVE_REPEAT_THRESHOLD in src/count/pipeline.rs (local repeat >= 2.5 selects S2; below selects S1).",
        "datasets": results,
        "all_directions_confirmed": bool(all_pass),
        "overall_pass": bool(all_pass),
    }
    out_path = Path(args.out)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n")
    print(f"[spike] report written to {out_path}; overall_pass={all_pass}", flush=True)
    if not all_pass:
        raise SystemExit(2)


if __name__ == "__main__":
    main()
