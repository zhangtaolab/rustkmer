#!/usr/bin/env python3
"""Stable measurement core for the rustkmer benchmark harness (D-02 / D-07).

Wraps the RELEASE CLI binary in GNU ``/usr/bin/time -f
'elapsed_s=%e maxrss_kb=%M exit=%x'`` — kernel ``ru_maxrss`` peak RSS +
wall-clock + exit status (RESEARCH Pattern 1, verified local probe
2026-12-21; Don't-Hand-Roll: no /proc polling, no date/bc shell math).

``run_repeated`` runs workloads SEQUENTIALLY (one CLI process at a time —
the serialization principle of the SERIAL mutex in
tests/merge_bounded_memory_tests.rs, RESEARCH Pattern 3), evicting the page
cache before EACH repeat, and aggregates median/min/max via statistics.

Refuses any binary that is not target/release/rustkmer (RESEARCH pitfall 7:
stale/debug builds misrepresent performance). Stdlib only (RESEARCH A3).

This module is the STABLE core: later plans (04-02/04-03/04-04) import it
without editing; workload orchestration evolves in run_bench.py.
"""

import os
import platform
import statistics
import subprocess
from pathlib import Path

import cold_cache

REPO_ROOT = Path(__file__).resolve().parents[2]
RELEASE_BIN = REPO_ROOT / "target" / "release" / "rustkmer"
TIME_FORMAT = "elapsed_s=%e maxrss_kb=%M exit=%x"
BUILD_PROFILE = "release"


def _check_release_binary(argv0):
    """Refuse non-release binaries (stale/debug pitfall 7)."""
    p = Path(argv0)
    if not p.is_absolute():
        p = Path.cwd() / p
    p = p.resolve()
    expected = RELEASE_BIN.resolve()
    if p != expected:
        raise ValueError(
            f"refusing non-release binary: {p} (expected {expected}); "
            "run `cargo build --release` first")


def run_timed(argv, log_path):
    """Run argv under GNU time; stderr -> log_path; parse the labeled fields.

    Returns {elapsed_s: float, maxrss_kb: int, exit: int, log: str}.
    The log keeps the CLI's own stderr plus the final time line for audit.
    """
    argv = [str(a) for a in argv]
    if not argv:
        raise ValueError("empty argv")
    _check_release_binary(argv[0])
    log_path = Path(log_path)
    log_path.parent.mkdir(parents=True, exist_ok=True)
    cmd = ["/usr/bin/time", "-f", TIME_FORMAT] + argv
    with open(log_path, "wb") as log:
        subprocess.run(cmd, stdout=subprocess.DEVNULL, stderr=log,
                       cwd=str(REPO_ROOT), check=False)
    fields = {}
    for line in reversed(log_path.read_text(errors="replace").splitlines()):
        line = line.strip()
        if line.startswith("elapsed_s="):
            for tok in line.split():
                if "=" in tok:
                    key, value = tok.split("=", 1)
                    fields[key] = value
            break
    if not {"elapsed_s", "maxrss_kb", "exit"} <= fields.keys():
        raise RuntimeError(
            f"GNU time output missing labeled fields in {log_path}")
    return {
        "elapsed_s": float(fields["elapsed_s"]),
        "maxrss_kb": int(fields["maxrss_kb"]),
        "exit": int(fields["exit"]),
        "log": str(log_path),
    }


def run_repeated(build_argv, repeats, cold_paths, log_dir):
    """Sequential repeats with cold-cache eviction before each run.

    build_argv: argv list, or a callable returning a fresh argv per repeat.
    cold_paths: input files evicted from the page cache before EACH repeat.
    Raises RuntimeError on any non-zero workload exit (fail fast — a failed
    run's timing is meaningless; the log path is included for diagnosis).
    """
    if repeats < 1:
        raise ValueError("repeats must be >= 1")
    wall, rss, logs = [], [], []
    for i in range(repeats):
        if cold_paths:
            cold_cache.evict(cold_paths)
        argv = build_argv() if callable(build_argv) else build_argv
        res = run_timed(argv, Path(log_dir) / f"repeat_{i + 1}.log")
        if res["exit"] != 0:
            raise RuntimeError(
                f"workload failed (exit {res['exit']}) on repeat {i + 1}; "
                f"see {res['log']}")
        wall.append(res["elapsed_s"])
        rss.append(res["maxrss_kb"])
        logs.append(res["log"])
    return {
        "wall_clock_s": {
            "median": statistics.median(wall),
            "min": min(wall),
            "max": max(wall),
            "samples": wall,
        },
        "peak_rss_kb": {
            "median": statistics.median(rss),
            "max": max(rss),
            "samples": rss,
        },
        "exit_status": 0,
        "logs": logs,
    }


def git_sha():
    return subprocess.run(["git", "rev-parse", "HEAD"], cwd=str(REPO_ROOT),
                          capture_output=True, text=True, check=True).stdout.strip()


def rustc_version():
    return subprocess.run(["rustc", "--version"], capture_output=True,
                          text=True, check=True).stdout.strip()


def host_specs():
    ram_gb = None
    try:
        for line in Path("/proc/meminfo").read_text().splitlines():
            if line.startswith("MemTotal:"):
                ram_gb = round(int(line.split()[1]) / 1024 / 1024, 1)
                break
    except OSError:
        pass
    return {"nproc": os.cpu_count(), "ram_gb": ram_gb, "os": platform.system()}