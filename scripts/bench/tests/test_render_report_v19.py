"""Unit tests for Phase 19 `scripts/bench/render_report.py` determinism and sync check."""
from __future__ import annotations

import json
import tempfile
import unittest
from pathlib import Path

from scripts.bench.render_report import render_text, main as rr_main
import sys


class TestRenderReportSync(unittest.TestCase):
    def test_deterministic_and_sensitive_to_json_edits(self):
        with tempfile.TemporaryDirectory() as d:
            base = Path(d)
            (base / "multi_tool").mkdir()
            mt = {
                "label": "k31_canon_t20",
                "date": "2026-12-26T10:00:00+0800",
                "mode": "native",
                "platform": {"machine": "aarch64"},
                "params": {"k": 31, "canonical": True, "threads": 20, "jf_size_grid": ["80M", "160M", "320M"]},
                "count_pass": True,
                "best_jf_arm": "jellyfish@320M:generator",
                "inputs": [{"path": "in.fq", "bytes": 100, "compressed": False}],
                "arms": {
                    "rustkmer": {"n": 6, "wall_median_s": 7.5, "wall_min_s": 7.4, "wall_max_s": 7.6, "maxrss_median_gib": 3.04, "cpu_over_wall_median": 18.0, "count_pass": True, "count_pass_detail": {"distinct": 100, "total_observations": 200, "sampled_keys_checked": 2000}},
                    "jellyfish@320M:generator": {"n": 6, "wall_median_s": 9.1, "wall_min_s": 9.0, "wall_max_s": 9.3, "maxrss_median_gib": 3.1, "cpu_over_wall_median": 12.0, "count_pass": True, "count_pass_detail": {"distinct": 100, "total_observations": 200, "sampled_keys_checked": 2000}},
                },
            }
            (base / "multi_tool" / "a.json").write_text(json.dumps(mt))
            (base / "phase12_merge_mechanical_report.md").write_text("# mechanical fixture\nline\n")
            t1 = render_text(base)
            t2 = render_text(base)
            self.assertEqual(t1, t2)
            self.assertIn("# mechanical fixture", t1)

            mt["arms"]["rustkmer"]["wall_median_s"] = 8.1
            (base / "multi_tool" / "a.json").write_text(json.dumps(mt))
            t3 = render_text(base)
            self.assertNotEqual(t1, t3, "renderer must reflect JSON number edits")

    def test_cli_check_mode(self):
        with tempfile.TemporaryDirectory() as d:
            base = Path(d) / "baselines"
            base.mkdir()
            out = Path(d) / "report.md"
            old_argv = sys.argv
            try:
                sys.argv = ["render_report.py", "--baselines-dir", str(base), "--out", str(out)]
                self.assertEqual(rr_main(), 0)
                sys.argv = ["render_report.py", "--baselines-dir", str(base), "--out", str(out), "--check"]
                self.assertEqual(rr_main(), 0)
                out.write_text(out.read_text() + "manual edit\n")
                self.assertEqual(rr_main(), 1)
            finally:
                sys.argv = old_argv


    def test_p20_exit_section_rendered_deterministically_from_json(self):
        with tempfile.TemporaryDirectory() as d:
            base = Path(d)
            p20 = {
                "date": "2026-12-27T00:00:00+0800",
                "arch_measured": "fixture-arch",
                "rk_binary_sha256": "ab" * 32,
                "hard_gate_summary": {"gate_a": True, "gate_b": True},
                "sections": {
                    "g7": {
                        "all_pass": True,
                        "overall_summary": {
                            "any_budget_hard_floor_le_1_05x_kmc": True,
                            "best_rk_over_best_kmc_ratio": 0.9,
                        },
                        "sections_by_budget": {
                            "4GiB": {
                                "hard_gate_pass": True,
                                "challenge_pass": True,
                                "ratios": {"rk_over_kmc_wall_median": 0.9123},
                                "count_pass_by_arm": {"rk_bucket": True, "kmc_sm": True},
                                "arms": {
                                    "rk_bucket": {"wall_median_s": 2.9501},
                                    "kmc_sm": {"wall_median_s": 3.2345},
                                },
                            }
                        },
                        "elapsed_s": 100.0,
                    },
                    "g8-size": {
                        "all_pass": True,
                        "gates": {"all_6k_b_per_key_le_jf": True},
                        "elapsed_s": 50.0,
                        "k_rows": [
                            {
                                "k": 8,
                                "v3_bytes": 165816,
                                "v3_b_per_key": 5.045,
                                "jf_min_valid_b_per_key": 6.0146,
                                "jf_le_v3_b_per_key": True,
                                "k31_le_9_5_and_2_5gb": True,
                            }
                        ],
                        "archive": {
                            "archive_bytes": 100,
                            "uncompressed_bytes": 200,
                            "archive_bytes_per_key": 3.0,
                            "size_ratio_vs_uncompressed": 0.5,
                            "uncompressed_sha256": "deadbeef",
                            "decompressed_sha256": "deadbeef",
                            "hints": {"query": {"rc": 4}, "dump": {"rc": 4}, "stats": {"rc": 4}},
                        },
                    },
                },
            }
            (base / "benchmark_p20_exit.json").write_text(json.dumps(p20))
            t1 = render_text(base)
            self.assertEqual(t1, render_text(base))
            self.assertIn("## 6. Phase 20 退出硬门禁", t1)
            self.assertIn("2.9501", t1)
            self.assertIn("3.2345", t1)
            self.assertIn("0.9123", t1)
            self.assertIn("5.045", t1)
            self.assertIn("6.0146", t1)
            self.assertIn("2/2", t1)

            p20["sections"]["g7"]["sections_by_budget"]["4GiB"]["arms"]["rk_bucket"]["wall_median_s"] = 3.1415
            (base / "benchmark_p20_exit.json").write_text(json.dumps(p20))
            t2 = render_text(base)
            self.assertNotEqual(t1, t2)
            self.assertIn("3.1415", t2)


if __name__ == "__main__":
    unittest.main()
