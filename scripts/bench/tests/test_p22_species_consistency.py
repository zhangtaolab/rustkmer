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

    def test_extract_gs_summary_parses_official_fixed_width_table(self):
        txt = (
            "GenomeScope version 2.0\n"
            "input file = /work_hist/sample.k21.hist\n"
            "output directory = /work_gs/out\n"
            "p = 2\n"
            "k = 21\n\n"
            "property                      min               max               \n"
            "Homozygous (aa)               99.9159%          99.9964%          \n"
            "Heterozygous (ab)             0.00355986%       0.0841205%        \n"
            "Genome Haploid Length         89,980,457 bp     90,154,388 bp     \n"
            "Genome Repeat Length          43,370,442 bp     43,454,277 bp     \n"
            "Genome Unique Length          46,610,015 bp     46,700,112 bp     \n"
            "Model Fit                     53.5761%          98.9741%          \n"
            "Read Error Rate               0.128897%         0.128897%         \n"
        )
        mtxt = "Parameters:\n         Estimate Std. Error\nd       2.332e-02  7.33e-04\nkmercov 2.25e+01  8.19e-03\n"
        r = self.m.extract_gs_summary(txt, mtxt)
        self.assertAlmostEqual(r["haploid_length_mbp"], 90.067, places=3)
        self.assertAlmostEqual(r["haploid_length_bp"], (89980457 + 90154388) / 2, places=1)
        self.assertAlmostEqual(r["heterozygosity"], ((0.00355986 + 0.0841205) / 2) / 100.0, places=8)
        self.assertAlmostEqual(r["kcov"], 22.5)
        self.assertEqual(r["model_fit"], "53.5761% / 98.9741%")
        self.assertEqual(r["raw"]["haploid_length_range"], "89,980,457 .. 90,154,388 bp")

    def test_extract_rk_profile_reads_report_estimates_structure(self):
        rep = {
            "grade": "high",
            "selected": {"lambda": 22.5, "heterozygosity": 0.0104, "converged": True},
            "estimates": {
                "genome_haploid_length": {"estimate": 151980000.0, "min": 151500000.0, "max": 152400000.0},
                "lambda": {"estimate": 22.5},
                "heterozygosity": {"estimate": 0.0104},
            },
            "model_scores": {"all": {"l1_fit": 0.95}, "full": {"l1_fit": 0.991}},
            "warnings": ["example warning"],
        }
        r = self.m.extract_rk_profile(rep)
        self.assertEqual(r["grade"], "high")
        self.assertAlmostEqual(r["haploid_length_bp"], 151980000.0)
        self.assertAlmostEqual(r["lambda"], 22.5)
        self.assertAlmostEqual(r["heterozygosity"], 0.0104)
        self.assertAlmostEqual(r["model_fit_full"], 0.991)
        self.assertEqual(r["warnings"], ["example warning"])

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

    def test_extract_official_smudge_handles_official_refusal_empty_list(self):
        import tempfile
        stderr = (
            "Running smudgeplot v0.4.0dev\n"
            "Too many errors observed: 0.9669, not trusting coverage inference\n"
            "Inferred coverage: 0\n"
            "Detected smudges / sizes (/tmp/x_smudge_sizes.txt):\n\t[]\n\t[]\n"
        )
        with tempfile.TemporaryDirectory() as td:
            pref = Path(td) / "x"
            Path(str(pref) + "_smudge_sizes.txt").write_text("")
            r = self.m.extract_official_smudge(stderr, pref)
        self.assertEqual(r["inferred_lambda_cov"], 0.0)
        self.assertEqual(r["smudges"], [])
        self.assertEqual(r["smudge_sizes"], [])
        self.assertIsNone(r["dominant_smudge"])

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
