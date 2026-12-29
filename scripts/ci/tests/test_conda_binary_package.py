#!/usr/bin/env python3
"""Unit tests for scripts/ci/build_conda_binary_package.py (pure local filesystem, zero network)."""
from __future__ import annotations

import json
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import build_conda_binary_package as b  # noqa: E402


class BuildCondaPackageTests(unittest.TestCase):
    def test_builds_deterministic_tarball_and_repodata(self):
        with tempfile.TemporaryDirectory() as td:
            wd = Path(td)
            bin_path = wd / "rustkmer"
            bin_path.write_bytes(b"#!/bin/sh\necho rustkmer 1.0.0\n")

            r1 = b.build_package(bin_path, "1.0.0", "linux-aarch64", wd / "chan")
            r2 = b.build_package(bin_path, "1.0.0", "linux-aarch64", wd / "chan2")
            self.assertEqual(r1["sha256"], r2["sha256"], "deterministic package sha256")
            self.assertEqual(r1["subdir"], "linux-aarch64")

            with tarfile.open(r1["package_path"], "r:bz2") as tf:
                names = sorted(tf.getnames())
                self.assertEqual(names, ["bin/rustkmer", "info/files", "info/index.json"])
                self.assertEqual(tf.getmember("bin/rustkmer").mode, 0o755)
                idx = json.loads(tf.extractfile("info/index.json").read())
                self.assertEqual(idx["version"], "1.0.0")
                self.assertEqual(idx["subdir"], "linux-aarch64")
                self.assertEqual(idx["arch"], "aarch64")
                self.assertEqual(idx["platform"], "linux")

            repo = json.loads(Path(r1["repodata_path"]).read_text())
            self.assertIn(r1["filename"], repo["packages"])
            self.assertEqual(repo["packages"][r1["filename"]]["sha256"], r1["sha256"])
            self.assertEqual(repo["packages"][r1["filename"]]["md5"], r1["md5"])
            self.assertEqual(repo["info"]["subdir"], "linux-aarch64")

    def test_macos_platforms_and_repodata_merge(self):
        with tempfile.TemporaryDirectory() as td:
            wd = Path(td)
            bin_path = wd / "rk"
            bin_path.write_bytes(b"binary-bytes")
            r_osx64 = b.build_package(bin_path, "1.0.0", "osx-64", wd / "chan")
            r_osxarm = b.build_package(bin_path, "1.0.0", "osx-arm64", wd / "chan")
            self.assertEqual(r_osx64["subdir"], "osx-64")
            self.assertEqual(r_osxarm["subdir"], "osx-arm64")

            # Rebuilding same subdir merges existing entries rather than overwriting repodata.json with {}
            b.build_package(bin_path, "1.0.0", "osx-64", wd / "chan", build_string="1")
            repo = json.loads((wd / "chan" / "osx-64" / "repodata.json").read_text())
            self.assertIn("rustkmer-1.0.0-0.tar.bz2", repo["packages"])
            self.assertIn("rustkmer-1.0.0-1.tar.bz2", repo["packages"])

    def test_rejects_unknown_platform(self):
        with tempfile.TemporaryDirectory() as td:
            p = Path(td) / "x"
            p.write_bytes(b"x")
            with self.assertRaises(ValueError):
                b.build_package(p, "1.0.0", "win-64", Path(td))


if __name__ == "__main__":
    unittest.main()
