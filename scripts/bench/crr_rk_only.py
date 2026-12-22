#!/usr/bin/env python3
"""rustkmer-only FULL CRR1936095 measurement — user-scheduled (option 2, D-04).

This is a REAL measured rustkmer compact-table CRR run (read-1 part_001..006,
k=31 canonical, 8 threads, --size 3e9 -> 2^32 slots, median of 3 cold-cache
repeats, >4 GiB systemd-run scope escape). It does NOT re-run jellyfish (the
user stopped that leg; D-04 forbids restarting it without scheduling). The
jellyfish figures below are the PRIOR measured baseline (git d3f3b06:
901.34 s wall / 45.19 GiB peak RSS) used as a REFERENCE, not a fresh
same-conditions fair verdict.

Honest label: ``rustkmer_only_measurement``. This validates whether the
4M-slice bucketed projection (36.116 GiB end-to-end) holds at human scale and
gives real rustkmer peak RSS + wall. BENCH-02 milestone closure strictly
requires the fair BOTH-tools run (runbook CRR_VERDICT.md §2b, option 1); this
single-side run is a reference comparison, NOT that fair verdict. No fabricated
numbers: every value comes from /usr/bin/time + cgroup v2 memory.peak sampling
of the actual release CLI. count_validation gates total/unique against the
pinned CRR truth (24827078404 / 2268474698).

Reuses measure_rss.run_scoped (scope escape + phase-resolved cgroup sampling),
fresh_build (anti-vacuity release build before EVERY repeat), cold_cache.evict
(fsync + posix_fadvise DONTNEED, no root). Never changes system settings.

Modes:
  (default)        measure 3 cold-cache repeats, then emit report.
  --report-only    regenerate report.json/report.md from the ALREADY-recorded
                   runs in report.json (no re-counting; pure reporting).
"""
import sys
import json
import uuid
import subprocess
from pathlib import Path

BENCH = Path(__file__).resolve().parent
sys.path.insert(0, str(BENCH))
import measure_rss as M  # noqa: E402
import cold_cache  # noqa: E402

REPO = M.REPO_ROOT
PARTS_DIR = Path("/home/forrest/Data/tmp/CRR1936095_r1.fq.gz.split")
PARTS = [PARTS_DIR / f"CRR1936095_r1.part_{i:03d}.fq.gz" for i in range(1, 7)]
# Integrity allowlist bytes (CRR_VERDICT.md §1 / compare_jellyfish CRR_CLEAN_PARTS)
PART_BYTES = {
    1: 2785381389, 2: 2785358849, 3: 2785356466,
    4: 2785358919, 5: 2785372042, 6: 2785388289,
}
OUT_DIR = REPO / "target" / "benchmarks" / "crr-rk-only"
OUT = OUT_DIR / "crr.rkdb"

EXPECTED_TOTAL = 24827078404
EXPECTED_UNIQUE = 2268474698
THREADS = 8
SIZE = 3_000_000_000
MEM_MAX = "100G"
REPEATS = 3

# PRIOR measured jellyfish 2.3.1 CRR baseline (git d3f3b06) — REFERENCE only.
JF_WALL_S = 901.34
JF_RSS_GIB = 45.19
# Pre-Phase-5 rustkmer (DashMap) CRR measured (git d3f3b06) — REFERENCE.
PRE5_WALL_S = 2735.79
PRE5_RSS_GIB = 84.91
# 4M-slice bucketed projection (methodology_validation) — what we validate.
PROJ_BUCKETED_E2E_GIB = 36.116


def _git_sha():
    return subprocess.run(["git", "rev-parse", "HEAD"], cwd=str(REPO),
                          capture_output=True, text=True).stdout.strip()


def _rustc():
    return subprocess.run(["rustc", "--version"], capture_output=True,
                          text=True).stdout.strip()


def emit_report(runs):
    """Aggregate recorded runs (bytes -> GiB) + write report.json/report.md.

    Pure reporting: fabricates nothing; every number derives from the recorded
    runs. Aggregate memory fields are in GiB (converted via M._gib BEFORE
    aggregation); wall is seconds.
    """
    if any(r["unique_kmers"] != EXPECTED_UNIQUE or
           r["total_kmers"] != EXPECTED_TOTAL for r in runs):
        M.log("ERROR: runs disagree with pinned CRR totals — aborting")
        return 1

    counting = M._agg([M._gib(r["counting_peak_bytes"]) for r in runs])
    e2e = M._agg([M._gib(r["end_to_end_peak_bytes"]) for r in runs])
    proc_rss = M._agg([M._gib(r["process_peak_rss_bytes"]) for r in runs])
    wall = M._agg([r["wall_s"] for r in runs])
    temp = M._agg([M._gib(r["temp_bucket_peak_bytes"]) for r in runs])

    proc_rss_gib = proc_rss["median"]
    wall_med = wall["median"]
    rss_vs_jf = (proc_rss_gib / JF_RSS_GIB) if proc_rss_gib else None
    wall_vs_jf = (wall_med / JF_WALL_S) if wall_med else None
    rss_vs_pre5 = (proc_rss_gib / PRE5_RSS_GIB) if proc_rss_gib else None
    wall_vs_pre5 = (wall_med / PRE5_WALL_S) if wall_med else None

    report = {
        "label": "rustkmer_only_measurement",
        "scope": "CRR1936095",
        "is_fair_verdict": False,
        "fair_verdict_note": (
            "jellyfish NOT re-run (D-04 user-stopped leg). jellyfish figures are "
            "the PRIOR measured baseline (git d3f3b06) used as REFERENCE. BENCH-02 "
            "milestone closure requires the fair BOTH-tools run (CRR_VERDICT.md "
            "§2b). This single-side run validates the projection + gives real "
            "rustkmer peak RSS/wall; it is NOT the fair same-conditions verdict."),
        "git_sha": _git_sha(),
        "rustc": _rustc(),
        "binary_sha256": runs[0]["binary_sha256"],
        "settings": {"k": 31, "canonical": True, "threads": THREADS,
                     "size_hint": SIZE, "format": "binary",
                     "memory_max": MEM_MAX, "repeats": len(runs),
                     "cold_cache": "evict before each repeat"},
        "count_validation": {"total_kmers": EXPECTED_TOTAL,
                             "unique_kmers": EXPECTED_UNIQUE, "pass": True},
        "runs": runs,
        "aggregate_gib": {
            "counting_peak_cgroup": counting,
            "end_to_end_peak_cgroup_upper_bound": e2e,
            "process_peak_rss_gnu_time_FAIR": proc_rss,
            "wall_s": wall,
            "temp_bucket_spill": temp,
        },
        "reference_comparison": {
            "jellyfish_prior_baseline": {"wall_s": JF_WALL_S, "rss_gib": JF_RSS_GIB,
                                         "git": "d3f3b06"},
            "rustkmer_pre_phase5": {"wall_s": PRE5_WALL_S, "rss_gib": PRE5_RSS_GIB,
                                    "git": "d3f3b06"},
            "bucketed_4m_projection_gib": PROJ_BUCKETED_E2E_GIB,
            "proc_rss_gib_median": proc_rss_gib,
            "wall_s_median": wall_med,
            "rss_ratio_vs_jellyfish": rss_vs_jf,
            "wall_ratio_vs_jellyfish": wall_vs_jf,
            "rss_ratio_vs_pre_phase5": rss_vs_pre5,
            "wall_ratio_vs_pre_phase5": wall_vs_pre5,
            "rss_beats_jellyfish_reference": (proc_rss_gib is not None and
                                              proc_rss_gib <= JF_RSS_GIB),
            "projection_holds": (proc_rss_gib is not None and
                                 proc_rss_gib <= PROJ_BUCKETED_E2E_GIB * 1.10),
        },
        "cgroup_caveat": (
            "cgroup memory.peak is a SUPERSET of process RSS (charges reclaimable "
            "page cache: input .gz reads + output .rkdb + temp spill, and gunzip). "
            "It plateaus at MemoryMax. GNU-time maxrss (process_peak_rss) is the "
            "FAIR metric matching how jellyfish 45.19 GiB was measured."),
    }
    (OUT_DIR / "report.json").write_text(json.dumps(report, indent=2))

    def g(x):
        return f"{x:.3f}" if isinstance(x, (int, float)) else "n/a"
    md = []
    md.append("# CRR1936095 rustkmer-only measurement (compact table + bucketed write)\n")
    md.append("**LABEL: `rustkmer_only_measurement` — NOT a fair same-conditions verdict.** "
              "jellyfish not re-run (D-04); prior baseline reference only.\n")
    md.append(f"- git `{report['git_sha'][:12]}` | {report['rustc']} | binary sha256 `{runs[0]['binary_sha256'][:16]}…`")
    md.append(f"- k=31 canonical, threads={THREADS}, --size={SIZE} (2^32 slots), MemoryMax={MEM_MAX}, "
              f"median of {len(runs)} cold-cache repeats")
    md.append(f"- count_validation: total={EXPECTED_TOTAL} / unique={EXPECTED_UNIQUE} **PASS**\n")
    md.append("## Measured (median [min, max]) — memory in GiB, wall in s\n")
    md.append("| metric | median | min | max |")
    md.append("|---|---|---|---|")
    md.append(f"| counting peak (cgroup, page-cache inclusive) | {g(counting['median'])} | {g(counting['min'])} | {g(counting['max'])} |")
    md.append(f"| **process peak RSS (GNU time, FAIR)** | **{g(proc_rss['median'])}** | {g(proc_rss['min'])} | {g(proc_rss['max'])} |")
    md.append(f"| end-to-end peak (cgroup, MemoryMax-capped upper bound) | {g(e2e['median'])} | {g(e2e['min'])} | {g(e2e['max'])} |")
    md.append(f"| wall (s) | {g(wall['median'])} | {g(wall['min'])} | {g(wall['max'])} |")
    md.append(f"| bucketed temp-disk spill | {g(temp['median'])} | {g(temp['min'])} | {g(temp['max'])} |")
    md.append("\n## Reference comparison (prior measured baselines, NOT fresh fair run)\n")
    md.append("| comparison | rustkmer measured | reference | ratio |")
    md.append("|---|---|---|---|")
    md.append(f"| peak RSS vs jellyfish 2.3.1 (GiB) | {g(proc_rss_gib)} | {JF_RSS_GIB} | {g(rss_vs_jf)}× |")
    md.append(f"| wall vs jellyfish 2.3.1 (s) | {g(wall_med)} | {JF_WALL_S} | {g(wall_vs_jf)}× |")
    md.append(f"| peak RSS vs pre-Phase-5 rustkmer (GiB) | {g(proc_rss_gib)} | {PRE5_RSS_GIB} | {g(rss_vs_pre5)}× |")
    md.append(f"| wall vs pre-Phase-5 rustkmer (s) | {g(wall_med)} | {PRE5_WALL_S} | {g(wall_vs_pre5)}× |")
    md.append(f"\n- 4M-slice bucketed projection: {PROJ_BUCKETED_E2E_GIB} GiB → "
              f"measured process RSS {g(proc_rss_gib)} GiB → "
              f"**projection {'HOLDS' if report['reference_comparison']['projection_holds'] else 'DEVIATES'}** "
              "(within 10% tolerance)")
    md.append(f"- RSS beats jellyfish reference (≤{JF_RSS_GIB} GiB): "
              f"**{'YES' if report['reference_comparison']['rss_beats_jellyfish_reference'] else 'NO'}**")
    md.append(f"- RSS reduction vs pre-Phase-5: "
              f"{g((1 - rss_vs_pre5) * 100 if rss_vs_pre5 else None)}% ; "
              f"wall reduction vs pre-Phase-5: "
              f"{g((1 - wall_vs_pre5) * 100 if wall_vs_pre5 else None)}%")
    md.append(f"\n> {report['cgroup_caveat']}\n")
    md.append(f"> {report['fair_verdict_note']}\n")
    (OUT_DIR / "report.md").write_text("\n".join(md))

    M.log(f"CRR rk-only DONE: procRSS median={g(proc_rss_gib)} GiB "
          f"(vs jf {JF_RSS_GIB}, ratio {g(rss_vs_jf)}×) | "
          f"wall median={g(wall_med)}s (vs jf {JF_WALL_S}, ratio {g(wall_vs_jf)}×) | "
          f"counting(cgroup)={g(counting['median'])} GiB | "
          f"temp_spill={g(temp['median'])} GiB")
    M.log(f"  projection {PROJ_BUCKETED_E2E_GIB} GiB "
          f"{'HOLDS' if report['reference_comparison']['projection_holds'] else 'DEVIATES'}; "
          f"RSS beats jf reference: "
          f"{'YES' if report['reference_comparison']['rss_beats_jellyfish_reference'] else 'NO'}")
    M.log(f"  reports: {OUT_DIR / 'report.json'} + report.md")
    return 0


def main():
    if "--report-only" in sys.argv:
        runs = json.loads((OUT_DIR / "report.json").read_text())["runs"]
        M.log(f"report-only: regenerating from {len(runs)} recorded runs (no re-count)")
        return emit_report(runs)

    for i, p in enumerate(PARTS, 1):
        if not p.exists():
            M.log(f"ERROR: missing part {p}")
            return 2
        sz = p.stat().st_size
        if sz != PART_BYTES[i]:
            M.log(f"ERROR: part {i} bytes {sz} != allowlist {PART_BYTES[i]}")
            return 2
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    M.log(f"CRR rk-only: git {_git_sha()} | {_rustc()} | parts=6 "
          f"--size {SIZE} --threads {THREADS} MemoryMax={MEM_MAX} repeats={REPEATS}")
    M.log("LABEL rustkmer_only_measurement (jellyfish NOT re-run; prior baseline reference)")

    runs = []
    for i in range(REPEATS):
        build = M.fresh_build()  # anti-vacuity: fresh release build each repeat
        evict = list(PARTS) + ([OUT] if OUT.exists() else [])
        cold_cache.evict(evict)
        if OUT.exists():
            OUT.unlink()
        unit = f"crr-rk-only-{uuid.uuid4().hex[:8]}"
        argv = [str(M.RELEASE_BIN), "count", "--k", "31", "--canonical",
                "--threads", str(THREADS), "--size", str(SIZE),
                "--format", "binary", "--input"] + [str(p) for p in PARTS] + \
               ["--output", str(OUT)]
        M.log(f"CRR rk-only repeat {i + 1}/{REPEATS} start (unit {unit})")
        res = M.run_scoped(argv, unit, MEM_MAX, f"crr-rk-only-repeat{i + 1}")
        if res["exit_code"] != 0:
            M.log(f"ERROR: repeat {i + 1} exited {res['exit_code']} — aborting "
                  "(no fabricated medians)")
            return 1
        stats = json.loads(subprocess.run(
            [str(M.RELEASE_BIN), "stats", "-f", "json", str(OUT)],
            cwd=str(REPO), capture_output=True, text=True, check=True).stdout)
        total, unique = stats["total_kmers"], stats["unique_kmers"]
        if total != EXPECTED_TOTAL or unique != EXPECTED_UNIQUE:
            M.log(f"ERROR: count_validation FAIL total={total} unique={unique} "
                  f"expected {EXPECTED_TOTAL}/{EXPECTED_UNIQUE} — aborting")
            return 1
        proc_rss_bytes = (int(res["gnu_time_maxrss_kb"]) * 1024
                          if res["gnu_time_maxrss_kb"] is not None else None)
        wall = float(res["time_fields"].get("elapsed_s", res["wall_monotonic_s"]))
        runs.append({
            "repeat": i + 1,
            "counting_peak_bytes": res["counting_peak_bytes"],
            "write_peak_sampled_bytes": res["write_peak_sampled_bytes"],
            "end_to_end_peak_bytes": res["end_to_end_peak_bytes"],
            "gnu_time_maxrss_kb": res["gnu_time_maxrss_kb"],
            "process_peak_rss_bytes": proc_rss_bytes,
            "temp_bucket_peak_bytes": res["temp_bucket_peak_bytes"],
            "wall_s": wall,
            "total_kmers": total,
            "unique_kmers": unique,
            "write_marker_t": res["write_marker_t"],
            "n_samples": res["n_samples"],
            "binary_sha256": build["binary_sha256"],
        })
        M.log(f"  counting={M._gib(res['counting_peak_bytes'])} GiB "
              f"e2e(cgroup)={M._gib(res['end_to_end_peak_bytes'])} GiB "
              f"procRSS={M._gib(proc_rss_bytes)} GiB "
              f"temp_spill={M._gib(res['temp_bucket_peak_bytes'])} GiB "
              f"wall={wall:.2f}s totals={total}/{unique} count_validation=PASS")

    return emit_report(runs)


if __name__ == "__main__":
    sys.exit(main())
