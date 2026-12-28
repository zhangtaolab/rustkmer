"""Stdlib unit tests for the Phase 21d frozen label semantics golden and reference evaluator.

Runs in CI `benchmark.yml` via `python3 -m unittest discover -s scripts/bench/tests -t .`
without requiring meryl, Jellyfish or a compiled binary.
"""
from __future__ import annotations

import json
import random
import subprocess
import sys
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]
if str(REPO_ROOT) not in sys.path:
    sys.path.insert(0, str(REPO_ROOT))

from scripts.bench.p21d_label_golden import (  # noqa: E402
    DEFAULT_OUT,
    assert_eval_matches_brute,
    brute_force_label_sets,
    eval_label_ast,
    label_hex_encode,
    root_sample_lids,
)


class P21dLabelGoldenTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.golden = json.loads(DEFAULT_OUT.read_text(encoding="utf-8"))

    def test_cli_check_byte_reproducible_with_python311_and_current(self):
        for exe in ("python3", sys.executable):
            p = subprocess.run(
                [exe, str(REPO_ROOT / "scripts/bench/p21d_label_golden.py"), "--check"],
                cwd=str(REPO_ROOT),
                capture_output=True,
                text=True,
            )
            self.assertEqual(p.returncode, 0, f"--check failed for {exe}: {p.stderr}")

    def test_canonical_json_format(self):
        raw = DEFAULT_OUT.read_bytes()
        want = (json.dumps(self.golden, sort_keys=True, indent=2) + "\n").encode("utf-8")
        self.assertEqual(raw, want)
        meta = self.golden["meta"]
        self.assertEqual(meta["spec_id"], "rustkmer-algebra-label-semantics-v1")
        st = meta["self_verification"]
        self.assertGreaterEqual(st["cross_checked_21a_cases"], 300)
        self.assertGreaterEqual(st["random_2_to_25_input_brute_force_cases"], 500)

    def test_every_golden_case_matches_embedded_expectation_and_set_oracle(self):
        cases = self.golden["cases"]
        self.assertGreaterEqual(len(cases), 100)
        ok_count = 0
        seen_ids = set()
        for c in cases:
            self.assertNotIn(c["id"], seen_ids)
            seen_ids.add(c["id"])
            got = eval_label_ast(
                c["ast"],
                c["profiles"],
                labels_flag=c["labels_flag"],
                labels_out=c["labels_out"],
            )
            exp = c["spec_expected"]
            self.assertEqual(got["status"], exp["status"], f"{c['id']}: {got} vs {exp}")
            if exp["status"] == "ok":
                ok_count += 1
                self.assertEqual(got["output"], exp["output"], c["id"])
                self.assertEqual(got["labels"], exp["labels"], c["id"])
                self.assertEqual(got["n_samples"], exp["n_samples"], c["id"])
                self.assertEqual(got["root_samples"], exp["root_samples"], c["id"])
                # Cross-check every ok golden case against independent set-based oracle.
                bf = brute_force_label_sets(c["ast"], c["profiles"], labels_flag=c["labels_flag"])
                self.assertEqual(bf["output"], exp["output"], f"set oracle output mismatch {c['id']}")
            else:
                self.assertEqual(got["exit_code"], exp["exit_code"], c["id"])
                self.assertEqual(got["error_code"], exp["error_code"], c["id"])
        self.assertGreaterEqual(ok_count, 80)
        # Ensure boundary N_root = 64 and 65 byte encodings are present and distinct in width.
        widths = {n: label_hex_encode(1, n) for n in (1, 63, 64, 65, 128, 256)}
        self.assertEqual(len(widths[64][2:]), 16)
        self.assertEqual(len(widths[65][2:]), 18)
        self.assertEqual(len(widths[256][2:]), 64)

    def test_label_mode_root_leaf_dedup_and_unused_high_bit_rules(self):
        # Explicit micro-tests for SPEC §11 exact rules (independent from golden cases).
        profiles = {
            "a": {"k": 3, "canonical": True, "counts": {"AAA": 10, "AAC": 4}},
            "b": {"k": 3, "canonical": True, "counts": {"AAA": 7, "AAG": 2}},
        }
        # Pre-order: args[0]=b first -> sample 0 is b, sample 1 is a.
        ast = {"op": "label-or", "args": [{"db": "b"}, {"db": "a"}, {"db": "b"}]}
        res = eval_label_ast(ast, profiles)
        self.assertEqual(res["n_samples"], 2)
        self.assertEqual(res["root_samples"], ["db:b", "db:a"])
        # AAA: in b (bit0) and a (bit1) -> labels 0b11 = 3 -> count popcount = 2, hex bytes [0x03] -> "0x03"
        # AAC: only in a (bit1) -> label 0b10 = 2 -> popcount = 1, hex "0x02"
        # AAG: only in b (bit0) -> label 0b01 = 1 -> popcount = 1, hex "0x01"
        self.assertEqual(res["output"], [["AAA", 2], ["AAC", 1], ["AAG", 1]])
        self.assertEqual(
            res["labels"],
            [["AAA", 2, "0x03"], ["AAC", 1, "0x02"], ["AAG", 1, "0x01"]],
        )
        # Without --labels, label-or still defaults to popcount in .rkdb.
        self.assertEqual(got_pair(res, "AAA"), 2)

    def test_popcount_keeps_input_count_unless_labels_flag(self):
        profiles = {
            "s0": {"k": 3, "canonical": False, "counts": {"AAA": 100, "AAC": 50}},
            "s1": {"k": 3, "canonical": False, "counts": {"AAA": 7, "AAG": 3}},
        }
        ast = {"op": "popcount", "param": 2, "args": [{"op": "sum", "args": [{"db": "s0"}, {"db": "s1"}]}]}
        res = eval_label_ast(ast, profiles)
        # AAA in both samples (popcount 2 >= 2) -> keeps sum count 107; AAC/AAG popcount 1 dropped.
        self.assertEqual(res["output"], [["AAA", 107]])
        self.assertEqual(res["labels"], [["AAA", 2, "0x03"]])
        res_flag = eval_label_ast(ast, profiles, labels_flag=True)
        self.assertEqual(res_flag["output"], [["AAA", 2]])
        # K=0 keeps all, K>N gives empty rc=0.
        self.assertEqual(
            len(eval_label_ast({"op": "popcount", "param": 0, "args": [ast["args"][0]]}, profiles)["output"]),
            3,
        )
        empty = eval_label_ast({"op": "popcount", "param": 3, "args": [ast["args"][0]]}, profiles)
        self.assertEqual(empty["status"], "ok")
        self.assertEqual(empty["output"], [])

    def test_random_2_to_25_input_label_trees_against_set_brute_oracle(self):
        rng = random.Random(99991)
        for t in range(120):
            n = rng.randint(2, 25)
            keys = [f"k{i}" for i in range(rng.randint(5, 25))]
            profiles = {
                f"s{i}": {"k": 5, "canonical": True, "counts": {k: rng.choice([1, 2, 5, 20]) for k in keys if rng.random() < 0.5}}
                for i in range(n)
            }
            # Build random subset of samples with label-and/or/not only (pure set label algebra).
            def tree(d: int):
                if d > 3 or rng.random() < 0.35:
                    return {"db": f"s{rng.randrange(n)}"}
                c = rng.choice(["label-and", "label-or", "label-xor", "label-not"])
                if c == "label-not":
                    return {"op": c, "args": [tree(d + 1)]}
                return {"op": c, "args": [tree(d + 1) for _ in range(rng.randint(2, 4))]}

            t_ast = tree(0)
            lf = rng.random() < 0.5
            assert_eval_matches_brute(t_ast, profiles, labels_flag=lf)


def got_pair(res: dict, key: str) -> int:
    return dict((k, v) for k, v in res["output"])[key]


if __name__ == "__main__":
    unittest.main()
