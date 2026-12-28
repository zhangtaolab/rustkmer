"""Unit tests for pure helpers and baseline checker in p22_interop_gates.py."""
from __future__ import annotations

import importlib.util
import json
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "p22_interop_gates.py"


def load_module():
    spec = importlib.util.spec_from_file_location("p22_interop_gates", SCRIPT)
    mod = importlib.util.module_from_spec(spec)
    assert spec.loader is not None
    spec.loader.exec_module(mod)
    return mod


class P22InteropGateHelpersTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.mod = load_module()

    def test_parse_kv_lines_ignores_comments_and_sums(self):
        text = "# header comment\nACGT\t5\n\nTTAA 3\nACGT\t2\n"
        self.assertEqual(self.mod.parse_kv_lines(text), {"ACGT": 7, "TTAA": 3})

    def test_canonical_seq(self):
        self.assertEqual(self.mod.canonical_seq("AAAA"), "AAAA")
        self.assertEqual(self.mod.canonical_seq("TTTT"), "AAAA")
        self.assertEqual(self.mod.canonical_seq("ACGT"), "ACGT")

    def test_make_sample_queries_counts_and_absent_keys(self):
        table = "ACGT"
        truth = {}
        for i in range(200):
            s = "".join(table[(i >> (2 * j)) & 3] for j in range(21))
            truth[s] = i + 1
        qs, exp = self.mod.make_sample_queries(truth, k=21, canonical=True, seed=7, n_present=50, n_absent=40)
        self.assertEqual(len(qs), 90)
        self.assertEqual(len(exp), 90)
        comp = str.maketrans("ACGT", "TGCA")
        for q, e in zip(qs[50:], exp[50:]):
            self.assertEqual(e, 0)
            self.assertNotIn(q, truth)
            self.assertNotIn(q.translate(comp)[::-1], truth)

    def test_check_baseline_requires_all_true(self):
        base = {
            "gate": self.mod.GATE_NAME,
            "all_pass": True,
            "g13_all_jf_pass": True,
            "g13_all_kmc_pass": True,
            "rk_binary_sha256_unchanged": True,
            "worktree_head": "deadbeef",
            "jf_cases": [{"pass": True} for _ in range(4)],
            "kmc_cases": [{"pass": True} for _ in range(5)],
        }
        with tempfile.TemporaryDirectory() as td:
            p = Path(td) / "b.json"
            p.write_text(json.dumps(base))
            self.assertTrue(self.mod.check_baseline(p))
            bad = dict(base)
            bad["kmc_cases"] = [{"pass": True}, {"pass": True}, {"pass": False}, {"pass": True}, {"pass": True}]
            p.write_text(json.dumps(bad))
            self.assertFalse(self.mod.check_baseline(p))


if __name__ == "__main__":
    unittest.main()
