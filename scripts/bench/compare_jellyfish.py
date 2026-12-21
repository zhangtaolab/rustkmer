#!/usr/bin/env python3
"""BENCH-02 fair rustkmer <-> Jellyfish2 comparison (plan 04-04, D-01/D-05).

Availability-detecting harness implementing scripts/bench/PROTOCOL.md:

* ``shutil.which('jellyfish')`` + dataset presence detection. If Jellyfish2
  OR the dataset is absent -> ``NOTICE: ...`` to stderr naming what is
  missing, a comparison report with ``verdict_status="deferred"``, exit 0
  (skip-with-notice, BENCH-04/D-05; RESEARCH Pattern 5). NEVER fabricates a
  verdict (T-04-10). On the Phase-4 host jellyfish is ABSENT (verified), so
  every mode skips-with-notice here.
* ``--dry-run`` prints the EXACT matched protocol command lines for both
  tools (k=31, -C canonical, 8 threads, sized hashes, generators
  construction, GNU time wrap, cold-cache steps) WITHOUT executing anything
  — testable on a host without Jellyfish2.
* ``--yeast`` exercises the methodology on the two CLEAN SRR3265401 files
  (D-09): yeast is ~12 Mb, NOT human-scale, so its runs are labeled
  ``methodology_validation`` and NEVER satisfy the BENCH-02 milestone SC.
* ``--dataset <paths>`` targets CRR1936095 (GSA-human controlled access,
  on the user's Mac per D-06/PROJECT.md:58 — NOT present on this host;
  never downloaded here).
* Present-path (executes ONLY where tool+data exist): matched protocol
  settings, jellyfish -s sized via ``jellyfish mem`` (no disk-spill
  unfairness), decompression counted for BOTH tools, N cold-cache repeats
  (median) via the STABLE 04-01 measurement core, stats validation with the
  terminology mapping (total_kmers==Total, unique_kmers==Distinct — NOT
  Jellyfish Unique, which means count==1), and full decoded (k-mer,count)
  SET equality (never file bytes: Jellyfish hash-ordered vs rustkmer
  sorted).

verdict_status STRUCTURAL GUARD (D-09 / pitfall 8 / T-04-10): a milestone
verdict (match/beat/slower) is reachable ONLY when input_scope ==
"CRR1936095" AND that dataset was actually measured (both tools ran, exit
0, validation passed). Yeast -> methodology_validation; absent -> deferred.
``--guard-self-test`` proves the guard's truth table.

Imports the STABLE core (measure/cold_cache/report) WITHOUT editing them;
04-02 owns run_bench.py this wave. Stdlib only. rustkmer always gets REAL
.gz paths — it detects format by file extension, so piping FASTQ into it
via a stdin pseudo-path FAILS (RESEARCH pitfall 9); pipes (/dev/fd/0) are
reserved for Jellyfish.
"""

import argparse
import hashlib
import json
import re
import shutil
import statistics
import subprocess
import sys
from pathlib import Path

# Make the stable-core imports work regardless of the caller's cwd.
sys.path.insert(0, str(Path(__file__).resolve().parent))

from measure import (REPO_ROOT, RELEASE_BIN, TIME_FORMAT, BUILD_PROFILE,
                     run_timed, run_repeated, git_sha, rustc_version,
                     host_specs)
from cold_cache import evict
from report import build_report, render_markdown, write_reports

# --------------------------------------------------------------------------
# Protocol constants (PROTOCOL.md §1-§3; D-03 matched settings)
# --------------------------------------------------------------------------
K = 31
DEFAULT_THREADS = 8
DEFAULT_REPEATS = 5
DEFAULT_MEM_BUDGET = "8G"          # jellyfish mem budget -> -s size (2.3.1 --mem wants UPPERCASE suffix or bytes; lowercase '8g' is rejected)
JF_PROTOCOL_DEFAULT_SIZE = "1G"    # PROTOCOL §2b default (8g budget example)
YEAST_RK_SIZE = 100_000_000        # REPORT.zh-CN.md:63-67 (36.8M distinct)
CRR_RK_SIZE = 3_000_000_000        # human-scale starting point (~2.5-3B)

MILESTONE_SCOPE = "CRR1936095"
YEAST_SCOPE = "SRR3265401"
MILESTONE_VERDICTS = ("match", "beat", "slower")

YEAST_INPUT_DIR = REPO_ROOT / "data" / "SRR3265401" / "input"
# T-04-05 clean-file allowlist: ONLY these two verified published files.
YEAST_CLEAN_FILES = [
    YEAST_INPUT_DIR / "SRR3265401_1.fastq.gz",
    YEAST_INPUT_DIR / "SRR3265401_2.fastq.gz",
]
YEAST_EXPECTED_MD5 = {
    "SRR3265401_1.fastq.gz": "184b0c1a30be5270561a1e35ddb3088b",
    "SRR3265401_2.fastq.gz": "1b505170772b66c6bca6b774734ca069",
}
# Conservation figures, REPORT.zh-CN.md:108-112 (k=31 canonical).
YEAST_EXPECTED_COUNTS = {"total_kmers": 885_923_194,
                         "unique_kmers": 36_843_075}

# Local search location for the milestone dataset. The verified clean copy
# is on THIS host (read-1 split into 6 parts); the former Mac path
# (MAC_CRR_PATH) is stale/absent. PROTOCOL §6b.
CRR_LOCAL_DIR = Path("/home/forrest/Data/tmp/CRR1936095_r1.fq.gz.split")
MAC_CRR_PATH = "/Users/forrest/Data/data/illumina/CRR1936095_r1.fq.gz.split/"  # stale (absent)

# WR-02: CRR1936095 clean split-part allowlist. These are the verified clean
# GSA read-1 split parts, NOT download fragments. Their '.part' substring
# would otherwise trip FRAGMENT_MARKERS; pin name+size+MD5 so ONLY these exact
# verified files are exempt (fragment markers stay strict for everything else).
CRR_CLEAN_PARTS = {
    "CRR1936095_r1.part_001.fq.gz": (2785381389, "7cd064adc9961298082e522ee3ffde95"),
    "CRR1936095_r1.part_002.fq.gz": (2785358849, "a45641ca6fda73c55a1714becc56c287"),
    "CRR1936095_r1.part_003.fq.gz": (2785356466, "d08afe64ad6f989b93f7b2e8f1eeea58"),
    "CRR1936095_r1.part_004.fq.gz": (2785358919, "3c986e569072aa2145312415a5bbc779"),
    "CRR1936095_r1.part_005.fq.gz": (2785372042, "63a29a618450005750ca8e4a0b2dbbe0"),
    "CRR1936095_r1.part_006.fq.gz": (2785388289, "3ce3d45eee1e0b1a34d03bad2a27c8c2"),
}

# Download-fragment markers that must NEVER be benchmarked (T-04-05,
# mirrors REPORT.zh-CN.md:36-41 integrity gate).
FRAGMENT_MARKERS = (".part", ".tail", ".assembling", ".attempt", ".prefix")
SEQ_SUFFIXES = (".gz", ".fastq", ".fq", ".fasta", ".fa")

DEFAULT_OUT_DIR = REPO_ROOT / "target" / "benchmarks" / "jellyfish-compare"


# --------------------------------------------------------------------------
# verdict_status structural guard (T-04-10) — the ONLY verdict producer
# --------------------------------------------------------------------------
def verdict_status(input_scope, actually_measured,
                   rk_wall_median=None, jf_wall_median=None):
    """Return the verdict label; milestone verdicts are structurally gated.

    * not actually measured            -> "deferred"
    * measured, scope != CRR1936095    -> "methodology_validation"
      (yeast SRR3265401 is ~12 Mb, NOT the human-scale milestone — D-09)
    * measured CRR1936095, both medians present -> match/beat/slower.

    A CRR1936095 match/beat can therefore ONLY be emitted when that dataset
    was actually measured; no code path labels yeast or skipped runs as the
    BENCH-02 milestone SC.
    """
    if not actually_measured:
        return "deferred"
    if input_scope != MILESTONE_SCOPE:
        return "methodology_validation"
    if rk_wall_median is None or jf_wall_median is None:
        return "deferred"
    if rk_wall_median < jf_wall_median:
        return "beat"
    if rk_wall_median == jf_wall_median:
        return "match"
    return "slower"


def _assert_verdict_guard(status, input_scope, actually_measured):
    """Belt-and-braces invariant check at report-emit time."""
    if status in MILESTONE_VERDICTS and not (
            input_scope == MILESTONE_SCOPE and actually_measured):
        raise AssertionError(
            f"verdict guard violated: {status!r} emitted for "
            f"input_scope={input_scope!r}, measured={actually_measured}")


def guard_self_test():
    """Exhaustive truth-table proof that milestone verdicts are unreachable
    without a measured CRR1936095 input (T-04-10 mitigation evidence)."""
    cases = 0
    for scope in (MILESTONE_SCOPE, YEAST_SCOPE, "other"):
        for measured in (False, True):
            for rk, jf in ((None, None), (10.0, 20.0),
                           (20.0, 10.0), (10.0, 10.0)):
                s = verdict_status(scope, measured, rk, jf)
                cases += 1
                if not measured:
                    assert s == "deferred", (scope, measured, rk, jf, s)
                elif scope != MILESTONE_SCOPE:
                    assert s == "methodology_validation", (scope, s)
                if s in MILESTONE_VERDICTS:
                    assert scope == MILESTONE_SCOPE and measured
                    assert rk is not None and jf is not None
                _assert_verdict_guard(s, scope, measured)
    print(f"GUARD SELF-TEST OK ({cases} cases: milestone verdicts only "
          "for measured CRR1936095; yeast -> methodology_validation; "
          "absent/unmeasured -> deferred)")
    return 0


# --------------------------------------------------------------------------
# Input resolution + integrity gate (T-04-05)
# --------------------------------------------------------------------------
def _is_fragment(name):
    return any(marker in name for marker in FRAGMENT_MARKERS)


def _reject_fragments(paths):
    # WR-02: verified CRR clean split-parts are exempt (integrity-gated below);
    # every other '.part'/'.tail'/... file is still refused.
    bad = [str(p) for p in paths
           if _is_fragment(Path(p).name)
           and Path(p).name not in CRR_CLEAN_PARTS]
    if bad:
        raise ValueError(
            "refusing download-fragment inputs (T-04-05 integrity gate; "
            f"clean files only): {bad}")


def resolve_inputs(args):
    """Return (input_scope, [Path], missing_notes).

    --yeast: the two CLEAN SRR3265401 files (allowlist, never fragments).
    --dataset: explicit files/dirs; scope is CRR1936095 ONLY if every input
    file name actually contains CRR1936095 (prevents relabeling arbitrary
    data as the milestone dataset).
    default: milestone mode searching CRR_LOCAL_DIR (absent on this host).
    """
    if args.yeast:
        files = list(YEAST_CLEAN_FILES)
        _reject_fragments(files)
        missing = [f"dataset file absent: {p}" for p in files
                   if not p.is_file()]
        return YEAST_SCOPE, files, missing
    if args.dataset:
        files = []
        for raw in args.dataset:
            p = Path(raw).expanduser()
            if p.is_dir():
                files.extend(sorted(
                    q for q in p.rglob("*")
                    if q.is_file() and q.suffix in SEQ_SUFFIXES))
            else:
                files.append(p)
        _reject_fragments(files)
        if not files:
            return "other", [], ["dataset: no sequence files found at "
                                 + ", ".join(args.dataset)]
        missing = [f"dataset file absent: {p}" for p in files
                   if not p.is_file()]
        scope = (MILESTONE_SCOPE
                 if all(MILESTONE_SCOPE in Path(p).name for p in files)
                 else "other")
        return scope, files, missing
    # Default: milestone mode, local search (the Mac copy is authoritative).
    files = []
    if CRR_LOCAL_DIR.is_dir():
        files = sorted(q for q in CRR_LOCAL_DIR.rglob("*")
                       if q.is_file() and q.suffix in SEQ_SUFFIXES)
        _reject_fragments(files)
    if files:
        return MILESTONE_SCOPE, files, []
    return MILESTONE_SCOPE, [], [
        f"dataset CRR1936095 not present locally ({CRR_LOCAL_DIR}); it is "
        "GSA-human controlled access, on the user's Mac at "
        f"{MAC_CRR_PATH} (D-06/PROJECT.md:58) — pass --dataset <paths> on "
        "the data-equipped machine; never downloaded on this host (D-01)"]


def file_record(path):
    """Presence + size + MD5/SHA-256 (T-04-04/T-04-05 evidence)."""
    p = Path(path)
    rec = {"path": str(p), "present": p.is_file()}
    if not rec["present"]:
        return rec
    rec["size_bytes"] = p.stat().st_size
    md5, sha256 = hashlib.md5(), hashlib.sha256()
    with open(p, "rb") as fh:
        while True:
            chunk = fh.read(1 << 20)
            if not chunk:
                break
            md5.update(chunk)
            sha256.update(chunk)
    rec["md5"] = md5.hexdigest()
    rec["sha256"] = sha256.hexdigest()
    return rec


def integrity_gate(scope, records):
    """Yeast: MD5 must match the published values (REPORT:36-41 model).
    Returns list of failure strings (empty = pass)."""
    failures = []
    if scope == YEAST_SCOPE:
        for rec in records:
            name = Path(rec["path"]).name
            want = YEAST_EXPECTED_MD5.get(name)
            if want and rec.get("md5") != want:
                failures.append(
                    f"MD5 mismatch for {name}: got {rec.get('md5')}, "
                    f"expected {want}")
    if scope == MILESTONE_SCOPE:
        # WR-02: every CRR input must be a pinned clean split-part with the
        # exact verified size + MD5 (no relabeling, no fragments).
        for rec in records:
            name = Path(rec["path"]).name
            want = CRR_CLEAN_PARTS.get(name)
            if want is None:
                failures.append(f"CRR file not in clean-part allowlist: {name}")
                continue
            size, md5 = want
            if rec.get("size_bytes") != size:
                failures.append(f"CRR {name} size mismatch: got "
                                f"{rec.get('size_bytes')}, expected {size}")
            if rec.get("md5") != md5:
                failures.append(f"CRR {name} MD5 mismatch: got "
                                f"{rec.get('md5')}, expected {md5}")
    return failures


def decompressed_size(path):
    """Setup-only measurement (NOT part of the timed workload)."""
    proc = subprocess.run(f"gzip -dc {shlex_quote(str(path))} | wc -c",
                          shell=True, capture_output=True, text=True,
                          check=True)
    return int(proc.stdout.strip())


def shlex_quote(s):
    import shlex
    return shlex.quote(s)


# --------------------------------------------------------------------------
# Matched command construction — single source of truth for dry-run AND run
# (PROTOCOL.md §2; key_link: dry-run prints the protocol's lines verbatim)
# --------------------------------------------------------------------------
def rustkmer_argv(inputs, out_db, rk_size, threads):
    """REAL .gz paths only — never a stdin pseudo-path (pitfall 9)."""
    return [str(RELEASE_BIN), "count",
            "-k", str(K), "-C",
            "--threads", str(threads),
            "--size", str(rk_size),
            "--format", "binary",
            "-i", *[str(p) for p in inputs],
            "-o", str(out_db)]


def jellyfish_argv(jf_size, generators_path, out_jf, threads, n_gen=2):
    return ["jellyfish", "count",
            "-m", str(K), "-s", str(jf_size),
            "-t", str(threads), "-C",
            "-g", str(generators_path), "-G", str(n_gen),
            "-o", str(out_jf)]


def generators_lines(inputs):
    # WR-03: jellyfish executes generator lines via the shell — quote paths
    # (spaces/metacharacters), same as decompressed_size above.
    return [f"gunzip -c {shlex_quote(str(p))}" for p in inputs]


def _display_rustkmer_cmd(inputs, out_db, rk_size, threads):
    argv = rustkmer_argv(inputs, out_db, rk_size, threads)
    argv[0] = "target/release/rustkmer"  # protocol display form
    return " ".join(argv)


def dry_run(scope, inputs, args):
    """Print the exact matched protocol command lines WITHOUT executing."""
    present = [p for p in inputs if Path(p).is_file()]
    shown = present if present else [
        Path(f"<input_{i + 1}.fastq.gz>") for i in range(max(2, len(inputs)))]
    rk_size = args.rk_size or (YEAST_RK_SIZE if scope == YEAST_SCOPE
                               else CRR_RK_SIZE)
    jf_size = args.jf_size or JF_PROTOCOL_DEFAULT_SIZE
    out_db, out_jf = "out.rkdb", "out.jf"
    tf = f"/usr/bin/time -f '{TIME_FORMAT}'"
    print(f"# DRY-RUN — BENCH-02 matched protocol (PROTOCOL.md), "
          f"input_scope={scope}; NOTHING executed")
    print(f"# settings: k={K}, canonical -C both, threads={args.threads}, "
          f"repeats={args.repeats} (median), cold cache per repeat, "
          "decompression counted for both tools, u32 counters, same input")
    print()
    print("# 0) rebuild release binary first (RESEARCH pitfall 7)")
    print("cargo build --release")
    print()
    print("# 1) size Jellyfish -s to avoid disk-spill unfairness "
          "(PROTOCOL §3; run on the data-equipped machine):")
    print(f"jellyfish mem -m {K} --mem {args.mem_budget}"
          f"   # -> use as -s (protocol default {jf_size})")
    print()
    print("# 2) build the generators list from the CLEAN input files "
          "(PROTOCOL §2b):")
    print("ls " + " ".join(str(p) for p in shown)
          + " | xargs -n 1 echo gunzip -c > generators")
    print()
    print("# 3) rustkmer — REAL .gz paths (pitfall 9: extension-based "
          "format detection; a stdin pseudo-path FAILS for FASTQ):")
    print(tf + " " + _display_rustkmer_cmd(shown, out_db, rk_size,
                                           args.threads)
          + " 2> time_rustkmer.log")
    print()
    print("# 4) Jellyfish2 — generators (decompression subprocesses "
          "spawned by jellyfish, inside the time wrap):")
    print(tf + " " + " ".join(jellyfish_argv(jf_size, "generators", out_jf,
                                             args.threads))
          + " 2> time_jellyfish.log")
    print()
    print("# 4-alt) Jellyfish2 — whole-pipeline pipe (pipes reserved for "
          "Jellyfish; /dev/fd/0):")
    print(tf + " bash -c 'zcat " + " ".join(str(p) for p in shown)
          + f" | jellyfish count -m {K} -s {jf_size} -t {args.threads} "
          + f"-C /dev/fd/0 -o {out_jf}' 2> time_jellyfish.log")
    print()
    print("# 5) cold-cache evict inputs+outputs before EACH repeat "
          "(posix_fadvise DONTNEED, no root — stable core):")
    print("python3 scripts/bench/cold_cache.py "
          + " ".join(str(p) for p in shown))
    print(f"# repeat steps 3-4 N={args.repeats} times sequentially "
          "(fresh process per run); take the MEDIAN wall-clock + peak RSS")
    print()
    print("# 6) validation (PROTOCOL §4): rustkmer stats -f json vs "
          "jellyfish stats — total_kmers==Total, unique_kmers==Distinct "
          "(NOT Unique, which means count==1); decoded (k-mer,count) SET "
          "equality via jellyfish dump -c vs rustkmer dump (sorted pairs, "
          "never file bytes)")
    return 0


# --------------------------------------------------------------------------
# Present-path execution (ONLY where jellyfish + data exist)
# --------------------------------------------------------------------------
def _parse_time_fields(log_path):
    """Same labeled-field parse as measure.run_timed (TIME_FORMAT)."""
    fields = {}
    for line in reversed(Path(log_path).read_text(
            errors="replace").splitlines()):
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
    return {"elapsed_s": float(fields["elapsed_s"]),
            "maxrss_kb": int(fields["maxrss_kb"]),
            "exit": int(fields["exit"]), "log": str(log_path)}


def run_jellyfish_repeated(argv, repeats, cold_paths, log_dir):
    """Jellyfish-side twin of measure.run_repeated.

    measure.run_timed refuses any argv[0] that is not the release rustkmer
    binary (its pitfall-7 guard is rustkmer-specific), so the Jellyfish
    workload gets its own GNU-time wrap with the SAME TIME_FORMAT and the
    SAME cold-cache/median semantics. GNU time %M aggregates waited
    descendants, so the gunzip generator subprocesses are included.
    """
    log_dir = Path(log_dir)
    log_dir.mkdir(parents=True, exist_ok=True)
    wall, rss, logs = [], [], []
    for i in range(repeats):
        if cold_paths:
            evict(cold_paths)
        log_path = log_dir / f"repeat_{i + 1}.log"
        cmd = ["/usr/bin/time", "-f", TIME_FORMAT] + [str(a) for a in argv]
        with open(log_path, "wb") as log:
            subprocess.run(cmd, stdout=subprocess.DEVNULL, stderr=log,
                           cwd=str(REPO_ROOT), check=False)
        res = _parse_time_fields(log_path)
        if res["exit"] != 0:
            raise RuntimeError(
                f"jellyfish workload failed (exit {res['exit']}) on repeat "
                f"{i + 1}; see {res['log']}")
        wall.append(res["elapsed_s"])
        rss.append(res["maxrss_kb"])
        logs.append(res["log"])
    return {"wall_clock_s": {"median": statistics.median(wall),
                             "min": min(wall), "max": max(wall),
                             "samples": wall},
            "peak_rss_kb": {"median": statistics.median(rss),
                            "max": max(rss), "samples": rss},
            "exit_status": 0, "logs": logs}


def jellyfish_mem_size(mem_budget):
    """Size -s via the official estimator (never guess; PROTOCOL §3)."""
    # jellyfish 2.3.1's --mem parser accepts plain bytes or an UPPERCASE
    # binary suffix (K/M/G/T); a lowercase '8g' is rejected as "Invalid
    # uint64_t". Normalize a trailing lowercase suffix so '8g' also works.
    budget = re.sub(r"([kmgtp])$", lambda m: m.group(1).upper(),
                    str(mem_budget).strip())
    proc = subprocess.run(["jellyfish", "mem", "-m", str(K),
                           "--mem", budget],
                          capture_output=True, text=True, check=True)
    m = re.search(r"\d+", proc.stdout)
    if not m:
        raise RuntimeError(
            f"cannot parse jellyfish mem output: {proc.stdout!r}")
    return m.group(0)


def jellyfish_stats(out_jf):
    proc = subprocess.run(["jellyfish", "stats", str(out_jf)],
                          capture_output=True, text=True, check=True)
    stats = {}
    for line in proc.stdout.splitlines():
        m = re.match(r"^(Unique|Distinct|Total|Max_count):\s*(\d+)",
                     line.strip())
        if m:
            stats[m.group(1)] = int(m.group(2))
    if not {"Unique", "Distinct", "Total", "Max_count"} <= stats.keys():
        raise RuntimeError(f"cannot parse jellyfish stats: {proc.stdout!r}")
    return stats


def rustkmer_stats_json(db_path):
    proc = subprocess.run([str(RELEASE_BIN), "stats", "-f", "json",
                           str(db_path)],
                          cwd=str(REPO_ROOT), capture_output=True,
                          text=True, check=True)
    return json.loads(proc.stdout)


def _parse_pairs(path):
    """Decoded (k-mer,count) pairs; skip '#' headers; whitespace-split
    (jellyfish dump -c uses spaces, rustkmer dump uses tabs)."""
    pairs = []
    for line in Path(path).read_text().splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        parts = line.split()
        if len(parts) != 2:
            raise RuntimeError(f"unexpected dump line in {path}: {line!r}")
        pairs.append((parts[0], int(parts[1])))
    return sorted(pairs)


def decoded_set_equality(out_jf, out_rkdb, work_dir):
    """Full set equality on SORTED (k-mer,count) pairs — never bytes
    (pitfall 4: Jellyfish hash-ordered vs rustkmer sorted)."""
    jf_pairs = work_dir / "jf.pairs"
    rk_pairs = work_dir / "rk.pairs"
    with open(jf_pairs, "w") as fh:
        subprocess.run(["jellyfish", "dump", "-c", str(out_jf)],
                       stdout=fh, check=True)
    subprocess.run([str(RELEASE_BIN), "dump", str(out_rkdb),
                    "-o", str(rk_pairs)],
                   cwd=str(REPO_ROOT), check=True,
                   stdout=subprocess.DEVNULL)
    a, b = _parse_pairs(jf_pairs), _parse_pairs(rk_pairs)
    return a == b, len(a), len(b)


def run_comparison(scope, inputs, args, jf_path):
    """Present-path: matched protocol + validation + guarded verdict."""
    out_dir = Path(args.out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    log_root = out_dir / "logs"

    # (a) provenance (T-04-04) + integrity gate (T-04-05) BEFORE measuring.
    jf_version = subprocess.run([jf_path, "--version"], capture_output=True,
                                text=True, check=True).stdout.strip()
    records = [file_record(p) for p in inputs]
    failures = integrity_gate(scope, records)
    if failures:
        for f in failures:
            print(f"INTEGRITY FAIL: {f}", file=sys.stderr)
        _emit_deferred_report(scope, records, ["integrity_failure"] + failures,
                              out_dir, jf_version=None)
        return 1
    for rec in records:
        rec["decompressed_bytes"] = decompressed_size(rec["path"])

    # (b) ALWAYS rebuild the release binary first (pitfall 7), then a
    # GNU-time preflight through the stable core's run_timed primitive.
    print("building release binary (cargo build --release)...", flush=True)
    subprocess.run(["cargo", "build", "--release"], cwd=str(REPO_ROOT),
                   check=True)
    pre = run_timed([str(RELEASE_BIN), "--help"],
                    log_root / "preflight.log")
    if pre["exit"] != 0:
        raise RuntimeError(f"release binary preflight failed: {pre}")

    # (c) size Jellyfish -s via jellyfish mem (avoid spill unfairness).
    jf_size = args.jf_size or jellyfish_mem_size(args.mem_budget)
    rk_size = args.rk_size or (YEAST_RK_SIZE if scope == YEAST_SCOPE
                               else CRR_RK_SIZE)

    # (d) generators file (clean inputs only) + matched workloads.
    generators = out_dir / "generators"
    generators.write_text("\n".join(generators_lines(inputs)) + "\n")
    out_rkdb = out_dir / "out.rkdb"
    out_jf = out_dir / "out.jf"
    rk_argv = rustkmer_argv(inputs, out_rkdb, rk_size, args.threads)
    jf_argv = jellyfish_argv(jf_size, generators, out_jf, args.threads)

    print(f"rustkmer: {' '.join(rk_argv)}", flush=True)
    # Human-scale cold-cache fix: evict the OUTPUT database too, not just the
    # inputs. A ~45 GiB out.rkdb left resident in page cache + the next repeat's
    # upfront with_capacity(3B) DashMap (~56 GiB) exceeds the 100 GiB scope cap
    # -> OOM at repeat-2 startup. Evicting outputs before each run keeps the
    # cgroup footprint bounded (CRR1936095 read-1, 2.27B distinct).
    rk_cold = list(inputs) + [out_rkdb]
    rk_stats = run_repeated(rk_argv, args.repeats, rk_cold,
                            log_root / "count.rustkmer")
    print(f"jellyfish: {' '.join(jf_argv)}", flush=True)
    jf_cold = list(inputs) + [out_rkdb, out_jf]
    jf_stats = run_jellyfish_repeated(jf_argv, args.repeats, jf_cold,
                                      log_root / "count.jellyfish")

    # (e) validation: terminology mapping + exact counts + set equality.
    rk_s = rustkmer_stats_json(out_rkdb)
    jf_s = jellyfish_stats(out_jf)
    checks = [
        ("total_kmers == Jellyfish Total",
         rk_s["total_kmers"], jf_s["Total"]),
        ("unique_kmers == Jellyfish Distinct (NOT Unique=count==1)",
         rk_s["unique_kmers"], jf_s["Distinct"]),
    ]
    if scope == YEAST_SCOPE:
        checks.append(("yeast total_kmers (REPORT:111-112)",
                       rk_s["total_kmers"],
                       YEAST_EXPECTED_COUNTS["total_kmers"]))
        checks.append(("yeast unique_kmers (REPORT:111-112)",
                       rk_s["unique_kmers"],
                       YEAST_EXPECTED_COUNTS["unique_kmers"]))
    for label, got, want in checks:
        if got != want:
            print(f"VALIDATION FAIL: {label}: got {got}, expected {want}",
                  file=sys.stderr)
            return 1
    if scope == MILESTONE_SCOPE:
        # WR-04: human-scale (~billions of decoded pairs) — the full in-memory
        # set equality would OOM. The total/distinct count validation above is
        # the feasible correctness gate here; full decoded-set equality needs
        # external sort and remains a deferred follow-up. Record honestly.
        set_eq_note = ("deferred (WR-04: human-scale full set equality needs "
                       "external sort; total/distinct count validation pass)")
    else:
        equal, n_jf, n_rk = decoded_set_equality(out_jf, out_rkdb, out_dir)
        if not equal:
            print(f"VALIDATION FAIL: decoded set equality "
                  f"(jellyfish {n_jf} pairs vs rustkmer {n_rk} pairs)",
                  file=sys.stderr)
            return 1
        set_eq_note = f"pass ({n_jf} pairs)"

    # (f) guarded verdict — actually_measured=True ONLY here, after both
    # workloads exited 0 and every validation passed.
    rk_wall = rk_stats["wall_clock_s"]["median"]
    jf_wall = jf_stats["wall_clock_s"]["median"]
    status = verdict_status(scope, True, rk_wall, jf_wall)
    _assert_verdict_guard(status, scope, True)

    common_notes = [
        f"input_scope={scope}; matched settings k={K}, -C canonical both, "
        f"threads={args.threads}, u32 counters, same input bytes",
        "decompression inside the timed region for BOTH tools; cold-cache "
        "posix_fadvise(DONTNEED) evict before each repeat; median of "
        f"{args.repeats}; fresh process per run (PROTOCOL.md §2)",
        f"hash sizes: rustkmer --size {rk_size}; jellyfish -s {jf_size} "
        f"(jellyfish mem -m {K} --mem {args.mem_budget}; no disk spill)",
    ]
    rk_workload = {
        "name": "count.rustkmer.k31.canonical", "input": scope,
        "k": K, "canonical": True, "sorted": True,
        "repeats": args.repeats,
        "wall_clock_s": rk_stats["wall_clock_s"],
        "peak_rss_kb": rk_stats["peak_rss_kb"],
        "exit_status": rk_stats["exit_status"],
        "output_validation": {"total_kmers": rk_s["total_kmers"],
                              "unique_kmers": rk_s["unique_kmers"]},
        "notes": common_notes + [
            "command: " + " ".join(rk_argv),
            "REAL .gz paths (pitfall 9 — extension-based format detection)",
            "sorted by default (sort-order asymmetry disclosed, PROTOCOL §5)",
            f"raw time logs: {log_root / 'count.rustkmer'}",
        ],
    }
    jf_workload = {
        "name": "count.jellyfish.k31.canonical", "input": scope,
        "k": K, "canonical": True, "sorted": False,
        "repeats": args.repeats,
        "wall_clock_s": jf_stats["wall_clock_s"],
        "peak_rss_kb": jf_stats["peak_rss_kb"],
        "exit_status": jf_stats["exit_status"],
        "output_validation": {"total_kmers": jf_s["Total"],
                              "unique_kmers": jf_s["Distinct"],
                              "jellyfish_Unique_count_eq_1": jf_s["Unique"],
                              "max_count": jf_s["Max_count"]},
        "notes": common_notes + [
            "command: " + " ".join(jf_argv),
            "generators spawn gunzip subprocesses inside the GNU time wrap "
            "(%M aggregates waited descendants)",
            "hash-ordered .jf — compare decoded sets, never bytes",
            f"raw time logs: {log_root / 'count.jellyfish'}",
        ],
    }
    rep = build_report([rk_workload, jf_workload], threads=args.threads,
                       git_sha=git_sha(), rustc_version=rustc_version(),
                       host=host_specs(), build_profile=BUILD_PROFILE)
    rep["input_scope"] = scope
    rep["jellyfish_version"] = jf_version
    rep["verdict_status"] = status
    # PROTOCOL §6b: record the ACTUAL input coverage at run time (never a
    # placeholder). CRR1936095 on this host is read-1 split parts only — R2 is
    # absent, so this is single-end coverage, NOT full paired-end.
    if scope == MILESTONE_SCOPE:
        n_parts = len(records)
        comp_gib = sum(r["size_bytes"] for r in records) / 2**30
        decomp_gib = sum(r.get("decompressed_bytes", 0) for r in records) / 2**30
        coverage_note = (
            f"R1-only: {n_parts} split parts of CRR1936095 read 1 "
            f"(part_001..{n_parts:03d}); read 2 (R2) absent on this host; "
            f"single-end coverage, NOT full paired-end. "
            f"~{comp_gib:.1f} GiB compressed / ~{decomp_gib:.1f} GiB "
            f"decompressed (PROTOCOL §6b)."
        )
    else:
        coverage_note = (
            f"{scope}: paired-end _1/_2 clean inputs; methodology_validation "
            f"(not the CRR1936095 milestone) (PROTOCOL §6b)."
        )
    rep["comparison"] = {
        "wall_clock_ratio_rustkmer_over_jellyfish":
            round(rk_wall / jf_wall, 4) if jf_wall else None,
        "peak_rss_ratio_rustkmer_over_jellyfish":
            round(rk_stats["peak_rss_kb"]["median"]
                  / jf_stats["peak_rss_kb"]["median"], 4),
        "count_validation": "pass (total_kmers==Total, "
                            "unique_kmers==Distinct)",
        "decoded_set_equality": set_eq_note,
        "input_coverage_note": coverage_note,
    }
    rep["integrity"] = {"gate": "pass", "files": records}
    json_path, md_path = write_reports(rep, out_dir)
    _append_comparison_md(md_path, rep)

    print("COMPARISON OK")
    print(f"  input_scope={scope}  verdict_status={status}")
    print(f"  rustkmer wall median={rk_wall}s, peak RSS median="
          f"{rk_stats['peak_rss_kb']['median']}KB")
    print(f"  jellyfish wall median={jf_wall}s, peak RSS median="
          f"{jf_stats['peak_rss_kb']['median']}KB")
    print(f"  reports: {json_path} + {md_path}")
    if status == "methodology_validation":
        print("  NOTE: yeast methodology run — NOT the BENCH-02 CRR1936095 "
              "milestone SC (D-09)")
    return 0


# --------------------------------------------------------------------------
# Skip-with-notice path (this host) + report helpers
# --------------------------------------------------------------------------
def _append_comparison_md(md_path, rep):
    lines = [
        "",
        "## Comparison verdict (guarded)",
        "",
        f"- **input_scope:** `{rep.get('input_scope')}`",
        f"- **verdict_status:** `{rep.get('verdict_status')}`",
        f"- **jellyfish_version:** {rep.get('jellyfish_version') or 'absent'}",
    ]
    comp = rep.get("comparison") or {}
    for key, val in comp.items():
        lines.append(f"- **{key}:** {val}")
    integrity = rep.get("integrity") or {}
    lines.append(f"- **integrity gate:** {integrity.get('gate', '?')}")
    for rec in integrity.get("files", []):
        lines.append(
            f"  - `{rec.get('path')}` present={rec.get('present')} "
            f"size={rec.get('size_bytes', '-')} md5={rec.get('md5', '-')}")
    if rep.get("verdict_status") == "deferred":
        lines.extend([
            "",
            "**DEFERRED (D-01/D-05/D-06):** Jellyfish2 and/or the dataset "
            "are absent on this host; no measurement was performed and no "
            "verdict fabricated. The BENCH-02 CRR1936095 verdict is a "
            "deferred data-equipped-machine step — see PROTOCOL.md §6-§7.",
        ])
        for reason in rep.get("deferred_reasons", []):
            lines.append(f"- reason: {reason}")
    with open(md_path, "a") as fh:
        fh.write("\n".join(lines) + "\n")


def _emit_deferred_report(scope, records, reasons, out_dir, jf_version=None):
    rep = build_report([], threads=DEFAULT_THREADS, git_sha=git_sha(),
                       rustc_version=rustc_version(), host=host_specs(),
                       build_profile=BUILD_PROFILE)
    rep["input_scope"] = scope
    rep["jellyfish_version"] = jf_version
    rep["verdict_status"] = verdict_status(scope, False)
    _assert_verdict_guard(rep["verdict_status"], scope, False)
    rep["deferred_reasons"] = reasons
    rep["integrity"] = {"gate": "not-run (deferred)", "files": records}
    json_path, md_path = write_reports(rep, out_dir)
    _append_comparison_md(md_path, rep)
    return json_path, md_path


def skip_with_notice(scope, inputs, missing, out_dir, jf_version=None):
    """BENCH-04/D-05: NOTICE naming what is missing + deferred report + 0."""
    for note in missing:
        print(f"NOTICE: {note}", file=sys.stderr)
    print("NOTICE: jellyfish2 comparison skipped-with-notice — no "
          "measurement performed, no verdict fabricated (D-01/D-05; "
          "acquisition runbook: scripts/bench/PROTOCOL.md §6).",
          file=sys.stderr)
    records = [file_record(p) for p in inputs]
    json_path, md_path = _emit_deferred_report(scope, records, missing,
                                               Path(out_dir), jf_version)
    print(f"verdict_status=deferred  input_scope={scope}")
    print(f"deferred report: {json_path} + {md_path}")
    return 0


# --------------------------------------------------------------------------
# CLI
# --------------------------------------------------------------------------
def main():
    ap = argparse.ArgumentParser(
        description="BENCH-02 fair rustkmer <-> Jellyfish2 comparison "
                    "(PROTOCOL.md; skips-with-notice when tool/data absent)")
    mode = ap.add_mutually_exclusive_group()
    mode.add_argument("--yeast", action="store_true",
                      help="methodology mode on the two CLEAN SRR3265401 "
                           "files (D-09: methodology_validation, never the "
                           "milestone SC)")
    mode.add_argument("--dataset", nargs="+", metavar="PATH",
                      help="CRR1936095 file(s)/dir(s) on a data-equipped "
                           "machine (GSA-human; Mac path per PROTOCOL §6b)")
    ap.add_argument("--dry-run", action="store_true",
                    help="print the exact matched protocol command lines "
                         "without executing anything")
    ap.add_argument("--guard-self-test", action="store_true",
                    help="prove the verdict_status guard truth table "
                         "(T-04-10)")
    ap.add_argument("--repeats", type=int, default=DEFAULT_REPEATS)
    ap.add_argument("--threads", type=int, default=DEFAULT_THREADS)
    ap.add_argument("--mem-budget", default=DEFAULT_MEM_BUDGET,
                    help="jellyfish mem RAM budget used to size -s")
    ap.add_argument("--jf-size", default=None,
                    help="override jellyfish -s (default: jellyfish mem)")
    ap.add_argument("--rk-size", type=int, default=None,
                    help="override rustkmer --size (default per scope)")
    ap.add_argument("--out-dir", default=str(DEFAULT_OUT_DIR))
    args = ap.parse_args()
    if args.repeats < 1:
        ap.error("--repeats must be >= 1")
    if args.threads < 1:
        ap.error("--threads must be >= 1")

    if args.guard_self_test:
        sys.exit(guard_self_test())

    scope, inputs, missing = resolve_inputs(args)

    if args.dry_run:
        sys.exit(dry_run(scope, inputs, args))

    jf_path = shutil.which("jellyfish")
    if jf_path is None:
        missing = ["jellyfish not found on PATH "
                   "(shutil.which('jellyfish') -> None); build the pinned "
                   "v2.3.1 release tarball per PROTOCOL.md §6a on the "
                   "data-equipped machine (D-05) — NOT installed on this "
                   "host (D-01)"] + missing
    if missing:
        sys.exit(skip_with_notice(scope, inputs, missing, args.out_dir,
                                  jf_version=None))

    # Present-path: tool + data both available.
    sys.exit(run_comparison(scope, inputs, args, jf_path))


if __name__ == "__main__":
    main()