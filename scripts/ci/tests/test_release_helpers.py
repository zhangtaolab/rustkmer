"""Unit tests for check_ci_green and package_release_binary helpers."""
from __future__ import annotations

import sys
import tempfile
import unittest
import zipfile
from pathlib import Path

SCRIPTS_CI = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(SCRIPTS_CI))

import check_ci_green as cg  # noqa: E402
import package_release_binary as prb  # noqa: E402


class CiGreenTests(unittest.TestCase):
    def test_all_required_success_passes(self):
        runs = [{"id": i + 1, "name": n, "status": "completed", "conclusion": "success"} for i, n in enumerate(cg.REQUIRED_CHECK_NAMES)]
        self.assertEqual(cg.check_runs(runs), [])

    def test_missing_or_failed_check_detected(self):
        runs = [{"id": 1, "name": cg.REQUIRED_CHECK_NAMES[0], "status": "completed", "conclusion": "failure"}]
        errs = cg.check_runs(runs)
        self.assertTrue(any("rustfmt" in e and "failure" in e for e in errs))
        self.assertTrue(any("no non-cancelled check-run" in e for e in errs))

    def test_real_failure_not_masked(self):
        name = cg.REQUIRED_CHECK_NAMES[0]
        others = [{"id": 100 + i, "name": n, "status": "completed", "conclusion": "success"} for i, n in enumerate(cg.REQUIRED_CHECK_NAMES[1:])]
        runs = [{"id": 1, "name": name, "status": "completed", "conclusion": "failure", "steps": [{"status": "completed", "conclusion": "failure"}]},
                {"id": 2, "name": name, "status": "completed", "conclusion": "success"}] + others
        # A real non-cancelled failure must NOT be masked by a later success on the same SHA.
        self.assertTrue(cg.check_runs(runs))
        ok_runs = [{"id": 2, "name": name, "status": "completed", "conclusion": "success"}] + others
        self.assertEqual(cg.check_runs(ok_runs), [])

    def test_queue_cancelled_ignored_but_real_failure_and_in_progress_not_masked(self):
        base = [{"id": i + 1, "name": n, "status": "completed", "conclusion": "success"} for i, n in enumerate(cg.REQUIRED_CHECK_NAMES)]
        # Queue-cancelled later run with zero executed steps is ignored.
        with_qc = base + [{"id": 999, "name": cg.REQUIRED_CHECK_NAMES[0], "status": "completed", "conclusion": "cancelled", "steps": []}]
        self.assertEqual(cg.check_runs(with_qc), [])
        # Real failure after success is NOT ignored.
        with_fail = base + [{"id": 999, "name": cg.REQUIRED_CHECK_NAMES[0], "status": "completed", "conclusion": "failure", "steps": [{"status": "completed", "conclusion": "failure"}]}]
        self.assertTrue(cg.check_runs(with_fail))
        # Missing required run with only in_progress entry fails.
        missing = [r for r in base if r["name"] != cg.REQUIRED_CHECK_NAMES[0]] + [
            {"id": 999, "name": cg.REQUIRED_CHECK_NAMES[0], "status": "in_progress", "conclusion": None}
        ]
        self.assertTrue(cg.check_runs(missing))
        # Completed macOS failure is always caught.
        mac_fail = base + [{"id": 1000, "name": "test (root) (macos-latest)", "status": "completed", "conclusion": "failure", "steps": [{"status": "completed"}]}]
        self.assertTrue(cg.check_runs(mac_fail))


class FetchRetryTests(unittest.TestCase):
    def test_transient_url_error_retried_then_succeeds(self):
        import io
        import urllib.error
        from unittest.mock import patch

        payload = b'{"check_runs": [{"name": "rustfmt", "status": "completed", "conclusion": "success", "id": 1}]}'

        class FakeResp(io.BytesIO):
            def __enter__(self):
                return self

            def __exit__(self, *args):
                self.close()

        with patch("urllib.request.urlopen", side_effect=[urllib.error.URLError("ssl eof"), FakeResp(payload)]) as m_open:
            with patch("time.sleep"):
                runs = cg.fetch_check_runs("owner/repo", "abc123", "tok")
        self.assertEqual(len(runs), 1)
        self.assertEqual(m_open.call_count, 2)

    def test_http_error_not_retried(self):
        import io
        import urllib.error
        from unittest.mock import patch

        err = urllib.error.HTTPError("https://api.github.com/x", 403, "Forbidden", {}, io.BytesIO(b"{}"))
        with patch("urllib.request.urlopen", side_effect=err) as m_open:
            with patch("time.sleep"):
                with self.assertRaises(urllib.error.HTTPError):
                    cg.fetch_check_runs("owner/repo", "abc123", "tok")
        self.assertEqual(m_open.call_count, 1)


class PackageBinaryTests(unittest.TestCase):
    def test_expected_macho_arch_mapping(self):
        self.assertEqual(prb.expected_macho_arch("x86_64-apple-darwin"), "x86_64")
        self.assertEqual(prb.expected_macho_arch("aarch64-apple-darwin"), "arm64")
        with self.assertRaises(ValueError):
            prb.expected_macho_arch("x86_64-unknown-linux-musl")

    @unittest.skipIf(sys.platform.startswith("win"), "POSIX executable stub")
    def test_archive_naming_and_layout(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            bin_p = root / "rustkmer"
            bin_p.write_text("#!/usr/bin/env bash\necho rustkmer 0.6.0\n", encoding="utf-8")
            bin_p.chmod(0o755)
            arch = prb.make_archive(bin_p, "0.6.0", "aarch64-unknown-linux-musl", root / "out")
            self.assertEqual(arch.name, "rustkmer-0.6.0-aarch64-unknown-linux-musl.tar.gz")
            import tarfile
            with tarfile.open(arch) as tf:
                self.assertEqual(tf.getnames(), ["rustkmer"])
            win_arch = prb.make_archive(bin_p, "0.6.0", "x86_64-pc-windows-msvc", root / "out")
            self.assertEqual(win_arch.name, "rustkmer-0.6.0-x86_64-pc-windows-msvc.zip")
            with zipfile.ZipFile(win_arch) as zf:
                self.assertEqual(zf.namelist(), ["rustkmer.exe"])


if __name__ == "__main__":
    unittest.main()
