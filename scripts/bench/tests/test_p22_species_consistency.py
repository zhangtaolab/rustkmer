#!/usr/bin/env python3
"""Offline unit tests for p22_species_consistency.py parsing, grading, and rendering (no Docker/network)."""
from __future__ import annotations

import importlib.util
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "p22_species_consistency.py"


def load_mod():
    spec = importlib.util.spec_from_file_location("p22_species_consistency", SCRIPT)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


class SpeciesConsistencyParsingTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.m = load_mod()

    def test_extract_gs_summary_parses_mbp_pct_kcov(self):
        txt = (
            "GenomeScope version 2.0\n"
            "Genome Haploid Length: 151,980,000 bp\n"
            "Heterozygosity: 1.04%\n"
            "Model Fit: 99.1%\n"
            "Kmer Coverage for Homozygous Peaks: 22.5\n"
        )
        r = self.m.extract_gs_summary(txt)
        self.assertAlmostEqual(r["haploid_length_mbp"], 151.98, places=2)
        self.assertAlmostEqual(r["heterozygosity"], 0.0104, places=5)
        self.assertAlmostEqual(r["kcov"], 22.5)
        self.assertEqual(r["model_fit"], "99.1%")

    def test_extract_rk_profile_nested_fields(self):
        rep = {
            "grade": "high",
            "selected": {
                "lambda": 29.94,
                "heterozygosity": 0.00324,
                "converged": True,
                "estimates": {"haploid_length": {"estimate": 154970000.0, "ci_low": 150000000, "ci_high": 160000000}},
            },
        }
        r = self.m.extract_rk_profile(rep)
        self.assertEqual(r["grade"], "high")
        self.assertAlmostEqual(r["haploid_length_bp"], 154970000.0)
        self.assertAlmostEqual(r["lambda"], 29.94)
        self.assertAlmostEqual(r["heterozygosity"], 0.00324)

    def test_extract_official_smudge_parses_stderr_and_sizes_file(self):
        import tempfile
        stderr = "Inferred coverage: 42.5\nDetected smudges / sizes (/tmp/x_smudge_sizes.txt):\n\t['AB', 'AAB']\n\t[0.65, 0.35]\n"
        with tempfile.TemporaryDirectory() as td:
            pref = Path(td) / "x"
            Path(str(pref) + "_smudge_sizes.txt").write_text("AB\t0.65\nAAB\t0.35\n")
            r = self.m.extract_official_smudge(stderr, pref)
        self.assertAlmostEqual(r["inferred_lambda_cov"], 42.5)
        self.assertEqual(r["smudges"], ["AB", "AAB"])
        self.assertEqual(r["dominant_smudge"], "AB")
        self.assertAlmostEqual(r["dominant_smudge_fraction"], 0.65)

    def test_preregistered_consistency_grading(self):
        m = self.m
        self.assertEqual(m.classify_profile_consistency({"haploid_length_bp": 110.0}, {"haploid_length_bp": 100.0})[0], "consistent")
        self.assertEqual(m.classify_profile_consistency({"haploid_length_bp": 150.0}, {"haploid_length_bp": 100.0})[0], "partially_consistent")
        self.assertEqual(m.classify_profile_consistency({"haploid_length_bp": 200.0}, {"haploid_length_bp": 100.0})[0], "divergent")
        self.assertEqual(m.classify_profile_consistency({"haploid_length_bp": None}, {"haploid_length_bp": 100.0})[0], "divergent")

    def test_render_markdown_contains_all_labels(self):
        data = {
            "rk_version": "rustkmer 1.0.0",
            "images": {"genomescope": self.m.GENOMESCOPE_IMAGE, "smudgeplot": self.m.SMUDGEPLOT_IMAGE},
            "species": [{
                "slug": "Test_species", "scientific_name_latin": "Testus species", "category_cn": "测试二倍体",
                "run_accession": "SRRTEST", "model_ploidy_requested": 2, "notes": [],
                "inputs": {"hist_sha256": "ab" * 32, "smu_sha256": "cd" * 32},
                "profile": {
                    "consistency_label": "divergent", "length_rel_diff": 0.8,
                    "genomescope": {"rc": 0, "parsed": {"haploid_length_mbp": 100.0, "heterozygosity": 0.01, "kcov": 20, "model_fit": "98%", "raw": {}}},
                    "rustkmer": {"rc": 0, "haploid_length_mbp": 180.0, "lambda": 30.0, "heterozygosity": 0.01, "grade": "low"},
                },
                "smudgeplot": {
                    "consistency_label": "incomplete_or_failed", "lambda_rel_diff": None,
                    "official": {"rc": 1, "inferred_lambda_cov": None, "dominant_smudge": None, "dominant_smudge_fraction": None, "smudges": []},
                    "rustkmer": {"rc": 0, "lambda": 18.0, "dominant_copy_number": 2, "dominant_fraction": 0.9},
                },
            }],
        }
        md = self.m.render_markdown(data)
        self.assertIn("Test_species", md)
        self.assertIn("divergent", md)
        self.assertIn("incomplete_or_failed", md)
        self.assertIn("不遮掩", md)


if __name__ == "__main__":
    unittest.main()
