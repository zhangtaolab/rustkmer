#!/usr/bin/env python3
"""Phase 21b random AST differential gate against an independent Python oracle.

Generates random nested set-algebra ASTs (boundary counts 1, 2, 255, 256, 65535, 65536,
2^32-1, 5e9 and u64 near-overflow values; v2/v3 input mixtures; k and canonical
mismatches; unary parameter and clamp-min variations) and executes them through the
REAL `rustkmer` CLI binary using three entry points (`algebra`, `merge --op`, `filter`),
comparing output keys/counts and exit codes byte-exactly against the Python reference
evaluator `eval_spec_ast` in `scripts/bench/p21a_meryl_golden.py`.

Stdlib-only (Python >= 3.11). Input v3 databases are written by the clean-room Python
writer `write_python_v3` extracted by AST from `pyo3/tests/test_v3_database_reader.py`
(without importing pytest/pyrustkmer) and self-verified via `rustkmer dump`.

Example:
    cargo +1.101.0 build --release --offline --locked --bin rustkmer
    python3 scripts/bench/p21b_random_ast_oracle.py --count 1200 --seed 20261228 \
        --rustkmer-bin target/release/rustkmer --json-out /tmp/p21b_oracle_report.json
"""

from __future__ import annotations

import argparse
import ast
import json
from pathlib import Path
import random
import subprocess
import sys
import tempfile
import time

REPO_ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO_ROOT / "scripts" / "bench"))

import p21a_meryl_golden as ref  # noqa: E402

MAX_U64 = (1 << 64) - 1
MAX_U32 = (1 << 32) - 1

SET_NAMES = [
    "sum",
    "union",
    "union-min",
    "union-max",
    "intersect",
    "intersect-min",
    "intersect-max",
    "intersect-sum",
    "difference",
    "subtract",
    "symmetric-difference",
    "union-sum",
]
UNARY_NAMES = [
    "less-than",
    "greater-than",
    "equal-to",
    "not-equal-to",
    "at-least",
    "at-most",
    "increase",
    "decrease",
    "multiply",
    "divide",
    "divide-round",
    "modulo",
]


def load_clean_v3_writer():
    src_path = REPO_ROOT / "pyo3" / "tests" / "test_v3_database_reader.py"
    src = src_path.read_text(encoding="utf-8")
    tree = ast.parse(src)
    keep = [
        n
        for n in tree.body
        if isinstance(n, ast.FunctionDef) and n.name in ("_fnv1a64", "write_python_v3")
    ]
    assert len(keep) == 2, f"expected 2 helper functions in {src_path}, got {len(keep)}"
    mod = ast.Module(body=keep, type_ignores=[])
    ns: dict = {}
    import pathlib
    import struct

    ns["pathlib"] = pathlib
    ns["struct"] = struct
    exec(compile(ast.fix_missing_locations(mod), str(src_path), "exec"), ns)  # noqa: S102
    return ns["write_python_v3"]


def dna_to_u128(seq: str) -> int:
    val = 0
    for ch in seq:
        v = {"A": 0, "C": 1, "G": 2, "T": 3}[ch]
        val = (val << 2) | v
    return val


def revcomp(seq: str) -> str:
    tbl = str.maketrans("ACGT", "TGCA")
    return seq.translate(tbl)[::-1]


def canon(seq: str, canonical: bool) -> str:
    if not canonical:
        return seq
    rc = revcomp(seq)
    return seq if seq <= rc else rc


def parse_dump(text: str) -> dict[str, int]:
    out: dict[str, int] = {}
    for line in text.splitlines():
        if not line or line.startswith("#"):
            continue
        parts = line.split()
        if len(parts) != 2:
            raise ValueError(f"unexpected dump line: {line!r}")
        k, c = parts[0], int(parts[1])
        if c < 1:
            raise ValueError(f"dump contains non-positive count {line!r}")
        if k in out:
            raise ValueError(f"dump contains duplicate key {k}")
        out[k] = c
    return out


class RkRunner:
    def __init__(self, binary: Path, work_dir: Path):
        self.binary = binary.resolve()
        self.work_dir = work_dir
        self.calls = 0

    def run(self, args: list[str], timeout: int = 60) -> subprocess.CompletedProcess:
        self.calls += 1
        return subprocess.run(
            [str(self.binary), *args],
            cwd=str(self.work_dir),
            capture_output=True,
            text=True,
            timeout=timeout,
            check=False,
        )

    def write_input_db(
        self,
        name: str,
        k: int,
        canonical: bool,
        counts: dict[str, int],
        fmt: int,
        writer,
    ) -> Path:
        clean = {kmer: c for kmer, c in counts.items() if c >= 1}
        assert sum(clean.values()) <= MAX_U64, "profile total_observations exceeds u64"
        v3_path = self.work_dir / f"{name}_v3.rkdb"
        pairs = [(dna_to_u128(kmer), c) for kmer, c in sorted(clean.items())]
        writer(v3_path, pairs, k, canonical)
        # Self-verify the clean-room writer produced exact RKDB content readable by RK.
        dump_txt = self.work_dir / f"{name}_v3.dump.txt"
        p = self.run(["dump", str(v3_path), "-o", str(dump_txt)])
        assert p.returncode == 0, f"failed to dump clean-room v3 {name}: {p.stderr}"
        got = parse_dump(dump_txt.read_text(encoding="utf-8"))
        assert got == clean, f"clean-room v3 readback mismatch for {name}: {got} != {clean}"

        if fmt == 3:
            return v3_path
        assert all(c <= MAX_U32 for c in clean.values())
        v2_path = self.work_dir / f"{name}_v2.rkdb"
        p2 = self.run(["convert", "-i", str(v3_path), "-o", str(v2_path), "--format-version", "2"])
        assert p2.returncode == 0, f"convert to v2 failed for {name}: {p2.stderr}"
        dump2 = self.work_dir / f"{name}_v2.dump.txt"
        p3 = self.run(["dump", str(v2_path), "-o", str(dump2)])
        assert p3.returncode == 0
        assert parse_dump(dump2.read_text(encoding="utf-8")) == clean
        return v2_path

    def read_db_map(self, path: Path, tag: str) -> dict[str, int]:
        dump_txt = self.work_dir / f"out_{tag}.dump.txt"
        p = self.run(["dump", str(path), "-o", str(dump_txt)])
        if p.returncode != 0:
            raise AssertionError(f"dump of {path} failed rc={p.returncode}: {p.stderr}")
        return parse_dump(dump_txt.read_text(encoding="utf-8"))


def sq_literal(raw: str) -> str:
    assert "'" not in raw, f"path contains single quote: {raw}"
    return "'" + raw + "'"


def to_text_expr(node: dict, path_map: dict[str, str], rng: random.Random) -> str:
    if "db" in node:
        return sq_literal(path_map[node["db"]])
    if "count" in node:
        return f"count({sq_literal(node['count'])})"
    op = node["op"]
    args = node.get("args", [])
    if op in ("less-than", "greater-than", "equal-to", "not-equal-to", "at-least", "at-most",
              "increase", "decrease", "multiply", "divide", "divide-round", "modulo"):
        param = node["param"]
        if len(args) == 1 and rng.random() < 0.35:
            return f"{to_text_expr(args[0], path_map, rng)} | {op}({param})"
        inner = ", ".join(to_text_expr(a, path_map, rng) for a in args)
        return f"{op}({param}, {inner})" if args else f"{op}({param})"
    # N-ary set op (randomly use pipe sugar when non-empty).
    if args and rng.random() < 0.25:
        first = to_text_expr(args[0], path_map, rng)
        rest = [to_text_expr(a, path_map, rng) for a in args[1:]]
        if rest:
            return f"{first} | {op}({', '.join(rest)})"
        return f"{first} | {op}()"
    inner = ", ".join(to_text_expr(a, path_map, rng) for a in args)
    return f"{op}({inner})"


def strip_clamp_min(node: dict) -> dict:
    if "db" in node or "count" in node:
        return dict(node)
    out = {k: v for k, v in node.items() if k != "clamp_min"}
    out["args"] = [strip_clamp_min(a) for a in node.get("args", [])]
    return out


def remap_ast_paths(node: dict, path_map: dict[str, str]) -> dict:
    if "db" in node:
        return {"db": path_map[node["db"]]}
    if "count" in node:
        return {"count": node["count"]}
    out = {"op": node["op"]}
    if "param" in node:
        out["param"] = node["param"]
    if "clamp_min" in node:
        out["clamp_min"] = node["clamp_min"]
    out["args"] = [remap_ast_paths(a, path_map) for a in node.get("args", [])]
    return out


def gen_random_ast(rng: random.Random, pool_names: list[str], max_depth: int, depth: int = 1) -> dict:
    if depth >= max_depth or rng.random() < 0.28:
        return {"db": rng.choice(pool_names)}
    if rng.random() < 0.52:
        op = rng.choice(UNARY_NAMES)
        param_choices = [0, 1, 2, 3, 4, 5, 10, 255, 256, 65535, 65536, 70000, MAX_U32, MAX_U32 + 1]
        param = rng.choice(param_choices)
        if op in ("divide", "divide-round", "modulo") and param == 0:
            param = rng.choice([1, 2, 3, 4, 8, 17])
        node = {"op": op, "param": param, "args": [gen_random_ast(rng, pool_names, max_depth, depth + 1)]}
        if op == "decrease" and rng.random() < 0.25:
            node["clamp_min"] = True
        return node
    op = rng.choice(SET_NAMES)
    n = rng.choice([1, 2, 2, 3, 3, 4])
    node = {"op": op, "args": [gen_random_ast(rng, pool_names, max_depth, depth + 1) for _ in range(n)]}
    if op == "subtract" and rng.random() < 0.25:
        node["clamp_min"] = True
    return node


def run_oracle(rk_bin: Path, count: int, seed: int, work_dir: Path | None = None) -> dict:
    writer = load_clean_v3_writer()
    own_tmp = None
    if work_dir is None:
        own_tmp = tempfile.mkdtemp(prefix="p21b_oracle_")
        work_dir = Path(own_tmp)
    work_dir.mkdir(parents=True, exist_ok=True)
    rk = RkRunner(rk_bin, work_dir)
    rng = random.Random(seed)
    start = time.time()

    # Build three profile groups: (k=7, canonical=True), (k=7, canonical=False), (k=11, canonical=True).
    group_specs = [
        ("g7c", 7, True),
        ("g7nc", 7, False),
        ("g11c", 11, True),
    ]
    boundary_counts = [1, 2, 3, 5, 255, 256, 65535, 65536, 70000, 2_147_483_648, MAX_U32]

    groups: dict[str, dict] = {}
    global_profiles_for_ref: dict[str, dict] = {}

    for gname, k, canonical in group_specs:
        alphabet = "ACGT"
        cand: list[str] = []
        seen: set[str] = set()
        while len(cand) < 360:
            s = "".join(rng.choice(alphabet) for _ in range(k))
            c = canon(s, canonical)
            if c not in seen:
                seen.add(c)
                cand.append(c)
        names = []
        for pi, size in enumerate([0, 3, 18, 45, 90, 140, 60, 25, 110, 35]):
            chosen = rng.sample(cand, size)
            counts = {km: rng.choice(boundary_counts) for km in chosen}
            fmt = 3 if (pi % 2 == 1) else 2
            pname = f"{gname}_p{pi}"
            rpath = rk.write_input_db(pname, k, canonical, counts, fmt, writer)
            # Include a pure-name entry in global profiles (for eval_spec_ast) and path mapping.
            global_profiles_for_ref[pname] = {"k": k, "canonical": canonical, "counts": counts}
            groups.setdefault(gname, {})[pname] = {
                "fmt": fmt,
                "k": k,
                "canonical": canonical,
                "path": str(rpath),
            }
            names.append(pname)
        groups[gname]["_names"] = names
        groups[gname]["_meta"] = (k, canonical)

    # Create a special u64 profile (5e9 counts, v3 only) for u64-exact sum/multiply cases.
    # Deterministic k=7 canonical-compatible u64 keys:
    u64_keys = ["AAAAAAA", "AAAAAAC", "AAAAAAG", "AAAAAAT", "AAAAACA", "AAAAACC"]
    prof_u64_a = {u64_keys[i]: 5_000_000_000 + i * 1_000_000 for i in range(len(u64_keys))}
    prof_u64_b = {u64_keys[i]: MAX_U32 + 12345 for i in range(len(u64_keys))}
    for nm, pc in [("u64_a", prof_u64_a), ("u64_b", prof_u64_b)]:
        p = rk.write_input_db(nm, 7, True, pc, 3, writer)
        groups.setdefault("g_u64", {})[nm] = {"fmt": 3, "k": 7, "canonical": True, "path": str(p)}
        global_profiles_for_ref[nm] = {"k": 7, "canonical": True, "counts": pc}
    groups["g_u64"]["_names"] = ["u64_a", "u64_b"]
    groups["g_u64"]["_meta"] = (7, True)

    path_map: dict[str, str] = {}
    for gname, info in groups.items():
        if gname.startswith("_"):
            continue
        for pname, meta in info.items():
            if pname.startswith("_"):
                continue
            path_map[pname] = meta["path"]

    missing_pname = "__definitely_missing_profile__"
    path_map[missing_pname] = str(work_dir / "missing_file_that_does_not_exist.rkdb")

    ok_cases = 0
    err_cases = 0
    entry_counts = {"algebra": 0, "merge": 0, "filter": 0}

    for idx in range(count):
        # Choose pool group: mostly same k/canonical group, sometimes inject mismatch.
        primary = rng.choice(["g7c", "g7nc", "g_u64"])
        pool_names = groups[primary]["_names"]
        expr = gen_random_ast(rng, pool_names, max_depth=5)
        fmt_out = rng.choice([2, 3])
        expected = ref.eval_spec_ast(expr, global_profiles_for_ref)

        entry = rng.choices(["algebra", "merge", "filter"], weights=[0.68, 0.2, 0.12])[0]

        # SPEC §7.2 text grammar does not carry clamp_min; strip it for text-entry expressions
        # (clamp_min is covered via `merge --op --clamp-min` and Rust JSON AST tests).
        if entry == "algebra":
            expr = strip_clamp_min(expr)
            expected = ref.eval_spec_ast(expr, global_profiles_for_ref)

        if entry == "filter":
            # Convert expr to a filter pipeline over one chosen DB from primary pool.
            base_pname = rng.choice(pool_names)
            base_expr = {"db": base_pname}
            # Build 1..3 unary stages applied to base_pname.
            stages = []
            cur = base_expr
            for _ in range(rng.choice([1, 1, 2, 3])):
                uop = rng.choice(UNARY_NAMES)
                p = rng.choice([0, 1, 2, 3, 5, 10, 256, 65536])
                if uop in ("divide", "divide-round", "modulo"):
                    p = max(1, p)
                st = {"op": uop, "param": p, "args": [cur]}
                stages.append(f"{uop}({p})")
                cur = st
            expr = cur
            expected = ref.eval_spec_ast(expr, global_profiles_for_ref)
            expr_arg = " | ".join(stages)
            out_path = work_dir / f"out_{idx}.rkdb"
            argv = [
                "filter", expr_arg, "-i", path_map[base_pname], "-o", str(out_path),
                "--format-version", str(fmt_out),
            ]
            entry_counts["filter"] += 1
        elif entry == "merge":
            # Flatten a single operator call: either N-ary over 1..4 DBs or unary over 1 DB.
            if rng.random() < 0.6:
                op = rng.choice(SET_NAMES)
                n = rng.choice([1, 2, 3, 4])
                arg_nodes = [{"db": p} for p in rng.choices(pool_names, k=n)]
                expr = {"op": op, "args": arg_nodes}
                argv = ["merge", "--op", op, "-i"] + [path_map[n["db"]] for n in arg_nodes]
                if op == "subtract" and rng.random() < 0.25:
                    expr["clamp_min"] = True
                    argv.append("--clamp-min")
            else:
                op = rng.choice(UNARY_NAMES)
                base_pname = rng.choice(pool_names)
                p = rng.choice([0, 1, 2, 5, 17, 256, 65535, 65536, MAX_U32])
                if op in ("divide", "divide-round", "modulo"):
                    p = max(1, p)
                expr = {"op": op, "param": p, "args": [{"db": base_pname}]}
                argv = [
                    "merge", "--op", op, "-i", path_map[base_pname], "--param", str(p),
                ]
                if op == "decrease" and rng.random() < 0.2:
                    expr["clamp_min"] = True
                    argv.append("--clamp-min")
            expected = ref.eval_spec_ast(expr, global_profiles_for_ref)
            out_path = work_dir / f"out_{idx}.rkdb"
            argv += ["-o", str(out_path), "--format-version", str(fmt_out)]
            entry_counts["merge"] += 1
        else:
            # Occasionally inject incompatibility or usage errors to test CLI exit codes too.
            if idx % 20 == 7:
                mode = (idx // 20) % 4
                if mode == 0:
                    # k mismatch (g7c k=7 vs g11c k=11)
                    expr = {"op": "sum", "args": [{"db": "g7c_p2"}, {"db": "g11c_p2"}]}
                elif mode == 1:
                    # canonical mismatch (g7c vs g7nc)
                    expr = {"op": "sum", "args": [{"db": "g7c_p2"}, {"db": "g7nc_p2"}]}
                elif mode == 2:
                    # missing file (Stage 2 rc=4)
                    expr = {"op": "sum", "args": [{"db": pool_names[0]}, {"db": missing_pname}]}
                else:
                    # divide by zero nested below sum (Stage 1 rc=2 beats Stage 2/3)
                    expr = {
                        "op": "divide", "param": 0,
                        "args": [{"op": "sum", "args": [{"db": pool_names[0]}, {"db": missing_pname}]}],
                    }
                expected = ref.eval_spec_ast(expr, global_profiles_for_ref)
            out_path = work_dir / f"out_{idx}.rkdb"
            expr_txt = to_text_expr(expr, path_map, rng)
            argv = ["algebra", expr_txt, "-o", str(out_path), "--format-version", str(fmt_out)]
            entry_counts["algebra"] += 1

        # Apply SPEC §9 / format width gate to expected result on successful trees:
        expected_final = expected
        if expected["status"] == "ok":
            if fmt_out == 2 and any(c > MAX_U32 for _, c in expected["output"]):
                expected_final = {
                    "status": "error",
                    "exit_code": 5,
                    "error_code": "OVERFLOW",
                }
            elif fmt_out == 3 and sum(c for _, c in expected["output"]) > MAX_U64:
                # RKDB v3 header total_observations is u64; exceeding it fails rc=5 atomically.
                expected_final = {
                    "status": "error",
                    "exit_code": 5,
                    "error_code": "OVERFLOW",
                }

        p = rk.run(argv, timeout=90)
        tag = f"{idx:05d}"
        if expected_final["status"] == "error":
            want_rc = expected_final["exit_code"]
            want_ec = expected_final["error_code"]
            if p.returncode != want_rc:
                raise AssertionError(
                    f"case {tag} ({entry}) expected rc={want_rc} got rc={p.returncode}\n"
                    f"argv={argv}\nast={json.dumps(expr)}\nstdout={p.stdout[-500:]}\nstderr={p.stderr[-800:]}"
                )
            if want_ec not in p.stderr:
                raise AssertionError(
                    f"case {tag} ({entry}) expected error_code {want_ec} in stderr:\n{p.stderr[-800:]}"
                )
            if out_path.exists():
                raise AssertionError(f"case {tag} error exit left partial output file {out_path}")
            err_cases += 1
        else:
            if p.returncode != 0:
                raise AssertionError(
                    f"case {tag} ({entry}) expected rc=0 got rc={p.returncode}\n"
                    f"argv={argv}\nast={json.dumps(expr)}\nstderr={p.stderr[-800:]}"
                )
            got_map = rk.read_db_map(out_path, tag)
            want_map = {k: c for k, c in expected_final["output"]}
            if got_map != want_map:
                raise AssertionError(
                    f"case {tag} ({entry}) output mismatch\nargv={argv}\n"
                    f"ast={json.dumps(expr)}\ngot={got_map}\nwant={want_map}"
                )
            ok_cases += 1
            # Clean up output to keep disk footprint tiny across thousands of runs.
            out_path.unlink()

    elapsed = time.time() - start
    report = {
        "ok": True,
        "seed": seed,
        "requested_count": count,
        "ok_cases": ok_cases,
        "err_cases": err_cases,
        "entry_counts": entry_counts,
        "total_cli_invocations": rk.calls,
        "elapsed_s": round(elapsed, 3),
        "rk_binary": str(rk.binary),
    }
    if own_tmp is not None:
        import shutil

        shutil.rmtree(own_tmp, ignore_errors=True)
    return report


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description="Phase 21b Python-oracle CLI random AST differential gate")
    ap.add_argument("--rustkmer-bin", type=Path, default=REPO_ROOT / "target" / "release" / "rustkmer")
    ap.add_argument("--count", type=int, default=1200)
    ap.add_argument("--seed", type=int, default=20261228)
    ap.add_argument("--work-dir", type=Path, default=None)
    ap.add_argument("--json-out", type=Path, default=None)
    args = ap.parse_args(argv)

    if not args.rustkmer_bin.exists():
        print(f"error: rustkmer binary not found at {args.rustkmer_bin}", file=sys.stderr)
        return 2

    import shutil
    import tempfile

    cleanup_dir = None
    work_dir = args.work_dir
    if work_dir is None:
        work_dir = Path(tempfile.mkdtemp(prefix="p21b_oracle_"))
        cleanup_dir = work_dir
    try:
        report = run_oracle(args.rustkmer_bin, args.count, args.seed, work_dir)
    finally:
        if cleanup_dir is not None:
            shutil.rmtree(cleanup_dir, ignore_errors=True)
    if args.json_out is not None:
        args.json_out.parent.mkdir(parents=True, exist_ok=True)
        args.json_out.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(
        f"P21B_PYTHON_ORACLE_PASS: {report['ok_cases']} ok + {report['err_cases']} expected-error "
        f"= {report['requested_count']} ASTs matched Python SPEC oracle via real CLI "
        f"(entries={report['entry_counts']}, total CLI calls={report['total_cli_invocations']}, "
        f"elapsed={report['elapsed_s']}s, seed={report['seed']})"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
