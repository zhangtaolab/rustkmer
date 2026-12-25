#!/usr/bin/env python3
"""Unit tests for scripts/ci/check_zero_c.py (pure metadata fixtures)."""
from __future__ import annotations

import sys
from pathlib import Path
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import check_zero_c  # noqa: E402


def node(nid, deps):
    # deps: list of (pkg_id, kind) where kind None=normal, 'build', 'dev'
    edges = []
    for pkg_id, kind in deps:
        edges.append({"name": pkg_id.split("#")[1], "pkg": pkg_id, "dep_kinds": [{"kind": kind, "target": None}]})
    return {"id": nid, "dependencies": [d["pkg"] for d in edges], "deps": edges}


def pkg(nid, name, links=None):
    return {"id": nid, "name": name, "version": "1.0.0", "links": links, "dependencies": []}


def make_meta(packages, edges_by_pkg):
    nodes = [node(pid, edges_by_pkg.get(pid, [])) for pid, *_ in packages]
    dict_pkgs = [pkg(*t) for t in packages]
    return {
        "packages": dict_pkgs,
        "workspace_members": [p["id"] for p in dict_pkgs if p["name"] == "rustkmer"],
        "resolve": {"nodes": nodes},
    }


class TestZeroCEvaluator(unittest.TestCase):
    def test_clean_pure_rust_graph_passes(self):
        meta = make_meta(
            [("p#root", "rustkmer"), ("p#flate2", "flate2"), ("p#libc", "libc", "c")],
            {"p#root": [("p#flate2", None)], "p#flate2": [("p#libc", None)]},
        )
        self.assertEqual(check_zero_c.evaluate_metadata(meta, "root"), [])

    def test_dev_only_cc_dependency_is_ignored(self):
        meta = make_meta(
            [("p#root", "rustkmer"), ("p#cc", "cc")],
            {"p#root": [("p#cc", "dev")]},
        )
        self.assertEqual(check_zero_c.evaluate_metadata(meta, "root"), [])

    def test_cc_build_dependency_rejected(self):
        meta = make_meta(
            [("p#root", "rustkmer"), ("p#cc", "cc")],
            {"p#root": [("p#cc", "build")]},
        )
        errs = check_zero_c.evaluate_metadata(meta, "root")
        self.assertTrue(any("build-dependency" in e and "cc" in e for e in errs))

    def test_transitive_sys_crate_and_links_rejected(self):
        meta = make_meta(
            [
                ("p#root", "rustkmer"),
                ("p#flate2", "flate2"),
                ("p#libz-sys", "libz-sys", "z"),
            ],
            {"p#root": [("p#flate2", None)], "p#flate2": [("p#libz-sys", None)]},
        )
        errs = check_zero_c.evaluate_metadata(meta, "root")
        self.assertTrue(any("libz-sys" in e for e in errs))
        self.assertTrue(any("links" in e for e in errs))

    def test_unknown_links_rejected_even_if_no_cc(self):
        meta = make_meta([("p#root", "rustkmer"), ("p#weird", "weird-sys", "weirdlib")], {"p#root": [("p#weird", None)]})
        errs = check_zero_c.evaluate_metadata(meta, "root")
        self.assertTrue(any("weird-sys" in e and "links" in e for e in errs))

    def test_lockfile_banned_names_detected(self):
        import tempfile
        with tempfile.TemporaryDirectory() as td:
            lp = Path(td) / "Cargo.lock"
            lp.write_text('[[package]]\nname = "clean"\nversion = "1.0.0"\n', encoding="utf-8")
            self.assertEqual(check_zero_c.check_lockfile_names(lp), [])
            lp.write_text(
                '[[package]]\nname = "clean"\nversion = "1.0.0"\n\n[[package]]\nname = "libz-sys"\nversion = "1.1.0"\n',
                encoding="utf-8",
            )
            errs = check_zero_c.check_lockfile_names(lp)
            self.assertTrue(errs and "libz-sys" in errs[0])

    def test_host_platform_graph_allows_dragonfly_only_cc_entry_filtered_out(self):
        # After --filter-platform on Linux, DragonFly-only cc edge is absent from
        # the resolved node graph even though Cargo.lock lists walkdir + cc.
        meta = make_meta(
            [("p#root", "rustkmer"), ("p#walkdir", "walkdir")],
            {"p#root": [("p#walkdir", None)]},
        )
        self.assertEqual(check_zero_c.evaluate_metadata(meta, "root"), [])

    def test_archived_bincode_and_stale_lzma_rs_banned(self):
        for bad in ("bincode", "lzma-rs", "sys-info"):
            meta = make_meta([("p#root", "rustkmer"), (f"p#{bad}", bad)], {"p#root": [(f"p#{bad}", None)]})
            errs = check_zero_c.evaluate_metadata(meta, "root")
            self.assertTrue(errs, f"{bad} should be banned")


if __name__ == "__main__":
    unittest.main()
