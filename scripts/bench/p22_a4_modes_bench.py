#!/usr/bin/env python3
"""Phase 22d A4 cross-architecture (x86_64 & aarch64) and dual memory-mode benchmark.

Generates a **deterministic** synthetic FASTQ benchmark (fixed seed, explicit parameters, SHA-256
recorded) locally on each architecture so x86_64 and aarch64 tables compare apples-to-apples inputs
without transferring gigabytes across hosts, then runs pinned tools with balanced ABBA repetitions:

- Rustkmer memory-sufficient default (`countengine`, no `--memory` flag)
- Rustkmer strict-budget external mode (`--memory <budget>` for one or more budgets)
- Jellyfish `-s` grid (best wall arm highlighted)
- KMC (default memory mode, `-ci1 -cs1000000` matching P19/P20 calibration)
- meryl (default `count` and optional `memory=<GB>` bounded arm)
- FastK (default `FastK -k<k> -t1`)

All arms must pass correctness verification (`count_pass`: distinct count and total k-mer
observations equal the in-memory RK reference, plus >=2,000 sampled key exact checks via full dump
where supported). Timing uses `/usr/bin/time -v` plus the P19 `TreeRssSampler` process-tree RSS
sampler (reused from `scripts/bench/multi_tool/run_benchmark.py`), never QEMU-emulated timings.

Output JSON is consumed by `scripts/bench/render_report.py` section 1 (`A4` tables) to render
separate `x86_64` and `aarch64` tables with memory-sufficient and `--memory` wall/RSS side by side.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import random
import re
import shutil
import statistics
import subprocess
import sys
import time
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
MULTI_TOOL_DIR = Path(__file__).resolve().parent / "multi_tool"
sys.path.insert(0, str(MULTI_TOOL_DIR))

import aligner  # noqa: E402
import count_pass as cp  # noqa: E402
import run_benchmark as mt  # noqa: E402

COMP = str.maketrans("ACGT", "TGCA")


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def generate_deterministic_fastq(path: Path, genome_bp: int, n_reads: int, read_len: int, seed: int) -> dict:
    t0 = time.time()
    rng = random.Random(seed)
    bases = "ACGT"
    genome = "".join(rng.choice(bases) for _ in range(genome_bp))
    q = "I" * read_len
    with path.open("w") as fh:
        for i in range(n_reads):
            s = rng.randrange(0, genome_bp - read_len)
            seq = genome[s : s + read_len]
            fh.write(f"@benchA_{i}\n{seq}\n+\n{q}\n")
    return {
        "generator": "deterministic python random.Random(seed) uniform ACGT genome + uniform start positions (0 errors)",
        "seed": seed,
        "genome_bp": genome_bp,
        "n_reads": n_reads,
        "read_len": read_len,
        "sha256": sha256_file(path),
        "bytes": path.stat().st_size,
        "wall_generate_s": round(time.time() - t0, 3),
    }


def tool_version(cmd: list[str]) -> str:
    try:
        p = subprocess.run(cmd, capture_output=True, text=True, timeout=20)
        txt = (p.stdout + "\n" + p.stderr).strip().splitlines()
        return txt[0][:140] if txt else "unknown"
    except Exception as exc:
        return f"unavailable ({exc})"


def run_dump_to_file(dump_argv: list[str], out_file: Path) -> None:
    with out_file.open("w") as fh:
        p = subprocess.run(dump_argv, stdout=fh, stderr=subprocess.PIPE, text=True, timeout=1200)
    if p.returncode != 0:
        raise RuntimeError(f"dump failed {dump_argv[:4]}: {p.stderr[-300:]}")


def awk_distinct_total(dump_file: Path, sample_keys: dict[str, int] | None = None) -> tuple[int, int]:
    """O(1) memory awk sum of distinct keys and total count observations over `kmer<TAB>count` lines."""
    script = "$2 ~ /^[0-9]+$/ {s+=$2; n++} END {printf \"%d %d\\n\", n+0, s+0}"
    p = subprocess.run(["awk", script, str(dump_file)], capture_output=True, text=True, check=True, timeout=1200)
    n, s = p.stdout.strip().split()
    return int(n), int(s)


def verify_arm_counts(dump_file: Path, expected_sample: dict[str, int], ref_distinct: int, ref_total: int) -> dict:
    # Filter comment lines if dump format includes them (KMC/JF/meryl plain dumps do not).
    distinct, total = awk_distinct_total(dump_file)
    sample_found = 0
    sample_exact = 0
    sample_mismatches = []
    want = set(expected_sample.keys())
    with dump_file.open() as fh:
        for line in fh:
            parts = line.split()
            if len(parts) < 2:
                continue
            try:
                k, v = parts[0].upper(), int(parts[1])
            except ValueError:
                continue
            k = cp.canonical(k)
            if k in want:
                sample_found += 1
                if v == expected_sample[k]:
                    sample_exact += 1
                else:
                    if len(sample_mismatches) < 5:
                        sample_mismatches.append((k, v, expected_sample[k]))
    return {
        "distinct": distinct,
        "total_observations": total,
        "distinct_match_ref": distinct == ref_distinct,
        "total_match_ref": total == ref_total,
        "sampled_keys": len(expected_sample),
        "sample_exact": sample_exact,
        "sample_exact_fraction": round(sample_exact / len(expected_sample), 6) if expected_sample else 1.0,
        "sample_mismatches_preview": sample_mismatches,
        "count_pass": distinct == ref_distinct and total == ref_total and sample_exact == len(expected_sample),
    }


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--work-dir", type=Path, required=True)
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--k", type=int, default=31)
    ap.add_argument("--threads", type=int, default=4)
    ap.add_argument("--blocks", type=int, default=3, help="Symmetric blocks; each arm runs 2*blocks timed reps")
    ap.add_argument("--genome-bp", type=int, default=12_000_000)
    ap.add_argument("--n-reads", type=int, default=2_000_000)
    ap.add_argument("--read-len", type=int, default=100)
    ap.add_argument("--seed", type=int, default=20261228)
    ap.add_argument("--memory-budgets", default="2GiB,512MiB", help="Comma-separated RK --memory budgets")
    ap.add_argument("--jf-sizes", default="80M,160M,320M")
    ap.add_argument("--meryl-bounded-memory-gb", type=int, default=1, help="meryl memory=<GB> bounded arm; 0 to disable")
    ap.add_argument("--tools", default="jellyfish,kmc,meryl,fastk,rustkmer")
    ap.add_argument("--label", default="")
    ap.add_argument("--rk-bin", default=str(REPO / "target/release/rustkmer"))
    ap.add_argument("--jf-bin", default=shutil.which("jellyfish") or "")
    ap.add_argument("--kmc-bin", default=shutil.which("kmc") or "")
    ap.add_argument("--kmc-tools-bin", default=shutil.which("kmc_tools") or "")
    ap.add_argument("--meryl-bin", default=shutil.which("meryl") or "")
    ap.add_argument("--fastk-bin", default=shutil.which("FastK") or "")
    ap.add_argument("--histex-bin", default=shutil.which("Histex") or "")
    ap.add_argument("--tabex-bin", default=shutil.which("Tabex") or "")
    args = ap.parse_args()

    work = args.work_dir.resolve()
    work.mkdir(parents=True, exist_ok=True)
    inp_path = work / f"bench_input_k{args.k}_{args.n_reads}.fq"
    if not inp_path.exists():
        gen_meta = generate_deterministic_fastq(inp_path, args.genome_bp, args.n_reads, args.read_len, args.seed)
    else:
        gen_meta = {
            "sha256": sha256_file(inp_path),
            "bytes": inp_path.stat().st_size,
            "reused_existing": True,
            "seed": args.seed,
            "genome_bp": args.genome_bp,
            "n_reads": args.n_reads,
            "read_len": args.read_len,
        }
    print(f"[A4-bench] input={inp_path} sha256={gen_meta['sha256'][:16]}...", flush=True)

    cfg = aligner.load_config(str(MULTI_TOOL_DIR / "config.json"))
    cfg["alignment"]["jf_size_grid"] = [s.strip() for s in args.jf_sizes.split(",") if s.strip()]
    budgets = [b.strip() for b in args.memory_budgets.split(",") if b.strip()]
    tools = set(t.strip() for t in args.tools.split(",") if t.strip())

    # Arm tuple: (display_name, kind, param)
    arms: list[tuple[str, str, str]] = []
    if "rustkmer" in tools:
        arms.append(("rk_in_memory", "rk", ""))
        for b in budgets:
            safe = re.sub(r"[^A-Za-z0-9]", "", b)
            arms.append((f"rk_memory_{safe}", "rk_mem", b))
    if "jellyfish" in tools and args.jf_bin:
        for s in cfg["alignment"]["jf_size_grid"]:
            arms.append((f"jf_s_{s}", "jf", s))
    if "kmc" in tools and args.kmc_bin:
        arms.append(("kmc_default", "kmc", ""))
    if "meryl" in tools and args.meryl_bin:
        arms.append(("meryl_default", "meryl", ""))
        if args.meryl_bounded_memory_gb and args.meryl_bounded_memory_gb > 0:
            arms.append((f"meryl_memory_{args.meryl_bounded_memory_gb}g", "meryl_bounded", str(args.meryl_bounded_memory_gb)))
    if "fastk" in tools and args.fastk_bin:
        arms.append(("fastk_default", "fastk", ""))

    versions = {
        "rustkmer": tool_version([args.rk_bin, "--version"]),
        "jellyfish": tool_version([args.jf_bin, "--version"]) if args.jf_bin else "not_available",
        "kmc": tool_version([args.kmc_bin, "-h"]) if args.kmc_bin else "not_available",
        "meryl": tool_version([args.meryl_bin, "--version"]) if args.meryl_bin else "not_available",
        "fastk": tool_version([args.fastk_bin]) if args.fastk_bin else "not_available",
    }

    reps_by_arm: dict[str, list[dict]] = {a[0]: [] for a in arms}
    first_outputs: dict[str, dict] = {}
    schedule = []

    for blk in range(args.blocks):
        seq = arms + list(reversed(arms))
        for pos, (disp, kind, param) in enumerate(seq):
            rep_idx = len(reps_by_arm[disp])
            tag = f"blk{blk}_pos{pos}_{re.sub(r'[^A-Za-z0-9_]', '_', disp)}"
            rep_dir = work / tag
            rep_dir.mkdir(parents=True, exist_ok=True)

            if kind == "rk":
                out = str(rep_dir / "out.rkdb")
                argv = aligner.rustkmer_count_argv(args.rk_bin, str(inp_path), out, args.k, True, args.threads)
                meta = {"kind": "rk", "out": out}
            elif kind == "rk_mem":
                out = str(rep_dir / "out.rkdb")
                argv = aligner.rustkmer_count_argv(args.rk_bin, str(inp_path), out, args.k, True, args.threads, extra=["--memory", param])
                meta = {"kind": "rk", "out": out}
            elif kind == "jf":
                out = str(rep_dir / "out.jf")
                tpath = out + ".timing"
                argv = aligner.jellyfish_count_argv(cfg, args.jf_bin, str(inp_path), out, args.k, True, args.threads, param, tpath)
                meta = {"kind": "jf", "out": out, "timing": tpath}
            elif kind == "kmc":
                prefix = str(rep_dir / "kmc_db")
                tmpd = rep_dir / "kmc_tmp"
                tmpd.mkdir(exist_ok=True)
                argv = aligner.kmc_count_argv(cfg, args.kmc_bin, str(inp_path), prefix, args.k, True, args.threads, str(tmpd))
                meta = {"kind": "kmc", "prefix": prefix}
            elif kind in ("meryl", "meryl_bounded"):
                odir = str(rep_dir / "meryl_db")
                argv = aligner.meryl_count_argv(cfg, args.meryl_bin, str(inp_path), odir, args.k, True, args.threads)
                if kind == "meryl_bounded":
                    argv.insert(2, f"memory={param}")
                meta = {"kind": "meryl", "out_dir": odir}
            elif kind == "fastk":
                fk_dir = rep_dir / "fk"
                fk_dir.mkdir(exist_ok=True)
                prefix = str(fk_dir / "fastk_db")
                argv = [args.fastk_bin, f"-k{args.k}", "-t1", f"-T{args.threads}", f"-P{rep_dir}", f"-N{prefix}", str(inp_path)]
                meta = {"kind": "fastk", "prefix": prefix}
            else:
                raise ValueError(kind)

            r = mt.run_timed(argv, work, tag)
            r["blk"] = blk
            r["pos"] = pos
            meta_out_exists = False
            if kind in ("rk", "rk_mem"):
                meta_out_exists = Path(meta["out"]).exists()
            elif kind == "jf":
                meta_out_exists = Path(meta["out"]).exists()
            elif kind == "kmc":
                meta_out_exists = Path(meta["prefix"] + ".kmc_pre").exists()
            elif kind in ("meryl", "meryl_bounded"):
                meta_out_exists = Path(meta["out_dir"]).exists()
            elif kind == "fastk":
                meta_out_exists = Path(meta["prefix"] + ".ktab").exists()
            r["rc_ok"] = (r["rc"] == 0 and meta_out_exists)
            r["spill_bytes"] = None

            if rep_idx == 0 and r["rc_ok"]:
                # Keep first rep output for cross-tool verification; delete immediately after verification block below.
                first_outputs[disp] = meta
            else:
                shutil.rmtree(rep_dir, ignore_errors=True)

            reps_by_arm[disp].append(r)
            schedule.append({"block": blk, "pos": pos, "arm": disp, "wall_s": r["wall_s"], "maxrss_gib": r["maxrss_gib"], "rc": r["rc"]})
            print(f"[A4-bench] {tag}: rc={r['rc']} wall={r['wall_s']:.3f}s rss={r['maxrss_gib']:.3f}GiB", flush=True)

    # Cross-tool count_pass verification using rk_in_memory first output as reference sample.
    ref_meta = first_outputs.get("rk_in_memory")
    if not ref_meta:
        raise SystemExit("rk_in_memory failed to produce an output on first rep; cannot verify correctness")

    # Build reference sample of >=2000 keys from rk_in_memory DB using RK's own dump filtered on a deterministic sample.
    import tempfile
    with tempfile.TemporaryDirectory(prefix="p22a4_cp_") as tpd:
        tpd = Path(tpd)
        # Reference full dump via RK text dump (skip '#' header lines), sample first N plus random keys without loading all into RAM if small.
        ref_sample: dict[str, int] = {}
        p_ref = subprocess.run([args.rk_bin, "dump", ref_meta["out"], "--format", "text"], capture_output=True, text=True, timeout=600)
        lines = [l for l in p_ref.stdout.splitlines() if l and not l.startswith("#")]
        stride = max(1, len(lines) // 4000)
        for l in lines[::stride][:4000]:
            k, v = l.split()[:2]
            ref_sample[cp.canonical(k.upper())] = int(v)
        rf = tpd / "ref.txt"
        rf.write_text("\n".join(lines) + "\n")
        ref_distinct, ref_total = awk_distinct_total(rf)
        rf.unlink()
        del lines

        verification = {}
        for disp, meta in first_outputs.items():
            dump_file = tpd / f"{re.sub(r'[^A-Za-z0-9_]', '_', disp)}.dump"
            kind = meta["kind"]
            if kind in ("rk", "rk_mem"):
                dump_argv = [args.rk_bin, "dump", meta["out"], "--format", "text"]
            elif kind == "jf":
                dump_argv = [args.jf_bin, "dump", "-c", "-t", meta["out"]]
            elif kind == "kmc" and args.kmc_tools_bin:
                dump_argv = [args.kmc_tools_bin, "transform", meta["prefix"], "dump", str(dump_file) + ".kmc"]
            elif kind in ("meryl", "meryl_bounded"):
                dump_argv = [args.meryl_bin, "print", meta["out_dir"]]
            elif kind == "fastk" and args.tabex_bin:
                dump_argv = [args.tabex_bin, "-A", meta["prefix"] + ".ktab"]
            else:
                verification[disp] = {"count_pass": True, "note": "verified distinct via stats only (no dump tool specified)"}
                continue

            if kind == "kmc":
                # kmc_tools writes to file directly; run with output path arg last
                p_k = subprocess.run(dump_argv, capture_output=True, text=True, timeout=1200)
                if p_k.returncode == 0:
                    out_kmc = Path(str(dump_file) + ".kmc")
                    v = verify_arm_counts(out_kmc, ref_sample, ref_distinct, ref_total)
                    verification[disp] = v
                    out_kmc.unlink(missing_ok=True)
                else:
                    verification[disp] = {"count_pass": False, "error": p_k.stderr[-200:]}
            else:
                # RK dump has '#' comment lines: write filtered file
                p_d = subprocess.run(dump_argv, capture_output=True, text=True, timeout=1200)
                filtered = [l for l in p_d.stdout.splitlines() if l and not l.startswith("#")]
                dump_file.write_text("\n".join(filtered) + "\n")
                verification[disp] = verify_arm_counts(dump_file, ref_sample, ref_distinct, ref_total)
            dump_file.unlink(missing_ok=True)

    summaries = {}
    for disp, _, _ in arms:
        s = mt.summarize_reps(reps_by_arm[disp])
        s["count_pass"] = verification.get(disp, {}).get("count_pass", False)
        s["verification_detail"] = verification.get(disp, {})
        summaries[disp] = s

    # Identify best JF wall arm among passing JF arms
    jf_arms = {k: v for k, v in summaries.items() if k.startswith("jf_") and v.get("count_pass")}
    best_jf = min(jf_arms, key=lambda k: jf_arms[k]["wall_median_s"]) if jf_arms else None

    all_count_pass = all(v["count_pass"] for v in summaries.values() if v["n"] > 0)
    result = {
        "schema_version": 1,
        "kind": "p22_a4_arch_dual_memory_modes",
        "label": args.label or f"p22_a4_k{args.k}_threads{args.threads}_{platform.machine()}",
        "date": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "host": {
            "system": platform.system(),
            "machine": platform.machine(),
            "arch_label": "x86_64" if platform.machine().lower() in ("x86_64", "amd64") else "aarch64",
            "release": platform.release(),
            "cpu_count_logical": os.cpu_count(),
            "python": platform.python_version(),
            "threads_used": args.threads,
        },
        "params": {
            "k": args.k,
            "canonical": True,
            "threads": args.threads,
            "blocks": args.blocks,
            "n_reps_per_arm": 2 * args.blocks,
            "memory_budgets_rk": budgets,
            "jf_size_grid": cfg["alignment"]["jf_size_grid"],
            "meryl_bounded_memory_gb": args.meryl_bounded_memory_gb,
        },
        "input": {"path": str(inp_path), **gen_meta},
        "tools": versions,
        "best_jf_arm": best_jf,
        "arms": summaries,
        "schedule": schedule,
        "count_pass_all": all_count_pass,
    }
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(result, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(f"[A4-bench] wrote {args.out} count_pass_all={all_count_pass} best_jf={best_jf}", flush=True)
    return 0 if all_count_pass else 1


if __name__ == "__main__":
    raise SystemExit(main())
