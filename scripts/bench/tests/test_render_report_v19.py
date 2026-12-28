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


    def test_p21_g10_section_rendered_deterministically_from_json(self):
        with tempfile.TemporaryDirectory() as d:
            base = Path(d)
            unit = {
                "n_rk": 6,
                "wall_rk_s": {"median": 2.0},
                "wall_meryl_s": {"median": 10.0},
                "wall_ratio_rk_over_meryl": 0.2,
                "wall_le_0_7x_meryl": True,
                "maxrss_rk_kib": {"median": 512 * 1024},
                "maxrss_meryl_kib": {"median": 20 * 1024 * 1024},
                "rss_ratio_rk_over_meryl": 0.025,
                "rss_le_0_5x_meryl": True,
                "correctness": {"exact_100pct_match": True, "rk_distinct": 35000000, "mismatches": 0},
                "pass": True,
            }
            doc = {
                "worktree_head": "a" * 40,
                "blocks": 3,
                "n_per_arm": 6,
                "thresholds": {"wall_rk_over_meryl_max": 0.7, "rss_rk_over_meryl_max": 0.5},
                "environment": {
                    "timer": "gnu-time",
                    "meryl_version": "meryl 1.4.2",
                    "rustkmer_binary_sha256": "b" * 64,
                    "benchmark_a_library_spec": {"total_reads_per_library": 2000000, "read_len_bp": 100, "k": 31},
                    "meryl_cli_note": "default",
                },
                "library_scale_summary": {
                    "distinct_min_over_50": 34000000,
                    "distinct_median_over_50": 35000000,
                    "distinct_max_over_50": 36000000,
                    "benchmark_a_reference_distinct": 36832270,
                },
                "all_pass": True,
                "g10_pass": True,
                "composite_pass": True,
                "label_spotcheck_pass": True,
                "binary_consistent_across_units": True,
                "src_worktree_clean_at_finalize": True,
                "units": {"10:sum": dict(unit)},
                "composite_vs_stepwise": {
                    "wall_composite_median_s": 1.5,
                    "wall_stepwise_median_s": 8.0,
                    "speedup_step_over_composite": 5.3333,
                    "composite_distinct": 12345,
                    "key_count_output_100pct_identical": True,
                    "pass": True,
                },
                "label_spotcheck": {
                    "total_matching_core_keys_popcount_ge_40": 1000000,
                    "sampled_keys_checked_against_query": 200,
                    "mismatches": 0,
                    "pass": True,
                },
            }
            p = base / "p21_algebra_g10.json"
            p.write_text(json.dumps(doc))
            t1 = render_text(base)
            self.assertIn("## 7. Phase 21", t1)
            self.assertIn("0.2", t1)
            self.assertEqual(t1, render_text(base), "render must be deterministic")
            doc["units"]["10:sum"]["pass"] = False
            p.write_text(json.dumps(doc))
            t2 = render_text(base)
            self.assertNotEqual(t1, t2)
            self.assertIn("False", t2)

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
