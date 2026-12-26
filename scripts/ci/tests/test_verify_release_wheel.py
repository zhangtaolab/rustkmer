"""Unit tests for verify_release_wheel (pure zip/metadata path, mocked lipo on mac)."""
from __future__ import annotations

import sys
import tempfile
import unittest
import zipfile
from pathlib import Path
from types import SimpleNamespace

SCRIPTS_CI = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(SCRIPTS_CI))

import verify_release_wheel as vw  # noqa: E402


def make_fake_wheel(root: Path, name: str, ver: str = "0.6.0", ext: str = ".so") -> Path:
    whl = root / name
    with zipfile.ZipFile(whl, "w") as zf:
        zf.writestr(f"pyrustkmer/native{ext}", b"\x7fELF or Mach-O bytes")
        zf.writestr(f"rustkmer-{ver}.dist-info/METADATA", f"Metadata-Version: 2.1\nName: rustkmer\nVersion: {ver}\n")
        zf.writestr(f"rustkmer-{ver}.dist-info/WHEEL", "Wheel-Version: 1.0\n")
    return whl


class VerifyWheelTests(unittest.TestCase):
    def test_resolve_python_exe_appends_exe_on_windows(self):
        from unittest.mock import patch

        with tempfile.TemporaryDirectory() as td:
            exe = Path(td) / "python.exe"
            exe.write_bytes(b"")
            with patch.object(sys, "platform", "win32"):
                got = vw.resolve_python_exe(str(exe.with_suffix("")))
            self.assertTrue(got.lower().endswith("python.exe"))

    def test_linux_like_wheel_static_ok_and_version_mismatch_fails(self):
        with tempfile.TemporaryDirectory() as td:
            whl = make_fake_wheel(Path(td), "rustkmer-0.6.0-cp311-cp311-linux_x86_64.whl")
            info = vw.verify_wheel(whl, "0.6.0")
            self.assertFalse(info["import_smoke"])
            with self.assertRaises(ValueError):
                vw.verify_wheel(whl, "0.6.1")

    def test_windows_pyd_wheel_accepted(self):
        with tempfile.TemporaryDirectory() as td:
            whl = make_fake_wheel(Path(td), "rustkmer-0.6.0-cp312-cp312-win_amd64.whl", ext=".pyd")
            info = vw.verify_wheel(whl, "0.6.0")
            self.assertIn("win_amd64", info["wheel"])

    def test_macos_lipo_arch_mismatch_fails_and_match_passes(self):
        with tempfile.TemporaryDirectory() as td:
            whl = make_fake_wheel(Path(td), "rustkmer-0.6.0-cp311-cp311-macosx_10_12_x86_64.whl")

            def fake_runner(args, **kwargs):
                if args[0] == "lipo":
                    return SimpleNamespace(returncode=0, stdout="x86_64\n", stderr="")
                raise AssertionError(f"unexpected runner call: {args}")

            info = vw.verify_wheel(whl, "0.6.0", expect_arch="x86_64", runner=fake_runner)
            self.assertEqual(info["archs"], ["x86_64"])
            with self.assertRaises(ValueError):
                vw.verify_wheel(whl, "0.6.0", expect_arch="arm64", runner=fake_runner)


if __name__ == "__main__":
    unittest.main()
