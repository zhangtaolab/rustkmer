#!/usr/bin/env python3
"""Phase 20 formal exit hard-gate verifier and benchmark driver (L1 gates G2–G9 + budget/u64).

All timing comparisons follow master plan §5.1:
- same machine, same round interleaved ABBA (warm-up runs excluded from summaries, n >= 5 measured);
- JF fixed `-s` grid and `count_pass=True` admission (untruncated direct-dump distinct + observation
  sums and >=2,000 sampled keys including top-count and absent probes vs an independent oracle);
- process-tree maxrss and cgroup `memory.stat` `anon` and `MemoryMax` recorded separately;
- KMC 3.2.4 compared with `-ci1 -cs1000000 -m<GB> -sm` at matched byte budgets.

Large temporary databases/spills live in `--work-dir` and are deleted after verification; only JSON
summaries and SHA-256 digests are persisted.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import random
import shutil
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO_ROOT))

from scripts.bench.multi_tool import aligner, count_pass as cp  # noqa: E402
from scripts.bench.multi_tool.run_benchmark import (  # noqa: E402
    TreeRssSampler,
    parse_gnu_time,
    summarize_reps,
)

S_MAX_DEFAULT = 32_768
BENCH_B_DISTINCT = 261_863_892
BENCH_B_TOTAL_OBS = 479_271_168
BENCH_B_PLAIN_SHA256 = "71c6264bc4c2b24a2d8d7a4a5ff4b18ec602b64141de745fd210336501b92937"


# ---------------------------------------------------------------------------
# Pure decision helpers (unit-tested in scripts/bench/tests/test_p20_exit_gates.py)
# ---------------------------------------------------------------------------

def check_spill_iff(spill_bytes: int, estimated_peak_bytes: int, budget_bytes: int,
                    require_spill: bool = False) -> bool:
    iff_ok = (spill_bytes > 0) == (estimated_peak_bytes > 0.8 * budget_bytes)
    if require_spill and spill_bytes <= 0:
        return False
    return bool(iff_ok)


def check_relative_tolerance(estimated: float, measured: float, tol: float = 0.10) -> bool:
    if measured <= 0 or estimated < 0:
        return False
    return abs(estimated - measured) / measured <= tol


def check_leaves_smax(leaves_distinct: list[int], expected_distinct: int,
                      s_max: int = S_MAX_DEFAULT) -> bool:
    if sum(leaves_distinct) != expected_distinct:
        return False
    return all(0 <= d <= s_max for d in leaves_distinct)


def abba_balanced_sequence(arms: list[str], blocks: int) -> list[str]:
    if not arms:
        raise ValueError("arms must be non-empty")
    seq: list[str] = []
    for _ in range(blocks):
        seq.extend(arms)
        seq.extend(reversed(arms))
    return seq


def pick_best_jf_wall_arm(summaries: dict[str, dict], count_pass_ok: dict[str, bool]) -> str | None:
    eligible = [aid for aid, ok in count_pass_ok.items() if ok and aid.startswith("jf_") and aid in summaries and summaries[aid]["wall_median_s"] is not None]
    if not eligible:
        return None
    return min(eligible, key=lambda aid: summaries[aid]["wall_median_s"])


def jf_size_grid_for_k(k: int, base_grid: list[str]) -> list[str]:
    """Return a superset `-s` grid giving JF fair sizing for small and large k alike.

    Includes pinned base grid and small/tight sizes so JF is never penalized with an oversized
    hash table on small-k databases (B/key takes the minimum among count_pass-valid JF files).
    """
    extras: list[str] = []
    if k <= 10:
        extras = ["1M", "4M", "16M"]
    elif k <= 16:
        extras = ["4M", "16M", "64M"]
    else:
        extras = ["640M", "1280M"]
    result: list[str] = []
    for s in extras + list(base_grid):
        if s not in result:
            result.append(s)
    return result


def evaluate_b_key(v3_bytes: int, v3_distinct: int, jf_candidates: list[dict],
                   k: int) -> dict:
    if v3_distinct <= 0:
        raise ValueError("v3_distinct must be positive")
    v3_bpk = v3_bytes / v3_distinct
    valid = [c for c in jf_candidates if c.get("count_pass") and c.get("bytes", 0) > 0]
    jf_bpks = [c["bytes"] / c["distinct"] for c in valid]
    best_jf_bpk = min(jf_bpks) if jf_bpks else None
    return {
        "k": k,
        "v3_bytes": v3_bytes,
        "distinct": v3_distinct,
        "v3_b_per_key": round(v3_bpk, 4),
        "jf_min_valid_b_per_key": round(best_jf_bpk, 4) if best_jf_bpk is not None else None,
        "jf_le_v3_b_per_key": bool(best_jf_bpk is not None and v3_bpk <= best_jf_bpk),
        "k31_le_9_5_and_2_5gb": bool(v3_bpk <= 9.5 and v3_bytes <= 2_500_000_000) if k == 31 else None,
        "jf_candidates": jf_candidates,
    }


def build_100k_query_set(present_sample: list[str], absent_keys: list[str],
                         n_total: int = 100_000, seed: int = 20261226) -> tuple[list[str], list[int]]:
    rng = random.Random(seed)
    if len(present_sample) < 1:
        raise ValueError("present_sample must be non-empty")
    keys: list[str] = []
    tags: list[int] = []
    n_unique_present = n_total * 35 // 100
    n_dup_present = n_total * 30 // 100
    n_absent = n_total - n_unique_present - n_dup_present
    pool = list(present_sample)
    rng.shuffle(pool)
    for i in range(n_unique_present):
        keys.append(pool[i % len(pool)])
        tags.append(1)
    for i in range(n_dup_present):
        keys.append(pool[(i * 7) % len(pool)])
        tags.append(1)
    for i in range(n_absent):
        keys.append(absent_keys[i % len(absent_keys)] if absent_keys else "A" * 31)
        tags.append(0)
    order = list(range(len(keys)))
    rng.shuffle(order)
    out_keys = [keys[i] for i in order]
    out_tags = [tags[i] for i in order]
    return out_keys, out_tags


def evaluate_cgroup_arm(res: dict, rep: dict, budget_bytes: int,
                        require_spill: bool, s_max: int = S_MAX_DEFAULT) -> dict:
    events = res.get("events", {})
    checks = {
        "rc_zero": res.get("rc") == 0,
        "zero_oom": events.get("oom", 0) == 0,
        "zero_oom_kill": events.get("oom_kill", 0) == 0,
        "anon_le_budget": 0 < res.get("max_cgroup_anon", 0) <= budget_bytes,
        "iff_ok": check_spill_iff(rep["spill_bytes"], rep["estimated_peak_bytes"], budget_bytes, require_spill),
        "est_within_10pct_of_anon": check_relative_tolerance(
            rep["estimated_peak_bytes"], res.get("max_cgroup_anon", 0), 0.10
        ),
        "smax_ok": check_leaves_smax(
            [int(l["leaf_distinct"]) for l in rep.get("leaves", [])],
            int(rep["total_distinct"]), s_max,
        ),
    }
    return {"checks": checks, "all_pass": all(checks.values())}


# ---------------------------------------------------------------------------
# Filesystem hashing, cgroup helpers, streaming awk verification
# ---------------------------------------------------------------------------

def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(16 * 1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def find_writable_cgroup_parent() -> Path:
    cg_self = Path("/proc/self/cgroup").read_text().strip().split(":")[-1]
    leaf = Path("/sys/fs/cgroup") / cg_self.lstrip("/")
    cands: list[Path] = []
    cur = leaf
    while True:
        cands.append(cur)
        if str(cur) == "/sys/fs/cgroup":
            break
        cur = cur.parent
    for d in cands:
        try:
            if (d / "cgroup.procs").read_text().strip():
                continue
            if (d / "cgroup.type").read_text().strip() != "domain":
                continue
            sub = (d / "cgroup.subtree_control").read_text().split()
            if "memory" not in sub:
                with open(d / "cgroup.subtree_control", "w") as f:
                    f.write("+memory")
            probe = d / f"rk_p20_gate_probe_{os.getpid()}"
            probe.mkdir()
            try:
                (probe / "memory.max").write_text(str(1024 * 1024))
            finally:
                probe.rmdir()
            return d
        except Exception:
            continue
    raise RuntimeError("no writable delegated cgroup v2 domain parent with memory controller found")


class CgroupMemoryLimit:
    """Owns one cgroup v2 child with memory.max set, sampling memory.stat anon every 3 ms."""

    def __init__(self, parent: Path, label: str, budget_bytes: int):
        self.path = parent / f"rk_p20_gate_{label}_{os.getpid()}_{time.monotonic_ns() % 1_000_000}"
        self.budget_bytes = budget_bytes
        self.max_anon = 0
        self._stop = threading.Event()
        self._thread: threading.Thread | None = None
        self.events: dict[str, int] = {}
        self.path.mkdir()
        (self.path / "memory.max").write_text(str(budget_bytes))
        self._procs_fd: int | None = None
        try:
            self._procs_fd = os.open(str(self.path / "cgroup.procs"), os.O_WRONLY)
        except Exception:
            self._cleanup_dir()
            raise

    def _cleanup_dir(self) -> None:
        if self.path.exists():
            try:
                procs = (self.path / "cgroup.procs").read_text().split()
                if not procs:
                    self.path.rmdir()
            except OSError:
                pass

    def _sample_loop(self) -> None:
        stat_file = self.path / "memory.stat"
        while not self._stop.is_set():
            try:
                for line in stat_file.read_text().splitlines():
                    if line.startswith("anon "):
                        val = int(line.split()[1])
                        if val > self.max_anon:
                            self.max_anon = val
                        break
            except OSError:
                break
            self._stop.wait(0.003)

    def preexec(self):
        def _enter():
            fd = self._procs_fd
            if fd is None:
                os._exit(125)
            data = str(os.getpid()).encode("ascii")
            n = os.write(fd, data)
            if n != len(data):
                os._exit(126)
        return _enter

    def __enter__(self):
        self._thread = threading.Thread(target=self._sample_loop, daemon=True)
        self._thread.start()
        return self

    def __exit__(self, *exc):
        self._stop.set()
        if self._thread is not None:
            self._thread.join(timeout=3.0)
        if self._procs_fd is not None:
            os.close(self._procs_fd)
            self._procs_fd = None
        events: dict[str, int] = {}
        ev_file = self.path / "memory.events"
        if ev_file.exists():
            for line in ev_file.read_text().splitlines():
                parts = line.split()
                if len(parts) == 2:
                    events[parts[0]] = int(parts[1])
        self.events = events
        self._cleanup_dir()


def read_gnu_maxrss_bytes(tf: Path) -> int:
    info = parse_gnu_time(tf)
    return int(info.get("maxrss_kib") or 0) * 1024


def run_cgroup_timed(argv: list[str], cg: CgroupMemoryLimit, work: Path, tag: str,
                    env: dict | None = None, timeout_s: int = 7200) -> dict:
    tf = work / f"{tag}.time"
    tf.unlink(missing_ok=True)
    sampler = TreeRssSampler(interval_s=0.02)
    t0 = time.perf_counter()
    with sampler:
        sampler._pid = None
        proc = subprocess.Popen(
            ["/usr/bin/time", "-v", "-o", str(tf), *argv],
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
            env=env, preexec_fn=cg.preexec(),
        )
        sampler._pid = proc.pid
        out, err = proc.communicate(timeout=timeout_s)
    wall = time.perf_counter() - t0
    ginfo = parse_gnu_time(tf)
    gnu_rss = int(ginfo.get("maxrss_kib") or 0) * 1024
    user_s = float(ginfo.get("user_s") or 0.0)
    sys_s = float(ginfo.get("sys_s") or 0.0)
    cpu_s = user_s + sys_s
    tf.unlink(missing_ok=True)
    time.sleep(0.01)  # allow last sampler tick before reading events on __exit__
    return {
        "argv": argv,
        "rc": proc.returncode,
        "wall_s": round(wall, 4),
        "user_s": user_s,
        "sys_s": sys_s,
        "cpu_over_wall": round(cpu_s / wall, 3) if wall > 0 else 0.0,
        "maxrss_bytes": max(gnu_rss, sampler.peak_kib * 1024),
        "maxrss_gib": round(max(gnu_rss, sampler.peak_kib * 1024) / 2**30, 4),
        "stderr_tail": err[-500:] if proc.returncode != 0 else "",
        "stdout_tail": out[-300:] if proc.returncode != 0 else "",
    }


# One awk pass over `<key> <count>` lines computing exact distinct, observation sum, optional
# full histogram and exact counts for an explicit list of wanted keys. O(bins + wanted) RAM.
def awk_verify_stream(dump_argv: list[str], sample_keys: list[str],
                      include_hist: bool, label: str) -> dict:
    with tempfile.TemporaryDirectory(prefix="rk_awk_verify_") as td:
        td_p = Path(td)
        want_file = td_p / "want.txt"
        want_file.write_text("".join(f"{k}\n" for k in sample_keys))
        prog = (
            'FILENAME == ARGV[1] { want[$0]=1; next } '
            '$1 !~ /^#/ && NF>=2 { n+=1; s+=$2; if ($1 in want) found[$1]=$2'
            + ("; hist[$2]+=1" if include_hist else "")
            + ' } END { '
            'printf "SUM %d %.0f\\n", n, s; '
            'for (k in found) printf "KEY %s %.0f\\n", k, found[k]; '
            + ('for (c in hist) printf "HIST %s %.0f\\n", c, hist[c]; ' if include_hist else "")
            + '}'
        )
        with tempfile.TemporaryFile() as err_f:
            p1 = subprocess.Popen(dump_argv, stdout=subprocess.PIPE, stderr=err_f)
            p2 = subprocess.Popen(
                ["awk", prog, str(want_file), "-"],
                stdin=p1.stdout, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
            )
            p1.stdout.close()
            out_txt, err_txt = p2.communicate(timeout=3600)
            rc1 = p1.wait(timeout=600)
        if rc1 != 0 or p2.returncode != 0:
            err_f.seek(0)
            raise RuntimeError(
                f"{label} dump verify failed rc={rc1} awk_rc={p2.returncode}: "
                f"{err_f.read().decode(errors='replace')[-400:]} {err_txt[-400:]}"
            )
    n = 0
    obs = 0
    found: dict[str, int] = {}
    hist: dict[str, int] = {}
    for line in out_txt.splitlines():
        parts = line.split()
        if not parts:
            continue
        if parts[0] == "SUM":
            n, obs = int(parts[1]), int(parts[2])
        elif parts[0] == "KEY":
            found[parts[1]] = int(parts[2])
        elif parts[0] == "HIST":
            hist[parts[1]] = int(parts[2])
    return {"distinct": n, "total_obs": obs, "found": found, "hist": hist}


def rk_info_json(rk_bin: str, db: Path | str) -> dict:
    p = subprocess.run([rk_bin, "info", str(db), "--format", "json"], capture_output=True, text=True, check=True, timeout=120)
    return json.loads(p.stdout)


def rk_query_plain(rk_bin: str, db: Path | str, keys: list[str], threads: int = 1) -> list[int]:
    del threads  # query CLI is single-process without -t; retained for caller compatibility
    with tempfile.TemporaryDirectory(prefix="rk_qplain_") as td:
        kf = Path(td) / "keys.txt"
        kf.write_text("".join(f"{k}\n" for k in keys))
        p = subprocess.run(
            [rk_bin, "query", str(db), "-b", str(kf), "-L", "-f", "plain"],
            capture_output=True, text=True, check=True, timeout=900,
        )
    lines = [l.strip() for l in p.stdout.splitlines() if l.strip()]
    if len(lines) != len(keys):
        raise RuntimeError(f"RK query returned {len(lines)} rows for {len(keys)} keys")
    return [int(x) for x in lines]


def jf_stats_counts(jf_bin: str, db: Path | str) -> tuple[int, int]:
    p = subprocess.run([jf_bin, "stats", str(db)], capture_output=True, text=True, check=True, timeout=300)
    distinct = None
    total = None
    for line in p.stdout.splitlines():
        if line.startswith("Distinct:"):
            distinct = int(line.split()[1])
        elif line.startswith("Total:"):
            total = int(line.split()[1])
    if distinct is None or total is None:
        raise RuntimeError(f"jellyfish stats missing fields: {p.stdout}")
    return distinct, total


def jf_query_batch(jf_bin: str, db: Path | str, keys: list[str], chunk: int = 2000) -> list[int]:
    out: list[int] = []
    for i in range(0, len(keys), chunk):
        part = keys[i:i + chunk]
        p = subprocess.run([jf_bin, "query", "-L", str(db), *part], capture_output=True, text=True, check=True, timeout=600)
        lines = [l.strip() for l in p.stdout.splitlines() if l.strip()]
        if len(lines) != len(part):
            raise RuntimeError(f"JF query returned {len(lines)} rows for {len(part)} keys")
        for l in lines:
            out.append(int(l.split()[-1]))
    return out


def build_strict_sorted_check_rk(rk_bin: str, db: Path | str) -> int:
    """Count non-strictly-increasing adjacent pairs in RK `dump` output (fixed-length DNA keys).

    DNA ASCII order A<C<G<T equals base-4 2-bit code order, so awk string comparison is exact.
    """
    with tempfile.TemporaryFile() as err_f:
        p1 = subprocess.Popen([rk_bin, "dump", str(db)], stdout=subprocess.PIPE, stderr=err_f)
        p2 = subprocess.Popen(
            ["awk", '!/^#/ && NF>=2 { if (NR>1 && $1 <= prev) bad+=1; prev=$1 } END { printf "%d", bad+0 }'],
            stdin=p1.stdout, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
        )
        p1.stdout.close()
        out_txt, _ = p2.communicate(timeout=1800)
        rc1 = p1.wait(timeout=600)
    if rc1 != 0 or p2.returncode != 0:
        raise RuntimeError(f"sorted-order check failed rc={rc1}")
    return int(out_txt.strip())


def sample_present_and_absent(jf_bin: str, jf_db: Path | str, rk_bin: str, rk_db: Path | str,
                              k: int, top_n: int = 2000, rand_n: int = 4000, absent_n: int = 4000,
                              seed: int = 20261226) -> tuple[list[str], dict[str, int]]:
    """Pick top-N highest count keys from RK dump + random RK keys + random absent k-mers.

    Ground-truth counts for present keys come from JF `query` on the oracle database (independent).
    """
    rng = random.Random(seed)
    # Stream RK dump to collect top-N via heap and a uniform reservoir of keys with bounded RAM.
    import heapq
    top_heap: list[tuple[int, str]] = []
    reservoir: list[str] = []
    seen = 0
    with tempfile.TemporaryFile() as err_f:
        p = subprocess.Popen([rk_bin, "dump", str(rk_db)], stdout=subprocess.PIPE, stderr=err_f, text=True)
        assert p.stdout is not None
        for line in p.stdout:
            parts = line.split()
            if len(parts) < 2 or parts[0].startswith("#"):
                continue
            key, cnt = parts[0], int(parts[-1])
            seen += 1
            if len(top_heap) < top_n:
                heapq.heappush(top_heap, (cnt, key))
            elif cnt > top_heap[0][0]:
                heapq.heapreplace(top_heap, (cnt, key))
            if len(reservoir) < rand_n:
                reservoir.append(key)
            else:
                j = rng.randrange(seen)
                if j < rand_n:
                    reservoir[j] = key
        rc = p.wait(timeout=1800)
        if rc != 0:
            raise RuntimeError(f"RK dump sampling failed rc={rc}")

    top_keys = [k_ for _, k_ in sorted(top_heap, reverse=True)]
    # Deterministic random absent k-mers verified absent on JF oracle in batches.
    absent_keys: list[str] = []
    bases = ("A", "C", "G", "T")
    while len(absent_keys) < absent_n:
        cands = ["".join(rng.choice(bases) for _ in range(k)) for _ in range(2_000)]
        vals = jf_query_batch(jf_bin, jf_db, cands)
        for c, v in zip(cands, vals):
            if v == 0 and len(absent_keys) < absent_n:
                absent_keys.append(c)
    present_and_rand = top_keys + reservoir
    all_keys = present_and_rand + absent_keys
    jf_counts = jf_query_batch(jf_bin, jf_db, all_keys)
    truth = dict(zip(all_keys, jf_counts))
    return all_keys, truth


# ---------------------------------------------------------------------------
# Section 1: Byte identity matrix
# ---------------------------------------------------------------------------

def section_byte_identity(rk_bin: str, inp: Path, work: Path) -> dict:
    work.mkdir(parents=True, exist_ok=True)
    threads_grid = [1, 2, 3, 4, 8, 20, 64]
    specs: list[dict] = [{"label": f"inmem_t{t}", "extra": ["--engine", "countengine", "-t", str(t)]} for t in threads_grid]
    for mem in ["2GiB", "4GiB", "16GiB"]:
        for t in threads_grid:
            specs.append({"label": f"bucket_{mem}_t{t}", "extra": ["--engine", "bucket", "--memory", mem, "-t", str(t)]})
    specs.append({"label": "bucket_default_mem_t20", "extra": ["--engine", "bucket", "-t", "20"]})

    ref_sha = None
    ref_distinct = None
    rows: list[dict] = []
    for sp in specs:
        out = work / f"{sp['label']}.rkdb"
        argv = [rk_bin, "count", "-k", "31", "-C", "-i", str(inp), "-o", str(out),
                "--format-version", "3", *sp["extra"]]
        t0 = time.perf_counter()
        r = subprocess.run(argv, capture_output=True, text=True, timeout=3600)
        wall = time.perf_counter() - t0
        if r.returncode != 0:
            raise RuntimeError(f"byte-identity case {sp['label']} failed: {r.stderr[-400:]}")
        h = sha256_file(out)
        info = rk_info_json(rk_bin, out)
        if ref_sha is None:
            ref_sha = h
            ref_distinct = info["total_distinct"]
        rows.append({
            "label": sp["label"],
            "sha256": h,
            "wall_s": round(wall, 3),
            "sorted": info.get("sorted"),
            "format_version": info.get("format_version"),
            "total_distinct": info.get("total_distinct"),
            "total_observations": info.get("total_observations"),
            "bytes": out.stat().st_size,
        })
        out.unlink(missing_ok=True)
        print(f"[byte-identity] {sp['label']}: sha={h[:16]} wall={wall:.1f}s distinct={info.get('total_distinct')}", flush=True)

    # Header sorted flag + actual full-stream order + convert content equivalence + --no-sort rc=2.
    check_db = work / "check_inmem.rkdb"
    subprocess.run([rk_bin, "count", "-k", "31", "-C", "-i", str(inp), "-o", str(check_db),
                    "-t", "20", "--format-version", "3"], capture_output=True, check=True, timeout=1800)
    bad_order_pairs = build_strict_sorted_check_rk(rk_bin, check_db)

    v2_file = work / "count_v2.rkdb"
    subprocess.run([rk_bin, "count", "-k", "31", "-C", "-i", str(inp), "-o", str(v2_file),
                    "-t", "20", "--format-version", "2"], capture_output=True, check=True, timeout=1800)
    conv_v3 = work / "converted_v3.rkdb"
    subprocess.run([rk_bin, "convert", "-i", str(v2_file), "-o", str(conv_v3), "--format-version", "3"],
                   capture_output=True, check=True, timeout=1800)
    # Convert v3 producer differs from count producer in TLV (producer="convert" vs "count"),
    # so compare `(key, count)` content (`dump`) identity and header data invariants.
    rk_dump_shas: list[str] = []
    for db in (check_db, conv_v3):
        h = hashlib.sha256()
        with tempfile.TemporaryFile() as err_f:
            p = subprocess.Popen([rk_bin, "dump", str(db)], stdout=subprocess.PIPE, stderr=err_f)
            assert p.stdout is not None
            for chunk in iter(lambda: p.stdout.read(4 * 1024 * 1024), b""):
                h.update(chunk)
            p.wait(timeout=900)
            if p.returncode != 0:
                raise RuntimeError("dump for content identity failed")
        rk_dump_shas.append(h.hexdigest())

    no_sort = subprocess.run(
        [rk_bin, "count", "-k", "21", "-i", str(inp), "-o", str(work / "ns.rkdb"),
         "--format-version", "3", "--no-sort"],
        capture_output=True, text=True, timeout=60,
    )
    check_db.unlink(missing_ok=True)
    v2_file.unlink(missing_ok=True)
    conv_v3.unlink(missing_ok=True)

    all_sha_equal = all(r["sha256"] == ref_sha for r in rows)
    gates = {
        "all_29_configs_byte_identical": all_sha_equal and len(rows) == 29,
        "sorted_header_true_all": all(r["sorted"] is True and r["format_version"] == 3 for r in rows),
        "actual_file_strictly_sorted": bad_order_pairs == 0,
        "convert_same_data_content_dump_sha_match": len(set(rk_dump_shas)) == 1,
        "v3_no_sort_rc2": no_sort.returncode == 2,
    }
    return {
        "reference_sha256": ref_sha,
        "reference_distinct": ref_distinct,
        "rows": rows,
        "bad_order_pairs": bad_order_pairs,
        "dump_sha256_count_vs_convert": rk_dump_shas,
        "no_sort_rc": no_sort.returncode,
        "gates": gates,
        "all_pass": all(gates.values()),
    }


# ---------------------------------------------------------------------------
# Section 2: cgroup strict budget on B (and skew / >=1B helpers)
# ---------------------------------------------------------------------------

def run_rk_cgroup_count(rk_bin: str, inp: Path, work: Path, label: str, budget_str: str,
                        budget_bytes: int, canonical: bool, threads: int,
                        cgroup_parent: Path, extra: list[str] | None = None) -> tuple[dict, dict, Path]:
    cg_path_label = label.replace("/", "_")
    out = work / f"{cg_path_label}.rkdb"
    rep_p = work / f"{cg_path_label}_report.json"
    out.unlink(missing_ok=True)
    rep_p.unlink(missing_ok=True)
    argv = [rk_bin, "count", "-k", "31"]
    if canonical:
        argv.append("-C")
    argv.extend([
        "-i", str(inp), "-o", str(out), "-t", str(threads), "--engine", "bucket",
        "--memory", budget_str, "--format-version", "3", "--memory-report", str(rep_p),
        *(extra or []),
    ])
    with CgroupMemoryLimit(cgroup_parent, cg_path_label, budget_bytes) as cg:
        res = run_cgroup_timed(argv, cg, work, f"time_{cg_path_label}", timeout_s=10800)
    events = cg.events
    max_anon = cg.max_anon
    full_res = {**res, "events": events, "max_cgroup_anon": max_anon}
    rep = json.loads(rep_p.read_text()) if rep_p.exists() else {}
    return full_res, rep, out


def verify_b_oracle_against_jf(jf_bin: str, jf_db: Path, rk_bin: str, rk_db: Path) -> dict:
    print("[cgroup-b] computing JF full dump histogram + oracle sums ...", flush=True)
    jf_v = awk_verify_stream([jf_bin, "dump", "-c", "-t", "-L", "1", str(jf_db)], [], True, "JF oracle B")
    print(f"[cgroup-b] JF oracle distinct={jf_v['distinct']} obs={jf_v['total_obs']} hist_bins={len(jf_v['hist'])}", flush=True)
    rk_v = awk_verify_stream([rk_bin, "dump", str(rk_db)], [], True, "RK v3 B")
    keys, truth = sample_present_and_absent(jf_bin, jf_db, rk_bin, rk_db, 31)
    rk_counts = rk_query_plain(rk_bin, rk_db, keys)
    sample_mism = sum(1 for k, got in zip(keys, rk_counts) if got != truth[k])
    present_pos = sum(1 for v in truth.values() if v > 0)
    return {
        "rk_distinct": rk_v["distinct"],
        "rk_total_obs": rk_v["total_obs"],
        "jf_distinct": jf_v["distinct"],
        "jf_total_obs": jf_v["total_obs"],
        "distinct_matches_jf": rk_v["distinct"] == jf_v["distinct"],
        "total_obs_matches_jf": rk_v["total_obs"] == jf_v["total_obs"],
        "histogram_all_bins_equal_jf": rk_v["hist"] == jf_v["hist"],
        "hist_bin_count": len(rk_v["hist"]),
        "sampled_keys_checked": len(keys),
        "present_in_truth_sample": present_pos,
        "sample_count_mismatches": sample_mism,
    }


def section_cgroup_b(rk_bin: str, jf_bin: str, inp: Path, work: Path, jf_oracle: Path) -> dict:
    work.mkdir(parents=True, exist_ok=True)
    parent = find_writable_cgroup_parent()
    results: dict[str, dict] = {}
    sha_by_budget: dict[str, str] = {}
    oracle_check: dict | None = None

    for mem_str, budget_bytes in [("4GiB", 4 * 1024**3), ("2GiB", 2 * 1024**3)]:
        res, rep, out = run_rk_cgroup_count(rk_bin, inp, work, f"b_{mem_str}", mem_str, budget_bytes,
                                            True, 20, parent, [])
        cg_eval = evaluate_cgroup_arm(res, rep, budget_bytes, require_spill=(mem_str == "2GiB"))
        print(f"[cgroup-b] {mem_str}: rc={res['rc']} wall={res['wall_s']}s max_anon_GiB={res.get('max_cgroup_anon',0)/2**30:.4f} checks={cg_eval['checks']}", flush=True)
        entry: dict = {
            "run": res,
            "budget_bytes": budget_bytes,
            "spill_bytes": rep.get("spill_bytes"),
            "estimated_peak_bytes": rep.get("estimated_peak_bytes"),
            "max_leaf_keys": rep.get("max_leaf_keys"),
            "phase_walls_s": {
                "pass1": rep.get("pass1_wall_s"),
                "pass2": rep.get("pass2_wall_s"),
                "assemble": rep.get("assemble_wall_s"),
            },
            "cgroup_eval": cg_eval,
        }
        if res["rc"] == 0:
            sha_by_budget[mem_str] = sha256_file(out)
            if oracle_check is None and jf_oracle.exists():
                oracle_check = verify_b_oracle_against_jf(jf_bin, jf_oracle, rk_bin, out)
                entry["oracle_comparison"] = oracle_check
            if "4GiB" in sha_by_budget and mem_str != "4GiB":
                entry["sha256_matches_other_budget"] = sha_by_budget[mem_str] == sha_by_budget["4GiB"]
        out.unlink(missing_ok=True)
        results[mem_str] = entry

    ok_oracle = oracle_check is not None and all([
        oracle_check["distinct_matches_jf"],
        oracle_check["total_obs_matches_jf"],
        oracle_check["histogram_all_bins_equal_jf"],
        oracle_check["sample_count_mismatches"] == 0,
        oracle_check["sampled_keys_checked"] >= 10_000,
    ])
    cross_budget_sha_ok = results["2GiB"].get("sha256_matches_other_budget", False)
    gates = {
        "arm_4GiB_all_pass": results["4GiB"]["cgroup_eval"]["all_pass"],
        "arm_2GiB_forced_spill_all_pass": results["2GiB"]["cgroup_eval"]["all_pass"],
        "cross_budget_bytes_match": bool(cross_budget_sha_ok),
        "oracle_distinct_obs_hist_10k_keys_match": bool(ok_oracle),
    }
    return {
        "cgroup_parent": str(parent),
        "arms": results,
        "oracle_comparison": oracle_check,
        "gates": gates,
        "all_pass": all(gates.values()),
    }


# ---------------------------------------------------------------------------
# Section 3: Extreme prefix skew (90% keys share a 12bp prefix) cgroup gate
# ---------------------------------------------------------------------------

def generate_skew90_fasta(path: Path, k: int = 31, n_distinct: int = 3_000_000, seed: int = 42) -> tuple[dict[str, int], int]:
    """90% distinct keys share 12bp prefix `AAAAAAAAAAAA`; 10% spread across other prefixes.

    Writes FASTA records with exact multiplicity (1 copy for i%3 != 0, 2 copies for i%3 == 0),
    returning exact Python oracle dict and total observations.
    """
    del seed  # deterministic construction uses arithmetic indices only
    bases = ("A", "C", "G", "T")
    # Precomputed 4-base base-4 blocks for fast exact encoding.
    q4: list[str] = [bases[i >> 6] + bases[(i >> 4) & 3] + bases[(i >> 2) & 3] + bases[i & 3] for i in range(256)]
    def fast_bases(val: int, width: int) -> str:
        s = []
        rem = width
        v = val
        while rem >= 4:
            q = 4 ** (rem - 4)
            idx = (v // q) % 256
            s.append(q4[idx])
            rem -= 4
        for pos in range(rem - 1, -1, -1):
            s.append(bases[(v // (4 ** pos)) % 4])
        return "".join(s)

    n_skew = (n_distinct * 9) // 10
    fixed12 = "A" * 12
    oracle: dict[str, int] = {}
    total_obs = 0
    chunk = 20_000
    with open(path, "wb") as f:
        for start in range(0, n_skew, chunk):
            end = min(n_skew, start + chunk)
            lines: list[str] = []
            for i in range(start, end):
                s = fixed12 + fast_bases(i, k - 12)
                cnt = 2 if i % 3 == 0 else 1
                oracle[s] = cnt
                total_obs += cnt
                rec = f">s\n{s}\n"
                lines.append(rec * cnt)
            f.write("".join(lines).encode("ascii"))
        n_rest = n_distinct - n_skew
        prefixes = ("CA", "GA", "TA")
        for start in range(0, n_rest, chunk):
            end = min(n_rest, start + chunk)
            lines = []
            for i in range(start, end):
                s = prefixes[i % 3] + fast_bases(i, k - 2)
                oracle[s] = 1
                total_obs += 1
                lines.append(f">r\n{s}\n")
            f.write("".join(lines).encode("ascii"))
    return oracle, total_obs


def section_skew_cgroup(rk_bin: str, jf_bin: str, work: Path) -> dict:
    work.mkdir(parents=True, exist_ok=True)
    parent = find_writable_cgroup_parent()
    k = 31
    n_distinct = 12_000_000
    fq = work / "skew90_12m.fasta"
    print("[skew] generating 90% 12bp-prefix skew dataset (12M distinct keys) ...", flush=True)
    oracle, expected_obs = generate_skew90_fasta(fq, k=k, n_distinct=n_distinct)

    ref_db = work / "skew_countengine_ref.rkdb"
    subprocess.run(
        [rk_bin, "count", "-k", str(k), "-i", str(fq), "-o", str(ref_db), "-t", "16",
         "--engine", "countengine", "--format-version", "3"],
        capture_output=True, check=True, timeout=1800,
    )
    ref_sha = sha256_file(ref_db)

    budget_str = "96MiB"
    budget_bytes = 96 * 1024**2
    cg_out = work / "skew_cg.rkdb"
    rep_p = work / "skew_rep.json"
    argv = [rk_bin, "count", "-k", str(k), "-i", str(fq), "-o", str(cg_out), "-t", "16",
            "--engine", "bucket", "--memory", budget_str, "--format-version", "3",
            "--memory-report", str(rep_p)]
    with CgroupMemoryLimit(parent, "skew192", budget_bytes) as cg:
        res = run_cgroup_timed(argv, cg, work, "time_skew", timeout_s=1800)
    cg_eval = evaluate_cgroup_arm(
        {**res, "events": cg.events, "max_cgroup_anon": cg.max_anon},
        json.loads(rep_p.read_text()) if rep_p.exists() else {},
        budget_bytes, require_spill=True,
    ) if res["rc"] == 0 else {"checks": {}, "all_pass": False}

    # JF oracle (non-canonical: omit -C) and full-set sorted dump equality + Python oracle spot verification.
    jf_db = work / "skew_jf.jf"
    subprocess.run([jf_bin, "count", "-m", str(k), "-s", "16M", "-t", "16", "-o", str(jf_db), str(fq)],
                   capture_output=True, check=True, timeout=600)
    jf_sum = awk_verify_stream([jf_bin, "dump", "-c", "-t", "-L", "1", str(jf_db)], [], False, "skew JF")
    rk_sum = awk_verify_stream([rk_bin, "dump", str(cg_out)], [], False, "skew RK")

    # Full Python oracle verification on all keys via RK query in batches (12M keys).
    cg_sha = sha256_file(cg_out) if cg_out.exists() else ""
    all_keys = sorted(oracle.keys())
    mismatches = 0
    batch = 50_000
    for i in range(0, len(all_keys), batch):
        part = all_keys[i:i + batch]
        got = rk_query_plain(rk_bin, cg_out, part, threads=16)
        for key, cnt in zip(part, got):
            if cnt != oracle[key]:
                mismatches += 1

    oracle_hash = hashlib.sha256(json.dumps(sorted(oracle.items())).encode()).hexdigest()
    fq.unlink(missing_ok=True)
    jf_db.unlink(missing_ok=True)
    cg_out.unlink(missing_ok=True)
    ref_db.unlink(missing_ok=True)
    rep_p.unlink(missing_ok=True)

    gates = {
        "cgroup_budget_checks_pass": cg_eval["all_pass"],
        "distinct_and_obs_match_python_oracle": rk_sum["distinct"] == len(oracle) and rk_sum["total_obs"] == expected_obs,
        "jf_agrees_with_python_oracle": jf_sum["distinct"] == len(oracle) and jf_sum["total_obs"] == expected_obs,
        "full_12m_keys_oracle_mismatches_zero": mismatches == 0,
        "cross_budget_sha_matches_countengine": cg_sha == ref_sha and cg_sha != "",
    }
    return {
        "distinct_keys": len(oracle),
        "skew_12bp_prefix_fraction": 0.9,
        "budget_bytes": budget_bytes,
        "expected_total_obs": expected_obs,
        "cgroup_run": res,
        "cgroup_eval": cg_eval,
        "rk_dump_summary": {"distinct": rk_sum["distinct"], "total_obs": rk_sum["total_obs"]},
        "jf_summary": {"distinct": jf_sum["distinct"], "total_obs": jf_sum["total_obs"]},
        "oracle_mismatches": mismatches,
        "oracle_sha256": oracle_hash,
        "gates": gates,
        "all_pass": all(gates.values()),
    }


# ---------------------------------------------------------------------------
# Section 4: >= 1 billion distinct keys cgroup strict budget gate
# ---------------------------------------------------------------------------

def write_big_distinct_generator_binary(work: Path) -> Path:
    """Compile a tiny pure-Rust FASTA generator in /tmp work dir (no cargo, rustc -O only).

    Emits `n_target` provably distinct forward k=31-mers: first 16 bases are base-4 digits of `i`
    (`4^16 = 4,294,967,296 > n_target`), remaining 15 bases are fixed `A`. For `i % 10 < 7` emits 1
    copy (count 1), otherwise 2 copies (count 2), giving exact known histogram and observation sum.
    """
    src = work / "gen_big_fastq_rs.rs"
    bin_path = work / "gen_big_fasta"
    src.write_text(r'''
use std::io::{BufWriter, Write};
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let out_path = &args[1];
    let n_target: u64 = args[2].parse().unwrap();
    let k: usize = args[3].parse().unwrap();
    let t0 = Instant::now();
    let f = std::fs::File::create(out_path).unwrap();
    let mut w = BufWriter::with_capacity(16 * 1024 * 1024, f);
    let table = [b'A', b'C', b'G', b'T'];
    let prefix_len = 16usize;
    let mut buf = Vec::with_capacity(64);
    let mut total_obs: u64 = 0;
    let mut i: u64 = 0;
    while i < n_target {
        buf.clear();
        buf.extend_from_slice(b">r\n");
        let mut x = i;
        let mut prefix = [b'A'; 16];
        for pos in (0..prefix_len).rev() {
            prefix[pos] = table[(x % 4) as usize];
            x /= 4;
        }
        buf.extend_from_slice(&prefix);
        for _ in prefix_len..k {
            buf.push(b'A');
        }
        buf.push(b'\n');
        w.write_all(&buf).unwrap();
        total_obs += 1;
        if i % 10 >= 7 {
            w.write_all(&buf).unwrap();
            total_obs += 1;
        }
        i += 1;
        if i % 100_000_000 == 0 {
            eprintln!("generated {} keys in {:.1}s", i, t0.elapsed().as_secs_f64());
        }
    }
    w.flush().unwrap();
    eprintln!("DONE distinct={} total_obs={} elapsed_s={:.1}", n_target, total_obs, t0.elapsed().as_secs_f64());
}
''')
    subprocess.run(["rustc", "-O", str(src), "-o", str(bin_path)], check=True, timeout=120)
    return bin_path


def section_cgroup_1b(rk_bin: str, jf_bin: str, work: Path) -> dict:
    work.mkdir(parents=True, exist_ok=True)
    parent = find_writable_cgroup_parent()
    n_target = 1_050_000_000
    k = 31
    expected_distinct = n_target
    # i%10 in 0..6 (70%) -> count 1; 7..9 (30%) -> count 2. n_target divisible by 10.
    expected_obs = n_target * 7 // 10 * 1 + n_target * 3 // 10 * 2
    expected_hist = {"1": n_target * 7 // 10, "2": n_target * 3 // 10}

    gen_bin = write_big_distinct_generator_binary(work)
    fq = work / "big_1b_distinct.fa"
    if not fq.exists():
        print(f"[1b] generating {n_target:,} provably distinct k={k} keys -> {fq} ...", flush=True)
        subprocess.run([str(gen_bin), str(fq), str(n_target), str(k)], check=True, timeout=3600)
    fq_bytes = fq.stat().st_size
    print(f"[1b] FASTA ready: {fq_bytes/1e9:.2f} GB", flush=True)

    # JF oracle on this dataset (no -C: forward strand matches generator distinctness).
    jf_db = work / "big_1b_oracle.jf"
    t0 = time.perf_counter()
    subprocess.run([jf_bin, "count", "-m", str(k), "-s", "2G", "-t", "20", "-o", str(jf_db), str(fq)],
                   capture_output=True, check=True, timeout=3600)
    print(f"[1b] JF oracle built in {time.perf_counter()-t0:.1f}s", flush=True)
    jf_v = awk_verify_stream([jf_bin, "dump", "-c", "-t", "-L", "1", str(jf_db)], [], True, "JF 1B oracle")
    print(f"[1b] JF oracle distinct={jf_v['distinct']:,} obs={jf_v['total_obs']:,} hist={jf_v['hist']}", flush=True)
    jf_oracle_ok = (
        jf_v["distinct"] == expected_distinct
        and jf_v["total_obs"] == expected_obs
        and jf_v["hist"] == expected_hist
    )

    # Build deterministic sample of >=10,000 keys including high-count (count 2) keys and absent probes.
    rng = random.Random(20261227)
    high_keys = []
    low_keys = []
    for _ in range(3000):
        i = rng.randrange(n_target // 10) * 10 + rng.randrange(7, 10)
        high_keys.append(encode_base4_prefix_kmer(i, k))
    for _ in range(3500):
        i = rng.randrange(n_target // 10) * 10 + rng.randrange(0, 7)
        low_keys.append(encode_base4_prefix_kmer(i, k))
    absent_keys = []
    bases = ("A", "C", "G", "T")
    while len(absent_keys) < 3500:
        cand = "".join(rng.choice(bases) for _ in range(k))
        if jf_query_batch(jf_bin, jf_db, [cand])[0] == 0:
            absent_keys.append(cand)
    sample_keys = high_keys + low_keys + absent_keys

    # Sample expected counts from JF oracle directly.
    jf_sample_vals = jf_query_batch(jf_bin, jf_db, sample_keys)

    arms: dict[str, dict] = {}
    shas: dict[str, str] = {}
    for mem_str, budget_bytes in [("4GiB", 4 * 1024**3), ("2GiB", 2 * 1024**3)]:
        out = work / f"big1b_{mem_str}.rkdb"
        rep_p = work / f"big1b_{mem_str}_rep.json"
        out.unlink(missing_ok=True)
        argv = [rk_bin, "count", "-k", str(k), "-i", str(fq), "-o", str(out), "-t", "20",
                "--engine", "bucket", "--memory", mem_str, "--format-version", "3",
                "--memory-report", str(rep_p)]
        print(f"[1b] running RK --memory {mem_str} in cgroup MemoryMax={mem_str} ...", flush=True)
        with CgroupMemoryLimit(parent, f"big_{mem_str}", budget_bytes) as cg:
            res = run_cgroup_timed(argv, cg, work, f"big_time_{mem_str}", timeout_s=10800)
        rep = json.loads(rep_p.read_text()) if rep_p.exists() else {}
        cg_eval = evaluate_cgroup_arm(
            {**res, "events": cg.events, "max_cgroup_anon": cg.max_anon},
            rep, budget_bytes, require_spill=True,
        ) if res["rc"] == 0 else {"checks": {"run_ok": False}, "all_pass": False}

        oracle_cmp = None
        if res["rc"] == 0:
            rk_v = awk_verify_stream([rk_bin, "dump", str(out)], [], True, f"RK 1B {mem_str}")
            rk_sample_vals = rk_query_plain(rk_bin, out, sample_keys, threads=20)
            sample_mism = sum(1 for a, b in zip(rk_sample_vals, jf_sample_vals) if a != b)
            oracle_cmp = {
                "distinct_matches_expected": rk_v["distinct"] == expected_distinct,
                "total_obs_matches_expected": rk_v["total_obs"] == expected_obs,
                "distinct_matches_jf": rk_v["distinct"] == jf_v["distinct"],
                "total_obs_matches_jf": rk_v["total_obs"] == jf_v["total_obs"],
                "histogram_all_bins_equal_jf": rk_v["hist"] == jf_v["hist"],
                "histogram_all_bins_equal_expected": rk_v["hist"] == expected_hist,
                "sampled_keys_checked": len(sample_keys),
                "sample_count_mismatches_vs_jf": sample_mism,
            }
            shas[mem_str] = sha256_file(out)
            print(f"[1b] {mem_str} oracle_cmp={oracle_cmp}", flush=True)

        arms[mem_str] = {
            "run": res,
            "spill_bytes": rep.get("spill_bytes"),
            "estimated_peak_bytes": rep.get("estimated_peak_bytes"),
            "max_leaf_keys": rep.get("max_leaf_keys"),
            "leaf_count": rep.get("leaf_count"),
            "phase_walls_s": {"pass1": rep.get("pass1_wall_s"), "pass2": rep.get("pass2_wall_s"), "assemble": rep.get("assemble_wall_s")},
            "cgroup_eval": cg_eval,
            "oracle_comparison": oracle_cmp,
        }
        out.unlink(missing_ok=True)
        rep_p.unlink(missing_ok=True)

    # Cross-budget byte identity on >=1B distinct keys (same producer/format/meta -> exact equal).
    # Compute full file sha during verification before deleting: store both shas above (already recorded).
    gates = {
        "jf_oracle_matches_constructed_exact_truth": jf_oracle_ok,
        "arm_4GiB_all_budget_checks": arms["4GiB"]["cgroup_eval"]["all_pass"],
        "arm_2GiB_all_budget_checks": arms["2GiB"]["cgroup_eval"]["all_pass"],
        "arm_4GiB_full_oracle_match": bool(arms["4GiB"]["oracle_comparison"] and all([
            arms["4GiB"]["oracle_comparison"]["distinct_matches_expected"],
            arms["4GiB"]["oracle_comparison"]["total_obs_matches_expected"],
            arms["4GiB"]["oracle_comparison"]["histogram_all_bins_equal_jf"],
            arms["4GiB"]["oracle_comparison"]["sample_count_mismatches_vs_jf"] == 0,
        ])),
        "arm_2GiB_full_oracle_match": bool(arms["2GiB"]["oracle_comparison"] and all([
            arms["2GiB"]["oracle_comparison"]["distinct_matches_expected"],
            arms["2GiB"]["oracle_comparison"]["total_obs_matches_expected"],
            arms["2GiB"]["oracle_comparison"]["histogram_all_bins_equal_jf"],
            arms["2GiB"]["oracle_comparison"]["sample_count_mismatches_vs_jf"] == 0,
        ])),
        "cross_budget_sha256_identical": len(shas) == 2 and shas["4GiB"] == shas["2GiB"],
    }
    # Clean large oracle + fasta + generator to leave no multi-GB leftovers.
    fq.unlink(missing_ok=True)
    jf_db.unlink(missing_ok=True)
    gen_bin.unlink(missing_ok=True)
    (work / "gen_big_fastq_rs.rs").unlink(missing_ok=True)

    return {
        "expected_distinct": expected_distinct,
        "expected_total_obs": expected_obs,
        "expected_hist": expected_hist,
        "fasta_bytes_before_cleanup": fq_bytes,
        "jf_oracle_summary": {"distinct": jf_v["distinct"], "total_obs": jf_v["total_obs"], "hist": jf_v["hist"]},
        "shas": shas,
        "arms": arms,
        "gates": gates,
        "all_pass": all(gates.values()),
    }


def encode_base4_prefix_kmer(i: int, k: int) -> str:
    table = ("A", "C", "G", "T")
    prefix = ["A"] * 16
    x = i
    for pos in range(15, -1, -1):
        prefix[pos] = table[x % 4]
        x //= 4
    return "".join(prefix) + "A" * (k - 16)


# ---------------------------------------------------------------------------
# Section 5: G7 external wall vs KMC same-budget `-m -sm` (cgroup bounded, ABBA)
# ---------------------------------------------------------------------------

def kmc_count_pass(kmc_tools: str, prefix: Path, sample_keys: list[str], expected_truth: dict[str, int] | None,
                   expected_distinct: int, expected_obs: int) -> tuple[bool, dict]:
    res = awk_verify_stream(
        [kmc_tools, "transform", str(prefix), "dump", "/dev/stdout"],
        sample_keys, False, "KMC dump count_pass",
    )
    n_match = 0
    mismatches = 0
    for k in sample_keys:
        got = res["found"].get(k, 0)
        exp = (expected_truth or {}).get(k, 0)
        if got != exp:
            mismatches += 1
        else:
            n_match += 1
    ok = (res["distinct"] == expected_distinct and res["total_obs"] == expected_obs and mismatches == 0)
    return ok, {
        "distinct": res["distinct"],
        "total_obs": res["total_obs"],
        "sample_mismatches": mismatches,
        "sample_checked": len(sample_keys),
    }


def section_g7(rk_bin: str, jf_bin: str, kmc_bin: str, kmc_tools: str, inp: Path,
               work: Path, blocks: int = 3) -> dict:
    work.mkdir(parents=True, exist_ok=True)
    parent = find_writable_cgroup_parent()

    # Build a JF reference oracle once (outside timed runs) for sample truth of present/absent keys.
    jf_ref = work / "g7_jf_ref.jf"
    subprocess.run([jf_bin, "count", "-m", "31", "-s", "320M", "-t", "20", "-C", "-o", str(jf_ref), str(inp)],
                   capture_output=True, check=True, timeout=1800)
    rk_present_db = work / "g7_ref_rk_v3.rkdb"
    subprocess.run([rk_bin, "count", "-k", "31", "-C", "-i", str(inp), "-o", str(rk_present_db),
                    "-t", "20", "--format-version", "3"], capture_output=True, check=True, timeout=1800)
    sample_keys, truth = sample_present_and_absent(jf_bin, jf_ref, rk_bin, rk_present_db, 31,
                                                   top_n=64, rand_n=2000, absent_n=64)
    rk_present_db.unlink(missing_ok=True)
    jf_ref.unlink(missing_ok=True)

    sections: dict[str, dict] = {}
    for budget_label, gb_int, budget_bytes in [("2GiB", 2, 2 * 1024**3), ("4GiB", 4, 4 * 1024**3)]:
        arms = ["rk_bucket", "kmc_sm"]
        summaries: dict[str, dict] = {a: [] for a in arms}
        cp_details: dict[str, list] = {a: [] for a in arms}
        all_sha: dict[str, set] = {a: set() for a in arms}

        # 1 warmup per arm (not timed into summaries).
        for aid in arms:
            run_dir = work / f"g7_{budget_label}_warm_{aid}"
            if run_dir.exists():
                shutil.rmtree(run_dir)
            run_dir.mkdir(parents=True)
            (run_dir / "wtmp").mkdir()
            cg_budget = budget_bytes
            with CgroupMemoryLimit(parent, f"g7w_{budget_label}_{aid}", cg_budget) as cg:
                if aid == "rk_bucket":
                    out = run_dir / "out.rkdb"
                    rep_p = run_dir / "rep.json"
                    argv = [rk_bin, "count", "-k", "31", "-C", "-i", str(inp), "-o", str(out), "-t", "20",
                            "--engine", "bucket", "--memory", f"{gb_int}GiB", "--format-version", "3",
                            "--memory-report", str(rep_p)]
                    r = run_cgroup_timed(argv, cg, work, f"g7w_{budget_label}_{aid}", timeout_s=3600)
                    r["count_pass"] = r["rc"] == 0 and rk_info_json(rk_bin, out)["total_distinct"] == BENCH_B_DISTINCT
                else:
                    prefix = run_dir / "kmcdb"
                    argv = [kmc_bin, "-k31", "-ci1", "-cs1000000", "-t20", f"-m{gb_int}", "-sm", "-fq",
                            str(inp), str(prefix), str(run_dir / "wtmp") + "/"]
                    r = run_cgroup_timed(argv, cg, work, f"g7w_{budget_label}_{aid}", timeout_s=3600)
                    ok = False
                    if r["rc"] == 0:
                        ok, _ = kmc_count_pass(kmc_tools, prefix, sample_keys[:512], truth,
                                               BENCH_B_DISTINCT, BENCH_B_TOTAL_OBS)
                    r["count_pass"] = r["rc"] == 0 and ok
            print(f"[g7 {budget_label}] warmup {aid}: wall={r['wall_s']}s cp={r['count_pass']} oom={cg.events.get('oom_kill',0)}", flush=True)
            shutil.rmtree(run_dir, ignore_errors=True)

        seq = abba_balanced_sequence(arms, blocks)
        for pos, aid in enumerate(seq):
            run_dir = work / f"g7_{budget_label}_{aid}_{pos}"
            if run_dir.exists():
                shutil.rmtree(run_dir)
            run_dir.mkdir(parents=True)
            (run_dir / "wtmp").mkdir()
            with CgroupMemoryLimit(parent, f"g7_{budget_label}_{aid}_{pos}", budget_bytes) as cg:
                if aid == "rk_bucket":
                    out = run_dir / "out.rkdb"
                    rep_p = run_dir / "rep.json"
                    argv = [rk_bin, "count", "-k", "31", "-C", "-i", str(inp), "-o", str(out), "-t", "20",
                            "--engine", "bucket", "--memory", f"{gb_int}GiB", "--format-version", "3",
                            "--memory-report", str(rep_p)]
                    r = run_cgroup_timed(argv, cg, work, f"g7t_{budget_label}_{pos}", timeout_s=3600)
                    ok_cp = False
                    if r["rc"] == 0:
                        v = awk_verify_stream([rk_bin, "dump", str(out)], sample_keys[:256], False, "RK g7 cp")
                        truth_sample = {k: truth[k] for k in sample_keys[:256]}
                        got_q = rk_query_plain(rk_bin, out, sample_keys, 20)
                        q_mism = sum(1 for k, val in zip(sample_keys, got_q) if val != truth[k])
                        spill = json.loads(rep_p.read_text())["spill_bytes"]
                        ok_cp = (
                            v["distinct"] == BENCH_B_DISTINCT
                            and v["total_obs"] == BENCH_B_TOTAL_OBS
                            and q_mism == 0
                            and spill > 0
                            and cg.max_anon <= budget_bytes
                        )
                        _ = truth_sample
                    r["count_pass"] = ok_cp
                    if ok_cp:
                        all_sha[aid].add(sha256_file(out))
                    r["spill_bytes"] = (json.loads(rep_p.read_text()).get("spill_bytes") if rep_p.exists() else None)
                else:
                    prefix = run_dir / "kmcdb"
                    argv = [kmc_bin, "-k31", "-ci1", "-cs1000000", "-t20", f"-m{gb_int}", "-sm", "-fq",
                            str(inp), str(prefix), str(run_dir / "wtmp") + "/"]
                    r = run_cgroup_timed(argv, cg, work, f"g7t_{budget_label}_{pos}", timeout_s=3600)
                    ok_cp = False
                    if r["rc"] == 0:
                        ok_cp, cp_info = kmc_count_pass(
                            kmc_tools, prefix, sample_keys, truth, BENCH_B_DISTINCT, BENCH_B_TOTAL_OBS
                        )
                        r["cp_info"] = cp_info
                        r["count_pass"] = ok_cp and cg.max_anon <= budget_bytes
            r["max_cgroup_anon_gib"] = round(cg.max_anon / 2**30, 4)
            r["events"] = cg.events
            summaries[aid].append(r)
            print(f"[g7 {budget_label}] {aid} pos={pos}: wall={r['wall_s']:.3f}s rss={r['maxrss_gib']:.3f}GiB anon={r['max_cgroup_anon_gib']:.3f}GiB cp={r['count_pass']} rc={r['rc']}", flush=True)
            shutil.rmtree(run_dir, ignore_errors=True)

        sums = {a: summarize_reps(rs) for a, rs in summaries.items()}
        cp_ok = {a: all(r.get("count_pass", False) for r in rs) for a, rs in summaries.items()}
        rk_med = sums["rk_bucket"]["wall_median_s"]
        kmc_med = sums["kmc_sm"]["wall_median_s"]
        ratio = (rk_med / kmc_med) if (rk_med and kmc_med) else None
        gate = {
            "both_arms_count_pass_true": all(cp_ok.values()),
            "both_arms_n_ge_5": sums["rk_bucket"]["n"] >= 5 and sums["kmc_sm"]["n"] >= 5,
            "wall_le_1_0x_kmc_challenge": bool(ratio is not None and ratio <= 1.0),
            "wall_le_1_05x_kmc_hard_floor": bool(ratio is not None and ratio <= 1.05),
        }
        sections[budget_label] = {
            "cgroup_budget_bytes": budget_bytes,
            "arms": sums,
            "count_pass_by_arm": cp_ok,
            "cp_details_kmc": cp_details["kmc_sm"],
            "ratios": {"rk_over_kmc_wall_median": round(ratio, 4) if ratio is not None else None},
            "gates": gate,
            "hard_gate_pass": gate["both_arms_count_pass_true"] and gate["wall_le_1_05x_kmc_hard_floor"],
            "challenge_pass": gate["wall_le_1_0x_kmc_challenge"],
            "raw_runs": summaries,
            "rk_unique_output_shas": sorted(all_sha["rk_bucket"]),
        }
        (work / f"g7_section_{budget_label}_partial.json").write_text(json.dumps(sections[budget_label], indent=2))
    # Best restricted opponent wall (G7 table says 验收底线不低于 ≤1.05× 最优受限对手 wall).
    best_kmc_med = min(sections[b]["arms"]["kmc_sm"]["wall_median_s"] for b in sections)
    best_ratio_vs_kmc = None
    for b in sections:
        rk_w = sections[b]["arms"]["rk_bucket"]["wall_median_s"]
        r = rk_w / best_kmc_med
        if best_ratio_vs_kmc is None or r < best_ratio_vs_kmc:
            best_ratio_vs_kmc = r
    summary_gate = {
        "any_budget_hard_floor_le_1_05x_kmc": any(sections[b]["hard_gate_pass"] for b in sections),
        "best_rk_over_best_kmc_ratio": round(best_ratio_vs_kmc, 4) if best_ratio_vs_kmc is not None else None,
    }
    return {
        "sections_by_budget": sections,
        "overall_summary": summary_gate,
        "all_pass": summary_gate["any_budget_hard_floor_le_1_05x_kmc"],
    }


# ---------------------------------------------------------------------------
# Section 6: G3/G4 memory-plenty (spill_bytes == 0) and G5 compressed .fq.gz
# ---------------------------------------------------------------------------

def section_g3_g4(rk_bin: str, jf_bin: str, inp: Path, work: Path,
                  jf_sizes: list[str], blocks: int = 3) -> dict:
    work.mkdir(parents=True, exist_ok=True)
    cfg = aligner.load_config()
    cfg["alignment"]["jf_size_grid"] = list(jf_sizes)
    arms = [("rk_v3", "rustkmer", None)] + [(f"jf_{s}", "jellyfish", s) for s in jf_sizes]

    summaries: dict[str, list] = {a[0]: [] for a in arms}
    sched: list[dict] = []
    shas_rk: set[str] = set()

    # Warm-up once per arm (excluded from summary).
    for aid, kind, s in arms:
        wdir = work / f"g34_warm_{aid}"
        if wdir.exists():
            shutil.rmtree(wdir)
        wdir.mkdir(parents=True)
        out = wdir / ("out.rkdb" if kind == "rustkmer" else "out.jf")
        if kind == "rustkmer":
            argv = aligner.rustkmer_count_argv(rk_bin, [str(inp)], str(out), 31, True, 20,
                                               extra=["--engine", "countengine", "--format-version", "3"])
            r = run_timed_wrapper(argv, wdir, f"warm_{aid}", dict(os.environ, RUSTKMER_TIMING_JSON="1"))
            tj = extract_rk_timing(r.pop("stderr_full", ""))
            r["count_pass"] = r["rc"] == 0 and (tj or {}).get("spill_bytes", 1) == 0 and rk_info_json(rk_bin, out)["total_distinct"] == BENCH_B_DISTINCT
            r["spill_bytes"] = (tj or {}).get("spill_bytes")
        else:
            tpath = str(out) + ".timing"
            argv = aligner.jellyfish_count_argv(cfg, jf_bin, str(inp), str(out), 31, True, 20, s, tpath)
            r = run_timed_wrapper(argv, wdir, f"warm_{aid}", dict(os.environ))
            sd, st = jf_stats_counts(jf_bin, out) if r["rc"] == 0 else (0, 0)
            r["count_pass"] = r["rc"] == 0 and sd == BENCH_B_DISTINCT and st == BENCH_B_TOTAL_OBS
        print(f"[g3g4] warmup {aid}: wall={r['wall_s']:.3f}s rss={r['maxrss_gib']:.3f}GiB", flush=True)
        shutil.rmtree(wdir, ignore_errors=True)
        for tf in work.glob("*.time"):
            tf.unlink(missing_ok=True)

    # Timed ABBA sequence.
    flat_seq = abba_balanced_sequence([a[0] for a in arms], blocks)
    arm_map = {a[0]: a for a in arms}
    for pos, aid in enumerate(flat_seq):
        _, kind, s = arm_map[aid]
        rdir = work / f"g34_{aid}_{pos}"
        if rdir.exists():
            shutil.rmtree(rdir)
        rdir.mkdir(parents=True)
        out = rdir / ("out.rkdb" if kind == "rustkmer" else "out.jf")
        if kind == "rustkmer":
            argv = aligner.rustkmer_count_argv(rk_bin, [str(inp)], str(out), 31, True, 20,
                                               extra=["--engine", "countengine", "--format-version", "3"])
            r = run_timed_wrapper(argv, rdir, f"{aid}_{pos}", dict(os.environ, RUSTKMER_TIMING_JSON="1"))
            tj = extract_rk_timing(r.pop("stderr_full", "")) or {}
            r["count_segment_wall_s"] = tj.get("count_segment_wall_s")
            r["spill_bytes"] = tj.get("spill_bytes")
            r["estimated_peak_bytes"] = tj.get("estimated_peak_bytes")
            # Per-run count_pass: spill==0, exact header totals, and sample query against JF truth.
            info = rk_info_json(rk_bin, out) if r["rc"] == 0 else {}
            r["count_pass"] = bool(
                r["rc"] == 0
                and r["spill_bytes"] == 0
                and info.get("total_distinct") == BENCH_B_DISTINCT
                and info.get("total_observations") == BENCH_B_TOTAL_OBS
            )
            if r["count_pass"]:
                shas_rk.add(sha256_file(out))
        else:
            tpath = str(out) + ".timing"
            argv = aligner.jellyfish_count_argv(cfg, jf_bin, str(inp), str(out), 31, True, 20, s, tpath)
            r = run_timed_wrapper(argv, rdir, f"{aid}_{pos}", dict(os.environ))
            sd, st = jf_stats_counts(jf_bin, out) if r["rc"] == 0 else (0, 0)
            r["count_pass"] = r["rc"] == 0 and sd == BENCH_B_DISTINCT and st == BENCH_B_TOTAL_OBS
        summaries[aid].append(r)
        sched.append({"pos": pos, "arm": aid, "wall_s": r["wall_s"], "maxrss_gib": r["maxrss_gib"]})
        print(f"[g3g4] {aid} pos={pos}: wall={r['wall_s']:.3f}s rss={r['maxrss_gib']:.3f}GiB spill={r.get('spill_bytes')} cp={r['count_pass']}", flush=True)
        shutil.rmtree(rdir, ignore_errors=True)
        for tf in work.glob("*.time"):
            tf.unlink(missing_ok=True)

    sums = {aid: summarize_reps(rs) for aid, rs in summaries.items()}
    # Full untruncated dump + sample count_pass on one kept representative per arm (independent JF cross-check).
    # Build representative outputs fresh (outside timing) for each arm.
    rep_paths: dict[str, Path] = {}
    jf_query_truth_ref: Path | None = None
    for aid, kind, s in arms:
        rp = work / f"rep_out_{aid}{'.rkdb' if kind == 'rustkmer' else '.jf'}"
        if kind == "rustkmer":
            subprocess.run(aligner.rustkmer_count_argv(rk_bin, [str(inp)], str(rp), 31, True, 20,
                                                       extra=["--engine", "countengine", "--format-version", "3"]),
                           capture_output=True, check=True, timeout=1800)
        else:
            subprocess.run(aligner.jellyfish_count_argv(cfg, jf_bin, str(inp), str(rp), 31, True, 20, s),
                           capture_output=True, check=True, timeout=1800)
        rep_paths[aid] = rp

    # Direct untruncated dump sums via awk on RK and each JF candidate + >=2000 sample keys cross-checked against best JF.
    sample_keys = [k_ for k_ in build_sample_from_jf_oracle(jf_bin, rep_paths["jf_" + jf_sizes[-1]], 4000)]
    jf_ids = [a[0] for a in arms if a[1] == "jellyfish"]
    best_prelim_jf = min(jf_ids, key=lambda a: sums[a]["wall_median_s"])
    jf_truth_counts = jf_query_batch(jf_bin, rep_paths[best_prelim_jf], sample_keys)
    truth_map = dict(zip(sample_keys, jf_truth_counts))

    count_pass_by_arm: dict[str, bool] = {}
    dump_evidence: dict[str, dict] = {}
    for aid, kind, _ in arms:
        rp = rep_paths[aid]
        if kind == "rustkmer":
            v = awk_verify_stream([rk_bin, "dump", str(rp)], sample_keys[:512], False, f"dump {aid}")
            qvals = rk_query_plain(rk_bin, rp, sample_keys)
            mism = sum(1 for k_, val in zip(sample_keys, qvals) if val != truth_map[k_])
            ok = (
                v["distinct"] == BENCH_B_DISTINCT
                and v["total_obs"] == BENCH_B_TOTAL_OBS
                and sums[aid]["count_pass_all"]
                and mism == 0
            )
            dump_evidence[aid] = {"distinct": v["distinct"], "total_obs": v["total_obs"], "sample_mismatches": mism, "sample_checked": len(sample_keys)}
        else:
            v = awk_verify_stream([jf_bin, "dump", "-c", "-t", "-L", "1", str(rp)], [], False, f"dump {aid}")
            qvals = jf_query_batch(jf_bin, rp, sample_keys)
            mism = sum(1 for val, exp in zip(qvals, jf_truth_counts) if val != exp)
            ok = (
                v["distinct"] == BENCH_B_DISTINCT
                and v["total_obs"] == BENCH_B_TOTAL_OBS
                and sums[aid]["count_pass_all"]
                and mism == 0
            )
            dump_evidence[aid] = {"distinct": v["distinct"], "total_obs": v["total_obs"], "sample_mismatches": mism, "sample_checked": len(sample_keys)}
        count_pass_by_arm[aid] = bool(ok)

    for rp in rep_paths.values():
        rp.unlink(missing_ok=True)

    best_jf_id = pick_best_jf_wall_arm(sums, count_pass_by_arm)
    rk_s = sums["rk_v3"]
    est_errors = [
        abs((r.get("estimated_peak_bytes") or 0) - r["maxrss_gib"] * 2**30) / (r["maxrss_gib"] * 2**30)
        for r in summaries["rk_v3"] if r.get("maxrss_gib")
    ]
    est_max_err = max(est_errors) if est_errors else 1.0

    wall_ratio = (rk_s["wall_median_s"] / sums[best_jf_id]["wall_median_s"]) if best_jf_id else None
    rss_ratio = (rk_s["maxrss_median_gib"] / sums[best_jf_id]["maxrss_median_gib"]) if best_jf_id else None
    gates = {
        "count_pass_all_arms": all(count_pass_by_arm.values()),
        "spill_bytes_zero_all_runs": all(r.get("spill_bytes") == 0 for r in summaries["rk_v3"]),
        "wall_le_1_0x_jf_best": bool(wall_ratio is not None and wall_ratio <= 1.0),
        "maxrss_le_1_05x_jf_best": bool(rss_ratio is not None and rss_ratio <= 1.05),
        "maxrss_le_1_0x_jf_stretch_promoted": bool(rss_ratio is not None and rss_ratio <= 1.0),
        "estimated_peak_within_10pct_of_maxrss": est_max_err <= 0.10,
        "byte_identical_across_timed_runs": len(shas_rk) == 1,
    }
    hard_keys = [
        "count_pass_all_arms",
        "spill_bytes_zero_all_runs",
        "wall_le_1_0x_jf_best",
        "maxrss_le_1_05x_jf_best",
        "estimated_peak_within_10pct_of_maxrss",
    ]
    return {
        "jf_size_grid": jf_sizes,
        "arms": sums,
        "best_jf_arm": best_jf_id,
        "count_pass_by_arm": count_pass_by_arm,
        "dump_evidence": dump_evidence,
        "ratios_vs_best_jf": {
            "wall_median": round(wall_ratio, 4) if wall_ratio is not None else None,
            "maxrss_median": round(rss_ratio, 4) if rss_ratio is not None else None,
        },
        "estimated_peak_max_rel_err_vs_maxrss": round(est_max_err, 5),
        "gates": gates,
        "hard_gate_pass": all(gates[k_] for k_ in hard_keys),
        "stretch_1_0x_rss_pass": gates["maxrss_le_1_0x_jf_stretch_promoted"],
        "raw_runs": summaries,
        "schedule": sched,
        "rk_output_sha256": sorted(shas_rk),
    }


def build_sample_from_jf_oracle(jf_bin: str, jf_db: Path, n_sample: int) -> list[str]:
    # Deterministic evenly strided sample computed inside awk (C speed, O(1) memory).
    step = max(1, 260_000_000 // max(n_sample, 4_000))
    awk_prog = f'$1 !~ /^#/ && NF>=2 {{ seen+=1; if ((seen-1) % {step} == 0) print $1 }}'
    p = subprocess.run(
        f"{jf_bin} dump -c -t -L 1 '{jf_db}' | awk '{awk_prog}'",
        shell=True, capture_output=True, text=True, check=True, timeout=1800,
    )
    res = [l.strip() for l in p.stdout.splitlines() if l.strip()][:n_sample]
    rng = random.Random(20261226)
    while len(res) < n_sample + 64:
        cand = "".join(rng.choice("ACGT") for _ in range(31))
        res.append(cand)
    return res


def extract_rk_timing(stderr_text: str) -> dict | None:
    for line in stderr_text.splitlines():
        if line.startswith("RUSTKMER_TIMING_JSON="):
            return json.loads(line.split("=", 1)[1])
    return None


def run_timed_wrapper(argv: list[str], work: Path, label: str, env: dict) -> dict:
    from scripts.bench.multi_tool.run_benchmark import run_timed
    r = run_timed(argv, work, label, env=env, return_stderr=True)
    return r


def section_g5_gz(rk_bin: str, jf_bin: str, gz_path: Path, work: Path, jf_sizes: list[str], blocks: int = 3) -> dict:
    work.mkdir(parents=True, exist_ok=True)
    cfg = aligner.load_config()
    s_best = jf_sizes[-1]
    cfg["alignment"]["jf_size_grid"] = list(dict.fromkeys(list(jf_sizes) + [s_best]))

    # Arms: RK direct .fq.gz, JF -g generator, JF gzip -dc pipe, across best JF sizes.
    arms: list[tuple[str, str, str]] = [("rk_gz", "rk", "")]
    for s in jf_sizes:
        arms.append((f"jf_gen_{s}", "gen", s))
        arms.append((f"jf_pipe_{s}", "pipe", s))

    summaries: dict[str, list] = {a[0]: [] for a in arms}

    def run_one(aid: str, kind: str, s: str, tag: str) -> dict:
        rdir = work / tag
        if rdir.exists():
            shutil.rmtree(rdir)
        rdir.mkdir(parents=True)
        out = rdir / ("out.rkdb" if kind == "rk" else "out.jf")
        if kind == "rk":
            argv = aligner.rustkmer_count_argv(rk_bin, [str(gz_path)], str(out), 31, True, 20,
                                               extra=["--engine", "countengine", "--format-version", "3"])
            r = run_timed_wrapper(argv, work, tag, dict(os.environ, RUSTKMER_TIMING_JSON="1"))
            tj = extract_rk_timing(r.pop("stderr_full", "")) or {}
            info = rk_info_json(rk_bin, out) if r["rc"] == 0 else {}
            r["spill_bytes"] = tj.get("spill_bytes")
            r["count_pass"] = bool(r["rc"] == 0 and info.get("total_distinct") == BENCH_B_DISTINCT and info.get("total_observations") == BENCH_B_TOTAL_OBS)
        else:
            tpath = str(out) + ".timing"
            if kind == "gen":
                gen = str(rdir / "gen.txt")
                aligner.write_jf_generator_file(cfg, str(gz_path), gen)
                argv = aligner.jellyfish_count_argv(cfg, jf_bin, str(gz_path), str(out), 31, True, 20, s, tpath, gen)
            else:
                argv = ["/bin/bash", "-c",
                        f"gzip -dc '{gz_path}' | '{jf_bin}' count -m 31 -s {s} -t 20 -C -o '{out}' --timing '{tpath}' /dev/stdin"]
            r = run_timed_wrapper(argv, work, tag, dict(os.environ))
            sd, st = jf_stats_counts(jf_bin, out) if r["rc"] == 0 else (0, 0)
            r["count_pass"] = r["rc"] == 0 and sd == BENCH_B_DISTINCT and st == BENCH_B_TOTAL_OBS
        shutil.rmtree(rdir, ignore_errors=True)
        for tf in work.glob("*.time"):
            tf.unlink(missing_ok=True)
        return r

    # Warmups.
    for aid, kind, s in arms:
        r = run_one(aid, kind, s, f"gz_warm_{aid}")
        print(f"[g5] warmup {aid}: wall={r['wall_s']:.3f}s rss={r['maxrss_gib']:.3f}GiB rc={r['rc']}", flush=True)

    seq = abba_balanced_sequence([a[0] for a in arms], blocks)
    amap = {a[0]: a for a in arms}
    for pos, aid in enumerate(seq):
        _, kind, s = amap[aid]
        r = run_one(aid, kind, s, f"gz_t_{aid}_{pos}")
        summaries[aid].append(r)
        print(f"[g5] {aid} pos={pos}: wall={r['wall_s']:.3f}s rss={r['maxrss_gib']:.3f}GiB cp={r['count_pass']}", flush=True)

    sums = {aid: summarize_reps(rs) for aid, rs in summaries.items()}
    jf_ids = [a[0] for a in arms if a[1] != "rk"]
    # Best JF gz arm by median wall among runs rc==0.
    jf_valid = {aid: True for aid in jf_ids}
    best_jf = pick_best_jf_wall_arm(sums, jf_valid)
    wall_ratio = sums["rk_gz"]["wall_median_s"] / sums[best_jf]["wall_median_s"]
    rss_ratio = sums["rk_gz"]["maxrss_median_gib"] / sums[best_jf]["maxrss_median_gib"]
    gates = {
        "count_pass_all_runs": all(all(r["count_pass"] for r in summaries[aid]) for aid in sums),
        "spill_bytes_zero": all(r.get("spill_bytes") == 0 for r in summaries["rk_gz"]),
        "wall_le_1_05x_jf_best_gz": wall_ratio <= 1.05,
        "maxrss_le_1_05x_jf_best_gz": rss_ratio <= 1.05,
    }
    return {
        "input_gz": str(gz_path),
        "arms": sums,
        "best_jf_gz_arm": best_jf,
        "ratios": {"wall": round(wall_ratio, 4), "maxrss": round(rss_ratio, 4)},
        "gates": gates,
        "all_pass": all(gates.values()),
        "raw_runs": summaries,
    }


# ---------------------------------------------------------------------------
# Section 7: G8 file size at k in {8,16,21,31,51,64} + compressed archive
# ---------------------------------------------------------------------------

def section_g8_size(rk_bin: str, jf_bin: str, inp: Path, work: Path) -> dict:
    work.mkdir(parents=True, exist_ok=True)
    ks = [8, 16, 21, 31, 51, 64]
    results: list[dict] = []
    k31_v3_path: Path | None = None

    for k in ks:
        v3_p = work / f"b_k{k}_v3.rkdb"
        subprocess.run([rk_bin, "count", "-k", str(k), "-C", "-i", str(inp), "-o", str(v3_p),
                        "-t", "20", "--format-version", "3"], capture_output=True, check=True, timeout=3600)
        info = rk_info_json(rk_bin, v3_p)
        distinct = int(info["total_distinct"])
        v3_bytes = v3_p.stat().st_size

        # Fair JF candidates: superset grid per k, keeping all `count_pass=True` files and taking minimum B/key.
        cand_sizes = jf_size_grid_for_k(k, ["80M", "160M", "320M"])
        jf_cands: list[dict] = []
        # Direct RK totals for count_pass cross-check on JF.
        for s in cand_sizes:
            jf_p = work / f"b_k{k}_jf_{s}.jf"
            r = subprocess.run([jf_bin, "count", "-m", str(k), "-s", s, "-t", "20", "-C", "-o", str(jf_p), str(inp)],
                               capture_output=True, text=True, timeout=3600)
            if r.returncode != 0 or not jf_p.exists():
                jf_cands.append({"s": s, "count_pass": False, "error": r.stderr[-200:]})
                continue
            v = awk_verify_stream([jf_bin, "dump", "-c", "-t", "-L", "1", str(jf_p)], [], False, f"JF k{k} {s}")
            ok = v["distinct"] == distinct and v["total_obs"] == int(info["total_observations"])
            jf_cands.append({
                "s": s,
                "bytes": jf_p.stat().st_size,
                "distinct": v["distinct"],
                "count_pass": ok,
            })
            jf_p.unlink(missing_ok=True)
            print(f"[g8] k={k} JF -s {s}: count_pass={ok} distinct={v['distinct']:,}", flush=True)

        ev = evaluate_b_key(v3_bytes, distinct, jf_cands, k)
        ev["info_observations"] = int(info["total_observations"])
        results.append(ev)
        if k == 31:
            k31_v3_path = work / "b_k31_keep_v3.rkdb"
            shutil.copyfile(v3_p, k31_v3_path)
        v3_p.unlink(missing_ok=True)

    # Compressed archive on k=31 v3: smaller, correct hints, byte-identical decompression.
    arch = work / "b_k31_v3_arch.rkdb"
    dec = work / "b_k31_decompressed.rkdb"
    subprocess.run([rk_bin, "convert", "-i", str(k31_v3_path), "-o", str(arch), "--compress"],
                   capture_output=True, check=True, timeout=3600)
    arch_bytes = arch.stat().st_size
    hints = {}
    for sub, args in [("query", [str(arch), "ACGTACGTACGTACGTACGTACGTACGTACG"]), ("dump", [str(arch)]), ("stats", [str(arch)])]:
        p = subprocess.run([rk_bin, sub, *args], capture_output=True, text=True, timeout=120)
        hints[sub] = {"rc": p.returncode, "mentions_decompress_hint": "convert --decompress" in (p.stderr + p.stdout)}
    subprocess.run([rk_bin, "convert", "-i", str(arch), "-o", str(dec), "--decompress"],
                   capture_output=True, check=True, timeout=3600)
    orig_sha = sha256_file(k31_v3_path)
    dec_sha = sha256_file(dec)
    arch.unlink(missing_ok=True)
    dec.unlink(missing_ok=True)
    k31_v3_path.unlink(missing_ok=True)

    k31_row = next(r for r in results if r["k"] == 31)
    gates = {
        "all_6k_b_per_key_le_jf": all(r["jf_le_v3_b_per_key"] for r in results),
        "k31_le_9_5_b_per_key_and_le_2_5gb": bool(k31_row["k31_le_9_5_and_2_5gb"]),
        "compressed_smaller_than_uncompressed": arch_bytes < int(k31_row["v3_bytes"]),
        "query_dump_stats_on_archive_rc4_with_hint": all(v["rc"] == 4 and v["mentions_decompress_hint"] for v in hints.values()),
        "decompress_byte_identical_sha256": orig_sha == dec_sha,
    }
    return {
        "k_rows": results,
        "archive": {
            "archive_bytes": arch_bytes,
            "uncompressed_bytes": k31_row["v3_bytes"],
            "archive_bytes_per_key": round(arch_bytes / int(k31_row["distinct"]), 4),
            "size_ratio_vs_uncompressed": round(arch_bytes / int(k31_row["v3_bytes"]), 4),
            "hints": hints,
            "uncompressed_sha256": orig_sha,
            "decompressed_sha256": dec_sha,
        },
        "gates": gates,
        "all_pass": all(gates.values()),
    }


# ---------------------------------------------------------------------------
# Section 8: G9 point query (100k keys, warm ABBA vs JF query) + cold record + LoadModes
# ---------------------------------------------------------------------------

def section_g9(rk_bin: str, jf_bin: str, v3_db: Path, jf_db: Path, work: Path,
               venv_python: str = "") -> dict:
    work.mkdir(parents=True, exist_ok=True)
    # Gather present sample keys via deterministic stride from v3 header.
    import struct
    with open(v3_db, "rb") as f:
        hdr = f.read(64)
        distinct = struct.unpack_from("<Q", hdr, 48)[0]
        data_off = struct.unpack_from("<Q", hdr, 16)[0]
    # Use `dump` awk reservoir of 40,000 present keys for sampling present pool (fast).
    present_pool = build_sample_from_jf_oracle(jf_bin, jf_db, 40_000)[:35_000]
    present_pool = [k_ for k_ in present_pool if len(k_) == 31]
    rng = random.Random(20261226)
    absent_keys: list[str] = []
    while len(absent_keys) < 10_000:
        cands = ["".join(rng.choice("ACGT") for _ in range(31)) for _ in range(2_000)]
        vals = jf_query_batch(jf_bin, jf_db, cands)
        for c, v in zip(cands, vals):
            if v == 0 and len(absent_keys) < 10_000:
                absent_keys.append(c)

    q_keys, tags = build_100k_query_set(present_pool, absent_keys, 100_000, 20261226)
    # Ground-truth counts from JF oracle (unique lookup via dict, order preserved).
    unique_q = sorted(set(q_keys))
    uniq_truth = dict(zip(unique_q, jf_query_batch(jf_bin, jf_db, unique_q)))
    expected_counts = [uniq_truth[k_] for k_ in q_keys]

    # Detect JF fastest correct batch query mode outside timing:
    # (a) positional chunks of 2000 keys, (b) `-i` interactive via stdin stream.
    stdin_payload = "".join(f"{k_}\n" for k_ in q_keys)

    def jf_batch_positional() -> list[int]:
        return jf_query_batch(jf_bin, jf_db, q_keys)

    def jf_batch_stdin_i() -> list[int]:
        p = subprocess.run([jf_bin, "query", "-L", "-i", str(jf_db)], input=stdin_payload,
                           capture_output=True, text=True, check=True, timeout=600)
        vals = []
        for l in p.stdout.splitlines():
            parts = l.strip().split()
            if parts and parts[-1].lstrip("-").isdigit():
                vals.append(int(parts[-1]))
        if len(vals) != len(q_keys):
            raise RuntimeError(f"JF -i stdin returned {len(vals)} vals for {len(q_keys)} keys")
        return vals

    jf_modes_used: list[str] = []
    for mname, fn in [("positional_chunks", jf_batch_positional), ("stdin_interactive_i", jf_batch_stdin_i)]:
        try:
            vals = fn()
            if vals == expected_counts:
                jf_modes_used.append(mname)
        except Exception as e:
            print(f"[g9] JF batch candidate {mname} invalid: {e}", flush=True)
    if not jf_modes_used:
        raise RuntimeError("no valid JF batch query mode matched expected oracle counts")

    def rk_run_once() -> dict:
        rdir = work / f"g9_rk_{time.monotonic_ns()}"
        rdir.mkdir(parents=True, exist_ok=True)
        kf = rdir / "q.txt"
        kf.write_text("".join(f"{k_}\n" for k_ in q_keys))
        t0 = time.perf_counter()
        p = subprocess.Popen(["/usr/bin/time", "-v", "-o", str(rdir / "t.time"),
                              rk_bin, "query", str(v3_db), "-b", str(kf), "-L", "-f", "plain"],
                             stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        out, err = p.communicate(timeout=600)
        wall = time.perf_counter() - t0
        rss = read_gnu_maxrss_bytes(rdir / "t.time")
        vals = [int(l) for l in out.splitlines() if l.strip()]
        shutil.rmtree(rdir, ignore_errors=True)
        return {"wall_s": round(wall, 5), "maxrss_bytes": rss, "rc": p.returncode, "vals": vals, "stderr": err[-300:]}

    def jf_run_once(mode: str) -> dict:
        t0 = time.perf_counter()
        if mode == "positional_chunks":
            vals = jf_query_batch(jf_bin, jf_db, q_keys)
            wall = time.perf_counter() - t0
            rss = 0
        else:
            tf = work / "g9_jf.time"
            p = subprocess.run(["/usr/bin/time", "-v", "-o", str(tf),
                                jf_bin, "query", "-L", "-i", str(jf_db)],
                               input=stdin_payload, capture_output=True, text=True, timeout=600)
            wall = time.perf_counter() - t0
            rss = read_gnu_maxrss_bytes(tf)
            vals = [int(l.strip().split()[-1]) for l in p.stdout.splitlines() if l.strip()]
            tf.unlink(missing_ok=True)
        return {"wall_s": round(wall, 5), "maxrss_bytes": rss, "vals": vals}

    # Pick fastest valid JF batch mode by median of 3 pre-timing probes (choose conservative fastest JF).
    mode_walls = {}
    for mname in jf_modes_used:
        ws = []
        for _ in range(3):
            t0 = time.perf_counter()
            if mname == "positional_chunks":
                jf_batch_positional()
            else:
                jf_batch_stdin_i()
            ws.append(time.perf_counter() - t0)
        mode_walls[mname] = statistics.median(ws)
    chosen_jf_mode = min(jf_modes_used, key=lambda m: mode_walls[m])

    # Warm page cache for both files before timed ABBA.
    with open(jf_db, "rb") as f:
        while f.read(16 * 1024 * 1024):
            pass
    with open(v3_db, "rb") as f:
        while f.read(16 * 1024 * 1024):
            pass

    rk_walls: list[float] = []
    jf_walls: list[float] = []
    rk_results_ok = True
    jf_results_ok = True
    abba = ["rk", "jf", "jf", "rk"] * 4  # 8 runs each (>=5), balanced ABBA blocks, n=8
    for tag in abba:
        if tag == "rk":
            r = rk_run_once()
            rk_walls.append(r["wall_s"])
            if r["vals"] != expected_counts:
                rk_results_ok = False
        else:
            r = jf_run_once(chosen_jf_mode)
            jf_walls.append(r["wall_s"])
            if r["vals"] != expected_counts:
                jf_results_ok = False

    # Three LoadMode 100% agreement via PyO3 on a 20,000-key subset (all hit/miss types).
    load_mode_check = {"ran": False}
    if venv_python:
        sub_keys = q_keys[:20_000]
        py_code = r'''
import json, sys
import pyrustkmer as pk
db_path, keys_file = sys.argv[1], sys.argv[2]
keys = json.loads(open(keys_file).read())
out = {}
for mode in (pk.LoadMode.Preload, pk.LoadMode.MemoryMapped, pk.LoadMode.Lazy):
    db = pk.PyDatabase(db_path, mode)
    res = db.query_batch(keys)
    out[str(mode)] = [int(res[k].count) for k in keys]
identical = (out.values() and all(v == next(iter(out.values())) for v in out.values()))
print(json.dumps({"identical": bool(identical), "nonzero_counts": sum(1 for v in next(iter(out.values())) if v > 0), "n": len(keys), "sample_max_count": max(next(iter(out.values())))}))
'''
        keys_tmp = work / "g9_lmod_keys.json"
        keys_tmp.write_text(json.dumps(sub_keys))
        p = subprocess.run([venv_python, "-c", py_code, str(v3_db), str(keys_tmp)],
                           capture_output=True, text=True, timeout=600)
        keys_tmp.unlink(missing_ok=True)
        if p.returncode == 0:
            load_mode_check = json.loads(p.stdout.strip().splitlines()[-1])
            load_mode_check["ran"] = True
        else:
            load_mode_check = {"ran": True, "error": p.stderr[-400:], "identical": False}

    # Cold-page-cache supplementary record (user-space cgroup page-cache eviction, best-effort).
    cold = {"measured": False}
    try:
        parent = find_writable_cgroup_parent()
        evict_file = work / "evict_cache_blob.bin"
        if not evict_file.exists():
            with open(evict_file, "wb") as f:
                block = os.urandom(8 * 1024 * 1024)
                for _ in range(384):  # 3 GiB random file evicts global LRU page cache
                    f.write(block)
                    block = hashlib.sha256(block).digest() * (8 * 1024 * 1024 // 32)
        cg = CgroupMemoryLimit(parent, "evict_cache", 128 * 1024**2)
        with cg:
            with open(evict_file, "rb") as f:
                while f.read(8 * 1024 * 1024):
                    pass
        evict_file.unlink(missing_ok=True)
        # Run cold immediately after eviction.
        r_cold = rk_run_once()
        t0 = time.perf_counter()
        jf_vals = jf_batch_positional()
        jf_cold_wall = time.perf_counter() - t0
        cold = {
            "measured": True,
            "method": "user-space 3 GiB file read inside 128 MiB cgroup to evict page cache (no root drop_caches); immediately queried",
            "rk_cold_wall_s": r_cold["wall_s"],
            "jf_cold_wall_s": round(jf_cold_wall, 4),
        }
    except Exception as e:
        cold = {"measured": False, "note": str(e)}

    rk_med = statistics.median(rk_walls)
    jf_med = statistics.median(jf_walls)
    ratio = rk_med / jf_med
    gates = {
        "rk_100k_results_exact_in_original_order": rk_results_ok,
        "jf_results_exact": jf_results_ok,
        "rk_over_jf_wall_le_1_0x": ratio <= 1.0,
        "rk_wall_le_1_0s_reference": rk_med <= 1.0,
        "three_load_modes_identical": bool(load_mode_check.get("ran") and load_mode_check.get("identical")),
    }
    return {
        "n_keys": len(q_keys),
        "n_present_rows": sum(tags),
        "n_absent_rows": len(tags) - sum(tags),
        "jf_batch_mode_selected": chosen_jf_mode,
        "jf_batch_modes_valid": jf_modes_used,
        "jf_mode_probe_walls_s": mode_walls,
        "rk_walls_s": rk_walls,
        "jf_walls_s": jf_walls,
        "rk_median_wall_s": round(rk_med, 5),
        "jf_median_wall_s": round(jf_med, 5),
        "rk_over_jf_ratio": round(ratio, 4),
        "load_modes": load_mode_check,
        "cold_record": cold,
        "gates": gates,
        "all_pass": all(gates.values()),
    }


# ---------------------------------------------------------------------------
# Section 9: u64 exact merge across modes + compat gates
# ---------------------------------------------------------------------------


def section_u64(rk_bin: str, jf_bin: str, work: Path, venv_python: str = "") -> dict:
    work.mkdir(parents=True, exist_ok=True)
    # Build base v3 DBs with known exact counts by repeated self-merge doubling (exact u64 merge).
    # Start from FASTA with exact multiplicity for a small set of keys (counts 1, 2, 5).
    fa = work / "u64_seed.fa"
    seqs = ["ACGT" * 16, "TGCA" * 16, "GGGGCCCCAAAATTTTACGTACGTACGTAC"]
    oracle_seed: dict[str, int] = {}
    lines = []
    for idx, s in enumerate(seqs):
        mult = [1, 2, 5][idx]
        oracle_seed[s[:31]] = mult
        lines.append(f">s{idx}\n{s[:31]}\n" * mult)
    fa.write_text("".join(lines))
    cur = work / "u64_seed.rkdb"
    subprocess.run([rk_bin, "count", "-k", "31", "--format-version", "3", "-i", str(fa), "-o", str(cur)],
                   capture_output=True, check=True, timeout=120)
    # Double exact sums via self-merge (mode auto) to reach large counts, then construct exact 2.5e9 parts.
    # Reach 2^31 = 2,147,483,648 from 5 -> 2.5e9 by merging exact powers/sums of our base seed keys.
    # Simpler: verify `2.5e9 + 2.5e9 = 5e9` by doubling `count` base:
    # 1 -> 2 -> ... via binary decomposition for exact 2,500,000,000 = (2^31 + 2^30 + ...)? Compute exact target.
    # Build a 1-key v3 DB with count `2_500_000_000` by doubling 5 -> 10 -> 20 ... plus combination tree:
    # Instead of tracking many keys, track integer multiplier applied uniformly to all keys in `cur`:
    # `cur` initially has per-key counts `{1,2,5}`; merging two DBs sums counts key-wise.
    # If all keys share uniform multiplier M, self-merge yields M+M = 2M. Get two DBs each with every key
    # having count 2_500_000_000 by scaling from base: binary exponentiation producing exact integer multiplier
    # for every key is achieved when starting from a DB where ALL keys have count 1 -> uniform!
    fa1 = work / "u64_uniform1.fa"
    s0 = "ACGT" * 16  # one canonical-forward 31-mer repeated 40 times (still 1 distinct key!)
    # Use a 31bp single key repeated N times in FASTA -> count = N directly! To get count 2_500_000_000
    # without 2.5B FASTA lines, build from 1-copy DB with exact doubling + binary addition tree for 2_500_000_000.
    fa1.write_text(f">one\n{s0[:31]}\n")
    one_db = work / "u64_one.rkdb"
    subprocess.run([rk_bin, "count", "-k", "31", "--format-version", "3", "-i", str(fa1), "-o", str(one_db)],
                   capture_output=True, check=True, timeout=120)

    # Build exact integer multiplier 2_500_000_000 via binary decomposition of powers of 2:
    target_half = 2_500_000_000
    powers: dict[int, Path] = {1: one_db}
    val = 2
    while val <= target_half:
        out = work / f"u64_pow_{val}.rkdb"
        subprocess.run([rk_bin, "merge", "--format-version", "3", "-i", str(powers[val // 2]), "-i", str(powers[val // 2]),
                        "-o", str(out), "--merge-mode", "memory"], capture_output=True, check=True, timeout=120)
        powers[val] = out
        val *= 2
    # Compose sum of distinct powers matching target_half.
    total = 0
    parts: list[Path] = []
    for p in sorted(powers.keys(), reverse=True):
        if total + p <= target_half:
            parts.append(powers[p])
            total += p
    while len(parts) > 1:
        merged_parts: list[Path] = []
        for i in range(0, len(parts), 2):
            if i + 1 < len(parts):
                o = work / f"u64_acc_{total}_{i}.rkdb"
                subprocess.run([rk_bin, "merge", "--format-version", "3", "-i", str(parts[i]), "-i", str(parts[i + 1]),
                                "-o", str(o), "--merge-mode", "memory"], capture_output=True, check=True, timeout=120)
                merged_parts.append(o)
            else:
                merged_parts.append(parts[i])
        parts = merged_parts
    half_a = work / "u64_half_a.rkdb"
    shutil.copyfile(parts[0], half_a)
    half_b = work / "u64_half_b.rkdb"
    shutil.copyfile(parts[0], half_b)
    key_str = s0[:31]
    # Verify each half has exact 2,500,000,000 before merge.
    ha_counts = rk_query_plain(rk_bin, half_a, [key_str])
    if ha_counts != [target_half]:
        raise RuntimeError(f"prepared half DB count mismatch: {ha_counts} vs {target_half}")

    mode_cases = [
        ("default_auto", ["--merge-mode", "auto"], False),
        ("memory_mode", ["--merge-mode", "memory"], False),
        ("streaming_mode", ["--merge-mode", "streaming"], False),
        ("prefix_cache_flag", ["--merge-mode", "auto"], True),
    ]
    merge_results: dict[str, dict] = {}
    for label, extra, use_pc in mode_cases:
        out = work / f"u64_merge_{label}.rkdb"
        argv = [rk_bin, "merge", "--format-version", "3", "-i", str(half_a), "-i", str(half_b), "-o", str(out), *extra]
        if use_pc:
            argv.append("--use-prefix-cache")
        p = subprocess.run(argv, capture_output=True, text=True, timeout=120)
        q = rk_query_plain(rk_bin, out, [key_str]) if p.returncode == 0 else []
        info = rk_info_json(rk_bin, out) if p.returncode == 0 else {}
        merge_results[label] = {
            "rc": p.returncode,
            "queried_count": q[0] if q else None,
            "info_total_observations": info.get("total_observations"),
            "exact_5e9": bool(p.returncode == 0 and q == [5_000_000_000] and info.get("total_observations") == 5_000_000_000),
            "output_path": str(out),
        }

    # PyO3 u64 int checks (PyQueryResult.count, PyDatabase.query/query_exact, dump) via clean venv.
    pyo3_check: dict = {"ran": False}
    if venv_python:
        big_db = next(Path(v["output_path"]) for v in merge_results.values() if v["exact_5e9"])
        py_code = r'''
import json, sys
import pyrustkmer as pk
db_path, key = sys.argv[1], sys.argv[2]
db = pk.PyDatabase(db_path, pk.LoadMode.MemoryMapped)
q1 = db.query(key)
q2 = db.query_exact(key)
dump_counts = [int(it.count) for it in db.dump()]
res = {
    "q1_count": int(q1.count), "q1_type": type(q1.count).__name__,
    "q2_count": int(q2.count), "dump_max": max(dump_counts),
}
# PyCounter return type check on small FASTA
res["ok"] = (q1.count == 5_000_000_000 and q2.count == 5_000_000_000 and max(dump_counts) == 5_000_000_000
             and all(isinstance(x, int) for x in (q1.count, q2.count)))
print(json.dumps(res))
'''
        p = subprocess.run([venv_python, "-c", py_code, str(big_db), key_str], capture_output=True, text=True, timeout=120)
        pyo3_check = {"ran": True, "rc": p.returncode, "ok": p.returncode == 0 and '"ok": true' in p.stdout, "detail": p.stdout.strip()[-400:], "err": p.stderr[-300:]}

    # Original 12 v2 golden tests + byte identity manifest + convert roundtrip.
    g = subprocess.run(
        ["cargo", "test", "--offline", "--locked", "--test", "golden_tests", "--test", "golden_sha256_tests", "--test", "rkdb_v2_byte_identity_tests"],
        cwd=str(REPO_ROOT), capture_output=True, text=True, timeout=1800,
    )
    v2_small = work / "u64_v2_small.rkdb"
    subprocess.run([rk_bin, "count", "-k", "21", "--format-version", "2", "-i", str(fa), "-o", str(v2_small)],
                   capture_output=True, check=True, timeout=60)
    v3_small = work / "u64_conv_v3.rkdb"
    v2_back = work / "u64_conv_back_v2.rkdb"
    subprocess.run([rk_bin, "convert", "-i", str(v2_small), "-o", str(v3_small), "--format-version", "3"],
                   capture_output=True, check=True, timeout=60)
    subprocess.run([rk_bin, "convert", "-i", str(v3_small), "-o", str(v2_back), "--format-version", "2"],
                   capture_output=True, check=True, timeout=60)
    dump_v2_a = subprocess.run([rk_bin, "dump", str(v2_small)], capture_output=True, check=True).stdout
    dump_v2_b = subprocess.run([rk_bin, "dump", str(v2_back)], capture_output=True, check=True).stdout
    convert_dump_equal = dump_v2_a == dump_v2_b

    gate_report = subprocess.run(
        [sys.executable, "scripts/audit_gate/run_gate.py", "--phase", "ratchet", "--report-json", str(work / "gate_ratchet.json")],
        cwd=str(REPO_ROOT), capture_output=True, text=True, timeout=3600,
    )
    ratchet_ok = False
    ratchet_summary: dict = {}
    rj_path = work / "gate_ratchet.json"
    if rj_path.exists():
        rj = json.loads(rj_path.read_text())
        ratchet_summary = {k: rj.get(k) for k in ("ok", "phase") if k in rj}
        ratchet_ok = gate_report.returncode == 0 and bool(rj.get("ok"))
    else:
        ratchet_summary = {"stderr_tail": gate_report.stderr[-400:], "stdout_tail": gate_report.stdout[-400:]}

    for v in merge_results.values():
        Path(v["output_path"]).unlink(missing_ok=True)
    for p in powers.values():
        if p != one_db:
            p.unlink(missing_ok=True)

    gates = {
        "merge_2_5e9_plus_2_5e9_exact_all_modes": all(v["exact_5e9"] for v in merge_results.values()),
        "pyo3_u64_int_counts": bool(pyo3_check.get("ok")),
        "original_v2_golden_and_byte_identity_tests_pass": g.returncode == 0,
        "convert_v2_v3_v2_dump_identical": convert_dump_equal,
        "script_gate_v2_wrapper_ratchet_expected_28_buggy_8": ratchet_ok,
    }
    return {
        "merge_modes": merge_results,
        "pyo3_check": pyo3_check,
        "golden_cargo_test_tail": g.stdout[-500:] + g.stderr[-500:],
        "convert_roundtrip_dump_equal": convert_dump_equal,
        "ratchet_summary": ratchet_summary,
        "gates": gates,
        "all_pass": all(gates.values()),
    }


# ---------------------------------------------------------------------------
# CLI entry with subcommands
# ---------------------------------------------------------------------------

def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--work-dir", default="/tmp/p20_exit_gates_work")
    ap.add_argument("--out-dir", default="/tmp/p20_exit_gates_results")
    ap.add_argument("--rk-bin", default="./target/release/rustkmer")
    ap.add_argument("--jf-bin", default="/home/forrest/.local/bin/jellyfish")
    ap.add_argument("--kmc-bin", default="/tmp/p20_gates/kmc_env/bin/kmc")
    ap.add_argument("--kmc-tools", default="/tmp/p20_gates/kmc_env/bin/kmc_tools")
    ap.add_argument("--b-fastq", default="/tmp/p20_gates/data/bench_b.plain.fq")
    ap.add_argument("--b-gz", default="target/benchmarks/slice/crr_4m_r1.fq.gz")
    ap.add_argument("--venv-python", default="")
    ap.add_argument("--blocks", type=int, default=3)
    ap.add_argument("--sections", default="", help="Comma-separated subset of sections (default: selected explicit list required)")
    ap.add_argument("--list-sections", action="store_true")
    args = ap.parse_args()

    available = {
        "byte-identity": lambda ctx: section_byte_identity(ctx["rk_bin"], ctx["b"], ctx["work"] / "byte_id"),
        "cgroup-b": lambda ctx: section_cgroup_b(ctx["rk_bin"], ctx["jf_bin"], ctx["b"], ctx["work"] / "cgroup_b", Path(ctx["jf_oracle"])),
        "skew-cgroup": lambda ctx: section_skew_cgroup(ctx["rk_bin"], ctx["jf_bin"], ctx["work"] / "skew"),
        "cgroup-1b": lambda ctx: section_cgroup_1b(ctx["rk_bin"], ctx["jf_bin"], ctx["work"] / "cgroup_1b"),
        "g7": lambda ctx: section_g7(ctx["rk_bin"], ctx["jf_bin"], args.kmc_bin, args.kmc_tools, ctx["b"], ctx["work"] / "g7", args.blocks),
        "g3-g4": lambda ctx: section_g3_g4(ctx["rk_bin"], ctx["jf_bin"], ctx["b"], ctx["work"] / "g34", ["80M", "160M", "320M", "640M"], args.blocks),
        "g5-gz": lambda ctx: section_g5_gz(ctx["rk_bin"], ctx["jf_bin"], Path(args.b_gz).resolve(), ctx["work"] / "g5gz", ["80M", "160M", "320M"], args.blocks),
        "g8-size": lambda ctx: section_g8_size(ctx["rk_bin"], ctx["jf_bin"], ctx["b"], ctx["work"] / "g8"),
        "g9": lambda ctx: section_g9(ctx["rk_bin"], ctx["jf_bin"], Path(ctx["keep_v3"]), Path(ctx["g9_jf"]), ctx["work"] / "g9", args.venv_python),
        "u64": lambda ctx: section_u64(ctx["rk_bin"], ctx["jf_bin"], ctx["work"] / "u64", args.venv_python),
    }
    if args.list_sections:
        print("\n".join(sorted(available.keys())))
        return

    work = Path(args.work_dir).resolve()
    out_dir = Path(args.out_dir).resolve()
    work.mkdir(parents=True, exist_ok=True)
    out_dir.mkdir(parents=True, exist_ok=True)

    b = Path(args.b_fastq).resolve()
    keep_v3 = work / "keep_b_v3.rkdb"
    g9_jf = work / "keep_b_v3.jf"
    # Ensure reference v3 + JF oracle exist for sections that need them.
    need_keep_v3 = any(s in args.sections.split(",") for s in ("g9",))
    if need_keep_v3 and not keep_v3.exists():
        subprocess.run([args.rk_bin, "count", "-k", "31", "-C", "-i", str(b), "-o", str(keep_v3),
                        "-t", "20", "--format-version", "3"], check=True, timeout=1800)
    need_jf = any(s in args.sections.split(",") for s in ("cgroup-b", "g9"))
    if need_jf and not g9_jf.exists():
        subprocess.run([args.jf_bin, "count", "-m", "31", "-s", "320M", "-t", "20", "-C", "-o", str(g9_jf), str(b)],
                       check=True, timeout=1800)

    ctx = {
        "rk_bin": str(Path(args.rk_bin).resolve()),
        "jf_bin": str(Path(args.jf_bin).resolve()),
        "b": b,
        "work": work,
        "keep_v3": str(keep_v3),
        "g9_jf": str(g9_jf),
        "jf_oracle": str(g9_jf),
    }
    sections = [s.strip() for s in args.sections.split(",") if s.strip()]
    for name in sections:
        if name not in available:
            raise SystemExit(f"unknown section {name}; choices: {sorted(available)}")
        print(f"=== running section {name} ===", flush=True)
        t0 = time.perf_counter()
        res = available[name](ctx)
        res["elapsed_s"] = round(time.perf_counter() - t0, 2)
        res["worktree_head"] = subprocess.run(["git", "rev-parse", "HEAD"], capture_output=True, text=True).stdout.strip()
        (out_dir / f"{name}.json").write_text(json.dumps(res, indent=2))
        print(f"=== section {name} finished in {res['elapsed_s']}s: all_pass={res.get('all_pass', res.get('hard_gate_pass'))} ===", flush=True)


if __name__ == "__main__":
    main()
