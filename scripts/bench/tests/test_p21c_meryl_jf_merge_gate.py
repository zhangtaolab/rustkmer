"""Stdlib unittest wrapper for Phase 21c real meryl/JF merge differential gate.

Runs the real gate whenever meryl 1.4.2, Jellyfish and a built rustkmer binary are
present (local development / dedicated benchmark environments). On generic CI
runners without meryl installed it skips explicitly with the missing tool named.
"""

from __future__ import annotations

from pathlib import Path
import unittest

from scripts.bench.p21c_meryl_jf_merge_gate import (
    REPO_ROOT,
    resolve_bin,
    run_meryl_jf_gate,
)


class P21CMerylJfGateTests(unittest.TestCase):
    def test_real_meryl_jf_full_differential(self) -> None:
        meryl = resolve_bin(None, "MERYL_BIN", ["meryl", "/tmp/p19-competitors/bin/meryl"])
        jf = resolve_bin(None, "JF_BIN", ["jellyfish", "/home/forrest/.local/bin/jellyfish"])
        rk = REPO_ROOT / "target" / "release" / "rustkmer"
        if not rk.exists():
            rk = REPO_ROOT / "target" / "debug" / "rustkmer"
        missing = []
        if not meryl:
            missing.append("meryl")
        if not jf:
            missing.append("jellyfish")
        if not rk.exists():
            missing.append("rustkmer binary")
        if missing:
            self.skipTest(f"external tools not present: {', '.join(missing)}")

        rep = run_meryl_jf_gate(rk, meryl, jf, None)
        self.assertTrue(rep["ok"])
        self.assertGreaterEqual(rep["total_comparisons"], 180)
        counts = rep["counts"]
        self.assertGreaterEqual(counts["default_merge_vs_meryl"], 30)
        self.assertGreaterEqual(counts["meryl_flat_ops"], 70)
        self.assertGreaterEqual(counts["three_way_jf_meryl"], 9)
        self.assertGreaterEqual(counts["jf_similarity"], 6)


if __name__ == "__main__":
    unittest.main()
