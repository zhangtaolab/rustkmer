#!/usr/bin/env python3
"""Phase 21c meryl 1.4.2 and Jellyfish full differential gate for merge convergence.

Verifies on REAL external binaries that:
1. Default `rustkmer merge` (no `--op`) matches meryl `union-sum` and Jellyfish `merge`
   (sum) on identical input key/count maps across `--merge-mode auto|memory|streaming`,
   v2 and v3 RKDB inputs, canonical and forward-only modes.
2. Three-way agreement (rustkmer == meryl 1.4.2 == Jellyfish) for:
   - `sum` / `union-sum`   <-> meryl `union-sum`   <-> `jellyfish merge`
   - `intersect-min`       <-> meryl `intersect-min` <-> `jellyfish merge --min` (-m)
   - `union-max`           <-> meryl `union-max`    <-> `jellyfish merge --max` (-M)
   (JF flag semantics verified empirically by probe before encoding here.)
3. `merge --op` for every meryl-shared operator (set, comparison, arithmetic) and
   nested `algebra` compositions match `meryl print` 100% key-for-key in the
   non-u32-overflow domain.
4. Jellyfish `merge -L/-U` threshold post-filtering matches `algebra` pipe filters;
   `jellyfish merge -j` Jaccard / wJaccard match `algebra similarity(...)` within 1e-5
   (JF prints %.6g, max rounding error <= 5e-6).
5. End-to-end FASTQ -> independent `jellyfish count` / `rustkmer count` -> independent
   `jellyfish merge` / default `rustkmer merge` produce identical key/count maps.

Stdlib-only (Python >= 3.11). Requires meryl 1.4.2 and jellyfish binaries.

Usage:
    python3 scripts/bench/p21c_meryl_jf_merge_gate.py \
        --rustkmer-bin target/release/rustkmer \
        --meryl-bin /tmp/p19-competitors/bin/meryl \
        --jf-bin /home/forrest/.local/bin/jellyfish \
        --out-json /tmp/p21c_meryl_jf_report.json
"""

from __future__ import annotations

import argparse
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

REPO_ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO_ROOT / "scripts" / "bench"))

import p21a_meryl_golden as g21a  # noqa: E402
from p21b_random_ast_oracle import (  # noqa: E402
    dna_to_u128,
    load_clean_v3_writer,
    parse_dump,
)

U32_MAX = (1 << 32) - 1


def resolve_bin(cli_val: str | None, env_key: str, candidates: list[str]) -> str | None:
    import os

    if cli_val:
        return cli_val if Path(cli_val).exists() else None
    if os.environ.get(env_key) and Path(os.environ[env_key]).exists():
        return os.environ[env_key]
    for c in candidates:
        p = Path(c)
        if p.exists():
            return str(p)
        found = shutil.which(c)
        if found:
            return found
    return None


def jf_dump_map(jf_bin: str, jf_path: Path, work: Path, canonical: bool) -> dict[str, int]:
    p = subprocess.run(
        [jf_bin, "dump", "-c", str(jf_path)],
        cwd=str(work),
        capture_output=True,
        text=True,
        timeout=90,
        check=False,
    )
    if p.returncode != 0:
        raise AssertionError(f"jellyfish dump failed on {jf_path}: {p.stderr[-500:]}")
    out: dict[str, int] = {}
    for line in p.stdout.splitlines():
        parts = line.split()
        if not parts:
            continue
        if len(parts) != 2:
            raise AssertionError(f"unexpected JF dump line: {line!r}")
        k = g21a.canon_key(parts[0]) if canonical else parts[0]
        c = int(parts[1])
        if c < 1 or k in out:
            raise AssertionError(f"bad JF dump entry {line!r}")
        out[k] = c
    return out


def write_jf_from_counts(
    jf_bin: str, path: Path, k: int, canonical: bool, counts: dict[str, int], work: Path
) -> None:
    # Write each k-mer repeat as its own FASTA record (no cross-record window bleed).
    records = []
    idx = 0
    for key in sorted(counts):
        for _ in range(counts[key]):
            records.append(f">r{idx}\n{key}\n")
            idx += 1
    fa = path.with_suffix(".fa")
    fa.write_text("".join(records) if records else f">e\n{'N' * (2 * k)}\n", encoding="utf-8")
    hash_size = max(10000, len(counts) * 64)
    cmd = [jf_bin, "count", "-m", str(k), "-s", str(hash_size), "-o", str(path)]
    if canonical:
        cmd.append("-C")
    cmd.append(str(fa))
    p = subprocess.run(cmd, cwd=str(work), capture_output=True, text=True, timeout=90, check=False)
    if p.returncode != 0:
        raise AssertionError(f"jellyfish count failed: {p.stderr[-600:]}")


def run_meryl_jf_gate(
    rustkmer_bin: Path,
    meryl_bin: str,
    jf_bin: str,
    work_dir: Path | None = None,
) -> dict:
    rustkmer_bin = rustkmer_bin.resolve()
    writer = load_clean_v3_writer()
    own_tmp = False
    if work_dir is None:
        work_dir = Path(tempfile.mkdtemp(prefix="p21c_mj_gate_"))
        own_tmp = True
    work_dir.mkdir(parents=True, exist_ok=True)
    t0 = time.time()

    try:
        mdir = work_dir / "meryl"
        mdir.mkdir(exist_ok=True)
        oracle = g21a.MerylOracle(meryl_bin, mdir)

        # Profiles with medium counts for meryl comparisons (no u32 overflow with small params).
        def mk_spec(k: int, canonical: bool, raw: dict) -> dict:
            merged: dict[str, int] = {}
            for km, c in raw.items():
                nk = g21a.canon_key(km) if canonical else km
                merged[nk] = merged.get(nk, 0) + c
            return {"k": k, "canonical": canonical, "counts": merged}

        medium_profiles = {
            "c_a": {"k": 7, "canonical": True, "counts": {"AAAAAAA": 11, "AAAAAAC": 23, "CCCTCAA": 5, "GGCCACC": 9, "TTATTTC": 40}},
            "c_b": {"k": 7, "canonical": True, "counts": {"AAAAAAA": 7, "AAAAAAC": 31, "ACAGTCA": 13, "GGCCACC": 4, "TTGCGTA": 17}},
            "c_c": {"k": 7, "canonical": True, "counts": {"AAAAAAA": 19, "CCCAAAA": 2, "GGCCACC": 8, "TTATTTC": 3}},
            "c_d": {"k": 7, "canonical": True, "counts": {"AAAAAAA": 5, "AAAAAAC": 6, "CCCCCCC": 70, "TTATTTC": 9}},
            "f_a": {"k": 7, "canonical": False, "counts": {"AAAAAAA": 4, "AAAAAAC": 9, "GGGGAAA": 6, "TTTTCCC": 11}},
            "f_b": {"k": 7, "canonical": False, "counts": {"AAAAAAA": 8, "TTTTTTT": 5, "GGGGAAA": 3, "ACGTACG": 7}},
            "k31_a": {
                "k": 31,
                "canonical": True,
                "counts": {
                    "ACGTACGTACGTACGTACGTACGTACGTAAA": 5,
                    "TTTTTTTTTTTTTTTTTTTTTTTTTTTTAAA": 12,
                    "CCCCCCCCCCCCCCCCCCCCCCCCCCCCAAA": 3,
                },
            },
            "k31_b": {
                "k": 31,
                "canonical": True,
                "counts": {
                    "ACGTACGTACGTACGTACGTACGTACGTAAA": 9,
                    "GGGGGGGGGGGGGGGGGGGGGGGGGGGGAAA": 7,
                    "CCCCCCCCCCCCCCCCCCCCCCCCCCCCAAA": 2,
                },
            },
        }
        medium_profiles = {
            nm: mk_spec(sp["k"], sp["canonical"], sp["counts"])
            for nm, sp in medium_profiles.items()
        }

        rk_paths: dict[str, dict[int, Path]] = {}
        for name, spec in medium_profiles.items():
            oracle.build_profile(name, spec)
            counts = oracle.profile_specs[name]["counts"]
            rk_paths[name] = {}
            for fmt in (2, 3):
                v3p = work_dir / f"{name}_v{fmt}.rkdb"
                pairs = [(dna_to_u128(km), c) for km, c in sorted(counts.items())]
                writer(v3p, pairs, spec["k"], spec["canonical"])
                if fmt == 2:
                    v2p = work_dir / f"{name}_v2.rkdb"
                    r = subprocess.run(
                        [str(rustkmer_bin), "convert", "-i", str(v3p), "-o", str(v2p), "--format-version", "2"],
                        cwd=str(work_dir),
                        capture_output=True,
                        text=True,
                        timeout=60,
                        check=False,
                    )
                    if r.returncode != 0:
                        raise AssertionError(f"convert to v2 failed: {r.stderr}")
                    rk_paths[name][2] = v2p
                else:
                    rk_paths[name][3] = v3p

        # Small-count profiles for JF FASTA-backed counting.
        jf_profiles = {
            "ja": {"k": 9, "canonical": True, "counts": {"AAAAAAAAA": 7, "CCCCCCCCC": 3, "GGGGGGGGG": 12, "TTTTTTTTT": 2}},
            "jb": {"k": 9, "canonical": True, "counts": {"AAAAAAAAA": 4, "CCCCCCCCC": 11, "ACGTACGTA": 5, "TTTTTTTTT": 6}},
            "jc": {"k": 9, "canonical": True, "counts": {"AAAAAAAAA": 2, "ACGTACGTA": 9, "CCCCCCCCC": 1, "TGCATGCAT": 8}},
            "jf_a": {"k": 9, "canonical": False, "counts": {"AAAAAAAAA": 4, "GGGGGGGGG": 9, "CCCCAAAAA": 3}},
            "jf_b": {"k": 9, "canonical": False, "counts": {"AAAAAAAAA": 6, "TTTTTTTTT": 7, "CCCCAAAAA": 2}},
        }
        jf_profiles = {
            nm: mk_spec(sp["k"], sp["canonical"], sp["counts"])
            for nm, sp in jf_profiles.items()
        }
        jf_paths: dict[str, Path] = {}
        rk_jf_paths: dict[str, Path] = {}
        for name, spec in jf_profiles.items():
            oracle.build_profile(name, spec)
            counts = oracle.profile_specs[name]["counts"]
            # JF hash header needs count of exact profile -> verify via dump.
            jfp = work_dir / f"{name}.jf"
            write_jf_from_counts(jf_bin, jfp, spec["k"], spec["canonical"], counts, work_dir)
            jf_dumped = jf_dump_map(jf_bin, jfp, work_dir, spec["canonical"])
            if jf_dumped != counts:
                # For forward-only JF DBs `jellyfish dump` may emit forward sequences; compare via dump keys as-is.
                raise AssertionError(
                    f"JF input dump mismatch for {name}: got {jf_dumped} != profile {counts}"
                )
            jf_paths[name] = jfp

            # RK v3 DB with exact same profile counts.
            rkp = work_dir / f"{name}_rk.rkdb"
            pairs = [(dna_to_u128(km), c) for km, c in sorted(counts.items())]
            writer(rkp, pairs, spec["k"], spec["canonical"])
            rk_jf_paths[name] = rkp

        def rk_dump_map(db_path: Path, tag: str) -> dict[str, int]:
            out_txt = work_dir / f"rk_{tag}.dump.txt"
            r = subprocess.run(
                [str(rustkmer_bin), "dump", str(db_path), "-o", str(out_txt)],
                cwd=str(work_dir),
                capture_output=True,
                text=True,
                timeout=60,
                check=False,
            )
            if r.returncode != 0:
                raise AssertionError(f"rustkmer dump failed: {r.stderr}")
            return parse_dump(out_txt.read_text(encoding="utf-8"))

        stats = {
            "default_merge_vs_meryl": 0,
            "meryl_flat_ops": 0,
            "meryl_filter_cli": 0,
            "meryl_nested_compose": 0,
            "noncanonical_merge_vs_meryl": 0,
            "three_way_jf_meryl": 0,
            "default_merge_vs_jf": 0,
            "jf_threshold_filter": 0,
            "jf_similarity": 0,
            "fastq_e2e": 0,
        }

        # 1) Default merge (no --op) == meryl union-sum across --merge-mode and mixed v2/v3.
        subsets = [
            ["c_a", "c_b"],
            ["c_a", "c_b", "c_c"],
            ["c_a", "c_b", "c_c", "c_d"],
            ["k31_a", "k31_b"],
            ["c_a", "c_c"],
        ]
        for si, subset in enumerate(subsets):
            m_op = {"op": "union-sum", "args": [{"db": p} for p in subset]}
            rc_m, m_pairs, m_err = oracle.eval_meryl_ast(m_op, f"msum_{si}")
            assert rc_m == 0 and m_pairs is not None, f"meryl union-sum failed: {m_err}"
            m_map = {k: c for k, c in m_pairs}
            for mode in ["auto", "memory", "streaming"]:
                for fmt in (2, 3):
                    rk_in = [rk_paths[p][fmt] for p in subset]
                    out_db = work_dir / f"dmerge_{si}_{mode}_{fmt}.rkdb"
                    r = subprocess.run(
                        [str(rustkmer_bin), "merge", "-i", *[str(x) for x in rk_in], "-o", str(out_db),
                         "--merge-mode", mode, "--format-version", str(fmt), "-q"],
                        cwd=str(work_dir),
                        capture_output=True,
                        text=True,
                        timeout=60,
                        check=False,
                    )
                    assert r.returncode == 0, f"default merge failed ({subset}, {mode}, v{fmt}): {r.stderr}"
                    got = rk_dump_map(out_db, f"dmerge_{si}_{mode}_{fmt}")
                    assert got == m_map, f"default merge != meryl union-sum on {subset} ({mode}, v{fmt}): {got} != {m_map}"
                    stats["default_merge_vs_meryl"] += 1

        # Non-canonical default merge vs meryl count-forward union-sum.
        # Note: meryl non-canonical `print` emits forward sequences; RK stores forward u128 codes
        # decoded to forward strings -> compare via strings directly.
        f_subset = ["f_a", "f_b"]
        m_f = {"op": "union-sum", "args": [{"db": p} for p in f_subset]}
        rc_mf, mf_pairs, mf_err = oracle.eval_meryl_ast(m_f, "fsum_0")
        assert rc_mf == 0 and mf_pairs is not None, f"meryl noncanon union-sum failed: {mf_err}"
        mf_map = {k: c for k, c in mf_pairs}
        out_f = work_dir / "merge_fwd.rkdb"
        r = subprocess.run(
            [str(rustkmer_bin), "merge", "-i", str(rk_paths["f_a"][3]), str(rk_paths["f_b"][2]), "-o", str(out_f), "--format-version", "3", "-q"],
            cwd=str(work_dir), capture_output=True, text=True, timeout=60, check=False,
        )
        assert r.returncode == 0, f"forward merge failed: {r.stderr}"
        got_f = rk_dump_map(out_f, "merge_fwd")
        assert got_f == mf_map, f"forward default merge mismatch: {got_f} != {mf_map}"
        stats["noncanonical_merge_vs_meryl"] += 1

        # 2) All meryl-shared flat ops via `merge --op` (and `filter` for unary) vs meryl.
        c3 = ["c_a", "c_b", "c_c"]
        flat_ops = []
        for op in ["sum", "union-sum", "union", "union-min", "union-max", "intersect", "intersect-min",
                   "intersect-max", "intersect-sum", "difference", "subtract", "symmetric-difference"]:
            for n in (1, 2, 3):
                flat_ops.append((op, None, [{"db": p} for p in c3[:n]]))
        for op in ["less-than", "greater-than", "equal-to", "not-equal-to", "at-least", "at-most"]:
            for pval in [0, 1, 5, 20, 70000]:
                flat_ops.append((op, pval, [{"db": "c_a"}]))
        for op, pval in [("increase", 7), ("decrease", 7), ("multiply", 3), ("divide", 3), ("divide-round", 3), ("modulo", 7)]:
            for pval2 in ([0] if op == "multiply" else [pval]):
                flat_ops.append((op, pval2, [{"db": "c_a"}]))

        for idx, (op, param, args) in enumerate(flat_ops):
            node = {"op": op, "args": args}
            if param is not None:
                node["param"] = param
            rc_m, mpairs, merr = oracle.eval_meryl_ast(node, f"fl_{idx}")
            assert rc_m == 0 and mpairs is not None, f"meryl flat op {node} failed: {merr}"
            m_map = {k: c for k, c in mpairs}
            in_paths = [rk_paths[a["db"]][2 if i % 2 == 0 else 3] for i, a in enumerate(args)]
            out_db = work_dir / f"fl_{idx}.rkdb"
            argv = [str(rustkmer_bin), "merge", "--op", op, "-i", *[str(p) for p in in_paths],
                    "-o", str(out_db), "--format-version", "3", "-q"]
            if param is not None:
                argv += ["--param", str(param)]
            r = subprocess.run(argv, cwd=str(work_dir), capture_output=True, text=True, timeout=60, check=False)
            assert r.returncode == 0, f"merge --op {op} failed: {r.stderr}"
            got = rk_dump_map(out_db, f"fl_{idx}")
            assert got == m_map, f"merge --op {op} param={param} != meryl: got={got} want={m_map}"
            stats["meryl_flat_ops"] += 1

            if param is not None and len(args) == 1:
                out_fdb = work_dir / f"fl_f_{idx}.rkdb"
                expr_txt = f"{op}({param})"
                rf = subprocess.run(
                    [str(rustkmer_bin), "filter", expr_txt, "-i", str(in_paths[0]), "-o", str(out_fdb), "--format-version", "3", "-q"],
                    cwd=str(work_dir), capture_output=True, text=True, timeout=60, check=False,
                )
                assert rf.returncode == 0, f"filter CLI failed: {rf.stderr}"
                assert rk_dump_map(out_fdb, f"fl_f_{idx}") == m_map, f"filter CLI mismatch on {expr_txt}"
                stats["meryl_filter_cli"] += 1

        # 3) Nested compositions via `algebra` text vs nested meryl trees.
        leaf_a = {"db": "c_a"}
        leaf_b = {"db": "c_b"}
        leaf_c = {"db": "c_c"}
        nested_asts = [
            {"op": "subtract", "args": [{"op": "sum", "args": [leaf_a, leaf_b]}, leaf_c]},
            {"op": "subtract", "args": [{"op": "sum", "args": [leaf_a, leaf_b]}, leaf_c], "clamp_min": False},
            {"op": "greater-than", "param": 5, "args": [{"op": "subtract", "args": [leaf_b, leaf_a]}]},
            {"op": "intersect-min", "args": [{"op": "union-min", "args": [leaf_a, leaf_b]}, leaf_c]},
            {"op": "symmetric-difference", "args": [{"op": "union-max", "args": [leaf_a, leaf_b]}, leaf_c]},
            {"op": "at-most", "param": 15, "args": [{"op": "divide-round", "param": 3, "args": [{"op": "sum", "args": [leaf_a, leaf_b, leaf_c]}]}]},
            {"op": "difference", "args": [{"op": "symmetric-difference", "args": [leaf_a, leaf_b, leaf_c]}, {"op": "less-than", "param": 3, "args": [leaf_b]}]},
            {"op": "multiply", "param": 2, "args": [{"op": "intersect-max", "args": [leaf_a, leaf_b, leaf_c]}]},
        ]
        # Add 16 systematic threshold/arith variations for broad nested coverage.
        for t in [0, 2, 6, 14]:
            for u in [1, 3, 5, 9]:
                nested_asts.append({
                    "op": "modulo", "param": u,
                    "args": [{"op": "at-least", "param": t, "args": [
                        {"op": "subtract", "args": [{"op": "sum", "args": [leaf_a, leaf_b]}, leaf_c]}
                    ]}],
                })

        # Use only unclamped ops here; `clamp_min` is not in meryl.
        for ni, ast in enumerate(nested_asts):
            rc_m, npairs, nerr = oracle.eval_meryl_ast(ast, f"nest_{ni}")
            assert rc_m == 0 and npairs is not None, f"meryl nested failed: {nerr} ast={ast}"
            m_map = {k: c for k, c in npairs}
            # Serialize AST to text (db profile names -> rk paths).
            pmap = {nm: str(rk_paths[nm][3 if idx % 2 else 2]) for idx, nm in enumerate(rk_paths)}

            def ser(n: dict) -> str:
                if "db" in n:
                    return f"'{pmap[n['db']]}'"
                if "param" in n:
                    return f"{n['op']}({n['param']}, {ser(n['args'][0])})"
                return f"{n['op']}({', '.join(ser(x) for x in n['args'])})"

            out_db = work_dir / f"nest_{ni}.rkdb"
            r = subprocess.run(
                [str(rustkmer_bin), "algebra", ser(ast), "-o", str(out_db), "--format-version", "3", "-q"],
                cwd=str(work_dir), capture_output=True, text=True, timeout=60, check=False,
            )
            assert r.returncode == 0, f"algebra nested failed ({ser(ast)}): {r.stderr}"
            got = rk_dump_map(out_db, f"nest_{ni}")
            assert got == m_map, f"nested algebra mismatch on ast #{ni}: got={got} want={m_map} ast={ast}"
            stats["meryl_nested_compose"] += 1

        # 4) Three-way agreement: rustkmer == meryl == Jellyfish.
        for pair_group in [["ja", "jb"], ["ja", "jb", "jc"], ["ja", "jc"]]:
            for rk_op, m_opname, jf_flag in [
                ("sum", "union-sum", []),
                ("intersect-min", "intersect-min", ["--min"]),
                ("union-max", "union-max", ["--max"]),
            ]:
                m_node = {"op": m_opname, "args": [{"db": p} for p in pair_group]}
                rc_m, m_pairs, m_err = oracle.eval_meryl_ast(m_node, f"tw_{pair_group}_{rk_op}")
                assert rc_m == 0 and m_pairs is not None, f"meryl 3-way op failed: {m_err}"
                m_map = {k: c for k, c in m_pairs}

                jf_out = work_dir / f"jf3_{rk_op}_{len(pair_group)}.jf"
                argv_jf = [jf_bin, "merge", *jf_flag, "-o", str(jf_out)] + [str(jf_paths[p]) for p in pair_group]
                rjf = subprocess.run(argv_jf, cwd=str(work_dir), capture_output=True, text=True, timeout=60, check=False)
                assert rjf.returncode == 0, f"jellyfish merge {jf_flag} failed: {rjf.stderr}"
                canonical = jf_profiles[pair_group[0]]["canonical"]
                jf_map = jf_dump_map(jf_bin, jf_out, work_dir, canonical)

                # RK: for `sum` test default `merge` (no --op) too; also `merge --op`.
                if rk_op == "sum":
                    out_db = work_dir / f"rk3_sum_{len(pair_group)}.rkdb"
                    rrk = subprocess.run(
                        [str(rustkmer_bin), "merge", "-i", *[str(rk_jf_paths[p]) for p in pair_group],
                         "-o", str(out_db), "--format-version", "3", "-q"],
                        cwd=str(work_dir), capture_output=True, text=True, timeout=60, check=False,
                    )
                    assert rrk.returncode == 0, f"RK default merge 3-way failed: {rrk.stderr}"
                    rk_map = rk_dump_map(out_db, f"rk3_sum_{len(pair_group)}")
                    assert rk_map == m_map == jf_map, f"3-way default sum mismatch: rk={rk_map} m={m_map} jf={jf_map}"

                out_db2 = work_dir / f"rk3_{rk_op}_{len(pair_group)}.rkdb"
                rrk2 = subprocess.run(
                    [str(rustkmer_bin), "merge", "--op", rk_op, "-i", *[str(rk_jf_paths[p]) for p in pair_group],
                     "-o", str(out_db2), "--format-version", "3", "-q"],
                    cwd=str(work_dir), capture_output=True, text=True, timeout=60, check=False,
                )
                assert rrk2.returncode == 0, f"RK merge --op {rk_op} failed: {rrk2.stderr}"
                rk_map2 = rk_dump_map(out_db2, f"rk3_{rk_op}_{len(pair_group)}")
                assert rk_map2 == m_map == jf_map, (
                    f"3-way {rk_op} mismatch on {pair_group}: rk={rk_map2} m={m_map} jf={jf_map}"
                )
                stats["three_way_jf_meryl"] += 1

        # Non-canonical JF default merge vs RK default merge.
        for pair_group in [["jf_a", "jf_b"]]:
            jf_out = work_dir / "jf_fwd_sum.jf"
            subprocess.run([jf_bin, "merge", "-o", str(jf_out), *[str(jf_paths[p]) for p in pair_group]],
                           cwd=str(work_dir), check=True, capture_output=True, timeout=60)
            jf_map_f = jf_dump_map(jf_bin, jf_out, work_dir, False)
            out_db = work_dir / "rk_fwd_sum_jf.rkdb"
            subprocess.run(
                [str(rustkmer_bin), "merge", "-i", *[str(rk_jf_paths[p]) for p in pair_group], "-o", str(out_db), "--format-version", "3", "-q"],
                cwd=str(work_dir), check=True, capture_output=True, timeout=60,
            )
            rk_map_f = rk_dump_map(out_db, "rk_fwd_sum_jf")
            assert rk_map_f == jf_map_f, f"noncanonical JF sum vs RK default merge mismatch: {rk_map_f} != {jf_map_f}"
            stats["default_merge_vs_jf"] += 1

        # 5) JF threshold post-filter `-L` / `-U` vs `algebra` pipe filters on sum.
        for lo, hi in [(5, None), (None, 6), (3, 10), (1, 1)]:
            pair_group = ["ja", "jb"]
            jf_out = work_dir / f"jf_lu_{lo}_{hi}.jf"
            argv_jf = [jf_bin, "merge", "-o", str(jf_out)]
            if lo is not None:
                argv_jf += ["-L", str(lo)]
            if hi is not None:
                argv_jf += ["-U", str(hi)]
            argv_jf += [str(jf_paths[p]) for p in pair_group]
            rjf = subprocess.run(argv_jf, cwd=str(work_dir), capture_output=True, text=True, timeout=60, check=False)
            assert rjf.returncode == 0, f"jf -L/-U failed: {rjf.stderr}"
            jf_map = jf_dump_map(jf_bin, jf_out, work_dir, True)

            parts = [f"'{rk_jf_paths[p]}'" for p in pair_group]
            expr = f"sum({', '.join(parts)})"
            if lo is not None:
                expr += f" | at-least({lo})"
            if hi is not None:
                expr += f" | at-most({hi})"
            out_db = work_dir / f"rk_lu_{lo}_{hi}.rkdb"
            r = subprocess.run(
                [str(rustkmer_bin), "algebra", expr, "-o", str(out_db), "--format-version", "3", "-q"],
                cwd=str(work_dir), capture_output=True, text=True, timeout=60, check=False,
            )
            assert r.returncode == 0, f"algebra -L/-U equivalent failed: {r.stderr}"
            got = rk_dump_map(out_db, f"lu_{lo}_{hi}")
            assert got == jf_map, f"JF -L/-U mismatch lo={lo} hi={hi}: got={got} jf={jf_map}"
            stats["jf_threshold_filter"] += 1

        # 6) JF merge -j vs similarity metrics.
        for a_nm, b_nm in [("ja", "jb"), ("ja", "jc"), ("jb", "jc")]:
            jf_sim_file = work_dir / f"jf_sim_{a_nm}_{b_nm}.txt"
            rjf = subprocess.run(
                [jf_bin, "merge", "-j", "-o", str(jf_sim_file), str(jf_paths[a_nm]), str(jf_paths[b_nm])],
                cwd=str(work_dir), capture_output=True, text=True, timeout=60, check=False,
            )
            assert rjf.returncode == 0, f"jf merge -j failed: {rjf.stderr}"
            jf_lines = {}
            for line in jf_sim_file.read_text(encoding="utf-8").splitlines():
                ps = line.split()
                if len(ps) == 2:
                    jf_lines[ps[0]] = float(ps[1])
            for metric, jf_key in [("jaccard", "Jaccard"), ("weighted-jaccard", "wJaccard")]:
                expr = f"similarity({metric}, '{rk_jf_paths[a_nm]}', '{rk_jf_paths[b_nm]}')"
                json_out = work_dir / f"sim_{metric}_{a_nm}_{b_nm}.json"
                r = subprocess.run(
                    [str(rustkmer_bin), "algebra", expr, "--json", str(json_out), "-q"],
                    cwd=str(work_dir), capture_output=True, text=True, timeout=60, check=False,
                )
                assert r.returncode == 0, f"algebra similarity failed: {r.stderr}"
                jd = json.loads(json_out.read_text(encoding="utf-8"))
                rk_val = float(jd["num"]) / float(jd["den"])
                assert abs(rk_val - jf_lines[jf_key]) <= 1e-5, (
                    f"{metric} mismatch vs JF merge -j on {a_nm},{b_nm}: rk={rk_val} jf={jf_lines[jf_key]}"
                )
                stats["jf_similarity"] += 1

        # 7) End-to-end FASTQ -> independent count -> independent merge.
        rng_state = 1234567

        def next_dna(length: int) -> str:
            nonlocal rng_state
            bases = "ACGT"
            s = []
            for _ in range(length):
                rng_state = (rng_state * 6364136223846793005 + 1442695040888963407) & ((1 << 64) - 1)
                s.append(bases[(rng_state >> 33) & 3])
            return "".join(s)

        pool_reads = [next_dna(31) for _ in range(2500)]
        e2e_maps_rk = []
        e2e_maps_jf = []
        for fi in range(3):
            fq = work_dir / f"e2e_{fi}.fq"
            lines = []
            for ridx in range(600):
                seq = pool_reads[(ridx * 7 + fi * 13) % len(pool_reads)]
                lines.append(f"@r{ridx}\n{seq}\n+\n{'I' * 31}\n")
            fq.write_text("".join(lines), encoding="utf-8")
            jf_c = work_dir / f"e2e_{fi}.jf"
            subprocess.run([jf_bin, "count", "-m", "31", "-s", "100000", "-C", "-o", str(jf_c), str(fq)],
                           cwd=str(work_dir), check=True, capture_output=True, timeout=60)
            rk_c = work_dir / f"e2e_{fi}.rkdb"
            subprocess.run([str(rustkmer_bin), "count", "-k", "31", "-C", "-i", str(fq), "-o", str(rk_c), "--format-version", "3", "-q"],
                           cwd=str(work_dir), check=True, capture_output=True, timeout=60)
            e2e_maps_jf.append(jf_c)
            e2e_maps_rk.append(rk_c)

        jf_em = work_dir / "e2e_jf_merge.jf"
        subprocess.run([jf_bin, "merge", "-o", str(jf_em), *[str(p) for p in e2e_maps_jf]],
                       cwd=str(work_dir), check=True, capture_output=True, timeout=60)
        jf_emap = jf_dump_map(jf_bin, jf_em, work_dir, True)

        rk_em = work_dir / "e2e_rk_merge.rkdb"
        r = subprocess.run(
            [str(rustkmer_bin), "merge", "-i", *[str(p) for p in e2e_maps_rk], "-o", str(rk_em), "--format-version", "3", "-q"],
            cwd=str(work_dir), capture_output=True, text=True, timeout=60, check=False,
        )
        assert r.returncode == 0, f"e2e default merge failed: {r.stderr}"
        rk_emap = rk_dump_map(rk_em, "e2e_rk_merge")
        assert rk_emap == jf_emap and len(rk_emap) > 500, (
            f"FASTQ e2e merge mismatch: sizes {len(rk_emap)} vs {len(jf_emap)}"
        )
        stats["fastq_e2e"] += 1

        report = {
            "ok": True,
            "elapsed_s": round(time.time() - t0, 3),
            "meryl_version": oracle.version_text,
            "jf_version": subprocess.run([jf_bin, "--version"], capture_output=True, text=True, timeout=15).stdout.strip(),
            "rustkmer_binary_sha256": g21a.sha256_file(rustkmer_bin),
            "meryl_binary_sha256": oracle.binary_sha256,
            "counts": stats,
            "total_comparisons": sum(stats.values()),
        }
        return report
    finally:
        if own_tmp:
            shutil.rmtree(work_dir, ignore_errors=True)


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description="Phase 21c real meryl/JF merge differential gate")
    ap.add_argument("--rustkmer-bin", type=Path, default=REPO_ROOT / "target" / "release" / "rustkmer")
    ap.add_argument("--meryl-bin", default=None)
    ap.add_argument("--jf-bin", default=None)
    ap.add_argument("--work-dir", type=Path, default=None)
    ap.add_argument("--out-json", type=Path, default=None)
    args = ap.parse_args(argv)

    meryl = resolve_bin(args.meryl_bin, "MERYL_BIN", ["meryl", "/tmp/p19-competitors/bin/meryl"])
    jf = resolve_bin(args.jf_bin, "JF_BIN", ["jellyfish", "/home/forrest/.local/bin/jellyfish"])
    if not meryl or not jf:
        print(f"error: meryl ({meryl}) or jellyfish ({jf}) binary not found", file=sys.stderr)
        return 2

    rep = run_meryl_jf_gate(args.rustkmer_bin, meryl, jf, args.work_dir)
    if args.out_json is not None:
        args.out_json.parent.mkdir(parents=True, exist_ok=True)
        args.out_json.write_text(json.dumps(rep, indent=2) + "\n", encoding="utf-8")
    print(
        f"P21C_MERYL_JF_GATE_PASS: {rep['total_comparisons']} differential comparisons all matched "
        f"(meryl={rep['meryl_version']}, jf={rep['jf_version']}, counts={rep['counts']}, "
        f"elapsed={rep['elapsed_s']}s)"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
