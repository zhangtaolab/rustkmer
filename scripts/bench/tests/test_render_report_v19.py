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


if __name__ == "__main__":
    unittest.main()
