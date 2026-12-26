#!/usr/bin/env python3
"""Phase 19 formal n>=5 ABBA benchmark on Benchmark B (k=31, -C, t20, spill_bytes==0).

Every run is timed with `/usr/bin/time -v` plus a 20 ms process-tree VmRSS sampler and stores
rustkmer's own `RUSTKMER_TIMING_JSON` line (from stderr) for per-rep `count_segment_wall_s`,
`count_segment_cpu_over_wall`, `spill_bytes`, and serial-write fractions. Jellyfish 2.3.1 runs on
every fixed `-s` grid size (`80M,160M,320M`) with official `--timing` `Init/Counting/Writing` files.

Gates (Phase 19 plan §Phase 19 / §5.2):
- CPU integral in count segment: median `count_segment_cpu_over_wall >= 0.7 * threads` (>=14 at t20).
- Count segment wall: median RK count wall <= 0.8x JF count wall (conservatively compared against
  the minimum median Counting wall across all fixed JF `-s` grid arms, and also reported vs best-wall arm).
- End-to-end wall: median RK wall <= 1.0x same-session JF best fixed-grid median wall (hard target;
  <=1.05x transition recorded separately).
- Max RSS: <= 1.05x JF best arm RSS (hard gate), stretch <= 1.0x recorded explicitly.
- `spill_bytes == 0` on every RK run.
- Serial write fraction <= 25% (both strict serial tail = bounds + commit fsync, and conservative
  upper bound adding compact_s, over total internal wall).
- `count_pass=True`: distinct & total_observations direct dump sums match across RK and JF and any
  pinned oracle constants, plus >=2000 sampled keys verified exactly on every JF arm (`jellyfish query`)
  and on RK, and all RK reps produce byte-identical `.rkdb` (verified via header + first/full sha256).

Optional `--include-gz` records compressed `.fq.gz` wall/RSS ratios (RK vs JF `-g` generator and
JF stdin pipe) without imposing a hard ratio gate in P19 (plan: P19 采集 / P20–P22 硬验).
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import random
import shlex
import shutil
import statistics
import struct
import subprocess
import sys
import time
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO_ROOT))
from scripts.bench.multi_tool import aligner, count_pass as cp
from scripts.bench.multi_tool.run_benchmark import run_timed, parse_jf_timing, summarize_reps


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(8 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def rk_stats_json(rk_bin: str, rkdb: Path) -> dict:
    p = subprocess.run([rk_bin, "stats", str(rkdb), "--format", "json"], capture_output=True, text=True, check=True, timeout=900)
    return json.loads(p.stdout)


def read_rkdb_header(path: Path) -> dict:
    with open(path, "rb") as f:
        hdr = f.read(42)
    return {
        "magic": hdr[:4].decode("ascii", errors="replace"),
        "version": struct.unpack_from("<H", hdr, 4)[0],
        "k": hdr[6],
        "total_kmers": struct.unpack_from("<Q", hdr, 10)[0],
        "flags": hdr[18],
        "file_bytes": path.stat().st_size,
    }


def query_jf_batch(jf_bin: str, db: str, keys: list[str], chunk: int = 2000) -> dict[str, int]:
    out: dict[str, int] = {}
    for i in range(0, len(keys), chunk):
        sub = keys[i:i + chunk]
        p = subprocess.run([jf_bin, "query", db, *sub], capture_output=True, text=True, check=True, timeout=600)
        for ln in p.stdout.splitlines():
            parts = ln.split()
            if len(parts) >= 2:
                out[parts[0]] = int(parts[1])
    return out


def rk_counts_for_keys(db: Path, keys: list[str]) -> dict[str, int]:
    """O(log N) binary search per key on sorted v2 `.rkdb` via file seeks (O(1) RAM, <0.2s for 4000 keys)."""
    bmap = {"A": 0, "C": 1, "G": 2, "T": 3}
    with open(db, "rb") as f:
        hdr = f.read(42)
        total = struct.unpack_from("<Q", hdr, 10)[0]
        off = struct.unpack_from("<Q", hdr, 26)[0]
        found: dict[str, int] = {}
        for ks in keys:
            # Decode DNA string to u64 2-bit key (MSB first base, matching v2 storage).
            iv = 0
            for ch in ks:
                iv = (iv << 2) | bmap[ch]
            lo, hi = 0, total
            while lo < hi:
                mid = (lo + hi) // 2
                f.seek(off + mid * 20)
                mk = int.from_bytes(f.read(16), "little")
                if mk < iv:
                    lo = mid + 1
                else:
                    hi = mid
            if lo < total:
                f.seek(off + lo * 20)
                rec = f.read(20)
                if int.from_bytes(rec[:16], "little") == iv:
                    found[ks] = struct.unpack_from("<I", rec, 16)[0]
    return found


def sample_keys_from_rkdb(path: Path, n_sample: int, seed: int) -> list[str]:
    rng = random.Random(seed)
    with open(path, "rb") as f:
        hdr = f.read(42)
        total = struct.unpack_from("<Q", hdr, 10)[0]
        off = struct.unpack_from("<Q", hdr, 26)[0]
        k = hdr[6]
        step = max(1, total // max(1, n_sample))
        offsets = list(range(0, total, step))[:n_sample]
        while len(offsets) < min(n_sample, total):
            offsets.append(rng.randrange(total))
        keys = []
        for idx in sorted(set(offsets)):
            f.seek(off + idx * 20)
            rec = f.read(20)
            key = int.from_bytes(rec[:16], "little")
            keys.append(cp.decode_u64_key(key, k))
    return sorted(set(keys))


def _direct_dump_sum_awk(dump_argv: list[str], awk_prog: str, label: str) -> tuple[int, int]:
    """Pipe `dump` stdout into `awk` with stderr redirected to a real temp FILE (never PIPE).

    stderr=PIPE deadlocks once a producer writes >64 KiB to stderr: the pipe fills, producer blocks
    on stderr write, consumer blocks on stdout read. A regular file never blocks and preserves
    the full stderr text for error diagnostics.
    """
    import tempfile
    with tempfile.TemporaryFile() as err_f:
        p = subprocess.Popen(dump_argv, stdout=subprocess.PIPE, stderr=err_f)
        try:
            awk = subprocess.run(
                ["awk", awk_prog],
                stdin=p.stdout, capture_output=True, text=True, check=False, timeout=3600,
            )
        finally:
            p.stdout.close()
            p.wait(timeout=300)
        if p.returncode != 0 or awk.returncode != 0:
            err_f.seek(0)
            err_txt = err_f.read().decode("utf-8", errors="replace")
            raise RuntimeError(
                f"{label} direct dump failed: rc={p.returncode} awk_rc={awk.returncode} "
                f"stderr={err_txt[-500:]} awk_err={awk.stderr[-500:]}"
            )
    n, s = [int(x) for x in awk.stdout.split()]
    return n, s


def direct_dump_sum_rk(rk_bin: str, db: Path) -> tuple[int, int]:
    return _direct_dump_sum_awk(
        [rk_bin, "dump", str(db)],
        "!/^#/ && NF>=2 {n+=1; s+=$NF} END {printf \"%d %d\", n, s}",
        "rustkmer dump",
    )


def direct_dump_sum_jf(jf_bin: str, db: Path) -> tuple[int, int]:
    return _direct_dump_sum_awk(
        [jf_bin, "dump", "-c", "-t", "-L", "1", str(db)],
        "NF>=2 {n+=1; s+=$2} END {printf \"%d %d\", n, s}",
        "jellyfish dump",
    )


def extract_rk_timing_from_stderr(stderr_text: str) -> dict | None:
    for line in stderr_text.splitlines():
        if line.startswith("RUSTKMER_TIMING_JSON="):
            return json.loads(line.split("=", 1)[1])
    return None


def run_p19_abba(rk_bin: str, jf_bin: str, inp: Path, work: Path, k: int, threads: int,
                 blocks: int, jf_sizes: list[str], expected_unique: int = 0,
                 expected_total_obs: int = 0, expected_sha256: str = "",
                 reuse_timed: bool = False) -> dict:
    cfg = aligner.load_config()
    cfg["alignment"]["jf_size_grid"] = jf_sizes

    arms = [("rk", "rustkmer", None)] + [(f"jf_{s}", "jellyfish", s) for s in jf_sizes]
    checkpoint_path = work / "timed_checkpoint.json"
    rk_bin_sha = sha256_file(Path(rk_bin))
    expected_keeps = {aid: work / f"keep_{aid}{'.rkdb' if kind == 'rustkmer' else '.jf'}" for aid, kind, _ in arms}

    if reuse_timed and checkpoint_path.exists() and all(p.exists() for p in expected_keeps.values()):
        ck = json.loads(checkpoint_path.read_text())
        if ck.get("rk_binary_sha256") == rk_bin_sha and ck.get("blocks") == blocks and ck.get("jf_sizes") == jf_sizes:
            print("[p19-bench] reusing verified timed checkpoint (skipping timed runs)", flush=True)
            reps = ck["reps"]
            sha_by_arm = {k_: set(v_) for k_, v_ in ck["sha_by_arm"].items()}
            schedule = ck["schedule"]
            first_outputs = expected_keeps
        else:
            reuse_timed = False
    if not reuse_timed or not (checkpoint_path.exists() and all(p.exists() for p in expected_keeps.values())):
        reps = {a[0]: [] for a in arms}
        sha_by_arm = {a[0]: set() for a in arms}
        first_outputs = {}
        schedule = []

    blocks_to_run = 0 if reuse_timed else blocks
    for blk in range(blocks_to_run):
        seq = list(arms) + list(reversed(arms))
        for pos, (aid, kind, s) in enumerate(seq):
            tag = f"b{blk}_p{pos}_{aid}"
            rdir = work / tag
            if rdir.exists():
                shutil.rmtree(rdir)
            rdir.mkdir(parents=True)
            if kind == "rustkmer":
                out = rdir / "out.rkdb"
                argv = aligner.rustkmer_count_argv(rk_bin, [str(inp)], str(out), k, True, threads, extra=["--engine", "countengine"])
                env = dict(os.environ, RUSTKMER_TIMING_JSON="1")
                env.pop("RUSTKMER_INTERNAL_COUNT_STRATEGY", None)
            else:
                out = rdir / "out.jf"
                tpath = str(out) + ".timing"
                argv = aligner.jellyfish_count_argv(cfg, jf_bin, str(inp), str(out), k, True, threads, s, tpath)
                env = dict(os.environ)
                env.pop("RUSTKMER_TIMING_JSON", None)

            r = run_timed(argv, work, tag, env=env, return_stderr=True)
            stderr_txt = r.pop("stderr_full", "")
            rdir_time = work / f"{tag}.time"
            rdir_time.unlink(missing_ok=True)

            if kind == "rustkmer":
                tj = extract_rk_timing_from_stderr(stderr_txt)
                if tj is None:
                    raise RuntimeError(f"missing RUSTKMER_TIMING_JSON in RK run {tag}: {stderr_txt[-500:]}")
                r["count_segment_wall_s"] = tj["count_segment_wall_s"]
                r["count_segment_cpu_s"] = tj.get("count_segment_cpu_s")
                r["total_observations"] = tj.get("total_kmers")
                r["count_segment_cpu_over_wall"] = tj["count_segment_cpu_over_wall"]
                r["spill_bytes"] = tj["spill_bytes"]
                r["serial_write_over_total_wall"] = tj.get("serial_write_over_total_wall")
                r["serial_write_conservative_over_total_wall"] = tj.get("serial_write_conservative_over_total_wall")
                hdr = read_rkdb_header(out)
                r["count_pass"] = r["rc"] == 0 and hdr["magic"] == "RKDB" and hdr["version"] == 2 and hdr["flags"] == 3
                if r["count_pass"]:
                    sha_by_arm[aid].add(sha256_file(out))
            else:
                jf_t = parse_jf_timing(str(out) + ".timing")
                r["jf_segments_s"] = jf_t
                r["count_segment_wall_s"] = jf_t.get("Counting")
                r["count_pass"] = r["rc"] == 0 and Path(str(out)).exists() and "Counting" in jf_t

            reps[aid].append(r)
            schedule.append({"block": blk, "pos": pos, "arm": aid, "wall_s": r["wall_s"], "maxrss_gib": r["maxrss_gib"], "rc": r["rc"]})
            print(f"[p19-bench] {tag}: wall={r['wall_s']:.3f}s rss={r['maxrss_gib']:.3f}GiB count_seg={r.get('count_segment_wall_s')}", flush=True)

            if aid not in first_outputs and r["rc"] == 0:
                keep = work / f"keep_{aid}{'.rkdb' if kind == 'rustkmer' else '.jf'}"
                shutil.move(str(out), str(keep))
                first_outputs[aid] = keep
            shutil.rmtree(rdir, ignore_errors=True)

    if not reuse_timed:
        ck_data = {
            "rk_binary_sha256": rk_bin_sha,
            "blocks": blocks,
            "jf_sizes": jf_sizes,
            "reps": reps,
            "sha_by_arm": {k_: sorted(v_) for k_, v_ in sha_by_arm.items()},
            "schedule": schedule,
        }
        checkpoint_path.write_text(json.dumps(ck_data, indent=2))

    # Summaries and per-rep RK metrics.
    summaries = {}
    for aid, rs in reps.items():
        s = summarize_reps(rs)
        cs_walls = [r["count_segment_wall_s"] for r in rs if r.get("count_segment_wall_s") is not None]
        s["count_segment_wall_median_s"] = round(statistics.median(cs_walls), 4) if cs_walls else None
        if aid == "rk":
            cpu_ratios = [r["count_segment_cpu_over_wall"] for r in rs if r.get("count_segment_cpu_over_wall") is not None]
            spills = [r.get("spill_bytes", 0) for r in rs]
            sfrac = [r["serial_write_over_total_wall"] for r in rs if r.get("serial_write_over_total_wall") is not None]
            cfrac = [r["serial_write_conservative_over_total_wall"] for r in rs if r.get("serial_write_conservative_over_total_wall") is not None]
            s["count_cpu_over_wall_median"] = round(statistics.median(cpu_ratios), 4) if cpu_ratios else None
            s["spill_bytes_max"] = max(spills) if spills else 0
            s["serial_write_over_total_wall_median"] = round(statistics.median(sfrac), 4) if sfrac else None
            s["serial_write_over_total_wall_max"] = round(max(sfrac), 4) if sfrac else None
            s["serial_write_conservative_over_total_wall_median"] = round(statistics.median(cfrac), 4) if cfrac else None
            s["serial_write_conservative_over_total_wall_max"] = round(max(cfrac), 4) if cfrac else None
            s["byte_identical_sha256_across_all_reps"] = (len(sha_by_arm["rk"]) == 1)
            s["output_sha256"] = sorted(sha_by_arm["rk"])
        summaries[aid] = s

    # Best JF fixed-grid arm by median end-to-end wall.
    jf_ids = [aid for aid, kind, _ in arms if kind == "jellyfish"]
    best_jf_id = min(jf_ids, key=lambda aid: summaries[aid]["wall_median_s"])
    jf_best_wall = summaries[best_jf_id]["wall_median_s"]
    jf_best_rss = summaries[best_jf_id]["maxrss_median_gib"]
    jf_best_count_seg = summaries[best_jf_id]["count_segment_wall_median_s"]
    jf_min_grid_count_seg = min(summaries[aid]["count_segment_wall_median_s"] for aid in jf_ids)
    rk_s = summaries["rk"]
    rk_count_wall = rk_s["count_segment_wall_median_s"]

    # count_pass: direct full dump sums + >=2000 sampled keys across every JF arm and RK.
    print("[p19-bench] count_pass: sampling and direct full-dump sums (no histo) ...", flush=True)
    sample_keys = sample_keys_from_rkdb(first_outputs["rk"], 4000, 20261226)
    rk_found = rk_counts_for_keys(first_outputs["rk"], sample_keys)
    print(f"[p19-bench] sampled {len(sample_keys)} keys from .rkdb via seeks; RK binary lookup found {len(rk_found)}", flush=True)
    rk_expected = {k_: rk_found.get(k_, 0) for k_ in sample_keys}
    rk_sample_mism = sum(1 for k_ in sample_keys if rk_found.get(k_, 0) != rk_expected[k_])

    print("[p19-bench] RK direct full dump sum via awk ...", flush=True)
    rn, rs_sum = direct_dump_sum_rk(rk_bin, first_outputs["rk"])
    print(f"[p19-bench] RK dump sum -> distinct={rn}, total_obs={rs_sum}", flush=True)
    jf_direct_sums = {}
    jf_sample_mismatches = {}
    for aid in jf_ids:
        print(f"[p19-bench] JF {aid} direct full dump sum via awk ...", flush=True)
        dn, ds = direct_dump_sum_jf(jf_bin, first_outputs[aid])
        print(f"[p19-bench] JF {aid} dump sum -> distinct={dn}, total_obs={ds}", flush=True)
        jf_direct_sums[aid] = {"distinct": dn, "total_obs": ds, "matches_rk_direct_sum": (dn == rn and ds == rs_sum)}
        print(f"[p19-bench] JF {aid} jellyfish query on {len(sample_keys)} sampled keys ...", flush=True)
        jq = query_jf_batch(jf_bin, str(first_outputs[aid]), sample_keys)
        jf_sample_mismatches[aid] = sum(1 for k_ in sample_keys if jq.get(k_, 0) != rk_expected[k_])

    direct_sum_all_match = all(v["matches_rk_direct_sum"] for v in jf_direct_sums.values())
    sample_all_ok = all(v == 0 for v in jf_sample_mismatches.values())
    constants_ok = (
        (expected_unique == 0 or rn == expected_unique)
        and (expected_total_obs == 0 or rs_sum == expected_total_obs)
    )
    rk_sha_list = sorted(sha_by_arm["rk"])
    sha_golden_ok = (not expected_sha256) or (len(rk_sha_list) == 1 and rk_sha_list[0] == expected_sha256)
    count_pass = bool(direct_sum_all_match and constants_ok and sha_golden_ok and sample_all_ok and len(sample_keys) >= 2000 and rk_s["count_pass_all"])

    gates = {
        "spill_bytes_zero_all_runs": rk_s.get("spill_bytes_max", 0) == 0,
        "count_cpu_over_wall_ge_14": (rk_s.get("count_cpu_over_wall_median") or 0.0) >= (0.7 * threads),
        "count_wall_le_0_8x_jf_count_wall": rk_count_wall <= 0.8 * min(jf_best_count_seg, jf_min_grid_count_seg),
        "end_to_end_wall_le_1_0x_jf_best": rk_s["wall_median_s"] <= jf_best_wall,
        "end_to_end_wall_le_1_05x_transition": rk_s["wall_median_s"] <= 1.05 * jf_best_wall,
        "maxrss_le_1_05x_jf": rk_s["maxrss_median_gib"] <= 1.05 * jf_best_rss,
        "maxrss_le_1_0x_jf_stretch": rk_s["maxrss_median_gib"] <= jf_best_rss,
        "serial_write_le_0_25_strict": (rk_s.get("serial_write_over_total_wall_max") or 1.0) <= 0.25,
        "serial_write_le_0_25_conservative": (rk_s.get("serial_write_conservative_over_total_wall_max") or 1.0) <= 0.25,
        "count_pass_true": count_pass,
    }
    hard_gate_keys = [
        "spill_bytes_zero_all_runs",
        "count_cpu_over_wall_ge_14",
        "count_wall_le_0_8x_jf_count_wall",
        "maxrss_le_1_05x_jf",
        "serial_write_le_0_25_strict",
        "serial_write_le_0_25_conservative",
        "count_pass_true",
    ]
    # End-to-end hard target is <= 1.0x JF best (plan hard target; transition <=1.05x also reported).
    hard_gate_keys.append("end_to_end_wall_le_1_0x_jf_best")
    hard_pass = all(gates[k_] for k_ in hard_gate_keys)

    # Cleanup kept outputs after sha & sample queries (sha of first_output recorded above via sha_by_arm).
    # Keep checkpoint sample files only when not reusing? Always clean large kept outputs to save disk.
    for p in first_outputs.values():
        Path(p).unlink(missing_ok=True)

    return {
        "arms": summaries,
        "best_jf_arm": best_jf_id,
        "best_jf_wall_median_s": jf_best_wall,
        "best_jf_maxrss_median_gib": jf_best_rss,
        "best_jf_count_segment_median_s": jf_best_count_seg,
        "jf_min_grid_count_segment_median_s": jf_min_grid_count_seg,
        "gates": gates,
        "hard_gate_all_pass": bool(hard_pass),
        "ratios_vs_best_jf": {
            "end_to_end_wall_median": round(rk_s["wall_median_s"] / jf_best_wall, 4),
            "maxrss_median": round(rk_s["maxrss_median_gib"] / jf_best_rss, 4),
            "count_segment_wall_median_vs_best_jf": round(rk_count_wall / jf_best_count_seg, 4) if rk_count_wall else None,
            "count_segment_wall_median_vs_min_grid_jf": round(rk_count_wall / jf_min_grid_count_seg, 4) if rk_count_wall else None,
        },
        "count_pass_evidence": {
            "direct_dump_distinct_rk": rn,
            "direct_dump_total_obs_rk": rs_sum,
            "jf_direct_dump_sums": jf_direct_sums,
            "sampled_keys_checked": len(sample_keys),
            "jf_query_mismatches_per_arm": jf_sample_mismatches,
            "count_pass_method": "direct full dump sums (awk, no histo) + 4000 deterministic sampled keys verified via jellyfish query and .rkdb lookup",
            "known_audit_constants_match": constants_ok,
            "matches_p15_golden_sha256": sha_golden_ok,
            "rk_output_sha256_all_reps": rk_sha_list,
        },
        "raw_runs": {aid: [{k_: val for k_, val in r.items() if k_ != "stderr_full"} for r in rs] for aid, rs in reps.items()},
        "schedule": schedule,
    }


def run_gz_comparison(rk_bin: str, jf_bin: str, gz_path: Path, work: Path, k: int, threads: int, n_blocks: int = 2) -> dict:
    cfg = aligner.load_config()
    s_size = cfg["alignment"]["jf_size_grid"][-1]  # 320M
    reps = {"rk_gz": [], "jf_gz_generator": [], "jf_gz_pipe": []}
    for blk in range(n_blocks):
        order = [("rk_gz", "rk_gz"), ("jf_gz_generator", "gen"), ("jf_gz_pipe", "pipe"),
                 ("jf_gz_pipe", "pipe"), ("jf_gz_generator", "gen"), ("rk_gz", "rk_gz")]
        for pos, (key, variant) in enumerate(order):
            rdir = work / f"gz_b{blk}_p{pos}_{key}"
            if rdir.exists():
                shutil.rmtree(rdir)
            rdir.mkdir(parents=True)
            if key == "rk_gz":
                out = rdir / "out.rkdb"
                argv = aligner.rustkmer_count_argv(rk_bin, [str(gz_path)], str(out), k, True, threads, extra=["--engine", "countengine"])
            elif variant == "gen":
                out = rdir / "out.jf"
                tpath = str(out) + ".timing"
                gen = str(rdir / "gen.txt")
                aligner.write_jf_generator_file(cfg, str(gz_path), gen)
                argv = aligner.jellyfish_count_argv(cfg, jf_bin, str(gz_path), str(out), k, True, threads, s_size, tpath, gen)
            else:
                out = rdir / "out.jf"
                tpath = str(out) + ".timing"
                argv = aligner.jellyfish_pipe_argv(cfg, jf_bin, str(gz_path), str(out), k, True, threads, s_size, tpath)
            r = run_timed(argv, work, f"gz_{blk}_{pos}_{key}", return_stderr=True)
            stderr_txt = r.pop("stderr_full", "")
            r["count_pass"] = r["rc"] == 0 and Path(str(out)).exists()
            if key == "rk_gz" and r["count_pass"]:
                tj = extract_rk_timing_from_stderr(stderr_txt)
                if tj:
                    r["count_segment_wall_s"] = tj["count_segment_wall_s"]
            elif r["count_pass"]:
                jf_t = parse_jf_timing(str(out) + ".timing")
                if jf_t:
                    r["count_segment_wall_s"] = jf_t.get("Counting")
            reps[key].append(r)
            shutil.rmtree(rdir, ignore_errors=True)
            print(f"[p19-gz] b{blk} {key} ({variant}): wall={r['wall_s']:.3f}s rss={r['maxrss_gib']:.3f}GiB rc={r['rc']}", flush=True)
    # Clean .time files
    for tf in work.glob("gz_*.time"):
        tf.unlink(missing_ok=True)

    sums = {k_: summarize_reps(rs) for k_, rs in reps.items()}
    jf_best_wall = min(sums["jf_gz_generator"]["wall_median_s"], sums["jf_gz_pipe"]["wall_median_s"])
    jf_best_rss = min(sums["jf_gz_generator"]["maxrss_median_gib"], sums["jf_gz_pipe"]["maxrss_median_gib"])
    return {
        "note": "Compressed .fq.gz end-to-end collection (decompression included in timed command). Ratios recorded only in P19 (hard <=1.05x gate in P20/P22 per plan).",
        "jf_size_used": s_size,
        "arms": sums,
        "jf_best_of_generator_and_pipe_wall_median_s": jf_best_wall,
        "rk_over_jf_best_wall_ratio": round(sums["rk_gz"]["wall_median_s"] / jf_best_wall, 4),
        "rk_over_jf_best_maxrss_ratio": round(sums["rk_gz"]["maxrss_median_gib"] / jf_best_rss, 4),
    }


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--rk-bin", default="./target/release/rustkmer")
    ap.add_argument("--jf-bin", default="/home/forrest/.local/bin/jellyfish")
    ap.add_argument("--input", default="/home/forrest/.hermes/profiles/coder/cache/scratch/fresh_bench_03db7ec/crr_4m_r1.plain.fq")
    ap.add_argument("--include-gz", default="", help="Optional .fq.gz file for compressed ratio collection")
    ap.add_argument("--expected-unique", type=int, default=261_863_892, help="Known exact distinct for default Benchmark B (0 disables)")
    ap.add_argument("--expected-total-obs", type=int, default=479_271_168, help="Known exact total observations for default Benchmark B (0 disables)")
    ap.add_argument("--expected-rkdb-sha256", default="4e7611a2bfc81d9f88de64633b49ef7714793c035293d1fd3ca80efbee125a93")
    ap.add_argument("--reuse-timed", action="store_true", help="Reuse verified timed_checkpoint.json if binary sha and params match")
    ap.add_argument("--work-dir", default="/tmp/p19_abba_formal_work")
    ap.add_argument("--out", default="scripts/bench/baselines/benchmark_p19_n5.json")
    ap.add_argument("--blocks", type=int, default=3)
    ap.add_argument("--threads", type=int, default=20)
    ap.add_argument("--k", type=int, default=31)
    ap.add_argument("--jf-sizes", default="80M,160M,320M")
    args = ap.parse_args()

    work = Path(args.work_dir).resolve()
    work.mkdir(parents=True, exist_ok=True)
    rk_bin = str(Path(args.rk_bin).resolve())
    jf_bin = str(Path(args.jf_bin).resolve())
    inp = Path(args.input).resolve()
    jf_sizes = [s.strip() for s in args.jf_sizes.split(",") if s.strip()]

    abba = run_p19_abba(rk_bin, jf_bin, inp, work, args.k, args.threads, args.blocks, jf_sizes,
                        args.expected_unique, args.expected_total_obs, args.expected_rkdb_sha256,
                        args.reuse_timed)

    gz_section = None
    if args.include_gz:
        gz_path = Path(args.include_gz).resolve()
        gz_section = run_gz_comparison(rk_bin, jf_bin, gz_path, work / "gz_work", args.k, args.threads)
        gz_section["input"] = {"path": str(gz_path), "bytes": gz_path.stat().st_size, "sha256": sha256_file(gz_path)}

    for tf in work.glob("*.time"):
        tf.unlink(missing_ok=True)

    report = {
        "benchmark": "benchmark_p19_n5",
        "date": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "worktree_head": subprocess.run(["git", "rev-parse", "HEAD"], capture_output=True, text=True).stdout.strip(),
        "rk_binary": {"path": rk_bin, "sha256": sha256_file(Path(rk_bin)), "version": subprocess.run([rk_bin, "--version"], capture_output=True, text=True).stdout.strip()},
        "jellyfish_binary": {"path": jf_bin, "version": subprocess.run([jf_bin, "--version"], capture_output=True, text=True).stdout.strip()},
        "input": {"path": str(inp), "bytes": inp.stat().st_size, "sha256": sha256_file(inp), "k": args.k, "canonical": True, "threads": args.threads},
        "hardware": {"machine": platform.machine(), "release": platform.release(), "cpu_count": os.cpu_count()},
        **abba,
        "compressed_gz": gz_section,
    }
    out_path = Path(args.out)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n")
    print(json.dumps({"out": str(out_path), "hard_gate_all_pass": report["hard_gate_all_pass"], "gates": report["gates"], "ratios": report["ratios_vs_best_jf"]}, indent=2))
    if not report["hard_gate_all_pass"]:
        raise SystemExit(2)


if __name__ == "__main__":
    main()
