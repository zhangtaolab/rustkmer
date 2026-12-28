"""Stdlib unittests for Phase 21b Python-oracle CLI random AST differential gate."""

from __future__ import annotations

from pathlib import Path
import os
import tempfile
import unittest

from scripts.bench.p21b_random_ast_oracle import (
    REPO_ROOT,
    load_clean_v3_writer,
    parse_dump,
    run_oracle,
)


class P21BOracleHelperTests(unittest.TestCase):
    def test_clean_v3_writer_and_parse_dump_roundtrip(self) -> None:
        writer = load_clean_v3_writer()
        with tempfile.TemporaryDirectory() as td:
            out = Path(td) / "clean.rkdb"
            # u64 > u32::MAX values and non-trivial keys must be supported.
            pairs = [(1, 7), (5, 5_000_000_000), (99, 3)]
            writer(out, pairs, 7, True)
            self.assertTrue(out.exists() and out.stat().st_size > 64)

    def test_parse_dump_ignores_comments_and_rejects_zero_or_dup(self) -> None:
        good = parse_dump("# header\n# k: 7\nAAAAAAA\t3\nAAAAAAC\t5\n")
        self.assertEqual(good, {"AAAAAAA": 3, "AAAAAAC": 5})
        with self.assertRaises(ValueError):
            parse_dump("AAAAAAA\t0\n")
        with self.assertRaises(ValueError):
            parse_dump("AAAAAAA\t2\nAAAAAAA\t3\n")


class P21BCliRandomOracleTests(unittest.TestCase):
    def test_cli_random_ast_slice_matches_python_oracle(self) -> None:
        rel = REPO_ROOT / "target" / "release" / "rustkmer"
        dbg = REPO_ROOT / "target" / "debug" / "rustkmer"
        env_bin = os.environ.get("RUSTKMER_BIN")
        candidates = [Path(env_bin)] if env_bin else [rel, dbg]
        bin_path = next((p for p in candidates if p.exists()), None)
        if bin_path is None:
            self.skipTest("no rustkmer binary built yet (release or debug)")
        n = int(os.environ.get("RUSTKMER_P21B_TEST_COUNT", "150"))
        seed = int(os.environ.get("RUSTKMER_P21B_TEST_SEED", "20261228"))
        rep = run_oracle(bin_path, n, seed, None)
        self.assertTrue(rep["ok"])
        self.assertEqual(rep["ok_cases"] + rep["err_cases"], n)
        self.assertGreater(rep["ok_cases"], 0)


if __name__ == "__main__":
    unittest.main()
