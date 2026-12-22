#!/usr/bin/env python3
"""4M-record CRR1936095 slice generator (plan 05-03 Task 2).

Reads the FIRST 16,000,000 lines (4M reads x 4 FASTQ lines) of the
integrity-verified clean ``part_001`` from the CRR split allowlist
(``compare_jellyfish.CRR_CLEAN_PARTS`` — size + md5 pinned there) and
recompresses them to a REAL ``.fq.gz`` under ``target/benchmarks/slice/``
(rustkmer detects format by file extension; a stdin pipe would fail —
RESEARCH pitfall 9). Idempotent: a metadata sidecar pins records/bases/
source-md5/output-sha256; regeneration only when missing or inconsistent.

Data hygiene (D-09 / T-04-05): ONLY the integrity-backed allowlist split is
read. No .part*/.tail*/.assembling/.attempt/.prefix download fragments are
ever touched. The source file is opened READ-ONLY.

This script NEVER counts and NEVER launches a verdict run (D-04): the slice
is measurement infrastructure for ``measure_rss.py --slice-4m``
(methodology_validation only). Stdlib only.
"""

import gzip
import hashlib
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from compare_jellyfish import CRR_CLEAN_PARTS, CRR_LOCAL_DIR  # noqa: E402

REPO_ROOT = Path(__file__).resolve().parents[2]
SLICE_DIR = REPO_ROOT / "target" / "benchmarks" / "slice"
OUT_GZ = SLICE_DIR / "crr_4m_r1.fq.gz"
OUT_META = SLICE_DIR / "crr_4m_r1.meta.json"

TARGET_RECORDS = 4_000_000
TARGET_LINES = TARGET_RECORDS * 4
PART_NAME = "CRR1936095_r1.part_001.fq.gz"


def md5_of(path, chunk=8 * 1024 * 1024):
    h = hashlib.md5()
    with open(path, "rb") as f:
        while True:
            b = f.read(chunk)
            if not b:
                break
            h.update(b)
    return h.hexdigest()


def sha256_of(path, chunk=8 * 1024 * 1024):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        while True:
            b = f.read(chunk)
            if not b:
                break
            h.update(b)
    return h.hexdigest()


def main():
    spec = CRR_CLEAN_PARTS.get(PART_NAME)
    if spec is None:
        print(f"ERROR: {PART_NAME} not in CRR_CLEAN_PARTS allowlist", file=sys.stderr)
        return 2
    src = CRR_LOCAL_DIR / PART_NAME
    if not src.exists():
        print(f"ERROR: source missing: {src}", file=sys.stderr)
        return 2

    # Integrity gate BEFORE reading (allowlist pins size + md5 as a tuple).
    exp_bytes, exp_md5 = spec
    size = src.stat().st_size
    print(f"[make_crr_slice] verifying {src.name}: {size} bytes ...", flush=True)
    if size != exp_bytes:
        print(f"ERROR: size {size} != allowlist {exp_bytes}", file=sys.stderr)
        return 1
    md5 = md5_of(src)
    if md5 != exp_md5:
        print(f"ERROR: md5 {md5} != allowlist {exp_md5}", file=sys.stderr)
        return 1
    print(f"[make_crr_slice] integrity OK (md5 {md5})", flush=True)

    # Idempotence: trust the sidecar only if every pinned value still holds.
    if OUT_GZ.exists() and OUT_META.exists():
        meta = json.loads(OUT_META.read_text())
        if (meta.get("records") == TARGET_RECORDS
                and meta.get("source_md5") == md5
                and meta.get("source_bytes") == size
                and sha256_of(OUT_GZ) == meta.get("output_sha256")):
            print(f"[make_crr_slice] up-to-date: {OUT_GZ} "
                  f"({meta['records']} reads, {meta['bases']} bases) — skip",
                  flush=True)
            return 0

    SLICE_DIR.mkdir(parents=True, exist_ok=True)
    tmp_gz = OUT_GZ.with_suffix(".gz.tmp")
    records = 0
    bases = 0
    lines = 0
    print(f"[make_crr_slice] extracting first {TARGET_LINES} lines ...", flush=True)
    with gzip.open(src, "rt") as fin, open(tmp_gz, "wb") as raw:
        # mtime=0 -> byte-stable gzip across regenerations.
        with gzip.GzipFile(filename="", mode="wb", fileobj=raw, mtime=0) as fout:
            header = seq = plus = qual = None
            for line in fin:
                if lines >= TARGET_LINES:
                    break
                phase = lines % 4
                if phase == 0:
                    if not line.startswith("@"):
                        print(f"ERROR: line {lines + 1}: expected @header",
                              file=sys.stderr)
                        return 1
                    header = line
                elif phase == 1:
                    seq = line
                elif phase == 2:
                    if not line.startswith("+"):
                        print(f"ERROR: line {lines + 1}: expected +",
                              file=sys.stderr)
                        return 1
                    plus = line
                else:
                    qual = line
                    if len(qual.rstrip("\n")) != len(seq.rstrip("\n")):
                        print(f"ERROR: record {records + 1}: seq/qual length "
                              "mismatch", file=sys.stderr)
                        return 1
                    records += 1
                    bases += len(seq.rstrip("\n"))
                    fout.write(header.encode())
                    fout.write(seq.encode())
                    fout.write(plus.encode())
                    fout.write(qual.encode())
                lines += 1
    if records != TARGET_RECORDS:
        print(f"ERROR: source yielded {records} records, need {TARGET_RECORDS}",
              file=sys.stderr)
        tmp_gz.unlink(missing_ok=True)
        return 1
    tmp_gz.replace(OUT_GZ)

    meta = {
        "records": records,
        "bases": bases,
        "lines": lines,
        "source": str(src),
        "source_bytes": size,
        "source_md5": md5,
        "output": str(OUT_GZ),
        "output_bytes": OUT_GZ.stat().st_size,
        "output_sha256": sha256_of(OUT_GZ),
        "k": 31,
        "canonical": True,
        "label": "methodology_validation",
        "note": ("First 4M reads of integrity-verified part_001; NOT the "
                 "BENCH-02 milestone dataset run. No verdict run launched "
                 "(D-04)."),
    }
    OUT_META.write_text(json.dumps(meta, indent=2))
    print(f"[make_crr_slice] wrote {OUT_GZ}: {records} reads, {bases} bases, "
          f"{meta['output_bytes']} bytes, sha256 {meta['output_sha256'][:16]}...",
          flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())