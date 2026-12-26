"""Unit tests for scripts/bench/p19_per_core_gate.py."""
from __future__ import annotations

import unittest

from scripts.bench.p19_per_core_gate import check_against_baseline, extract_per_core_throughput


class TestPerCoreGate(unittest.TestCase):
    def test_extract_from_timing_json(self):
        d = {"total_observations": 479_271_168, "user_s": 45.0, "sys_s": 5.0, "count_segment_cpu_s": 50.0, "count_segment_wall_s": 2.8}
        m = extract_per_core_throughput(d)
        # End-to-end CPU s = user_s + sys_s = 50 -> 479.271168 M / 50 = 9.585423 M windows/CPU s
        self.assertAlmostEqual(m["per_core_throughput_m_windows_per_cpu_s"], 9.585423, places=5)
        self.assertEqual(m["scope"], "end_to_end_user_plus_sys_cpu_s")

    def test_gate_red_above_5pct_and_green_within_5pct(self):
        base = 10.0
        self.assertTrue(check_against_baseline(10.0, base)["pass"])
        self.assertTrue(check_against_baseline(9.5, base)["pass"])  # exactly -5% allowed
        self.assertFalse(check_against_baseline(9.49, base)["pass"])  # -5.1% red
        self.assertFalse(check_against_baseline(9.0, base)["pass"])


if __name__ == "__main__":
    unittest.main()
