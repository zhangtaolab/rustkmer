#!/usr/bin/env python3
"""Phase 21a meryl 1.4.2 golden generator, checker, and SPEC reference evaluator.

Locks rustkmer's Phase 21 algebra semantics against real meryl 1.4.2 binary output
(plus Jellyfish `merge -j` cross-check for similarity) and a normative pure-Python
reference evaluator mirroring `docs/algebra-semantics-spec.md`.

Usage:
  python3 scripts/bench/p21a_meryl_golden.py --generate --meryl-bin /path/to/meryl
  python3 scripts/bench/p21a_meryl_golden.py --check --meryl-bin /path/to/meryl

Design notes (empirically verified on meryl 1.4.2 h59c66c8_0):
- Only `meryl count` / `meryl count-forward` write `.meryl` databases: on this
  meryl 1.4.2 aarch64 build, non-count `output` DB writers abort in
  `stuffedBits::setBinary` (`Assertion 'width < 65' failed`). Text output via
  `print` never touches that writer and is 100% reliable.
- `meryl print` modifier binds to the stack-top operation at the first input
  token. For flat ops that is the root; for nested bracket trees we place
  `print <out_prefix>` after all closing brackets so the root gets the printer,
  and assert in stderr that `    print to <out_prefix>` is at root indentation
  (4 spaces) and `Found 1 command tree.`. meryl writes per-bucket files
  `<out_prefix>.00`..`<out_prefix>.63` whose key sets are disjoint.
- Input FASTA sequences separate k-mer copies with `k` 'N' bases (newlines alone
  do NOT break k-mer windows in meryl's FASTA reader).
"""

from __future__ import annotations

import argparse
import glob
import hashlib
import json
import shutil
import subprocess
import sys
import tempfile
from fractions import Fraction
from pathlib import Path

SPEC_ID = "rustkmer-algebra-semantics-v1"
SCHEMA_VERSION = 1
MERYL_EXPECTED_VERSION = "meryl 1.4.2"
MAX_AST_DEPTH = 128
MAX_NARY_INPUTS = 256
U64_MAX = (1 << 64) - 1

REPO_ROOT = Path(__file__).resolve().parents[2]
DEFAULT_GOLDEN_PATH = REPO_ROOT / "tests" / "fixtures" / "algebra" / "p21a_meryl_golden.json"

# 11 set semantics; `union-sum` is a spelling alias of `sum`.
SET_OPS = (
    "sum",
    "union-sum",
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
)
CANONICAL_SET_OPS = tuple(op for op in SET_OPS if op != "union-sum")

COMPARISON_OPS = (
    "less-than",
    "greater-than",
    "at-least",
    "at-most",
    "equal-to",
    "not-equal-to",
)

ARITHMETIC_OPS = (
    "increase",
    "decrease",
    "multiply",
    "divide",
    "divide-round",
    "modulo",
)

SIMILARITY_METRICS = (
    "jaccard",
    "weighted-jaccard",
    "containment-a-in-b",
    "containment-b-in-a",
)

# Allowed divergence classes between SPEC semantics and meryl 1.4.2 behaviour.
# Every `meryl_agrees_with_spec == false` case MUST carry one of these codes.
DIVERGENCE_REASONS = {
    "u32_wrap_vs_u64_exact": (
        "meryl stores/writes u32 values modulo 2^32 (dropping wrapped 0 results); "
        "SPEC computes exact u64 counts with u64::checked_add/checked_mul (overflow -> rc=5 OVERFLOW)."
    ),
    "zero_divisor_usage_error": (
        "meryl 1.4.2 returns rc=0 with empty output for divide/modulo/divide-round X=0; "
        "SPEC rejects X=0 statically with rc=2 USAGE_ERROR and never panics."
    ),
    "canonical_mix_rejected": (
        "meryl 1.4.2 accepts combining canonical and count-forward databases without error; "
        "SPEC rejects mixed canonical modes with rc=4 INPUT_INVALID."
    ),
}

_RC_MAP = {"A": "T", "T": "A", "C": "G", "G": "C"}


def revcomp(seq: str) -> str:
    return "".join(_RC_MAP[b] for b in reversed(seq))


def canon_key(seq: str) -> str:
    r = revcomp(seq)
    return seq if seq < r else r


# 48 fixed 7-mers verified pairwise reverse-complement disjoint (and non-palindromic).
KEYS = (
    "TTATTTC", "CCCTCAA", "GGCCACC", "CCGATCA",
    "CACCACC", "GAGTGCA", "GTGTCCC", "GGCGTCC",
    "TTCTCCG", "GCAGTCA", "TGCGCTC", "AGCTGTC",
    "GTGTAAT", "CGAGCTG", "TGGCGAC", "GGGGGGC",
    "ACAAGGC", "GCTATCG", "CAAAACT", "CACTGGC",
    "ATGTTAA", "ACCATAG", "CTATCAC", "ATTGGAC",
    "CCTACTG", "GCAAGCG", "TTCACTC", "CTATCGG",
    "GATGATA", "CCCCTGT", "ATGAAAC", "ATCATAC",
    "TAGTAAG", "GTAGTCT", "GCTTGCG", "GAATTCC",
    "CTCTGAG", "ACTGGCG", "TTGACGC", "GCACTCC",
    "CCCCGTT", "ATCATTA", "CGACGCT", "ATACATG",
    "CGAAACC", "ACCTGGC", "ATCACCA", "AAACCCA",
)


def assert_keys_rc_disjoint() -> None:
    for i, a in enumerate(KEYS):
        assert a != revcomp(a), f"palindromic key {a}"
        for b in KEYS[i + 1 :]:
            assert a != revcomp(b), f"reverse-complement collision {a} vs {b}"


# ---------------------------------------------------------------------------
# Normative SPEC reference evaluator (docs/algebra-semantics-spec.md)
# ---------------------------------------------------------------------------


def _err(exit_code: int, error_code: str) -> dict:
    return {"status": "error", "exit_code": exit_code, "error_code": error_code}


def _ok(pairs_map: dict[str, int]) -> dict:
    return {
        "status": "ok",
        "output": [[k, pairs_map[k]] for k in sorted(pairs_map) if pairs_map[k] > 0],
    }


def _is_uint_u64(value) -> bool:
    return isinstance(value, int) and not isinstance(value, bool) and 0 <= value <= U64_MAX


def validate_spec_ast(node, depth: int = 1):
    """Static AST validation. Returns None on success or an error dict."""
    if depth > MAX_AST_DEPTH:
        return _err(2, "USAGE_ERROR")
    if not isinstance(node, dict):
        return _err(2, "USAGE_ERROR")
    if "db" in node:
        if set(node.keys()) != {"db"} or not isinstance(node["db"], str):
            return _err(2, "USAGE_ERROR")
        return None
    if "op" not in node or not isinstance(node["op"], str):
        return _err(2, "USAGE_ERROR")
    if not set(node.keys()).issubset({"op", "args", "param", "clamp_min"}):
        return _err(2, "USAGE_ERROR")
    op = node["op"]
    args = node.get("args")
    if not isinstance(args, list):
        return _err(2, "USAGE_ERROR")
    has_clamp = "clamp_min" in node
    if has_clamp and not isinstance(node["clamp_min"], bool):
        return _err(2, "USAGE_ERROR")

    if op in SET_OPS:
        if "param" in node:
            return _err(2, "USAGE_ERROR")
        if not (1 <= len(args) <= MAX_NARY_INPUTS):
            return _err(2, "USAGE_ERROR")
        if has_clamp and op != "subtract":
            return _err(2, "USAGE_ERROR")
    elif op in COMPARISON_OPS:
        if len(args) != 1 or "param" not in node or not _is_uint_u64(node["param"]):
            return _err(2, "USAGE_ERROR")
        if has_clamp:
            return _err(2, "USAGE_ERROR")
    elif op in ARITHMETIC_OPS:
        if len(args) != 1 or "param" not in node or not _is_uint_u64(node["param"]):
            return _err(2, "USAGE_ERROR")
        if has_clamp and op != "decrease":
            return _err(2, "USAGE_ERROR")
        if op in ("divide", "divide-round", "modulo") and node["param"] == 0:
            return _err(2, "USAGE_ERROR")
    else:
        return _err(2, "USAGE_ERROR")

    for child in args:
        err = validate_spec_ast(child, depth + 1)
        if err is not None:
            return err
    return None


def _collect_profiles(node, out: list) -> None:
    if "db" in node:
        out.append(node["db"])
    else:
        for child in node["args"]:
            _collect_profiles(child, out)


def _load_profile_counts(profile: dict) -> dict[str, int]:
    # Stored DB records have count >= 1; a zero-count entry (never produced by
    # valid writers) is treated as absent.
    return {k: int(v) for k, v in profile["counts"].items() if int(v) > 0}


def _eval_ok(node: dict, profiles: dict) -> dict:
    if "db" in node:
        return _ok(_load_profile_counts(profiles[node["db"]]))

    op = node["op"]
    evaluated = []
    for child in node["args"]:
        res = _eval_ok(child, profiles)
        if res["status"] != "ok":
            return res
        evaluated.append({row[0]: row[1] for row in res["output"]})

    if op in SET_OPS:
        clamp = bool(node.get("clamp_min", False))
        all_keys = sorted({k for m in evaluated for k in m})
        out: dict[str, int] = {}
        for key in all_keys:
            present_counts = [m[key] for m in evaluated if key in m]
            if op in ("sum", "union-sum"):
                s = sum(present_counts)
                if s > U64_MAX:
                    return _err(5, "OVERFLOW")
                out[key] = s
            elif op == "union":
                out[key] = len(present_counts)
            elif op == "union-min":
                out[key] = min(present_counts)
            elif op == "union-max":
                out[key] = max(present_counts)
            elif op in ("intersect", "intersect-min", "intersect-max", "intersect-sum"):
                if len(present_counts) != len(evaluated):
                    continue
                if op == "intersect":
                    out[key] = present_counts[0]
                elif op == "intersect-min":
                    out[key] = min(present_counts)
                elif op == "intersect-max":
                    out[key] = max(present_counts)
                else:
                    s = sum(present_counts)
                    if s > U64_MAX:
                        return _err(5, "OVERFLOW")
                    out[key] = s
            elif op == "difference":
                if key not in evaluated[0]:
                    continue
                if any(key in m for m in evaluated[1:]):
                    continue
                out[key] = evaluated[0][key]
            elif op == "subtract":
                if key not in evaluated[0]:
                    continue
                c0 = evaluated[0][key]
                sub = sum(m[key] for m in evaluated[1:] if key in m)
                if c0 > sub:
                    out[key] = c0 - sub
                elif clamp:
                    out[key] = 1
            elif op == "symmetric-difference":
                if len(present_counts) == 1:
                    out[key] = present_counts[0]
            else:
                raise AssertionError(f"unhandled set op {op}")
        return _ok(out)

    arg_map = evaluated[0]
    param = node["param"]
    out = {}
    if op in COMPARISON_OPS:
        for key, c in arg_map.items():
            keep = (
                (op == "less-than" and c < param)
                or (op == "greater-than" and c > param)
                or (op == "at-least" and c >= param)
                or (op == "at-most" and c <= param)
                or (op == "equal-to" and c == param)
                or (op == "not-equal-to" and c != param)
            )
            if keep:
                out[key] = c
        return _ok(out)

    for key, c in arg_map.items():
        if op == "increase":
            v = c + param
            if v > U64_MAX:
                return _err(5, "OVERFLOW")
            out[key] = v
        elif op == "decrease":
            if c > param:
                out[key] = c - param
            elif node.get("clamp_min", False):
                out[key] = 1
        elif op == "multiply":
            v = c * param
            if v > U64_MAX:
                return _err(5, "OVERFLOW")
            if v > 0:
                out[key] = v
        elif op == "divide":
            q = c // param
            if q > 0:
                out[key] = q
        elif op == "divide-round":
            q = c // param
            r = c % param
            # Half-up rounding: 2*r >= X <=> r >= X - r (no multiplication overflow).
            if r >= param - r:
                q += 1
            if q < 1:
                q = 1
            out[key] = q
        elif op == "modulo":
            r = c % param
            if r > 0:
                out[key] = r
        else:
            raise AssertionError(f"unhandled arithmetic op {op}")
    return _ok(out)


def eval_spec_ast(node: dict, profiles: dict) -> dict:
    """Full SPEC evaluation pipeline: static AST -> leaf compatibility -> values."""
    err = validate_spec_ast(node, 1)
    if err is not None:
        return err

    refs: list = []
    _collect_profiles(node, refs)
    if not refs:
        return _err(2, "USAGE_ERROR")
    first_profile = None
    for name in refs:
        if name not in profiles:
            return _err(4, "INPUT_INVALID")
        p = profiles[name]
        if first_profile is None:
            first_profile = p
        else:
            if p["k"] != first_profile["k"] or p["canonical"] != first_profile["canonical"]:
                return _err(4, "INPUT_INVALID")
    return _eval_ok(node, profiles)


def _ratio(num: int, den: int) -> dict:
    if den == 0:
        return {"num": 0, "den": 1}
    f = Fraction(num, den)
    return {"num": f.numerator, "den": f.denominator}


def eval_similarity_spec(metric: str, a_counts: dict[str, int], b_counts: dict[str, int]) -> dict:
    a = {k: c for k, c in a_counts.items() if c > 0}
    b = {k: c for k, c in b_counts.items() if c > 0}
    ka, kb = set(a), set(b)
    inter = ka & kb
    union = ka | kb
    if metric == "jaccard":
        ratio = _ratio(len(inter), len(union))
    elif metric == "weighted-jaccard":
        lo = sum(min(a.get(k, 0), b.get(k, 0)) for k in union)
        hi = sum(max(a.get(k, 0), b.get(k, 0)) for k in union)
        ratio = _ratio(lo, hi)
    elif metric == "containment-a-in-b":
        ratio = _ratio(len(inter), len(ka))
    elif metric == "containment-b-in-a":
        ratio = _ratio(len(inter), len(kb))
    else:
        raise ValueError(f"unknown similarity metric {metric}")
    return {"metric": metric, "ratio": ratio}


# ---------------------------------------------------------------------------
# Oracle wrappers: meryl 1.4.2 and Jellyfish
# ---------------------------------------------------------------------------


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def _run_checked(argv: list[str], cwd: Path, timeout: int = 90) -> subprocess.CompletedProcess:
    return subprocess.run(argv, cwd=str(cwd), capture_output=True, text=True, timeout=timeout)


def _parse_kmer_tsv(text: str) -> dict[str, int]:
    out: dict[str, int] = {}
    for line in text.splitlines():
        if not line.strip():
            continue
        parts = line.split()
        if len(parts) < 2:
            continue
        key, val = parts[0], int(parts[1])
        if key in out:
            raise AssertionError(f"duplicate key in meryl print output: {key}")
        out[key] = val
    return out


class MerylOracle:
    def __init__(self, meryl_bin: str, work_dir: Path):
        self.meryl_bin = str(Path(meryl_bin).resolve())
        self.work_dir = work_dir
        self.profile_paths: dict[str, str] = {}
        self.profile_specs: dict[str, dict] = {}

        ver = _run_checked([self.meryl_bin, "--version"], work_dir, timeout=30)
        self.version_text = ver.stdout.strip()
        if ver.returncode != 0 or self.version_text != MERYL_EXPECTED_VERSION:
            raise RuntimeError(
                f"Expected '{MERYL_EXPECTED_VERSION}', got rc={ver.returncode} "
                f"stdout={ver.stdout!r} stderr={ver.stderr!r}"
            )
        self.binary_sha256 = sha256_file(Path(self.meryl_bin))

    def build_profile(self, name: str, spec: dict) -> None:
        k = spec["k"]
        canonical = spec["canonical"]
        raw_counts = spec["counts"]
        counts: dict[str, int] = {}
        for key, val in raw_counts.items():
            assert len(key) == k and set(key) <= set("ACGT"), (name, key, k)
            nk = canon_key(key) if canonical else key
            if nk in counts:
                raise AssertionError(f"profile {name} key collision after canonicalization: {key} -> {nk}")
            counts[nk] = val
        # Canonical profiles store ASCII-canonical representatives in their counts map.
        keys_list = sorted(counts)

        fa_path = self.work_dir / f"{name}.fa"
        records = []
        for i, key in enumerate(keys_list):
            c = counts[key]
            if c > 0:
                seq = (key + "N" * k) * c
                wrapped = "\n".join(seq[j : j + 80] for j in range(0, len(seq), 80))
                records.append(f">k{i}\n{wrapped}")
        fa_path.write_text(("\n".join(records) + "\n") if records else f">empty\n{'N' * (k * 2)}\n")

        db_path = self.work_dir / f"{name}.meryl"
        cmd = "count" if canonical else "count-forward"
        res = _run_checked(
            [self.meryl_bin, cmd, f"k={k}", str(fa_path), "output", str(db_path)],
            self.work_dir,
            timeout=120,
        )
        if res.returncode != 0:
            raise RuntimeError(f"meryl {cmd} failed for {name}: rc={res.returncode}\n{res.stderr[-1500:]}")

        printed = _run_checked([self.meryl_bin, "print", str(db_path)], self.work_dir, timeout=90)
        if printed.returncode != 0:
            raise RuntimeError(f"meryl print failed for {name}: {printed.stderr[-500:]}")
        raw_map = _parse_kmer_tsv(printed.stdout)
        norm_map: dict[str, int] = {}
        for key, val in raw_map.items():
            nk = canon_key(key) if canonical else key
            if nk in norm_map:
                raise AssertionError(f"canonical normalization collision in {name}: {key} -> {nk}")
            norm_map[nk] = val

        # Ground truth of an input DB is its verified `meryl print` contents. Check only
        # sanity bounds against intended counts (meryl `count` has rare +-1 batch effects
        # at isolated huge counts; operator goldens use the verified DB contents).
        expected = {key: counts[key] for key in keys_list if counts[key] > 0}
        if set(norm_map) != set(expected):
            raise AssertionError(
                f"Profile {name} key-set mismatch vs intended: "
                f"missing={sorted(set(expected) - set(norm_map))[:5]} "
                f"extra={sorted(set(norm_map) - set(expected))[:5]}"
            )
        for key, exp_c in expected.items():
            got_c = norm_map[key]
            if abs(got_c - exp_c) > max(2, exp_c // 1000):
                raise AssertionError(
                    f"Profile {name} key {key} gross count discrepancy: intended {exp_c}, readback {got_c}"
                )
        self.profile_paths[name] = str(db_path)
        self.profile_specs[name] = {
            "k": k,
            "canonical": canonical,
            "counts": {key: norm_map[key] for key in sorted(norm_map)},
        }

    def _leaf_token(self, profile_name: str) -> str:
        return self.profile_paths[profile_name]

    def _meryl_op_name(self, op: str) -> str:
        return "union-sum" if op in ("sum", "union-sum") else op

    def _node_tokens(self, node: dict) -> list[str]:
        """Token list for an operator node (without outer brackets)."""
        if "db" in node:
            raise ValueError("expected operator node")
        op = self._meryl_op_name(node["op"])
        tokens = [op]
        if node["op"] in COMPARISON_OPS or node["op"] in ARITHMETIC_OPS:
            tokens.append(str(node["param"]))
        for child in node["args"]:
            if "db" in child:
                tokens.append(self._leaf_token(child["db"]))
            else:
                sub = self._node_tokens(child)
                tokens.append(f"[{sub[0]}")
                tokens.extend(sub[1:-1])
                tokens.append(f"{sub[-1]}]")
        return tokens

    def eval_meryl_ast(self, node: dict, tag: str) -> tuple[int, list[list] | None, str | None]:
        if "db" in node:
            # Bare leaf evaluation via meryl print <db> (same as pass-through).
            db_path = self._leaf_token(node["db"])
            res = _run_checked([self.meryl_bin, "print", db_path], self.work_dir, timeout=60)
        else:
            tokens = self._node_tokens(node)
            has_nested_op = any("op" in child for child in node["args"])
            if not has_nested_op:
                # Flat op directly over leaf DBs: `meryl print <op> ...` binds printer to root.
                res = _run_checked([self.meryl_bin, "print"] + tokens, self.work_dir, timeout=90)
                if res.returncode == 0:
                    if "Found 1 command tree." not in res.stderr:
                        raise AssertionError(f"unexpected meryl trees for {tag}: {res.stderr[-400:]}")
                    raw_map = _parse_kmer_tsv(res.stdout)
                    canonical = self.profile_specs[self._first_profile_name(node)]["canonical"]
                    out_map: dict[str, int] = {}
                    for key, val in raw_map.items():
                        nk = canon_key(key) if canonical else key
                        if nk in out_map:
                            raise AssertionError(f"canonical collision in output of {tag}")
                        out_map[nk] = val
                    pairs = [[k, out_map[k]] for k in sorted(out_map)]
                    return res.returncode, pairs, None
                return res.returncode, None, self._clean_err(res.stderr)

            # Nested operator tree: trailing `print <prefix>` attaches printer to root.
            prefix = self.work_dir / f"out_{tag}"
            for stale in glob.glob(str(prefix) + ".*"):
                Path(stale).unlink()
            out_path = str(prefix)
            res = _run_checked(
                [self.meryl_bin] + tokens + ["print", out_path],
                self.work_dir,
                timeout=120,
            )
            if res.returncode == 0:
                if "Found 1 command tree." not in res.stderr:
                    raise AssertionError(f"nested tree count != 1 for {tag}: {res.stderr[-400:]}")
                if f"    print to {out_path}\n" not in res.stderr + "\n":
                    raise AssertionError(
                        f"printer not attached at root (4-space indent) for {tag}:\n"
                        + res.stderr.split("Cleaning up.")[0][-1200:]
                    )
                raw_items: dict[str, int] = {}
                for fname in sorted(glob.glob(out_path + ".*")):
                    text = Path(fname).read_text()
                    shard = _parse_kmer_tsv(text)
                    for k, v in shard.items():
                        if k in raw_items:
                            raise AssertionError(f"key {k} duplicated across shards for {tag}")
                        raw_items[k] = v
                canonical = self.profile_specs[self._first_profile_name(node)]["canonical"]
                out_map = {}
                for key, val in raw_items.items():
                    nk = canon_key(key) if canonical else key
                    if nk in out_map:
                        raise AssertionError(f"canonical collision in nested output {tag}")
                    out_map[nk] = val
                for stale in glob.glob(out_path + ".*"):
                    Path(stale).unlink()
                pairs = [[k, out_map[k]] for k in sorted(out_map)]
                return res.returncode, pairs, None

            for stale in glob.glob(out_path + ".*"):
                Path(stale).unlink()
            return res.returncode, None, self._clean_err(res.stderr)

        if res.returncode != 0:
            return res.returncode, None, self._clean_err(res.stderr)
        raw_map = _parse_kmer_tsv(res.stdout)
        canonical = self.profile_specs[node["db"]]["canonical"]
        out_map = {}
        for key, val in raw_map.items():
            nk = canon_key(key) if canonical else key
            out_map[nk] = val
        return res.returncode, [[k, out_map[k]] for k in sorted(out_map)], None

    def _first_profile_name(self, node: dict) -> str:
        if "db" in node:
            return node["db"]
        for child in node["args"]:
            return self._first_profile_name(child)
        raise ValueError("empty args")

    def _clean_err(self, stderr: str) -> str:
        lines = []
        for line in stderr.splitlines():
            s = line.strip()
            if not s or s.startswith("/tmp"):
                continue
            if "Cleaning up" in s or s.startswith("Bye"):
                continue
            lines.append(s.replace(str(self.work_dir), "<TMP>"))
        # Keep concise deterministic tail (assertions / ERROR lines).
        interesting = [l for l in lines if "ERROR" in l or "Error" in l or "Assertion" in l or "mismatch" in l]
        picked = sorted(set(interesting)) if interesting else sorted(set(lines))
        return " | ".join(picked[:3])[:400]

# ---------------------------------------------------------------------------
# Deterministic profile universe and golden case suite
# ---------------------------------------------------------------------------


def build_profile_definitions() -> dict[str, dict]:
    k = 7
    c_a = {
        KEYS[0]: 5, KEYS[1]: 3, KEYS[2]: 1, KEYS[3]: 70000,
        KEYS[4]: 2, KEYS[5]: 255, KEYS[6]: 256, KEYS[8]: 17,
    }
    c_b = {
        KEYS[0]: 2, KEYS[1]: 3, KEYS[7]: 4, KEYS[8]: 17,
        KEYS[9]: 1, KEYS[5]: 255, KEYS[10]: 42,
    }
    c_c = {
        KEYS[0]: 1, KEYS[2]: 9, KEYS[8]: 16, KEYS[11]: 8,
        KEYS[6]: 256, KEYS[12]: 3,
    }
    c_d = {
        KEYS[0]: 7, KEYS[7]: 4, KEYS[11]: 2, KEYS[13]: 1000,
        KEYS[4]: 4, KEYS[14]: 12,
    }
    c_only_1 = {KEYS[i]: i + 1 for i in range(8)}
    c_disjoint = {KEYS[20 + i]: (i % 5) + 1 for i in range(10)}
    # Overlap multiplicities for symmetric-difference 4-input checks:
    # KEYS[0] in all 4; KEYS[1] in 3; KEYS[2] in 2; KEYS[3] in 1 only (see below).
    m1 = {KEYS[0]: 10, KEYS[1]: 20, KEYS[2]: 30, KEYS[3]: 40}
    m2 = {KEYS[0]: 11, KEYS[1]: 21, KEYS[2]: 31, KEYS[15]: 15}
    m3 = {KEYS[0]: 12, KEYS[1]: 22, KEYS[16]: 16}
    m4 = {KEYS[0]: 13, KEYS[17]: 17}

    # Boundary counts include powers of 2 +/- 1 and 16-bit boundaries.
    b_counts = [1, 2, 3, 4, 5, 7, 8, 15, 16, 255, 256, 257, 65535, 65536, 70000, 100000]
    c_boundary = {KEYS[i]: b_counts[i] for i in range(len(b_counts))}

    # Key present in exactly one input with high count vs missing (union-min check).
    c_high_sparse = {KEYS[30]: 70000, KEYS[31]: 65536, KEYS[0]: 42}
    c_other_sparse = {KEYS[33]: 9, KEYS[32]: 12345}
    c_pow2 = {KEYS[40]: 65536, KEYS[41]: 32768}

    nc_a = {KEYS[0]: 4, KEYS[1]: 2, KEYS[2]: 6, KEYS[3]: 3}
    nc_b = {KEYS[0]: 1, KEYS[1]: 5, KEYS[7]: 8}

    return {
        "c_a": {"k": k, "canonical": True, "counts": c_a},
        "c_b": {"k": k, "canonical": True, "counts": c_b},
        "c_c": {"k": k, "canonical": True, "counts": c_c},
        "c_d": {"k": k, "canonical": True, "counts": c_d},
        "c_singletons": {"k": k, "canonical": True, "counts": {KEYS[i]: 1 for i in range(16)}},
        "c_only_1": {"k": k, "canonical": True, "counts": c_only_1},
        "c_disjoint": {"k": k, "canonical": True, "counts": c_disjoint},
        "c_boundary": {"k": k, "canonical": True, "counts": c_boundary},
        "c_high_sparse": {"k": k, "canonical": True, "counts": c_high_sparse},
        "c_other_sparse": {"k": k, "canonical": True, "counts": c_other_sparse},
        "c_pow2": {"k": k, "canonical": True, "counts": c_pow2},
        "c_m1": {"k": k, "canonical": True, "counts": m1},
        "c_m2": {"k": k, "canonical": True, "counts": m2},
        "c_m3": {"k": k, "canonical": True, "counts": m3},
        "c_m4": {"k": k, "canonical": True, "counts": m4},
        "c_empty": {"k": k, "canonical": True, "counts": {}},
        "c_k5": {"k": 5, "canonical": True, "counts": {"AAAAA": 3, "AAAAC": 2}},
        "nc_a": {"k": k, "canonical": False, "counts": nc_a},
        "nc_b": {"k": k, "canonical": False, "counts": nc_b},
    }


def leaf(name: str) -> dict:
    return {"db": name}


def set_node(op: str, *args: dict, **kw) -> dict:
    node = {"op": op, "args": list(args)}
    if kw.get("clamp_min"):
        node["clamp_min"] = True
    return node


def un_node(op: str, param: int, child: dict, **kw) -> dict:
    node = {"op": op, "param": param, "args": [child]}
    if kw.get("clamp_min"):
        node["clamp_min"] = True
    return node


def build_case_specs(profiles: dict) -> list[dict]:
    """Build ordered case specifications with explicit agreement expectations.

    Each item: (id, group, description, ast, expect_agree, divergence_code_or_None).
    Generator asserts computed meryl agreement matches `expect_agree` and that
    `divergence_code` is non-None iff not `expect_agree`.
    """
    specs: list = []

    def add(cid: str, group: str, desc: str, ast: dict, expect_agree: bool = True, div: str | None = None):
        specs.append({
            "id": cid,
            "group": group,
            "description": desc,
            "ast": ast,
            "expect_agree": expect_agree,
            "div": div,
        })

    # 1) Set operators: core semantics & arity boundaries on meryl.
    base_triples = ["c_a", "c_b", "c_c"]
    for op in CANONICAL_SET_OPS:
        add(f"set.{op}.two_basic", "set", f"{op} on two overlapping profiles", set_node(op, leaf("c_a"), leaf("c_b")))
        add(f"set.{op}.three_basic", "set", f"{op} on three overlapping profiles", set_node(op, leaf("c_a"), leaf("c_b"), leaf("c_c")))
        add(f"set.{op}.one_input_identity_domain", "set", f"{op} with single input N=1", set_node(op, leaf("c_a")))
        add(f"set.{op}.empty_input_present", "set", f"{op} with an empty second input", set_node(op, leaf("c_a"), leaf("c_empty")))
        add(f"set.{op}.empty_input_first", "set", f"{op} with an empty first input", set_node(op, leaf("c_empty"), leaf("c_a")))
        add(f"set.{op}.both_empty", "set", f"{op} with two empty inputs", set_node(op, leaf("c_empty"), leaf("c_empty")))
        add(f"set.{op}.disjoint_inputs", "set", f"{op} on disjoint key sets", set_node(op, leaf("c_only_1"), leaf("c_disjoint")))

    # Explicit alias `sum` == meryl `union-sum` == `union-sum` spelling.
    add("set.sum_alias_matches_union_sum", "set", "`sum` alias maps to meryl union-sum", set_node("sum", leaf("c_a"), leaf("c_b"), leaf("c_d")))
    add("set.union_sum_spelling_matches_sum", "set", "`union-sum` spelling accepted with identical semantics", set_node("union-sum", leaf("c_a"), leaf("c_b"), leaf("c_d")))

    # Ambiguity-specific lock cases with descriptive focused shapes.
    add("ambiguity.union_min_ignores_missing_not_zero", "ambiguity",
        "union-min ignores missing inputs instead of treating missing as 0",
        set_node("union-min", leaf("c_high_sparse"), leaf("c_other_sparse")))
    add("ambiguity.union_max_ignores_missing", "ambiguity",
        "union-max takes max over present inputs", set_node("union-max", leaf("c_high_sparse"), leaf("c_other_sparse")))
    add("ambiguity.symmetric_difference_3_of_3_excluded", "ambiguity",
        "3-input symmetric-difference excludes a key present in all 3 inputs (not parity XOR)",
        set_node("symmetric-difference", leaf("c_m1"), leaf("c_m2"), leaf("c_m3")))
    add("ambiguity.symmetric_difference_4_inputs_only_exactly_one", "ambiguity",
        "4-input symmetric-difference keeps only keys present in exactly one input with original count",
        set_node("symmetric-difference", leaf("c_m1"), leaf("c_m2"), leaf("c_m3"), leaf("c_m4")))
    add("ambiguity.symmetric_difference_2_inputs_symmetric_counts", "ambiguity",
        "2-input symmetric-difference preserves each unique key's own input count",
        set_node("symmetric-difference", leaf("c_a"), leaf("c_b")))
    add("ambiguity.subtract_negative_and_zero_dropped", "ambiguity",
        "subtract drops keys whose result would be <= 0 (not clamped to 1)",
        set_node("subtract", leaf("c_a"), leaf("c_b"), leaf("c_c")))
    add("ambiguity.subtract_not_in_first_excluded", "ambiguity",
        "subtract never emits keys absent from first input",
        set_node("subtract", leaf("c_singletons"), leaf("c_a")))
    add("ambiguity.difference_is_membership_not_subtraction", "ambiguity",
        "difference excludes keys present in any other input regardless of relative counts",
        set_node("difference", leaf("c_a"), leaf("c_c")))
    add("ambiguity.intersect_count_is_first_input_not_min", "ambiguity",
        "intersect count is first input's count (first input count 5 > second 2)",
        set_node("intersect", leaf("c_a"), leaf("c_b")))
    add("ambiguity.union_count_is_input_cardinality_not_sum", "ambiguity",
        "union count is number of containing inputs (non-sum)",
        set_node("union", leaf("c_a"), leaf("c_b"), leaf("c_c")))
    add("ambiguity.nary_arity_4_inputs", "ambiguity",
        "N=4 n-ary evaluation across mixed operators", set_node("union-max", leaf("c_m1"), leaf("c_m2"), leaf("c_m3"), leaf("c_m4")))

    # Non-canonical mode goldens (meryl count-forward DBs).
    for op in CANONICAL_SET_OPS:
        add(f"noncanonical.set.{op}.two_basic", "noncanonical",
            f"non-canonical {op} preserves forward strands and exact counts",
            set_node(op, leaf("nc_a"), leaf("nc_b")))

    # Input-order permutations for commutative vs first-input-sensitive ops.
    for op in ("sum", "union", "union-min", "union-max", "symmetric-difference"):
        add(f"order.{op}.commutative_swap", "order",
            f"{op} commutes under argument permutation",
            set_node(op, leaf("c_c"), leaf("c_a"), leaf("c_b")))
    for op in ("intersect", "intersect-sum", "difference", "subtract"):
        add(f"order.{op}.noncommutative_swap", "order",
            f"{op} evaluated under swapped first argument (locks first-input semantics)",
            set_node(op, leaf("c_c"), leaf("c_a"), leaf("c_b")))

    # 2) Comparison filters: 6 operators across thresholds including 0 and >65535.
    for op in COMPARISON_OPS:
        for t in (0, 1, 2, 3, 5, 17, 255, 256, 65535, 65536, 70000, 100000):
            add(f"cmp.{op}.t{t}", "threshold",
                f"{op}({t}) preserves original count on matching keys only",
                un_node(op, t, leaf("c_boundary")))
    # k u64-max-like large threshold within meryl u32 domain check (meryl parses u64 threshold):
    add("cmp.greater_than.max_u32_threshold", "threshold",
        "greater-than with threshold 4294967295 on small counts",
        un_node("greater-than", 4294967295, leaf("c_boundary")))

    # 3) Arithmetic ops on boundary counts (meryl non-wrapping domain).
    for x in (0, 1, 2, 3, 4, 10):
        add(f"arith.increase.x{x}", "arith", f"increase({x}) exact addition", un_node("increase", x, leaf("c_boundary")))
    for x in (0, 1, 3, 5, 16, 256, 65535, 65536, 70000, 70001):
        add(f"arith.decrease.x{x}", "arith", f"decrease({x}) drops results <= 0", un_node("decrease", x, leaf("c_boundary")))
    for x in (0, 1, 2, 3, 10, 100):
        # multiply x=100 on count 70000 = 7e6 (< u32 max 4.29e9), safe in meryl u32 domain.
        add(f"arith.multiply.x{x}", "arith", f"multiply({x}) exact product without wrap", un_node("multiply", x, leaf("c_boundary")))
    for x in (1, 2, 3, 4, 7, 16, 255, 256, 65535, 70000, 100000):
        add(f"arith.divide.x{x}", "arith", f"divide({x}) floor division dropping count < X",
            un_node("divide", x, leaf("c_boundary")))
    for x in (1, 2, 3, 4, 5, 7, 10, 16, 100, 255, 256, 1000, 65535, 70000, 100000):
        add(f"arith.divide_round.x{x}", "arith",
            f"divide-round({x}) half-up rounding with count < X -> 1",
            un_node("divide-round", x, leaf("c_boundary")))
    for x in (1, 2, 3, 5, 7, 16, 255, 256, 65535, 65536, 100000):
        add(f"arith.modulo.x{x}", "arith", f"modulo({x}) dropping exact multiples",
            un_node("modulo", x, leaf("c_boundary")))

    # Non-canonical unary operator checks (preserves forward k-mer strands).
    for op, param in (("less-than", 4), ("at-least", 3), ("increase", 7), ("decrease", 4),
                      ("multiply", 3), ("divide", 3), ("divide-round", 4), ("modulo", 4)):
        add(f"noncanonical.{op}", "noncanonical", f"non-canonical {op}({param})",
            un_node(op, param, leaf("nc_a")))

    # 4) Divergence cases (meryl observed behaviour differs from locked SPEC).
    # Zero divisors: meryl rc=0 empty output; SPEC rc=2 USAGE_ERROR.
    for op in ("divide", "divide-round", "modulo"):
        add(f"divergence.{op}.zero_divisor", "divergence",
            f"{op}(0) is a static usage error in SPEC but rc=0 empty in meryl",
            un_node(op, 0, leaf("c_boundary")),
            expect_agree=False, div="zero_divisor_usage_error")

    # u32 wrap cases: multiply/increase wrapping past 2^32-1 and wrapping to 0 (dropped by meryl).
    add("divergence.multiply.u32_wrap_overflow", "divergence",
        "multiply(65536) overflows u32 for boundary counts >= 65536 (65536*65536 wraps to 0 in meryl)",
        un_node("multiply", 65536, leaf("c_boundary")),
        expect_agree=False, div="u32_wrap_vs_u64_exact")
    add("divergence.multiply.u32_wrap_to_zero_drops_key_in_meryl", "divergence",
        "multiply(65536) wraps 65536*65536 = 2^32 to 0 in meryl (key dropped) vs exact 4294967296 in SPEC",
        un_node("multiply", 65536, leaf("c_pow2")),
        expect_agree=False, div="u32_wrap_vs_u64_exact")
    add("divergence.increase.u32_wrap", "divergence",
        "increase(4294967295) wraps modulo 2^32 in meryl but exact u64 in SPEC",
        un_node("increase", 4294967295, leaf("c_boundary")),
        expect_agree=False, div="u32_wrap_vs_u64_exact")
    add("divergence.increase.wrap_to_zero_drops_in_meryl", "divergence",
        "increase(4294967295) on count 1 wraps to 0 (key dropped by meryl) vs 4294967296 in SPEC",
        un_node("increase", 4294967295, leaf("c_singletons")),
        expect_agree=False, div="u32_wrap_vs_u64_exact")
    add("divergence.increase.constant_wrap_2p32_plus", "divergence",
        "increase with constant 4294967297 (2^32+1) wraps in meryl u32 vs exact u64 sum",
        un_node("increase", 4294967297, leaf("c_only_1")),
        expect_agree=False, div="u32_wrap_vs_u64_exact")

    # Canonical mixing: meryl allows (rc=0), SPEC rejects with rc=4 INPUT_INVALID.
    add("divergence.canonical_mix.rejected_by_spec", "divergence",
        "mixing canonical and count-forward inputs is rejected by SPEC (rc=4) but combined by meryl (rc=0)",
        set_node("union-sum", leaf("c_a"), leaf("nc_a")),
        expect_agree=False, div="canonical_mix_rejected")

    # 5) Validation & error behaviour (both meryl and SPEC reject; meryl rc=1, SPEC exact rc).
    # Unary-with-2-inputs AST is invalid per SPEC validate_ast and meryl checkInputs.
    bad_unary = {"op": "less-than", "param": 5, "args": [leaf("c_a"), leaf("c_b")]}
    specs.append({
        "id": "validation.unary_with_two_inputs",
        "group": "validation",
        "description": "unary filter given two DB inputs is rejected (both meryl checkInputs and SPEC rc=2)",
        "ast": bad_unary,
        "expect_agree": True,
        "div": None,
    })
    specs.append({
        "id": "validation.k_mismatch.two_dbs",
        "group": "validation",
        "description": "k=7 DB combined with k=5 DB is rejected (meryl ERROR kmer size mismatch, SPEC rc=4)",
        "ast": set_node("union-sum", leaf("c_a"), leaf("c_k5")),
        "expect_agree": True,
        "div": None,
    })

    # 6) Composite nested AST cases evaluated by meryl bracket command trees.
    compose_asts = [
        ("compose.sum.then.greater_than",
         un_node("greater-than", 5, set_node("sum", leaf("c_a"), leaf("c_b")))),
        ("compose.intersect.then.at_least",
         un_node("at-least", 3, set_node("intersect", leaf("c_a"), leaf("c_b"), leaf("c_c")))),
        ("compose.union_min.mixed_missing",
         un_node("equal-to", 70000, set_node("union-min", leaf("c_high_sparse"), leaf("c_a"), leaf("c_other_sparse")))),
        ("compose.subtract.then.clamp_free_decrease",
         un_node("decrease", 2, set_node("subtract", leaf("c_a"), leaf("c_b"), leaf("c_c")))),
        ("compose.symdiff.then.divide_round",
         un_node("divide-round", 3, set_node("symmetric-difference", leaf("c_a"), leaf("c_b"), leaf("c_c")))),
        ("compose.difference.of_union_and_intersect",
         set_node("difference", set_node("sum", leaf("c_a"), leaf("c_b")), set_node("intersect", leaf("c_c"), leaf("c_d")))),
        ("compose.intersect_min.over_three_transformed",
         set_node("intersect-min",
                  un_node("increase", 3, leaf("c_a")),
                  un_node("multiply", 2, leaf("c_b")),
                  leaf("c_c"))),
        ("compose.subtract.with_modulo_remainder",
         set_node("subtract",
                  un_node("multiply", 5, leaf("c_a")),
                  un_node("modulo", 7, leaf("c_b")))),
        ("compose.deep.five_levels",
         un_node("not-equal-to", 4,
                 un_node("at-most", 1000,
                         un_node("increase", 1,
                                 set_node("union-min",
                                          un_node("less-than", 20, leaf("c_boundary")),
                                          un_node("at-least", 3, leaf("c_a"))))))),
        ("compose.noncanonical.filter_and_arith",
         un_node("greater-than", 6,
                 set_node("sum", leaf("nc_a"), un_node("increase", 2, leaf("nc_b"))))),
    ]
    for cid, ast in compose_asts:
        add(cid, "compose", f"nested meryl bracket tree evaluation: {cid}", ast, expect_agree=True)

    specs.sort(key=lambda s: s["id"])
    ids = [s["id"] for s in specs]
    assert len(ids) == len(set(ids)), "duplicate case ids"
    return specs


def build_spec_only_cases() -> tuple[dict, list]:
    """SPEC-only cases covering exact u64 counts meryl cannot store (> u32::MAX)
    plus `--clamp-min`, arity/depth static guards and non-mutating error safety."""
    big_k = 7
    u32m = (1 << 32) - 1
    profiles = {
        "big1": {"k": big_k, "canonical": True, "counts": {KEYS[0]: 5_000_000_000, KEYS[1]: 2, KEYS[2]: 3}},
        "big2": {"k": big_k, "canonical": True, "counts": {KEYS[0]: 4_294_967_295, KEYS[1]: 5, KEYS[3]: 9}},
        "big3": {"k": big_k, "canonical": True, "counts": {KEYS[0]: U64_MAX - 10, KEYS[1]: 10, KEYS[4]: 7}},
        "big_half": {"k": big_k, "canonical": True, "counts": {KEYS[0]: U64_MAX // 2 + 1, KEYS[1]: 5}},
        "small": {"k": big_k, "canonical": True, "counts": {KEYS[0]: 3, KEYS[1]: 4, KEYS[2]: 1, KEYS[5]: 8}},
        "nc_mismatch": {"k": big_k, "canonical": False, "counts": {KEYS[0]: 2}},
        "k5_profile": {"k": 5, "canonical": True, "counts": {"AAAAA": 1}},
        "deep_leaf": {"k": big_k, "canonical": True, "counts": {KEYS[0]: 4}},
    }

    cases: list = []

    def add(cid: str, desc: str, ast: dict, extra_profiles: dict | None = None):
        merged = dict(profiles)
        if extra_profiles:
            merged.update(extra_profiles)
        cases.append({
            "id": cid,
            "description": desc,
            "ast": ast,
            "profiles": merged,
            "spec_expected": eval_spec_ast(ast, merged),
        })

    # Exact u64 arithmetic above u32::MAX (Phase 20 5e9 contract).
    add("u64.exact.sum_5e9_plus_4294967295", "sum exceeds 2^32 and remains exact in u64",
        set_node("sum", leaf("big1"), leaf("big2")))
    add("u64.exact.intersect_sum_5e9", "intersect-sum exact > u32::MAX",
        set_node("intersect-sum", leaf("big1"), leaf("big2")))
    add("u64.exact.increase_over_u32", "increase on 5e9 count stays exact u64",
        un_node("increase", 1_000_000_000, leaf("big1")))
    add("u64.exact.multiply_over_u32", "multiply by 5e9 scale",
        un_node("multiply", 3, leaf("big1")))
    add("u64.exact.divide_and_round_over_u32", "divide-round on 5e9 count exact integer rounding",
        un_node("divide-round", 7, un_node("multiply", 1_000_000_000, leaf("small"))))
    add("u64.exact.subtract_across_huge_counts", "subtract large counts with exact u64 difference",
        set_node("subtract", leaf("big1"), leaf("big2")))
    add("u64.exact.union_min_over_u32", "union-min keeps large counts when key missing elsewhere",
        set_node("union-min", leaf("big1"), leaf("big2")))

    # True u64 overflow -> rc=5 OVERFLOW (no wrap, no panic, no partial output).
    add("u64.overflow.sum_u64_max_plus", "u64 checked addition overflow returns rc=5 OVERFLOW",
        set_node("sum", leaf("big3"), leaf("big1")))
    add("u64.overflow.intersect_sum", "u64 intersect-sum overflow on two non-overflowing leaves returns rc=5 OVERFLOW",
        set_node("intersect-sum", leaf("big_half"), leaf("big_half")))
    add("u64.overflow.increase", "increase past u64::MAX returns rc=5 OVERFLOW",
        un_node("increase", 100, leaf("big3")))
    add("u64.overflow.multiply", "multiply past u64::MAX returns rc=5 OVERFLOW",
        un_node("multiply", 3, leaf("big3")))
    add("u64.overflow.divide_round_no_false_overflow", "divide-round near u64::MAX uses non-overflowing round math",
        un_node("divide-round", 2, leaf("big3")))

    # --clamp-min behaviour (meryl has no --clamp-min option).
    add("clamp.subtract_default_drops_vs_clamp_keeps_one", "subtract default drops <=0; clamp_min emits 1",
        set_node("subtract", leaf("small"), leaf("big2"), clamp_min=True))
    add("clamp.decrease_clamp_keeps_one", "decrease clamp_min clamps to minimum DB count 1",
        un_node("decrease", 5, leaf("small"), clamp_min=True))
    add("clamp.decrease_zero_not_clamped_when_positive", "decrease(0) keeps counts >= 1 unchanged even with clamp",
        un_node("decrease", 0, leaf("small"), clamp_min=True))

    # Static usage guards (rc=2 USAGE_ERROR) and compatibility errors (rc=4 INPUT_INVALID).
    add("usage.nary_zero_inputs_rejected", "N-ary op with zero inputs rejected with rc=2",
        {"op": "sum", "args": []})
    add("usage.unary_zero_inputs_rejected", "unary op with zero inputs rejected with rc=2",
        {"op": "divide", "param": 2, "args": []})
    add("usage.subtract_forbids_param_key", "subtract with stray param field rejected",
        {"op": "subtract", "param": 3, "args": [leaf("small"), leaf("big2")]})
    add("usage.comparison_param_negative_rejected", "negative threshold rejected with rc=2",
        {"op": "greater-than", "param": -1, "args": [leaf("small")]})
    add("usage.arith_param_bool_rejected", "boolean param not accepted as integer u64",
        {"op": "multiply", "param": True, "args": [leaf("small")]})
    add("usage.arith_param_above_u64_rejected", "param > u64::MAX rejected with rc=2",
        {"op": "increase", "param": U64_MAX + 1, "args": [leaf("small")]})
    add("usage.divide_round_zero_statically_rejected", "divide-round(0) rejected before touching inputs",
        un_node("divide-round", 0, leaf("small")))
    add("usage.unknown_op_rejected", "unknown operator rejected with rc=2",
        {"op": "median", "args": [leaf("small"), leaf("big2")]})
    add("compat.k_mismatch_rejected_rc4", "k mismatch across leaves returns rc=4 INPUT_INVALID",
        set_node("sum", leaf("small"), leaf("k5_profile")))
    add("compat.canonical_mismatch_rejected_rc4", "canonical mismatch returns rc=4 INPUT_INVALID",
        set_node("sum", leaf("small"), leaf("nc_mismatch")))
    add("compat.missing_profile_rejected_rc4", "nonexistent leaf reference returns rc=4 INPUT_INVALID",
        {"db": "does_not_exist"})

    # Arity N=256 accepted, N=257 rejected with rc=2.
    many_args = [leaf("small") for _ in range(256)]
    add("arity.nary_256_inputs_accepted", "N=256 n-ary sum is within MAX_NARY_INPUTS",
        set_node("sum", *many_args))
    many_args_over = [leaf("small") for _ in range(257)]
    add("arity.nary_257_inputs_rejected", "N=257 exceeds MAX_NARY_INPUTS=256 -> rc=2",
        set_node("sum", *many_args_over))

    # AST depth boundary 128 accepted, 129 rejected with rc=2.
    def nest_unary(levels: int) -> dict:
        n = leaf("deep_leaf")
        for _ in range(levels):
            n = un_node("increase", 1, n)
        return n

    # depth: leaf at level levels+1 -> levels=127 gives leaf depth 128 (allowed); levels=128 gives depth 129.
    add("depth.ast_leaf_at_depth_128_accepted", "AST with leaf at depth 128 passes static validation",
        nest_unary(127))
    add("depth.ast_leaf_at_depth_129_rejected", "AST with leaf at depth 129 rejected with rc=2 USAGE_ERROR",
        nest_unary(128))

    # Error determinism / short-circuit order (static usage error beats data-dependent overflow;
    # left-to-right operand evaluation returns first error).
    add("order.static_usage_beats_overflow", "static X=0 usage error wins over child u64 overflow",
        un_node("divide", 0, set_node("sum", leaf("big3"), leaf("big1"))))
    add("order.leftmost_error_first", "left child overflow reported before right child (both OVERFLOW here but deterministic)",
        set_node("sum", un_node("multiply", 4, leaf("big3")), un_node("multiply", 5, leaf("big1"))))

    cases.sort(key=lambda c: c["id"])
    return profiles, cases


def build_similarity_cases(oracle: MerylOracle) -> list:
    oracle.jf_bin = getattr(oracle, "jf_bin_path", "") or ""
    if not oracle.jf_bin:
        raise RuntimeError("jellyfish binary path required to cross-check similarity golden")

    a_spec = build_profile_definitions()["c_a"]
    b_spec = build_profile_definitions()["c_b"]
    a_nc = build_profile_definitions()["nc_a"]
    b_nc = build_profile_definitions()["nc_b"]
    c_empty = build_profile_definitions()["c_empty"]

    pair_specs = [
        ("overlap_2way", a_spec, b_spec, True),
        ("noncanonical_pair", a_nc, b_nc, False),
        ("identical_sets", a_spec, a_spec, True),
        ("empty_left", c_empty, a_spec, True),
        ("both_empty", c_empty, c_empty, True),
        ("disjoint_sets", build_profile_definitions()["c_singletons"], build_profile_definitions()["c_disjoint"], True),
    ]

    cases = []
    for idx, (label, sa, sb, canonical) in enumerate(pair_specs):
        # Build JF DBs from the FASTA files meryl oracle already wrote (exact same sequences).
        fa_a = oracle.work_dir / f"sim_{idx}_a.fa"
        fa_b = oracle.work_dir / f"sim_{idx}_b.fa"
        k = sa["k"]
        assert sb["k"] == k
        for fa, spec in ((fa_a, sa), (fa_b, sb)):
            records = []
            for idx_k, (key, c) in enumerate(sorted(spec["counts"].items())):
                if c > 0:
                    seq = (key + "N" * k) * c
                    wrapped = "\n".join(seq[j : j + 80] for j in range(0, len(seq), 80))
                    records.append(f">k{idx_k}\n{wrapped}")
            body = "\n".join(records) + "\n" if records else f">empty\n{'N' * (k * 2)}\n"
            fa.write_text(body)

        jf_a = str(oracle.work_dir / f"sim_{idx}_a.jf")
        jf_b = str(oracle.work_dir / f"sim_{idx}_b.jf")
        for jf_out, fa in ((jf_a, fa_a), (jf_b, fa_b)):
            cmd = [oracle.jf_bin, "count", "-C", "-m", str(k), "-s", "100000", "-t", "4", "-o", jf_out, str(fa)]
            r = _run_checked(cmd, oracle.work_dir, timeout=60)
            assert r.returncode == 0, (r.stderr, cmd)

        # Ground truth for similarity = verified JF DB contents (`jellyfish dump`).
        jf_verified: dict[str, dict[str, int]] = {}
        for side, jf_path, spec in (("A", jf_a, sa), ("B", jf_b, sb)):
            d = _run_checked([oracle.jf_bin, "dump", "-c", "-t", jf_path], oracle.work_dir, timeout=60)
            assert d.returncode == 0, d.stderr[-300:]
            got: dict[str, int] = {}
            for line in d.stdout.splitlines():
                ps = line.split()
                if len(ps) >= 2:
                    key = ps[0]
                    nk = canon_key(key)
                    got[nk] = got.get(nk, 0) + int(ps[1])
            exp = {}
            for key, c in spec["counts"].items():
                if c > 0:
                    ck = canon_key(key)
                    exp[ck] = exp.get(ck, 0) + c
            assert set(got) == set(exp), f"JF DB key set mismatch for {label} side {side}"
            jf_verified[side] = got

        # JF merge -j runs on non-empty A,B; empty-domain cases have no JF string and use exact rational.
        jf_lines = {}
        if sa["counts"] and sb["counts"]:
            out_txt = oracle.work_dir / f"sim_j_{idx}.txt"
            if out_txt.exists():
                out_txt.unlink()
            r = _run_checked([oracle.jf_bin, "merge", "-j", "-o", str(out_txt), jf_a, jf_b], oracle.work_dir, timeout=60)
            assert r.returncode == 0, r.stderr[-500:]
            for line in out_txt.read_text().splitlines():
                ps = line.split()
                if len(ps) == 2:
                    jf_lines[ps[0]] = ps[1]

        ca = jf_verified["A"]
        cb = jf_verified["B"]
        for metric in SIMILARITY_METRICS:
            res = eval_similarity_spec(metric, ca, cb)
            fval = res["ratio"]["num"] / res["ratio"]["den"]
            jf_observed = None
            if metric == "jaccard" and "Jaccard" in jf_lines:
                jf_observed = jf_lines["Jaccard"]
                assert abs(float(jf_observed) - fval) <= 1e-5, (metric, jf_observed, fval)
            if metric == "weighted-jaccard" and "wJaccard" in jf_lines:
                jf_observed = jf_lines["wJaccard"]
                assert abs(float(jf_observed) - fval) <= 1e-5, (metric, jf_observed, fval)
            cases.append({
                "id": f"sim.{label}.{metric}",
                "inputs": {"A": ca, "B": cb, "k": k, "canonical": canonical},
                "metric": metric,
                "spec_expected_ratio": res["ratio"],
                "jf_merge_j_observed": jf_observed,
            })
    cases.sort(key=lambda c: c["id"])
    return cases


def canonical_json_bytes(obj) -> bytes:
    return (json.dumps(obj, sort_keys=True, indent=2, ensure_ascii=False) + "\n").encode("utf-8")


def generate_golden(meryl_bin: str, jf_bin: str, work_dir: Path) -> dict:
    assert_keys_rc_disjoint()
    oracle = MerylOracle(meryl_bin, work_dir)
    oracle.jf_bin_path = str(Path(jf_bin).resolve()) if jf_bin else ""
    if not oracle.jf_bin_path or not Path(oracle.jf_bin_path).exists():
        raise RuntimeError("jellyfish binary is required for 21a similarity golden cross-check")

    definitions = build_profile_definitions()
    for name in sorted(definitions):
        oracle.build_profile(name, definitions[name])

    profile_specs_sorted = {
        name: oracle.profile_specs[name] for name in sorted(oracle.profile_specs)
    }

    case_specs = build_case_specs(profile_specs_sorted)
    meryl_cases = []
    for idx, item in enumerate(case_specs):
        ast = item["ast"]
        meryl_rc, meryl_out, meryl_err = oracle.eval_meryl_ast(ast, f"c{idx:04d}")
        spec_expected = eval_spec_ast(ast, profile_specs_sorted)

        if spec_expected["status"] == "ok":
            agrees = (meryl_rc == 0 and meryl_out == spec_expected["output"])
        else:
            agrees = (meryl_rc != 0)

        if agrees != item["expect_agree"]:
            raise AssertionError(
                f"Golden case {item['id']} agreement expectation mismatch: "
                f"expected agree={item['expect_agree']} but computed {agrees}. "
                f"meryl_rc={meryl_rc} meryl_err={meryl_err}\n"
                f"spec={str(spec_expected)[:400]}\n"
                f"meryl_out={str(meryl_out)[:400]}"
            )
        if item["expect_agree"]:
            if item["div"] is not None:
                raise AssertionError(f"unexpected div code on agreeing case {item['id']}")
        else:
            if item["div"] not in DIVERGENCE_REASONS:
                raise AssertionError(f"missing/invalid divergence code on {item['id']}: {item['div']}")

        record = {
            "id": item["id"],
            "group": item["group"],
            "description": item["description"],
            "ast": ast,
            "meryl_rc": meryl_rc,
            "meryl_output": meryl_out,
            "spec_expected": spec_expected,
            "meryl_agrees_with_spec": agrees,
        }
        if meryl_err is not None:
            record["meryl_error_summary"] = meryl_err
        if not agrees:
            record["divergence_reason"] = item["div"]
        meryl_cases.append(record)

    spec_only_profiles, spec_only_cases = build_spec_only_cases()
    similarity_cases = build_similarity_cases(oracle)

    # Compute machine-checkable operator coverage from cases actually present.
    covered_ops = set()
    for rec in meryl_cases:
        for op in iter_ops_in_ast(rec["ast"]):
            covered_ops.add(op)
    expected_meryl_covered = set(SET_OPS) | set(COMPARISON_OPS) | set(ARITHMETIC_OPS)
    missing = expected_meryl_covered - covered_ops
    assert not missing, f"missing meryl golden operator coverage: {sorted(missing)}"

    meta = {
        "schema_version": SCHEMA_VERSION,
        "spec_id": SPEC_ID,
        "spec_doc": "docs/algebra-semantics-spec.md",
        "meryl_version": oracle.version_text,
        "meryl_binary_sha256": oracle.binary_sha256,
        "meryl_binary_arch_note": "linux-aarch64 bioconda meryl-1.4.2-h59c66c8_0",
        "jf_version_output": _run_checked([oracle.jf_bin_path, "--version"], work_dir, timeout=30).stdout.strip(),
        "max_ast_depth": MAX_AST_DEPTH,
        "max_nary_inputs": MAX_NARY_INPUTS,
        "counting_invariant": "output keys are sorted unique and every emitted count is >= 1 (u64); zero results are omitted",
    }

    return {
        "meta": meta,
        "profiles": profile_specs_sorted,
        "meryl_cases": meryl_cases,
        "spec_only_cases": spec_only_cases,
        "similarity_cases": similarity_cases,
    }


def iter_ops_in_ast(node: dict):
    if "op" in node:
        yield node["op"]
        for ch in node["args"]:
            yield from iter_ops_in_ast(ch)


def parse_args(argv=None):
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    mode = p.add_mutually_exclusive_group(required=True)
    mode.add_argument("--generate", action="store_true", help="run meryl and write golden JSON")
    mode.add_argument("--check", action="store_true", help="re-run meryl and verify committed golden JSON")
    p.add_argument("--meryl-bin", default=None, help="path to meryl binary (default: MERYL_BIN env or 'meryl' on PATH)")
    p.add_argument("--jf-bin", default=None, help="path to jellyfish binary (default: JELLYFISH_BIN env or 'jellyfish' on PATH)")
    p.add_argument("--golden", default=str(DEFAULT_GOLDEN_PATH), help="golden JSON file path")
    p.add_argument("--work-dir", default=None, help="temporary work directory (default: auto-created under system temp)")
    p.add_argument("--keep-work-dir", action="store_true", help="do not delete work directory on exit")
    return p.parse_args(argv)


def main(argv=None) -> int:
    args = parse_args(argv)
    meryl_bin = args.meryl_bin or __import__("os").environ.get("MERYL_BIN") or shutil.which("meryl")
    jf_bin = args.jf_bin or __import__("os").environ.get("JELLYFISH_BIN") or shutil.which("jellyfish")
    if not meryl_bin or not Path(meryl_bin).exists():
        print("error: meryl binary not found; pass --meryl-bin or set MERYL_BIN", file=sys.stderr)
        return 2
    if not jf_bin or not Path(jf_bin).exists():
        print("error: jellyfish binary not found; pass --jf-bin or set JELLYFISH_BIN", file=sys.stderr)
        return 2

    golden_path = Path(args.golden)
    cleanup_work = False
    if args.work_dir:
        work_dir = Path(args.work_dir)
        work_dir.mkdir(parents=True, exist_ok=True)
    else:
        work_dir = Path(tempfile.mkdtemp(prefix="p21a_meryl_golden_"))
        cleanup_work = not args.keep_work_dir

    try:
        doc = generate_golden(str(meryl_bin), str(jf_bin), work_dir)
        payload = canonical_json_bytes(doc)
        if args.generate:
            golden_path.parent.mkdir(parents=True, exist_ok=True)
            golden_path.write_bytes(payload)
            print(
                f"wrote {golden_path} ({len(payload)} bytes): "
                f"{len(doc['meryl_cases'])} meryl cases, "
                f"{len(doc['spec_only_cases'])} spec-only cases, "
                f"{len(doc['similarity_cases'])} similarity cases",
                flush=True,
            )
            n_div = sum(1 for c in doc["meryl_cases"] if not c["meryl_agrees_with_spec"])
            print(f"meryl cases agreeing with SPEC: {len(doc['meryl_cases']) - n_div}, explicit divergences: {n_div}", flush=True)
            return 0

        # --check: compare committed vs freshly computed against live meryl 1.4.2.
        if not golden_path.exists():
            print(f"error: golden file missing: {golden_path}", file=sys.stderr)
            return 1
        committed_bytes = golden_path.read_bytes()
        committed = json.loads(committed_bytes.decode("utf-8"))
        if committed.get("meta", {}).get("meryl_version") != doc["meta"]["meryl_version"]:
            print(f"error: meryl version mismatch: committed={committed.get('meta', {}).get('meryl_version')} live={doc['meta']['meryl_version']}", file=sys.stderr)
            return 1
        if committed_bytes != payload:
            # Show concise diff location for debugging.
            cb = committed_bytes.decode("utf-8").splitlines()
            nb = payload.decode("utf-8").splitlines()
            diffs = [(i, cb[i] if i < len(cb) else "<EOF>", nb[i] if i < len(nb) else "<EOF>")
                     for i in range(max(len(cb), len(nb))) if (cb[i] if i < len(cb) else None) != (nb[i] if i < len(nb) else None)]
            print(f"error: golden regeneration is not byte-identical ({len(diffs)} differing lines); first 10:", file=sys.stderr)
            for i, a, b in diffs[:10]:
                print(f"  line {i + 1}: committed={a!r} live={b!r}", file=sys.stderr)
            return 1
        print(f"OK: golden {golden_path} reproduces byte-for-byte on {doc['meta']['meryl_version']} ({len(doc['meryl_cases'])} meryl cases)", flush=True)
        return 0
    finally:
        if cleanup_work and work_dir.exists():
            shutil.rmtree(work_dir, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
