"""Unit tests for Phase 19 multi_tool aligner and count_pass (stdlib only, no docker required)."""
from __future__ import annotations

import struct
import subprocess
import tempfile
import unittest
from pathlib import Path

from scripts.bench.multi_tool import aligner, count_pass as cp


def build_tiny_rkdb(path: Path, counts: dict[str, int], k: int) -> None:
    base_bits = {"A": 0, "C": 1, "G": 2, "T": 3}
    items = sorted(counts.items())
    hdr = bytearray(42)
    hdr[0:4] = b"RKDB"
    struct.pack_into("<H", hdr, 4, 2)
    hdr[6] = k
    struct.pack_into("<Q", hdr, 10, len(items))
    hdr[18] = 1  # sorted flag (canonical bit irrelevant for reader test)
    struct.pack_into("<Q", hdr, 26, 42)
    struct.pack_into("<Q", hdr, 34, 0)
    body = bytearray()
    for s, c in items:
        v = 0
        for ch in s:
            v = (v << 2) | base_bits[ch]
        body += v.to_bytes(16, "little") + struct.pack("<I", c)
    path.write_bytes(bytes(hdr) + bytes(body))


class TestAligner(unittest.TestCase):
    def setUp(self):
        self.cfg = aligner.load_config()

    def test_kmc_alignment_and_cs_guard(self):
        argv = aligner.kmc_count_argv(self.cfg, "kmc", "in.fq", "out", 31, True, 20, "/tmp/kmc_tmp")
        self.assertIn("-ci1", argv)
        self.assertIn("-cs1000000", argv)
        self.assertIn("-fq", argv)
        self.assertNotIn("-b", argv)
        self.assertEqual(argv[-3:], ["in.fq", "out", "/tmp/kmc_tmp"])
        self.assertEqual(aligner.kmc_format_flag("x.fa.gz"), "-fa")
        self.assertEqual(aligner.kmc_format_flag("x.fasta"), "-fa")
        self.assertEqual(aligner.kmc_format_flag("x.fq.gz"), "-fq")
        kmc_fa = aligner.kmc_count_argv(self.cfg, "kmc", "in.fa", "out", 31, True, 20, "/tmp/t")
        self.assertIn("-fa", kmc_fa)

        argv_nc = aligner.kmc_count_argv(self.cfg, "kmc", "in.fq", "out", 31, False, 20, "/tmp/kmc_tmp")
        self.assertIn("-b", argv_nc)

        bad = dict(self.cfg)
        bad["alignment"] = dict(self.cfg["alignment"], kmc_max_count_cap_flag="-cs1000", kmc_max_count_cap=1000)
        with self.assertRaises(ValueError):
            aligner.kmc_count_argv(bad, "kmc", "in.fq", "out", 31, True, 20, "/tmp/t")

    def test_jf_grid_canonical_timing_and_gz_generator(self):
        argv = aligner.jellyfish_count_argv(self.cfg, "jf", "in.fq", "out.jf", 31, True, 20, "80M", "t.txt")
        self.assertIn("-C", argv)
        self.assertIn("80M", argv)
        self.assertIn("--timing", argv)
        self.assertNotIn("-g", argv)
        self.assertEqual(argv[-1], "in.fq")

        with self.assertRaises(ValueError):
            aligner.jellyfish_count_argv(self.cfg, "jf", "in.fq", "out.jf", 31, True, 20, "999M")

        with tempfile.TemporaryDirectory() as d:
            gz = Path(d) / "reads.fq.gz"
            gz.write_bytes(b"fake")
            gen = str(Path(d) / "gen.txt")
            aligner.write_jf_generator_file(self.cfg, str(gz), gen)
            txt = Path(gen).read_text().strip()
            self.assertTrue(txt.startswith("gzip -dc "))
            argv_gz = aligner.jellyfish_count_argv(self.cfg, "jf", str(gz), "o.jf", 31, True, 20, "320M", None, gen)
            self.assertIn("-g", argv_gz)
            self.assertIn(gen, argv_gz)
            self.assertNotIn(str(gz), argv_gz[-2:])

            pipe = aligner.jellyfish_pipe_argv(self.cfg, "jf", str(gz), "o.jf", 31, True, 20, "320M")
            script = pipe[-1]
            self.assertIn("pipefail", script)
            self.assertIn("gzip -dc", script)
            self.assertIn("/dev/stdin", script)

        # Compressed input without gen file must raise rather than silently passing .gz to JF std::ifstream.
        with self.assertRaises(ValueError):
            aligner.jellyfish_count_argv(self.cfg, "jf", "in.fq.gz", "out.jf", 31, True, 20, "80M")

    def test_meryl_and_rustkmer_argv(self):
        mc = aligner.meryl_count_argv(self.cfg, "meryl", "in.fa", "/tmp/mdb", 31, True, 8)
        self.assertEqual(mc[1], "count")
        mnc = aligner.meryl_count_argv(self.cfg, "meryl", "in.fa", "/tmp/mdb", 31, False, 8)
        self.assertEqual(mnc[1], "count-forward")
        mp = aligner.meryl_print_argv(self.cfg, "meryl", "/tmp/mdb")
        self.assertEqual(mp, ["meryl", "print", "/tmp/mdb"])

        rc = aligner.rustkmer_count_argv("rk", ["a.fq", "b.fq"], "o.rkdb", 31, True, 20)
        self.assertIn("-C", rc)
        self.assertIn("a.fq", rc)
        self.assertIn("b.fq", rc)
        rc_nc = aligner.rustkmer_count_argv("rk", "a.fq", "o.rkdb", 31, False, 20)
        self.assertNotIn("-C", rc_nc)


class TestCountPass(unittest.TestCase):
    def test_normalize_canon_dict_meryl_actg(self):
        # Pair s and rc(s) where ACTG order picks a different representative than ASCII min:
        # find any k-mer where meryl ACTG-min != ASCII-min, then verify normalize_canon_dict maps it.
        import itertools
        found_pair = None
        actg_rank = {"A": 0, "C": 1, "T": 2, "G": 3}
        for tup in itertools.product("ACGT", repeat=5):
            w = "".join(tup)
            r = cp.rc(w)
            actg_min = w if [actg_rank[x] for x in w] < [actg_rank[x] for x in r] else r
            ascii_min = cp.canonical(w)
            if actg_min != ascii_min:
                found_pair = (actg_min, ascii_min)
                break
        self.assertIsNotNone(found_pair)
        rep, std_key = found_pair
        norm = cp.normalize_canon_dict({rep: 7, std_key: 3})
        self.assertEqual(norm, {std_key: 10})

    def test_rkdb_reader_and_oracle_and_full_verify(self):
        k = 5
        oracle_seqs = ["ACGTACGTNNACGTACGT", "acgtacgt", "ACG", "AAAAC"]  # N, lowercase, short read, unique singleton
        expected: dict[str, int] = {}
        for s in oracle_seqs:
            u = s.upper()
            for i in range(len(u) - k + 1):
                w = u[i:i + k]
                if all(c in "ACGT" for c in w):
                    kk = cp.canonical(w)
                    expected[kk] = expected.get(kk, 0) + 1

        with tempfile.TemporaryDirectory() as d:
            rkdb = Path(d) / "t.rkdb"
            build_tiny_rkdb(rkdb, expected, k)
            got = dict(cp.iter_rkdb(rkdb))
            self.assertEqual(got, expected)

            fq = Path(d) / "t.fq"
            fq.write_text("".join(f"@r{i}\n{s}\n+\n{'I' * len(s)}\n" for i, s in enumerate(oracle_seqs)))
            parsed = cp.oracle_counter([fq], k, True)
            self.assertEqual(parsed, expected)

            good = cp.verify_full_against_oracle(expected, {"rk": dict(got)}, sample_n=20, top_n=5, absent_n=5, seed=1)
            self.assertTrue(good["count_pass"])
            self.assertTrue(good["tools"]["rk"]["full_dict_exact_match"])

            # Dropping a singleton must fail count_pass.
            broken_singleton = dict(expected)
            self.assertIn("AAAAC", expected)
            self.assertEqual(expected["AAAAC"], 1)
            one_k = "AAAAC"
            del broken_singleton[one_k]
            bad1 = cp.verify_full_against_oracle(expected, {"kmc_like": broken_singleton}, sample_n=20, seed=1)
            self.assertFalse(bad1["count_pass"])
            self.assertFalse(bad1["tools"]["kmc_like"]["singletons_kept"])

            # Simulating a counter cap at (max-1) must fail max_count_exact and total_obs.
            if max(expected.values()) > 1:
                cap_val = max(expected.values()) - 1
                capped = {kk: min(vv, cap_val) for kk, vv in expected.items()}
                bad2 = cp.verify_full_against_oracle(expected, {"trunc": capped}, sample_n=20, seed=1)
                self.assertFalse(bad2["count_pass"])
                self.assertFalse(bad2["tools"]["trunc"]["max_count_exact"])

    def test_validate_dump_stream_with_actg_representative_and_absent(self):
        with tempfile.TemporaryDirectory() as d:
            # Two sample keys q1, q2; in dump one is stored under rc(q) (like meryl ACTG representative).
            q1 = "ACGTTGCAGTCCGATCG"
            q2 = "TTGCAACGTACGTACG"
            q1_std = cp.canonical(q1)
            q2_std = cp.canonical(q2)
            # Store q2 under its reverse complement rc(q2) to simulate meryl's representative choice.
            lines = [
                "# meryl-like header line",
                f"{q1_std}\t3",
                f"{cp.rc(q2)}\t5",
                "GATTACAGATTACA\t1",
            ]
            dump_file = Path(d) / "dump.txt"
            dump_file.write_text("\n".join(lines) + "\n")
            sample_expected = {q1_std: 3, q2_std: 5}
            absent_keys = ["CCCCCCCCCCCCCCCCC"]
            want, sexp, aset = cp.build_canon_want_and_expected(sample_expected, absent_keys)
            sk_file = Path(d) / "want.txt"
            sk_file.write_text("\n".join(want) + "\n")
            found = str(Path(d) / "found.txt")

            res = cp.validate_dump_stream_against_expected(
                ["cat", str(dump_file)], str(sk_file), found, sexp, aset, 3, 9, "fake_tool"
            )
            self.assertTrue(res["count_pass"], res)
            self.assertEqual(res["distinct_from_full_dump_line_count"], 3)
            self.assertEqual(res["total_observations_from_full_dump_sum"], 9)

            # Wrong expected distinct must fail count_pass.
            res_bad = cp.validate_dump_stream_against_expected(
                ["cat", str(dump_file)], str(sk_file), found, sexp, aset, 4, 9, "fake_tool_bad"
            )
            self.assertFalse(res_bad["count_pass"])
            self.assertFalse(res_bad["distinct_exact"])

            # Inserting an absent probe into dump must trigger absent_false_positives.
            dump_file.write_text("\n".join(lines + ["CCCCCCCCCCCCCCCCC\t2"]) + "\n")
            res_fp = cp.validate_dump_stream_against_expected(
                ["cat", str(dump_file)], str(sk_file), found, sexp, aset, None, None, "fake_fp"
            )
            self.assertFalse(res_fp["count_pass"])
            self.assertGreaterEqual(res_fp["absent_false_positives"], 1)

    def test_awk_stream_summary_direct_sum(self):
        with tempfile.TemporaryDirectory() as d:
            dump = Path(d) / "dump.txt"
            # Include singleton lines and a high-count line.
            rows = [("AAAAA", 100000), ("CCCCC", 1), ("GGGGG", 1), ("TTTTT", 3)]
            dump.write_text("\n".join(f"{k_}\t{v_}" for k_, v_ in rows) + "\n")
            sk = Path(d) / "sk.txt"
            sk.write_text("AAAAA\nGGGGG\nZZZZZ\n")
            found_f = Path(d) / "found.txt"
            n, total, found = cp.awk_stream_summary(str(dump), str(sk), str(found_f))
            self.assertEqual(n, 4)
            self.assertEqual(total, 100005)
            self.assertEqual(found, {"AAAAA": 100000, "GGGGG": 1})


if __name__ == "__main__":
    unittest.main()
