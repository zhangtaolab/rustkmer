#!/usr/bin/env python3
"""Workload orchestration for the rustkmer benchmark harness (D-02).

04-01 TRACER: --synthetic count workload
(``count.synthetic.k31.canonical``).
04-02: --synthetic ALSO runs ``merge.synthetic.k31`` — per-mate .rkdb
fixtures -> time-wrapped CLI merge measuring the END-TO-END CLI peak
(the Phase 3 deferred BENCH-03/D-07 observation), pinned by EXACT
conservation against the combined count. This is the EVOLVING module:
the stable measurement core (measure.py / cold_cache.py / report.py) is
imported without editing.
04-03: --real wires the LOCAL real yeast dataset SRR3265401 (D-09) —
clean-file allowlist + whole-file MD5/size integrity gate BEFORE counting
(mirror REPORT hard gate; corrupt != absent), count.real.SRR3265401.k31 +
merge.real.SRR3265401.k31 with EXACT conservation validation
(885923194 observations / 36843075 distinct at k=31 canonical), the
REAL-SCALE end-to-end merge peak observation (D-07), and report-real.json
(SEPARATE from the synthetic CI report/baseline). Absent data degrades to
the synthetic gate with a NOTICE (BENCH-04); --data-root overrides the
input root for that proof. D-09 caveat: SRR3265401 is yeast (~12 Mb),
methodology-validation only — NOT the BENCH-02 CRR1936095 milestone.

Pipeline: cargo build --release FIRST (always rebuild — RESEARCH pitfall 7)
-> deterministic fixtures (gen_synthetic) -> sequential timed repeats with
cold-cache eviction (measure.run_repeated) -> exact conservation validation
via `rustkmer stats -f json` -> JSON + Markdown report under target/benchmarks/
(gitignored; the committed baseline lives at scripts/bench/baselines/).

Peak RSS comes from GNU time %M end-to-end (D-07) — never from the stats
command's own memory field, which is not the measured process's peak.
"""

import argparse
import hashlib
import json
import subprocess
import sys
from pathlib import Path

import gen_synthetic
import measure
import report

REPO_ROOT = measure.REPO_ROOT
DEFAULT_OUT_DIR = REPO_ROOT / "target" / "benchmarks"

K = 31
READS = 2000
READ_LEN = 100
SEED = 42
HASH_SIZE = 200000  # initial DashMap capacity; > 140000 distinct avoids regrowth

# ---------------------------------------------------------------------------
# 04-03 real-data constants (D-09). The REAL local yeast dataset SRR3265401
# (Saccharomyces cerevisiae, ~12 Mb genome, paired-end). These are EXTERNAL
# gitignored read-only inputs referenced by PATH only — never committed,
# never modified. ONLY the two clean published files are used (exact-name
# allowlist); .part*/.tail*/.assembling/.attempt/.prefix siblings are BAD
# download fragments and MUST NOT be used. Whole-file MD5 + byte size are
# verified BEFORE counting (mirror the REPORT hard gate). Conservation
# figures below are the documented k=31 canonical values.
#
# D-09 caveat / pitfall 8: SRR3265401 is yeast, NOT human-scale CRR1936095.
# It validates the harness/methodology (BENCH-01/03) and yields real-data
# measurements, but does NOT satisfy the BENCH-02 CRR1936095 milestone SC.
REAL_DATA_ROOT_DEFAULT = REPO_ROOT / "data" / "SRR3265401" / "input"
REAL_CLEAN_FILES = {
    "SRR3265401_1.fastq.gz": {
        "bytes": 421392234,
        "md5": "184b0c1a30be5270561a1e35ddb3088b",
    },
    "SRR3265401_2.fastq.gz": {
        "bytes": 419670791,
        "md5": "1b505170772b66c6bca6b774734ca069",
    },
}
REAL_FRAGMENT_MARKERS = (".part", ".tail", ".assembling", ".attempt", ".prefix")
REAL_TOTAL_KMERS = 885923194   # valid k-mer windows == count observations
REAL_UNIQUE_KMERS = 36843075   # distinct canonical k-mers
REAL_READS = 13075986          # 2 x 6537993 spots (provenance, REPORT :104)
REAL_BASES = 1278223010        # provenance, REPORT :106
REAL_HASH_SIZE = 100000000     # REPORT --size 100000000
REAL_INPUT_SCOPE = (
    "SRR3265401 (yeast, methodology-validation; NOT the BENCH-02 "
    "CRR1936095 milestone)"
)


def _stats_json(db_path):
    """Exact stats for a .rkdb via `rustkmer stats -f json`."""
    proc = subprocess.run(
        [str(measure.RELEASE_BIN), "stats", "-f", "json", str(db_path)],
        cwd=str(REPO_ROOT), capture_output=True, text=True, check=True)
    return json.loads(proc.stdout)


def run_merge_workload(r1, r2, count_stats, repeats, threads, out_dir):
    """merge.synthetic.k31: per-mate counts -> time-wrapped CLI merge.

    BENCH-03 / D-07 (Phase 3 deferred, 03-VERIFICATION.md:76-88): GNU time
    %M around the WHOLE `rustkmer merge` CLI process captures the peak
    INCLUDING the pre-merge materialization in src/cli/commands/merge.rs
    (:165 reference_db, :177/:242 per-input validation loops, :396
    --check-compatibility Vec) BEFORE the bounded core at :455
    (merge_databases_to_path). This is NOT the bounded library core peak
    that tests/merge_bounded_memory_tests.rs proves chunk-bounded via
    VmRSS + poll; it complements that test with the end-to-end CLI view.
    """
    out_dir = Path(out_dir)

    # (a) Fixture prep: count EACH mate separately with the release CLI at
    # the SAME k/canonical/threads/size as the count workload. These per-mate
    # counts are SETUP (stats recorded below); the timed merge is the workload.
    mates = []
    for mate, fq in (("m1", r1), ("m2", r2)):
        db = out_dir / f"{mate}.rkdb"
        subprocess.run(
            [str(measure.RELEASE_BIN), "count",
             "-k", str(K), "-C",
             "--threads", str(threads),
             "--size", str(HASH_SIZE),
             "--format", "binary",
             "-i", str(fq),
             "-o", str(db)],
            cwd=str(REPO_ROOT), check=True, stdout=subprocess.DEVNULL)
        mates.append(db)
    m1, m2 = mates
    mate_stats = [_stats_json(db) for db in mates]

    # (b) Time the merge END-TO-END: sequential repeats (measure.run_repeated),
    # cold-cache evict of both .rkdb inputs before EACH repeat. merge has no
    # --threads flag; its thread count is --num-threads (merge.rs:122-128,
    # default 0 = all cores, also RAYON_NUM_THREADS) — pass T to match the
    # count workload's --threads T (D-03 matched threads).
    merged_path = out_dir / "merged.rkdb"
    workload_name = "merge.synthetic.k31"
    argv = [
        str(measure.RELEASE_BIN), "merge",
        "-i", str(m1), str(m2),
        "-o", str(merged_path),
        "--num-threads", str(threads),
    ]
    log_dir = out_dir / "logs" / workload_name
    stats = measure.run_repeated(argv, repeats, [m1, m2], log_dir)

    # (c) Validate by EXACT conservation (03-04 lesson: exact counts, never
    # non-emptiness). R2 = revcomp(R1): each mate holds the same 140000
    # canonical k-mers at count 1; merge sums counts -> max_count 2, total
    # observations 280000, distinct 140000. ALSO assert equality with the
    # combined-count workload's stats: merge(per-mate) == count(both mates),
    # so the invariant is computed, not just hardcoded. Exit non-zero on any
    # mismatch.
    s = _stats_json(merged_path)
    expected_total = READS * (READ_LEN - K + 1) * 2
    expected_unique = READS * (READ_LEN - K + 1)
    checks = [
        ("merged total_kmers", s["total_kmers"], expected_total),
        ("merged unique_kmers", s["unique_kmers"], expected_unique),
        ("merged max_count", s["max_count"], 2),
        ("merged total_kmers == combined count",
         s["total_kmers"], count_stats["total_kmers"]),
        ("merged unique_kmers == combined count",
         s["unique_kmers"], count_stats["unique_kmers"]),
        ("merged max_count == combined count",
         s["max_count"], count_stats["max_count"]),
    ]
    for name, ms in zip(("m1", "m2"), mate_stats):
        checks.append((f"{name} total_kmers", ms["total_kmers"], expected_unique))
        checks.append((f"{name} unique_kmers", ms["unique_kmers"], expected_unique))
        checks.append((f"{name} max_count", ms["max_count"], 1))
    for label, got, want in checks:
        if got != want:
            print(f"MERGE VALIDATION FAIL: {label}={got} (expected {want})",
                  file=sys.stderr)
            sys.exit(1)
    # Hard gates: exit_status 0 (run_repeated fail-fasts on non-zero) +
    # conservation (above) + peak_rss_kb present and > 0.
    if stats["peak_rss_kb"]["median"] <= 0:
        print("MERGE VALIDATION FAIL: peak_rss_kb median <= 0 "
              "(end-to-end merge peak not captured)", file=sys.stderr)
        sys.exit(1)

    merge_median_kb = stats["peak_rss_kb"]["median"]
    return {
        "name": workload_name,
        "input": "synthetic",
        "inputs": [m1.name, m2.name],
        "k": K,
        "canonical": True,
        "sorted": s.get("sorted", True),
        "repeats": repeats,
        "wall_clock_s": stats["wall_clock_s"],
        "peak_rss_kb": stats["peak_rss_kb"],
        "exit_status": stats["exit_status"],
        "output_validation": {
            "total_kmers": s["total_kmers"],
            "unique_kmers": s["unique_kmers"],
            "max_count": s["max_count"],
        },
        "notes": [
            "END-TO-END CLI merge peak (GNU time %M, kernel ru_maxrss) — NOT "
            "the bounded library core peak: src/cli/commands/merge.rs "
            "materializes whole inputs BEFORE the bounded core — :165 "
            "reference_db, :177/:242 per-input validation loops, :396 "
            "--check-compatibility Vec — then merge_databases_to_path runs "
            "at :455 (the chunk-bounded core proven by "
            "tests/merge_bounded_memory_tests.rs VmRSS+poll, Phase 3)",
            "Phase 3 deferred BENCH-03/D-07 observation "
            "(03-VERIFICATION.md:76-88): net end-to-end CLI peak ~2x the "
            "largest input at real-data scale; on tiny synthetic fixtures "
            "the effect is small — the ~2x claim is a real-data-scale "
            "observation for 04-03, NOT asserted as a gate here",
            "observed merge peak vs count peak on this run: "
            f"merge median={merge_median_kb}KB (RESEARCH probe: "
            "38080 > 16792 KB on synthetic)",
            "conservation: merge(per-mate) == count(both mates): "
            f"total_kmers={s['total_kmers']}, unique_kmers={s['unique_kmers']}, "
            f"max_count={s['max_count']} (each mate: {expected_unique} "
            "observations at count 1; R2 = revcomp(R1))",
            "fixture prep: each mate counted separately (m1.rkdb/m2.rkdb) at "
            "the same k/canonical/threads/size as the count workload; threads "
            "matched via --num-threads (merge has no --threads flag)",
            "cold-cache evict of m1.rkdb + m2.rkdb (posix_fadvise DONTNEED, "
            "no root) before each repeat; one CLI process at a time",
            f"raw time logs: {log_dir}",
        ],
    }


class IntegrityError(RuntimeError):
    """HARD integrity failure: a selected clean file is corrupt/incomplete.

    Distinct from ABSENCE (NOTICE + synthetic fallback, BENCH-04): a
    corrupt/MD5-mismatched file is NEVER silently benchmarked or degraded
    (D-09 / T-04-05 — integrity is not degradation).
    """


def _md5_file(path):
    """Whole-file MD5, chunked (stdlib only)."""
    h = hashlib.md5()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def _verify_clean_file(path, expected_bytes, expected_md5):
    """Size + whole-file MD5 gate for ONE allowlisted clean file (REPORT
    mirror). Raises IntegrityError on any mismatch — a hard error, never a
    degradation. Returns the verification record for the report."""
    path = Path(path)
    actual_bytes = path.stat().st_size
    if actual_bytes != expected_bytes:
        raise IntegrityError(
            f"INTEGRITY FAIL: {path} size={actual_bytes} B "
            f"(expected {expected_bytes} B) — corrupt/truncated file; "
            "refusing to benchmark (D-09 hard gate, NOT degradation)")
    actual_md5 = _md5_file(path)
    if actual_md5 != expected_md5:
        raise IntegrityError(
            f"INTEGRITY FAIL: {path} md5={actual_md5} "
            f"(expected {expected_md5}) — corrupt file; refusing to "
            "benchmark (D-09 hard gate, NOT degradation)")
    return {
        "name": path.name,
        "path": str(path),
        "bytes": actual_bytes,
        "bytes_expected": expected_bytes,
        "md5_expected": expected_md5,
        "md5_actual": actual_md5,
        "verified": True,
    }


def check_real_inputs(data_root):
    """Clean-file allowlist + integrity gate (D-09, T-04-05).

    Selection is by EXACT published name only — the directory is NEVER
    globbed for inputs. .part*/.tail*/.assembling/.attempt/.prefix siblings
    are bad download fragments: they are recorded as rejected and can never
    be selected (their presence alone does not make data 'present').

    Returns ("ok", info) when both clean files pass size + whole-file MD5;
    ("absent", info) when NEITHER clean file exists (BENCH-04 degradation).
    Raises IntegrityError (hard error) on any present-but-corrupt file or an
    incomplete pair (one mate present, the other missing — a partial dataset
    is neither 'absent' nor valid).
    """
    data_root = Path(data_root)
    records, missing, rejected = [], [], []
    if data_root.is_dir():
        # Listing is ONLY to record rejected fragments as evidence; input
        # selection below remains the exact-name allowlist (never a glob).
        for entry in sorted(data_root.iterdir()):
            name = entry.name
            if name in REAL_CLEAN_FILES:
                continue
            if any(name.startswith(stem)
                   and any(marker in name[len(stem):]
                           for marker in REAL_FRAGMENT_MARKERS)
                   for stem in REAL_CLEAN_FILES):
                rejected.append(name)
    for name, spec in REAL_CLEAN_FILES.items():
        path = data_root / name
        if not path.is_file():
            missing.append(str(path))
            continue
        records.append(_verify_clean_file(path, spec["bytes"], spec["md5"]))
    if missing and records:
        raise IntegrityError(
            f"INTEGRITY FAIL: incomplete SRR3265401 pair under {data_root}: "
            f"missing {missing} while the other mate is present — a partial "
            "dataset is neither 'absent' (degradation) nor valid; refusing "
            "to benchmark (D-09)")
    if missing:
        return "absent", {
            "data_root": str(data_root),
            "missing": missing,
            "rejected_fragments": rejected,
        }
    return "ok", {
        "data_root": str(data_root),
        "files": records,
        "rejected_fragments": rejected,
    }


def run_real(repeats, threads, out_dir, data_root):
    """--real: MD5-verified real yeast count + merge (BENCH-01/03, D-09).

    Absent data degrades to the synthetic gate with a NOTICE (BENCH-04);
    corrupt data raises IntegrityError (hard error). Outputs stay under
    gitignored target/benchmarks/real/ — the read-only data dir is NEVER
    written to. Reports are report-real.json/report-real.md, SEPARATE from
    the synthetic CI report/baseline.
    """
    out_dir = Path(out_dir)
    real_dir = out_dir / "real"
    real_dir.mkdir(parents=True, exist_ok=True)

    # (a) Integrity gate BEFORE any counting (D-09 hard gate, REPORT mirror).
    status, gate_info = check_real_inputs(data_root)
    if status == "absent":
        print(f"NOTICE: SRR3265401 absent — falling back to synthetic "
              f"(BENCH-04); missing: {', '.join(gate_info['missing'])}",
              file=sys.stderr)
        return run_synthetic(repeats, threads, out_dir)
    by_name = {rec["name"]: Path(rec["path"]) for rec in gate_info["files"]}
    r1 = by_name["SRR3265401_1.fastq.gz"]
    r2 = by_name["SRR3265401_2.fastq.gz"]
    print(f"integrity gate OK: {r1.name} + {r2.name} "
          f"(size + whole-file MD5 verified; "
          f"{len(gate_info['rejected_fragments'])} bad fragments rejected)",
          flush=True)

    # (b) ALWAYS rebuild the release binary before measuring (pitfall 7).
    print("building release binary (cargo build --release)...", flush=True)
    subprocess.run(["cargo", "build", "--release"], cwd=str(REPO_ROOT),
                   check=True)
    sha = measure.git_sha()

    # (c) count.real.SRR3265401.k31 — the EXACT REPORT command (long flags):
    # count --k 31 --canonical --threads 8 --size 100000000 --format binary
    # --input <both clean .gz> --output target/benchmarks/real/….rkdb.
    # GNU time %M end-to-end peak includes in-process gzip decompression
    # (RESEARCH :346). Cold-cache evict BOTH inputs before each repeat;
    # sequential; --repeats defaults to 1 for real (cost), overridable.
    db_path = real_dir / "SRR3265401.k31.rkdb"
    count_name = "count.real.SRR3265401.k31"
    argv = [
        str(measure.RELEASE_BIN), "count",
        "--k", str(K), "--canonical",
        "--threads", str(threads),
        "--size", str(REAL_HASH_SIZE),
        "--format", "binary",
        "--input", str(r1), str(r2),
        "--output", str(db_path),
    ]
    log_dir = real_dir / "logs" / count_name
    stats = measure.run_repeated(argv, repeats, [r1, r2], log_dir)
    s = _stats_json(db_path)
    # EXACT conservation (D-09; 03-04 lesson: exact counts, never
    # non-emptiness). Exit non-zero on any mismatch.
    for label, got, want in (
        ("count.real total_kmers", s["total_kmers"], REAL_TOTAL_KMERS),
        ("count.real unique_kmers", s["unique_kmers"], REAL_UNIQUE_KMERS),
    ):
        if got != want:
            print(f"REAL CONSERVATION FAIL: {label}={got} (expected {want})",
                  file=sys.stderr)
            sys.exit(1)
    count_workload = {
        "name": count_name,
        "input": "real-SRR3265401",
        "inputs": [r1.name, r2.name],
        "k": K,
        "canonical": True,
        "sorted": s.get("sorted", True),
        "repeats": repeats,
        "wall_clock_s": stats["wall_clock_s"],
        "peak_rss_kb": stats["peak_rss_kb"],
        "exit_status": stats["exit_status"],
        "output_validation": {
            "total_kmers": s["total_kmers"],
            "unique_kmers": s["unique_kmers"],
            "max_count": s["max_count"],
        },
        "notes": [
            "EXACT REPORT command: count --k 31 --canonical --threads "
            f"{threads} --size {REAL_HASH_SIZE} --format binary --input "
            "<both clean .gz> --output target/benchmarks/real/"
            "SRR3265401.k31.rkdb (D-09 documented settings)",
            "integrity gate BEFORE counting: exact-name clean-file allowlist "
            "+ whole-file MD5 + byte size (REPORT hard gate mirror); "
            "bad .part/.tail/.assembling/.attempt/.prefix fragments rejected",
            f"conservation VERIFIED: total_kmers={s['total_kmers']} "
            f"(== valid windows {REAL_TOTAL_KMERS}), unique_kmers="
            f"{s['unique_kmers']} (== distinct {REAL_UNIQUE_KMERS}); "
            f"provenance: {REAL_READS} reads / {REAL_BASES} bases "
            "(REPORT :104-112)",
            "peak RSS from GNU time %M (kernel ru_maxrss), end-to-end incl. "
            "in-process gzip decompression (~3 GB decompressed)",
            "cold-cache evict of BOTH clean inputs (posix_fadvise DONTNEED, "
            "no root) before each repeat; one CLI process at a time",
            f"raw time logs: {log_dir}",
        ],
    }

    # (d) merge.real.SRR3265401.k31 — count EACH mate separately (same
    # settings) -> R1.rkdb/R2.rkdb (SETUP, stats recorded), then the
    # time-wrapped CLI merge. This is where the Phase 3 deferred ~2x
    # largest-input materialization becomes visible at REAL scale (D-07):
    # merge.rs:165 reference_db + :177/:242 validation loops + :396
    # --check-compatibility Vec materialize whole inputs BEFORE the bounded
    # core at :455 (merge_databases_to_path).
    mates, mate_stats = [], []
    for tag, fq in (("R1", r1), ("R2", r2)):
        db = real_dir / f"{tag}.rkdb"
        subprocess.run(
            [str(measure.RELEASE_BIN), "count",
             "--k", str(K), "--canonical",
             "--threads", str(threads),
             "--size", str(REAL_HASH_SIZE),
             "--format", "binary",
             "--input", str(fq),
             "--output", str(db)],
            cwd=str(REPO_ROOT), check=True, stdout=subprocess.DEVNULL)
        mates.append(db)
        mate_stats.append(_stats_json(db))
    m1, m2 = mates
    # Per-mate observations conserved: R1 + R2 totals == combined total
    # (computed, not hardcoded). Distinct is a UNION (overlap expected), so
    # only the merged distinct is asserted against the combined count.
    if mate_stats[0]["total_kmers"] + mate_stats[1]["total_kmers"] != s["total_kmers"]:
        print("REAL CONSERVATION FAIL: per-mate totals do not sum to the "
              "combined count total", file=sys.stderr)
        sys.exit(1)
    merged_path = real_dir / "merged.rkdb"
    merge_name = "merge.real.SRR3265401.k31"
    argv = [
        str(measure.RELEASE_BIN), "merge",
        "-i", str(m1), str(m2),
        "-o", str(merged_path),
        "--num-threads", str(threads),
    ]
    mlog_dir = real_dir / "logs" / merge_name
    mstats = measure.run_repeated(argv, repeats, [m1, m2], mlog_dir)
    ms = _stats_json(merged_path)
    checks = [
        ("merged total_kmers", ms["total_kmers"], REAL_TOTAL_KMERS),
        ("merged unique_kmers", ms["unique_kmers"], REAL_UNIQUE_KMERS),
        ("merged total_kmers == combined count",
         ms["total_kmers"], s["total_kmers"]),
        ("merged unique_kmers == combined count",
         ms["unique_kmers"], s["unique_kmers"]),
        ("merged max_count == combined count",
         ms["max_count"], s["max_count"]),
    ]
    for label, got, want in checks:
        if got != want:
            print(f"REAL CONSERVATION FAIL: {label}={got} (expected {want})",
                  file=sys.stderr)
            sys.exit(1)
    if mstats["peak_rss_kb"]["median"] <= 0:
        print("REAL MERGE VALIDATION FAIL: peak_rss_kb median <= 0 "
              "(end-to-end merge peak not captured)", file=sys.stderr)
        sys.exit(1)

    # (e) REAL-SCALE end-to-end merge peak observation (D-07): observed
    # peak vs the LARGEST input .rkdb file size — an OBSERVATION, not a
    # hard ~2x gate (allocator-dependent). On tiny synthetic fixtures
    # (04-02) the effect was small; here it is measured at real scale.
    largest_name, largest_bytes = max(
        ((m1.name, m1.stat().st_size), (m2.name, m2.stat().st_size)),
        key=lambda t: t[1])
    merge_peak_kb = mstats["peak_rss_kb"]["median"]
    ratio = (merge_peak_kb * 1024) / largest_bytes
    peak_note = (
        f"REAL-SCALE end-to-end merge peak observation (D-07, Phase 3 "
        f"deferred): merge median peak_rss_kb={merge_peak_kb} KB "
        f"({merge_peak_kb * 1024} B) vs largest input .rkdb "
        f"{largest_name}={largest_bytes} B -> {ratio:.2f}x. OBSERVATION, "
        "not a hard ~2x gate (allocator-dependent). Materialization sites "
        "merge.rs:165/:177/:242/:396 precede the bounded core :455 "
        "(merge_databases_to_path); GNU time %M captures the WHOLE CLI "
        "process, unlike the chunk-bounded library-core VmRSS+poll test"
    )
    merge_workload = {
        "name": merge_name,
        "input": "real-SRR3265401",
        "inputs": [m1.name, m2.name],
        "k": K,
        "canonical": True,
        "sorted": ms.get("sorted", True),
        "repeats": repeats,
        "wall_clock_s": mstats["wall_clock_s"],
        "peak_rss_kb": mstats["peak_rss_kb"],
        "exit_status": mstats["exit_status"],
        "output_validation": {
            "total_kmers": ms["total_kmers"],
            "unique_kmers": ms["unique_kmers"],
            "max_count": ms["max_count"],
            "per_mate": {
                "R1": mate_stats[0],
                "R2": mate_stats[1],
            },
            "largest_input_rkdb": largest_name,
            "largest_input_bytes": largest_bytes,
            "merge_peak_to_largest_input_ratio": round(ratio, 4),
        },
        "notes": [
            peak_note,
            "fixture prep: each mate counted separately (R1.rkdb/R2.rkdb) "
            "at the SAME k/canonical/threads/size as the combined count; "
            "threads matched via --num-threads (merge has no --threads flag)",
            f"conservation VERIFIED: merge(per-mate) == count(both mates): "
            f"total_kmers={ms['total_kmers']}, unique_kmers="
            f"{ms['unique_kmers']}, max_count={ms['max_count']}; per-mate "
            f"totals R1={mate_stats[0]['total_kmers']} + "
            f"R2={mate_stats[1]['total_kmers']} == combined "
            f"{s['total_kmers']} (distinct = union of per-mate sets)",
            "cold-cache evict of R1.rkdb + R2.rkdb (posix_fadvise DONTNEED, "
            "no root) before each repeat; one CLI process at a time",
            f"raw time logs: {mlog_dir}",
        ],
    }

    # (f) Real-data report: report-real.json + report-real.md — SEPARATE
    # from the synthetic CI report/baseline (report.json / committed
    # baseline are NOT touched). Stable core report.build_report /
    # render_markdown reused read-only; the extra integrity/conservation
    # sections are appended here in the evolving module.
    rep = report.build_report(
        [count_workload, merge_workload], threads=threads, git_sha=sha,
        rustc_version=measure.rustc_version(), host=measure.host_specs(),
        build_profile=measure.BUILD_PROFILE)
    rep["input_scope"] = REAL_INPUT_SCOPE
    rep["integrity_gate"] = gate_info
    rep["conservation"] = {
        "expected_total_kmers": REAL_TOTAL_KMERS,
        "expected_unique_kmers": REAL_UNIQUE_KMERS,
        "count_total_kmers": s["total_kmers"],
        "count_unique_kmers": s["unique_kmers"],
        "merged_total_kmers": ms["total_kmers"],
        "merged_unique_kmers": ms["unique_kmers"],
        "validated": True,
    }
    json_path = out_dir / "report-real.json"
    md_path = out_dir / "report-real.md"
    json_path.write_text(json.dumps(rep, indent=2) + "\n")
    md = report.render_markdown(rep)
    md += (
        "\n## Input scope (D-09 caveat)\n\n"
        f"- {REAL_INPUT_SCOPE}\n"
        "- Real-data count + merge wall-clock + peak RSS validate the "
        "harness/methodology (BENCH-01/03); the BENCH-02 CRR1936095 "
        "milestone SC stays deferred (D-01, plan 04-04).\n"
        "\n## Integrity gate (D-09 / T-04-05, REPORT mirror)\n\n"
        "| File | Bytes (actual/expected) | MD5 expected | MD5 actual | Verified |\n"
        "|---|---|---|---|---|\n"
    )
    for rec in gate_info["files"]:
        md += (f"| {rec['name']} | {rec['bytes']}/{rec['bytes_expected']} "
               f"| `{rec['md5_expected']}` | `{rec['md5_actual']}` "
               f"| {rec['verified']} |\n")
    md += (
        f"\n- Rejected bad fragments (never selected): "
        f"{len(gate_info['rejected_fragments'])} "
        f"({', '.join(gate_info['rejected_fragments']) or 'none present'})\n"
        "\n## Conservation validation (exact, k=31 canonical)\n\n"
        f"- count.real: total_kmers={s['total_kmers']} == "
        f"{REAL_TOTAL_KMERS} (valid windows); unique_kmers="
        f"{s['unique_kmers']} == {REAL_UNIQUE_KMERS} (distinct) — PASS\n"
        f"- merge.real: total_kmers={ms['total_kmers']} == "
        f"{REAL_TOTAL_KMERS}; unique_kmers={ms['unique_kmers']} == "
        f"{REAL_UNIQUE_KMERS}; == combined-count stats (computed) — PASS\n"
        f"- per-mate totals: R1={mate_stats[0]['total_kmers']} + "
        f"R2={mate_stats[1]['total_kmers']} == {s['total_kmers']} — PASS\n"
        f"\n{peak_note}\n"
    )
    md_path.write_text(md)

    # (g) Summary.
    wall, rss = stats["wall_clock_s"], stats["peak_rss_kb"]
    mwall, mrss = mstats["wall_clock_s"], mstats["peak_rss_kb"]
    print("REAL BENCH OK (SRR3265401 yeast — methodology-validation, "
          "NOT the BENCH-02 CRR1936095 milestone)")
    print(f"  {count_name}: wall median={wall['median']}s "
          f"(min={wall['min']}s max={wall['max']}s, n={repeats}), "
          f"peak RSS median={rss['median']}KB (max={rss['max']}KB), "
          f"exit={stats['exit_status']}, "
          f"total_kmers={s['total_kmers']}, unique_kmers={s['unique_kmers']}")
    print(f"  {merge_name}: wall median={mwall['median']}s "
          f"(min={mwall['min']}s max={mwall['max']}s, n={repeats}), "
          f"peak RSS median={mrss['median']}KB (max={mrss['max']}KB), "
          f"exit={mstats['exit_status']}, "
          f"total_kmers={ms['total_kmers']}, unique_kmers={ms['unique_kmers']}")
    print(f"  real-scale merge peak vs largest input .rkdb "
          f"({largest_name}, {largest_bytes} B): {ratio:.2f}x "
          "(observation, not a hard gate)")
    print(f"  reports: {json_path} + {md_path}")
    return 0


def run_synthetic(repeats, threads, out_dir):
    out_dir = Path(out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)

    # (a) ALWAYS rebuild the release binary before measuring (pitfall 7).
    print("building release binary (cargo build --release)...", flush=True)
    subprocess.run(["cargo", "build", "--release"], cwd=str(REPO_ROOT),
                   check=True)
    sha = measure.git_sha()

    # (b) Deterministic fixtures (regenerated each run: cheap, byte-stable).
    r1, r2 = gen_synthetic.generate(out_dir / "fixtures", reads=READS,
                                    read_len=READ_LEN, seed=SEED, k=K)

    # (c) Count workload under GNU time, sequential repeats, cold cache.
    db_path = out_dir / "syn.rkdb"
    workload_name = "count.synthetic.k31.canonical"
    argv = [
        str(measure.RELEASE_BIN), "count",
        "-k", str(K), "-C",
        "--threads", str(threads),
        "--size", str(HASH_SIZE),
        "--format", "binary",
        "-i", str(r1), str(r2),
        "-o", str(db_path),
    ]
    log_dir = out_dir / "logs" / workload_name
    stats = measure.run_repeated(argv, repeats, [r1, r2], log_dir)

    # (d) Validate output: EXACT conservation counts, never non-emptiness.
    s = _stats_json(db_path)
    expected_total = READS * (READ_LEN - K + 1) * 2
    expected_unique = READS * (READ_LEN - K + 1)
    if s["total_kmers"] != expected_total or s["unique_kmers"] != expected_unique:
        print(f"VALIDATION FAIL: total_kmers={s['total_kmers']} "
              f"(expected {expected_total}), unique_kmers={s['unique_kmers']} "
              f"(expected {expected_unique})", file=sys.stderr)
        sys.exit(1)

    workload = {
        "name": workload_name,
        "input": "synthetic",
        "k": K,
        "canonical": True,
        "sorted": True,
        "repeats": repeats,
        "wall_clock_s": stats["wall_clock_s"],
        "peak_rss_kb": stats["peak_rss_kb"],
        "exit_status": stats["exit_status"],
        "output_validation": {
            "total_kmers": s["total_kmers"],
            "unique_kmers": s["unique_kmers"],
        },
        "notes": [
            f"fixture: {READS} paired reads x {READ_LEN} bp, seed {SEED}, "
            "gzip mtime=0 (byte-deterministic); R2 = revcomp(R1)",
            "every canonical k-mer observed exactly twice (count-2 spectrum)",
            "cold-cache evict (posix_fadvise DONTNEED, no root) before each "
            "repeat; one CLI process at a time",
            "peak RSS from GNU time %M (kernel ru_maxrss), end-to-end incl. "
            "in-process gzip decompression",
            f"raw time logs: {log_dir}",
        ],
    }

    # (e) Merge workload (04-02): per-mate .rkdb -> time-wrapped CLI merge;
    # conservation validated against the combined count stats `s` above.
    merge_workload = run_merge_workload(r1, r2, s, repeats, threads, out_dir)

    # (f) Reports (JSON for the CI gate, Markdown for humans).
    rep = report.build_report(
        [workload, merge_workload], threads=threads, git_sha=sha,
        rustc_version=measure.rustc_version(), host=measure.host_specs(),
        build_profile=measure.BUILD_PROFILE)
    json_path, md_path = report.write_reports(rep, out_dir)

    # (g) Summary.
    wall = stats["wall_clock_s"]
    rss = stats["peak_rss_kb"]
    mwall = merge_workload["wall_clock_s"]
    mrss = merge_workload["peak_rss_kb"]
    mval = merge_workload["output_validation"]
    print("SYNTHETIC BENCH OK")
    print(f"  {workload_name}: wall median={wall['median']}s "
          f"(min={wall['min']}s max={wall['max']}s, n={repeats}), "
          f"peak RSS median={rss['median']}KB (max={rss['max']}KB), "
          f"exit={stats['exit_status']}, "
          f"total_kmers={s['total_kmers']}, unique_kmers={s['unique_kmers']}")
    print(f"  merge.synthetic.k31: wall median={mwall['median']}s "
          f"(min={mwall['min']}s max={mwall['max']}s, n={repeats}), "
          f"peak RSS median={mrss['median']}KB (max={mrss['max']}KB), "
          f"exit={merge_workload['exit_status']}, "
          f"total_kmers={mval['total_kmers']}, "
          f"unique_kmers={mval['unique_kmers']}, max_count={mval['max_count']}")
    print(f"  end-to-end CLI merge peak vs count peak: "
          f"{mrss['median']}KB vs {rss['median']}KB "
          "(merge materializes inputs pre-core: merge.rs:165/:177/:242/:396 "
          "vs bounded core :455)")
    print(f"  reports: {json_path} + {md_path}")
    return 0


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--synthetic", action="store_true",
                    help="run the deterministic synthetic count + merge "
                         "workloads (the CI gate; never depends on real data)")
    ap.add_argument("--real", action="store_true",
                    help="run the real SRR3265401 yeast count + merge "
                         "workloads (D-09; MD5/size integrity gate + exact "
                         "conservation; absent data degrades to synthetic "
                         "with a NOTICE)")
    ap.add_argument("--data-root", default=str(REAL_DATA_ROOT_DEFAULT),
                    help="real-data input root (default "
                         "data/SRR3265401/input); override to a nonexistent "
                         "root to exercise the absent-data degradation path")
    ap.add_argument("--repeats", type=int, default=None,
                    help="timed repeats per workload (default 5 synthetic; "
                         "1 for real — full yeast count is expensive)")
    ap.add_argument("--threads", type=int, default=8,
                    help="CLI thread count (default 8 local — the REPORT "
                         "real-data setting; CI uses 2)")
    ap.add_argument("--out-dir", default=str(DEFAULT_OUT_DIR),
                    help="report/output directory (default target/benchmarks)")
    args = ap.parse_args()

    if sum([args.synthetic, args.real]) != 1:
        ap.error("choose exactly one workload mode: --synthetic or --real")
    repeats = args.repeats if args.repeats is not None else (
        5 if args.synthetic else 1)
    if repeats < 1:
        ap.error("--repeats must be >= 1")
    if args.threads < 1:
        ap.error("--threads must be >= 1")
    if args.real:
        try:
            rc = run_real(repeats, args.threads, args.out_dir, args.data_root)
        except IntegrityError as exc:
            # Corrupt/incomplete data is a HARD error, never a degradation.
            print(str(exc), file=sys.stderr)
            sys.exit(2)
        sys.exit(rc)
    sys.exit(run_synthetic(repeats, args.threads, args.out_dir))


if __name__ == "__main__":
    main()
