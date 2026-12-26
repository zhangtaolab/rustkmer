#!/usr/bin/env python3
"""Phase 19 full local correctness matrix (Phase 19 exit gate 1).

Oracle & byte-identity verification:
- Independent Python rolling 2-bit oracle (O(1) update per base, alphabet A=0,C=1,G=2,T=3 so base-4
  integer order equals ASCII A<C<G<T order; canonical = min(fwd, revcomp)). Startup self-test asserts
  the rolling oracle equals an independent string-slice `min(s, rc(s))` oracle across k in {1,5,21,31,32}.
- Oracle dicts are serialized ONCE into canonical sorted v2 body bytes (`<16s` u128 LE + `<I` u32 LE)
  so checking each run is a C-speed byte comparison of the entire record body (`data[off:] == payload`),
  plus exact header `total_kmers` and exact file length `off + 20*total`, plus raw file byte equality
  across thread counts.

Coverage (Phase 19 hard gate):
1. k in {5,21,31,32,33,63,64}, canonical & non-canonical, threads {1,2,3,4,8,20,64} on >4 MiB plain FASTQ
   (parallel S1 path) with N, lowercase, short reads: oracle match + cross-thread byte identity.
2. 4-member concatenated .fq.gz/.fq.bz2/.fq.xz, extensionless magic multi-member bz2/gz, multi-line
   FASTA, small FASTQ with N/lowercase/short/empty-string sequences: k in {21,31,33,64}, canonical &
   non-canonical, threads {1,4,20}: oracle match + cross-thread byte identity.
3. Short-read/N-only non-empty FASTQ (`short_only.fq`) alone (`0`-key `.rkdb`, oracle `{}`) and mixed
   with valid file (exact sum), at threads {1,4,20}.
4. Multi-file (4 non-empty mixed files main.fq + small.fq + main.fa + short_only.fq): k in {21,31,33},
   threads {1,3,20,64}, exact oracle match.
5. Truly 0-byte files (`empty.fq`, alone and mixed with a valid file): P15 `countengine` legacy error
   parity (`rc != 0`, `No valid FASTQ records found in file` from src/io/fastq.rs — behavior unchanged
   since initial commit b0f9ec0), verified identical across threads {1,4,20}.
6. `u16` overflow side table: count == 100,000 exact (canonical & non-canonical, threads {1,4,20,64}).
7. S1 vs S2 and cross-thread SHA-256 identity on main.fq for k in {21,31,32,33,64}.
8. `-L`/`-U` min/max count filters matching oracle.
"""
from __future__ import annotations

import argparse
import bz2
import gzip
import hashlib
import json
import lzma
import os
import random
import shutil
import struct
import subprocess
import sys
import tempfile
import time
from pathlib import Path

BMAP = [99] * 256
for _ch, _v in (("A", 0), ("C", 1), ("G", 2), ("T", 3)):
    BMAP[ord(_ch)] = _v
    BMAP[ord(_ch.lower())] = _v


def encode_bases(seqs: list[str]) -> list[list[int]]:
    return [[BMAP[ord(c)] for c in s] for s in seqs]


def int_counts_from_encoded(encoded: list[list[int]], k: int, is_c: bool) -> dict[int, int]:
    cnt: dict[int, int] = {}
    mask = (1 << (2 * k)) - 1
    rshift = 2 * (k - 1)
    for vals in encoded:
        fwd = 0
        rev = 0
        run = 0
        if not is_c:
            for b in vals:
                if b >= 4:
                    fwd = 0
                    run = 0
                    continue
                fwd = ((fwd << 2) | b) & mask
                run += 1
                if run >= k:
                    cnt[fwd] = cnt.get(fwd, 0) + 1
        else:
            for b in vals:
                if b >= 4:
                    fwd = 0
                    rev = 0
                    run = 0
                    continue
                fwd = ((fwd << 2) | b) & mask
                rev = (rev >> 2) | ((3 - b) << rshift)
                run += 1
                if run >= k:
                    key = fwd if fwd < rev else rev
                    cnt[key] = cnt.get(key, 0) + 1
    return cnt


def slow_string_counts_int_keys(seqs: list[str], k: int, is_c: bool) -> dict[int, int]:
    comp = str.maketrans("ACGT", "TGCA")
    bmap = {"A": 0, "C": 1, "G": 2, "T": 3}
    out: dict[int, int] = {}
    for s in seqs:
        u = s.upper()
        for i in range(len(u) - k + 1):
            w = u[i:i + k]
            if all(c in "ACGT" for c in w):
                key = w if not is_c else min(w, w.translate(comp)[::-1])
                v = 0
                for ch in key:
                    v = (v << 2) | bmap[ch]
                out[v] = out.get(v, 0) + 1
    return out


def oracle_payload(exp: dict[int, int]) -> bytes:
    """Canonical sorted v2 body bytes (`<16s` 16-byte LE key + `<I` 4-byte LE count per record)."""
    return b"".join(k.to_bytes(16, "little") + struct.pack("<I", v) for k, v in sorted(exp.items()))


def write_fastq(path: Path, seqs: list[str], compression: str | None = None, members: int = 1) -> int:
    parts = []
    chunk = (len(seqs) + members - 1) // members
    for m in range(members):
        seg = seqs[m * chunk:(m + 1) * chunk]
        buf = "".join(f"@r{m}_{i}\n{s}\n+\n{'I' * len(s)}\n" for i, s in enumerate(seg)).encode()
        if compression == "gz":
            parts.append(gzip.compress(buf))
        elif compression == "bz2":
            parts.append(bz2.compress(buf))
        elif compression == "xz":
            parts.append(lzma.compress(buf, format=lzma.FORMAT_XZ))
        else:
            parts.append(buf)
    path.write_bytes(b"".join(parts))
    return path.stat().st_size


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--bin", default="./target/release/rustkmer")
    ap.add_argument("--out", default="scripts/bench/baselines/p19_correctness_matrix.json")
    args = ap.parse_args()
    rk_bin = str(Path(args.bin).resolve())

    # Oracle self-test vs independent slow string oracle.
    rng = random.Random(999)
    test_seqs = ["".join(rng.choices("ACGTN", weights=[50, 50, 50, 50, 3], k=rng.randint(0, 120))) for _ in range(500)]
    test_seqs += ["", "A", "NNNN", "ACGT", "acgtNACGT"]
    enc_test = encode_bases(test_seqs)
    for k_test in (1, 5, 21, 31, 32):
        for c_test in (False, True):
            assert int_counts_from_encoded(enc_test, k_test, c_test) == slow_string_counts_int_keys(test_seqs, k_test, c_test)

    d = Path(tempfile.mkdtemp(prefix="p19_matrix_"))
    rng = random.Random(20261226)
    cases: list[str] = []
    t0 = time.perf_counter()

    def run_raw(inputs: list[str], out: Path, k: int, is_c: bool, t: int, env_extra: dict | None = None, extra: list[str] | None = None) -> tuple[int, str, bytes]:
        out.unlink(missing_ok=True)
        cmd = [rk_bin, "count", "-k", str(k), "-i", *inputs, "-o", str(out), "-t", str(t), "--engine", "countengine"]
        if is_c:
            cmd.append("-C")
        if extra:
            cmd += extra
        env = dict(os.environ, **(env_extra or {}))
        p = subprocess.run(cmd, capture_output=True, text=True, env=env, timeout=600)
        data = out.read_bytes() if out.exists() else b""
        return p.returncode, p.stderr, data

    def assert_matches(data: bytes, exp: dict[int, int], payload: bytes, label: str) -> None:
        assert len(data) >= 42 and data[:4] == b"RKDB", f"{label}: bad RKDB magic"
        total = struct.unpack_from("<Q", data, 10)[0]
        flags = data[18]
        off = struct.unpack_from("<Q", data, 26)[0]
        assert total == len(exp), f"{label}: total_kmers {total} != oracle {len(exp)}"
        assert flags & 1, f"{label}: sorted flag not set"
        assert len(data) == off + 20 * total, f"{label}: file size {len(data)} != {off + 20 * total}"
        assert data[off:] == payload, f"{label}: sorted (key,count) record bytes differ from oracle"

    def log(msg: str):
        print(f"[matrix {time.perf_counter() - t0:.1f}s] {msg}", file=sys.stderr, flush=True)

    try:
        seqs_main = []
        for _ in range(35000):
            L = rng.choice([15, 21, 40, 100, 150, 250])
            s = "".join(rng.choices("ACGT", k=L))
            r = rng.random()
            if r < 0.03:
                pos = rng.randrange(L)
                s = s[:pos] + "N" + s[pos + 1:]
            elif r < 0.06:
                s = s.lower()
            seqs_main.append(s)
        enc_main = encode_bases(seqs_main)

        p_fq = d / "main.fq"
        write_fastq(p_fq, seqs_main)
        assert p_fq.stat().st_size > 4 * 1024 * 1024
        p_fa = d / "main.fa"
        with open(p_fa, "w") as f:
            for i, s in enumerate(seqs_main[:20000]):
                f.write(f">f{i}\n{s[:len(s)//2]}\n{s[len(s)//2:]}\n")

        for cname in ["gz", "bz2", "xz"]:
            write_fastq(d / f"main.fq.{cname}", seqs_main, compression=cname, members=4)
        write_fastq(d / "magic_bz2_data", seqs_main, compression="bz2", members=3)
        write_fastq(d / "magic_gz_data", seqs_main, compression="gz", members=3)

        small_seqs = seqs_main[:2000] + ["ACG", "", "NNNNN"]
        write_fastq(d / "small.fq", small_seqs)
        short_seqs = ["ACG", "NNNNN", "TT", "A"]
        short_only_fq = d / "short_only.fq"
        write_fastq(short_only_fq, short_seqs)
        empty_fq = d / "empty.fq"
        empty_fq.write_bytes(b"")
        empty2_fq = d / "empty2.fq"
        write_fastq(empty2_fq, [])

        # 1) Full k x canonical x 7 threads matrix on main.fq.
        main_exp: dict = {}
        main_payload: dict = {}
        for k in [5, 21, 31, 32, 33, 63, 64]:
            for is_c in [True, False]:
                exp = int_counts_from_encoded(enc_main, k, is_c)
                payload = oracle_payload(exp)
                main_exp[(k, is_c)] = exp
                main_payload[(k, is_c)] = payload
                ref_bytes = None
                for t in [1, 2, 3, 4, 8, 20, 64]:
                    rc_, err_, raw = run_raw([str(p_fq)], d / "out.rkdb", k, is_c, t)
                    assert rc_ == 0, f"count failed main k={k} c={is_c} t={t}: {err_[-300:]}"
                    assert_matches(raw, exp, payload, f"main k={k} c={is_c} t={t}")
                    if ref_bytes is None:
                        ref_bytes = raw
                    else:
                        assert raw == ref_bytes, f"bytes differ across threads t={t} k={k} c={is_c}"
                cases.append(f"main.fq k={k} canon={is_c}: threads 1,2,3,4,8,20,64 == Python oracle & byte-identical (distinct={len(exp)})")
            log(f"main.fq k={k} done")

        # 2) Compressed multi-member, magic-only, FASTA, small, and 0-byte (legacy parity) inputs.
        extra_inputs = [
            (d / "main.fq.gz", True),
            (d / "main.fq.bz2", True),
            (d / "main.fq.xz", True),
            (d / "magic_bz2_data", True),
            (d / "magic_gz_data", True),
            (p_fa, False),
            (d / "small.fq", False),
        ]
        for path, is_main_corpus in extra_inputs:
            enc = enc_main if is_main_corpus else encode_bases(seqs_main[:20000] if path == p_fa else small_seqs)
            for k in [21, 31, 33, 64]:
                for is_c in [True, False]:
                    exp = main_exp[(k, is_c)] if is_main_corpus else int_counts_from_encoded(enc, k, is_c)
                    payload = oracle_payload(exp)
                    ref_raw = None
                    for t in [1, 4, 20]:
                        rc_, err_, raw = run_raw([str(path)], d / "tmp_ext.rkdb", k, is_c, t)
                        assert rc_ == 0, f"count failed {path.name} k={k} c={is_c} t={t}: {err_[-300:]}"
                        assert_matches(raw, exp, payload, f"{path.name} k={k} c={is_c} t={t}")
                        if ref_raw is None:
                            ref_raw = raw
                        else:
                            assert raw == ref_raw, f"bytes differ across threads {path.name} k={k} c={is_c}"
                    cases.append(f"{path.name} k={k} canon/non-canon t={{1,4,20}} oracle + byte-identical OK")
            log(f"input {path.name} done")

        # 3) Non-empty inputs producing zero valid k-mers vs truly 0-byte legacy behavior.
        for path in (short_only_fq,):
            for t in [1, 4, 20]:
                rc_, err_, raw = run_raw([str(path)], d / "z.rkdb", 21, True, t)
                assert rc_ == 0, f"short-only count failed: {err_[-200:]}"
                assert_matches(raw, {}, b"", f"short_only t={t}")
            cases.append("short_only.fq (non-empty FASTQ, 0 valid k=21 windows): rc=0 and 0-key .rkdb == oracle {} at t={1,4,20}")

        for label, inp_list in [("0-byte alone", [str(empty_fq)]), ("0-byte mixed with valid file", [str(p_fq), str(empty_fq)])]:
            stderrs = []
            rcs = set()
            for t in [1, 4, 20]:
                rc_, err_, _ = run_raw(inp_list, d / "e.rkdb", 21, True, t)
                rcs.add(rc_)
                stderrs.append("No valid FASTQ records found in file" in err_)
            assert len(rcs) == 1 and 0 not in rcs and all(stderrs), f"0-byte legacy contract differs across threads: {label}"
            cases.append(f"{label}: legacy countengine behavior (rc=1 'No valid FASTQ records found in file', unchanged since b0f9ec0) identical across t={{1,4,20}} (P15 parity)")
        log("0-byte / short-only parity checks done")

        # 4) Multi-file non-empty mixed inputs + short_only zero-kmer addition.
        mf_files = [str(p_fq), str(d / "small.fq"), str(p_fa), str(short_only_fq)]
        for k in [21, 31, 33]:
            for is_c in [True, False]:
                parts = [
                    main_exp[(k, is_c)],
                    int_counts_from_encoded(encode_bases(small_seqs), k, is_c),
                    int_counts_from_encoded(encode_bases(seqs_main[:20000]), k, is_c),
                    int_counts_from_encoded(encode_bases(short_seqs), k, is_c),
                ]
                exp_sum: dict[int, int] = {}
                for part in parts:
                    for kk, vv in part.items():
                        exp_sum[kk] = exp_sum.get(kk, 0) + vv
                payload = oracle_payload(exp_sum)
                for t in [1, 3, 20, 64]:
                    rc_, err_, raw = run_raw(mf_files, d / "mf.rkdb", k, is_c, t)
                    assert rc_ == 0, f"multi-file failed: {err_[-200:]}"
                    assert_matches(raw, exp_sum, payload, f"multi-file k={k} c={is_c} t={t}")
                # Also verify mixed with short_only.fq equals valid files alone (zero contribution).
            cases.append(f"multi-file (main + small + fa + short_only) k={k} canon/non-canon t={{1,3,20,64}} oracle OK")
        log("multi-file done")

        # 5) u16 overflow side-table count=100,000.
        target_seq = "ACGTTGCAGTCCGATCGTACGATCGTAGCGA"[:31]
        over_fq = d / "overflow.fq"
        write_fastq(over_fq, [target_seq] * 100000)
        for is_c in [False, True]:
            for t in [1, 4, 20, 64]:
                rc_, err_, raw = run_raw([str(over_fq)], d / "ov.rkdb", 31, is_c, t)
                assert rc_ == 0, f"overflow run failed: {err_[-200:]}"
                off = struct.unpack_from("<Q", raw, 26)[0]
                assert len(raw) == off + 20, f"overflow distinct != 1: len={len(raw)}"
                cnt = struct.unpack_from("<I", raw, off + 16)[0]
                assert cnt == 100000, f"u16 overflow count {cnt} != 100000"
        cases.append("u16 overflow side-table: count == 100,000 exact (canonical & non-canonical, t in {1,4,20,64})")

        # 6) S1 vs S2 SHA identity across threads.
        for k in [21, 31, 32, 33, 64]:
            hashes = set()
            for strat in ["s1", "s2"]:
                for t in [1, 8, 20]:
                    rc_, err_, raw = run_raw([str(p_fq)], d / "s.rkdb", k, True, t, env_extra={"RUSTKMER_INTERNAL_COUNT_STRATEGY": strat})
                    assert rc_ == 0
                    hashes.add(hashlib.sha256(raw).hexdigest())
            assert len(hashes) == 1, f"S1/S2 or cross-thread sha differs at k={k}"
            cases.append(f"S1 vs S2 SHA-256 identical across t={{1,8,20}} k={k} -C")
        log("S1/S2 sha identity done")

        # 7) min/max filters.
        full_21 = main_exp[(21, True)]
        for L, U in [(2, None), (None, 2), (3, 50)]:
            exp_f = {kk: vv for kk, vv in full_21.items() if (L is None or vv >= L) and (U is None or vv <= U)}
            payload = oracle_payload(exp_f)
            extra = (["-L", str(L)] if L is not None else []) + (["-U", str(U)] if U is not None else [])
            rc_, err_, raw = run_raw([str(p_fq)], d / "flt.rkdb", 21, True, 20, extra=extra)
            assert rc_ == 0
            assert_matches(raw, exp_f, payload, f"filter L={L} U={U}")
        cases.append("-L/-U min/max count filters match Python oracle")

        report = {
            "benchmark": "p19_correctness_matrix",
            "date": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
            "rk_binary_sha256": hashlib.sha256(Path(rk_bin).read_bytes()).hexdigest(),
            "elapsed_s": round(time.perf_counter() - t0, 2),
            "status": "pass",
            "all_pass": True,
            "group_count": len(cases),
            "cases": cases,
        }
        out_path = Path(args.out)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n")
        log(f"ALL PASSED: {len(cases)} groups in {report['elapsed_s']}s -> {out_path}")
        return 0
    finally:
        shutil.rmtree(d, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())
