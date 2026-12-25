#!/usr/bin/env python3
"""
Self-contained bug reproduction & oracle test suite for rustkmer @ 03db7ec3c5e26dbf4f3bb6cb2814204ad9eb32e0.

Pure Python stdlib. Creates its own synthetic .rkdb v2 fixtures and FASTA files in a
work directory (never writes to the rustkmer repository). Uses prebuilt rustkmer
binaries (release and/or debug) and an optional Python interpreter with the
`pyrustkmer` (PyO3) wheel built from 03db7ec.

Modes:
  --mode buggy     Asserts that every documented bug reproduces (exits 0 iff all pass).
                   Positive-control checks also assert correct behavior so the
                   harness itself is validated.
  --mode expected  Asserts biologically/mathematically expected behavior (exits 1
                   while bugs remain; maintainers can run this after applying fixes).

Examples:
  python3 reproduce_addendum_bugs.py --mode buggy
  python3 reproduce_addendum_bugs.py --mode expected --workdir /tmp/rustkmer_expected
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import struct
import subprocess
import sys
from collections import Counter
from pathlib import Path

BASE_COMMIT = "03db7ec3c5e26dbf4f3bb6cb2814204ad9eb32e0"
DEFAULT_SCR = Path("/home/forrest/.hermes/profiles/coder/cache/scratch")

B2 = {"A": 0, "C": 1, "G": 2, "T": 3}
DEC2 = "ACGT"
RC_TABLE = str.maketrans("ACGT", "TGCA")


def enc(s: str) -> int:
    v = 0
    for ch in s:
        v = (v << 2) | B2[ch]
    return v


def dec(v: int, k: int) -> str:
    out = []
    for _ in range(k):
        out.append(DEC2[v & 3])
        v >>= 2
    return "".join(reversed(out))


def revcomp(s: str) -> str:
    return s.translate(RC_TABLE)[::-1]


def canon(s: str) -> str:
    return min(s, revcomp(s))


def hamming(a: str, b: str) -> int:
    return sum(x != y for x, y in zip(a, b))


def sha256_file(p: Path) -> str | None:
    if not p.exists() or not p.is_file():
        return None
    h = hashlib.sha256()
    with open(p, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def write_rkdb(path: Path, pairs: list[tuple[str, int]], k: int, canonical: bool, sorted_flag: bool) -> None:
    """Write rustkmer .rkdb v2 format (42-byte header + 20B records u128-LE + u32-LE)."""
    items = [(enc(s), int(c)) for s, c in pairs]
    if sorted_flag:
        items.sort(key=lambda x: x[0])
    total = len(items)
    flags = (1 if sorted_flag else 0) | (2 if canonical else 0)
    hdr = struct.pack("<4sHBBHQB7sQQ", b"RKDB", 2, k, 0, 0, total, flags, b"\x00" * 7, 42, 0)
    assert len(hdr) == 42
    body = b"".join(struct.pack("<QQI", key & ((1 << 64) - 1), key >> 64, cnt) for key, cnt in items)
    path.write_bytes(hdr + body)


def read_rkdb_raw(path: Path) -> dict:
    data = path.read_bytes()
    magic, ver, k, _p1, _p2, total, flags, _pad, doff, _ioff = struct.unpack("<4sHBBHQB7sQQ", data[:42])
    recs = []
    off = doff
    while off + 20 <= len(data):
        lo, hi, cnt = struct.unpack("<QQI", data[off : off + 20])
        recs.append((dec(lo | (hi << 64), k), cnt))
        off += 20
    return {
        "magic": magic.decode(errors="replace"),
        "version": ver,
        "k": k,
        "header_total": total,
        "sorted": bool(flags & 1),
        "canonical": bool(flags & 2),
        "data_offset": doff,
        "file_bytes": len(data),
        "n_records": len(recs),
        "pairs": recs,
        "dict": dict(recs),
    }


def run_cmd(argv: list[str], stdin: str | None = None, timeout: int = 120) -> dict:
    try:
        r = subprocess.run(argv, input=stdin, capture_output=True, text=True, timeout=timeout)
        return {"argv": argv, "rc": r.returncode, "stdout": r.stdout, "stderr": r.stderr}
    except subprocess.TimeoutExpired as e:
        out = e.stdout.decode(errors="replace") if isinstance(e.stdout, bytes) else (e.stdout or "")
        err = e.stderr.decode(errors="replace") if isinstance(e.stderr, bytes) else (e.stderr or "")
        return {"argv": argv, "rc": -999, "timeout": True, "stdout": out, "stderr": err}


def parse_lines_tsv(text: str) -> dict[str, int]:
    out: dict[str, int] = {}
    for line in text.splitlines():
        parts = line.strip().split("\t")
        if len(parts) >= 2 and parts[1].lstrip("-").isdigit():
            out[parts[0]] = int(parts[1])
    return out


# ---------------------------------------------------------------------------
# PyO3 in-venv probe (executed by --python in a separate process)
# ---------------------------------------------------------------------------

PYO3_PROBE_CODE = r"""
import json, sys
import pyrustkmer as m

noncan5, can_fuzz = sys.argv[1], sys.argv[2]

def qres(r):
    return {"kmer": getattr(r, "kmer", None), "count": getattr(r, "count", None), "found": getattr(r, "found", None)}

out = {}

# 1. Preload baseline
d = m.PyDatabase(noncan5, m.LoadMode.Preload)
out["preload_exact_before"] = qres(d.query_exact("AACTG"))
out["preload_query_before"] = qres(d.query("AACTG"))
out["preload_prefix_AA"] = {
    "total_matches": d.query_prefix("AA").total_matches,
    "matches_type": {k: type(v).__name__ for k, v in d.query_prefix("AA").matches.items()},
    "matches": dict(d.query_prefix("AA").matches),
}
d.force_lazy_mode()
out["after_force_lazy_exact"] = qres(d.query_exact("AACTG"))
out["after_force_lazy_query"] = qres(d.query("AACTG"))
out["after_force_lazy_load_mode_str"] = str(d.load_mode)

# 2. Fresh Lazy mode
dl = m.PyDatabase(noncan5, m.LoadMode.Lazy)
out["lazy_exact"] = qres(dl.query_exact("AACTG"))
out["lazy_prefix_AA"] = {
    "total_matches": dl.query_prefix("AA").total_matches,
    "matches": dict(dl.query_prefix("AA").matches),
}
dumped = dl.dump(None, 0)
out["lazy_dump_first_kmers"] = [q.kmer for q in dumped[:5]]
out["lazy_dump_first_counts"] = [q.count for q in dumped[:5]]

# 3. MemoryMapped mode
dm = m.PyDatabase(noncan5, m.LoadMode.MemoryMapped)
out["mm_exact_present"] = qres(dm.query_exact("AACTG"))
out["mm_exact_missing"] = qres(dm.query_exact("CCCCC"))
out["mm_prefix_AA"] = {"total_matches": dm.query_prefix("AA").total_matches, "matches": dict(dm.query_prefix("AA").matches)}
try:
    dm_dump = dm.dump(None, 0)
    out["mm_dump_first_kmers"] = [q.kmer for q in dm_dump[:5]]
    out["mm_dump_first_counts"] = [q.count for q in dm_dump[:5]]
except Exception as e:
    out["mm_dump_error"] = str(e)

# 4. query_fuzzy on PyDatabase (present exact k-mer with 0 mutations, and with mutations)
d_pre = m.PyDatabase(noncan5, m.LoadMode.Preload)
dp_dump = d_pre.dump(None, 0)
out["preload_dump_first_kmers"] = [q.kmer for q in dp_dump[:5]]
out["preload_dump_first_counts"] = [q.count for q in dp_dump[:5]]
out["preload_prefix_AA"] = {
    "total_matches": d_pre.query_prefix("AA").total_matches,
    "matches": dict(d_pre.query_prefix("AA").matches),
}
r_qf0 = d_pre.query_fuzzy("AACTG", 0)
out["pydb_query_fuzzy_exact_0"] = {
    "total_matches": r_qf0.total_matches,
    "query_kmer": r_qf0.query_kmer,
    "query_time_ms": r_qf0.query_time_ms,
    "exact_match": None if r_qf0.exact_match is None else qres(r_qf0.exact_match),
    "matches_len": len(r_qf0.matches),
}
r_qf1 = d_pre.query_fuzzy("AACTG", 1)
out["pydb_query_fuzzy_m1"] = {"total_matches": r_qf1.total_matches, "matches_len": len(r_qf1.matches)}

# 5. Fuzzy via FuzzyQuery (PyFuzzyQuery) on canonical DB
try:
    fq = m.PyFuzzyQuery(m.PyDatabase(can_fuzz, m.LoadMode.Preload))
    out["pyfuzz_class_methods"] = [a for a in dir(fq) if not a.startswith("_")]
    # Try query method with (pattern, max_mutations)
    method = getattr(fq, "query", None) or getattr(fq, "query_fuzzy", None)
    if method is not None:
        try:
            res = method("AAATTT", 1)
            out["pyfuzz_res_type"] = type(res).__name__
            out["pyfuzz_res_dir"] = [a for a in dir(res) if not a.startswith("_")]
            for attr in ("total_matches", "total_count", "query_time_ms"):
                if hasattr(res, attr):
                    out["pyfuzz_" + attr] = getattr(res, attr)
            for attr in ("matches", "individual_matches", "results"):
                if hasattr(res, attr):
                    items = getattr(res, attr)
                    try:
                        out["pyfuzz_matches_sample"] = [
                            {a: getattr(it, a) for a in dir(it) if not a.startswith("_") and isinstance(getattr(it, a), (int, str, type(None)))}
                            for it in items[:25]
                        ]
                        out["pyfuzz_matches_len"] = len(items)
                    except Exception:
                        out["pyfuzz_matches_raw"] = str(items)[:500]
        except Exception as e:
            out["pyfuzz_query_err"] = str(e)
except Exception as e:
    out["pyfuzz_init_err"] = str(e)

print("PYO3_JSON_BEGIN")
print(json.dumps(out))
print("PYO3_JSON_END")
"""


class Suite:
    def __init__(self, mode: str, workdir: Path, rk_rel: Path, rk_dbg: Path | None, py: Path | None, worktree: Path | None):
        self.mode = mode
        self.workdir = workdir
        self.workdir.mkdir(parents=True, exist_ok=True)
        self.fix = workdir / "fixtures"
        self.fix.mkdir(exist_ok=True)
        self.rk_rel = rk_rel
        self.rk_dbg = rk_dbg
        self.py = py
        self.worktree = worktree
        self.checks: list[dict] = []
        self.artifacts: dict = {}

    def check(self, cid: str, name: str, ok_buggy: bool, ok_expected: bool, observed: dict, note: str = ""):
        ok = bool(ok_buggy if self.mode == "buggy" else ok_expected)
        self.checks.append({
            "id": cid, "name": name, "mode": self.mode, "pass": ok,
            "note": note, "observed": observed,
        })
        tag = "PASS" if ok else "FAIL"
        print(f"[{tag}] ({self.mode}) {cid}: {name}" + (f" -- {note}" if note and not ok else ""))

    def rk(self, args: list[str], debug: bool = False, stdin: str | None = None) -> dict:
        binpath = self.rk_dbg if (debug and self.rk_dbg) else self.rk_rel
        return run_cmd([str(binpath)] + args, stdin=stdin)

    def build_fixtures(self):
        # Empty sorted DB (k=31 like tiny k=31 test; also canonical=True as produced by -C)
        write_rkdb(self.fix / "empty31.rkdb", [], k=31, canonical=True, sorted_flag=True)
        # Unsorted non-canonical DB: AAACT(7), CAAAA(2), AACGT(4) -- not in numeric order
        write_rkdb(self.fix / "uns5.rkdb", [("AAACT", 7), ("CAAAA", 2), ("AACGT", 4)], k=5, canonical=False, sorted_flag=False)
        # Sorted non-canonical DB for PyDatabase and general query contract
        write_rkdb(self.fix / "noncan5.rkdb", [("AACTG", 7), ("CGTTA", 3)], k=5, canonical=False, sorted_flag=True)
        # Hybrid k=6 fixture
        self.hyb_pairs = [("AAATTT", 10), ("AATTTT", 20), ("AATGTT", 30), ("CAAAAA", 40), ("ATTTTT", 50), ("ATCGTT", 60)]
        write_rkdb(self.fix / "hyb_sorted.rkdb", self.hyb_pairs, k=6, canonical=False, sorted_flag=True)
        write_rkdb(self.fix / "hyb_unsorted.rkdb", self.hyb_pairs, k=6, canonical=False, sorted_flag=False)
        # Canonical fuzzy fixture (same construction as audit: canonical neighbors of palindromic Q=AAATTT)
        Q = "AAATTT"
        canon_keys: dict[str, int] = {}
        idx = 0
        for pos in range(6):
            for base in "ACGT":
                s = Q[:pos] + base + Q[pos + 1 :]
                ck = canon(s)
                if ck not in canon_keys:
                    idx += 1
                    canon_keys[ck] = 10 + idx
        canon_keys[canon(Q)] = 99
        self.fuzz_can_pairs = list(canon_keys.items())
        write_rkdb(self.fix / "fuzz_can.rkdb", self.fuzz_can_pairs, k=6, canonical=True, sorted_flag=True)
        # Non-canonical fuzzy fixture
        self.fz_noncan_pairs = [("AAATA", 4), ("AACAA", 6), ("TTTTT", 8)]
        write_rkdb(self.fix / "fz_noncan.rkdb", self.fz_noncan_pairs, k=5, canonical=False, sorted_flag=True)
        # Ultra-minimal single-key fixtures for C-2 proof
        write_rkdb(self.fix / "onecan5.rkdb", [("ACAGT", 1)], k=5, canonical=True, sorted_flag=True)
        write_rkdb(self.fix / "one_noncan_rc.rkdb", [("TTTTT", 8)], k=5, canonical=False, sorted_flag=True)
        # Clean Hamming-1 label fixture (no strand ambiguity)
        write_rkdb(self.fix / "fz_label.rkdb", [("AACTG", 3), ("AACTT", 5)], k=5, canonical=False, sorted_flag=True)
        # Overflow merge inputs
        write_rkdb(self.fix / "ov1.rkdb", [("AACGT", 4_000_000_000), ("CCCCC", 5)], k=5, canonical=False, sorted_flag=True)
        write_rkdb(self.fix / "ov2.rkdb", [("AACGT", 1_000_000_000), ("GGGGG", 7)], k=5, canonical=False, sorted_flag=True)
        # Mixed canonical inputs
        write_rkdb(self.fix / "m_can.rkdb", [("AAAAT", 10), ("AACGT", 7)], k=5, canonical=True, sorted_flag=True)
        write_rkdb(self.fix / "m_noncan.rkdb", [("ATTTT", 3), ("CCGTA", 2)], k=5, canonical=False, sorted_flag=True)
        write_rkdb(self.fix / "m_can2.rkdb", [("AAAAT", 5), ("GGCCC", 3)], k=5, canonical=True, sorted_flag=True)

        # Batch files
        (self.fix / "batch31.txt").write_text("A" * 31 + "\n")
        (self.fix / "batch5.txt").write_text("AAACT\nCAAAA\nAACGT\n")
        (self.fix / "batch_q.txt").write_text("AACTG\nCCCCC\nCGTTA\n")

        # FASTA positive-control for count
        self.fa = self.fix / "pos.fa"
        self.fa.write_text(">s1\nAACTGAACTTTGCA\n>s2\nAACTGCCCCG\n")

    # -- positive controls --------------------------------------------------
    def run_positive_controls(self):
        # C-POS-1: exact count on small FASTA vs Python Counter
        r = self.rk(["count", "-k", "5", "-C", "-i", str(self.fa), "-o", str(self.fix / "cnt_can.rkdb")])
        if r["rc"] != 0:
            # try --input long option
            r = self.rk(["count", "-k", "5", "--canonical", "--input", str(self.fa), "-o", str(self.fix / "cnt_can.rkdb")])
        seq = self.fa.read_text().splitlines()
        # Per-FASTA-record canonical window oracle (never span record boundaries)
        records = [l for l in seq if l and not l.startswith(">")]
        oracle = Counter()
        for raw in records:
            for i in range(len(raw) - 5 + 1):
                w = raw[i : i + 5]
                oracle[canon(w)] += 1
        cnt_db = read_rkdb_raw(self.fix / "cnt_can.rkdb") if (self.fix / "cnt_can.rkdb").exists() else {}
        self.check(
            "POS_COUNT_ORACLE", "count -k 5 -C matches Python canonical Counter oracle on small FASTA",
            cnt_db.get("dict") == dict(oracle) and r["rc"] == 0,
            cnt_db.get("dict") == dict(oracle) and r["rc"] == 0,
            {"rc": r["rc"], "got": cnt_db.get("dict"), "oracle": dict(oracle)},
        )

        # C-POS-2: preload (-l) works on unsorted DB
        r_load = self.rk(["query", str(self.fix / "uns5.rkdb"), "AAACT", "-l"])
        self.check(
            "POS_UNSORTED_PRELOAD_EXACT", "query -l (--load) on unsorted DB finds AAACT=7 via linear search",
            r_load["rc"] == 0 and parse_lines_tsv(r_load["stdout"]).get("AAACT") == 7,
            r_load["rc"] == 0 and parse_lines_tsv(r_load["stdout"]).get("AAACT") == 7,
            r_load,
        )

        # C-POS-3: pure prefix (non-hybrid) returns complete prefix range including T-end key
        for flag in ("-x", "-p"):
            r_px = self.rk(["prefix-query", str(self.fix / "hyb_sorted.rkdb"), flag, "AA", "-f", "json", "-q"])
            j = json.loads(r_px["stdout"])
            got = {m["kmer"]: m["count"] for m in j["results"]["matches"]}
            exp = {"AAATTT": 10, "AATGTT": 30, "AATTTT": 20}
            self.check(
                f"POS_PURE_PREFIX_{flag[1:]}", f"pure prefix ({flag} AA) returns all 3 AA* keys incl. AATTTT",
                got == exp, got == exp,
                {"rc": r_px["rc"], "got": got, "expected": exp},
            )

        # C-POS-4: normal merge exact sum & mixed canonical handling
        m1 = self.fix / "merge_normal_mem.rkdb"
        m2 = self.fix / "merge_normal_stream.rkdb"
        td = self.fix / "merge_tmp"
        td.mkdir(exist_ok=True)
        rm1 = self.rk(["merge", "-i", str(self.fix / "m_can.rkdb"), str(self.fix / "m_can2.rkdb"), "-o", str(m1), "--temp-dir", str(td), "--merge-mode", "memory"])
        rm2 = self.rk(["merge", "-i", str(self.fix / "m_can.rkdb"), str(self.fix / "m_can2.rkdb"), "-o", str(m2), "--temp-dir", str(td), "--merge-mode", "streaming"])
        exp_norm = {"AAAAT": 15, "AACGT": 7, "GGCCC": 3}
        ok_norm = (
            rm1["rc"] == 0 and rm2["rc"] == 0
            and m1.exists() and m2.exists()
            and read_rkdb_raw(m1)["dict"] == exp_norm
            and read_rkdb_raw(m2)["dict"] == exp_norm
        )
        self.check("POS_MERGE_NORMAL_SUM", "normal memory & streaming merge exact sums on non-overflow data", ok_norm, ok_norm,
                   {"memory_rc": rm1["rc"], "streaming_rc": rm2["rc"],
                    "mem": read_rkdb_raw(m1)["dict"] if m1.exists() else None,
                    "stream": read_rkdb_raw(m2)["dict"] if m2.exists() else None})

        # Mixed canonical: default merge refuses (guard present), prefix-cache canonicalizes & sums exactly
        m_def = self.fix / "merge_mc_default.rkdb"
        r_def = self.rk(["merge", "-i", str(self.fix / "m_can.rkdb"), str(self.fix / "m_noncan.rkdb"), "-o", str(m_def), "--temp-dir", str(td)])
        self.check(
            "POS_MERGE_MC_DEFAULT_GUARD", "default merge rejects mixed canonical/non-canonical inputs with error (rc!=0)",
            r_def["rc"] != 0 and "canonical" in r_def["stderr"].lower(),
            r_def["rc"] != 0 and "canonical" in r_def["stderr"].lower(),
            {"rc": r_def["rc"], "stderr_tail": r_def["stderr"][-400:]},
        )
        # Positive control: fuzzy parameter guards (-m > k/2, -M limit, -b 0) DO work
        rm_hi = self.rk(["fuzzy-query", str(self.fix / "fz_label.rkdb"), "AACTG", "-m", "4", "-f", "json", "-q"])
        rm_cap = self.rk(["fuzzy-query", str(self.fix / "fz_label.rkdb"), "AACTG", "-m", "2", "-M", "5", "-f", "json", "-q"])
        rb_zero = self.rk(["fuzzy-query", str(self.fix / "fz_label.rkdb"), "AACTG", "-m", "1", "-b", "0", "-f", "json", "-q"])
        ok_guards = (
            rm_hi["rc"] != 0 and "Mutation tolerance too high" in (rm_hi["stderr"] + rm_hi["stdout"])
            and rm_cap["rc"] != 0 and "Too many variants generated" in (rm_cap["stderr"] + rm_cap["stdout"])
            and rb_zero["rc"] != 0
        )
        self.check(
            "POS_FUZZ_PARAM_GUARDS_ENFORCED",
            "fuzzy guards reject -m > k/2, -M below expansion size, and -b 0 (not all parameter checks are broken)",
            ok_guards, ok_guards,
            {"m4_rc": rm_hi["rc"], "m4_err": (rm_hi["stderr"] or rm_hi["stdout"]).strip()[:200],
             "m2_M5_rc": rm_cap["rc"], "m2_M5_err": (rm_cap["stderr"] or rm_cap["stdout"]).strip()[:200],
             "b0_rc": rb_zero["rc"]},
        )
        m_pc = self.fix / "merge_mc_pc.rkdb"
        r_pc = self.rk(["merge", "-i", str(self.fix / "m_can.rkdb"), str(self.fix / "m_noncan.rkdb"), "-o", str(m_pc), "--temp-dir", str(td), "--use-prefix-cache"])
        mc_oracle = Counter()
        for s, c in [("AAAAT", 10), ("AACGT", 7)]:
            mc_oracle[canon(s)] += c
        for s, c in [("ATTTT", 3), ("CCGTA", 2)]:
            mc_oracle[canon(s)] += c
        mc_got = read_rkdb_raw(m_pc) if m_pc.exists() else {}
        ok_mc = r_pc["rc"] == 0 and mc_got.get("canonical") is True and mc_got.get("sorted") is True and mc_got.get("dict") == dict(mc_oracle)
        self.check(
            "POS_MERGE_MC_PREFIX_CACHE_EXACT", "prefix-cache merge on mixed canonical inputs canonicalizes and sums exactly",
            ok_mc, ok_mc,
            {"rc": r_pc["rc"], "header": {k: mc_got.get(k) for k in ("canonical", "sorted", "header_total")}, "got": mc_got.get("dict"), "oracle": dict(mc_oracle)},
        )

        # Fuzzy -M guard behavior (document real behavior honestly)
        r_mv = self.rk(["fuzzy-query", str(self.fix / "fz_noncan.rkdb"), "AAATA", "-m", "4", "-M", "5", "-f", "json", "-q"])
        self.artifacts["fuzzy_max_variants_guard"] = {
            "rc": r_mv["rc"], "stdout": r_mv["stdout"][:800], "stderr_tail": r_mv["stderr"][-500:],
        }
        print(f"[INFO] fuzzy -M 5 -m 4 guard: rc={r_mv['rc']}, stdout_head={r_mv['stdout'][:200]!r}")

    # -- C-1 & C-2: fuzzy query correctness ---------------------------------
    def run_fuzzy(self):
        Q = "AAATTT"
        r_can = self.rk(["fuzzy-query", str(self.fix / "fuzz_can.rkdb"), Q, "-m", "1", "-f", "json", "-q"])
        j_can = json.loads(r_can["stdout"])
        db_can = dict(self.fuzz_can_pairs)
        # Biological oracle on canonical DB: distinct canonical DB keys within Hamming<=1 of Q on either strand, counted once
        exp_keys = sorted({ck for ck in db_can if hamming(ck, Q) <= 1 or hamming(revcomp(ck), Q) <= 1})
        exp_sum = sum(db_can[k] for k in exp_keys)
        ms = j_can["individual_matches"]
        got_seqs = [m["sequence"] for m in ms]
        non_db_seqs = [m for m in ms if m["sequence"] not in db_can]
        all_exact = all(m["match_type"] == "Exact" and m["hamming_distance"] is None for m in ms)
        buggy_c1 = (
            r_can["rc"] == 0
            and len(exp_keys) == 10 and exp_sum == 243
            and len(ms) == 19 and j_can["total_count"] == 387
            and len(non_db_seqs) == 9 and all(not m["sequence"].endswith("TTT") or canon(m["sequence"]) != m["sequence"] for m in non_db_seqs)
            and all(db_can.get(canon(m["sequence"])) == m["count"] for m in non_db_seqs)
            and all(canon(s) in db_can for s in got_seqs)
            and all_exact
        )
        expected_c1 = (
            r_can["rc"] == 0
            and set(got_seqs) == set(exp_keys)
            and len(got_seqs) == len(exp_keys)
            and j_can["total_count"] == exp_sum
        )
        self.check(
            "C1_FUZZ_CANONICAL_DOUBLE_COUNT",
            "fuzzy on canonical DB double-counts canonical classes, emits non-DB strand keys labeled Exact, inflates total_count",
            buggy_c1, expected_c1,
            {"rc": r_can["rc"], "expected_n_keys": len(exp_keys), "expected_sum": exp_sum,
             "got_total_count": j_can["total_count"], "got_matches": len(ms),
             "got_sequences": got_seqs,
             "sequences_not_in_DB": [(m["sequence"], m["count"], m["match_type"], m["hamming_distance"]) for m in non_db_seqs],
             "all_match_type_Exact_and_hamming_None": all_exact,
             "status": j_can.get("status")},
        )

        # Non-canonical cross-strand false positive
        r_nc = self.rk(["fuzzy-query", str(self.fix / "fz_noncan.rkdb"), "AAATA", "-m", "1", "-f", "json", "-q"])
        j_nc = json.loads(r_nc["stdout"])
        ms_nc = j_nc["individual_matches"]
        aa_hit = [m for m in ms_nc if m["sequence"] == "AAAAA" and m["count"] == 8]
        # non-canonical Hamming<=1 oracle
        nc_oracle = {s: c for s, c in self.fz_noncan_pairs if hamming(s, "AAATA") <= 1}
        buggy_c2 = (
            r_nc["rc"] == 0
            and len(aa_hit) == 1 and aa_hit[0]["match_type"] == "Exact"
            and j_nc["total_count"] == 12
            and "AAAAA" not in dict(self.fz_noncan_pairs)
        )
        expected_c2 = (
            r_nc["rc"] == 0
            and {m["sequence"]: m["count"] for m in ms_nc} == nc_oracle
            and j_nc["total_count"] == sum(nc_oracle.values())
        )
        self.check(
            "C2_FUZZ_NONCAN_CROSS_STRAND",
            "fuzzy on non-canonical DB matches reverse complement of TTTTT(8) and reports non-existent AAAAA(8) as Exact",
            buggy_c2, expected_c2,
            {"rc": r_nc["rc"], "oracle": nc_oracle, "got_total_count": j_nc["total_count"],
             "got_matches": [(m["sequence"], m["count"], m["match_type"], m["hamming_distance"]) for m in ms_nc]},
        )

        # Ultra-minimal C-2a: 1-key canonical DB (ACAGT=1) queried with -m 1 -> double-counted into 2 Exact hits
        r_one = self.rk(["fuzzy-query", str(self.fix / "onecan5.rkdb"), "ACAGT", "-m", "1", "-f", "json", "-q"])
        j_one = json.loads(r_one["stdout"])
        ms_one = j_one["individual_matches"]
        ok_bug_c1b = (
            r_one["rc"] == 0 and j_one["query_metadata"]["database_size"] == 1
            and j_one["total_count"] == 2 and len(ms_one) == 2
            and sorted(m["sequence"] for m in ms_one) == ["ACAGT", "ACTGT"]
            and all(m["count"] == 1 and m["match_type"] == "Exact" and m["hamming_distance"] is None for m in ms_one)
        )
        ok_exp_c1b = (
            r_one["rc"] == 0 and j_one["query_metadata"]["database_size"] == 1
            and j_one["total_count"] == 1 and len(ms_one) == 1
            and ms_one[0]["sequence"] == "ACAGT" and ms_one[0]["count"] == 1
        )
        self.check(
            "C1B_FUZZ_ONEKEY_DOUBLED",
            "1-key canonical DB (only ACAGT count=1) queried ACAGT -m 1 returns total_count=2 with two Exact matches",
            ok_bug_c1b, ok_exp_c1b,
            {"database_size_reported": j_one.get("query_metadata", {}).get("database_size"), "got_total_count": j_one.get("total_count"),
             "got_matches": [(m["sequence"], m["count"], m["match_type"], m["hamming_distance"]) for m in ms_one],
             "note": "ACAGT and ACTGT=rc(ACAGT) both canonicalize to the SAME single stored key ACAGT; expansion emits both forward variants and query_variants counts the same DB record twice"},
        )

        # Ultra-minimal C-2b: non-canonical DB with ONLY TTTTT=8, default m=0 query AAAAA -> reports AAAAA(8) Exact
        r_m0 = self.rk(["fuzzy-query", str(self.fix / "one_noncan_rc.rkdb"), "AAAAA", "-f", "json", "-q"])
        j_m0 = json.loads(r_m0["stdout"])
        ms_m0 = j_m0["individual_matches"]
        q_exact_absent = self.rk(["query", str(self.fix / "one_noncan_rc.rkdb"), "AAAAA"])
        ok_bug_c2b = (
            r_m0["rc"] == 0 and j_m0["query_metadata"]["query_params"]["mutation_tolerance"] == 0
            and j_m0["total_count"] == 8 and len(ms_m0) == 1
            and ms_m0[0] == {"sequence": "AAAAA", "count": 8, "match_type": "Exact", "hamming_distance": None}
            and "AAAAA\t" not in q_exact_absent["stdout"]
        )
        ok_exp_c2b = (
            r_m0["rc"] == 0 and j_m0["total_count"] == 0 and len(ms_m0) == 0
        )
        self.check(
            "C2B_FUZZ_DEFAULT_M0_CROSS_STRAND_EXACT",
            "non-canonical DB containing ONLY TTTTT(8): default fuzzy-query (m=0) AAAAA returns AAAAA(8) labeled Exact",
            ok_bug_c2b, ok_exp_c2b,
            {"mutation_tolerance": j_m0.get("query_metadata", {}).get("query_params", {}).get("mutation_tolerance"),
             "got_total_count": j_m0.get("total_count"), "got_matches": ms_m0,
             "exact_query_CLI_for_AAAAA_stdout": q_exact_absent["stdout"].strip(),
             "exact_query_CLI_for_TTTTT_stdout": self.rk(["query", str(self.fix / "one_noncan_rc.rkdb"), "TTTTT"])["stdout"].strip()},
        )

        # Match type / hamming_distance / metadata on clean Hamming-1 neighbor
        r_lb = self.rk(["fuzzy-query", str(self.fix / "fz_label.rkdb"), "AACTG", "-m", "1", "-f", "json", "--profile"])
        j_lb = json.loads(r_lb["stdout"])
        neighbor = [m for m in j_lb["individual_matches"] if m["sequence"] == "AACTT"]
        buggy_lbl = (
            len(neighbor) == 1
            and neighbor[0]["match_type"] == "Exact"
            and neighbor[0]["hamming_distance"] is None
            and j_lb["query_metadata"]["memory_usage_mb"] is None
            and "Result Aggregation: 0" in r_lb["stderr"]
            and "Cache hits: N/A" in r_lb["stderr"]
            and "Processing Mode: Sequential" in r_lb["stderr"]
        )
        expected_lbl = (
            len(neighbor) == 1
            and neighbor[0]["match_type"] != "Exact"
            and neighbor[0]["hamming_distance"] == 1
        )
        self.check(
            "C8A_FUZZ_METADATA_AND_PROFILE",
            "fuzzy labels Hamming-1 neighbor AACTT as Exact with hamming_distance=null; profile prints hardcoded placeholders",
            buggy_lbl, expected_lbl,
            {"rc": r_lb["rc"], "AACTT_match": neighbor, "memory_usage_mb": j_lb["query_metadata"]["memory_usage_mb"],
             "profile_stderr": [l for l in r_lb["stderr"].splitlines() if "ms" in l or "Sequential" in l or "Cache" in l]},
        )

        # batch_size validated but never used: check source self.batch_size occurrences & -b 0 error
        r_b0 = self.rk(["fuzzy-query", str(self.fix / "fz_label.rkdb"), "AACTG", "-m", "1", "-b", "0", "-f", "json", "-q"])
        src_hits = []
        if self.worktree and (self.worktree / "src/fuzzy/query.rs").exists():
            lines = (self.worktree / "src/fuzzy/query.rs").read_text().splitlines()
            src_hits = [(i + 1, l.strip()) for i, l in enumerate(lines) if "self.batch_size" in l]
        # Expected implementation would chunk queries (more than the single zero-check use)
        self.check(
            "C8B_FUZZ_BATCH_SIZE_UNUSED",
            "fuzzy batch_size is validated (>0) but self.batch_size never used to batch DB queries",
            len(src_hits) == 1 and "self.batch_size == 0" in src_hits[0][1] and r_b0["rc"] != 0,
            len(src_hits) > 1,
            {"b0_rc": r_b0["rc"], "b0_stderr_head": r_b0["stderr"][:200], "self.batch_size_source_refs": src_hits},
            note=f"src refs={src_hits}",
        )

    # -- C-3 & C-9: hybrid / prefix -----------------------------------------
    def run_hybrid(self):
        def pquery(dbname: str, pat: str):
            r = self.rk(["prefix-query", str(self.fix / dbname), "-p", pat, "-f", "json", "-q"])
            if r["rc"] == 0 and r["stdout"].strip():
                j = json.loads(r["stdout"])
                ms = {m["kmer"]: m["count"] for m in j["results"]["matches"]}
                return {"rc": 0, "total_matches": j["results"].get("total_matches"), "dict": ms, "raw": r}
            return {"rc": r["rc"], "dict": None, "stderr_head": r["stderr"][:220], "raw": r}

        p1_s = pquery("hyb_sorted.rkdb", "AA{N2}TT")
        p1_u = pquery("hyb_unsorted.rkdb", "AA{N2}TT")
        p2_s = pquery("hyb_sorted.rkdb", "A{N5}")
        p2_u = pquery("hyb_unsorted.rkdb", "A{N5}")

        exp1 = {"AAATTT": 10, "AATGTT": 30, "AATTTT": 20}
        exp2 = {"AAATTT": 10, "AATGTT": 30, "AATTTT": 20, "ATCGTT": 60, "ATTTTT": 50}

        buggy_c3 = (
            p1_s["dict"] == {"AAATTT": 10, "AATGTT": 30}
            and p1_u["dict"] == exp1
            and p2_s["dict"] == {"AAATTT": 10, "AATGTT": 30, "AATTTT": 20, "ATCGTT": 60}
            and p2_u["dict"] == exp2
        )
        expected_c3 = (p1_s["dict"] == exp1 and p1_u["dict"] == exp1 and p2_s["dict"] == exp2 and p2_u["dict"] == exp2)
        self.check(
            "C3_HYBRID_SORTED_RANGE_END_DROPPED",
            "hybrid query on sorted DB drops range_end key (prefix+'T'..): AA{N2}TT loses AATTTT(20), A{N5} loses ATTTTT(50)",
            buggy_c3, expected_c3,
            {
                "AA{N2}TT_sorted": p1_s["dict"], "AA{N2}TT_unsorted": p1_u["dict"], "AA{N2}TT_expected": exp1,
                "AA{N2}TT_sum_sorted": sum(p1_s["dict"].values()) if p1_s["dict"] else None, "AA{N2}TT_sum_unsorted": sum(p1_u["dict"].values()) if p1_u["dict"] else None,
                "A{N5}_sorted": p2_s["dict"], "A{N5}_unsorted": p2_u["dict"], "A{N5}_expected": exp2,
                "A{N5}_sum_sorted": sum(p2_s["dict"].values()) if p2_s["dict"] else None, "A{N5}_sum_unsorted": sum(p2_u["dict"].values()) if p2_u["dict"] else None,
            },
        )

        # Limitations & misleading errors (all patterns exact k=6 length)
        nc1 = pquery("hyb_sorted.rkdb", "A{N2}T{N2}")     # len = 1+2+1+2 = 6
        nc2 = pquery("hyb_sorted.rkdb", "AAA{N}C{N}")    # len = 3+1+1+1 = 6
        bare_n = self.rk(["prefix-query", str(self.fix / "hyb_sorted.rkdb"), "-p", "AANNTT", "--hybrid", "-f", "json", "-q"])
        x_hyb = pquery("hyb_sorted.rkdb", "AA")  # baseline pure prefix
        x_hyb_flag = self.rk(["prefix-query", str(self.fix / "hyb_sorted.rkdb"), "-x", "AA", "--hybrid", "-f", "json", "-q"])
        prof = self.rk(["prefix-query", str(self.fix / "hyb_sorted.rkdb"), "-x", "AA", "--profile"])

        matches_pat_noop_src = False
        if self.worktree:
            pq_txt = (self.worktree / "src/database/prefix_query_optimized.rs").read_text()
            matches_pat_noop_src = "for &pos in n_positions {" in pq_txt and "if pattern_char != Some('N') && kmer_char != pattern_char {" in pq_txt

        buggy_c9 = (
            nc1["rc"] == 1 and "Invalid characters in suffix: T{N2}" in nc1["raw"]["stderr"]
            and nc2["rc"] == 1 and "Invalid characters in suffix: C{N}" in nc2["raw"]["stderr"]
            and bare_n["rc"] == 1 and "Invalid pattern format: AANNTT" in bare_n["stderr"]
            and "Performance gain: ~10-100x vs fuzzy-query for prefix patterns" in prof["stderr"]
            and matches_pat_noop_src
            and x_hyb["dict"] == exp1
        )

        def clear_or_supported(rinfo, oracle):
            if rinfo["rc"] == 0:
                return rinfo["dict"] == oracle
            err = rinfo["raw"]["stderr"].lower()
            return ("suffix" not in err) and ("not support" in err or "only one" in err or "contiguous" in err or "single" in err)
        nc1_or = {s: c for s, c in self.hyb_pairs if len(s) == 6 and s[0] == "A" and s[3] == "T"}
        nc2_or = {s: c for s, c in self.hyb_pairs if len(s) == 6 and s[:3] == "AAA" and s[4] == "C"}
        expected_c9 = (
            clear_or_supported(nc1, nc1_or)
            and clear_or_supported(nc2, nc2_or)
            and "10-100x" not in prof["stderr"]
        )
        self.check(
            "C9_HYBRID_SYNTAX_NOOP_MATCH_AND_HARDCODED_CLAIMS",
            "non-contiguous {N} (len=6) rejected with misleading suffix char error; matches_pattern is no-op; hardcoded ~10-100x claim",
            buggy_c9, expected_c9,
            {
                "A{N2}T{N2} (len=6)": {"rc": nc1["rc"], "oracle_if_supported": nc1_or, "err": nc1["raw"]["stderr"].splitlines()[0] if nc1["raw"]["stderr"] else ""},
                "AAA{N}C{N} (len=6)": {"rc": nc2["rc"], "oracle_if_supported": nc2_or, "err": nc2["raw"]["stderr"].splitlines()[0] if nc2["raw"]["stderr"] else ""},
                "bare_N_AANNTT (len=6)": {"rc": bare_n["rc"], "err": bare_n["stderr"].splitlines()[0] if bare_n["stderr"] else ""},
                "--prefix -x AA with --hybrid (n_count==0 delegation, expected behavior)": {"rc": x_hyb_flag["rc"], "got": x_hyb["dict"]},
                "verbose_profile_has_10_100x_claim": "Performance gain: ~10-100x vs fuzzy-query for prefix patterns" in prof["stderr"],
                "matches_pattern_noop_source_confirmed": matches_pat_noop_src,
            },
        )

        # Empty/tautological tests & matches_pattern no-op check via source (if worktree available)
        if self.worktree:
            pq = (self.worktree / "src/database/prefix_query_optimized.rs").read_text()
            dp = (self.worktree / "src/cli/commands/dump.rs").read_text()
            self.artifacts["empty_tests_present"] = {
                "test_memory_block_extraction_stub": "fn test_memory_block_extraction() {\n        // This would test" in pq,
                "test_database_format_detection_stub": 'let _ = "database format detection requires fixture files";' in dp,
            }

    # -- C-4 & C-5: query command -------------------------------------------
    def run_query(self):
        q31 = "A" * 31
        empty_db = str(self.fix / "empty31.rkdb")

        # Debug runs (only if debug binary available)
        if self.rk_dbg and self.rk_dbg.exists():
            d_def = self.rk(["query", empty_db, q31], debug=True)
            d_nl = self.rk(["query", empty_db, q31, "-L"], debug=True)
            self.check(
                "C4A_EMPTY_DB_DISK_QUERY_DEBUG_PANIC",
                "empty sorted .rkdb disk query in debug build panics at query.rs:173 (total_kmers - 1 underflow)",
                d_def["rc"] == 101 and "attempt to subtract with overflow" in d_def["stderr"] and "query.rs:173" in d_def["stderr"]
                and d_nl["rc"] == 101 and "attempt to subtract with overflow" in d_nl["stderr"],
                d_def["rc"] == 0 and d_nl["rc"] == 0 and "overflow" not in (d_def["stderr"] + d_nl["stderr"]).lower(),
                {
                    "default": {"rc": d_def["rc"], "panic_lines": [l for l in d_def["stderr"].splitlines() if "panicked" in l or "overflow" in l]},
                    "no_load_-L": {"rc": d_nl["rc"], "panic_lines": [l for l in d_nl["stderr"].splitlines() if "panicked" in l or "overflow" in l]},
                },
            )

        r_def = self.rk(["query", empty_db, q31])
        r_bat = self.rk(["query", empty_db, "-b", str(self.fix / "batch31.txt"), "-L"])
        r_int = self.rk(["query", empty_db, "-i"], stdin=q31 + "\n")
        buggy_c4b = (
            r_def["rc"] == 0 and r_def["stdout"] == "" and "Query completed successfully" in r_def["stderr"]
            and "Failed to query k-mer" in r_def["stderr"]
            and r_bat["rc"] == 0 and r_bat["stdout"] == q31 + "\t0\n"
            and r_int["rc"] == 0 and r_int["stdout"] == q31 + "\t0\n"
        )
        expected_c4b = (
            r_def["rc"] == 0 and "Failed to query" not in r_def["stderr"] and "os error 22" not in r_def["stderr"]
            and r_bat["rc"] == 0 and r_bat["stdout"] == q31 + "\t0\n"
        )
        self.check(
            "C4B_EMPTY_DB_RELEASE_SILENT_IERR_SWALLOWED",
            "empty sorted .rkdb disk query in release wraps right to u64::MAX -> I/O error swallowed -> rc=0, 'Query completed successfully', 0 counts",
            buggy_c4b, expected_c4b,
            {
                "positional": {"rc": r_def["rc"], "stdout": r_def["stdout"], "stderr_lines": [l for l in r_def["stderr"].splitlines() if "WARN" in l or "Failed" in l or "completed" in l]},
                "batch_no_load": {"rc": r_bat["rc"], "stdout": r_bat["stdout"]},
                "interactive": {"rc": r_int["rc"], "stdout": r_int["stdout"]},
            },
        )

        # Unsorted DB non-preload default
        uns_db = str(self.fix / "uns5.rkdb")
        u_def = self.rk(["query", uns_db, "AAACT"])
        u_nl = self.rk(["query", uns_db, "AAACT", "-L"])
        u_bat_nl = self.rk(["query", uns_db, "-b", str(self.fix / "batch5.txt"), "-L"])
        u_int_nl = self.rk(["query", uns_db, "-i", "-L"], stdin="AAACT\n")
        u_load = self.rk(["query", uns_db, "AAACT", "-l"])

        buggy_c5a = (
            u_def["rc"] == 0 and u_def["stdout"] == "" and "Query completed successfully" in u_def["stderr"]
            and u_nl["rc"] == 0 and u_nl["stdout"] == ""
            and u_bat_nl["rc"] == 0 and "AAACT\t0\n" in u_bat_nl["stdout"]
            and u_load["rc"] == 0 and u_load["stdout"] == "AAACT\t7\n"
        )
        expected_c5a = (
            u_def["rc"] != 0 or parse_lines_tsv(u_def["stdout"]).get("AAACT") == 7
        ) and (
            u_bat_nl["rc"] != 0 or parse_lines_tsv(u_bat_nl["stdout"]).get("AAACT") == 7
        )
        self.check(
            "C5A_UNSORTED_NONPRELOAD_QUERY_SILENT_FAILURE",
            "query on unsorted DB without preload silently returns empty output / fabricated count=0 for an existing count-7 key with rc=0",
            buggy_c5a, expected_c5a,
            {
                "positional_default": {"rc": u_def["rc"], "stdout": u_def["stdout"], "warn_lines": [l for l in u_def["stderr"].splitlines() if "WARN" in l or "Failed" in l or "completed" in l]},
                "positional_no_load_-L": {"rc": u_nl["rc"], "stdout": u_nl["stdout"]},
                "batch_no_load_-L": {"rc": u_bat_nl["rc"], "stdout": u_bat_nl["stdout"]},
                "interactive_no_load_-L": {"rc": u_int_nl["rc"], "stdout": u_int_nl["stdout"][:250]},
                "positional_load_-l": {"rc": u_load["rc"], "stdout": u_load["stdout"]},
            },
        )

        # Sorted DB positional vs batch zero-count rows
        nc5 = str(self.fix / "noncan5.rkdb")
        s_pos = self.rk(["query", nc5, "AACTG", "CCCCC", "CGTTA"])
        s_bat = self.rk(["query", nc5, "-b", str(self.fix / "batch_q.txt")])
        s_bat_nl = self.rk(["query", nc5, "-b", str(self.fix / "batch_q.txt"), "-L"])
        pos_map = parse_lines_tsv(s_pos["stdout"])
        bat_map = parse_lines_tsv(s_bat["stdout"])
        bat_nl_map = parse_lines_tsv(s_bat_nl["stdout"])
        self.check(
            "C5B_POSITIONAL_OMITS_ZERO_ROWS_INCONSISTENT_WITH_BATCH",
            "positional query omits missing (count=0) keys entirely (no CCCCC row) while batch mode emits them",
            "CCCCC" not in pos_map and pos_map.get("AACTG") == 7 and pos_map.get("CGTTA") == 3
            and ("CCCCC" in bat_map or "CCCCC" in bat_nl_map),
            "CCCCC" in pos_map and pos_map.get("CCCCC") == 0 and pos_map.get("AACTG") == 7,
            {
                "positional_stdout": s_pos["stdout"],
                "batch_default_preload_stdout": s_bat["stdout"],
                "batch_no_load_stdout": s_bat_nl["stdout"],
            },
        )

    # -- C-6: merge u32 overflow --------------------------------------------
    def run_merge_overflow(self):
        ov1 = str(self.fix / "ov1.rkdb")
        ov2 = str(self.fix / "ov2.rkdb")
        td = str(self.fix / "ov_tmp")
        Path(td).mkdir(exist_ok=True)
        cases = [
            ("mem", ["--merge-mode", "memory"], False),
            ("streaming", ["--merge-mode", "streaming"], False),
            ("pc_auto", ["--use-prefix-cache"], False),
            ("pc_mem", ["--use-prefix-cache", "--merge-mode", "memory"], False),
            ("pc_stream", ["--use-prefix-cache", "--merge-mode", "streaming"], False),
            ("dbg_mem", ["--merge-mode", "memory"], True),
            ("dbg_stream", ["--merge-mode", "streaming"], True),
            ("dbg_pc_mem", ["--use-prefix-cache", "--merge-mode", "memory"], True),
            ("dbg_pc_stream", ["--use-prefix-cache", "--merge-mode", "streaming"], True),
        ]
        results = {}
        for name, extra, use_dbg in cases:
            if use_dbg and not (self.rk_dbg and self.rk_dbg.exists()):
                continue
            out_p = self.fix / f"ov_out_{name}.rkdb"
            if out_p.exists():
                out_p.unlink()
            r = self.rk(["merge", "-i", ov1, ov2, "-o", str(out_p), "--temp-dir", td, "--num-threads", "2"] + extra, debug=use_dbg)
            cnt = None
            if out_p.exists():
                cnt = read_rkdb_raw(out_p)["dict"].get("AACGT")
            panics = [l.strip() for l in r["stderr"].splitlines() if ("panicked at" in l) or ("overflow" in l.lower()) or ("attempt to" in l.lower())]
            results[name] = {"rc": r["rc"], "AACGT_count": cnt, "panic_or_overflow_lines": panics[:5], "stderr_tail": r["stderr"][-300:]}

        buggy_c6 = (
            results.get("mem", {}).get("rc") == 0 and results.get("mem", {}).get("AACGT_count") == 4_294_967_295
            and results.get("streaming", {}).get("AACGT_count") == 4_294_967_295
            and results.get("pc_auto", {}).get("AACGT_count") == 705_032_704
            and results.get("pc_mem", {}).get("AACGT_count") == 705_032_704
            and results.get("pc_stream", {}).get("AACGT_count") == 705_032_704
        )
        if "dbg_pc_mem" in results:
            buggy_c6 = buggy_c6 and results["dbg_pc_mem"]["rc"] == 101 and "overflow" in " ".join(results["dbg_pc_mem"]["panic_or_overflow_lines"]).lower()
        if "dbg_pc_stream" in results:
            buggy_c6 = buggy_c6 and results["dbg_pc_stream"]["rc"] == 101 and "overflow" in " ".join(results["dbg_pc_stream"]["panic_or_overflow_lines"]).lower()

        if "dbg_stream" in results:
            buggy_c6 = buggy_c6 and results["dbg_stream"]["rc"] == 0 and results["dbg_stream"]["AACGT_count"] == 4_294_967_295

        # Expected: every route must either compute exact sum 5_000_000_000 or fail loudly & cleanly with a clear overflow error (no panics/silent wrap/silent saturation divergence)
        def clean_error(v):
            return v["rc"] not in (0, 101) and "overflow" in v["stderr_tail"].lower()
        expected_c6 = all(
            (v["rc"] == 0 and v["AACGT_count"] == 5_000_000_000) or clean_error(v)
            for v in results.values()
        )
        self.check(
            "C6_MERGE_U32_OVERFLOW_ROUTE_AND_PROFILE_MISMATCH",
            "merge overflow sum 5e9 silently saturates (4294967295) or wraps in release (705032704) or panics in debug (rc=101)",
            buggy_c6, expected_c6,
            {"exact_mathematical_sum": 5_000_000_000, "u32_max": 4_294_967_295, "wrapped_2pow32": 5_000_000_000 - 2**32, "routes": results},
        )

    # -- PyO3 bindings ------------------------------------------------------
    def run_pyo3(self):
        if not self.py or not self.py.exists():
            print("[SKIP] PyO3 checks: --python not available")
            return
        probe_py = self.fix / "_pyo3_probe.py"
        probe_py.write_text(PYO3_PROBE_CODE)
        r = run_cmd([str(self.py), str(probe_py), str(self.fix / "noncan5.rkdb"), str(self.fix / "fuzz_can.rkdb")], timeout=120)
        self.artifacts["pyo3_probe_rc"] = r["rc"]
        self.artifacts["pyo3_probe_stderr"] = r["stderr"][-1500:]
        if r["rc"] != 0 or "PYO3_JSON_BEGIN" not in r["stdout"]:
            self.check("PYO3_PROBE_EXECUTED", "PyO3 probe script runs cleanly in venv", False, False,
                       {"rc": r["rc"], "stderr": r["stderr"][-600:], "stdout": r["stdout"][:600]})
            return
        out = json.loads(r["stdout"].split("PYO3_JSON_BEGIN")[1].split("PYO3_JSON_END")[0].strip())
        self.artifacts["pyo3_full_output"] = out

        # C-7a: MemoryMapped query_exact always returns 0 even when query_prefix sees the key
        mm_ex = out.get("mm_exact_present", {})
        mm_miss = out.get("mm_exact_missing", {})
        mm_pre = out.get("mm_prefix_AA", {})
        buggy_mm = mm_ex.get("count") == 0 and mm_ex.get("found") is False and mm_miss.get("count") == 0 and mm_miss.get("found") is False
        expected_mm = mm_ex.get("count") == 7 and mm_ex.get("found") is True and mm_miss.get("count") == 0
        self.check(
            "C7A_PYO3_MEMORYMAPPED_QUERY_RETURNS_ZERO",
            "PyDatabase(LoadMode.MemoryMapped).query_exact returns 0/found=False for present key AACTG(7)",
            buggy_mm, expected_mm,
            {"mm_query_exact_AACTG": mm_ex, "mm_query_exact_CCCCC": mm_miss, "mm_query_prefix_AA": mm_pre, "mm_dump_sample": (out.get("mm_dump_first_kmers"), out.get("mm_dump_first_counts"), out.get("mm_dump_error"))},
        )

        # C-7b: force_lazy_mode on Preload breaks subsequent exact queries (clears kmer_cache, cached_entries is None)
        b_pre = out.get("preload_exact_before", {})
        a_lazy = out.get("after_force_lazy_exact", {})
        a_lazy_q = out.get("after_force_lazy_query", {})
        buggy_fl = b_pre.get("count") == 7 and a_lazy.get("count") == 0 and a_lazy.get("found") is False and a_lazy_q.get("count") == 0
        expected_fl = a_lazy.get("count") == 7 and a_lazy.get("found") is True
        self.check(
            "C7B_PYO3_FORCE_LAZY_MODE_BREAKS_LOOKUP",
            "force_lazy_mode() switches Preload DB to Lazy without populating cached_entries -> subsequent exact queries return 0",
            buggy_fl, expected_fl,
            {"before_query_exact": b_pre, "before_query": out.get("preload_query_before"),
             "after_query_exact": a_lazy, "after_query": a_lazy_q, "load_mode_after": out.get("after_force_lazy_load_mode_str")},
        )

        # C-7c: Lazy mode prefix query returns 0 (entries moved out of rk_database) and dump returns hex strings
        lp = out.get("lazy_prefix_AA", {})
        dl_dump = out.get("lazy_dump_first_kmers", [])
        lp_pre = out.get("preload_prefix_AA", {})
        buggy_lz = lp.get("total_matches") == 0 and out.get("lazy_exact", {}).get("count") == 7
        expected_lz = lp.get("total_matches") == lp_pre.get("total_matches") and lp.get("matches") == lp_pre.get("matches")
        self.check(
            "C7C_PYO3_LAZY_PREFIX_EMPTY",
            "LoadMode.Lazy moves entries out of rk_database (prefix query returns 0) even though query_exact finds the same key",
            buggy_lz, expected_lz,
            {
                "preload_prefix_AA": lp_pre, "lazy_prefix_AA": lp,
                "lazy_query_exact_AACTG": out.get("lazy_exact"),
                "lazy_dump_kmers": dl_dump, "lazy_dump_counts": out.get("lazy_dump_first_counts"),
            },
        )

        # C-10: PyDatabase.query_fuzzy is a placeholder returning empty results for everything
        qf0 = out.get("pydb_query_fuzzy_exact_0", {})
        qf1 = out.get("pydb_query_fuzzy_m1", {})
        buggy_qf = qf0.get("total_matches") == 0 and qf0.get("exact_match") is None and qf0.get("matches_len") == 0 and qf0.get("query_time_ms") == 1
        expected_qf = qf0.get("exact_match") is not None or (qf0.get("total_matches") == 1)
        self.check(
            "C10_PYO3_QUERY_FUZZY_PLACEHOLDER_STUB",
            "PyDatabase.query_fuzzy is hardcoded placeholder returning total_matches=0, matches=[], exact_match=None for every query",
            buggy_qf, expected_qf,
            {"query_fuzzy('AACTG',0)": qf0, "query_fuzzy('AACTG',1)": qf1},
        )

        # C-7d: dump() returns hex-encoded strings instead of DNA in ALL THREE modes
        dp_k = out.get("preload_dump_first_kmers", [])
        dl_k = out.get("lazy_dump_first_kmers", [])
        dm_k = out.get("mm_dump_first_kmers", [])
        def hex_to_dna(h, k=5):
            v = int(h, 16)
            return dec(v, k)
        decoded_pre = [hex_to_dna(h) for h in dp_k]
        buggy_hex_all = (
            dp_k == ["1e", "1bc"] and dl_k == ["1e", "1bc"] and dm_k == ["1e", "1bc"]
            and decoded_pre == ["AACTG", "CGTTA"]
        )
        expected_hex_all = (dp_k == ["AACTG", "CGTTA"] or set(decoded_pre) == {"AACTG", "CGTTA"}) and all(
            all(ch in "ACGT" for ch in s) for s in dp_k + dl_k + dm_k
        )
        self.check(
            "C11_PYO3_DUMP_HEX_ALL_MODES",
            "PyDatabase.dump() returns 2-bit hex strings ('1e','1bc') instead of DNA ('AACTG','CGTTA') in Preload, Lazy AND MemoryMapped",
            buggy_hex_all, expected_hex_all,
            {"Preload_kmers": dp_k, "Lazy_kmers": dl_k, "MemoryMapped_kmers": dm_k, "hex_decoded_to_DNA": decoded_pre},
        )

        # C-7e: query_prefix returns counts as strings (HashMap<String,String>) while query_exact returns int
        pre_p = out.get("preload_prefix_AA", {})
        buggy_str_cnt = pre_p.get("matches") == {"AACTG": "7"} and out.get("preload_exact_before", {}).get("count") == 7
        expected_str_cnt = pre_p.get("matches") == {"AACTG": 7}
        self.check(
            "C7E_PYO3_PREFIX_COUNTS_ARE_STRINGS",
            "PyDatabase.query_prefix returns count values as str ('7') while query_exact returns int (7)",
            buggy_str_cnt, expected_str_cnt,
            {"preload_query_prefix_AA": pre_p, "preload_query_exact_AACTG": out.get("preload_exact_before")},
        )

        # C-1b: PyFuzzyQuery (separate from PyDatabase.query_fuzzy stub!) reproduces C-1 on canonical DB
        pf_len = out.get("pyfuzz_matches_len")
        pf_tm = out.get("pyfuzz_total_matches")
        pf_sample = out.get("pyfuzz_matches_sample") or []
        pf_all_exact_none = len(pf_sample) == 19 and all(m.get("match_type") == "exact" and m.get("distance") is None for m in pf_sample)
        pf_non_db = [m["kmer"] for m in pf_sample if m.get("kmer") not in dict(self.fuzz_can_pairs)]
        buggy_pf = pf_tm == 387 and pf_len == 19 and pf_all_exact_none and len(pf_non_db) == 9
        expected_pf = pf_tm == 10 and pf_len == 10
        self.check(
            "C1B_PYO3_PYFUZZYQUERY_CANONICAL_DOUBLE_COUNT",
            "PyFuzzyQuery.query (real engine path, unlike db.query_fuzzy stub) also returns 387 sum / 19 matches on canonical DB",
            buggy_pf, expected_pf,
            {"total_matches_field_holds_sum": pf_tm, "matches_len": pf_len, "non_db_sequences": pf_non_db, "all_match_type_exact_distance_None": pf_all_exact_none},
        )

        # PyFuzzyQuery class on canonical DB (independent check of C-1 in Python API)
        self.artifacts["pyfuzz_raw_summary"] = {
            k: out.get(k) for k in ("pyfuzz_init_err", "pyfuzz_query_err", "pyfuzz_res_type", "pyfuzz_total_matches", "pyfuzz_total_count", "pyfuzz_matches_len", "pyfuzz_matches_sample")
        }
        print("[INFO] PyFuzzyQuery on canonical DB summary:",
              {k: out.get(k) for k in ("pyfuzz_init_err", "pyfuzz_query_err", "pyfuzz_total_matches", "pyfuzz_total_count", "pyfuzz_matches_len")})

    def run_source_gate_checks(self):
        # Verify CI coverage gate behavior from existing verified log if present (read-only reference)
        ci_log = DEFAULT_SCR / "gate_checks_03db7ec/pytest_ci_exact.log"
        if ci_log.exists():
            txt = ci_log.read_text(errors="ignore")
            summary = [l for l in txt.splitlines() if "passed" in l and "skipped" in l]
            cov = [l for l in txt.splitlines() if "TOTAL" in l or "Required test coverage" in l or "pyrustkmer/__init__.py" in l]
            self.artifacts["pytest_ci_layout_log_check"] = {
                "path": str(ci_log), "summary_lines": summary, "coverage_lines": cov,
                "has_fail": " failed" in txt or "FAILED" in txt,
                "cov_100_on_4_stmts": "Required test coverage of 80% reached. Total coverage: 100.00%" in txt and "4      0   100%" in txt,
                "subagent_claim_gate_fails_disproved": summary != [] and not (" failed" in txt) and "Required test coverage of 80% reached" in txt,
            }
        if self.worktree:
            pq = self.worktree / "src/database/prefix_query_optimized.rs"
            if pq.exists():
                lines = pq.read_text().splitlines()
                fn_lines = lines[362:372] if len(lines) >= 372 else []
                self.artifacts["matches_pattern_fn_src"] = [l.strip() for l in fn_lines]

    def write_report(self, json_out: Path):
        passed = sum(1 for c in self.checks if c["pass"])
        failed = len(self.checks) - passed
        payload = {
            "base_commit": BASE_COMMIT,
            "mode": self.mode,
            "passed": passed,
            "failed": failed,
            "total_checks": len(self.checks),
            "binaries": {
                "release": {"path": str(self.rk_rel), "sha256": sha256_file(self.rk_rel)},
                "debug": {"path": str(self.rk_dbg), "sha256": sha256_file(self.rk_dbg) if self.rk_dbg else None},
            },
            "pyo3_python": str(self.py) if self.py else None,
            "worktree_checked": str(self.worktree) if self.worktree else None,
            "checks": self.checks,
            "artifacts": self.artifacts,
        }
        json_out.parent.mkdir(parents=True, exist_ok=True)
        json_out.write_text(json.dumps(payload, indent=2, ensure_ascii=False))
        print(f"\n=== SUMMARY ({self.mode}): {passed}/{len(self.checks)} passed, {failed} failed ===")
        print(f"JSON written to: {json_out}")
        return failed


def main() -> int:
    here = Path(__file__).resolve().parent
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--mode", choices=["buggy", "expected"], default="buggy")
    ap.add_argument("--workdir", type=Path, default=here / "repro_run")
    ap.add_argument("--rk-release", type=Path, default=DEFAULT_SCR / "rk-target-03db7ec/release/rustkmer")
    ap.add_argument("--rk-debug", type=Path, default=DEFAULT_SCR / "rk-target-03db7ec/debug/rustkmer")
    ap.add_argument("--python", type=Path, default=DEFAULT_SCR / "gate_checks_03db7ec/venv/bin/python")
    ap.add_argument("--worktree", type=Path, default=DEFAULT_SCR / "rustkmer-wt-03db7ec",
                    help="Read-only worktree at 03db7ec used only for source-line assertions (optional)")
    ap.add_argument("--json-out", type=Path, default=None)
    args = ap.parse_args()

    if not args.rk_release.exists():
        print(f"ERROR: release binary not found: {args.rk_release}", file=sys.stderr)
        return 2
    rk_dbg = args.rk_debug if args.rk_debug.exists() else None
    py = args.python if args.python.exists() else None
    wt = args.worktree if args.worktree.exists() else None

    suite = Suite(args.mode, args.workdir, args.rk_release, rk_dbg, py, wt)
    suite.build_fixtures()
    suite.run_positive_controls()
    suite.run_fuzzy()
    suite.run_hybrid()
    suite.run_query()
    suite.run_merge_overflow()
    suite.run_pyo3()
    suite.run_source_gate_checks()

    json_out = args.json_out or (args.workdir / f"repro_results_{args.mode}.json")
    failed = suite.write_report(json_out)
    return 0 if failed == 0 else 1


if __name__ == "__main__":
    sys.exit(main())
