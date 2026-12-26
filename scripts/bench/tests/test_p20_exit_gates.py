"""Unit tests for pure decision helpers in `scripts/bench/p20_exit_gates.py`."""
from __future__ import annotations

import unittest

from scripts.bench import p20_exit_gates as g


class TestP20ExitGateHelpers(unittest.TestCase):
    def test_spill_iff_equivalence(self):
        self.assertTrue(g.check_spill_iff(0, 700, 1000, False))
        self.assertFalse(g.check_spill_iff(0, 801, 1000, False))
        self.assertTrue(g.check_spill_iff(100, 900, 1000, True))
        self.assertFalse(g.check_spill_iff(0, 900, 1000, True))
        self.assertFalse(g.check_spill_iff(100, 700, 1000, True))
        # Boundary: exactly 0.8 * budget is NOT strictly greater.
        self.assertTrue(g.check_spill_iff(0, 800, 1000, False))

    def test_relative_tolerance(self):
        self.assertTrue(g.check_relative_tolerance(105.0, 100.0, 0.10))
        self.assertTrue(g.check_relative_tolerance(90.0, 100.0, 0.10))
        self.assertFalse(g.check_relative_tolerance(111.0, 100.0, 0.10))
        self.assertFalse(g.check_relative_tolerance(50.0, 0.0, 0.10))

    def test_leaves_smax(self):
        self.assertTrue(g.check_leaves_smax([32768, 10], 32778))
        self.assertFalse(g.check_leaves_smax([32769, 10], 32779))
        self.assertFalse(g.check_leaves_smax([10, 10], 25))

    def test_abba_balanced_sequence(self):
        arms = ["a", "b", "c"]
        seq = g.abba_balanced_sequence(arms, 3)
        self.assertEqual(len(seq), 18)
        self.assertEqual(seq.count("a"), 6)
        self.assertEqual(seq.count("b"), 6)
        self.assertEqual(seq.count("c"), 6)
        # Each block mirrors positions symmetrically.
        for b in range(3):
            blk = seq[6 * b:6 * (b + 1)]
            self.assertEqual(blk, list(reversed(blk)))

    def test_pick_best_jf_wall_arm_respects_count_pass(self):
        sums = {
            "jf_80M": {"wall_median_s": 5.0},
            "jf_160M": {"wall_median_s": 6.5},
            "jf_320M": {"wall_median_s": 7.0},
        }
        self.assertEqual(g.pick_best_jf_wall_arm(sums, {"jf_80M": False, "jf_160M": True, "jf_320M": True}), "jf_160M")
        self.assertIsNone(g.pick_best_jf_wall_arm(sums, {"jf_80M": False, "jf_160M": False, "jf_320M": False}))

    def test_evaluate_b_key(self):
        cands = [
            {"s": "80M", "bytes": 3000, "distinct": 100, "count_pass": True},
            {"s": "160M", "bytes": 1000, "distinct": 100, "count_pass": False},  # failed CP excluded
        ]
        ev = g.evaluate_b_key(950, 100, cands, 31)
        self.assertAlmostEqual(ev["v3_b_per_key"], 9.5)
        self.assertEqual(ev["jf_min_valid_b_per_key"], 30.0)
        self.assertTrue(ev["jf_le_v3_b_per_key"])
        self.assertTrue(ev["k31_le_9_5_and_2_5gb"])  # 9.5 boundary inclusive

    def test_build_100k_query_set(self):
        present = ["A" * 31, "C" * 31, "G" * 31, "T" * 31]
        absent = ["T" * 31]
        keys, tags = g.build_100k_query_set(present, absent, 1000, seed=7)
        self.assertEqual(len(keys), 1000)
        self.assertEqual(len(tags), 1000)
        self.assertEqual(sum(tags), 650)
        # Deterministic for fixed seed.
        keys2, _ = g.build_100k_query_set(present, absent, 1000, seed=7)
        self.assertEqual(keys, keys2)

    def test_jf_size_grid_for_k_includes_base_and_fair_small_sizes(self):
        base = ["80M", "160M", "320M"]
        self.assertIn("1M", g.jf_size_grid_for_k(8, base))
        self.assertIn("80M", g.jf_size_grid_for_k(8, base))
        self.assertIn("640M", g.jf_size_grid_for_k(64, base))

    def test_evaluate_cgroup_arm(self):
        rep = {
            "spill_bytes": 1234,
            "estimated_peak_bytes": 900,
            "total_distinct": 30,
            "leaves": [{"leaf_distinct": 20}, {"leaf_distinct": 10}],
        }
        res = {"rc": 0, "max_cgroup_anon": 920, "events": {"oom": 0, "oom_kill": 0}}
        ev = g.evaluate_cgroup_arm(res, rep, budget_bytes=1000, require_spill=True)
        self.assertTrue(ev["all_pass"])
        bad = g.evaluate_cgroup_arm({**res, "rc": 137}, rep, budget_bytes=1000, require_spill=True)
        self.assertFalse(bad["all_pass"])
        self.assertFalse(bad["checks"]["rc_zero"])


if __name__ == "__main__":
    unittest.main()
