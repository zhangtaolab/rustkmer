#!/usr/bin/env python3
"""Phase-resolved peak-RSS measurement for rustkmer (05-V8, plan 05-03).

Runs the RELEASE rustkmer count CLI inside a memory-bounded systemd user
scope — the >4 GiB escape from the Hermes worker's 4 GiB cap (RESEARCH
pitfall 13) — and samples the scope's cgroup v2 ``memory.peak`` /
``memory.current`` at ~100 ms to separate the COUNTING-phase peak from the
WRITE-phase peak. Stdlib only.

PHASE BOUNDARY (documented deviation from the plan's measurement_grounding):
the plan claims ``count.rs:318`` "Counting completed successfully!" fires
*before* the write phase. In the actual code the output write
(``output_binary_format`` via count.rs:300-311 -> :712) runs BEFORE that
marker. The honest split marker is therefore the WRITE-START line
"Writing results in RKDB database format..." (count.rs:720; text format:
:672):

    counting peak = memory.peak at the write-start marker (exact high-water)
    write peak    = max(memory.current samples after the marker)  [sampled]
    end-to-end    = memory.peak at exit (exact; monotonic)

The :318 marker timestamp is still recorded for audit.

LOCKED FAIR METHODOLOGY (PROTOCOL.md, reused not hand-rolled):
* release guard + GNU time wrap + git/rustc/host metadata: ``measure.py``
* cold-cache ``evict()`` before EVERY repeat: ``cold_cache.py``
* W1 anti-vacuity: a fresh ``cargo build --release`` immediately before
  EVERY measurement run (no-op when up-to-date, but the binary is always
  provably current).

MODES (deliberately NO CRR-verdict mode — D-04: the CRR1936095 verdict run
is USER-scheduled and must never be auto-launched; see CRR_VERDICT.md):
* ``--self-test``   sampler/scope smoke test with a known-size allocator
                    workload; proves phase discrimination without a 9 GiB run.
* ``--micro-slice`` the 05-V8 gate: k=31 compact micro-slice (--size
                    700000000 -> 2^30 slots -> 9 GiB VIRTUAL reservation),
                    byte-identity to the pre-refactor reference + totals
                    340062/24102 + wall < 60 s + counting peak inside the
                    compact lazy touched-page band (W1 anti-vacuity; the
                    landed core backs the zeroed Vecs with lazy mmap zero
                    pages, so resident memory scales with TOUCHED slots, not
                    capacity — see the ENGAGEMENT GATE note at the constants).
* ``--slice-4m``    honest 4M-record CRR slice measurement (median of N
                    repeats) + CRR projection labelled methodology_validation
                    (NEVER BENCH-02). Requires make_crr_slice.py output.

Reports: target/benchmarks/report-rss-compact.{json,md} (gitignored).
"""

import argparse
import hashlib
import json
import os
import statistics
import subprocess
import sys
import threading
import time
import uuid
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import cold_cache  # noqa: E402
import measure  # noqa: E402

REPO_ROOT = measure.REPO_ROOT
RELEASE_BIN = measure.RELEASE_BIN
BENCH_DIR = REPO_ROOT / "target" / "benchmarks"
LOG_DIR = BENCH_DIR / "rss-compact" / "logs"
SLICE_DIR = BENCH_DIR / "slice"

GIB = 1024 ** 3
MIB = 1024 ** 2

# Write-start markers (count.rs:720 rkdb / :672 text). The split happens at
# the FIRST of these seen on stderr.
WRITE_MARKERS = (
    "Writing results in RKDB database format...",
    "Writing results in text format...",
)
# Audit-only marker (count.rs:318) — fires AFTER the write in current code.
COMPLETION_MARKER = "Counting completed successfully!"

# Micro-slice reference (pre-refactor, plan 04-03 report-slice.md).
MICRO_INPUT = SLICE_DIR / "slice_1.fq.gz"
MICRO_REFERENCE = SLICE_DIR / "slice.k31.rkdb"
MICRO_OUTPUT = SLICE_DIR / "slice.k31.compact.rkdb"
MICRO_EXPECTED_TOTAL = 340062
MICRO_EXPECTED_UNIQUE = 24102
MICRO_EXPECTED_SHA_PREFIX = "9c3c20a6"
# ENGAGEMENT GATE — corrected for the VERIFIED lazy zero-page allocation.
# The landed compact core builds its words/sidecar Vecs via an exact-size
# collect of zeros, which the allocator backs with fresh mmap zero pages:
# the 2^30 table reserves ~9 GiB of VIRTUAL address space (VmSize) but only
# TOUCHED slots become resident (VmRSS / cgroup memory.peak). Probe evidence
# (same HEAD, release): after_new VmSize=9440952 kB (~9.0 GiB) VmRSS=1972 kB;
# after 1M inserts VmRSS=2642244 kB. So the plan's original "micro-slice
# counting peak >= 8 GiB" premise (eager 9 GiB commit) is physically false at
# load ~0 (24102 distinct). The honest micro-slice engagement signature is the
# touched-page band below; the >= 8 GiB anti-vacuity assertion is applied to
# the 4M slice (load ~0.28 touches essentially all pages -> ~9 GiB resident).
MICRO_LAZY_PAGE_BYTES = 4096
MICRO_LAZY_FLOOR_FRAC = 0.9     # >= ~1 word page per distinct key (load ~0)
MICRO_LAZY_CEILING_BYTES = 1 * GIB  # eager DashMap-with-7e8-hint would exceed
# 4M slice: at load ~0.28 essentially every word page is touched, so the
# counting-phase peak MUST reach the plan's 8 GiB engagement floor. A stale /
# below-floor DashMap fallback cannot reproduce this counting-phase growth.
SLICE4M_ENGAGEMENT_FLOOR_BYTES = 8 * GIB

# 4M slice (make_crr_slice.py output).
SLICE4M_INPUT = SLICE_DIR / "crr_4m_r1.fq.gz"
SLICE4M_META = SLICE_DIR / "crr_4m_r1.meta.json"
SLICE4M_OUTPUT = SLICE_DIR / "crr_4m_r1.k31.compact.rkdb"

# CRR projection constants (RESEARCH §10.9 / plan slice_sizing; MODEL values,
# labelled methodology_validation — never a measured CRR result).
CRR_DISTINCT = 2_268_474_698          # REPORT.md measured distinct (k=31 -C)
CRR_SIZE_HINT = 3_000_000_000         # PROTOCOL §2b rustkmer --size for CRR
CRR_CAPACITY_SLOTS = 2 ** 32          # next_pow2(ceil(3e9/0.7)) = 2^32
CRR_TABLE_BYTES = CRR_CAPACITY_SLOTS * 9   # 36 GiB (8 B word + 1 B sidecar)
CRR_KEYS_MODEL_BYTES = CRR_DISTINCT * 8    # keys-only sort Vec<u64> ~16.9 GiB
JELLYFISH_RSS_GIB = 45.19             # measured jellyfish 2.3.1 CRR peak
TODAY_RK_END_TO_END_GIB = 84.91       # pre-Phase-5 rustkmer CRR end-to-end


def log(msg):
    print(f"[measure_rss] {msg}", flush=True)


# ---------------------------------------------------------------------------
# scope + cgroup plumbing
# ---------------------------------------------------------------------------

def _uid():
    return os.getuid()


def _scope_cgroup_path(unit):
    """Locate the scope's cgroup v2 directory (direct path, then bounded walk)."""
    name = f"{unit}.scope"
    uid = _uid()
    direct = Path(
        f"/sys/fs/cgroup/user.slice/user-{uid}.slice/user@{uid}.service/"
        f"app.slice/{name}"
    )
    if direct.is_dir():
        return direct
    # Bounded walk fallback (systemd may place the scope elsewhere).
    root = Path("/sys/fs/cgroup")
    for dirpath, dirnames, _ in os.walk(root):
        if name in dirnames:
            return Path(dirpath) / name
        # Do not descend into unrelated deep subtrees forever.
        if len(Path(dirpath).parts) > 9:
            dirnames[:] = []
    return None


def _read_int(path):
    try:
        return int(Path(path).read_text().strip())
    except (OSError, ValueError):
        return None


def fresh_build():
    """W1 anti-vacuity: fresh release build immediately before EVERY run."""
    env = dict(os.environ, CARGO_TARGET_DIR=str(REPO_ROOT / "target"))
    proc = subprocess.run(
        ["cargo", "build", "--release"],
        cwd=str(REPO_ROOT), env=env, capture_output=True, text=True,
    )
    if proc.returncode != 0:
        raise RuntimeError(f"cargo build --release failed:\n{proc.stderr[-4000:]}")
    measure._check_release_binary(str(RELEASE_BIN))
    return {
        "binary": str(RELEASE_BIN),
        "binary_mtime": RELEASE_BIN.stat().st_mtime,
        "binary_sha256": hashlib.sha256(RELEASE_BIN.read_bytes()).hexdigest(),
        "build_stderr_tail": proc.stderr.strip().splitlines()[-1:] or [""],
    }


def run_scoped(argv, unit, memory_max, log_prefix, sample_interval=0.1):
    """Run argv under a memory-bounded user scope; sample cgroup memory.

    Returns a dict with phase peaks, timeline, stderr log, GNU time fields.
    argv[0] must be the release rustkmer binary (or, for --self-test, the
    interpreter running the allocator workload — release guard is applied
    by the caller for rustkmer runs).
    """
    if argv[0] == str(RELEASE_BIN):
        measure._check_release_binary(argv[0])
    scope_cmd = [
        "systemd-run", "--user", "--scope", "--quiet",
        f"--unit={unit}", "--collect",
        "-p", "MemoryAccounting=yes",
        "-p", f"MemoryMax={memory_max}",
        "--", "/usr/bin/time", "-f", measure.TIME_FORMAT,
    ] + argv

    LOG_DIR.mkdir(parents=True, exist_ok=True)
    stderr_path = LOG_DIR / f"{log_prefix}.stderr.log"
    timeline_path = LOG_DIR / f"{log_prefix}.timeline.json"

    t0 = time.monotonic()
    proc = subprocess.Popen(
        scope_cmd, cwd=str(REPO_ROOT),
        stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True,
    )

    # Locate the scope cgroup (appears within ~1 s of launch). Poll fast:
    # short-lived workloads can exit before a slow first poll.
    cg = None
    deadline = time.monotonic() + 10.0
    while time.monotonic() < deadline:
        cg = _scope_cgroup_path(unit)
        if cg is not None and (cg / "memory.current").exists():
            break
        if proc.poll() is not None:
            # Process already exited — give the scope one last chance to
            # appear (creation can lag exec), then fall through to the
            # error path with full stderr for diagnosis.
            time.sleep(0.05)
            cg = _scope_cgroup_path(unit)
            if cg is not None and (cg / "memory.current").exists():
                break
            err = proc.stderr.read() if proc.stderr else ""
            raise RuntimeError(
                f"scope cgroup for {unit} not found (proc exited "
                f"{proc.returncode} before discovery). stderr:\n{err[-4000:]}"
            )
        time.sleep(0.01)
    if cg is None:
        proc.kill()
        raise RuntimeError(
            f"scope cgroup for {unit} not found — systemd-run --user escape "
            "unavailable; cannot measure >4 GiB honestly"
        )
    peak_file = cg / "memory.peak"
    has_peak_file = peak_file.exists()

    state = {
        "marker_t": None,          # write-start marker timestamp (rel)
        "counting_peak": None,     # memory.peak read AT the marker (exact)
        "completion_t": None,      # :318 audit marker timestamp (rel)
        "stderr_lines": [],
    }
    state_lock = threading.Lock()

    def stderr_reader():
        for line in proc.stderr:
            t = time.monotonic() - t0
            with state_lock:
                state["stderr_lines"].append((t, line.rstrip("\n")))
                if state["marker_t"] is None and any(
                    m in line for m in WRITE_MARKERS
                ):
                    state["marker_t"] = t
                    if has_peak_file:
                        state["counting_peak"] = _read_int(peak_file)
                if COMPLETION_MARKER in line:
                    state["completion_t"] = t

    reader = threading.Thread(target=stderr_reader, daemon=True)
    reader.start()

    samples = []
    while True:
        cur = _read_int(cg / "memory.current")
        peak = _read_int(peak_file) if has_peak_file else None
        if cur is not None:
            samples.append((round(time.monotonic() - t0, 3), cur, peak))
        if proc.poll() is not None:
            # One final read before --collect tears the scope down.
            cur = _read_int(cg / "memory.current")
            peak = _read_int(peak_file) if has_peak_file else None
            if cur is not None:
                samples.append((round(time.monotonic() - t0, 3), cur, peak))
            break
        time.sleep(sample_interval)
    reader.join(timeout=5.0)
    rc = proc.returncode

    with state_lock:
        marker_t = state["marker_t"]
        counting_peak = state["counting_peak"]
        completion_t = state["completion_t"]
        stderr_lines = list(state["stderr_lines"])

    stderr_path.write_text(
        "".join(f"[{t:9.3f}] {line}\n" for t, line in stderr_lines)
    )

    # GNU time fields (last elapsed_s= line), same parser shape as measure.py.
    time_fields = {}
    for _, line in reversed(stderr_lines):
        if line.startswith("elapsed_s="):
            for token in line.split():
                if "=" in token:
                    k, v = token.split("=", 1)
                    time_fields[k] = v
            break

    peaks = [p for _, _, p in samples if p is not None]
    end_to_end_peak = max(peaks) if peaks else None
    if counting_peak is None:
        # Fallback: last sample at/before the marker (or pre-marker max).
        pre = [p for t, _, p in samples
               if p is not None and (marker_t is None or t <= marker_t)]
        counting_peak = max(pre) if pre else None
    post = [c for t, c, _ in samples
            if marker_t is not None and t >= marker_t]
    write_peak_sampled = max(post) if post else None

    result = {
        "unit": unit,
        "cgroup": str(cg),
        "memory_max": memory_max,
        "exit_code": rc,
        "wall_monotonic_s": round(time.monotonic() - t0, 3),
        "time_fields": time_fields,
        "has_memory_peak_file": has_peak_file,
        "write_marker_t": marker_t,
        "completion_marker_t": completion_t,
        "counting_peak_bytes": counting_peak,
        "write_peak_sampled_bytes": write_peak_sampled,
        "end_to_end_peak_bytes": end_to_end_peak,
        "gnu_time_maxrss_kb": time_fields.get("maxrss_kb"),
        "n_samples": len(samples),
        "samples": samples,
    }
    timeline_path.write_text(json.dumps(result, indent=1))
    return result


def _agg(values):
    vals = [v for v in values if v is not None]
    if not vals:
        return {"median": None, "min": None, "max": None, "n": 0}
    return {
        "median": statistics.median(vals),
        "min": min(vals),
        "max": max(vals),
        "n": len(vals),
    }


def _gib(x):
    return None if x is None else round(x / GIB, 3)


def host_topology():
    parts = {}
    try:
        for line in Path("/proc/cpuinfo").read_text().splitlines():
            if line.startswith("CPU part"):
                p = line.split(":")[1].strip()
                parts[p] = parts.get(p, 0) + 1
    except OSError:
        pass
    return {"cpu_part_histogram": parts, **measure.host_specs()}


# ---------------------------------------------------------------------------
# self-test: sampler + scope + phase-split smoke test (known-size workload)
# ---------------------------------------------------------------------------

SELFTEST_WORKLOAD = '''\
import sys, time
# counting phase: touch 256 MiB
a = bytearray(256 * 1024 * 1024)
for i in range(0, len(a), 4096):
    a[i] = 1
sys.stderr.write("selftest counting done\\n"); sys.stderr.flush()
# write-start marker (same string the CLI emits; exercises the split logic)
sys.stderr.write("Writing results in RKDB database format...\\n"); sys.stderr.flush()
# write phase: touch another 128 MiB, hold so the 100 ms sampler sees it
b = bytearray(128 * 1024 * 1024)
for i in range(0, len(b), 4096):
    b[i] = 1
time.sleep(0.6)
sys.stderr.write("Counting completed successfully!\\n"); sys.stderr.flush()
'''


def self_test():
    work_dir = BENCH_DIR / "rss-selftest"
    work_dir.mkdir(parents=True, exist_ok=True)
    workload = work_dir / "alloc_workload.py"
    workload.write_text(SELFTEST_WORKLOAD)
    unit = f"rk-rss-selftest-{uuid.uuid4().hex[:8]}"
    log(f"self-test: 256 MiB counting + 128 MiB write under MemoryMax=1G ({unit})")
    res = run_scoped(
        [sys.executable, str(workload)], unit, "1G", "selftest"
    )
    checks = {}
    checks["exit_zero"] = res["exit_code"] == 0
    checks["memory_peak_file_present"] = res["has_memory_peak_file"]
    checks["marker_seen"] = res["write_marker_t"] is not None
    cp, wp, ep = (res["counting_peak_bytes"], res["write_peak_sampled_bytes"],
                  res["end_to_end_peak_bytes"])
    checks["counting_peak_in_range"] = (
        cp is not None and 200 * MIB <= cp <= 330 * MIB
    )
    checks["write_peak_discriminated"] = (
        wp is not None and wp >= 350 * MIB
    )
    checks["end_to_end_exceeds_counting"] = (
        ep is not None and cp is not None and ep > cp
    )
    ok = all(checks.values())
    summary = {
        "mode": "self-test",
        "ok": ok,
        "checks": checks,
        "counting_peak_bytes": cp,
        "write_peak_sampled_bytes": wp,
        "end_to_end_peak_bytes": ep,
        "n_samples": res["n_samples"],
        "wall_s": res["wall_monotonic_s"],
    }
    (BENCH_DIR / "rss-selftest" / "result.json").write_text(
        json.dumps(summary, indent=2)
    )
    log(f"self-test {'PASS' if ok else 'FAIL'}: {json.dumps(checks)}")
    log(f"  counting={_gib(cp)} GiB write(sampled)={_gib(wp)} GiB "
        f"end-to-end={_gib(ep)} GiB samples={res['n_samples']}")
    return 0 if ok else 1


# ---------------------------------------------------------------------------
# micro-slice gate (05-V8 engagement + byte-identity)
# ---------------------------------------------------------------------------

def micro_slice(size, threads, memory_max):
    if not MICRO_INPUT.exists() or not MICRO_REFERENCE.exists():
        log(f"ERROR: micro-slice files missing ({MICRO_INPUT}, {MICRO_REFERENCE}); "
            "run scripts/bench/run_bench.py --slice first (plan 04-03)")
        return 2
    ref_sha = hashlib.sha256(MICRO_REFERENCE.read_bytes()).hexdigest()
    if not ref_sha.startswith(MICRO_EXPECTED_SHA_PREFIX):
        log(f"ERROR: reference sha {ref_sha} does not match expected "
            f"{MICRO_EXPECTED_SHA_PREFIX}... — refusing to gate against a "
            "wrong reference")
        return 2

    build = fresh_build()
    cold_cache.evict([MICRO_INPUT])
    unit = f"rk-rss-micro-{uuid.uuid4().hex[:8]}"
    argv = [
        str(RELEASE_BIN), "count",
        "--k", "31", "--canonical",
        "--threads", str(threads),
        "--size", str(size),
        "--format", "binary",
        "--input", str(MICRO_INPUT),
        "--output", str(MICRO_OUTPUT),
    ]
    log(f"micro-slice: --size {size} --threads {threads} MemoryMax={memory_max}")
    res = run_scoped(argv, unit, memory_max, "micro-slice")

    stats = json.loads(subprocess.run(
        [str(RELEASE_BIN), "stats", "-f", "json", str(MICRO_OUTPUT)],
        cwd=str(REPO_ROOT), capture_output=True, text=True, check=True,
    ).stdout)
    out_sha = hashlib.sha256(MICRO_OUTPUT.read_bytes()).hexdigest()
    cp = res["counting_peak_bytes"]
    wall = float(res["time_fields"].get("elapsed_s", res["wall_monotonic_s"]))
    # Honest lazy-allocation engagement signature (see constants note): the
    # counting peak must sit in the touched-page band for a compact 2^30 table
    # at load ~0 — above ~1 word page per distinct key, below the eager
    # DashMap-with-7e8-hint fallback regime.
    lazy_floor = int(MICRO_EXPECTED_UNIQUE * MICRO_LAZY_PAGE_BYTES
                     * MICRO_LAZY_FLOOR_FRAC)
    checks = {
        "exit_zero": res["exit_code"] == 0,
        "totals_match": (stats["total_kmers"] == MICRO_EXPECTED_TOTAL
                         and stats["unique_kmers"] == MICRO_EXPECTED_UNIQUE),
        "sha256_byte_identical_to_reference": out_sha == ref_sha,
        "counting_peak_compact_lazy_signature": (
            cp is not None and lazy_floor <= cp <= MICRO_LAZY_CEILING_BYTES
        ),
        "wall_lt_60s": wall < 60.0,
    }
    ok = all(checks.values())
    summary = {
        "mode": "micro-slice",
        "ok": ok,
        "checks": checks,
        "size_hint": size,
        "threads": threads,
        "memory_max": memory_max,
        "total_kmers": stats["total_kmers"],
        "unique_kmers": stats["unique_kmers"],
        "output_sha256": out_sha,
        "reference_sha256": ref_sha,
        "counting_peak_bytes": cp,
        "counting_peak_gib": _gib(cp),
        "write_peak_sampled_bytes": res["write_peak_sampled_bytes"],
        "end_to_end_peak_bytes": res["end_to_end_peak_bytes"],
        "end_to_end_peak_gib": _gib(res["end_to_end_peak_bytes"]),
        "gnu_time_maxrss_kb": res["gnu_time_maxrss_kb"],
        "wall_s": wall,
        "write_marker_t": res["write_marker_t"],
        "completion_marker_t": res["completion_marker_t"],
        "build": build,
        "git_sha": measure.git_sha(),
        "rustc": measure.rustc_version(),
    }
    (BENCH_DIR / "report-rss-micro-slice.json").write_text(
        json.dumps(summary, indent=2)
    )
    log(f"micro-slice {'PASS' if ok else 'FAIL'}: {json.dumps(checks)}")
    log(f"  totals={stats['total_kmers']}/{stats['unique_kmers']} "
        f"sha={out_sha[:16]}... counting_peak={_gib(cp)} GiB "
        f"end_to_end={_gib(res['end_to_end_peak_bytes'])} GiB wall={wall:.2f}s")
    if not ok:
        log("  ENGAGEMENT/IDENTITY GATE FAILED — see "
            "target/benchmarks/report-rss-micro-slice.json")
    return 0 if ok else 1


# ---------------------------------------------------------------------------
# 4M slice measurement + CRR projection (methodology_validation)
# ---------------------------------------------------------------------------

def slice_4m(size, threads, memory_max, repeats):
    if not SLICE4M_INPUT.exists():
        log(f"ERROR: {SLICE4M_INPUT} missing — run scripts/bench/make_crr_slice.py")
        return 2
    meta = json.loads(SLICE4M_META.read_text()) if SLICE4M_META.exists() else {}
    runs = []
    for i in range(repeats):
        build = fresh_build()  # W1: fresh build before EVERY measurement
        cold_cache.evict([SLICE4M_INPUT])
        unit = f"rk-rss-4m-{uuid.uuid4().hex[:8]}"
        argv = [
            str(RELEASE_BIN), "count",
            "--k", "31", "--canonical",
            "--threads", str(threads),
            "--size", str(size),
            "--format", "binary",
            "--input", str(SLICE4M_INPUT),
            "--output", str(SLICE4M_OUTPUT),
        ]
        log(f"4M repeat {i + 1}/{repeats}: --size {size} --threads {threads} "
            f"MemoryMax={memory_max}")
        res = run_scoped(argv, unit, memory_max, f"slice4m-repeat{i + 1}")
        if res["exit_code"] != 0:
            log(f"ERROR: repeat {i + 1} exited {res['exit_code']} — aborting "
                "(no fabricated medians)")
            return 1
        stats = json.loads(subprocess.run(
            [str(RELEASE_BIN), "stats", "-f", "json", str(SLICE4M_OUTPUT)],
            cwd=str(REPO_ROOT), capture_output=True, text=True, check=True,
        ).stdout)
        runs.append({
            "repeat": i + 1,
            "counting_peak_bytes": res["counting_peak_bytes"],
            "write_peak_sampled_bytes": res["write_peak_sampled_bytes"],
            "end_to_end_peak_bytes": res["end_to_end_peak_bytes"],
            "gnu_time_maxrss_kb": res["gnu_time_maxrss_kb"],
            "wall_s": float(res["time_fields"].get(
                "elapsed_s", res["wall_monotonic_s"])),
            "total_kmers": stats["total_kmers"],
            "unique_kmers": stats["unique_kmers"],
            "write_marker_t": res["write_marker_t"],
            "n_samples": res["n_samples"],
            "binary_sha256": build["binary_sha256"],
        })
        log(f"  counting={_gib(runs[-1]['counting_peak_bytes'])} GiB "
            f"write(sampled)={_gib(runs[-1]['write_peak_sampled_bytes'])} GiB "
            f"end-to-end={_gib(runs[-1]['end_to_end_peak_bytes'])} GiB "
            f"wall={runs[-1]['wall_s']:.2f}s "
            f"totals={stats['total_kmers']}/{stats['unique_kmers']}")

    return _report_4m(runs, size, threads, memory_max, repeats, meta)


def _report_4m(runs, size, threads, memory_max, repeats, meta):
    """Aggregate already-collected 4M repeats, gate, project, and write reports.

    Split out from the measurement loop so the reporting path can be exercised
    independently (see report_only_4m) without re-counting. Pure reporting: it
    fabricates nothing — every number comes from the recorded runs.
    """
    distinct = runs[0]["unique_kmers"]
    total = runs[0]["total_kmers"]
    if any(r["unique_kmers"] != distinct or r["total_kmers"] != total for r in runs):
        log("ERROR: repeats disagree on totals — not deterministic, aborting")
        return 1

    counting = _agg([r["counting_peak_bytes"] for r in runs])
    write = _agg([r["write_peak_sampled_bytes"] for r in runs])
    e2e = _agg([r["end_to_end_peak_bytes"] for r in runs])
    wall = _agg([r["wall_s"] for r in runs])
    # Process peak RSS (GNU time maxrss) — the FAIR-comparison metric, matching
    # how jellyfish's 45.19 GiB was measured (/usr/bin/time). The cgroup
    # memory.peak is a SUPERSET of process RSS: it also charges reclaimable page
    # cache (input .gz reads + output .rkdb writes) and gunzip child processes
    # to the scope, and plateaus at the MemoryMax cap. So the cgroup write/e2e
    # peaks are page-cache-inclusive UPPER BOUNDS, not clean process RSS.
    proc_rss = _agg([
        int(r["gnu_time_maxrss_kb"]) * 1024
        if r["gnu_time_maxrss_kb"] is not None else None
        for r in runs
    ])

    # Engagement gate (plan 05-03 anti-vacuity, physically valid at high
    # load): at load ~0.28 essentially every word page of the 2^30 table is
    # touched, so the counting-phase peak MUST reach >= 8 GiB. A stale or
    # below-floor DashMap fallback cannot reproduce this counting-phase
    # growth curve. Abort honestly if it does not.
    checks = {
        "counting_peak_ge_8GiB_engagement": (
            counting["median"] is not None
            and counting["median"] >= SLICE4M_ENGAGEMENT_FLOOR_BYTES
        ),
        "write_peak_exceeds_counting_peak": (
            write["median"] is not None and counting["median"] is not None
            and write["median"] > counting["median"]
        ),
        "totals_deterministic_across_repeats": True,
    }
    if not all(checks.values()):
        log(f"ERROR: 4M engagement/phase checks failed: {checks} — "
            "aborting (no fabricated report)")
        return 1

    # --- CRR projection (methodology_validation; MODEL + measurement-scaled)
    # Counting: capacity is a deterministic function of --size, so the CRR
    # counting table is the executed model 2^32 slots x 9 B = 36 GiB (the
    # slice's own counting peak is dominated by its 9 GiB table at low load
    # and must NOT be linearly scaled by distinct).
    # Write: keys-only sort Vec<u64> scales with distinct. Two estimates:
    #   (a) model: 8 B/distinct (RESEARCH §10.9)
    #   (b) measurement-scaled: (write_peak - counting_peak)/distinct from
    #       this slice, projected onto CRR distinct (upper-ish estimate: the
    #       sampled write peak includes sort scratch + I/O buffers).
    write_delta = None
    if write["median"] is not None and counting["median"] is not None:
        write_delta = max(0, write["median"] - counting["median"])
    scaled_keys = (write_delta / distinct * CRR_DISTINCT
                   if write_delta is not None and distinct else None)
    # Cleaner measurement-scaled estimate using PROCESS RSS (GNU time) instead
    # of the page-cache-inflated cgroup write peak: the counting-phase cgroup
    # peak (~the 9 GiB table, minimal page cache at the write-start marker) is
    # a good proxy for counting-phase process RSS, so the process write delta is
    # (process end-to-end maxrss - counting peak).
    proc_write_delta = None
    if proc_rss["median"] is not None and counting["median"] is not None:
        proc_write_delta = max(0, proc_rss["median"] - counting["median"])
    proc_scaled_keys = (proc_write_delta / distinct * CRR_DISTINCT
                        if proc_write_delta is not None and distinct else None)
    proj_model_e2e = CRR_TABLE_BYTES + CRR_KEYS_MODEL_BYTES
    proj_scaled_e2e = (CRR_TABLE_BYTES + scaled_keys
                       if scaled_keys is not None else None)
    proj_proc_scaled_e2e = (CRR_TABLE_BYTES + proc_scaled_keys
                            if proc_scaled_keys is not None else None)
    projection = {
        "label": "methodology_validation",
        "crr_distinct": CRR_DISTINCT,
        "crr_size_hint": CRR_SIZE_HINT,
        "crr_capacity_slots": CRR_CAPACITY_SLOTS,
        "crr_counting_table_bytes_model": CRR_TABLE_BYTES,
        "crr_counting_table_gib_model": _gib(CRR_TABLE_BYTES),
        "crr_keys_bytes_model_8B_per_distinct": CRR_KEYS_MODEL_BYTES,
        "crr_keys_gib_model": _gib(CRR_KEYS_MODEL_BYTES),
        "slice_write_minus_counting_bytes": write_delta,
        "slice_bytes_per_distinct_write": (
            round(write_delta / distinct, 3)
            if write_delta is not None and distinct else None),
        "crr_keys_bytes_measurement_scaled": (
            int(scaled_keys) if scaled_keys is not None else None),
        "crr_end_to_end_gib_model": _gib(proj_model_e2e),
        "crr_end_to_end_gib_measurement_scaled": _gib(proj_scaled_e2e),
        "slice_process_write_minus_counting_bytes": proc_write_delta,
        "crr_keys_bytes_process_rss_scaled": (
            int(proc_scaled_keys) if proc_scaled_keys is not None else None),
        "crr_end_to_end_gib_process_rss_scaled": _gib(proj_proc_scaled_e2e),
        "jellyfish_rss_gib": JELLYFISH_RSS_GIB,
        "pre_phase5_rk_end_to_end_gib": TODAY_RK_END_TO_END_GIB,
        "keys_only_projection_exceeds_jellyfish": (
            proj_model_e2e > JELLYFISH_RSS_GIB * GIB),
        "plan04_bucketed_write_gate_fires": (
            proj_model_e2e > JELLYFISH_RSS_GIB * GIB),
        "note": ("Projection only — NOT a measured CRR result. BENCH-02 is "
                 "NOT claimed; the CRR1936095 verdict run is user-scheduled "
                 "(D-04, 05-V9 MANUAL). Three keys-only end-to-end estimates: "
                 "model (8 B/distinct), process-RSS-scaled (cleaner, from GNU "
                 "time maxrss), and cgroup-scaled (UPPER BOUND — the cgroup "
                 "write peak is page-cache-inclusive and capped at MemoryMax). "
                 "All exceed jellyfish 45.19 GiB, so Plan 04's prefix-bucketed "
                 "write gate is engaged."),
    }

    summary = {
        "mode": "slice-4m",
        "label": "methodology_validation",
        "ok": True,
        "input": str(SLICE4M_INPUT),
        "input_meta": meta,
        "size_hint": size,
        "threads": threads,
        "memory_max": memory_max,
        "repeats": repeats,
        "total_kmers": total,
        "unique_kmers": distinct,
        "counting_peak_bytes": counting,
        "counting_peak_gib": {k: _gib(v) for k, v in counting.items()},
        "write_peak_sampled_bytes": write,
        "write_peak_sampled_gib": {k: _gib(v) for k, v in write.items()},
        "end_to_end_peak_bytes": e2e,
        "end_to_end_peak_gib": {k: _gib(v) for k, v in e2e.items()},
        "process_peak_rss_bytes": proc_rss,
        "process_peak_rss_gib": {k: _gib(v) for k, v in proc_rss.items()},
        "wall_s": wall,
        "runs": runs,
        "checks": checks,
        "crr_projection": projection,
        "git_sha": measure.git_sha(),
        "rustc": measure.rustc_version(),
        "host": host_topology(),
        "phase_boundary_note": (
            "Split at the write-start marker (count.rs:720), NOT at :318 "
            "'Counting completed successfully!' which fires AFTER the write "
            "in current code (plan grounding deviation, documented)."),
        "bench02_claimed": False,
        "v9_status": "MANUAL/user-scheduled (D-04)",
    }
    (BENCH_DIR / "report-rss-compact.json").write_text(
        json.dumps(summary, indent=2)
    )
    _write_markdown(summary)
    log(f"4M slice DONE: counting median={_gib(counting['median'])} GiB, "
        f"write(sampled) median={_gib(write['median'])} GiB, "
        f"end-to-end median={_gib(e2e['median'])} GiB, "
        f"wall median={wall['median']:.2f}s")
    log(f"  CRR projection (methodology_validation): model end-to-end "
        f"{_gib(proj_model_e2e)} GiB vs jellyfish {JELLYFISH_RSS_GIB} GiB "
        "-> Plan-04 bucketed gate fires" if projection[
            "plan04_bucketed_write_gate_fires"] else "  projection below gate")
    log("  reports: target/benchmarks/report-rss-compact.{json,md}")
    return 0


def report_only_4m(size, threads, memory_max, repeats):
    """Regenerate the 4M report from EXISTING per-repeat timelines (no recount).

    The count is deterministic, so after a reporting-only change this re-runs
    ONLY the aggregation/projection/report path against the already-recorded
    timelines. It fabricates nothing: every peak/wall is read from the recorded
    timeline JSON, totals from a fresh `rustkmer stats` on the recorded output.
    Refuses if a timeline is missing or its run did not exit 0.
    """
    meta = json.loads(SLICE4M_META.read_text()) if SLICE4M_META.exists() else {}
    bin_sha = hashlib.sha256(RELEASE_BIN.read_bytes()).hexdigest()
    # The output .rkdb is the same deterministic file for every repeat, so read
    # its totals ONCE (a full `rustkmer stats` scan of a multi-GB file is slow).
    stats = json.loads(subprocess.run(
        [str(RELEASE_BIN), "stats", "-f", "json", str(SLICE4M_OUTPUT)],
        cwd=str(REPO_ROOT), capture_output=True, text=True, check=True,
    ).stdout)
    runs = []
    for i in range(repeats):
        tl_path = (BENCH_DIR / "rss-compact" / "logs"
                   / f"slice4m-repeat{i + 1}.timeline.json")
        if not tl_path.exists():
            log(f"ERROR: {tl_path} missing — run --slice-4m first")
            return 2
        res = json.loads(tl_path.read_text())
        if res["exit_code"] != 0:
            log(f"ERROR: repeat {i + 1} timeline exit {res['exit_code']} — "
                "refusing to report a failed run")
            return 1
        runs.append({
            "repeat": i + 1,
            "counting_peak_bytes": res["counting_peak_bytes"],
            "write_peak_sampled_bytes": res["write_peak_sampled_bytes"],
            "end_to_end_peak_bytes": res["end_to_end_peak_bytes"],
            "gnu_time_maxrss_kb": res["gnu_time_maxrss_kb"],
            "wall_s": float(res["time_fields"].get(
                "elapsed_s", res["wall_monotonic_s"])),
            "total_kmers": stats["total_kmers"],
            "unique_kmers": stats["unique_kmers"],
            "write_marker_t": res["write_marker_t"],
            "n_samples": res["n_samples"],
            "binary_sha256": bin_sha,
        })
    log(f"report-only-4m: regenerating from {repeats} recorded timelines "
        f"(binary {bin_sha[:16]}...)")
    return _report_4m(runs, size, threads, memory_max, repeats, meta)


def _write_markdown(s):
    cp, wp, ep, wall = (s["counting_peak_gib"], s["write_peak_sampled_gib"],
                        s["end_to_end_peak_gib"], s["wall_s"])
    pr = s["process_peak_rss_gib"]
    p = s["crr_projection"]
    lines = [
        "# rustkmer compact-core peak-RSS report (plan 05-03, 05-V8)",
        "",
        f"**Label: `methodology_validation`** — 4M-record CRR1936095 slice, "
        "NOT the BENCH-02 milestone. BENCH-02 is NOT claimed; the CRR "
        "verdict run is user-scheduled (D-04, 05-V9 MANUAL).",
        "",
        f"- git: `{s['git_sha']}`  rustc: `{s['rustc']}`",
        f"- host: {s['host'].get('nproc', '?')} cores, "
        f"{s['host'].get('ram_gb', '?')} GB RAM, "
        f"cpu parts {s['host'].get('cpu_part_histogram', {})}",
        f"- input: `{s['input']}` ({s['input_meta'].get('records', '?')} reads, "
        f"{s['input_meta'].get('bases', '?')} bases)",
        f"- k=31 canonical, --size {s['size_hint']}, --threads {s['threads']}, "
        f"MemoryMax={s['memory_max']}, repeats={s['repeats']} (cold-cache "
        "evict + fresh release build before EVERY repeat)",
        f"- totals: {s['total_kmers']} / distinct {s['unique_kmers']}",
        "",
        "## Phase-resolved peaks (cgroup v2 memory.peak / memory.current, "
        "~100 ms sampling)",
        "",
        "| phase | median GiB | min GiB | max GiB |",
        "|---|---|---|---|",
        f"| counting (peak at write-start marker) | {cp['median']} | "
        f"{cp['min']} | {cp['max']} |",
        f"| write (sampled current after marker) | {wp['median']} | "
        f"{wp['min']} | {wp['max']} |",
        f"| end-to-end (memory.peak at exit) | {ep['median']} | "
        f"{ep['min']} | {ep['max']} |",
        f"| **process peak RSS (GNU time maxrss)** | {pr['median']} | "
        f"{pr['min']} | {pr['max']} |",
        "",
        f"Wall median {wall['median']:.2f}s (min {wall['min']:.2f}s, "
        f"max {wall['max']:.2f}s).",
        "",
        "**Metric caveat (honest reporting):** the cgroup `memory.peak` / "
        "`memory.current` rows are a SUPERSET of process RSS — the scope also "
        "charges reclaimable page cache (input `.gz` reads + output `.rkdb` "
        "writes) and `gunzip` decompression children, and the write/end-to-end "
        "cgroup peaks plateau at the `MemoryMax` cap (16 GiB), so they are "
        "page-cache-inclusive UPPER BOUNDS, not clean process RSS. The "
        "**GNU-time process maxrss** row is the fair-comparison metric (matches "
        "how jellyfish's 45.19 GiB was measured). The counting-phase cgroup "
        "peak (~9 GiB compact table, sampled at the write-start marker before "
        "the output write fills page cache) is the clean compact-engagement "
        "signal (>= 8 GiB anti-vacuity floor).",
        "",
        s["phase_boundary_note"],
        "",
        "## CRR projection (methodology_validation — projection, NOT measured)",
        "",
        f"- CRR distinct (REPORT.md): {p['crr_distinct']:,}; --size "
        f"{p['crr_size_hint']:,} -> capacity 2^32 slots",
        f"- counting table model: 2^32 x 9 B = "
        f"{p['crr_counting_table_gib_model']} GiB",
        f"- keys-only sort model: 8 B/distinct = {p['crr_keys_gib_model']} GiB",
        f"- cgroup-scaled write delta (UPPER BOUND, page-cache-inclusive): "
        f"{p['slice_bytes_per_distinct_write']} B/distinct -> "
        f"{_gib(p['crr_keys_bytes_measurement_scaled'])} GiB at CRR scale",
        f"- process-RSS-scaled write delta (cleaner, GNU time): "
        f"{_gib(p['crr_keys_bytes_process_rss_scaled'])} GiB at CRR scale",
        f"- **projected keys-only end-to-end: "
        f"{p['crr_end_to_end_gib_model']} GiB (model) / "
        f"{p['crr_end_to_end_gib_process_rss_scaled']} GiB (process-RSS-scaled) "
        f"/ {p['crr_end_to_end_gib_measurement_scaled']} GiB "
        "(cgroup-scaled upper bound)**",
        f"- jellyfish 2.3.1 measured CRR peak: {p['jellyfish_rss_gib']} GiB; "
        f"pre-Phase-5 rustkmer end-to-end: {p['pre_phase5_rk_end_to_end_gib']} GiB",
        f"- keys-only projection exceeds jellyfish: "
        f"{p['keys_only_projection_exceeds_jellyfish']} -> Plan-04 "
        "prefix-bucketed write gate FIRES",
        "",
        p["note"],
        "",
        "## Per-repeat detail",
        "",
        "| repeat | counting GiB | write GiB | end-to-end GiB | proc RSS GiB | wall s |",
        "|---|---|---|---|---|---|",
    ]
    for r in s["runs"]:
        lines.append(
            f"| {r['repeat']} | {_gib(r['counting_peak_bytes'])} | "
            f"{_gib(r['write_peak_sampled_bytes'])} | "
            f"{_gib(r['end_to_end_peak_bytes'])} | "
            f"{_gib(int(r['gnu_time_maxrss_kb']) * 1024 if r['gnu_time_maxrss_kb'] is not None else None)} | {r['wall_s']:.2f} |"
        )
    lines += [
        "",
        "Timelines: `target/benchmarks/rss-compact/logs/slice4m-repeat*.timeline.json`.",
        "",
    ]
    (BENCH_DIR / "report-rss-compact.md").write_text("\n".join(lines))


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    mode = ap.add_mutually_exclusive_group(required=True)
    mode.add_argument("--self-test", action="store_true",
                      help="sampler/scope smoke test (known-size workload)")
    mode.add_argument("--micro-slice", action="store_true",
                      help="05-V8 micro-slice gate (byte-identity + compact "
                           "lazy-page engagement band)")
    mode.add_argument("--slice-4m", action="store_true",
                      help="4M slice measurement + CRR projection")
    mode.add_argument("--report-only-4m", action="store_true",
                      help="regenerate the 4M report from recorded timelines "
                           "(no recount; for reporting-only changes)")
    ap.add_argument("--size", type=int, default=700_000_000,
                    help="--size capacity hint (default 700000000 -> 2^30)")
    ap.add_argument("--threads", type=int, default=None,
                    help="worker threads (default: 2 micro-slice, 8 slice-4m)")
    ap.add_argument("--memory-max", default="16G",
                    help="scope MemoryMax (default 16G; >4 GiB escape)")
    ap.add_argument("--repeats", type=int, default=3,
                    help="slice-4m repeats (median; default 3)")
    args = ap.parse_args()

    if args.self_test:
        return self_test()
    if args.micro_slice:
        return micro_slice(args.size, args.threads or 2, args.memory_max)
    if args.report_only_4m:
        return report_only_4m(args.size, args.threads or 8, args.memory_max,
                              args.repeats)
    return slice_4m(args.size, args.threads or 8, args.memory_max, args.repeats)


if __name__ == "__main__":
    sys.exit(main())