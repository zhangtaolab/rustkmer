"""Pure stdlib unit tests for Phase 21 G10 gate helpers (no large benchmark execution)."""
from __future__ import annotations

import struct
import tempfile
import unittest
from pathlib import Path

from scripts.bench.p21_algebra_gates import (
    meryl_merge_argv,
    parse_gnu_time_text,
    read_rk_v3_distinct,
    rk_merge_argv,
    summarize_abba,
)


class P21G10HelperTests(unittest.TestCase):
    def test_parse_gnu_time_formats(self):
        sample = (
            '\tCommand being timed: "meryl print union-sum a b"\n'
            "\tUser time (seconds): 12.30\n"
            "\tElapsed (wall clock) time (h:mm:ss or m:ss): 2:03.45\n"
            "\tMaximum resident set size (kbytes): 10485760\n"
        )
        w, r = parse_gnu_time_text(sample)
        self.assertAlmostEqual(w, 123.45, places=6)
        self.assertEqual(r, 10485760)

        sample_h = "Elapsed (wall clock) time (h:mm:ss or m:ss): 1:02:03.5\nMaximum resident set size (kbytes): 2048\n"
        w2, r2 = parse_gnu_time_text(sample_h)
        self.assertAlmostEqual(w2, 3723.5, places=6)
        self.assertEqual(r2, 2048)

    def test_abba_summary_threshold_boundaries(self):
        rk = [{"wall_s": 7.0, "maxrss_kib": 500}] * 6
        m = [{"wall_s": 10.0, "maxrss_kib": 1000}] * 6
        s = summarize_abba(rk, m)
        self.assertTrue(s["wall_le_0_7x_meryl"])
        self.assertTrue(s["rss_le_0_5x_meryl"])
        self.assertAlmostEqual(s["wall_ratio_rk_over_meryl"], 0.7)
        self.assertAlmostEqual(s["rss_ratio_rk_over_meryl"], 0.5)

        rk_bad = [{"wall_s": 7.0001, "maxrss_kib": 500.5}] * 6
        s2 = summarize_abba(rk_bad, m)
        self.assertFalse(s2["wall_le_0_7x_meryl"])
        self.assertFalse(s2["rss_le_0_5x_meryl"])

    def test_meryl_and_rk_argv_templates(self):
        m_argv = meryl_merge_argv("/usr/bin/meryl", "sum", ["/tmp/a.meryl", "/tmp/b.meryl"])
        self.assertEqual(m_argv, ["/usr/bin/meryl", "print", "union-sum", "/tmp/a.meryl", "/tmp/b.meryl"])
        for bad in ("threads=", "memory="):
            self.assertFalse(any(bad in x for x in m_argv), f"meryl argv must not include {bad}")

        rk_default_sum = rk_merge_argv("/rk", "sum", ["/tmp/a.rkdb"], Path("/tmp/o.rkdb"))
        self.assertEqual(rk_default_sum[:3], ["/rk", "merge", "-i"])
        self.assertNotIn("--op", rk_default_sum)
        rk_diff = rk_merge_argv("/rk", "difference", ["/tmp/a.rkdb"], Path("/tmp/o.rkdb"))
        self.assertIn("--op", rk_diff)
        self.assertEqual(rk_diff[rk_diff.index("--op") + 1], "difference")

    def test_read_rk_v3_distinct_header_offset(self):
        with tempfile.TemporaryDirectory() as d:
            p = Path(d) / "t.rkdb"
            hdr = bytearray(64)
            hdr[0:4] = b"RKDB"
            struct.pack_into("<H", hdr, 4, 3)
            struct.pack_into("<Q", hdr, 48, 36832270)
            p.write_bytes(bytes(hdr))
            self.assertEqual(read_rk_v3_distinct(p), 36832270)


if __name__ == "__main__":
    unittest.main()
