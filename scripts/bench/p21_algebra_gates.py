#!/usr/bin/env python3
"""Phase 21 G10 performance and algebra correctness gate against meryl 1.4.2.

Gates (docs/implementation/phase-21-set-algebra-plan.md §2.2, §4 item 4; master plan G10):
1. 10-library and 50-library merges on Benchmark-A-scale libraries (`k=31`, canonical,
   2,000,000 reads x 100 bp per library derived from a 40 Mb reference genome via a
   1.5M shared core + 0.5M per-library private reads) for `sum`, `intersect`, `difference`.
   - ABBA n>=5 per arm (blocks=3 -> R M M R per block -> n=6 per arm), plus 1 warm-up each.
   - Both arms timed with the same GNU `/usr/bin/time -v` (wall seconds and Maximum RSS KiB).
   - meryl is invoked with its native default operator CLI (`meryl print <op> <dbs...>`,
     no artificial down-clocking, threads, or memory flags; meryl defaults to 20 threads here).
     meryl 1.4.2 on this aarch64 build asserts `width < 65` when materializing non-count
     databases via `output`, so `print` to stdout (redirected to a regular file) is meryl's
     native text output path — recorded verbatim in `argv` in the JSON report.
   - Hard thresholds: RK median wall `<= 0.7 x meryl`, RK median peak RSS `<= 0.5 x meryl`.
   - Correctness: full 100% key/count agreement between RK warm output and canonical-normalized
     meryl `print` output (external sort + streaming merge-join, zero mismatches), and identical
     SHA-256 across all timed RK outputs.
2. Fused composite AST (`algebra`) vs stepwise materialized CLI steps: 100% identical key/count
   output and strictly shorter median wall (`wall_composite < wall_stepwise`).
3. Label-bitset spot check at 50-library Benchmark-A scale: `popcount` + `label-or` / `label-not`
   sample labels verified bit-by-bit against `rustkmer query` across all 50 input `.rkdb` leaves.

Pure Python stdlib only (Python 3.11+). Supports resumable staged execution:
  --prepare               Build sequence pools and 50 native .meryl / .rkdb v3 libraries (cached).
  --unit N:OP             Run one G10 unit (N in {10,50}, OP in {sum,intersect,difference}).
  --composite             Run composite-vs-stepwise ABBA and 50-library label bitset verification.
  --finalize --out PATH   Aggregate all cached results into the committed baseline JSON.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import struct
import random
import shutil
import statistics
import subprocess
import sys
import time
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
if str(REPO_ROOT) not in sys.path:
    sys.path.insert(0, str(REPO_ROOT))

from scripts.bench.multi_tool.count_pass import canonical  # noqa: E402

G10_OPS = ("sum", "intersect", "difference")
G10_SIZES = (10, 50)
MERYL_OP_NAME = {"sum": "union-sum", "intersect": "intersect", "difference": "difference"}

# Benchmark A reference parameters: reads=2,000,000, len=100, k=31 canonical -> 140M windows,
# pinned Benchmark A distinct = 36,832,270. A 40 Mb random reference genome with 1.5M shared
# core reads + 0.5M private reads per library yields per-library distinct ~35M (same scale as
# Benchmark A), non-empty 50-library intersection and non-trivial difference/union sizes.
BENCH_SPEC = {
    "reference_bp": 40_000_000,
    "reference_seed": 20261228,
    "core_reads": 1_500_000,
    "private_reads_per_library": 500_000,
    "total_reads_per_library": 2_000_000,
    "read_len_bp": 100,
    "k": 31,
    "canonical": True,
    "benchmark_a_pinned_reference": {
        "reads": 2_000_000,
        "len_bp": 100,
        "k": 31,
        "canonical": True,
        "distinct": 36_832_270,
        "total_observations": 140_000_000,
    },
}


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        while True:
            b = fh.read(8 * 1024 * 1024)
            if not b:
                break
            h.update(b)
    return h.hexdigest()


def sha256_text(s: str) -> str:
    return hashlib.sha256(s.encode("utf-8")).hexdigest()


def parse_gnu_time_text(text: str) -> tuple[float, int]:
    """Extract (wall_seconds, max_rss_kib) from GNU `/usr/bin/time -v` output."""
    wall_s = None
    rss_kib = None
    for line in text.splitlines():
        if "Elapsed (wall clock) time" in line:
            t = line.rsplit("):", 1)[1].strip()
            parts = t.split(":")
            if len(parts) == 3:
                h, m, sec = parts
                wall_s = int(h) * 3600 + int(m) * 60 + float(sec)
            elif len(parts) == 2:
                m, sec = parts
                wall_s = int(m) * 60 + float(sec)
            else:
                raise ValueError(f"unexpected elapsed time format: {t!r}")
        elif "Maximum resident set size (kbytes):" in line:
            rss_kib = int(line.split(":")[1].strip())
    if wall_s is None or rss_kib is None:
        raise ValueError(f"missing GNU time fields in: {text[-500:]}")
    return wall_s, rss_kib


def median_stats(values: list[float]) -> dict:
    return {
        "n": len(values),
        "median": statistics.median(values),
        "min": min(values),
        "max": max(values),
        "values": values,
    }


def summarize_abba(rk_samples: list[dict], meryl_samples: list[dict]) -> dict:
    rk_walls = [r["wall_s"] for r in rk_samples]
    m_walls = [r["wall_s"] for r in meryl_samples]
    rk_rss = [r["maxrss_kib"] for r in rk_samples]
    m_rss = [r["maxrss_kib"] for r in meryl_samples]
    wall_ratio = statistics.median(rk_walls) / statistics.median(m_walls)
    rss_ratio = statistics.median(rk_rss) / statistics.median(m_rss)
    return {
        "n_rk": len(rk_samples),
        "n_meryl": len(meryl_samples),
        "wall_rk_s": median_stats(rk_walls),
        "wall_meryl_s": median_stats(m_walls),
        "maxrss_rk_kib": median_stats(rk_rss),
        "maxrss_meryl_kib": median_stats(m_rss),
        "wall_ratio_rk_over_meryl": wall_ratio,
        "rss_ratio_rk_over_meryl": rss_ratio,
        "wall_le_0_7x_meryl": wall_ratio <= 0.7,
        "rss_le_0_5x_meryl": rss_ratio <= 0.5,
    }


def run_timed_command(argv: list[str], out_path: Path | None, log_dir: Path, tag: str) -> dict:
    """Run `argv` under `/usr/bin/time -v`, optionally redirecting stdout to `out_path`."""
    log_dir.mkdir(parents=True, exist_ok=True)
    tf = log_dir / f"time_{tag}.txt"
    errf = log_dir / f"stderr_{tag}.log"
    tstart = time.monotonic()
    with open(tf, "wb") as tfh, open(errf, "wb") as efh:
        if out_path is not None:
            with open(out_path, "wb") as out_f:
                proc = subprocess.run(
                    ["/usr/bin/time", "-v", "-o", str(tf)] + argv,
                    stdout=out_f,
                    stderr=efh,
                    timeout=1800,
                )
        else:
            # Discard stdout to /dev/null (still part of command stdout volume? For RK -o writes file itself).
            with open(os.devnull, "wb") as devnull:
                proc = subprocess.run(
                    ["/usr/bin/time", "-v", "-o", str(tf)] + argv,
                    stdout=devnull,
                    stderr=efh,
                    timeout=1800,
                )
    outer_dt = time.monotonic() - tstart
    tf_text = tf.read_text()
    wall_s, rss_kib = parse_gnu_time_text(tf_text)
    return {
        "rc": proc.returncode,
        "wall_s": wall_s,
        "maxrss_kib": rss_kib,
        "outer_wall_s": outer_dt,
        "stderr_tail": errf.read_text(errors="replace")[-400:],
    }


# ---------------------------------------------------------------------------
# Benchmark-A-scale sequence pool and native library builders
# ---------------------------------------------------------------------------

COMPLEMENT = str.maketrans("ACGT", "TGCA")


def revcomp(s: str) -> str:
    return s.translate(COMPLEMENT)[::-1]


def generate_dna_reference(length: int, seed: int) -> str:
    rng = random.Random(seed)
    tbl = bytes.maketrans(bytes(range(256)), bytes(b"ACGT"[i & 3] for i in range(256)))
    return rng.randbytes(length).translate(tbl).decode("ascii")


def write_reads_slice(ref: str, positions: list[int], out_fasta: Path, start_id: int) -> None:
    read_len = BENCH_SPEC["read_len_bp"]
    with open(out_fasta, "w", encoding="ascii", newline="\n") as fh:
        batch = []
        for i, p in enumerate(positions):
            seq = ref[p : p + read_len]
            batch.append(f">r{start_id + i}\n{seq}\n")
            if len(batch) >= 50_000:
                fh.write("".join(batch))
                batch.clear()
        if batch:
            fh.write("".join(batch))


def read_meryl_distinct(meryl_bin: str, mdb: Path) -> int:
    p = subprocess.run([meryl_bin, "statistics", str(mdb)], capture_output=True, text=True, timeout=60)
    if p.returncode != 0:
        raise RuntimeError(f"meryl statistics failed on {mdb}: {p.stderr[-300:]}")
    for line in p.stdout.splitlines():
        s = line.strip()
        if s.startswith("distinct"):
            return int(s.split()[1])
    raise ValueError(f"could not parse distinct from meryl statistics on {mdb}")


def prepare_libraries(cache: Path, meryl_bin: str, rk_bin: str, workers: int) -> dict:
    from concurrent.futures import ThreadPoolExecutor

    seq_dir = cache / "seq"
    seq_dir.mkdir(parents=True, exist_ok=True)
    manifest_path = cache / "manifest.json"
    if manifest_path.exists():
        m = json.loads(manifest_path.read_text())
        if len(m.get("libraries", [])) == 50:
            missing = []
            for lib in m["libraries"]:
                if not (Path(lib["rkdb"]).exists() and Path(lib["meryl"]).exists()):
                    missing.append(lib["index"])
            if not missing:
                print(f"prepare: reusing existing 50 libraries in {cache}")
                return m
        print("prepare: partial manifest found; rebuilding missing pieces")

    t0 = time.time()
    print("prepare: generating 40 Mb reference genome...", flush=True)
    ref = generate_dna_reference(BENCH_SPEC["reference_bp"], BENCH_SPEC["reference_seed"])
    rng = random.Random(BENCH_SPEC["reference_seed"] + 1)
    max_pos = len(ref) - BENCH_SPEC["read_len_bp"]

    core_fa = seq_dir / "core.fa"
    if not core_fa.exists():
        print("prepare: writing shared 1.5M-read core FASTA...", flush=True)
        core_pos = [rng.randrange(0, max_pos) for _ in range(BENCH_SPEC["core_reads"])]
        write_reads_slice(ref, core_pos, core_fa, 0)
    for si in range(50):
        priv_fa = seq_dir / f"priv_{si}.fa"
        if not priv_fa.exists():
            priv_pos = [rng.randrange(0, max_pos) for _ in range(BENCH_SPEC["private_reads_per_library"])]
            write_reads_slice(ref, priv_pos, priv_fa, (si + 1) * 2_000_000)
    print(f"prepare: sequence inputs ready in {time.time() - t0:.1f}s", flush=True)

    meryl_dir = cache / "meryl_db"
    rk_dir = cache / "rk_db"
    meryl_dir.mkdir(exist_ok=True)
    rk_dir.mkdir(exist_ok=True)

    def build_one_meryl(si: int) -> tuple[int, float]:
        mdb = meryl_dir / f"lib_{si}"
        if mdb.exists() and any(mdb.glob("*.merylData")):
            return si, 0.0
        if mdb.exists():
            shutil.rmtree(mdb)
        ts = time.time()
        priv_fa = seq_dir / f"priv_{si}.fa"
        argv = [
            meryl_bin, "count", "k=31", f"threads={workers}", str(core_fa), str(priv_fa),
            "output", str(mdb),
        ]
        subprocess.run(argv, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, check=True, timeout=1200)
        return si, time.time() - ts

    print("prepare: building 50 meryl databases (4 concurrent build workers, pre-timing)...", flush=True)
    with ThreadPoolExecutor(max_workers=4) as ex:
        times_m = [dt for _, dt in ex.map(build_one_meryl, range(50))]
    print(f"prepare: meryl count done in {sum(times_m):.1f}s CPU-sum wall", flush=True)

    def build_one_rk(si: int) -> tuple[int, float]:
        rdb = rk_dir / f"lib_{si}.rkdb"
        if rdb.exists() and rdb.stat().st_size > 0:
            return si, 0.0
        ts = time.time()
        priv_fa = seq_dir / f"priv_{si}.fa"
        argv = [
            str(rk_bin), "count", "-k", "31", "-t", str(workers), "-C",
            "-i", str(core_fa), "-i", str(priv_fa), "-o", str(rdb),
            "--format-version", "3", "-q",
        ]
        subprocess.run(argv, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, check=True, timeout=1200)
        return si, time.time() - ts

    print("prepare: building 50 RKDB v3 databases (4 concurrent build workers, pre-timing)...", flush=True)
    with ThreadPoolExecutor(max_workers=4) as ex:
        times_r = [dt for _, dt in ex.map(build_one_rk, range(50))]
    print(f"prepare: rustkmer count done in {sum(times_r):.1f}s CPU-sum wall", flush=True)

    libs = []
    for si in range(50):
        mdb = meryl_dir / f"lib_{si}"
        rdb = rk_dir / f"lib_{si}.rkdb"
        dm = read_meryl_distinct(meryl_bin, mdb)
        drk = read_rk_v3_distinct(rdb)
        if dm != drk:
            raise AssertionError(f"library {si} meryl distinct {dm} != rkdb distinct {drk}")
        libs.append({
            "index": si,
            "meryl": str(mdb),
            "rkdb": str(rdb),
            "distinct": dm,
            "meryl_bytes": sum(f.stat().st_size for f in mdb.rglob("*") if f.is_file()),
            "rkdb_bytes": rdb.stat().st_size,
        })

    manifest = {
        "created_unix": time.time(),
        "spec": BENCH_SPEC,
        "meryl_binary": str(meryl_bin),
        "meryl_binary_sha256": sha256_file(Path(meryl_bin)),
        "meryl_version": subprocess.run([meryl_bin, "--version"], capture_output=True, text=True).stdout.strip(),
        "rustkmer_binary": str(Path(rk_bin).resolve()),
        "rustkmer_binary_sha256": sha256_file(Path(rk_bin)),
        "libraries": libs,
    }
    manifest_path.write_text(json.dumps(manifest, indent=2) + "\n")
    print(f"prepare: all 50 libraries verified and written to {manifest_path}", flush=True)
    return manifest


def read_rk_v3_distinct(rdb: Path) -> int:
    """Read `total_distinct` (u64 LE at byte offset 48) directly from the RKDB v3 fixed header."""
    with open(rdb, "rb") as fh:
        hdr = fh.read(56)
    if len(hdr) < 56 or hdr[:4] != b"RKDB":
        raise ValueError(f"not a valid RKDB file: {rdb}")
    ver = struct.unpack_from("<H", hdr, 4)[0]
    if ver != 3:
        raise ValueError(f"expected RKDB v3, got version {ver} in {rdb}")
    return struct.unpack_from("<Q", hdr, 48)[0]


# ---------------------------------------------------------------------------
# Full key/count verification between RK output and meryl print output
# ---------------------------------------------------------------------------

def iter_rk_dump(rk_bin: str, rdb: Path):
    proc = subprocess.Popen([str(rk_bin), "dump", str(rdb)], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    assert proc.stdout is not None
    count_lines = 0
    prev_key = None
    for line in proc.stdout:
        if not line.strip() or line.startswith("#"):
            continue
        parts = line.split()
        k_s, c_s = parts[0], parts[1]
        if prev_key is not None and k_s <= prev_key:
            raise AssertionError(f"RK dump not sorted: {prev_key} >= {k_s}")
        prev_key = k_s
        count_lines += 1
        yield (k_s, int(c_s))
    proc.stdout.close()
    rc = proc.wait(timeout=120)
    if rc != 0:
        raise RuntimeError(f"rustkmer dump failed rc={rc}")


def verify_meryl_vs_rk_full(meryl_txt: Path, rdb: Path, rk_bin: str, work: Path) -> dict:
    """Normalize meryl canonical keys to ASCII `min(k, rc(k))`, external sort, merge-join with RK dump."""
    t0 = time.time()
    norm_txt = work / "meryl_normalized.txt"
    sorted_txt = work / "meryl_sorted.txt"
    n_in = 0
    with open(meryl_txt, encoding="utf-8") as fin, open(norm_txt, "w", encoding="utf-8") as fout:
        for line in fin:
            line = line.strip()
            if not line:
                continue
            k_m, c_m = line.split()
            ck = canonical(k_m)
            fout.write(f"{ck}\t{c_m}\n")
            n_in += 1
    env = dict(os.environ)
    env["LC_ALL"] = "C"
    subprocess.run(["sort", "-t", "\t", "-k1,1", "-S", "2G", str(norm_txt), "-o", str(sorted_txt)], check=True, env=env)
    norm_txt.unlink(missing_ok=True)

    mismatches = 0
    n_rk = 0
    n_m = 0
    first_mismatches = []
    rk_iter = iter_rk_dump(rk_bin, rdb)
    rk_cur = next(rk_iter, None)
    with open(sorted_txt, encoding="utf-8") as fmh:
        for line in fmh:
            k_m, c_m = line.rstrip("\n").split("\t")
            c_m_int = int(c_m)
            n_m += 1
            while rk_cur is not None and rk_cur[0] < k_m:
                mismatches += 1
                if len(first_mismatches) < 5:
                    first_mismatches.append(f"rk_only:{rk_cur}")
                n_rk += 1
                rk_cur = next(rk_iter, None)
            if rk_cur is None:
                mismatches += 1
                if len(first_mismatches) < 5:
                    first_mismatches.append(f"meryl_only:{k_m}")
            elif rk_cur[0] == k_m:
                n_rk += 1
                if rk_cur[1] != c_m_int:
                    mismatches += 1
                    if len(first_mismatches) < 5:
                        first_mismatches.append(f"cnt:{k_m}:{rk_cur[1]}!={c_m_int}")
                rk_cur = next(rk_iter, None)
            else:
                mismatches += 1
                if len(first_mismatches) < 5:
                    first_mismatches.append(f"meryl_only:{k_m}")
    while rk_cur is not None:
        mismatches += 1
        n_rk += 1
        rk_cur = next(rk_iter, None)
    sorted_txt.unlink(missing_ok=True)
    return {
        "rk_distinct": n_rk,
        "meryl_distinct": n_m,
        "lines_in_meryl_dump": n_in,
        "mismatches": mismatches,
        "first_mismatches": first_mismatches,
        "exact_100pct_match": mismatches == 0 and n_rk == n_m,
        "verify_wall_s": time.time() - t0,
    }


# ---------------------------------------------------------------------------
# G10 unit execution (ABBA, meryl default CLI vs unified RK merge)
# ---------------------------------------------------------------------------

def rk_merge_argv(rk_bin: str, op: str, dbs: list[str], out: Path) -> list[str]:
    if op == "sum":
        return [str(rk_bin), "merge", "-i", *dbs, "-o", str(out), "--format-version", "3", "-q"]
    return [str(rk_bin), "merge", "--op", op, "-i", *dbs, "-o", str(out), "--format-version", "3", "-q"]


def meryl_merge_argv(meryl_bin: str, op: str, dbs: list[str]) -> list[str]:
    return [str(meryl_bin), "print", MERYL_OP_NAME[op], *dbs]


def run_g10_unit(cache: Path, n_libs: int, op: str, blocks: int) -> dict:
    manifest = json.loads((cache / "manifest.json").read_text())
    meryl_bin = manifest["meryl_binary"]
    rk_bin = manifest["rustkmer_binary"]
    rk_sha_live = sha256_file(Path(rk_bin))
    meryl_sha_live = sha256_file(Path(meryl_bin))
    assert meryl_sha_live == manifest["meryl_binary_sha256"], "meryl binary differs from prepared manifest meryl binary"
    libs = manifest["libraries"][:n_libs]
    rk_dbs = [l["rkdb"] for l in libs]
    meryl_dbs = [l["meryl"] for l in libs]

    work = cache / f"work_{n_libs}_{op}"
    work.mkdir(exist_ok=True)
    rk_warm = work / "warm_rk.rkdb"
    meryl_warm = work / "warm_meryl.txt"

    print(f"[{n_libs}:{op}] warm-up RK and meryl...", flush=True)
    w_rk = run_timed_command(rk_merge_argv(rk_bin, op, rk_dbs, rk_warm), None, work / "times", "warm_rk")
    if w_rk["rc"] != 0:
        raise RuntimeError(f"RK warm failed: {w_rk['stderr_tail']}")
    w_m = run_timed_command(meryl_merge_argv(meryl_bin, op, meryl_dbs), meryl_warm, work / "times", "warm_meryl")
    if w_m["rc"] != 0:
        raise RuntimeError(f"meryl warm failed: {w_m['stderr_tail']}")

    print(f"[{n_libs}:{op}] running full meryl vs RK exact key/count comparison on warm outputs...", flush=True)
    verif = verify_meryl_vs_rk_full(meryl_warm, rk_warm, rk_bin, work)
    warm_rk_sha = sha256_file(rk_warm)
    meryl_warm.unlink(missing_ok=True)
    rk_warm.unlink(missing_ok=True)
    print(f"[{n_libs}:{op}] verification: exact={verif['exact_100pct_match']} distinct={verif['rk_distinct']} mismatches={verif['mismatches']}", flush=True)

    rk_samples = []
    m_samples = []
    rk_shas = set()
    n_total_runs = blocks * 4
    run_idx = 0
    for b in range(blocks):
        # ABBA within each block: R M M R
        for arm in ("rk", "meryl", "meryl", "rk"):
            run_idx += 1
            tag = f"b{b}_run{run_idx}_{arm}"
            if arm == "rk":
                out_p = work / f"out_{tag}.rkdb"
                res = run_timed_command(rk_merge_argv(rk_bin, op, rk_dbs, out_p), None, work / "times", tag)
                if res["rc"] != 0:
                    raise RuntimeError(f"RK run failed: {res['stderr_tail']}")
                res["sha256"] = sha256_file(out_p)
                rk_shas.add(res["sha256"])
                out_p.unlink(missing_ok=True)
                rk_samples.append(res)
            else:
                out_p = work / f"mout_{tag}.txt"
                res = run_timed_command(meryl_merge_argv(meryl_bin, op, meryl_dbs), out_p, work / "times", tag)
                if res["rc"] != 0:
                    raise RuntimeError(f"meryl run failed: {res['stderr_tail']}")
                res["bytes"] = out_p.stat().st_size
                out_p.unlink(missing_ok=True)
                m_samples.append(res)
            print(
                f"  [{n_libs}:{op}] {run_idx}/{n_total_runs} {arm}: wall={res['wall_s']:.2f}s maxrss={res['maxrss_kib']/1024/1024:.2f}GiB",
                flush=True,
            )

    if sha256_file(Path(rk_bin)) != rk_sha_live:
        raise AssertionError("rustkmer binary changed on disk during G10 unit measurement")
    summary = summarize_abba(rk_samples, m_samples)
    rk_sha_unique = len(rk_shas) == 1 and next(iter(rk_shas)) == warm_rk_sha
    pass_unit = (
        summary["n_rk"] >= 5
        and summary["n_meryl"] >= 5
        and summary["wall_le_0_7x_meryl"]
        and summary["rss_le_0_5x_meryl"]
        and verif["exact_100pct_match"]
        and rk_sha_unique
    )
    result = {
        "unit": f"{n_libs}:{op}",
        "n_libraries": n_libs,
        "operation": op,
        "meryl_operation": MERYL_OP_NAME[op],
        "blocks": blocks,
        "abba_pattern": "R M M R per block",
        "rk_binary_sha256": rk_sha_live,
        "rk_binary_sha256_verified_live_and_stable": rk_sha_live == sha256_file(Path(rk_bin)),
        "meryl_binary_sha256": meryl_sha_live,
        "meryl_version": manifest["meryl_version"],
        "meryl_argv_template": meryl_merge_argv(meryl_bin, op, ["<lib0.meryl>", "...", f"<lib{n_libs - 1}.meryl>"]),
        "rk_argv_template": rk_merge_argv(rk_bin, op, ["<lib0.rkdb>", "...", f"<lib{n_libs - 1}.rkdb>"], Path("<out.rkdb>")),
        "note_meryl_cli": "meryl 1.4.2 defaults to 20 threads on this host; no artificial flags applied. meryl non-count `output` asserts width<65 on this build, so native `meryl print <op>` to stdout file is used.",
        **summary,
        "correctness": {
            **verif,
            "warm_rk_output_sha256": warm_rk_sha,
            "timed_rk_output_sha256_unique_and_equal_to_warm": rk_sha_unique,
        },
        "pass": pass_unit,
    }
    res_dir = cache / "results"
    res_dir.mkdir(exist_ok=True)
    out_json = res_dir / f"unit_{n_libs}_{op}.json"
    tmp = out_json.with_suffix(".json.tmp")
    tmp.write_text(json.dumps(result, indent=2) + "\n")
    tmp.replace(out_json)
    print(
        f"[{n_libs}:{op}] DONE pass={pass_unit} wall_ratio={summary['wall_ratio_rk_over_meryl']:.4f} "
        f"rss_ratio={summary['rss_ratio_rk_over_meryl']:.4f} rk_wall_med={summary['wall_rk_s']['median']:.3f}s "
        f"meryl_wall_med={summary['wall_meryl_s']['median']:.3f}s",
        flush=True,
    )
    return result


# ---------------------------------------------------------------------------
# Composite AST vs stepwise + 50-library label bitset verification
# ---------------------------------------------------------------------------

def run_composite_and_labels(cache: Path, blocks: int) -> dict:
    manifest = json.loads((cache / "manifest.json").read_text())
    rk_bin = manifest["rustkmer_binary"]
    work = cache / "work_composite"
    work.mkdir(exist_ok=True)

    libs10 = manifest["libraries"][:10]
    a5 = [l["rkdb"] for l in libs10[:5]]
    b5 = [l["rkdb"] for l in libs10[5:10]]
    expr = f"at-least(2, subtract(sum({','.join(a5)}), union-max({','.join(b5)})))"

    # Stepwise uses 4 real CLI steps producing intermediate .rkdb files; composite uses 1 `algebra` call.
    out_c = work / "composite_out.rkdb"
    out_s = work / "step4_out.rkdb"
    t1 = work / "step1_sum.rkdb"
    t2 = work / "step2_umax.rkdb"
    t3 = work / "step3_sub.rkdb"

    def run_plain(argv: list[str]) -> tuple[float, int]:
        res = run_timed_command(argv, None, work / "times", "tmp_" + str(time.time_ns()))
        if res["rc"] != 0:
            raise RuntimeError(f"command failed: {argv}\n{res['stderr_tail']}")
        return res["wall_s"], res["maxrss_kib"]

    def run_composite_once() -> tuple[float, int]:
        argv = [str(rk_bin), "algebra", expr, "-o", str(out_c), "--format-version", "3", "-q"]
        w, m = run_plain(argv)
        return w, m

    def run_stepwise_once() -> tuple[float, int]:
        steps = [
            [str(rk_bin), "merge", "-i", *a5, "-o", str(t1), "--format-version", "3", "-q"],
            [str(rk_bin), "merge", "--op", "union-max", "-i", *b5, "-o", str(t2), "--format-version", "3", "-q"],
            [str(rk_bin), "merge", "--op", "subtract", "-i", str(t1), str(t2), "-o", str(t3), "--format-version", "3", "-q"],
            [str(rk_bin), "filter", "at-least(2)", "-i", str(t3), "-o", str(out_s), "--format-version", "3", "-q"],
        ]
        total_wall = 0.0
        peak_rss = 0
        for argv in steps:
            w, m = run_plain(argv)
            total_wall += w
            peak_rss = max(peak_rss, m)
        return total_wall, peak_rss

    print("[composite] warm-up both arms...", flush=True)
    run_composite_once()
    run_stepwise_once()

    comp_walls, step_walls = [], []
    for b in range(blocks):
        for arm in ("comp", "step", "step", "comp"):
            if arm == "comp":
                w, _ = run_composite_once()
                comp_walls.append(w)
            else:
                w, _ = run_stepwise_once()
                step_walls.append(w)
    comp_sha = sha256_file(out_c)
    step_sha = sha256_file(out_s)
    # Compare key/count maps (producer metadata differs between algebra and merge/filter so compare dumps).
    def dump_text_digest(p: Path) -> tuple[str, int]:
        txt = subprocess.run([str(rk_bin), "dump", str(p)], capture_output=True, text=True, check=True).stdout
        lines = [l for l in txt.splitlines() if l.strip() and not l.startswith("#")]
        return sha256_text("\n".join(lines)), len(lines)

    comp_dsha, comp_n = dump_text_digest(out_c)
    step_dsha, step_n = dump_text_digest(out_s)
    med_c = statistics.median(comp_walls)
    med_s = statistics.median(step_walls)
    comp_res = {
        "expr": expr,
        "stepwise_commands_count": 4,
        "n_composite": len(comp_walls),
        "n_stepwise": len(step_walls),
        "wall_composite_median_s": med_c,
        "wall_stepwise_median_s": med_s,
        "wall_composite_values_s": comp_walls,
        "wall_stepwise_values_s": step_walls,
        "speedup_step_over_composite": med_s / med_c if med_c > 0 else None,
        "composite_distinct": comp_n,
        "stepwise_distinct": step_n,
        "key_count_output_100pct_identical": comp_dsha == step_dsha and comp_n == step_n,
        "wall_composite_strictly_shorter": med_c < med_s,
        "pass": comp_dsha == step_dsha and comp_n == step_n and med_c < med_s and comp_n > 0,
    }
    for p in (out_c, out_s, t1, t2, t3):
        p.unlink(missing_ok=True)
    print(
        f"[composite] pass={comp_res['pass']} composite_wall={med_c:.3f}s stepwise_wall={med_s:.3f}s "
        f"speedup={comp_res['speedup_step_over_composite']:.2f}x",
        flush=True,
    )

    # Label spot check on 50 Benchmark-A-scale RKDB leaves (N_root = 50 > u8 threshold, u64 bitset).
    libs50 = manifest["libraries"]
    rk50 = [l["rkdb"] for l in libs50]
    out_lbl = work / "popcount40.rkdb"
    tsv_lbl = work / "popcount40.tsv"
    lbl_expr = f"popcount(40, sum({','.join(rk50)}))"
    print("[label-spotcheck] running 50-library popcount(40, sum(...)) with --labels and --labels-out...", flush=True)
    r_lbl = subprocess.run(
        [str(rk_bin), "algebra", lbl_expr, "-o", str(out_lbl), "--format-version", "3", "--labels", "--labels-out", str(tsv_lbl), "-q"],
        capture_output=True, text=True, timeout=1800,
    )
    if r_lbl.returncode != 0:
        raise RuntimeError(f"50-library label expression failed: {r_lbl.stderr}")

    # Parse TSV rows and sample 200 keys deterministically to verify against `rustkmer query` on all 50 input DBs.
    tsv_lines = [l for l in tsv_lbl.read_text().splitlines() if l and not l.startswith("#")]
    total_core_keys = len(tsv_lines)
    rng = random.Random(20261228)
    sample_idx = sorted(rng.sample(range(total_core_keys), min(200, total_core_keys)))
    sampled_rows = {}
    for idx in sample_idx:
        cols = tsv_lines[idx].split("\t")
        sampled_rows[cols[0]] = (int(cols[1]), int(cols[2]), cols[3])
    qfile = work / "label_sample_queries.txt"
    qfile.write_text("\n".join(sampled_rows.keys()) + "\n")

    # Query each of the 50 DBs once in batch with -L (no preload) to get ground-truth presence.
    query_sets: dict[str, set[int]] = {k: set() for k in sampled_rows}
    sample_order_keys = list(sampled_rows.keys())
    for si, rdb in enumerate(rk50):
        qp = subprocess.run(
            [str(rk_bin), "query", rdb, "-b", str(qfile), "-f", "tsv", "-L"],
            capture_output=True, text=True, timeout=120,
        )
        if qp.returncode != 0:
            raise RuntimeError(f"query failed on {rdb}: {qp.stderr[-200:]}")
        qmap = {}
        for line in qp.stdout.splitlines():
            if not line.strip() or line.startswith("#"):
                continue
            k, c = line.split()[:2]
            qmap[k] = int(c)
        for k in sample_order_keys:
            if qmap.get(k, 0) > 0:
                query_sets[k].add(si)

    label_mismatches = 0
    for k, (c_out, pc, hex_s) in sampled_rows.items():
        raw = bytes.fromhex(hex_s[2:])
        if len(raw) != (50 + 7) // 8:
            label_mismatches += 1
            continue
        bits = {i for i in range(50) if (raw[i // 8] >> (i % 8)) & 1}
        if bits != query_sets[k] or pc != len(query_sets[k]) or c_out != len(query_sets[k]):
            label_mismatches += 1

    lbl_res = {
        "expression": lbl_expr,
        "n_input_libraries": 50,
        "label_mode": True,
        "total_matching_core_keys_popcount_ge_40": total_core_keys,
        "sampled_keys_checked_against_query": len(sampled_rows),
        "mismatches": label_mismatches,
        "pass": label_mismatches == 0 and total_core_keys > 0 and len(sampled_rows) == min(200, total_core_keys),
    }
    print(f"[label-spotcheck] pass={lbl_res['pass']} core_keys={total_core_keys} sampled={len(sampled_rows)} mismatches={label_mismatches}", flush=True)
    out_lbl.unlink(missing_ok=True)
    tsv_lbl.unlink(missing_ok=True)

    rk_sha_comp = sha256_file(Path(rk_bin))
    result = {
        "composite_vs_stepwise": comp_res,
        "label_spotcheck": lbl_res,
        "rk_binary_sha256": rk_sha_comp,
        "pass": comp_res["pass"] and lbl_res["pass"],
    }
    res_dir = cache / "results"
    res_dir.mkdir(exist_ok=True)
    tmp = (res_dir / "composite.json.tmp")
    tmp.write_text(json.dumps(result, indent=2) + "\n")
    tmp.replace(res_dir / "composite.json")
    return result


# ---------------------------------------------------------------------------
# Finalize into baseline JSON
# ---------------------------------------------------------------------------

def finalize_baseline(cache: Path, out_path: Path, blocks: int) -> dict:
    manifest = json.loads((cache / "manifest.json").read_text())
    units = {}
    for n in G10_SIZES:
        for op in G10_OPS:
            p = cache / "results" / f"unit_{n}_{op}.json"
            if not p.exists():
                raise FileNotFoundError(f"missing G10 unit result {p}; run --unit {n}:{op} first")
            u = json.loads(p.read_text())
            units[f"{n}:{op}"] = u

    comp_path = cache / "results" / "composite.json"
    if not comp_path.exists():
        raise FileNotFoundError(f"missing composite result {comp_path}; run --composite first")
    comp = json.loads(comp_path.read_text())

    g10_pass = all(u["pass"] for u in units.values())
    comp_pass = comp["composite_vs_stepwise"]["pass"]
    lbl_pass = comp["label_spotcheck"]["pass"]
    rk_sha_set = {u["rk_binary_sha256"] for u in units.values()}
    meryl_sha_set = {u["meryl_binary_sha256"] for u in units.values()}
    binary_consistent = len(rk_sha_set) == 1 and len(meryl_sha_set) == 1
    head_p = subprocess.run(["git", "rev-parse", "HEAD"], cwd=str(REPO_ROOT), capture_output=True, text=True)
    worktree_head = head_p.stdout.strip()
    st_p = subprocess.run(["git", "status", "--porcelain", "--", "src", "Cargo.toml", "Cargo.lock"], cwd=str(REPO_ROOT), capture_output=True, text=True)
    src_worktree_clean = st_p.stdout.strip() == ""
    current_rk_sha = sha256_file(Path(manifest["rustkmer_binary"]))
    unit_rk_shas_match_current_binary = all(u["rk_binary_sha256"] == current_rk_sha for u in units.values()) and comp.get("rk_binary_sha256") == current_rk_sha
    if not unit_rk_shas_match_current_binary:
        raise AssertionError("current release binary sha256 differs from measured units' rk_binary_sha256; refusing to mislabel baseline")

    doc = {
        "schema_version": 1,
        "gate": "G10",
        "description": "Phase 21 set-algebra performance vs meryl 1.4.2 on 10/50 Benchmark-A-scale libraries, composite-vs-stepwise and 50-library label bitset verification",
        "worktree_head": worktree_head,
        "blocks": blocks,
        "n_per_arm": 2 * blocks,
        "thresholds": {"wall_rk_over_meryl_max": 0.7, "rss_rk_over_meryl_max": 0.5, "composite_wall_shorter_than_stepwise": True},
        "environment": {
            "machine": os.uname().machine,
            "sysname": os.uname().sysname,
            "release": os.uname().release,
            "cpu_count": os.cpu_count(),
            "timer": "/usr/bin/time -v (GNU time; wall elapsed and Maximum resident set size)",
            "meryl_version": manifest["meryl_version"],
            "meryl_binary_sha256": manifest["meryl_binary_sha256"],
            "rustkmer_binary_sha256": manifest["rustkmer_binary_sha256"],
            "meryl_cli_note": "meryl 1.4.2 native default operator print (meryl defaults to 20 threads here; no artificial threads=/memory= throttling; non-count `output` asserts width<65 on this aarch64 build so native `print` to stdout file is used); correctness verified once per unit by external-sort merge-join on canonical-normalized full meryl output vs RK dump, and SHA-256 of all timed RK outputs checked equal to warm output",
            "benchmark_a_library_spec": BENCH_SPEC,
        },
        "src_worktree_clean_at_finalize": src_worktree_clean,
        "unit_binary_sha_matches_current_rk_binary": unit_rk_shas_match_current_binary,
        "library_scale_summary": {
            "distinct_min_over_50": min(l["distinct"] for l in manifest["libraries"]),
            "distinct_max_over_50": max(l["distinct"] for l in manifest["libraries"]),
            "distinct_median_over_50": statistics.median(l["distinct"] for l in manifest["libraries"]),
            "benchmark_a_reference_distinct": BENCH_SPEC["benchmark_a_pinned_reference"]["distinct"],
        },
        "binary_consistent_across_units": binary_consistent,
        "g10_pass": g10_pass and binary_consistent,
        "composite_pass": comp_pass,
        "label_spotcheck_pass": lbl_pass,
        "all_pass": g10_pass and comp_pass and lbl_pass and binary_consistent,
        "units": units,
        "composite_vs_stepwise": comp["composite_vs_stepwise"],
        "label_spotcheck": comp["label_spotcheck"],
    }
    out_path.parent.mkdir(parents=True, exist_ok=True)
    tmp = out_path.with_suffix(".json.tmp")
    tmp.write_text(json.dumps(doc, sort_keys=True, indent=2) + "\n")
    tmp.replace(out_path)
    return doc


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--meryl-bin", default=os.environ.get("MERYL_BIN", "/tmp/p19-competitors/bin/meryl"))
    ap.add_argument("--rustkmer-bin", default=str(REPO_ROOT / "target/release/rustkmer"))
    ap.add_argument("--cache-dir", default="/tmp/p21_g10_cache")
    ap.add_argument("--blocks", type=int, default=3)
    ap.add_argument("--prepare", action="store_true")
    ap.add_argument("--unit", action="append", default=[], help="Run unit(s) e.g. 10:sum (repeatable or comma-separated)")
    ap.add_argument("--composite", action="store_true")
    ap.add_argument("--finalize", action="store_true")
    ap.add_argument("--out", default=str(REPO_ROOT / "scripts/bench/baselines/p21_algebra_g10.json"))
    args = ap.parse_args(argv)

    cache = Path(args.cache_dir)
    cache.mkdir(parents=True, exist_ok=True)

    if args.prepare:
        prepare_libraries(cache, args.meryl_bin, args.rustkmer_bin, workers=5)

    units_to_run: list[str] = []
    for u in args.unit:
        units_to_run.extend(x.strip() for x in u.split(",") if x.strip())

    failed = False
    for spec_u in units_to_run:
        n_s, op = spec_u.split(":")
        n_lib = int(n_s)
        if n_lib not in G10_SIZES or op not in G10_OPS:
            raise SystemExit(f"invalid --unit {spec_u}: N must be {G10_SIZES} and op in {G10_OPS}")
        res = run_g10_unit(cache, n_lib, op, args.blocks)
        if not res["pass"]:
            failed = True

    if args.composite:
        cres = run_composite_and_labels(cache, args.blocks)
        if not cres["pass"]:
            failed = True

    if args.finalize:
        doc = finalize_baseline(cache, Path(args.out), args.blocks)
        print(f"finalize wrote {args.out}: all_pass={doc['all_pass']} (g10={doc['g10_pass']}, comp={doc['composite_pass']}, label={doc['label_spotcheck_pass']})")
        return 0 if doc["all_pass"] else 1

    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
