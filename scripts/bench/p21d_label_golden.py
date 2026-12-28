#!/usr/bin/env python3
"""Phase 21d frozen label-bitset golden generator and SPEC reference evaluators.

Pure Python stdlib only (no external meryl/JF needed). Implements SPEC §11 of
`docs/algebra-semantics-spec.md` with two independent evaluators that are cross-checked
on every `--generate` / `--check` invocation:

1. `eval_label_ast` — production-shaped LSB-first integer bitmask reference evaluator
   (three stages: static AST -> leaf k/canonical compatibility -> label-stream eval).
2. `brute_force_label_sets` — independent brute-force oracle operating on Python `set`
   objects of sample indices (`{0, 3, ...}`) instead of bitmasks.

Usage:
    python3 scripts/bench/p21d_label_golden.py --generate
    python3 scripts/bench/p21d_label_golden.py --check
"""
from __future__ import annotations

import argparse
import json
import random
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
if str(REPO_ROOT) not in sys.path:
    sys.path.insert(0, str(REPO_ROOT))

from scripts.bench.p21a_meryl_golden import (  # noqa: E402
    COMPARISON_OPS,
    SET_OPS,
    U64_MAX,
    validate_spec_ast,
)

DEFAULT_OUT = REPO_ROOT / "tests" / "fixtures" / "algebra" / "p21d_label_golden.json"

LABEL_NARY_NAMES = ("label-and", "label-or", "label-xor")
LABEL_NAMES = LABEL_NARY_NAMES + ("label-not", "popcount")
MAX_LABEL_SAMPLES = 256


def _err(code: int, name: str) -> dict:
    return {"status": "error", "exit_code": code, "error_code": name}


def contains_label_op(node: dict) -> bool:
    stack = [node]
    while stack:
        n = stack.pop()
        op = n.get("op")
        if isinstance(op, str) and op in LABEL_NAMES:
            return True
        args = n.get("args")
        if isinstance(args, list):
            stack.extend(args)
    return False


def validate_label_ast(node: dict, depth: int = 1) -> dict | None:
    """Stage 1 static AST validation (no input files read). Returns error dict or None."""
    if not isinstance(node, dict):
        return _err(2, "USAGE_ERROR")
    if depth > 128:
        return _err(2, "USAGE_ERROR")

    # Fast path: subtree contains no label operators -> delegate 1:1 to frozen 21a validator.
    if not contains_label_op(node):
        return validate_spec_ast(node, depth)

    # Node is at or above a label operator: validate current node shape strictly, then recurse in pre-order.
    keys = set(node.keys())
    is_leaf_db = "db" in node and len(keys) == 1 and isinstance(node["db"], str)
    is_leaf_count = "count" in node and len(keys) == 1 and isinstance(node["count"], str)
    if is_leaf_db or is_leaf_count:
        return None
    if "op" not in node or not isinstance(node["op"], str):
        return _err(2, "USAGE_ERROR")
    op = node["op"]
    args = node.get("args")
    if not isinstance(args, list):
        return _err(2, "USAGE_ERROR")

    if op in LABEL_NARY_NAMES:
        if keys - {"op", "args"} or not (1 <= len(args) <= 256):
            return _err(2, "USAGE_ERROR")
    elif op == "label-not":
        if keys != {"op", "args"} or len(args) != 1:
            return _err(2, "USAGE_ERROR")
    elif op == "popcount":
        if keys != {"op", "param", "args"} or len(args) != 1:
            return _err(2, "USAGE_ERROR")
        p = node["param"]
        if isinstance(p, bool) or not isinstance(p, int) or p < 0 or p > U64_MAX:
            return _err(2, "USAGE_ERROR")
    elif op in SET_OPS:
        allowed = {"op", "args", "clamp_min"} if op == "subtract" else {"op", "args"}
        if keys - allowed or not (1 <= len(args) <= 256):
            return _err(2, "USAGE_ERROR")
        if "clamp_min" in node and not isinstance(node["clamp_min"], bool):
            return _err(2, "USAGE_ERROR")
    elif op in COMPARISON_OPS or op in ("increase", "decrease", "multiply", "divide", "divide-round", "modulo"):
        allowed = {"op", "param", "args", "clamp_min"} if op == "decrease" else {"op", "param", "args"}
        if keys - allowed or len(args) != 1:
            return _err(2, "USAGE_ERROR")
        p = node.get("param")
        if isinstance(p, bool) or not isinstance(p, int) or p < 0 or p > U64_MAX:
            return _err(2, "USAGE_ERROR")
        if op in ("divide", "divide-round", "modulo") and p == 0:
            return _err(2, "USAGE_ERROR")
        if "clamp_min" in node and not isinstance(node["clamp_min"], bool):
            return _err(2, "USAGE_ERROR")
    else:
        return _err(2, "USAGE_ERROR")

    for child in args:
        err = validate_label_ast(child, depth + 1)
        if err is not None:
            return err
    return None


def leaf_lid(node: dict) -> str:
    if "db" in node:
        return f"db:{node['db']}"
    return f"count:{node['count']}"


def root_sample_lids(ast: dict) -> list[str]:
    """Pre-order first-appearance deduplicated leaf IDs (`db:<ref>` / `count:<ref>`)."""
    seen: set[str] = set()
    out: list[str] = []
    stack = [ast]
    while stack:
        n = stack.pop()
        if "db" in n or "count" in n:
            lid = leaf_lid(n)
            if lid not in seen:
                seen.add(lid)
                out.append(lid)
        else:
            for child in reversed(n.get("args", [])):
                stack.append(child)
    return out


def label_hex_encode(label_int: int, n_samples: int) -> str:
    byte_len = (n_samples + 7) // 8
    raw = label_int.to_bytes(max(8, byte_len), "little")[:byte_len]
    # Unused high bits in final byte must be zero.
    rem = n_samples % 8
    if rem != 0 and (raw[-1] >> rem) != 0:
        raise AssertionError(f"non-zero unused high bits in label {label_int:#x} for n={n_samples}")
    return "0x" + raw.hex()


def _plain_node_count_map(node: dict, child_maps: list[dict]) -> dict:
    """Direct SPEC §4 formula implementation (cross-checked against frozen 21a oracle on all 303 cases)."""
    op = node["op"]
    if op in SET_OPS:
        clamp = bool(node.get("clamp_min", False))
        all_keys = set()
        for m in child_maps:
            all_keys.update(m.keys())
        out: dict[str, int] = {}
        for key in all_keys:
            present = [m[key] for m in child_maps if key in m]
            if op in ("sum", "union-sum"):
                s = sum(present)
                if s > U64_MAX:
                    raise OverflowError("u64 sum overflow")
                out[key] = s
            elif op == "union":
                out[key] = len(present)
            elif op == "union-min":
                out[key] = min(present)
            elif op == "union-max":
                out[key] = max(present)
            elif op in ("intersect", "intersect-min", "intersect-max", "intersect-sum"):
                if len(present) != len(child_maps):
                    continue
                if op == "intersect":
                    out[key] = present[0]
                elif op == "intersect-min":
                    out[key] = min(present)
                elif op == "intersect-max":
                    out[key] = max(present)
                else:
                    s = sum(present)
                    if s > U64_MAX:
                        raise OverflowError("u64 intersect-sum overflow")
                    out[key] = s
            elif op == "difference":
                if key in child_maps[0] and all(key not in m for m in child_maps[1:]):
                    out[key] = child_maps[0][key]
            elif op == "subtract":
                if key not in child_maps[0]:
                    continue
                c0 = child_maps[0][key]
                sub = sum(m[key] for m in child_maps[1:] if key in m)
                if c0 > sub:
                    out[key] = c0 - sub
                elif clamp:
                    out[key] = 1
            elif op == "symmetric-difference":
                if len(present) == 1:
                    out[key] = present[0]
            else:
                raise AssertionError(f"unknown set op {op}")
        return out

    cm = child_maps[0]
    param = node["param"]
    out = {}
    if op in COMPARISON_OPS:
        for k, c in cm.items():
            keep = (
                (op == "less-than" and c < param)
                or (op == "greater-than" and c > param)
                or (op == "at-least" and c >= param)
                or (op == "at-most" and c <= param)
                or (op == "equal-to" and c == param)
                or (op == "not-equal-to" and c != param)
            )
            if keep:
                out[k] = c
        return out

    for k, c in cm.items():
        if op == "increase":
            v = c + param
            if v > U64_MAX:
                raise OverflowError("u64 increase overflow")
            out[k] = v
        elif op == "decrease":
            if c > param:
                out[k] = c - param
            elif bool(node.get("clamp_min", False)):
                out[k] = 1
        elif op == "multiply":
            v = c * param
            if v > U64_MAX:
                raise OverflowError("u64 multiply overflow")
            if v > 0:
                out[k] = v
        elif op == "divide":
            q = c // param
            if q > 0:
                out[k] = q
        elif op == "divide-round":
            q = c // param
            r = c % param
            if r >= param - r:
                q += 1
            if q < 1:
                q = 1
            out[k] = q
        elif op == "modulo":
            r = c % param
            if r > 0:
                out[k] = r
        else:
            raise AssertionError(f"unknown unary op {op}")
    return out


def eval_label_ast(
    ast: dict,
    profiles: dict,
    labels_flag: bool = False,
    labels_out: bool = False,
) -> dict:
    """SPEC §11 reference evaluator returning `{status, output, labels, n_samples, root_samples}`.

    - `output`: sorted `[[key, count_out], ...]`; `count_out` follows §11.3 default rules, or
      `popcount(label_top)` when `labels_flag` (`--labels`) is true.
    - `labels`: sorted `[[key, popcount, label_hex], ...]` aligned with `output` keys.
    """
    # Stage 1: static validation.
    err = validate_label_ast(ast, 1)
    if err is not None:
        return err
    if ast.get("op") == "similarity":
        if labels_flag or labels_out:
            return _err(2, "USAGE_ERROR")
        return _err(2, "USAGE_ERROR")  # label reference evaluator only handles pair outputs

    label_active = labels_flag or labels_out or contains_label_op(ast)
    root_lids = root_sample_lids(ast)
    n_samples = len(root_lids)
    if label_active and not (1 <= n_samples <= MAX_LABEL_SAMPLES):
        return _err(2, "USAGE_ERROR")
    idx_of = {lid: i for i, lid in enumerate(root_lids)}
    full_mask = (1 << n_samples) - 1

    # Stage 2: leaf loading and k/canonical compatibility (left-to-right leaf pre-order).
    leaf_maps: dict[str, dict[str, int]] = {}
    first_meta = None
    # Use canonical left-to-right pre-order over AST leaves directly.
    ordered_refs: list[tuple[str, str]] = []
    stack = [ast]
    while stack:
        n = stack.pop()
        if "db" in n or "count" in n:
            ref = n["db"] if "db" in n else n["count"]
            kind = "db" if "db" in n else "count"
            ordered_refs.append((kind, ref))
        else:
            for ch in reversed(n.get("args", [])):
                stack.append(ch)
    for kind, ref in ordered_refs:
        if ref not in profiles or not isinstance(profiles[ref], dict) or "counts" not in profiles[ref]:
            return _err(4, "INPUT_INVALID")
        p = profiles[ref]
        meta = (p.get("k"), p.get("canonical"))
        if first_meta is None:
            first_meta = meta
        elif meta != first_meta:
            return _err(4, "INPUT_INVALID")
        lid = f"{kind}:{ref}"
        if lid not in leaf_maps:
            cm: dict[str, int] = {}
            for k, v in p["counts"].items():
                if isinstance(v, bool) or not isinstance(v, int) or v < 0 or v > U64_MAX:
                    return _err(4, "INPUT_INVALID")
                if v > 0:
                    cm[k] = v
            leaf_maps[lid] = cm

    # Stage 3: recursive label-aware evaluation. Each node returns `{key: (count_val, label_int)}`.
    def eval_node(node: dict) -> tuple[dict[str, tuple[int, int]], dict | None]:
        if "db" in node or "count" in node:
            lid = leaf_lid(node)
            bit = 1 << idx_of[lid]
            return ({k: (c, bit) for k, c in leaf_maps[lid].items()}, None)

        op = node["op"]
        if op == "similarity":
            return ({}, _err(2, "USAGE_ERROR"))

        # Evaluate children left-to-right; propagate first child error immediately.
        child_results: list[dict[str, tuple[int, int]]] = []
        for ch in node["args"]:
            res, err_r = eval_node(ch)
            if err_r is not None:
                return ({}, err_r)
            child_results.append(res)

        if op in LABEL_NARY_NAMES:
            cand_keys = set()
            for d in child_results:
                cand_keys.update(d.keys())
            out: dict[str, tuple[int, int]] = {}
            for k in cand_keys:
                slots = [d[k][1] if k in d else 0 for d in child_results]
                if op == "label-and":
                    lbl = slots[0]
                    for s in slots[1:]:
                        lbl &= s
                elif op == "label-or":
                    lbl = 0
                    for s in slots:
                        lbl |= s
                else:  # label-xor
                    lbl = 0
                    for s in slots:
                        lbl ^= s
                lbl &= full_mask
                pc = lbl.bit_count()
                if pc >= 1:
                    out[k] = (pc, lbl)
            return (out, None)

        if op == "label-not":
            child = child_results[0]
            out = {}
            for k, (_c, lbl) in child.items():
                nl = (full_mask ^ lbl) & full_mask
                pc = nl.bit_count()
                if pc >= 1:
                    out[k] = (pc, nl)
            return (out, None)

        if op == "popcount":
            k_min = node["param"]
            child = child_results[0]
            out = {}
            for k, (cv, lbl) in child.items():
                if lbl.bit_count() >= k_min:
                    out[k] = (cv, lbl)
            return (out, None)

        # Ordinary 23 operators: compute numeric counts via SPEC §4, label = OR of child labels for keys in child output.
        try:
            cm = _plain_node_count_map(node, [{k: v[0] for k, v in d.items()} for d in child_results])
        except OverflowError:
            return ({}, _err(5, "OVERFLOW"))
        out = {}
        for k, cv in cm.items():
            if cv < 1:
                continue
            lbl = 0
            for d in child_results:
                if k in d:
                    lbl |= d[k][1]
            lbl &= full_mask
            out[k] = (cv, lbl)
        return (out, None)

    root_map, err_s = eval_node(ast)
    if err_s is not None:
        return err_s

    output: list[list] = []
    labels: list[list] = []
    for k in sorted(root_map.keys()):
        cv, lbl = root_map[k]
        pc = lbl.bit_count()
        out_c = pc if labels_flag else cv
        if out_c < 1:
            continue
        output.append([k, out_c])
        if label_active:
            labels.append([k, pc, label_hex_encode(lbl, n_samples)])

    return {
        "status": "ok",
        "output": output,
        "labels": labels if label_active else None,
        "n_samples": n_samples,
        "root_samples": root_lids,
    }


def brute_force_label_sets(ast: dict, profiles: dict, labels_flag: bool = False) -> dict:
    """Independent set-based brute-force oracle (labels are Python sets of sample indices).

    Only called on valid, non-error label ASTs (verified by caller).
    Returns `{output: [[key, count]], label_sets: [[key, sorted_sample_idx_list]], n_samples}`.
    """
    root_lids = root_sample_lids(ast)
    n_samples = len(root_lids)
    idx_of = {lid: i for i, lid in enumerate(root_lids)}

    # Precompute brute-force per-leaf `{key: (count, frozenset({idx}))}` maps.
    leaf_data: dict[str, dict[str, tuple[int, frozenset]]] = {}
    for lid, i in idx_of.items():
        kind, ref = lid.split(":", 1)
        cm = {k: v for k, v in profiles[ref]["counts"].items() if v > 0}
        leaf_data[lid] = {k: (c, frozenset({i})) for k, c in cm.items()}

    def rec(node: dict) -> dict[str, tuple[int, frozenset]]:
        if "db" in node or "count" in node:
            return leaf_data[leaf_lid(node)]
        op = node["op"]
        child_maps = [rec(c) for c in node["args"]]
        if op in LABEL_NARY_NAMES:
            all_k = set().union(*[set(m.keys()) for m in child_maps])
            out = {}
            for k in all_k:
                sets = [m[k][1] if k in m else set() for m in child_maps]
                if op == "label-and":
                    s = set(sets[0]).intersection(*sets[1:])
                elif op == "label-or":
                    s = set().union(*sets)
                else:
                    s = set()
                    for sub in sets:
                        s = s ^ sub
                s = frozenset(s)
                if len(s) >= 1:
                    out[k] = (len(s), s)
            return out
        if op == "label-not":
            out = {}
            for k, (_c, s) in child_maps[0].items():
                comp = frozenset(set(range(n_samples)) - set(s))
                if len(comp) >= 1:
                    out[k] = (len(comp), comp)
            return out
        if op == "popcount":
            k_min = node["param"]
            return {k: (c, s) for k, (c, s) in child_maps[0].items() if len(s) >= k_min}
        try:
            cm = _plain_node_count_map(node, [{k: v[0] for k, v in m.items()} for m in child_maps])
        except OverflowError:
            raise AssertionError("unexpected overflow in brute-force oracle input")
        out = {}
        for k, cv in cm.items():
            if cv >= 1:
                s = set().union(*[m[k][1] for m in child_maps if k in m])
                out[k] = (cv, frozenset(s))
        return out

    top = rec(ast)
    out_rows = []
    label_rows = []
    for k in sorted(top.keys()):
        cv, s = top[k]
        out_c = len(s) if labels_flag else cv
        if out_c >= 1:
            out_rows.append([k, out_c])
            label_rows.append([k, sorted(s)])
    return {"output": out_rows, "label_sets": label_rows, "n_samples": n_samples}


def _hex_to_label_set(hex_str: str, n_samples: int) -> set[int]:
    assert hex_str.startswith("0x")
    raw = bytes.fromhex(hex_str[2:])
    assert len(raw) == (n_samples + 7) // 8, f"bad byte length for {hex_str} n={n_samples}"
    val = int.from_bytes(raw, "little")
    assert val >> n_samples == 0, f"high unused bits nonzero in {hex_str}"
    return {i for i in range(n_samples) if (val >> i) & 1}


def assert_eval_matches_brute(ast: dict, profiles: dict, labels_flag: bool = False, labels_out: bool = False) -> dict:
    ref = eval_label_ast(ast, profiles, labels_flag=labels_flag, labels_out=labels_out)
    assert ref["status"] == "ok", f"reference evaluator error on expected-ok AST: {ref}"
    bf = brute_force_label_sets(ast, profiles, labels_flag=labels_flag)
    assert ref["output"] == bf["output"], f"output mismatch vs set oracle:\nref={ref['output'][:10]}\nbf={bf['output'][:10]}"
    assert ref["n_samples"] == bf["n_samples"] and ref["root_samples"] == root_sample_lids(ast)
    label_active = labels_flag or labels_out or contains_label_op(ast)
    if not label_active:
        assert ref["labels"] is None, "labels must be null when label channel is inactive"
        return ref
    assert isinstance(ref["labels"], list) and len(ref["labels"]) == len(bf["label_sets"])
    for (k1, pc, hx), (k2, s_sorted) in zip(ref["labels"], bf["label_sets"]):
        assert k1 == k2
        s_from_hex = _hex_to_label_set(hx, ref["n_samples"])
        assert s_from_hex == set(s_sorted), f"label set mismatch on {k1}: {sorted(s_from_hex)} != {s_sorted}"
        assert pc == len(s_sorted), f"popcount mismatch on {k1}: {pc} != {len(s_sorted)}"
        if labels_flag:
            row_c = dict((r[0], r[1]) for r in ref["output"])[k1]
            assert row_c == pc, "labels_flag count must equal popcount"
    return ref


# ---------------------------------------------------------------------------
# Deterministic golden case construction
# ---------------------------------------------------------------------------

POOL_KEYS = [
    "ACGATCG", "ACGATCC", "TCGATCG", "GGATCGA", "TTAACGG", "CCGGATT", "ATCGGTA",
    "GCATCGA", "TTGGCAA", "CGTACGT", "AGTCCGA", "TGCAATG", "AACCGGT", "GGTTAAC",
    "CTAGCTA", "GATCGAT", "CCTAGGT", "TTACGGA", "AGCTAGC", "TGCATGC", "CGATGCA",
    "AAGGCTT", "TTCGAAT", "CGGAATT", "ATTAAGC",
]
assert len(POOL_KEYS) == 25


def small_profile(seed: int, key_pool=POOL_KEYS, include_count_leaves=False) -> dict[str, dict]:
    rng = random.Random(seed)
    profiles: dict[str, dict] = {}
    for i, k in enumerate(key_pool):
        # Include a range of counts including large u64-capable values.
        choices = [1, 2, 3, 7, 15, 255, 256, 65535, 65536, 70000, 5 * 10**9]
        c = choices[(i + seed) % len(choices)]
        if rng.random() < 0.25:
            continue
        profiles[f"s{i}"] = {"k": 7, "canonical": True, "counts": {k: c}}
    return profiles


def build_cases() -> list[dict]:
    cases: list[dict] = []
    base_profiles = small_profile(101)
    # Ensure all 25 pool keys exist with controlled presence patterns across 25 samples.
    full_profiles: dict[str, dict] = {}
    for si in range(25):
        cm = {}
        for ki, key in enumerate(POOL_KEYS):
            # Deterministic structured presence: sample si contains key ki iff (si + ki) % 3 != 0 or si < 4.
            if ((si + ki) % 3 != 0) or si < 4:
                cm[key] = [1, 2, 5, 9, 100, 1000, 65536][(si + ki) % 7]
        full_profiles[f"s{si}"] = {"k": 7, "canonical": True, "counts": cm}

    def add(cid: str, group: str, desc: str, ast: dict, label_mode: bool = False, label_out: bool = False, profiles=None, expect_error=None):
        raw_prof = profiles if profiles is not None else full_profiles
        # Keep only profiles referenced by leaves of this AST (preserving self-contained cases).
        used_refs = set()
        stack = [ast]
        while stack:
            n = stack.pop()
            if isinstance(n, dict):
                if "db" in n:
                    used_refs.add(n["db"])
                elif "count" in n:
                    used_refs.add(n["count"])
                for ch in n.get("args", []) if isinstance(n.get("args"), list) else []:
                    stack.append(ch)
        prof = {k: v for k, v in raw_prof.items() if k in used_refs}
        for p in prof.values():
            assert all(len(s) == p["k"] for s in p["counts"]), f"profile key length != k in case {cid}"
        if expect_error is not None:
            cases.append({
                "id": cid,
                "group": group,
                "description": desc,
                "labels_flag": label_mode,
                "labels_out": label_out,
                "profiles": prof,
                "ast": ast,
                "spec_expected": expect_error,
            })
            return
        ref = assert_eval_matches_brute(ast, prof, labels_flag=label_mode, labels_out=label_out)
        cases.append({
            "id": cid,
            "group": group,
            "description": desc,
            "labels_flag": label_mode,
            "labels_out": label_out,
            "profiles": prof,
            "ast": ast,
            "spec_expected": {
                "status": "ok",
                "output": ref["output"],
                "labels": ref["labels"],
                "n_samples": ref["n_samples"],
                "root_samples": ref["root_samples"],
            },
        })

    def db(name):
        return {"db": name}

    # 1. label-and / label-or / label-xor across N=1..8, pre-order sample dedup.
    for arity in (1, 2, 3, 4, 7):
        args = [db(f"s{i}") for i in range(arity)]
        add(f"label_and_{arity}", "label_basic", f"label-and over {arity} leaves", {"op": "label-and", "args": args})
        add(f"label_or_{arity}", "label_basic", f"label-or over {arity} leaves", {"op": "label-or", "args": args})
        add(f"label_xor_{arity}", "label_basic", f"label-xor over {arity} leaves", {"op": "label-xor", "args": args})
        add(f"label_and_{arity}_labels_flag", "labels_flag", f"--labels on label-and {arity}", {"op": "label-and", "args": args}, label_mode=True)

    # Key algebraic identities.
    add("xor_self_empty", "identity", "label-xor(A, A) cancels to zero labels -> empty", {"op": "label-xor", "args": [db("s0"), db("s0")]})
    add("label_xor_repeated_leaf_sample_dedup", "sample_dedup", "same db repeated in AST shares one sample index", {"op": "label-or", "args": [db("s3"), db("s0"), db("s3"), db("s2")]})
    add("root_sample_order_preorder", "sample_dedup", "root sample order is pre-order first-appearance, not path sort", {"op": "label-or", "args": [db("s9"), db("s2"), db("s7"), db("s0")]})
    add("not_not_label_set_identity", "identity", "not(not(A)) on subset labels", {"op": "label-not", "args": [{"op": "label-not", "args": [db("s4")]}]})
    add("not_full_universe_drops_key", "identity", "label-not(s0) -> label full_mask^(1<<0) has N-1 bits", {"op": "label-not", "args": [db("s0")]})

    # 2. popcount boundaries: K=0, K=1, K=N-1, K=N, K=N+1, K=u64::MAX over N=8 root samples.
    eight_union = {"op": "sum", "args": [db(f"s{i}") for i in range(8)]}
    for kval in (0, 1, 7, 8, 9, U64_MAX):
        add(
            f"popcount_k_{kval if kval != U64_MAX else 'u64max'}_over_8",
            "popcount_bounds",
            f"popcount({kval if kval != U64_MAX else 'u64_max'}, sum(8 leaves))",
            {"op": "popcount", "param": kval, "args": [eight_union]},
        )
    # Core k-mer example from master plan: "N samples with >= K shared" preserving sum counts and popcount under --labels.
    fifty_union = {"op": "sum", "args": [db(f"s{i}") for i in range(50)]}
    fifty_profiles = dict(full_profiles)
    for si in range(25, 50):
        fifty_profiles[f"s{si}"] = {
            "k": 7,
            "canonical": True,
            "counts": {key: 2 + ((si + ki) % 11) for ki, key in enumerate(POOL_KEYS) if (si + ki) % 4 != 1},
        }
    add(
        "core_50_samples_at_least_30",
        "popcount_bounds",
        "master plan use case: >=30 of 50 samples shared core k-mers (preserving sum counts)",
        {"op": "popcount", "param": 30, "args": [fifty_union]},
        profiles=fifty_profiles,
    )
    add(
        "core_50_samples_at_least_30_labels_flag",
        "labels_flag",
        "core >=30 of 50 with --labels count=popcount",
        {"op": "popcount", "param": 30, "args": [fifty_union]},
        label_mode=True,
        profiles=fifty_profiles,
    )

    # 3. Composition: label-not + label-or/xor -> popcount with transformed labels, and filtered child labels.
    not_or = {"op": "label-not", "args": [{"op": "label-or", "args": [db("s3"), db("s4")]}]}
    add(
        "popcount_over_not_of_or",
        "compose",
        "popcount reads transformed labels (label-not(label-or(s3,s4))) not raw B(x)",
        {"op": "popcount", "param": 3, "args": [not_or]},
    )
    add("compose_nested_label_pipeline", "compose", "valid nested label pipeline", {
        "op": "label-xor",
        "args": [
            {"op": "label-or", "args": [db("s0"), {"op": "label-and", "args": [db("s1"), db("s2")]}]},
            {"op": "label-not", "args": [db("s5")]},
        ],
    })
    # Upstream filter removes keys from one child -> that child contributes 0 label at parent sum.
    filtered_a = {"op": "greater-than", "param": 50, "args": [db("s0")]}
    add(
        "ordinary_parent_or_only_from_unfiltered_keys",
        "propagation",
        "ordinary sum only ORs labels from child streams that emit the key (filtered child omitted)",
        {"op": "sum", "args": [filtered_a, db("s1")]},
        label_out=True,
    )
    add(
        "popcount_uses_filtered_child_labels",
        "propagation",
        "popcount after upstream threshold filter sees only emitted child labels",
        {"op": "popcount", "param": 1, "args": [filtered_a]},
    )
    # Plain ops propagation under --labels / --labels-out without label ops in AST.
    add("plain_sum_labels_flag", "labels_flag", "--labels on plain sum -> count is sample presence count", eight_union, label_mode=True)
    add("plain_subtract_labels_out", "labels_out", "--labels-out on plain subtract keeps numeric count and exports labels", {
        "op": "subtract", "args": [db("s0"), db("s1")], "clamp_min": True
    }, label_out=True)
    add("plain_subtract_no_clamp_labels_out", "labels_out", "--labels-out on plain subtract without clamp", {
        "op": "subtract", "args": [db("s0"), db("s1")]
    }, label_out=True)

    # 4. u64 overflow inside label subexpressions and left-to-right child error priority.
    big_profiles = {
        "big1": {"k": 7, "canonical": True, "counts": {"ACGATCG": (1 << 63), "ACGATCC": 5}},
        "big2": {"k": 7, "canonical": True, "counts": {"ACGATCG": (1 << 63) + 10, "ACGATCC": 5}},
        "b_zero_div": {"k": 7, "canonical": True, "counts": {"ACGATCG": 10}},
    }
    add(
        "overflow_inside_label_or_child0_beats_child1_static_and_left_priority",
        "order",
        "u64 sum overflow inside label-or child 0 propagates rc=5",
        {
            "op": "label-or",
            "args": [
                {"op": "sum", "args": [db("big1"), db("big2")]},
                {"op": "popcount", "param": 0, "args": [db("big1")]},
            ],
        },
        profiles=big_profiles,
        expect_error=_err(5, "OVERFLOW"),
    )
    add(
        "stage2_canonical_mismatch_beats_inner_overflow",
        "order",
        "Stage 2 canonical mismatch (rc=4) beats Stage 3 multiply overflow (rc=5)",
        {
            "op": "label-or",
            "args": [
                {"op": "multiply", "param": 10**18, "args": [db("big1")]},
                {"db": "nc_leaf"},
            ],
        },
        profiles={**big_profiles, "nc_leaf": {"k": 7, "canonical": False, "counts": {"ACGATCG": 3}}},
        expect_error=_err(4, "INPUT_INVALID"),
    )
    add(
        "stage1_bad_popcount_param_beats_missing_file",
        "order",
        "Stage 1 popcount param type error beats Stage 2 missing DB file",
        {
            "op": "label-and",
            "args": [
                {"op": "popcount", "param": "3", "args": [db("missing_file")]},
                db("also_missing"),
            ],
        },
        profiles={},
        expect_error=_err(2, "USAGE_ERROR"),
    )
    add(
        "label_inner_arith_overflow_rc5",
        "order",
        "divide(0) inside label-and is Stage 1 rc=2 not runtime",
        {"op": "label-and", "args": [{"op": "divide", "param": 0, "args": [db("s0")]}, db("s1")]},
        expect_error=_err(2, "USAGE_ERROR"),
    )

    # 5. Bit-width / byte-array boundaries: N = 63, 64, 65, 127, 128, 129, 255, 256 samples.
    for n_leaf in (63, 64, 65, 127, 128, 129, 255, 256):
        n_profiles = {}
        for si in range(n_leaf):
            cm = {POOL_KEYS[si % len(POOL_KEYS)]: 1 + (si % 13), POOL_KEYS[(si + 7) % len(POOL_KEYS)]: 2}
            # Sample 0 and sample n_leaf-1 also share a special key to test far-apart bits.
            cm["CCCCCCC"] = 10
            n_profiles[f"n{si}"] = {"k": 7, "canonical": True, "counts": cm}
        args = [db(f"n{i}") for i in range(n_leaf)]
        ast_not_last = {"op": "label-not", "args": [db(f"n{n_leaf - 1}")]}
        add(f"bitwidth_n_{n_leaf}_or", "bitwidth", f"label-or over N={n_leaf} root leaves (byte_len={((n_leaf+7)//8)})", {
            "op": "label-or", "args": args
        }, profiles=n_profiles)
        add(f"bitwidth_n_{n_leaf}_xor_first_last", "bitwidth", f"label-xor far-apart first/last bits at N={n_leaf}", {
            "op": "label-xor", "args": [db(f"n{n_leaf - 1}"), db("n0")]
        }, profiles=n_profiles)
        add(f"bitwidth_n_{n_leaf}_not_last_popcount", "bitwidth", f"label-not then popcount at N={n_leaf} verifies unused high bits", {
            "op": "popcount", "param": max(0, n_leaf - 2), "args": [ast_not_last]
        }, label_out=True, profiles=n_profiles)

    # 6. Validation / arity / schema / N_root limit error cases.
    err_cases = [
        ("err_label_not_zero_args", {"op": "label-not", "args": []}),
        ("err_label_not_two_args", {"op": "label-not", "args": [db("s0"), db("s1")]}),
        ("err_label_not_with_param", {"op": "label-not", "param": 1, "args": [db("s0")]}),
        ("err_label_not_clamp", {"op": "label-not", "clamp_min": True, "args": [db("s0")]}),
        ("err_label_and_zero_args", {"op": "label-and", "args": []}),
        ("err_label_or_with_param", {"op": "label-or", "param": 0, "args": [db("s0")]}),
        ("err_label_xor_clamp", {"op": "label-xor", "clamp_min": False, "args": [db("s0"), db("s1")]}),
        ("err_label_xor_257_args", {"op": "label-xor", "args": [db("s0")] * 257}),
        ("err_popcount_missing_param", {"op": "popcount", "args": [db("s0")]}),
        ("err_popcount_bool_param", {"op": "popcount", "param": True, "args": [db("s0")]}),
        ("err_popcount_float_param", {"op": "popcount", "param": 2.0, "args": [db("s0")]}),
        ("err_popcount_neg_param", {"op": "popcount", "param": -1, "args": [db("s0")]}),
        ("err_popcount_u64_over_param", {"op": "popcount", "param": U64_MAX + 1, "args": [db("s0")]}),
        ("err_popcount_two_args", {"op": "popcount", "param": 1, "args": [db("s0"), db("s1")]}),
        ("err_popcount_clamp", {"op": "popcount", "param": 1, "clamp_min": False, "args": [db("s0")]}),
    ]
    for cid, ast in err_cases:
        add(cid, "validation", f"static validation rejects {cid}", ast, expect_error=_err(2, "USAGE_ERROR"))

    # popcount(label-not(...)) missing param via text handled in Rust; JSON extra key strictness.
    add("err_popcount_extra_key", "validation", "popcount forbids extra keys", {
        "op": "popcount", "param": 1, "extra": 0, "args": [db("s0")]
    }, expect_error=_err(2, "USAGE_ERROR"))

    # Label mode N_root > 256 rejected at Stage 1 rc=2 even though ordinary non-label ASTs can exceed 256 total leaves.
    def sum_chain(n_distinct: int) -> dict:
        # Tree of two N-ary sum nodes each <=256 args but total >256 distinct leaves.
        leaves = [db(f"leaf_{i}") for i in range(n_distinct)]
        if n_distinct > 200:
            return {
                "op": "sum",
                "args": [
                    {"op": "sum", "args": leaves[:200]},
                    {"op": "sum", "args": leaves[200:]},
                ],
            }
        return {"op": "sum", "args": leaves}

    ast_257 = sum_chain(257)
    profiles_257 = {
        f"leaf_{i}": {"k": 7, "canonical": True, "counts": {POOL_KEYS[i % len(POOL_KEYS)]: 1 + (i % 5)}}
        for i in range(257)
    }
    add("non_label_ast_257_leaves_still_allowed", "boundary", "non-label AST with >256 total leaves across nested N-ary nodes is allowed", ast_257, label_out=False, profiles=profiles_257)
    add("label_mode_n257_leaves_rejected_rc2_stage1", "boundary", "label mode with N_root=257 rejected at Stage 1 rc=2 even with valid leaf files", {
        "op": "label-or",
        "args": [{"op": "sum", "args": [db(f"leaf_{i}") for i in range(100)]}, {"op": "sum", "args": [db(f"leaf_{i}") for i in range(100, 257)]}],
    }, profiles=profiles_257, expect_error=_err(2, "USAGE_ERROR"))
    add("plain_sum_with_labels_flag_n257_rejected_rc2", "boundary", "--labels flag on plain sum with N_root=257 also rejected Stage 1", ast_257, label_mode=True, profiles=profiles_257, expect_error=_err(2, "USAGE_ERROR"))

    # Depth boundary inside label AST: chain of 127 unary wrappers around leaf -> depth 128 ok; 128 wrappers -> depth 129 rejected.
    def wrap_not_chain(n_wrap: int) -> dict:
        node = db("s0")
        for _ in range(n_wrap):
            node = {"op": "label-not", "args": [node]}
        return node

    # 127 nested label-not is depth 128 (leaf at 128) — accepted! (parity of label-not may yield empty output, which is valid.)
    add("label_depth_128_accepted", "boundary", "nested label-not at AST depth exactly 128 accepted", wrap_not_chain(127))
    add("label_depth_129_rejected", "boundary", "nested label-not at AST depth 129 rejected rc=2", wrap_not_chain(128), expect_error=_err(2, "USAGE_ERROR"))

    # labels_flag / labels_out flags on error combination and similarity root.
    add("similarity_root_with_labels_flag_rc2", "validation", "similarity root rejects --labels flag", {
        "op": "similarity", "metric": "jaccard", "args": [db("s0"), db("s1")]
    }, label_mode=True, expect_error=_err(2, "USAGE_ERROR"))

    # Random structured cases covering all compositions deterministically.
    rng = random.Random(20261228)

    def rand_ast(depth: int, n_pool: int) -> dict:
        if depth >= 4 or rng.random() < 0.28:
            return db(f"r{rng.randrange(n_pool)}")
        choice = rng.randrange(12)
        if choice < 3:
            op = LABEL_NARY_NAMES[choice]
            m = rng.randint(1, 5)
            return {"op": op, "args": [rand_ast(depth + 1, n_pool) for _ in range(m)]}
        if choice == 3:
            return {"op": "label-not", "args": [rand_ast(depth + 1, n_pool)]}
        if choice == 4:
            kp = rng.choice([0, 1, 2, 3, 5, 10, n_pool])
            return {"op": "popcount", "param": kp, "args": [rand_ast(depth + 1, n_pool)]}
        if choice < 8:
            op = rng.choice(["sum", "intersect-min", "union-max", "difference", "subtract"])
            node = {"op": op, "args": [rand_ast(depth + 1, n_pool) for _ in range(rng.randint(1, 4))]}
            if op == "subtract" and rng.random() < 0.5:
                node["clamp_min"] = True
            return node
        op = rng.choice(["greater-than", "at-least", "multiply", "divide", "decrease", "increase"])
        p = rng.randint(0 if op not in ("divide",) else 1, 20)
        return {"op": op, "param": p, "args": [rand_ast(depth + 1, n_pool)]}

    for i in range(40):
        n_pool = rng.randint(2, 25)
        rprof = {
            f"r{si}": {
                "k": 7,
                "canonical": True,
                "counts": {
                    key: rng.choice([1, 2, 3, 255, 256, 65535, 65536, 2**32 - 1, 5 * 10**9])
                    for key in POOL_KEYS
                    if rng.random() < rng.uniform(0.3, 0.95)
                },
            }
            for si in range(n_pool)
        }
        ast = rand_ast(1, n_pool)
        lf = rng.random() < 0.35
        add(f"random_label_{i}", "random", f"deterministic random nested label AST #{i} (pool={n_pool})", ast, label_mode=lf, label_out=(rng.random() < 0.2), profiles=rprof)

    # Deduplicate IDs check.
    ids = [c["id"] for c in cases]
    assert len(ids) == len(set(ids)), f"duplicate case ids: {len(ids) - len(set(ids))}"
    return cases


def run_self_verification() -> dict:
    """Cross-check label evaluator vs independent set brute-force AND frozen 21a oracle."""
    cases = build_cases()
    ok_cases = sum(1 for c in cases if c["spec_expected"]["status"] == "ok")

    # 1. Non-label drift cross-check against frozen 21a `eval_spec_ast` on all 303 21a cases.
    from scripts.bench.p21a_meryl_golden import eval_spec_ast

    golden21 = json.loads((REPO_ROOT / "tests/fixtures/algebra/p21a_meryl_golden.json").read_text(encoding="utf-8"))
    prof21 = golden21["profiles"]
    checked21 = 0
    for section in ("meryl_cases", "spec_only_cases"):
        for c in golden21[section]:
            c_prof = c.get("profiles", prof21)
            # Adapt single-profile dicts from spec_only_cases (profile keys directly).
            our_profiles = {}
            # Collect profile names referenced by AST `db` leaves.
            names = []

            def collect(n):
                if isinstance(n, dict):
                    if "db" in n:
                        names.append(n["db"])
                    for ch in n.get("args", []):
                        collect(ch)

            collect(c["ast"])
            names = list(dict.fromkeys(names))
            # `eval_label_ast` looks up `profiles[name]` directly, so passing `c_prof` works for both shapes.
            got = eval_label_ast(c["ast"], c_prof)
            want = eval_spec_ast(c["ast"], c_prof)
            assert got["status"] == want["status"], f"21a cross-check status mismatch on {c['id']}: {got} vs {want}"
            if want["status"] == "ok":
                assert got["output"] == want["output"], f"21a cross-check output mismatch on {c['id']}"
            else:
                assert got["exit_code"] == want["exit_code"] and got["error_code"] == want["error_code"], (
                    f"21a cross-check error mismatch on {c['id']}: {got} vs {want}"
                )
            checked21 += 1

    # 2. Independent 2..25-input random subsets brute-force cross-check (500 random label ASTs).
    rng = random.Random(0x21D2026)
    boundary_counts = [0, 1, 2, 255, 256, 65535, 65536, 2**32 - 1, 5 * 10**9]

    def rand_label_ast(depth: int, n_inputs: int, pool: list[str]) -> dict:
        r = rng.random()
        if depth >= 5 or r < 0.3:
            return {"db": f"s{rng.randrange(n_inputs)}"}
        t = rng.randrange(10)
        if t < 3:
            return {"op": LABEL_NARY_NAMES[t], "args": [rand_label_ast(depth + 1, n_inputs, pool) for _ in range(rng.randint(1, 5))]}
        if t == 3:
            return {"op": "label-not", "args": [rand_label_ast(depth + 1, n_inputs, pool)]}
        if t == 4:
            return {"op": "popcount", "param": rng.choice([0, 1, 2, 3, 5, n_inputs]), "args": [rand_label_ast(depth + 1, n_inputs, pool)]}
        if t < 8:
            op = rng.choice(["sum", "union", "intersect-min", "union-max", "difference", "subtract", "symmetric-difference"])
            node = {"op": op, "args": [rand_label_ast(depth + 1, n_inputs, pool) for _ in range(rng.randint(1, 4))]}
            if op == "subtract" and rng.random() < 0.3:
                node["clamp_min"] = True
            return node
        return {
            "op": rng.choice(["greater-than", "less-than", "at-least", "at-most", "multiply", "divide", "divide-round"]),
            "param": rng.randint(1, 50),
            "args": [rand_label_ast(depth + 1, n_inputs, pool)],
        }

    random_checked = 0
    for trial in range(500):
        n_inputs = rng.randint(2, 25)
        pool = [f"k{ki:02d}" for ki in range(rng.randint(4, 30))]
        profiles = {
            f"s{si}": {
                "k": 5,
                "canonical": False,
                "counts": {kk: rng.choice(boundary_counts) for kk in pool if rng.random() < 0.65},
            }
            for si in range(n_inputs)
        }
        ast = rand_label_ast(1, n_inputs, pool)
        lf = rng.random() < 0.3
        assert_eval_matches_brute(ast, profiles, labels_flag=lf)
        random_checked += 1

    return {
        "golden_cases_total": len(cases),
        "golden_ok_cases": ok_cases,
        "golden_error_cases": len(cases) - ok_cases,
        "cross_checked_21a_cases": checked21,
        "random_2_to_25_input_brute_force_cases": random_checked,
    }


def build_document() -> dict:
    stats = run_self_verification()
    cases = build_cases()
    return {
        "meta": {
            "schema_version": 1,
            "spec_id": "rustkmer-algebra-label-semantics-v1",
            "spec_section": "docs/algebra-semantics-spec.md#11",
            "bit_order": "lsb-first-u64-words-little-endian-bytes",
            "max_label_samples": MAX_LABEL_SAMPLES,
            "max_ast_depth": 128,
            "self_verification": stats,
            "deterministic_no_external_binary_required": True,
        },
        "cases": cases,
    }


def canonical_bytes(doc: dict) -> bytes:
    return (json.dumps(doc, sort_keys=True, indent=2) + "\n").encode("utf-8")


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    g = ap.add_mutually_exclusive_group(required=True)
    g.add_argument("--generate", action="store_true")
    g.add_argument("--check", action="store_true")
    ap.add_argument("--out", default=str(DEFAULT_OUT))
    args = ap.parse_args(argv)

    out = Path(args.out)
    if args.generate:
        doc = build_document()
        payload = canonical_bytes(doc)
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_bytes(payload)
        st = doc["meta"]["self_verification"]
        print(
            f"p21d label golden generated: {out} ({len(payload)} bytes, cases={st['golden_cases_total']}, "
            f"21a_cross={st['cross_checked_21a_cases']}, brute_force={st['random_2_to_25_input_brute_force_cases']})"
        )
        return 0

    # --check
    if not out.exists():
        print(f"label golden file missing: {out}", file=sys.stderr)
        return 1
    expected = canonical_bytes(build_document())
    actual = out.read_bytes()
    if actual != expected:
        print("label golden --check FAILED: file differs from freshly computed oracle output", file=sys.stderr)
        return 1
    st = json.loads(actual)["meta"]["self_verification"]
    print(
        f"p21d label golden --check OK ({len(actual)} bytes, cases={st['golden_cases_total']}, "
        f"21a_cross={st['cross_checked_21a_cases']}, brute_force={st['random_2_to_25_input_brute_force_cases']})"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
