#!/usr/bin/env python3
"""Phase 15 PR-15.5 ABBA benchmark on Benchmark B (plain FASTQ, k=31, -C, t=20).

Compares:
  A = pre-P15 baseline binary (commit 03db7ec, pre-Phase-15 write chain)
  B = current Phase 15 binary (partition streaming + (u64,u32) dense buffers + 16 MiB BufWriter)

Design:
  - n >= 5 per arm via 3 ABBA blocks (A B B A) * 3 -> n=6 per RK arm, interleaved.
  - Jellyfish 2.3.1 (-C -m 31 -t 20 -s 320M) reference n=5 recorded in same session.
  - Per run: GNU time -v (wall, user, sys, maxrss) + outer perf_counter wall; exact 42B
    v2 header check (total_kmers == 261863892, sorted/canonical flags, file byte size).
  - Sample 0 per RK arm: full sha256 of .rkdb + `rustkmer stats --format json` verifying
    total observations (479,271,168) and unique keys (261,863,892).
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import re
import statistics
import struct
import subprocess
import time
from pathlib import Path

EXPECTED_UNIQUE = 261_863_892
EXPECTED_TOTAL_OBS = 479_271_168
RKDB_EXPECTED_BYTES = 42 + EXPECTED_UNIQUE * 20


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        while True:
            chunk = f.read(8 * 1024 * 1024)
            if not chunk:
                break
            h.update(chunk)
    return h.hexdigest()


def parse_gnu_time(path: Path) -> dict:
    txt = path.read_text()
    def grab(pattern: str, cast=float):
        m = re.search(pattern, txt)
        return cast(m.group(1)) if m else None

    wall_str = grab(r"Elapsed \(wall clock\) time \(h:mm:ss or m:ss\):\s+(\S+)", str)
    gnu_wall_s = None
    if wall_str:
        parts = [float(x) for x in wall_str.split(":")]
        if len(parts) == 3:
            gnu_wall_s = parts[0] * 3600 + parts[1] * 60 + parts[2]
        elif len(parts) == 2:
            gnu_wall_s = parts[0] * 60 + parts[1]

    rss_kib = grab(r"Maximum resident set size \(kbytes\):\s+(\d+)", int)
    user_s = grab(r"User time \(seconds\):\s+([\d.]+)")
    sys_s = grab(r"System time \(seconds\):\s+([\d.]+)")
    return {
        "gnu_wall_s": round(gnu_wall_s, 4) if gnu_wall_s is not None else None,
        "maxrss_kib": rss_kib,
        "maxrss_gib": round(rss_kib / (1024 * 1024), 4) if rss_kib else None,
        "user_s": user_s,
        "sys_s": sys_s,
    }


def run_timed(label: str, argv: list[str], work: Path) -> dict:
    tf = work / f"{label}.time"
    cmd = ["/usr/bin/time", "-v", "-o", str(tf), *[str(a) for a in argv]]
    t0 = time.perf_counter()
    p = subprocess.run(cmd, capture_output=True, text=True, timeout=1800)
    wall = time.perf_counter() - t0
    info = parse_gnu_time(tf)
    info.update({
        "label": label,
        "argv": [str(a) for a in argv],
        "rc": p.returncode,
        "wall_s": round(wall, 4),
    })
    if p.returncode != 0:
        info["stderr_tail"] = p.stderr[-600:]
    return info


def check_rkdb(path: Path) -> dict:
    with open(path, "rb") as f:
        hdr = f.read(42)
    magic = hdr[0:4]
    version = struct.unpack_from("<H", hdr, 4)[0]
    k = hdr[6]
    total_kmers = struct.unpack_from("<Q", hdr, 10)[0]
    flags = hdr[18]
    data_offset = struct.unpack_from("<Q", hdr, 26)[0]
    index_offset = struct.unpack_from("<Q", hdr, 34)[0]
    fsize = path.stat().st_size
    ok = (
        magic == b"RKDB"
        and version == 2
        and k == 31
        and total_kmers == EXPECTED_UNIQUE
        and flags == 3  # sorted (bit0) + canonical (bit1)
        and data_offset == 42
        and index_offset == 0
        and fsize == RKDB_EXPECTED_BYTES
    )
    return {
        "header_ok": ok,
        "header_total_kmers": total_kmers,
        "header_flags": flags,
        "file_bytes": fsize,
        "count_pass": ok,
    }


def rk_stats_json(rk_bin: str, rkdb: Path) -> dict:
    p = subprocess.run(
        [rk_bin, "stats", str(rkdb), "--format", "json"],
        capture_output=True, text=True, timeout=900,
    )
    if p.returncode != 0:
        raise RuntimeError(f"stats failed on {rkdb}: {p.stderr[-500:]}")
    d = json.loads(p.stdout)
    assert d["total_kmers"] == EXPECTED_TOTAL_OBS, f"total obs mismatch: {d['total_kmers']}"
    assert d["unique_kmers"] == EXPECTED_UNIQUE, f"unique mismatch: {d['unique_kmers']}"
    return {
        "total_kmers_observations": d["total_kmers"],
        "unique_kmers": d["unique_kmers"],
        "min_count": d["min_count"],
        "max_count": d["max_count"],
        "mean_count": round(d["mean_count"], 4),
        "median_count": round(d["median_count"], 4),
    }


def summarize(runs: list[dict]) -> dict:
    walls = [r["wall_s"] for r in runs]
    rss = [r["maxrss_gib"] for r in runs]
    return {
        "n": len(runs),
        "wall_median_s": round(statistics.median(walls), 4),
        "wall_min_s": round(min(walls), 4),
        "wall_max_s": round(max(walls), 4),
        "wall_mean_s": round(statistics.mean(walls), 4),
        "wall_all_s": walls,
        "maxrss_median_gib": round(statistics.median(rss), 4),
        "maxrss_min_gib": round(min(rss), 4),
        "maxrss_max_gib": round(max(rss), 4),
        "maxrss_all_gib": rss,
        "count_pass_all": all(r["count_pass"] for r in runs),
    }


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--baseline-bin", default="/home/forrest/.hermes/profiles/coder/cache/scratch/rk-target-03db7ec/release/rustkmer")
    ap.add_argument("--p15-bin", default="/home/forrest/Github/rustkmer/target/release/rustkmer")
    ap.add_argument("--jf-bin", default="/home/forrest/.local/bin/jellyfish")
    ap.add_argument("--input", default="/home/forrest/.hermes/profiles/coder/cache/scratch/fresh_bench_03db7ec/crr_4m_r1.plain.fq")
    ap.add_argument("--work-dir", default="/tmp/p15_abba_bench_work")
    ap.add_argument("--out", default="/home/forrest/Github/rustkmer/scripts/bench/baselines/benchmark_p15_n5.json")
    ap.add_argument("--blocks", type=int, default=3, help="ABBA blocks per group -> 2*n runs per RK arm")
    ap.add_argument("--jf-runs", type=int, default=5)
    ap.add_argument("--baseline-git-sha", default="03db7ec3c5e26dbf4f3bb6cb2814204ad9eb32e0")
    ap.add_argument("--baseline-label", default="pre-Phase-15 baseline (03db7ec)")
    ap.add_argument("--p15-label", default="Phase 15 PR-15.5 compact (u64,u32) parallel-sort + batched 16 MiB write chain")
    ap.add_argument("--benchmark-name", default="benchmark_p15_n5")
    ap.add_argument(
        "--notes-extra",
        default=(
            "k<=32 将原 into_filtered_pairs 的 7.80 GiB (u128,u32) 32B/元素全局 Vec 降为 16B/元素 (u64,u32) 紧凑缓冲（约减半）并改并行排序+16 MiB BufWriter 批量序列化，wall 明显缩短且峰值 RSS 未再叠加写出链新峰；"
            "进一步把 ~8.5 GiB 表峰降到 JF ~3.1 GiB 量级属于 Phase 19 表槽宽与负载因子改造范围，本阶段不声称表峰已显著下降。"
        ),
    )
    args = ap.parse_args()

    work = Path(args.work_dir)
    work.mkdir(parents=True, exist_ok=True)
    inp = Path(args.input)
    assert inp.exists(), f"input missing: {inp}"

    git_sha = subprocess.run(["git", "rev-parse", "HEAD"], capture_output=True, text=True, check=True).stdout.strip()
    cpu_model = ""
    for line in Path("/proc/cpuinfo").read_text().splitlines():
        if line.startswith("model name"):
            cpu_model = line.split(":", 1)[1].strip()
            break
    mem_total_kb = None
    for line in Path("/proc/meminfo").read_text().splitlines():
        if line.startswith("MemTotal:"):
            mem_total_kb = int(line.split()[1])
            break

    runs_a: list[dict] = []
    runs_b: list[dict] = []
    runs_jf: list[dict] = []
    sha_a = None
    sha_b = None
    stats_a = None
    stats_b = None
    schedule = []

    for block in range(args.blocks):
        for slot, arm in enumerate(["A", "B", "B", "A"]):
            tag = f"blk{block}_pos{slot}_{arm}"
            is_a = arm == "A"
            rk_bin = args.baseline_bin if is_a else args.p15_bin
            out = work / f"{tag}.rkdb"
            if out.exists():
                out.unlink()
            cmd = [
                rk_bin, "count", "-k", "31", "-C", "--threads", "20",
                "--engine", "countengine", "-i", inp, "-o", out,
            ]
            r = run_timed(tag, cmd, work)
            r.update(check_rkdb(out))
            schedule.append({"label": tag, "arm": arm, "wall_s": r["wall_s"], "maxrss_gib": r["maxrss_gib"], "rc": r["rc"]})
            if r["rc"] != 0 or not r["count_pass"]:
                raise RuntimeError(f"run {tag} failed correctness: rc={r['rc']} stderr={r.get('stderr_tail')}")
            if is_a:
                if sha_a is None:
                    sha_a = sha256_file(out)
                    stats_a = rk_stats_json(rk_bin, out)
                runs_a.append(r)
            else:
                if sha_b is None:
                    sha_b = sha256_file(out)
                    stats_b = rk_stats_json(rk_bin, out)
                runs_b.append(r)
            out.unlink()
        print(f"[bench] completed ABBA block {block + 1}/{args.blocks}", flush=True)

    for i in range(args.jf_runs):
        tag = f"jf_ref_{i}"
        out = work / f"{tag}.jf"
        if out.exists():
            out.unlink()
        cmd = [args.jf_bin, "count", "-C", "-m", "31", "-t", "20", "-s", "320M", "-o", out, inp]
        r = run_timed(tag, cmd, work)
        r["file_bytes"] = out.stat().st_size if out.exists() else 0
        r["count_pass"] = r["rc"] == 0 and r["file_bytes"] > 0
        if r["rc"] != 0:
            raise RuntimeError(f"JF run {i} failed: {r.get('stderr_tail')}")
        if i == 0:
            st = subprocess.run([args.jf_bin, "stats", str(out)], capture_output=True, text=True, timeout=300)
            r["jf_stats_stdout"] = st.stdout.strip()
        runs_jf.append(r)
        out.unlink()

    sum_a = summarize(runs_a)
    sum_b = summarize(runs_b)
    sum_jf = summarize(runs_jf)

    wall_ratio = round(sum_b["wall_median_s"] / sum_a["wall_median_s"], 4)
    rss_ratio = round(sum_b["maxrss_median_gib"] / sum_a["maxrss_median_gib"], 4)

    notes = (
        f"{args.benchmark_name} 同机 ABBA（n={sum_a['n']}/臂，基准 B 明文 k=31 -C t20）："
        f"中位 wall {sum_a['wall_median_s']:.2f}s -> {sum_b['wall_median_s']:.2f}s（比值 {wall_ratio:.3f}），"
        f"峰值 RSS 中位数 {sum_a['maxrss_median_gib']:.3f} GiB -> {sum_b['maxrss_median_gib']:.3f} GiB（比值 {rss_ratio:.3f}）。"
        f"{args.notes_extra}"
        f"首样输出 .rkdb SHA-256 与基线完全一致：{sha_a == sha_b}。"
    )

    report = {
        "benchmark": args.benchmark_name,
        "date": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "worktree_head": git_sha,
        "baseline_binary": {
            "path": str(Path(args.baseline_bin).resolve()),
            "git_sha": args.baseline_git_sha,
            "sha256": sha256_file(Path(args.baseline_bin)),
            "label": args.baseline_label,
        },
        "p15_binary": {
            "path": str(Path(args.p15_bin).resolve()),
            "git_sha": git_sha,
            "sha256": sha256_file(Path(args.p15_bin)),
            "label": args.p15_label,
        },
        "jellyfish_binary": {
            "path": str(Path(args.jf_bin).resolve()),
            "version": subprocess.run([args.jf_bin, "--version"], capture_output=True, text=True).stdout.strip(),
        },
        "input": {
            "path": str(inp.resolve()),
            "bytes": inp.stat().st_size,
            "k": 31,
            "canonical": True,
            "threads": 20,
            "engine": "countengine",
            "expected_unique": EXPECTED_UNIQUE,
            "expected_total_observations": EXPECTED_TOTAL_OBS,
        },
        "hardware": {
            "cpu_model": cpu_model,
            "nproc_logical": os.cpu_count(),
            "mem_total_kib": mem_total_kb,
            "kernel": platform.release(),
            "machine": platform.machine(),
        },
        "abba_schedule": schedule,
        "groups": {
            "rk_baseline_pre_p15_t20_sorted": {**sum_a, "first_output_sha256": sha_a, "stats_sample0": stats_a},
            "rk_p15_t20_sorted": {**sum_b, "first_output_sha256": sha_b, "stats_sample0": stats_b},
            "jf_t20_s320m_reference": {**sum_jf, "jf_stats_sample0": runs_jf[0].get("jf_stats_stdout")},
        },
        "comparison": {
            "p15_over_baseline_wall_median_ratio": wall_ratio,
            "p15_over_baseline_maxrss_median_ratio": rss_ratio,
            "outputs_byte_identical_sample0": sha_a == sha_b,
            "prior_audit_n3_summary_ref": {
                "RK_t20_default_sorted_wall_median_s": 14.9,
                "RK_t20_default_sorted_rss_median_gib": 8.8469,
                "JF_t20_s320M_wall_median_s": 9.32,
                "JF_t20_s320M_rss_median_gib": 3.0991,
            },
        },
        "notes": notes,
    }

    out_path = Path(args.out)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n")
    print(json.dumps({
        "out": str(out_path),
        "baseline_wall_median_s": sum_a["wall_median_s"],
        "p15_wall_median_s": sum_b["wall_median_s"],
        "baseline_maxrss_gib": sum_a["maxrss_median_gib"],
        "p15_maxrss_gib": sum_b["maxrss_median_gib"],
        "jf_wall_median_s": sum_jf["wall_median_s"],
        "jf_maxrss_gib": sum_jf["maxrss_median_gib"],
        "outputs_byte_identical": sha_a == sha_b,
    }, indent=2, ensure_ascii=False), flush=True)


if __name__ == "__main__":
    main()
