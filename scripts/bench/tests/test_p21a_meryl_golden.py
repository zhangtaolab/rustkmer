"""Stdlib unittest suite for Phase 21a meryl golden and algebra SPEC evaluator.

Runs on all CI platforms without meryl installed. Live meryl 1.4.2 byte-identical
regeneration runs locally via `--check` and is also testable through unittest with
`RUSTKMER_P21A_LIVE_MERYL=1 MERYL_BIN=... JELLYFISH_BIN=...`.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import unittest
from pathlib import Path

from scripts.bench import p21a_meryl_golden as g


REPO_ROOT = Path(__file__).resolve().parents[3]
GOLDEN_PATH = REPO_ROOT / "tests" / "fixtures" / "algebra" / "p21a_meryl_golden.json"


def _is_int_u64_strict(v) -> bool:
    return isinstance(v, int) and not isinstance(v, bool) and 0 <= v <= g.U64_MAX


class P21aGoldenAndSpecTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.raw = GOLDEN_PATH.read_bytes()
        cls.doc = json.loads(cls.raw.decode("utf-8"))

    def test_golden_is_canonical_json_with_expected_meta(self):
        self.assertEqual(g.canonical_json_bytes(self.doc), self.raw)
        meta = self.doc["meta"]
        self.assertEqual(meta["schema_version"], 1)
        self.assertEqual(meta["spec_id"], "rustkmer-algebra-semantics-v1")
        self.assertEqual(meta["meryl_version"], "meryl 1.4.2")
        self.assertEqual(
            meta["meryl_binary_sha256"],
            "9c080f1b6f8c556010b4133099fc9299aabd81a1861b50082b5bbaa17f5a668d",
        )
        self.assertEqual(meta["max_ast_depth"], 128)
        self.assertEqual(meta["max_nary_inputs"], 256)

    def test_reference_evaluator_matches_every_golden_expected(self):
        for case in self.doc["meryl_cases"]:
            with self.subTest(case=case["id"]):
                got = g.eval_spec_ast(case["ast"], self.doc["profiles"])
                self.assertEqual(got, case["spec_expected"])
                self._assert_valid_spec_expected_shape(case["spec_expected"])
        for case in self.doc["spec_only_cases"]:
            with self.subTest(case=case["id"]):
                got = g.eval_spec_ast(case["ast"], case["profiles"])
                self.assertEqual(got, case["spec_expected"])
                self._assert_valid_spec_expected_shape(case["spec_expected"])
        for case in self.doc["similarity_cases"]:
            with self.subTest(case=case["id"]):
                a = case["inputs"]["A"]
                b = case["inputs"]["B"]
                ratio = g.eval_similarity_spec(case["metric"], a, b)["ratio"]
                self.assertEqual(ratio, case["spec_expected_ratio"])
                self.assertGreater(ratio["den"], 0)
                if case["jf_merge_j_observed"] is not None:
                    jf = float(case["jf_merge_j_observed"])
                    exact = ratio["num"] / ratio["den"]
                    self.assertLessEqual(abs(jf - exact), 1e-5)

    def _assert_valid_spec_expected_shape(self, exp):
        self.assertIn(exp["status"], ("ok", "error"))
        if exp["status"] == "ok":
            keys = []
            for row in exp["output"]:
                self.assertEqual(len(row), 2)
                k, c = row
                self.assertIsInstance(k, str)
                self.assertTrue(_is_int_u64_strict(c) and c >= 1, f"bad count {c!r}")
                keys.append(k)
            self.assertEqual(keys, sorted(set(keys)), "output keys must be sorted unique")
        else:
            self.assertTrue(_is_int_u64_strict(exp["exit_code"]))
            self.assertIn(exp["exit_code"], (2, 4, 5))
            self.assertIn(exp["error_code"], ("USAGE_ERROR", "INPUT_INVALID", "OVERFLOW"))

    def test_coverage_and_controlled_divergences(self):
        expected_ops = set(g.SET_OPS) | set(g.COMPARISON_OPS) | set(g.ARITHMETIC_OPS)
        seen_ops = set()
        ids = set()
        div_seen = set()
        agreeing_by_op = set()

        def walk(node):
            if "op" in node:
                seen_ops.add(node["op"])
                for ch in node["args"]:
                    walk(ch)

        for case in self.doc["meryl_cases"]:
            cid = case["id"]
            self.assertNotIn(cid, ids)
            ids.add(cid)
            walk(case["ast"])
            self.assertIs(type(case["meryl_agrees_with_spec"]), bool)
            self.assertIs(type(case["meryl_rc"]), int)
            if case["meryl_agrees_with_spec"]:
                self.assertNotIn("divergence_reason", case)
                if case["spec_expected"]["status"] == "ok":
                    self.assertEqual(case["meryl_rc"], 0)
                    self.assertEqual(case["meryl_output"], case["spec_expected"]["output"])
                    ops_here = set()
                    for op in g.iter_ops_in_ast(case["ast"]):
                        ops_here.add(op)
                    agreeing_by_op.update(ops_here)
            else:
                div = case.get("divergence_reason")
                self.assertIn(div, g.DIVERGENCE_REASONS)
                div_seen.add(div)

        self.assertTrue(expected_ops.issubset(seen_ops), f"missing ops: {expected_ops - seen_ops}")
        # Every one of the 23 canonical operators (with `sum` representing union-sum) must
        # have at least one meryl-executed case that AGREES with SPEC.
        canonical_23 = (set(g.CANONICAL_SET_OPS)) | set(g.COMPARISON_OPS) | set(g.ARITHMETIC_OPS)
        self.assertEqual(len(canonical_23), 23)
        self.assertTrue(
            canonical_23.issubset(agreeing_by_op),
            f"operators lacking meryl-verified agreeing cases: {canonical_23 - agreeing_by_op}",
        )
        self.assertEqual(div_seen, set(g.DIVERGENCE_REASONS))
        self.assertGreaterEqual(len(self.doc["meryl_cases"]), 250)

    def test_star_ambiguity_evidence_from_profiles(self):
        m_by_id = {c["id"]: c for c in self.doc["meryl_cases"]}
        profiles = self.doc["profiles"]

        # 3-input symmetric-difference excludes 3-of-3 and 2-of-3 keys.
        sd_case = m_by_id["ambiguity.symmetric_difference_3_of_3_excluded"]
        sd = dict((k, c) for k, c in sd_case["meryl_output"])
        m1 = profiles["c_m1"]["counts"]
        m2 = profiles["c_m2"]["counts"]
        m3 = profiles["c_m3"]["counts"]
        in_all3 = set(m1) & set(m2) & set(m3)
        self.assertTrue(in_all3)
        self.assertFalse(in_all3 & set(sd), "odd-multiplicity keys must be dropped by meryl")
        self.assertTrue(sd)

        # union-min ignores missing inputs.
        um = dict(m_by_id["ambiguity.union_min_ignores_missing_not_zero"]["meryl_output"])
        hs = profiles["c_high_sparse"]["counts"]
        os_ = profiles["c_other_sparse"]["counts"]
        for k, c0 in hs.items():
            exp = min(c0, os_[k]) if k in os_ else c0
            self.assertEqual(um[k], exp)
        only_in_hs_70k = [k for k in hs if hs[k] == 70000 and k not in os_]
        self.assertTrue(only_in_hs_70k, "fixture must have a 70000-count key absent from other input")
        self.assertEqual(um[only_in_hs_70k[0]], 70000, "missing input must NOT contribute 0 to union-min")

        # subtract drops <= 0 results.
        sub = dict(m_by_id["ambiguity.subtract_negative_and_zero_dropped"]["meryl_output"])
        ca = profiles["c_a"]["counts"]
        for k in ca:
            s = profiles["c_b"]["counts"].get(k, 0) + profiles["c_c"]["counts"].get(k, 0)
            if ca[k] > s:
                self.assertEqual(sub[k], ca[k] - s)
            else:
                self.assertNotIn(k, sub)

    def test_direct_spec_formula_unit_checks(self):
        # Hand-built tiny profiles independent of golden generation.
        prof = {
            "a": {"k": 5, "canonical": True, "counts": {"AAAAA": 5, "AAAAC": 3, "AAACA": 1}},
            "b": {"k": 5, "canonical": True, "counts": {"AAAAA": 2, "AAAAC": 3, "AACAA": 7}},
        }
        # sum -> union-sum alias equality
        r1 = g.eval_spec_ast({"op": "sum", "args": [{"db": "a"}, {"db": "b"}]}, prof)
        r2 = g.eval_spec_ast({"op": "union-sum", "args": [{"db": "a"}, {"db": "b"}]}, prof)
        self.assertEqual(r1, r2)
        self.assertEqual(dict(r1["output"]), {"AAAAA": 7, "AAAAC": 6, "AAACA": 1, "AACAA": 7})

        # divide-round ties half-up: 5/2 -> 3; count<X -> 1; X=1 identity.
        for x, expected in [
            (1, {"AAAAA": 5, "AAAAC": 3, "AAACA": 1}),
            (2, {"AAAAA": 3, "AAAAC": 2, "AAACA": 1}),
            (4, {"AAAAA": 1, "AAAAC": 1, "AAACA": 1}),
        ]:
            res = g.eval_spec_ast({"op": "divide-round", "param": x, "args": [{"db": "a"}]}, prof)
            self.assertEqual(dict(res["output"]), expected, f"divide-round {x}")

        # Comparison operators never synthesize missing keys and preserve count.
        le0 = g.eval_spec_ast({"op": "less-than", "param": 0, "args": [{"db": "a"}]}, prof)
        self.assertEqual(le0["output"], [])
        ge0 = g.eval_spec_ast({"op": "at-least", "param": 0, "args": [{"db": "a"}]}, prof)
        self.assertEqual(dict(ge0["output"]), prof["a"]["counts"])
        eq0 = g.eval_spec_ast({"op": "equal-to", "param": 0, "args": [{"db": "a"}]}, prof)
        self.assertEqual(eq0["output"], [])

        # Static usage validation precedes leaf compatibility and data overflow.
        bad_div0 = {"op": "divide", "param": 0, "args": [{"db": "missing_db"}]}
        r_bad = g.eval_spec_ast(bad_div0, prof)
        self.assertEqual(r_bad, {"status": "error", "exit_code": 2, "error_code": "USAGE_ERROR"})

        # Depth boundary exactly 128 vs 129.
        n = {"db": "a"}
        for _ in range(127):
            n = {"op": "increase", "param": 1, "args": [n]}
        ok128 = g.eval_spec_ast(n, prof)
        self.assertEqual(ok128["status"], "ok")
        n129 = {"op": "increase", "param": 1, "args": [n]}
        self.assertEqual(
            g.eval_spec_ast(n129, prof),
            {"status": "error", "exit_code": 2, "error_code": "USAGE_ERROR"},
        )

        # Similarity formulas on small exact examples.
        a = {"AAAAA": 4, "AAAAC": 2}
        b = {"AAAAA": 1, "AAGAA": 5}
        rj = g.eval_similarity_spec("jaccard", a, b)["ratio"]
        self.assertEqual(rj, {"num": 1, "den": 3})
        rw = g.eval_similarity_spec("weighted-jaccard", a, b)["ratio"]
        self.assertEqual(rw, {"num": 1, "den": 11})  # min sum = 1+0+0=1, max sum = 4+2+5=11
        rc = g.eval_similarity_spec("containment-a-in-b", a, b)["ratio"]
        self.assertEqual(rc, {"num": 1, "den": 2})
        rempty = g.eval_similarity_spec("jaccard", {}, {})["ratio"]
        self.assertEqual(rempty, {"num": 0, "den": 1})

    def test_generator_ast_helpers_match_schema(self):
        # Ensure generator-produced AST leaves all use the unified `db` key.
        for case in self.doc["meryl_cases"]:
            self._assert_db_leaves(case["ast"])
        for case in self.doc["spec_only_cases"]:
            self._assert_db_leaves(case["ast"])

    def _assert_db_leaves(self, node):
        if "db" in node:
            self.assertEqual(set(node.keys()), {"db"})
            self.assertIsInstance(node["db"], str)
        else:
            self.assertIn("op", node)
            for ch in node["args"]:
                self._assert_db_leaves(ch)

    def test_live_meryl_regeneration_byte_identical(self):
        if os.environ.get("RUSTKMER_P21A_LIVE_MERYL") != "1":
            # Live meryl check is opt-in so CI platforms without meryl run this cleanly.
            return
        meryl_bin = os.environ.get("MERYL_BIN", "meryl")
        jf_bin = os.environ.get("JELLYFISH_BIN", "jellyfish")
        p = subprocess.run(
            [
                sys.executable,
                str(REPO_ROOT / "scripts" / "bench" / "p21a_meryl_golden.py"),
                "--check",
                "--meryl-bin",
                meryl_bin,
                "--jf-bin",
                jf_bin,
            ],
            cwd=str(REPO_ROOT),
            capture_output=True,
            text=True,
            timeout=900,
        )
        self.assertEqual(p.returncode, 0, f"stdout={p.stdout}\nstderr={p.stderr}")


if __name__ == "__main__":
    unittest.main()
