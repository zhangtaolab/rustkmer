"""Offline unit tests for Phase 22 sections in scripts/bench/render_report.py."""
from __future__ import annotations

import json
import tempfile
import unittest
from pathlib import Path

from scripts.bench.render_report import render_p22_a4_section, render_p22_l1_section, render_text


class P22RenderSectionsTests(unittest.TestCase):
    def test_l1_section_absent_returns_empty(self):
        with tempfile.TemporaryDirectory() as td:
            base = Path(td)
            self.assertEqual(render_p22_l1_section(base / "p22_l1_final_gates.json"), [])
            self.assertNotIn("## 9.", render_text(base))

    def test_l1_section_renders_mechanically_from_json_and_detects_hard_failure(self):
        with tempfile.TemporaryDirectory() as td:
            base = Path(td)
            hgs = {f"hard_{i}": True for i in range(13)}
            hgs["memory_plenty_v3_maxrss_le_1_0x_jf_stretch"] = False
            doc = {
                "arch_measured": "aarch64 test arch",
                "git_commit": "abc1234",
                "date": "2026-12-29T00:00:00+0800",
                "rk_binary_sha256": "deadbeef" * 8,
                "jellyfish_version": "2.3.1",
                "all_10_sections_pass": True,
                "hard_gate_summary": hgs,
                "sections": {
                    f"sec{i}": {"all_pass": True, "gates": {"g": True}, "elapsed_s": 1.5}
                    for i in range(10)
                },
            }
            p = base / "p22_l1_final_gates.json"
            p.write_text(json.dumps(doc), encoding="utf-8")
            txt = "\n".join(render_p22_l1_section(p))
            self.assertIn("## 9. Phase 22 `1.0.0` L1 全量终验", txt)
            self.assertIn("**13/13**", txt)
            self.assertIn("stretch 加分项（非硬线）", txt)
            self.assertIn("sec9 | True", txt)
            self.assertIn("## 9.", render_text(base))

            # Hard failure (not stretch) must show 12/13 and flip all_10 flag
            doc["hard_gate_summary"]["hard_3"] = False
            doc["all_10_sections_pass"] = False
            doc["sections"]["sec3"]["all_pass"] = False
            p.write_text(json.dumps(doc), encoding="utf-8")
            txt2 = "\n".join(render_p22_l1_section(p))
            self.assertIn("**12/13**", txt2)
            self.assertIn("`False`", txt2)
            self.assertIn("| sec3 | False |", txt2)

    def test_a4_section_lists_arch_status_and_applicability(self):
        with tempfile.TemporaryDirectory() as td:
            base = Path(td)
            txt = "\n".join(render_p22_a4_section(base))
            self.assertIn("## 8. Phase 22 A4 跨架构与双内存模式并列报告", txt)
            self.assertIn("x86_64", txt)
            self.assertIn("aarch64", txt)
            self.assertIn("estimate", txt)


if __name__ == "__main__":
    unittest.main()
