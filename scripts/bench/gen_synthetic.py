#!/usr/bin/env python3
"""Deterministic paired-FASTQ fixture generator (BENCH-04 / D-04).

RESEARCH Pattern 4 [VERIFIED: local probe 2026-12-21]: 2000 paired 100 bp
reads (seed 42) -> total_kmers=280000, unique_kmers=140000 at k=31 canonical.

Design that pins the conservation arithmetic:
- Fixed seed (default 42) via stdlib ``random.seed`` (RESEARCH A3: stdlib only).
- Each R1 read starts from a unique k-mer "core" tag derived from the read
  index (the planted conserved backbone), then is extended base-by-base with
  a seeded-random "error tail". An extension base is accepted ONLY if the
  canonical form of the new k-mer window has not been seen before, so every
  R1 window is distinct by construction — within a read, across reads, and
  under canonicalization (no k-mer equals another's reverse complement).
- R2 = reverse-complement of R1, so every canonical k-mer is observed exactly
  twice (once per mate): a planted count-2 spectrum (min_count=max_count=2).
  Defaults: 2000 reads x (100-31+1)=70 windows x 2 mates = 280000 total
  observations; 140000 distinct canonical k-mers.
- gzip is written with ``mtime=0`` and no embedded filename, so fixtures are
  BYTE-identical across runs on the same host/zlib.

CLI: --out-dir DIR --reads N --read-len L --seed S [--self-check]
``--self-check`` regenerates at defaults, proves byte-determinism (two runs,
SHA-256 compare) and independently re-counts the written FASTQ to assert the
280000/140000 arithmetic; prints FIXTURE OK on success.
"""

import argparse
import gzip
import hashlib
import random
import sys
import tempfile
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]

DEFAULT_READS = 2000
DEFAULT_READ_LEN = 100
DEFAULT_SEED = 42
DEFAULT_K = 31

_COMPLEMENT = str.maketrans("ACGT", "TGCA")


def revcomp(seq: str) -> str:
    return seq.translate(_COMPLEMENT)[::-1]


def canonical(seq: str) -> str:
    rc = revcomp(seq)
    return seq if seq <= rc else rc


def _make_tag(index: int, k: int, salt: int = 0) -> str:
    """Unique k-mer tag derived from the read index (core backbone).

    Fixed 'ACGT' backbone prefix + base-4 encoding of a unique integer in the
    last 10 bases (4**10 = 1,048,576 distinct tags).
    """
    n_digits = 10
    if k <= n_digits:
        raise ValueError(f"k={k} too small for index-derived tag encoding")
    value = index + salt * 1_000_000
    if value >= 4 ** n_digits:
        raise ValueError("read index/salt overflow tag encoding space")
    digits = []
    for _ in range(n_digits):
        digits.append("ACGT"[value & 3])
        value >>= 2
    prefix = ("ACGT" * ((k - n_digits) // 4 + 1))[: k - n_digits]
    return prefix + "".join(reversed(digits))


def generate(out_dir, reads=DEFAULT_READS, read_len=DEFAULT_READ_LEN,
             seed=DEFAULT_SEED, k=DEFAULT_K):
    """Write syn_1.fq.gz / syn_2.fq.gz (R2 = revcomp(R1)); return their paths.

    All R1 k-mer windows are distinct by construction (greedy extension with
    a canonical seen-set), so canonical counting yields exactly
    ``reads * (read_len - k + 1)`` distinct k-mers, each observed twice.
    """
    if read_len < k:
        raise ValueError(f"read_len={read_len} < k={k}: no valid k-mer windows")
    if reads < 1:
        raise ValueError("reads must be >= 1")
    out_dir = Path(out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)

    rng = random.Random(seed)
    seen = set()
    r1_reads = []
    for i in range(reads):
        salt = 0
        tag = _make_tag(i, k, salt)
        while canonical(tag) in seen:
            salt += 1
            tag = _make_tag(i, k, salt)
        seq = list(tag)
        seen.add(canonical(tag))
        while len(seq) < read_len:
            prefix = "".join(seq[-(k - 1):])
            choices = list("ACGT")
            rng.shuffle(choices)  # seeded-random error tail
            for base in choices:
                cand = canonical(prefix + base)
                if cand not in seen:
                    seq.append(base)
                    seen.add(cand)
                    break
            else:
                raise RuntimeError(
                    f"read {i}: all 4 extension bases collide with seen k-mers "
                    "(fixture space exhausted — reduce reads/read_len)")
        r1_reads.append("".join(seq))

    r2_reads = [revcomp(s) for s in r1_reads]
    paths = []
    for name, mate, reads_list in (("syn_1.fq.gz", 1, r1_reads),
                                   ("syn_2.fq.gz", 2, r2_reads)):
        path = out_dir / name
        # mtime=0 + empty filename -> byte-identical gzip across runs.
        with open(path, "wb") as fh:
            with gzip.GzipFile(filename="", mode="wb", fileobj=fh, mtime=0) as gz:
                for i, seq in enumerate(reads_list):
                    header = f"@syn_{i:06d}_seed{seed}/{mate}\n"
                    gz.write(header.encode("ascii"))
                    gz.write(seq.encode("ascii") + b"\n")
                    gz.write(b"+\n")
                    gz.write(b"I" * len(seq) + b"\n")
        paths.append(path)
    return paths[0], paths[1]


def _read_fastq_gz(path):
    """Yield (header, seq) from a 4-line-record FASTQ gzip."""
    with gzip.open(path, "rt") as fh:
        while True:
            header = fh.readline()
            if not header:
                return
            seq = fh.readline().rstrip("\n")
            plus = fh.readline()
            _qual = fh.readline()
            if not header.startswith("@") or plus.rstrip("\n") != "+":
                raise ValueError(f"malformed FASTQ record in {path}")
            yield header.rstrip("\n"), seq


def self_check():
    """Regenerate at defaults; prove byte-determinism + conservation counts."""
    # WR-01: tempfile requires the parent to exist; target/ is absent on a
    # fresh clone before the first cargo build.
    (REPO_ROOT / "target").mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="gen_synthetic_selfcheck_",
                                     dir=REPO_ROOT / "target") as tmp:
        tmp = Path(tmp)
        a1, a2 = generate(tmp / "run_a")
        b1, b2 = generate(tmp / "run_b")
        for pa, pb in ((a1, b1), (a2, b2)):
            ha = hashlib.sha256(pa.read_bytes()).hexdigest()
            hb = hashlib.sha256(pb.read_bytes()).hexdigest()
            if ha != hb:
                print(f"FIXTURE FAIL: {pa.name} not byte-deterministic "
                      f"({ha} != {hb})", file=sys.stderr)
                return 1

        r1 = [seq for _, seq in _read_fastq_gz(a1)]
        r2 = [seq for _, seq in _read_fastq_gz(a2)]
        if len(r1) != DEFAULT_READS or len(r2) != DEFAULT_READS:
            print("FIXTURE FAIL: read count mismatch", file=sys.stderr)
            return 1
        if any(revcomp(s1) != s2 for s1, s2 in zip(r1, r2)):
            print("FIXTURE FAIL: R2 != revcomp(R1)", file=sys.stderr)
            return 1

        k = DEFAULT_K
        windows_per_read = DEFAULT_READ_LEN - k + 1
        counts = {}
        for seq in r1 + r2:
            for j in range(windows_per_read):
                c = canonical(seq[j:j + k])
                counts[c] = counts.get(c, 0) + 1
        total = sum(counts.values())
        unique = len(counts)
        expected_total = DEFAULT_READS * windows_per_read * 2
        expected_unique = DEFAULT_READS * windows_per_read
        if total != expected_total or unique != expected_unique:
            print(f"FIXTURE FAIL: total={total} (expected {expected_total}), "
                  f"unique={unique} (expected {expected_unique})", file=sys.stderr)
            return 1
        if any(c != 2 for c in counts.values()):
            print("FIXTURE FAIL: expected every canonical k-mer count == 2",
                  file=sys.stderr)
            return 1
        print(f"fixture arithmetic: {DEFAULT_READS} reads x {windows_per_read} "
              f"windows x 2 mates = {total} observations; {unique} distinct "
              "canonical (all counts == 2)")
        print("FIXTURE OK")
        return 0


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out-dir", default=str(REPO_ROOT / "target" / "benchmarks" / "fixtures"))
    ap.add_argument("--reads", type=int, default=DEFAULT_READS)
    ap.add_argument("--read-len", type=int, default=DEFAULT_READ_LEN)
    ap.add_argument("--seed", type=int, default=DEFAULT_SEED)
    ap.add_argument("--self-check", action="store_true",
                    help="regenerate at defaults and assert determinism + counts")
    args = ap.parse_args()

    if args.self_check:
        sys.exit(self_check())

    r1, r2 = generate(args.out_dir, reads=args.reads, read_len=args.read_len,
                      seed=args.seed)
    print(f"synthetic fixtures: {r1} + {r2}")
    print(f"  reads={args.reads} read_len={args.read_len} seed={args.seed} "
          f"(gzip mtime=0, byte-deterministic)")


if __name__ == "__main__":
    main()