"""Offline unit checks for mutation gate anchors and replacement logic."""

from pathlib import Path
import sys
import unittest

REPO_ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(REPO_ROOT / "scripts" / "ci"))

import pyo3_mutation_gate as gate  # noqa: E402


class MutationAnchorTests(unittest.TestCase):
    def test_exactly_three_mutants_and_anchors_exist_once_in_database_rs(self):
        self.assertEqual(len(gate.MUTANTS), 3)
        source = (REPO_ROOT / "pyo3" / "src" / "database.rs").read_text(encoding="utf-8")
        expected_names = {
            "query_exact_count_plus_one",
            "query_prefix_always_empty",
            "dump_constant_string",
        }
        self.assertEqual({m.name for m in gate.MUTANTS}, expected_names)
        for m in gate.MUTANTS:
            mutated = gate.apply_mutation(source, m)
            self.assertNotEqual(mutated, source)
            self.assertIn(m.replacement, mutated)

    def test_apply_mutation_rejects_missing_or_ambiguous_anchor(self):
        m = gate.Mutant("m", "ANCHOR", "REPLACEMENT")
        with self.assertRaises(RuntimeError):
            gate.apply_mutation("no token here", m)
        with self.assertRaises(RuntimeError):
            gate.apply_mutation("ANCHOR and ANCHOR again", m)


if __name__ == "__main__":
    unittest.main()
