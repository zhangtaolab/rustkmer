"""Unit tests for pure oracle/parsing helpers and baseline check in p22_input_gates.py."""
from __future__ import annotations

import importlib.util
import json
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "p22_input_gates.py"


def load_module():
    spec = importlib.util.spec_from_file_location("p22_input_gates", SCRIPT)
    mod = importlib.util.module_from_spec(spec)
    assert spec.loader is not None
    spec.loader.exec_module(mod)
    return mod


class P22InputGateHelpersTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.mod = load_module()

    def test_python_count_oracle_canonical_and_noncanonical(self):
        reads = ["ACGTACGT", "TTTTACGT"]
        nc = self.mod.python_count_oracle(reads, 3, False)
        c = self.mod.python_count_oracle(reads, 3, True)
        self.assertEqual(sum(nc.values()), 2 * 6)
        # ACGT palindrome canonical with itself
        self.assertIn("ACG", c)
        self.assertTrue(all(len(k) == 3 for k in c))

    def test_brute_per_read_handles_n_and_short_reads(self):
        host = {"ACG": 5, "CGT": 0}
        records = [("r1", "ACGTAC"), ("r_short", "AC"), ("r_n", "ANNACG")]
        out = self.mod.brute_per_read(records, host, k=3, canonical=False)
        self.assertEqual(out[0]["total_valid_windows"], 4)
        # r1 windows ACG(5), CGT(0), GTA(0), TAC(0) -> valid=4, matched=1
        self.assertEqual(out[0]["matched_windows"], 1)
        self.assertEqual(out[1]["total_valid_windows"], 0)
        self.assertEqual(out[1]["matched_fraction"], 0.0)
        self.assertEqual(out[1]["mean_count"], 0.0)
        # r_n = A N N A C G -> only window ending ACG? positions 0:ANN(skip),1:NNA(skip),2:NAC(skip),3:ACG(valid,count=5)
        self.assertEqual(out[2]["total_valid_windows"], 1)
        self.assertEqual(out[2]["matched_windows"], 1)

    def test_parse_tsv_per_read_and_header_check(self):
        text = (
            "read_id\ttotal_valid_windows\tmatched_windows\tmatched_fraction\tmean_count\n"
            "r1\t10\t5\t0.5\t2.25\n"
        )
        rows = self.mod.parse_tsv_per_read(text)
        self.assertEqual(len(rows), 1)
        self.assertEqual(rows[0]["matched_windows"], 5)
        self.assertAlmostEqual(rows[0]["mean_count"], 2.25)
        with self.assertRaises(RuntimeError):
            self.mod.parse_tsv_per_read("wrong\theader\n1\t2\n")

    def test_zstd_compress_pure_python_block_structure(self):
        for size in (0, 1, 255, 256, 70000):
            payload = bytes((i * 37) % 256 for i in range(size))
            frame = self.mod.zstd_compress(payload)
            self.assertEqual(frame[:4], b"\x28\xb5\x2f\xfd")
            # Reference decode if CPython 3.14+ compression.zstd exists; else verify raw-block framing lengths.
            try:
                from compression import zstd as cz  # type: ignore
            except ModuleNotFoundError:
                cz = None
            if cz is not None:
                self.assertEqual(cz.decompress(frame), payload)
            else:
                # Walk raw blocks from header end to verify exact payload reconstruction without a zstd library.
                pos = 4
                fhd = frame[pos]
                pos += 1
                pos += 1 if (fhd & 0x20) and (fhd >> 6) == 0 else (8 if (fhd >> 6) == 3 else 2)
                out = bytearray()
                while True:
                    hdr = int.from_bytes(frame[pos : pos + 3], "little")
                    pos += 3
                    bsize = hdr >> 3
                    self.assertEqual((hdr >> 1) & 3, 0)  # block_type == 0 (Raw)
                    out.extend(frame[pos : pos + bsize])
                    pos += bsize
                    if hdr & 1:
                        break
                self.assertEqual(bytes(out), payload)
                self.assertEqual(pos, len(frame))

    def test_check_baseline_structure(self):
        good = {
            "gate": self.mod.GATE_NAME,
            "all_pass": True,
            "rk_binary_sha256_unchanged": True,
            "worktree_head": "abc123",
            "sections": {k: {"pass": True} for k in ("a", "b", "c", "d")},
        }
        with tempfile.TemporaryDirectory() as td:
            p = Path(td) / "b.json"
            p.write_text(json.dumps(good))
            self.assertTrue(self.mod.check_baseline(p))
            bad = dict(good)
            bad["sections"] = dict(good["sections"])
            bad["sections"]["b"] = {"pass": False}
            p.write_text(json.dumps(bad))
            self.assertFalse(self.mod.check_baseline(p))


if __name__ == "__main__":
    unittest.main()
