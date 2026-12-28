#!/usr/bin/env python3
"""Phase 22 G13/A2 interoperability gate: .jf and KMC clean-room import/export.

Runs real Jellyfish (`jellyfish`) and KMC (`kmc` / `kmc_tools`) binaries against the
pure-Rust rustkmer implementation:
  - `.rkdb -> .jf`: `jellyfish histo` vs RK `histogram` bin-by-bin (0 diff),
    `jellyfish dump -c -t` key/count equality with RK source DB (100%),
    `jellyfish query` sample exactness (100%), plus RK `query` on `.jf`.
  - `.jf -> .rkdb` roundtrip: JF-native `.jf` converted to `.rkdb` and back to `.jf`
    keeps identical key/counts.
  - KMC `.kmc_pre/.kmc_suf` reading -> `.rkdb` and -> `.jf` matches `kmc_tools transform
    <db> dump` (both sorted `-s` and default unsorted dump) 100% on key/value,
    for k in {21, 31}, canonical (default) and non-canonical (`-b`), plus `-ci` filter.

Usage:
  python3 scripts/bench/p22_interop_gates.py \
      --bin target/release/rustkmer \
      --kmc-dir /tmp/p19-competitors/bin \
      --out-json scripts/bench/baselines/p22_interop_g13.json

  python3 scripts/bench/p22_interop_gates.py --check \
      scripts/bench/baselines/p22_interop_g13.json
"""
from __future__ import annotations

import argparse
import hashlib
import json
import random
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

GATE_NAME = "p22_interop_g13_v1"


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def run_cmd(argv: list[str], timeout: int = 300) -> subprocess.CompletedProcess[str]:
    return subprocess.run(argv, capture_output=True, text=True, timeout=timeout)


def run_ok(argv: list[str], timeout: int = 300) -> str:
    p = run_cmd(argv, timeout=timeout)
    if p.returncode != 0:
        raise RuntimeError(
            f"command failed rc={p.returncode}: {' '.join(str(x) for x in argv[:6])}...\n"
            f"stderr={p.stderr[-1500:]}\nstdout={p.stdout[-500:]}"
        )
    return p.stdout


def parse_kv_lines(text: str) -> dict[str, int]:
    out: dict[str, int] = {}
    for line in text.splitlines():
        s = line.strip()
        if not s or s.startswith("#"):
            continue
        parts = s.split()
        if len(parts) < 2:
            continue
        key = parts[0]
        cnt = int(parts[1])
        out[key] = out.get(key, 0) + cnt
    return out


def canonical_seq(s: str) -> str:
    comp = str.maketrans("ACGT", "TGCA")
    rc = s.translate(comp)[::-1]
    return s if s <= rc else rc


def git_head_and_clean(repo: Path) -> tuple[str, bool]:
    head = subprocess.run(["git", "rev-parse", "HEAD"], cwd=repo, capture_output=True, text=True).stdout.strip()
    # Protected/generated check mirrors plan: source tree clean of uncommitted tracked edits.
    status = subprocess.run(
        ["git", "status", "--porcelain", "--untracked-files=no"], cwd=repo, capture_output=True, text=True
    ).stdout.strip()
    return head, status == ""


def rk_query_counts(rk_bin: str, db_path: str, queries: list[str]) -> list[int]:
    # Batch queries in chunks to keep argv small and parse TSV `key\tcount` rows in order.
    out_counts: list[int] = []
    step = 200
    for i in range(0, len(queries), step):
        chunk = queries[i : i + step]
        stdout = run_ok([rk_bin, "query", db_path, *chunk, "-f", "tsv"])
        rows = [l for l in stdout.splitlines() if l.strip() and not l.startswith("#")]
        if len(rows) != len(chunk):
            raise RuntimeError(f"RK query row count {len(rows)} != query count {len(chunk)}")
        for r in rows:
            out_counts.append(int(r.split()[-1]))
    return out_counts


def jf_query_counts(jf_bin: str, jf_path: Path, queries: list[str]) -> list[int]:
    out_counts: list[int] = []
    step = 200
    for i in range(0, len(queries), step):
        chunk = queries[i : i + step]
        stdout = run_ok([jf_bin, "query", str(jf_path), *chunk])
        rows = [l for l in stdout.splitlines() if l.strip()]
        if len(rows) != len(chunk):
            raise RuntimeError(f"JF query row count {len(rows)} != query count {len(chunk)}")
        for r in rows:
            out_counts.append(int(r.split()[-1]))
    return out_counts


def make_sample_queries(truth: dict[str, int], k: int, canonical: bool, seed: int, n_present: int = 400, n_absent: int = 200) -> tuple[list[str], list[int]]:
    rng = random.Random(seed)
    keys = sorted(truth.keys())
    chosen_present = [keys[i] for i in sorted(rng.sample(range(len(keys)), min(n_present, len(keys))))] if keys else []
    queries = list(chosen_present)
    expected = [truth[s] for s in chosen_present]

    comp = str.maketrans("ACGT", "TGCA")
    added = 0
    while added < n_absent:
        s = "".join(rng.choice("ACGT") for _ in range(k))
        rc = s.translate(comp)[::-1]
        if s in truth or (canonical and rc in truth):
            continue
        queries.append(s)
        expected.append(0)
        added += 1
    return queries, expected


def generate_reads(path: Path, n_reads: int = 3000, read_len: int = 100, seed: int = 20261228) -> dict:
    rng = random.Random(seed)
    pool = ["".join(rng.choice("ACGT") for _ in range(read_len)) for _ in range(300)]
    # Include reverse complements to create real strand overlap for canonical merge.
    pool.extend([s.translate(str.maketrans("ACGT", "TGCA"))[::-1] for s in pool[:80]])
    seqs: list[str] = []
    for i in range(n_reads):
        s = pool[i % len(pool)]
        seqs.append(s)
    # Inject a known-count contamination cluster (repeated exact mutant sequence family).
    contam_base = "".join(rng.choice("ACGT") for _ in range(read_len))
    for _ in range(500):
        seqs.append(contam_base)
    path.write_text("".join(f">read_{i}\n{s}\n" for i, s in enumerate(seqs)))
    return {"n_reads": len(seqs), "read_len": read_len, "contam_extra_reads": 500, "seed": seed}


def run_gates(args: argparse.Namespace) -> dict:
    repo = Path(__file__).resolve().parents[2]
    rk_bin = str(Path(args.bin).resolve())
    jf_bin = args.jellyfish or shutil.which("jellyfish")
    if not jf_bin:
        raise SystemExit("jellyfish binary not found (pass --jellyfish)")
    kmc_dir = Path(args.kmc_dir) if args.kmc_dir else None
    if kmc_dir is None:
        kmc_found = shutil.which("kmc")
        kmc_tools_found = shutil.which("kmc_tools")
        if not kmc_found or not kmc_tools_found:
            raise SystemExit("kmc / kmc_tools not found on PATH (pass --kmc-dir)")
        kmc_dir = Path(kmc_found).parent
        kmc_tools = kmc_tools_found
    else:
        kmc_tools = str(kmc_dir / "kmc_tools")
    kmc = str(kmc_dir / "kmc")

    head_before, clean_before = git_head_and_clean(repo)
    bin_sha_before = sha256_file(Path(rk_bin))

    jf_version = run_ok([jf_bin, "--version"]).strip()
    kmc_banner = run_cmd([kmc], timeout=30).stdout.splitlines()[:2]
    kmc_version = " | ".join(kmc_banner)

    work = Path(args.work_dir).resolve() if args.work_dir else Path(tempfile.mkdtemp(prefix="rk_p22_g13_"))
    work.mkdir(parents=True, exist_ok=True)
    work_owned = args.work_dir is None or args.clean_work_dir
    if args.clean_work_dir and work.exists() and args.work_dir:
        shutil.rmtree(work)
        work.mkdir(parents=True, exist_ok=True)

    results: dict = {
        "gate": GATE_NAME,
        "generated_at_epoch": time.time(),
        "worktree_head": head_before,
        "rk_binary": rk_bin,
        "rk_binary_sha256": bin_sha_before,
        "tools": {"jellyfish": jf_version, "kmc": kmc_version},
        "dataset": generate_reads(work / "reads.fa"),
        "jf_cases": [],
        "kmc_cases": [],
        "work_dir": str(work),
    }

    fa = str(work / "reads.fa")

    # ---- JF interop matrix: k in {21, 31} x canonical {true, false} ----
    for k in (21, 31):
        for canon in (True, False):
            tag = f"k{k}_{'c' if canon else 'nc'}"
            case: dict = {"k": k, "canonical": canon, "checks": {}, "errors": []}
            t0 = time.time()
            try:
                rk_src = work / f"src_{tag}.rkdb"
                cargs = [rk_bin, "count", "-k", str(k), "-i", fa, "-o", str(rk_src), "-t", "4", "--format-version", "3"]
                if canon:
                    cargs.append("-C")
                run_ok(cargs)
                rk_truth = parse_kv_lines(run_ok([rk_bin, "dump", str(rk_src)]))
                case["distinct"] = len(rk_truth)

                # Cross-check JF native count equals RK native count on identical reads.
                jf_native = work / f"jf_native_{tag}.jf"
                jargs = [jf_bin, "count", "-m", str(k), "-s", "5000000", "-t", "4", "-o", str(jf_native)]
                if canon:
                    jargs.append("-C")
                jargs.append(fa)
                run_ok(jargs)
                jf_native_dump = parse_kv_lines(run_ok([jf_bin, "dump", "-c", "-t", str(jf_native)]))
                case["checks"]["jf_native_count_equals_rk_count"] = jf_native_dump == rk_truth

                # 1) .rkdb -> .jf via convert (both --output-format jf and .jf suffix inference).
                out_jf = work / f"converted_{tag}.jf"
                run_ok([rk_bin, "convert", "-i", str(rk_src), "-o", str(out_jf), "--output-format", "jf"])
                jdump = parse_kv_lines(run_ok([jf_bin, "dump", "-c", "-t", str(out_jf)]))
                case["checks"]["rkdb_to_jf_jellyfish_dump_eq_rk"] = jdump == rk_truth

                jh = run_ok([jf_bin, "histo", str(out_jf)])
                jf_hist = {int(l.split()[0]): int(l.split()[1]) for l in jh.splitlines() if l.strip() and int(l.split()[1]) > 0}
                rh_file = work / f"rhist_{tag}.tsv"
                run_ok([rk_bin, "histogram", "--database", str(out_jf), "-o", str(rh_file)])
                rk_hist = {
                    int(l.split()[0]): int(l.split()[1])
                    for l in rh_file.read_text().splitlines()
                    if l.strip() and not l.startswith("#") and int(l.split()[1]) > 0
                }
                case["checks"]["rkdb_to_jf_jellyfish_histo_bin_zero_diff"] = jf_hist == rk_hist

                qs, exp = make_sample_queries(rk_truth, k, canon, seed=1000 + k + int(canon))
                jq = jf_query_counts(jf_bin, out_jf, qs)
                case["checks"]["rkdb_to_jf_jellyfish_query_exact"] = jq == exp
                rq = rk_query_counts(rk_bin, str(out_jf), qs[:200])
                case["checks"]["rk_query_direct_on_jf_exact"] = rq == exp[:200]

                # 2) .jf -> .rkdb conversion and roundtrip back to .jf.
                from_jf_rk = work / f"from_jf_{tag}.rkdb"
                run_ok([rk_bin, "convert", "-i", str(jf_native), "-o", str(from_jf_rk)])
                rk_read_from_jf = parse_kv_lines(run_ok([rk_bin, "dump", str(from_jf_rk)]))
                case["checks"]["jf_to_rkdb_matches_jf_dump"] = rk_read_from_jf == jf_native_dump

                back_jf = work / f"back_{tag}.jf"
                run_ok([rk_bin, "convert", "-i", str(from_jf_rk), "-o", str(back_jf)])
                back_dump = parse_kv_lines(run_ok([jf_bin, "dump", "-c", "-t", str(back_jf)]))
                case["checks"]["jf_rkdb_jf_roundtrip_exact"] = back_dump == jf_native_dump

                # Also verify --db-format jf explicit flag on direct RK query.
                qs_small = qs[:60]
                exp_small = exp[:60]
                out_explicit = run_ok([rk_bin, "query", str(out_jf), "--db-format", "jf", *qs_small])
                counts_explicit = [int(l.split()[-1]) for l in out_explicit.splitlines() if l.strip() and not l.startswith("#")]
                case["checks"]["explicit_db_format_jf_flag_works"] = counts_explicit == exp_small
            except Exception as e:  # noqa: BLE001 - report into structured gate JSON
                case["errors"].append(str(e))
            case["wall_s"] = round(time.time() - t0, 3)
            case["pass"] = not case["errors"] and bool(case["checks"]) and all(case["checks"].values())
            results["jf_cases"].append(case)
            print(f"[G13 JF] {tag}: pass={case['pass']} checks={case['checks']} errors={case['errors']}", flush=True)

    # ---- KMC interop matrix ----
    kmc_tmp = work / "kmc_workdir"
    kmc_tmp.mkdir(exist_ok=True)
    kmc_specs = [
        ("k21_c", 21, True, 1),
        ("k21_b", 21, False, 1),
        ("k31_c", 31, True, 1),
        ("k31_b", 31, False, 1),
        ("k21_ci5", 21, True, 5),
    ]
    for label, k, canon, ci in kmc_specs:
        case: dict = {"label": label, "k": k, "canonical": canon, "min_count": ci, "checks": {}, "errors": []}
        t0 = time.time()
        try:
            kprefix = work / f"kmc_{label}"
            kargs = [kmc, f"-k{k}", "-fa", "-t4", f"-ci{ci}", "-cs1000000", "-hp"]
            if not canon:
                kargs.append("-b")
            run_ok(kargs + [fa, str(kprefix), str(kmc_tmp)])

            # Truth from kmc_tools transform dump (both sorted -s and default unsorted).
            dump_sorted_file = work / f"kmc_{label}.sorted.txt"
            run_ok([kmc_tools, "transform", str(kprefix), "dump", "-s", str(dump_sorted_file)])
            truth_sorted = parse_kv_lines(dump_sorted_file.read_text())
            dump_default_file = work / f"kmc_{label}.default.txt"
            run_ok([kmc_tools, "transform", str(kprefix), "dump", str(dump_default_file)])
            truth_default = parse_kv_lines(dump_default_file.read_text())
            case["distinct"] = len(truth_sorted)
            case["checks"]["kmc_tools_sorted_vs_default_dump_agree"] = truth_sorted == truth_default

            # Rust convert from bare prefix path and from explicit .kmc_pre path.
            rk_from_prefix = work / f"rk_from_kmc_prefix_{label}.rkdb"
            rk_from_pre = work / f"rk_from_kmc_pre_{label}.rkdb"
            run_ok([rk_bin, "convert", "-i", str(kprefix), "-o", str(rk_from_prefix)])
            run_ok([rk_bin, "convert", "-i", str(kprefix) + ".kmc_pre", "-o", str(rk_from_pre)])
            d_prefix = parse_kv_lines(run_ok([rk_bin, "dump", str(rk_from_prefix)]))
            d_pre = parse_kv_lines(run_ok([rk_bin, "dump", str(rk_from_pre)]))
            case["checks"]["kmc_convert_from_prefix_matches_kmc_tools_dump"] = d_prefix == truth_sorted
            case["checks"]["kmc_convert_from_pre_matches_kmc_tools_dump"] = d_pre == truth_sorted

            # Direct RK query on .kmc_pre with auto and explicit --db-format kmc.
            qs, exp = make_sample_queries(truth_sorted, k, canon, seed=2000 + k + ci)
            rq = rk_query_counts(rk_bin, str(kprefix) + ".kmc_pre", qs)
            case["checks"]["rk_query_direct_on_kmc_exact"] = rq == exp
            out_km = run_ok([rk_bin, "query", str(kprefix), "--db-format", "kmc", *qs[:50]])
            cnt_km = [int(l.split()[-1]) for l in out_km.splitlines() if l.strip() and not l.startswith("#")]
            case["checks"]["explicit_db_format_kmc_flag_works"] = cnt_km == exp[:50]

            # Cross-tool bridge: KMC -> .jf readable and exact under jellyfish dump/histo/query.
            kmc_jf = work / f"kmc_to_{label}.jf"
            run_ok([rk_bin, "convert", "-i", str(kprefix), "-o", str(kmc_jf), "--output-format", "jf"])
            jf_of_kmc = parse_kv_lines(run_ok([jf_bin, "dump", "-c", "-t", str(kmc_jf)]))
            case["checks"]["kmc_to_jf_bridge_jellyfish_dump_exact"] = jf_of_kmc == truth_sorted
            jh = run_ok([jf_bin, "histo", str(kmc_jf)])
            jf_hist = {int(l.split()[0]): int(l.split()[1]) for l in jh.splitlines() if l.strip() and int(l.split()[1]) > 0}
            kh_file = work / f"khist_{label}.tsv"
            run_ok([rk_bin, "histogram", "--database", str(kmc_jf), "-o", str(kh_file)])
            rk_hist = {
                int(l.split()[0]): int(l.split()[1])
                for l in kh_file.read_text().splitlines()
                if l.strip() and not l.startswith("#") and int(l.split()[1]) > 0
            }
            case["checks"]["kmc_to_jf_bridge_histo_zero_diff"] = jf_hist == rk_hist
        except Exception as e:  # noqa: BLE001
            case["errors"].append(str(e))
        case["wall_s"] = round(time.time() - t0, 3)
        case["pass"] = not case["errors"] and bool(case["checks"]) and all(case["checks"].values())
        results["kmc_cases"].append(case)
        print(f"[G13 KMC] {label}: pass={case['pass']} errors={case['errors']}", flush=True)

    head_after, clean_after = git_head_and_clean(repo)
    bin_sha_after = sha256_file(Path(rk_bin))
    results["worktree_head_at_finalize"] = head_after
    results["src_worktree_clean_at_start"] = clean_before
    results["src_worktree_clean_at_finalize"] = clean_after and head_after == head_before
    results["rk_binary_sha256_at_finalize"] = bin_sha_after
    results["rk_binary_sha256_unchanged"] = bin_sha_after == bin_sha_before

    results["g13_all_jf_pass"] = all(c["pass"] for c in results["jf_cases"]) and len(results["jf_cases"]) == 4
    results["g13_all_kmc_pass"] = all(c["pass"] for c in results["kmc_cases"]) and len(results["kmc_cases"]) == 5
    results["all_pass"] = bool(
        results["g13_all_jf_pass"] and results["g13_all_kmc_pass"] and results["rk_binary_sha256_unchanged"]
    )
    return results


def check_baseline(path: Path) -> bool:
    data = json.loads(path.read_text())
    ok = (
        data.get("gate") == GATE_NAME
        and data.get("all_pass") is True
        and data.get("g13_all_jf_pass") is True
        and data.get("g13_all_kmc_pass") is True
        and data.get("rk_binary_sha256_unchanged") is True
        and len(data.get("jf_cases", [])) == 4
        and len(data.get("kmc_cases", [])) == 5
        and all(c.get("pass") is True for c in data.get("jf_cases", []))
        and all(c.get("pass") is True for c in data.get("kmc_cases", []))
    )
    print(json.dumps({"check": str(path), "ok": ok, "gate": data.get("gate"), "worktree_head": data.get("worktree_head")}, indent=2))
    return ok


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--bin", default="target/release/rustkmer")
    ap.add_argument("--jellyfish", default=None)
    ap.add_argument("--kmc-dir", default=None)
    ap.add_argument("--work-dir", default=None)
    ap.add_argument("--clean-work-dir", action="store_true", help="Recreate the given --work-dir before running")
    ap.add_argument("--out-json", default="scripts/bench/baselines/p22_interop_g13.json")
    ap.add_argument("--no-archive", action="store_true", help="Do not write --out-json (dry run)")
    ap.add_argument("--check", metavar="BASELINE_JSON", default=None)
    args = ap.parse_args()

    if args.check:
        return 0 if check_baseline(Path(args.check)) else 1

    results = run_gates(args)
    if not args.no_archive:
        out = Path(args.out_json)
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(json.dumps(results, indent=2, sort_keys=True) + "\n")
        print(f"wrote {out} (all_pass={results['all_pass']})", flush=True)
    return 0 if results["all_pass"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
