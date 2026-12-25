"""Unit tests for version sync, manifest metadata and alias wheel builders."""
from __future__ import annotations

import tempfile
import unittest
import zipfile
from pathlib import Path
import sys

SCRIPTS_CI = Path(__file__).resolve().parent.parent
REPO = SCRIPTS_CI.parent.parent
sys.path.insert(0, str(SCRIPTS_CI))

import build_pyrustkmer_alias as alias_mod  # noqa: E402
import check_manifest_metadata as meta_mod  # noqa: E402
import check_version_sync as vs_mod  # noqa: E402
import render_bioconda_recipe as rb_mod  # noqa: E402


def _run_vs(argv):
    import contextlib
    import io

    buf = io.StringIO()
    with contextlib.redirect_stdout(buf):
        rc = vs_mod.main(argv)
    return rc


class VersionSyncTests(unittest.TestCase):
    def test_formal_strict_and_prerelease_equivalence(self):
        self.assertTrue(vs_mod.versions_match("0.6.0", "0.6.0"))
        self.assertFalse(vs_mod.versions_match("0.6.0", "0.6.1"))
        self.assertFalse(vs_mod.versions_match("0.6.0", "0.6.0-rc.1"))
        self.assertTrue(vs_mod.versions_match("0.6.0-rc.1", "0.6.0rc1"))
        self.assertFalse(vs_mod.versions_match("0.6.0-rc.1", "0.6.0rc2"))
        self.assertTrue(vs_mod.versions_match("0.6.0-alpha.2", "0.6.0a2"))
        self.assertTrue(vs_mod.versions_match("0.6.0-beta.3", "0.6.0b3"))
        self.assertEqual(vs_mod.to_pep440("0.6.0-beta.3"), "0.6.0b3")
        self.assertEqual(vs_mod.to_pep440("0.6.0.dev0"), "0.6.0.dev0")
        self.assertEqual(vs_mod.normalize_base_version("v0.6.0-rc.1"), "0.6.0")

    def test_repo_sources_in_sync_without_tag_and_reject_mismatch(self):
        self.assertEqual(_run_vs(["--allow-missing-tag"]), 0)
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            # Minimal synthetic tree copied from helper inputs (write minimal manifests).
            (root / "pyo3").mkdir()
            (root / "packaging" / "bioconda").mkdir(parents=True)
            (root / "Cargo.toml").write_text('[package]\nname = "rustkmer"\nversion = "0.6.0"\n')
            (root / "pyo3" / "Cargo.toml").write_text(
                '[package]\nname = "rustkmer-pyo3"\nversion = "0.6.0"\n[dependencies]\nrustkmer = { path = "..", version = "0.6.0" }\n'
            )
            (root / "pyo3" / "pyproject.toml").write_text('[project]\nname = "rustkmer"\ndynamic = ["version"]\n')
            meta = (root / "packaging" / "bioconda" / "meta.yaml")
            meta.write_text('package:\n  name: rustkmer\n  version: "0.6.1"\n')
            self.assertEqual(_run_vs(["--root", str(root), "--allow-missing-tag"]), 1)
            meta.write_text('package:\n  name: rustkmer\n  version: "0.6.0"\n')
            # Lockfiles absent -> lock cross-check reports missing versions; create matching locks.
            (root / "Cargo.lock").write_text('[[package]]\nname = "rustkmer"\nversion = "0.6.0"\n')
            (root / "pyo3" / "Cargo.lock").write_text(
                '[[package]]\nname = "rustkmer"\nversion = "0.6.0"\n\n[[package]]\nname = "rustkmer-pyo3"\nversion = "0.6.0"\n'
            )
            self.assertEqual(_run_vs(["--root", str(root), "--allow-missing-tag"]), 0)
            self.assertEqual(_run_vs(["--root", str(root), "--tag", "v0.6.0"]), 0)
            self.assertEqual(_run_vs(["--root", str(root), "--tag", "v0.7.0"]), 1)


class MetadataTests(unittest.TestCase):
    def test_real_repo_metadata_clean(self):
        errs = meta_mod.run_checks(REPO, check_http=False, include_pages=False)
        self.assertEqual(errs, [])

    def test_forbidden_strings_detected(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            for rel in ("Cargo.toml", "pyo3/Cargo.toml", "pyo3/pyproject.toml"):
                (root / rel).parent.mkdir(parents=True, exist_ok=True)
                (root / rel).write_text((REPO / rel).read_text(encoding="utf-8"))
            (root / "Cargo.toml").write_text(
                (root / "Cargo.toml").read_text().replace("zhangtaolab/rustkmer", "yourusername/rustkmer", 1)
            )
            errs = meta_mod.run_checks(root, check_http=False)
            self.assertTrue(any("yourusername" in e for e in errs))


class AliasWheelTests(unittest.TestCase):
    def test_alias_wheel_structure_and_metadata(self):
        with tempfile.TemporaryDirectory() as td:
            whl = alias_mod.build_alias_wheel(Path(td), "0.6.0")
            self.assertEqual(alias_mod.validate_alias_wheel(whl), [])
            with zipfile.ZipFile(whl) as zf:
                names = zf.namelist()
                for n in names:
                    self.assertTrue(n.startswith("pyrustkmer-0.6.0.dist-info/"), n)
                meta = zf.read("pyrustkmer-0.6.0.dist-info/METADATA").decode()
                self.assertIn("Requires-Dist: rustkmer>=0.6\n", meta)
                self.assertNotIn("==", meta)

    def test_bioconda_render_recipe_sha256_checked(self):
        text = rb_mod.render_recipe("0.6.0", "https://example.org/rustkmer.tar.gz", "a" * 64)
        self.assertIn('version: "0.6.0"', text)
        self.assertIn("sha256: " + "a" * 64, text)
        with self.assertRaises(ValueError):
            rb_mod.render_recipe("0.6.0", "https://example.org/x.tar.gz", "short")


if __name__ == "__main__":
    unittest.main()
