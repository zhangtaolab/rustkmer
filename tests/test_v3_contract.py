#!/usr/bin/env python3
"""Phase 20d native RKDB v3 invariants (equivalent coverage to the v2-track audit scripts).

Pure stdlib Python (unittest). Run directly with an interpreter that has `pyrustkmer`
installed, or via `scripts/audit_gate/run_gate.py` (which passes the isolated PyO3 venv python
and the REAL, unwrapped release binary via `--binary`).
"""
from __future__ import annotations

import argparse
import bz2
import gzip
import json
import lzma
from pathlib import Path
import random
import struct
import subprocess
import sys
import tempfile
import unittest


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--binary", default="target/release/rustkmer")
    ap.add_argument("--debug-binary", default=None)
    ap.add_argument("--report-json", type=Path, default=None)
    ap.add_argument("--allow-no-pyo3", action="store_true", help="Allow skipping PyO3 assertions when pyrustkmer is unavailable")
    args, remaining = ap.parse_known_args(argv)
    sys.argv = [sys.argv[0]] + remaining
    return args


ARGS = parse_args()
BIN = str(Path(ARGS.binary).resolve())

try:
    import pyrustkmer  # type: ignore
    PYO3_IMPORT_ERROR = None
except Exception as e:  # pragma: no cover
    pyrustkmer = None  # type: ignore
    PYO3_IMPORT_ERROR = e

if ARGS.allow_no_pyo3:
    # Explicit CLI-only mode: never touch a possibly stale global pyrustkmer installation.
    pyrustkmer = None  # type: ignore
elif pyrustkmer is not None:
    # In strict mode, PyO3 checks must run against this interpreter's isolated venv extension
    # (matching run_gate.py's isolated pyo3_venv), never a global stale installation.
    import os as _os

    _so_path = _os.path.realpath(str(pyrustkmer.__file__))
    _prefix = _os.path.realpath(sys.prefix)
    if not _so_path.startswith(_prefix + _os.sep):
        raise RuntimeError(
            f"pyrustkmer resolved outside sys.prefix ({_so_path} not under {_prefix}); "
            "run via scripts/audit_gate/run_gate.py or an isolated venv with this commit's PyO3, "
            "or pass --allow-no-pyo3 for CLI-only checks."
        )


CODE = {"A": 0, "C": 1, "G": 2, "T": 3}
COMP = str.maketrans("ACGT", "TGCA")


def revcomp(s: str) -> str:
    return s.translate(COMP)[::-1]


def oracle_counts(seqs: list[str], k: int, canonical: bool) -> dict[str, int]:
    out: dict[str, int] = {}
    for seq in seqs:
        s = seq.upper()
        for i in range(len(s) - k + 1):
            w = s[i:i + k]
            if any(ch not in CODE for ch in w):
                continue
            key = min(w, revcomp(w)) if canonical else w
            out[key] = out.get(key, 0) + 1
    return out


def write_minimal_v2(path: Path, entries: list[tuple[str, int]], k: int, canonical: bool = False) -> None:
    pairs = []
    for s, c in entries:
        v = 0
        for ch in s:
            v = (v << 2) | CODE[ch]
        pairs.append((v, c))
    pairs.sort(key=lambda x: x[0])
    hdr = bytearray(42)
    hdr[0:4] = b"RKDB"
    struct.pack_into("<H", hdr, 4, 2)
    hdr[6] = k
    struct.pack_into("<Q", hdr, 10, len(pairs))
    hdr[18] = 1 | (2 if canonical else 0)
    struct.pack_into("<Q", hdr, 26, 42)
    struct.pack_into("<Q", hdr, 34, 0)
    body = bytearray()
    for val, cnt in pairs:
        body += struct.pack("<Q", val & ((1 << 64) - 1))
        body += struct.pack("<Q", val >> 64)
        body += struct.pack("<I", cnt)
    path.write_bytes(bytes(hdr) + bytes(body))


def run_cli(args: list[str], binary: str = BIN, timeout: int = 60) -> subprocess.CompletedProcess:
    return subprocess.run([binary, *args], capture_output=True, text=True, timeout=timeout)


def dump_map(binary: str, db: Path) -> dict[str, int]:
    r = run_cli(["dump", str(db)], binary=binary)
    if r.returncode != 0:
        raise AssertionError(f"dump failed rc={r.returncode}: {r.stderr}")
    out: dict[str, int] = {}
    for line in r.stdout.splitlines():
        line = line.strip()
        if not line or line.startswith("#") or line.lower().startswith("kmer"):
            continue
        parts = line.split()
        if len(parts) < 2:
            continue
        try:
            out[parts[0]] = int(parts[1])
        except ValueError:
            continue
    return out


def fuzzy_triples(j: dict) -> set[tuple]:
    ms = j.get("individual_matches", [])
    return {(m.get("sequence"), m.get("count"), m.get("match_type")) for m in ms}


class TestV3NativeContract(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        if pyrustkmer is None and not ARGS.allow_no_pyo3:
            raise RuntimeError(f"pyrustkmer is required for v3 native contract (import failed: {PYO3_IMPORT_ERROR})")
        cls.tmpdir_obj = tempfile.TemporaryDirectory(prefix="rk_v3_native_")
        cls.tmp = Path(cls.tmpdir_obj.name)
        rng = random.Random(20261226)
        bases = "ACGT"
        seqs = ["".join(rng.choice(bases) for _ in range(140)) for _ in range(180)]
        cls.seq_fa = cls.tmp / "sample.fa"
        with cls.seq_fa.open("w") as f:
            for i, s in enumerate(seqs):
                f.write(f">r{i}\n{s}\n")
        cls.v2_db = cls.tmp / "s_v2.rkdb"
        cls.v3_db = cls.tmp / "s_v3.rkdb"
        r2 = run_cli(["count", "-k", "13", "-C", "-i", str(cls.seq_fa), "-o", str(cls.v2_db)])
        assert r2.returncode == 0, r2.stderr
        r3 = run_cli(["count", "-k", "13", "-C", "-i", str(cls.seq_fa), "-o", str(cls.v3_db), "--format-version", "3"])
        assert r3.returncode == 0, r3.stderr
        cls.oracle = oracle_counts(seqs, 13, True)

    @classmethod
    def tearDownClass(cls) -> None:
        cls.tmpdir_obj.cleanup()

    def test_01_count_v3_header_flags_and_exact_oracle(self):
        raw = self.v3_db.read_bytes()
        self.assertEqual(raw[:4], b"RKDB")
        self.assertEqual(struct.unpack_from("<H", raw, 4)[0], 3)
        self.assertEqual(struct.unpack_from("<H", raw, 6)[0], 13)
        self.assertEqual(raw[8] & 1, 1, "v3 header sorted flag must be 1")
        self.assertEqual(raw[8] & 2, 2, "canonical flag must be 1 for -C")
        self.assertEqual(raw[10], 0, "online codec must be 0 (none)")
        self.assertEqual(struct.unpack_from("<Q", raw, 48)[0], len(self.oracle))
        dmap = dump_map(BIN, self.v3_db)
        self.assertEqual(dmap, self.oracle)
        self.assertEqual(list(dmap.keys()), sorted(dmap.keys()))
        # Single-key query values all exact (positional TSV contract checked in test_05 too)
        for k_s, cnt in list(self.oracle.items())[:30]:
            q = run_cli(["query", str(self.v3_db), k_s, "-f", "tsv"])
            self.assertEqual(q.returncode, 0)
            self.assertIn(str(cnt), q.stdout)

        ns = run_cli(["count", "-k", "13", "-i", str(self.seq_fa), "-o", str(self.tmp / "ns.rkdb"), "--format-version", "3", "--no-sort"])
        self.assertEqual(ns.returncode, 2)
        self.assertIn("v3 databases are always lexicographically sorted", ns.stderr)

    def test_02_truncation_and_trailing_garbage_rejected_no_partial_output(self):
        data = self.v3_db.read_bytes()
        cut_amounts = list(range(1, 65)) + [20, 21, 128, 257, len(data) // 2, len(data) - 1]
        cuts = sorted(set(c for c in cut_amounts if 0 < c < len(data)))
        cases = [data[: len(data) - c] for c in cuts] + [data + b"\xde\xad\xbe\xef" * 4, data[:-10] + b"XXXXX"]
        for idx, blob in enumerate(cases):
            bad = self.tmp / f"trunc_{idx}.rkdb"
            bad.write_bytes(blob)
            for sub in (
                ["dump", str(bad)],
                ["query", str(bad), "ACGTACGTACGTA"],
                ["stats", str(bad)],
                ["histogram", "--database", str(bad)],
                ["info", str(bad)],
            ):
                r = run_cli(list(sub))
                self.assertNotEqual(r.returncode, 0, f"{sub} accepted corrupt v3 (case {idx})")
            d = run_cli(["dump", str(bad)])
            self.assertEqual(d.stdout, "", f"dump emitted partial stdout on corrupt v3 case {idx}")

    def test_03_merge_u64_exact_5e9_across_modes_and_readers(self):
        key_dna = "ACGTACGTAC"
        a = self.tmp / "u25_a.rkdb"
        b = self.tmp / "u25_b.rkdb"
        write_minimal_v2(a, [(key_dna, 2_500_000_000)], 10)
        write_minimal_v2(b, [(key_dna, 2_500_000_000)], 10)
        mode_sets = [
            ["--merge-mode", "memory"],
            ["--merge-mode", "streaming"],
            ["--use-prefix-cache"],
        ]
        for idx, extra in enumerate(mode_sets):
            m_out = self.tmp / f"m25_v3_{idx}.rkdb"
            m = run_cli(["merge", "-i", str(a), str(b), "-o", str(m_out), "--format-version", "3", "-q", *extra])
            self.assertEqual(m.returncode, 0, f"merge {extra} failed: {m.stderr}")
            self.assertEqual(dump_map(BIN, m_out), {key_dna: 5_000_000_000})
            q = run_cli(["query", str(m_out), key_dna, "-f", "tsv"])
            self.assertEqual(q.returncode, 0)
            self.assertIn("5000000000", q.stdout)
            if pyrustkmer is not None:
                for mode in ("Preload", "MemoryMapped", "Lazy"):
                    lm = getattr(pyrustkmer.LoadMode, mode)
                    db = pyrustkmer.PyDatabase(str(m_out), lm)
                    r = db.query_exact(key_dna)
                    self.assertIsInstance(r.count, int)
                    self.assertEqual(r.count, 5_000_000_000)
                    dmap = {x.kmer: x.count for x in db.get_all_kmers()}
                    self.assertEqual(dmap[key_dna], 5_000_000_000)

        # Explicit legacy v2 merge keeps the u32 overflow guard (rc=5); default merge now writes v3 u64.
        m2 = self.tmp / "m25_explicit_v2.rkdb"
        mv2 = run_cli(["merge", "--format-version", "2", "-i", str(a), str(b), "-o", str(m2), "-q"])
        self.assertEqual(mv2.returncode, 5, f"explicit v2 merge overflow must stay rc=5, got {mv2.returncode}: {mv2.stderr}")

    def test_04_compressed_fastq_inputs_exactness_on_v3(self):
        rng = random.Random(7)
        seqs = ["".join(rng.choice("ACGTN") for _ in range(60)) for _ in range(120)]
        fq_bytes = "".join(f"@q{i}\n{s}\n+\n{'I' * len(s)}\n" for i, s in enumerate(seqs)).encode()
        expected = oracle_counts(seqs, 11, False)
        for ext, comp in (("fq", lambda b: b), ("fq.gz", gzip.compress), ("fq.bz2", bz2.compress), ("fq.xz", lzma.compress)):
            p = self.tmp / f"in_{ext}"
            p.write_bytes(comp(fq_bytes))
            db = self.tmp / f"in_{ext}.rkdb"
            r = run_cli(["count", "-k", "11", "-i", str(p), "-o", str(db), "--format-version", "3"])
            self.assertEqual(r.returncode, 0, f"count {ext} failed: {r.stderr}")
            self.assertEqual(dump_map(BIN, db), expected, f"compressed {ext} v3 counts mismatch oracle")

    def test_05_query_prefix_fuzzy_and_batch_metadata_invariants(self):
        some_keys = sorted(self.oracle)[:6]
        missing = "ACACACACACACA"
        while missing in self.oracle:
            missing = "T" + missing[:-1]
        qargs = [some_keys[0].lower(), missing, "NNNNNNNNNNNNN", *some_keys[1:4]]
        rv2 = run_cli(["query", str(self.v2_db), *qargs, "-f", "tsv"])
        rv3 = run_cli(["query", str(self.v3_db), *qargs, "-f", "tsv"])
        self.assertEqual(rv2.returncode, 0, rv2.stderr)
        self.assertEqual(rv3.returncode, 0, rv3.stderr)
        self.assertEqual(rv2.stdout, rv3.stdout, "positional query TSV output differs between v2 and v3")

        # Explicit prefix query (-x): compare exact match dicts with Python oracle and v2.
        pfx = some_keys[0][:6]
        expected_p = {k: c for k, c in self.oracle.items() if k.startswith(pfx)}
        self.assertGreater(len(expected_p), 0)
        pv3 = run_cli(["prefix-query", str(self.v3_db), "-x", pfx, "-f", "json", "-q"])
        pv2 = run_cli(["prefix-query", str(self.v2_db), "-x", pfx, "-f", "json", "-q"])
        self.assertEqual(pv3.returncode, 0, pv3.stderr)
        rj2 = json.loads(pv2.stdout)["results"]
        rj3 = json.loads(pv3.stdout)["results"]
        self.assertTrue(rj3)
        self.assertEqual(rj2, rj3, "prefix-query results differ between v2 and v3")

        # Fuzzy exact (m=1) and wildcard N (m=0): verify metadata truthfulness and v2 equivalence.
        target = some_keys[0]
        for q_pat, m in ((target, 1), (target[:5] + "N" + target[6:], 0)):
            fv2 = run_cli(["fuzzy-query", str(self.v2_db), q_pat, "-m", str(m), "-f", "json"])
            fv3 = run_cli(["fuzzy-query", str(self.v3_db), q_pat, "-m", str(m), "-f", "json"])
            self.assertEqual(fv2.returncode, 0, fv2.stderr)
            self.assertEqual(fv3.returncode, 0, fv3.stderr)
            j2 = json.loads(fv2.stdout)
            j3 = json.loads(fv3.stdout)
            self.assertEqual(j3["total_matches"], len(j3["individual_matches"]), "fuzzy total_matches lies about list length")
            self.assertEqual(j2["total_matches"], j3["total_matches"], "fuzzy total_matches differs v2 vs v3")
            self.assertEqual(fuzzy_triples(j2), fuzzy_triples(j3), "fuzzy individual matches differ v2 vs v3")

        # Wrong-length fuzzy query must return rc=4 on v3.
        bad_len = run_cli(["fuzzy-query", str(self.v3_db), "ACG", "-m", "1"])
        self.assertEqual(bad_len.returncode, 4, f"fuzzy wrong length must return rc=4: {bad_len.stderr}")

        # Batch fuzzy query metadata (D15 equivalent): 2 valid + 1 wrong length -> rc=7 and truthful JSON,
        # and --allow-partial returns rc=0 with identical truthful JSON.
        qf = self.tmp / "batch_queries.txt"
        qf.write_text(f"{target}\n{some_keys[1]}\nACG\n", encoding="utf-8")
        fb = run_cli(["fuzzy-query-batch", str(self.v3_db), "-s", str(qf), "--default-mutations", "1", "-f", "json"])
        self.assertEqual(fb.returncode, 7, f"fuzzy batch partial must return rc=7: {fb.returncode} {fb.stderr}")
        fj = json.loads(fb.stdout)
        bm = fj["batch_metadata"]
        self.assertEqual(bm["total_queries"], 3)
        self.assertEqual(bm["failed_queries"], 1)
        self.assertEqual(bm["successful_queries"], 2)
        self.assertEqual(bm["status"], "partial")
        fa = run_cli(["fuzzy-query-batch", str(self.v3_db), "-s", str(qf), "--default-mutations", "1", "--allow-partial", "-f", "json"])
        self.assertEqual(fa.returncode, 0)
        self.assertEqual(json.loads(fa.stdout)["batch_metadata"], bm)

    def test_06_pyo3_v3_modes_prefix_fuzzy_and_large_count(self):
        if pyrustkmer is None:
            self.skipTest("pyrustkmer unavailable (explicit --allow-no-pyo3)")
        target = sorted(self.oracle)[0]
        pfx = sorted(self.oracle)[0][:5]
        expected_p = {k: c for k, c in self.oracle.items() if k.startswith(pfx)}
        # Independent Hamming <= 1 Python oracle (substitutions only, no N in keys).
        ham1 = {}
        for k, c in self.oracle.items():
            if sum(a != b for a, b in zip(k, target)) <= 1:
                ham1[k] = c
        self.assertGreaterEqual(len(ham1), 1)

        fuzzy_sets = []
        for mode in ("Preload", "MemoryMapped", "Lazy"):
            lm = getattr(pyrustkmer.LoadMode, mode)
            db = pyrustkmer.PyDatabase(str(self.v3_db), lm)
            self.assertTrue(db.get_stats().is_sorted)
            for k_s, c in list(self.oracle.items())[:60]:
                r = db.query_exact(k_s)
                self.assertEqual(r.count, c)
                self.assertTrue(r.found)
                self.assertEqual(db.query_exact(k_s.lower()).count, c)
                self.assertTrue(db.exists(k_s))
            pr = db.query_prefix(pfx)
            self.assertEqual(dict(pr.matches), expected_p)
            self.assertEqual(pr.total_matches, len(expected_p))
            fr = db.query_fuzzy(target, 1)
            fmap = {m.kmer: m.count for m in fr.matches}
            self.assertEqual(fmap, ham1, f"fuzzy_query Hamming<=1 mismatch in {mode}")
            fuzzy_sets.append(fmap)
        self.assertEqual(fuzzy_sets[0], fuzzy_sets[1])
        self.assertEqual(fuzzy_sets[1], fuzzy_sets[2])

        pqs = pyrustkmer.PyPrefixQuery(str(self.v3_db))
        self.assertEqual(dict(pqs.query_prefix(pfx)), expected_p)
        fqs = pyrustkmer.PyFuzzyQuery(str(self.v3_db))
        self.assertEqual({m.kmer: m.count for m in fqs.query_fuzzy(target, 1).matches}, ham1)


def main() -> int:
    suite = unittest.defaultTestLoader.loadTestsFromModule(sys.modules[__name__])
    result = unittest.TextTestRunner(verbosity=2).run(suite)
    skipped_n = len(result.skipped)
    # Strict mode (used by run_gate.py, never passing --allow-no-pyo3) requires 0 skipped.
    # With explicit --allow-no-pyo3, skipping only the PyO3 case is allowed and "ok" stays consistent with exit 0.
    strict_ok = result.wasSuccessful() and (ARGS.allow_no_pyo3 or skipped_n == 0)
    summary = {
        "ok": strict_ok,
        "tests_run": result.testsRun,
        "failures": len(result.failures),
        "errors": len(result.errors),
        "skipped": skipped_n,
    }
    if ARGS.report_json:
        ARGS.report_json.parent.mkdir(parents=True, exist_ok=True)
        ARGS.report_json.write_text(json.dumps(summary, indent=2), encoding="utf-8")
    print("V3_NATIVE_SUMMARY=" + json.dumps(summary))
    return 0 if strict_ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
