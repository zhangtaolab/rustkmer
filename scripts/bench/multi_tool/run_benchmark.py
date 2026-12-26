#!/usr/bin/env python3
"""Multi-tool fair benchmark runner with ABBA interleaving and count_pass admission.

Can run natively (`--mode native`, uses binaries in PATH or explicit `--rk-bin`, `--jf-bin`) or
re-exec itself inside the pinned container image (`--docker-image <tag>`): mounts the input files'
parent directories read-only, mounts the repo's `scripts/` (for this script) read-only, and a
writable work dir, then executes the same script inside the container.

For JF it evaluates every `-s` value in the pinned grid (`80M,160M,320M`) and reports the best
fixed-grid arm by median wall. On compressed inputs it measures JF both with `-g` external
generator and with `decompressor | jellyfish ... /dev/stdin` pipeline and selects JF's best.
"""
from __future__ import annotations

import argparse
import json
import os
import platform
import re
import shlex
import shutil
import statistics
import subprocess
import threading
import time
from pathlib import Path

if __package__ in (None, ""):
    import sys
    sys.path.insert(0, str(Path(__file__).resolve().parents[3]))
    from scripts.bench.multi_tool import aligner, count_pass as cp
else:
    from . import aligner, count_pass as cp


def parse_gnu_time(path: Path) -> dict:
    txt = path.read_text() if path.exists() else ""
    def grab(pattern: str, cast=float):
        m = re.search(pattern, txt)
        return cast(m.group(1)) if m else None
    rss_kib = grab(r"Maximum resident set size \(kbytes\):\s+(\d+)", int)
    user_s = grab(r"User time \(seconds\):\s+([\d.]+)")
    sys_s = grab(r"System time \(seconds\):\s+([\d.]+)")
    return {"maxrss_kib": rss_kib, "user_s": user_s, "sys_s": sys_s}


def _proc_rss_kib(pid: int) -> int:
    try:
        with open(f"/proc/{pid}/status") as f:
            for line in f:
                if line.startswith("VmRSS:"):
                    return int(line.split()[1])
    except (OSError, ValueError, IndexError):
        return 0
    return 0


def _children_map() -> dict[int, list[int]]:
    m: dict[int, list[int]] = {}
    try:
        entries = os.listdir("/proc")
    except OSError:
        return m
    for e in entries:
        if not e.isdigit():
            continue
        try:
            with open(f"/proc/{e}/stat") as f:
                txt = f.read()
            rparen = txt.rfind(")")
            fields = txt[rparen + 2:].split()
            ppid = int(fields[1])
            m.setdefault(ppid, []).append(int(e))
        except (OSError, ValueError, IndexError):
            continue
    return m


def _tree_rss_kib(root_pid: int) -> int:
    cmap = _children_map()
    stack = [root_pid]
    seen = set()
    total = 0
    while stack:
        pid = stack.pop()
        if pid in seen:
            continue
        seen.add(pid)
        total += _proc_rss_kib(pid)
        stack.extend(cmap.get(pid, ()))
    return total


class TreeRssSampler:
    """Samples sum of VmRSS over a process and all its descendants every `interval_s` seconds."""

    def __init__(self, interval_s: float = 0.02):
        self.interval_s = interval_s
        self.peak_kib = 0
        self._stop = threading.Event()
        self._thread: threading.Thread | None = None
        self._pid: int | None = None

    def _loop(self):
        while not self._stop.is_set():
            if self._pid is not None:
                rss = _tree_rss_kib(self._pid)
                if rss > self.peak_kib:
                    self.peak_kib = rss
            self._stop.wait(self.interval_s)

    def __enter__(self):
        self._stop.clear()
        self._thread = threading.Thread(target=self._loop, daemon=True)
        self._thread.start()
        return self

    def __exit__(self, *exc):
        self._stop.set()
        if self._thread is not None:
            self._thread.join(timeout=2.0)


def run_timed(argv: list[str], work: Path, label: str, timeout_s: int = 3600,
              env: dict | None = None, return_stderr: bool = False) -> dict:
    tf = work / f"{label}.time"
    sampler = TreeRssSampler()
    t0 = time.perf_counter()
    with sampler:
        sampler._pid = None
        proc = subprocess.Popen(["/usr/bin/time", "-v", "-o", str(tf), *argv],
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env)
        sampler._pid = proc.pid
        out, err = proc.communicate(timeout=timeout_s)
    wall = time.perf_counter() - t0
    info = parse_gnu_time(tf)
    tree_peak = sampler.peak_kib
    gnu_rss = info.get("maxrss_kib") or 0
    maxrss_kib = max(gnu_rss, tree_peak)
    user_s = info.get("user_s") or 0.0
    sys_s = info.get("sys_s") or 0.0
    cpu_s = user_s + sys_s
    out_info = {
        "argv": argv,
        "rc": proc.returncode,
        "wall_s": round(wall, 4),
        "user_s": user_s,
        "sys_s": sys_s,
        "cpu_over_wall": round(cpu_s / wall, 3) if wall > 0 else 0.0,
        "maxrss_kib": maxrss_kib,
        "maxrss_gib": round(maxrss_kib / 1048576.0, 4),
        "maxrss_source": "max(gnu_time_maxrss, tree_sum_vmrss_sampler_20ms)",
        "stderr_tail": err[-600:] if proc.returncode != 0 else "",
        "stdout_tail": out[-300:] if proc.returncode != 0 else "",
    }
    if return_stderr:
        out_info["stderr_full"] = err
    return out_info


def summarize_reps(reps: list[dict]) -> dict:
    walls = [r["wall_s"] for r in reps]
    rss = [r["maxrss_gib"] for r in reps]
    cpu_ratios = [r["cpu_over_wall"] for r in reps]
    return {
        "n": len(reps),
        "wall_median_s": round(statistics.median(walls), 4) if walls else None,
        "wall_min_s": round(min(walls), 4) if walls else None,
        "wall_max_s": round(max(walls), 4) if walls else None,
        "wall_all_s": walls,
        "maxrss_median_gib": round(statistics.median(rss), 4) if rss else None,
        "maxrss_all_gib": rss,
        "cpu_over_wall_median": round(statistics.median(cpu_ratios), 3) if cpu_ratios else None,
        "count_pass_all": all(r.get("count_pass", False) for r in reps),
    }


def run_inside_container(args, cfg: dict) -> int:
    image = args.docker_image
    work = Path(args.work_dir).resolve()
    work.mkdir(parents=True, exist_ok=True)
    # Collect paths mounted read-only into container at identical absolute path (identity mounts
    # preserve path strings in argv and avoid path-rewrite bugs).
    script_root = str(Path(__file__).resolve().parents[3])
    if not args.rk_bin:
        args.rk_bin = str(Path(script_root) / "target/release/rustkmer")
    mount_dirs = {str(work), script_root}
    for inp in args.inputs:
        mount_dirs.add(str(Path(inp).resolve().parent))
    rk_bin = str(Path(args.rk_bin).resolve()) if args.rk_bin else ""
    ro_dirs = {script_root}
    for inp in args.inputs:
        ro_dirs.add(str(Path(inp).resolve().parent))
    if rk_bin and Path(rk_bin).exists():
        mount_dirs.add(str(Path(rk_bin).parent))
        if str(Path(rk_bin).parent) != str(work):
            ro_dirs.add(str(Path(rk_bin).parent))

    container_result = work / "container_result.json"
    container_result.unlink(missing_ok=True)
    cmd = ["docker", "run", "--rm", "--platform", f"linux/{args.platform}" if args.platform else f"linux/{docker_arch()}",
           "--name", f"rk-multitool-{os.getpid()}"]
    for d in sorted(mount_dirs):
        ro = ":ro" if d in ro_dirs else ""
        cmd += ["-v", f"{d}:{d}{ro}"]
    cmd += ["-w", str(work), "-e", "MULTI_TOOL_IN_CONTAINER=1", "-e", f"MULTI_TOOL_IMAGE_NAME={image}",
            image, "python3", "-B",
            f"{script_root}/scripts/bench/multi_tool/run_benchmark.py"]
    fwd = build_passthrough_args(args, rk_bin, str(container_result))
    cmd += fwd
    print("[multi_tool] launching pinned container benchmark (image=" + image + ") ...", flush=True)
    p = subprocess.run(cmd)
    if p.returncode == 0:
        if not container_result.exists():
            print("[multi_tool] container exited 0 but result file missing", flush=True)
            return 3
        Path(args.out).resolve().parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(container_result, Path(args.out).resolve())
        print(f"[multi_tool] copied container result to {Path(args.out).resolve()}", flush=True)
    return p.returncode


def docker_arch() -> str:
    m = platform.machine()
    return "arm64" if m in ("arm64", "aarch64") else "amd64"


def build_passthrough_args(args, rk_bin: str, container_out: str) -> list[str]:
    out = [
        "--config", str(Path(script_root_dir()) / "scripts/bench/multi_tool/config.json"),
        "--work-dir", str(Path(args.work_dir).resolve()),
        "--out", container_out,
        "--k", str(args.k),
        "--threads", str(args.threads),
        "--blocks", str(args.blocks),
        "--tools", args.tools,
        "--count-pass-mode", args.count_pass_mode,
        "--mode", "container",
    ]
    out += (["--canonical"] if args.canonical else ["--no-canonical"])
    for inp in args.inputs:
        out += ["--input", str(Path(inp).resolve())]
    if rk_bin:
        out += ["--rk-bin", rk_bin]
    if args.jf_sizes:
        out += ["--jf-sizes", args.jf_sizes]
    if args.label:
        out += ["--label", args.label]
    if args.max_oracle_windows:
        out += ["--max-oracle-windows", str(args.max_oracle_windows)]
    if args.expected_distinct:
        out += ["--expected-distinct", str(args.expected_distinct)]
    if args.expected_total_obs:
        out += ["--expected-total-obs", str(args.expected_total_obs)]
    return out


def script_root_dir() -> str:
    return str(Path(__file__).resolve().parents[3])


def parse_jf_timing(path: str) -> dict:
    out = {}
    p = Path(path)
    if p.exists():
        for line in p.read_text().splitlines():
            parts = line.split()
            if len(parts) >= 2:
                try:
                    out[parts[0]] = float(parts[1])
                except ValueError:
                    pass
    return out


def extract_full_counts(cfg: dict, meta: dict, work: Path, tag: str, args) -> dict[str, int]:
    kind = meta["kind"]
    if kind == "rkdb":
        return dict(cp.iter_rkdb(meta["out"]))
    if kind in ("jf_plain", "jf_generator", "jf_pipe"):
        jf = args.jf_bin or "jellyfish"
        p = subprocess.run([jf, *cfg["alignment"]["jf_dump_args"], meta["out"]], capture_output=True, text=True, check=True, timeout=3600)
        return cp.parse_jf_dump_text(p.stdout)
    if kind == "kmc":
        dump_p = str(work / f"{tag}_kmc_dump.txt")
        subprocess.run(aligner.kmc_dump_argv(cfg, args.kmc_tools_bin or "kmc_tools", meta["prefix"], dump_p),
                       capture_output=True, text=True, check=True, timeout=3600)
        out = {}
        with open(dump_p) as f:
            for line in f:
                parts = line.split()
                if len(parts) >= 2:
                    out[parts[0]] = int(parts[-1])
        Path(dump_p).unlink(missing_ok=True)
        return out
    if kind == "meryl":
        p = subprocess.run(aligner.meryl_print_argv(cfg, args.meryl_bin or "meryl", meta["out_dir"]),
                           capture_output=True, text=True, check=True, timeout=3600)
        out = {}
        for line in p.stdout.splitlines():
            parts = line.split()
            if len(parts) >= 2:
                out[parts[0]] = int(parts[-1])
        if args.canonical:
            out = cp.normalize_canon_dict(out)
        return out
    raise ValueError(f"unknown extract kind: {kind}")


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--config", default=str(Path(__file__).resolve().parent / "config.json"))
    ap.add_argument("--input", action="append", dest="inputs", required=True)
    ap.add_argument("--work-dir", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--k", type=int, default=31)
    ap.add_argument("--threads", type=int, default=20)
    ap.add_argument("--canonical", dest="canonical", action="store_true", default=True)
    ap.add_argument("--no-canonical", dest="canonical", action="store_false")
    ap.add_argument("--tools", default="jellyfish,kmc,meryl,rustkmer")
    ap.add_argument("--jf-sizes", default="")
    ap.add_argument("--blocks", type=int, default=3, help="ABBA blocks: each arm runs 2*blocks times")
    ap.add_argument("--count-pass-mode", choices=["stream", "full"], default="stream")
    ap.add_argument("--expected-distinct", type=int, default=0, help="Optional known exact distinct (>0 asserts); 0 uses cross-tool + oracle equality")
    ap.add_argument("--expected-total-obs", type=int, default=0, help="Optional known exact total observations (>0 asserts)")
    ap.add_argument("--max-oracle-windows", type=int, default=50_000_000)
    ap.add_argument("--label", default="")
    ap.add_argument("--mode", default="native")
    ap.add_argument("--docker-image", default="")
    ap.add_argument("--platform", default="")
    ap.add_argument("--rk-bin", default="")
    ap.add_argument("--jf-bin", default="")
    ap.add_argument("--kmc-bin", default="")
    ap.add_argument("--kmc-tools-bin", default="")
    ap.add_argument("--meryl-bin", default="")
    args = ap.parse_args()

    cfg = aligner.load_config(args.config)
    if args.jf_sizes:
        cfg["alignment"]["jf_size_grid"] = [s.strip() for s in args.jf_sizes.split(",") if s.strip()]

    if args.docker_image and not os.environ.get("MULTI_TOOL_IN_CONTAINER"):
        return run_inside_container(args, cfg)

    work = Path(args.work_dir).resolve()
    work.mkdir(parents=True, exist_ok=True)
    inputs = [str(Path(p).resolve()) for p in args.inputs]

    # Enumerate arms. JF gets every fixed-grid size; on compressed input also compare generator vs pipe.
    arm_specs = []  # list of (arm_key, display_name, kind, s_size, jf_variant)
    tools = set(t for t in args.tools.split(",") if t)
    if "jellyfish" in tools:
        for s in cfg["alignment"]["jf_size_grid"]:
            arm_specs.append((f"jellyfish|{s}|generator", f"jellyfish@{s}:generator", "jellyfish", s, "generator"))
            if aligner.is_compressed(inputs[0]):
                arm_specs.append((f"jellyfish|{s}|pipe", f"jellyfish@{s}:pipe", "jellyfish", s, "pipe"))
    if "kmc" in tools:
        arm_specs.append(("kmc||", "kmc", "kmc", None, ""))
    if "meryl" in tools:
        arm_specs.append(("meryl||", "meryl", "meryl", None, ""))
    if "rustkmer" in tools:
        arm_specs.append(("rustkmer||", "rustkmer", "rustkmer", None, ""))

    # Fail fast if a requested tool binary is missing or not executable (never burn a run block on rc=127).
    rk_exe = args.rk_bin or "rustkmer"
    if "rustkmer" in tools:
        rk_found = shutil.which(rk_exe) or (rk_exe if Path(rk_exe).is_file() and os.access(rk_exe, os.X_OK) else None)
        if not rk_found:
            raise FileNotFoundError(f"rustkmer binary not found/executable: {rk_exe!r} (pass --rk-bin)")
        args.rk_bin = rk_found

    print(f"[multi_tool] {len(arm_specs)} arms, blocks={args.blocks} (n={2*args.blocks} per arm)", flush=True)

    reps_by_arm: dict[str, list[dict]] = {spec[1]: [] for spec in arm_specs}
    sample_meta_by_arm: dict[str, dict] = {}
    schedule = []

    for blk in range(args.blocks):
        # Symmetric interleaving A..Z Z..A so adjacent drift cancels and every arm runs 2*blocks times.
        seq = list(arm_specs) + list(reversed(arm_specs))
        for pos, spec in enumerate(seq):
            arm_key, disp, kind, s_size, jf_variant = spec
            rep_idx = len(reps_by_arm[disp])
            tag = f"blk{blk}_pos{pos}_{re.sub(r'[^A-Za-z0-9_.-]', '_', disp)}"
            rep_dir = work / tag
            rep_dir.mkdir(parents=True, exist_ok=True)

            # Build command
            if kind == "jellyfish":
                jf_bin = args.jf_bin or "jellyfish"
                inp = inputs[0]
                out = str(rep_dir / "out.jf")
                tpath = out + ".timing"
                if not aligner.is_compressed(inp):
                    argv = aligner.jellyfish_count_argv(cfg, jf_bin, inp, out, args.k, args.canonical, args.threads, s_size, tpath)
                elif jf_variant == "pipe":
                    argv = aligner.jellyfish_pipe_argv(cfg, jf_bin, inp, out, args.k, args.canonical, args.threads, s_size, tpath)
                else:
                    gen = str(rep_dir / "gen.txt")
                    aligner.write_jf_generator_file(cfg, inp, gen)
                    argv = aligner.jellyfish_count_argv(cfg, jf_bin, inp, out, args.k, args.canonical, args.threads, s_size, tpath, gen)
                meta = {"kind": "jf_generator" if jf_variant == "generator" else "jf_pipe", "out": out, "timing": tpath}
            elif kind == "kmc":
                prefix = str(rep_dir / "kmc_db")
                tmpd = rep_dir / "kmc_tmp"
                tmpd.mkdir(exist_ok=True)
                argv = aligner.kmc_count_argv(cfg, args.kmc_bin or "kmc", inputs[0], prefix, args.k, args.canonical, args.threads, str(tmpd))
                meta = {"kind": "kmc", "prefix": prefix}
            elif kind == "meryl":
                odir = str(rep_dir / "meryl_db")
                argv = aligner.meryl_count_argv(cfg, args.meryl_bin or "meryl", inputs[0], odir, args.k, args.canonical, args.threads)
                meta = {"kind": "meryl", "out_dir": odir}
            elif kind == "rustkmer":
                out = str(rep_dir / "out.rkdb")
                argv = aligner.rustkmer_count_argv(args.rk_bin, inputs, out, args.k, args.canonical, args.threads)
                meta = {"kind": "rkdb", "out": out}
            else:
                raise ValueError(kind)

            r = run_timed(argv, work, tag)
            jf_t = parse_jf_timing(meta["timing"]) if meta.get("timing") else {}
            if jf_t:
                r["jf_segments_s"] = jf_t
                r["count_segment_wall_s"] = jf_t.get("Counting")
            if kind == "rustkmer" and Path(meta["out"]).exists():
                import struct as _st
                with open(meta["out"], "rb") as hf:
                    hdr = hf.read(42)
                r["rkdb_total_kmers"] = _st.unpack_from("<Q", hdr, 10)[0]
                r["count_pass"] = r["rc"] == 0 and hdr[:4] == b"RKDB"
            elif kind == "kmc":
                r["count_pass"] = r["rc"] == 0 and Path(meta["prefix"] + ".kmc_pre").exists()
            elif kind == "meryl":
                r["count_pass"] = r["rc"] == 0 and Path(meta["out_dir"]).exists()
            else:
                r["count_pass"] = r["rc"] == 0 and Path(meta.get("out", "")).exists()

            # First rep of each arm gets full count_pass verification; subsequent reps fast-checked and cleaned.
            if rep_idx == 0 and r["rc"] == 0:
                sample_meta_by_arm[disp] = meta
                print(f"[multi_tool] validating counts for arm {disp} ...", flush=True)
            else:
                # Remove bulky outputs immediately to keep disk bounded.
                shutil.rmtree(rep_dir, ignore_errors=True)

            reps_by_arm[disp].append(r)
            schedule.append({"block": blk, "pos": pos, "arm": disp, "wall_s": r["wall_s"], "maxrss_gib": r["maxrss_gib"], "rc": r["rc"]})
            print(f"[multi_tool] {tag}: wall={r['wall_s']:.3f}s rss={r['maxrss_gib']:.3f}GiB rc={r['rc']}", flush=True)

    # count_pass admission across arms (run after all timed reps to avoid post-dump IO cache effects).
    count_pass_report = None
    if args.count_pass_mode == "stream":
        # Direct full-dump line counts and count sums via awk (O(sample) RAM) + >=2000 sampled keys.
        rk_meta = sample_meta_by_arm.get("rustkmer")
        ref_db = rk_meta["out"] if rk_meta else None
        if ref_db and Path(ref_db).exists():
            sample_expected = cp.sample_keys_seek_rkdb(ref_db, n_sample=max(4000, cfg["alignment"]["count_pass_sample_keys"]))
        else:
            raise ValueError("stream count_pass requires rustkmer arm in --tools for reference sample (or pass --tools including rustkmer)")

        # Cross-check sample_expected via JF query on first JF arm (independent of RK lookup).
        first_jf_meta = next((m for d, m in sample_meta_by_arm.items() if m["kind"].startswith("jf")), None)
        jf_query_sample_mismatches = None
        if first_jf_meta is not None:
            jf_bin = args.jf_bin or "jellyfish"
            skeys = sorted(sample_expected.keys())
            jf_got: dict[str, int] = {}
            for i in range(0, len(skeys), 2000):
                sub = skeys[i:i + 2000]
                qp = subprocess.run([jf_bin, "query", first_jf_meta["out"], *sub], capture_output=True, text=True, check=True, timeout=600)
                for ln in qp.stdout.splitlines():
                    parts = ln.split()
                    if len(parts) >= 2:
                        jf_got[cp.canonical(parts[0])] = int(parts[1])
            jf_query_sample_mismatches = sum(1 for k_, v_ in sample_expected.items() if jf_got.get(k_, 0) != v_)

        # Deterministic absent probes of length k (verify absent in reference via RK dict sample later or JF query).
        k_len = args.k
        cand_absent = []
        v = 987654321
        for i in range(200):
            v = (v * 1103515245 + 12345) & 0x7FFFFFFF
            s = []
            x = v * (i + 1) + 13
            for _ in range(k_len):
                s.append("ACGT"[x & 3])
                x >>= 2
            cand_absent.append("".join(s))
        # Verify candidate absent probes against RK full binary dump via JF/RK lookup: filter using JF query on first JF or RK .rkdb scan.
        absent_probes: list[str] = []
        absent_canon_set: set[str] = set()
        # Check candidates absent via direct .rkdb binary search (sorted records -> O(log N) seeks).
        probe_db = ref_db or (first_meta.get("out") if first_meta["kind"] == "rkdb" else None)
        if probe_db:
            with open(probe_db, "rb") as f:
                hdr = f.read(42)
                import struct as _st
                total_r = _st.unpack_from("<Q", hdr, 10)[0]
                off_r = _st.unpack_from("<Q", hdr, 26)[0]
                kk = hdr[6]
                import bisect as _bs
                # For <= 60 bp probes encoded in u64: build u64 from string (high bits first base).
                bmap = {"A": 0, "C": 1, "G": 2, "T": 3}
                for cand in cand_absent:
                    ck = cp.canonical(cand)
                    iv = 0
                    for ch in ck:
                        iv = (iv << 2) | bmap[ch]
                    lo, hi = 0, total_r
                    while lo < hi:
                        mid = (lo + hi) // 2
                        f.seek(off_r + mid * 20)
                        mk = int.from_bytes(f.read(16), "little")
                        if mk < iv:
                            lo = mid + 1
                        else:
                            hi = mid
                    present = False
                    if lo < total_r:
                        f.seek(off_r + lo * 20)
                        present = int.from_bytes(f.read(16), "little") == iv
                    if not present and len(absent_probes) < 64:
                        absent_probes.append(cand)
                        absent_canon_set.add(ck)
        want_raw, sample_exp_clean, absent_canon_clean = cp.build_canon_want_and_expected(sample_expected, absent_probes)
        sample_file = str(work / "count_pass_sample_keys.txt")
        Path(sample_file).write_text("\n".join(want_raw) + "\n")

        tools_stream_res = {}
        for disp, meta in sorted(sample_meta_by_arm.items()):
            kind = meta["kind"]
            if kind == "rkdb":
                dump_argv = [args.rk_bin, "dump", meta["out"]]
            elif kind.startswith("jf"):
                dump_argv = [args.jf_bin or "jellyfish", *cfg["alignment"]["jf_dump_args"], meta["out"]]
            elif kind == "kmc":
                # kmc_tools writes to file; dump to a temp file in work and pass to awk via file arg.
                pass
            elif kind == "meryl":
                dump_argv = aligner.meryl_print_argv(cfg, args.meryl_bin or "meryl", meta["out_dir"])

            found_f = str(work / f"found_{disp.replace('@', '_').replace(':', '_')}.txt")
            if kind == "kmc":
                dump_txt = str(work / f"kmc_dump_{disp.replace('@', '_')}.txt")
                subprocess.run(aligner.kmc_dump_argv(cfg, args.kmc_tools_bin or "kmc_tools", meta["prefix"], dump_txt), check=True, capture_output=True, text=True, timeout=3600)
                res = cp.validate_dump_stream_against_expected(
                    ["cat", dump_txt], sample_file, found_f, sample_exp_clean, absent_canon_clean,
                    args.expected_distinct or None, args.expected_total_obs or None, disp
                )
                Path(dump_txt).unlink(missing_ok=True)
            else:
                res = cp.validate_dump_stream_against_expected(
                    dump_argv, sample_file, found_f, sample_exp_clean, absent_canon_clean,
                    args.expected_distinct or None, args.expected_total_obs or None, disp
                )
            Path(found_f).unlink(missing_ok=True)
            tools_stream_res[disp] = res
            print(f"[multi_tool] stream count_pass {disp}: distinct={res['distinct_from_full_dump_line_count']} total_obs={res['total_observations_from_full_dump_sum']} pass={res['count_pass']}", flush=True)

        all_stream_ok = all(r["count_pass"] for r in tools_stream_res.values())
        count_pass_report = {
            "mode": "stream_direct_dump",
            "count_pass": bool(all_stream_ok),
            "jf_query_sample_mismatches": jf_query_sample_mismatches,
            "tools": tools_stream_res,
            "note": "Every tool's distinct = exact line count of its full native dump; total_observations = direct awk sum over every dumped count (never JF histo); sampled keys (>=2000) verified per tool with both k and rc(k) candidates so meryl ACTG canonical representatives compare on equal footing.",
        }
        if jf_query_sample_mismatches is not None and jf_query_sample_mismatches != 0:
            count_pass_report["count_pass"] = False
    else:
        oracle = cp.oracle_counter(inputs, args.k, args.canonical, max_windows=args.max_oracle_windows)
        tool_dicts = {}
        for disp, meta in sample_meta_by_arm.items():
            print(f"[multi_tool] dumping {disp} for full count_pass ...", flush=True)
            tool_dicts[disp] = extract_full_counts(cfg, meta, work, f"cp_{disp.replace('@', '_')}", args)
        count_pass_report = cp.verify_full_against_oracle(
            oracle, tool_dicts,
            sample_n=cfg["alignment"]["count_pass_sample_keys"],
            top_n=cfg["alignment"]["count_pass_top_keys"],
            absent_n=cfg["alignment"]["count_pass_absent_probes"],
            seed=cfg["alignment"]["count_pass_seed"],
        )

    # Cleanup remaining first-rep validation dirs after dump verification.
    for disp, meta in sample_meta_by_arm.items():
        parent = Path(meta.get("out") or meta.get("out_dir") or meta["prefix"]).parent
        shutil.rmtree(parent, ignore_errors=True)

    summaries = {disp: summarize_reps(rs) for disp, rs in reps_by_arm.items()}
    if count_pass_report:
        for disp in summaries:
            matched = count_pass_report["tools"].get(disp)
            summaries[disp]["count_pass"] = bool(matched["count_pass"]) if matched else False
            if matched:
                summaries[disp]["count_pass_detail"] = matched
    all_rc_zero = all(r["rc"] == 0 for rs in reps_by_arm.values() for r in rs)
    overall_count_pass = bool(count_pass_report and count_pass_report["count_pass"] and all_rc_zero)

    # Pick JF best fixed-grid arm (by median wall among pure JF arms).
    jf_arms = [disp for disp in summaries if disp.startswith("jellyfish@")]
    best_jf = min(jf_arms, key=lambda a: summaries[a]["wall_median_s"] or 1e18) if jf_arms else None

    result = {
        "schema_version": 1,
        "benchmark": "multi_tool_count",
        "label": args.label or f"k{args.k}_{'canon' if args.canonical else 'fwd'}_t{args.threads}",
        "date": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "mode": args.mode,
        "container_image": os.environ.get("MULTI_TOOL_IMAGE_NAME"),
        "verified_environment_manifest": (
            json.loads(Path("/usr/local/share/multi_tool_verified.json").read_text())
            if Path("/usr/local/share/multi_tool_verified.json").exists() else None
        ),
        "platform": {"system": platform.system(), "machine": platform.machine(), "release": platform.release(), "python": platform.python_version()},
        "params": {
            "k": args.k,
            "canonical": args.canonical,
            "threads": args.threads,
            "blocks": args.blocks,
            "count_pass_mode": args.count_pass_mode,
            "alignment": aligner.aligner_description(cfg, args.canonical),
            "jf_size_grid": cfg["alignment"]["jf_size_grid"],
        },
        "inputs": [{"path": p, "bytes": Path(p).stat().st_size, "compressed": aligner.is_compressed(p)} for p in inputs],
        "binaries": {
            "rustkmer": args.rk_bin or None,
            "jellyfish": (args.jf_bin or "jellyfish") if (args.jf_bin or shutil.which("jellyfish")) else None,
            "kmc": (args.kmc_bin or "kmc") if (args.kmc_bin or shutil.which("kmc")) else None,
            "meryl": (args.meryl_bin or "meryl") if (args.meryl_bin or shutil.which("meryl")) else None,
        },
        "schedule": schedule,
        "arms": summaries,
        "best_jf_arm": best_jf,
        "count_pass": overall_count_pass,
        "count_pass_report": count_pass_report,
    }
    out_path = Path(args.out)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(result, indent=2, ensure_ascii=False) + "\n")
    print(json.dumps({"out": str(out_path), "count_pass": result["count_pass"], "best_jf_arm": best_jf,
                      "arm_medians": {k: v["wall_median_s"] for k, v in summaries.items()}}, indent=2), flush=True)
    return 0 if result["count_pass"] else 2


if __name__ == "__main__":
    raise SystemExit(main())
