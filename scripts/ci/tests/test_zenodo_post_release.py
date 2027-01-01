#!/usr/bin/env python3
"""Offline unit tests for scripts/ci/zenodo_post_release.py (all HTTP mocked, zero network)."""
from __future__ import annotations

import argparse
import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import zenodo_post_release as z  # noqa: E402


def fake_args(td: Path, **over) -> argparse.Namespace:
    base = dict(
        repo="zhangtaolab/rustkmer",
        tag="v1.0.0",
        version="1.0.0",
        zenodo_base="https://zenodo.org",
        token=None,
        repo_root=str(td),
        commit="abc123",
        snapshot_dir=str(td / "snap"),
        timeout_minutes=0.0,
        poll_interval_s=0.01,
        strict_docs=False,
        no_auto_supplement=False,
        report_json=str(td / "report.json"),
    )
    base.update(over)
    return argparse.Namespace(**base)


def rec(ver_do=False):
    return {
        "id": 555,
        "doi": "10.5281/zenodo.1000001",
        "metadata": {
            "doi": "10.5281/zenodo.1000001",
            "conceptdoi": "10.5281/zenodo.999999",
            "title": "rustkmer v1.0.0",
            "version": "1.0.0",
            "related_identifiers": [
                {"identifier": "https://github.com/zhangtaolab/rustkmer/releases/tag/v1.0.0", "relation": "isSupplementTo"}
            ],
        },
        "files": [{"key": "rustkmer-1.0.0.tar.gz"}],
    }


class ZenodoPostReleaseTests(unittest.TestCase):
    def setUp(self):
        self.td_obj = tempfile.TemporaryDirectory()
        self.td = Path(self.td_obj.name)
        (self.td / "docs").mkdir()
        (self.td / "LICENSE").write_text("MIT\n")
        (self.td / "CITATION.cff").write_text("version: 1.0.0\n")
        (self.td / "docs/methodology-and-benchmarks.md").write_text("# Methodology\n")
        (self.td / "docs/species-consistency-report.md").write_text("# Species consistency\n")

    def tearDown(self):
        self.td_obj.cleanup()

    def test_build_snapshot_contains_hashes(self):
        snap = z.build_snapshot("zhangtaolab/rustkmer", "v1.0.0", "1.0.0", "abc", self.td / "s", repo_root=self.td)
        self.assertTrue((self.td / "s/snapshot_manifest.json").is_file())
        self.assertIn("methodology-and-benchmarks.md", snap["manifest"]["files"])
        self.assertIn("species-consistency-report.md", snap["manifest"]["files"])

    def test_verify_success_when_dois_200_and_docs_present(self):
        r = rec()
        r["files"].extend([{"key": "methodology-and-benchmarks.md"}, {"key": "species-consistency-report.md"}, {"key": "CITATION.cff"}])
        with patch.object(z, "request_json", return_value={"hits": {"hits": [r]}}), patch.object(
            z, "http_status", side_effect=[200, 200]
        ):
            rep = z.run_verify(fake_args(self.td))
        self.assertTrue(rep["ok"], rep)
        self.assertEqual(rep["release_doi"], "10.5281/zenodo.1000001")
        self.assertEqual(rep["concept_doi"], "10.5281/zenodo.999999")
        self.assertEqual(rep["docs_archive_status"], "verified_present")

    def test_verify_nonblocking_without_token_when_docs_missing(self):
        with patch.object(z, "request_json", return_value={"hits": {"hits": [rec()]}}), patch.object(
            z, "http_status", side_effect=[200, 200]
        ):
            rep = z.run_verify(fake_args(self.td, token=None))
        # DOIs resolve; missing docs reported as warning, non-strict mode still ok=True (non-blocking design).
        self.assertTrue(rep["ok"])
        self.assertEqual(rep["docs_archive_status"], "pending_token_required")
        self.assertTrue(rep["warnings"])

    def test_verify_fails_on_non_200_doi_or_missing_dois(self):
        with patch.object(z, "request_json", return_value={"hits": {"hits": [rec()]}}), patch.object(
            z, "http_status", side_effect=[404, 200]
        ):
            rep = z.run_verify(fake_args(self.td))
        self.assertFalse(rep["ok"])
        self.assertTrue(any("HTTP 404" in e for e in rep["errors"]))

    def test_verify_times_out_cleanly_when_no_record(self):
        with patch.object(z, "request_json", return_value={"hits": {"hits": []}}):
            rep = z.run_verify(fake_args(self.td, timeout_minutes=0.0))
        self.assertFalse(rep["ok"])
        self.assertTrue(any("timed out" in e for e in rep["errors"]))
        saved = json.loads(Path(rep and (self.td / "report.json")).read_text())
        self.assertFalse(saved["ok"])

    def test_supplement_without_token_returns_token_missing(self):
        rep = z.run_supplement("zhangtaolab/rustkmer", "v1.0.0", "1.0.0", "https://zenodo.org", [self.td / "CITATION.cff"], None)
        self.assertFalse(rep["ok"])
        self.assertIn("token_missing", rep["errors"])

    def test_supplement_legacy_flow_uploads_and_publishes(self):
        file1 = self.td / "docs/methodology-and-benchmarks.md"
        refreshed = rec()
        refreshed["files"] = [{"key": "methodology-and-benchmarks.md"}]
        calls = []

        def fake_req(method, url, **kw):
            calls.append((method, url))
            if url.endswith("/api/records?q=" + __import__("urllib.parse").parse.quote("zhangtaolab/rustkmer v1.0.0") + "&size=25"):
                return {"hits": {"hits": [rec()]}}
            if url.endswith("/draft"):
                raise z.ZenodoApiError("mock fallback to legacy edit")
            if url.endswith("/actions/edit"):
                return {"id": 555, "links": {}}
            if url.endswith("/api/deposit/depositions/555/files"):
                return {"id": "f1", "filename": "methodology-and-benchmarks.md"}
            if url.endswith("/actions/publish"):
                return {"id": 555}
            if url.endswith("/api/records/555"):
                return refreshed
            raise AssertionError(f"unexpected call {method} {url}")

        with patch.object(z, "request_json", side_effect=fake_req):
            rep = z.run_supplement("zhangtaolab/rustkmer", "v1.0.0", "1.0.0", "https://zenodo.org", [file1], "tok")
        self.assertTrue(rep["ok"], rep)
        self.assertIn("methodology-and-benchmarks.md", rep["uploaded_files"])
        self.assertTrue(any(u.endswith("/actions/edit") for _, u in calls))
        self.assertTrue(any(u.endswith("/actions/publish") for _, u in calls))

    def test_supplement_modern_draft_flow_uploads_via_request_json(self):
        file1 = self.td / "docs/methodology-and-benchmarks.md"
        refreshed = rec()
        refreshed["files"] = [{"key": "methodology-and-benchmarks.md"}]
        calls = []
        base = "https://zenodo.org"
        files_url = f"{base}/api/records/555/draft/files"
        content_url = f"{files_url}/methodology-and-benchmarks.md/content"
        commit_url = f"{files_url}/methodology-and-benchmarks.md/commit"
        pub_url = f"{base}/api/records/555/draft/actions/publish"

        def fake_req(method, url, **kw):
            calls.append((method, url, kw))
            if "/api/records?q=" in url:
                return {"hits": {"hits": [rec()]}}
            if url.endswith("/draft"):
                return {"id": 555, "links": {"files": files_url, "publish": pub_url}}
            if url == files_url:
                return {"entries": [{"key": "methodology-and-benchmarks.md", "links": {"content": content_url, "commit": commit_url}}]}
            if url == content_url:
                assert method == "PUT" and kw.get("raw_bytes"), "file content must PUT raw bytes via request_json"
                return {}
            if url == commit_url:
                return {}
            if url == pub_url:
                return {"id": 555}
            if url.endswith("/api/records/555"):
                return refreshed
            raise AssertionError(f"unexpected call {method} {url}")

        # request_json is mocked; any direct urlopen would be a network bypass and must not happen.
        with patch.object(z, "request_json", side_effect=fake_req), patch.object(
            z.urllib.request, "urlopen", side_effect=AssertionError("direct network bypass")
        ):
            rep = z.run_supplement("zhangtaolab/rustkmer", "v1.0.0", "1.0.0", base, [file1], "tok")
        self.assertTrue(rep["ok"], rep)
        self.assertIn("methodology-and-benchmarks.md", rep["uploaded_files"])
        self.assertTrue(any(m == "PUT" and u == content_url for m, u, _ in calls))


if __name__ == "__main__":
    unittest.main()
