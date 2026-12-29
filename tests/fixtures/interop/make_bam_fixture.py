#!/usr/bin/env python3
"""Deterministic pure-Python (stdlib-only) BAM/SAM fixture generator.

Builds BGZF blocks directly with `zlib.compressobj(wbits=-15)` plus the `BC`
extra subfield, and BAM alignment records using the verified 32-byte core layout:
  0..4 refID(i32), 4..8 pos(i32), 8 l_qname(u8), 9 mapq(u8), 10..12 bin(u16),
  12..14 n_cigar_op(u16), 14..16 flag(u16), 16..20 l_seq(i32),
  20..24 next_refID(i32), 24..28 next_pos(i32), 28..32 tlen(i32).

Outputs written next to this script:
  - sample_reads.bam : multi-BGZF-block BAM (<50 KB compressed) with forward,
    reverse (0x10), unmapped (0x4), secondary (0x100), supplementary (0x800),
    QC-fail/dup (0x600), N/IUPAC, short (<k), empty, missing-QUAL (0xFF) records.
  - sample_reads.sam : SAM whose field-10 SEQ rows equal the sequences yielded by
    rustkmer's KMC-compatible BAM reader (original sequenced orientation, excluding
    secondary/supplementary/empty rows) plus one `*` SEQ row to verify `*` skipping.
    This makes `rustkmer count -i sample_reads.bam` and `-i sample_reads.sam` exact.

Cross-validated against KMC 3.2.4 `kmc -fbam` (see slice report and test comments).
"""

import os
import random
import struct
import zlib

NIBBLE = "=ACMGRSVTWYHKDBN"
BGZF_EOF = bytes.fromhex("1f8b08040000000000ff0600424302001b0003000000000000000000")


def bgzf_block(raw: bytes) -> bytes:
    comp = zlib.compressobj(6, zlib.DEFLATED, -15)
    payload = comp.compress(raw) + comp.flush()
    # Header: 10-byte gzip header (FLG=FEXTRA=4, OS=255) + XLEN(6) + 'BC' + SLEN(2) + BSIZE
    bsize = 12 + 6 + len(payload) + 8 - 1
    assert bsize + 1 <= 65536, bsize
    header = (
        bytes([0x1F, 0x8B, 8, 4, 0, 0, 0, 0, 0, 255])
        + struct.pack("<H", 6)
        + b"BC"
        + struct.pack("<HH", 2, bsize)
    )
    trailer = struct.pack("<II", zlib.crc32(raw), len(raw))
    return header + payload + trailer


def pack_bgzf(uncompressed: bytes, chunk_size: int = 60000) -> bytes:
    out = bytearray()
    for i in range(0, len(uncompressed), chunk_size):
        out += bgzf_block(uncompressed[i : i + chunk_size])
    out += BGZF_EOF
    return bytes(out)


def encode_bases(seq: str) -> bytes:
    out = bytearray()
    for i in range(0, len(seq), 2):
        hi = NIBBLE.index(seq[i]) << 4
        lo = NIBBLE.index(seq[i + 1]) if i + 1 < len(seq) else 0
        out.append(hi | lo)
    return bytes(out)


COMP = str.maketrans("ACGTMRWSYKVHDBN", "TGCAYKWSRMBDHVN")


def rc(s: str) -> str:
    return s.translate(COMP)[::-1]


def make_bam_core(flag: int, n_cigar: int, l_seq: int, l_qname: int) -> bytes:
    core = bytearray()
    core += struct.pack("<i", 0)  # refID = chr1 (0..4)
    core += struct.pack("<i", 100)  # pos (4..8)
    core += struct.pack("<B", l_qname)  # 8 l_qname
    core += struct.pack("<B", 60)  # 9 mapq
    core += struct.pack("<H", 4681)  # 10..12 bin
    core += struct.pack("<H", n_cigar)  # 12..14 n_cigar_op
    core += struct.pack("<H", flag)  # 14..16 flag
    core += struct.pack("<i", l_seq)  # 16..20 l_seq
    core += struct.pack("<i", -1)  # 20..24 next_refID
    core += struct.pack("<i", -1)  # 24..28 next_pos
    core += struct.pack("<i", 0)  # 28..32 tlen
    assert len(core) == 32
    return bytes(core)


def build_records():
    """Return list of (qname, flag, seq, qual_bytes_or_None, cigar_ops_bytes, cigar_str)."""
    recs = [
        ("edge_fwd_odd", 0, "ACGTTGCACGTAGTTAACCGGTT", None, "25M"),
        ("edge_rev", 0x10, "TGCATGCATACGTAGTACGT", None, "20M"),
        ("edge_unmap", 0x4, "GGAATTCCGGTTAA", None, "14M"),
        ("edge_sec_skip", 0x100, "TTTTTTTTTTTTTTTTTTTTT", None, "21M"),
        ("edge_supp_skip", 0x800, "CCCCCCCCCCCCCCCCCCCC", None, "20M"),
        ("edge_qcfail_dup", 0x600, "ATGCATGCATGCATGCATGC", None, "20M"),
        ("edge_n_iupac", 0, "ACGTNRYACGTMKACGTWS", None, "19M"),
        ("edge_long", 0, ("ACGTGCAATTTCCCGGGTAA" * 25)[:500], None, "500M"),
        ("edge_short_lt_k", 0, "ACGTA", None, "5M"),
        ("edge_empty", 0, "", b"", ""),
        ("edge_missing_qual", 0, "TTGCACATGCAATGCTAGCCGT", b"\xff" * 22, "22M"),
        ("edge_softclip_cigar", 0, "TTTTAACCGGTTACGATCGTACGTAGCTTGGCAAATGCCGGTAACCGGTTTTAAACCGGTTACGAT", None, "3S57M3S"),
    ]
    rng = random.Random(20261229)
    bases = "ACGT"
    for i in range(1050):
        ln = rng.choice([60, 77, 81, 100, 121, 150])
        seq = "".join(rng.choice(bases) for _ in range(ln))
        r = rng.random()
        if r < 0.10:
            flag = 0x10
        elif r < 0.15:
            flag = 0x4
        elif r < 0.175:
            flag = 0x100
        elif r < 0.20:
            flag = 0x800
        else:
            flag = 0
        # Occasional N inside some reads to test window breaks
        if i % 25 == 0:
            p = ln // 2
            seq = seq[:p] + "N" + seq[p + 1 :]
        cigar = f"{ln}M"
        recs.append((f"sim_{i:04d}", flag, seq, None, cigar))
    return recs


def build_bam_raw(recs) -> bytes:
    text = b"@HD\tVN:1.4\n@SQ\tSN:chr1\tLN:100000\n"
    hdr = bytearray(b"BAM\x01")
    hdr += struct.pack("<i", len(text)) + text
    hdr += struct.pack("<i", 1)
    nb = b"chr1\x00"
    hdr += struct.pack("<i", len(nb)) + nb + struct.pack("<i", 100000)

    out = bytearray(hdr)
    for qname, flag, seq, qual, cigar_str in recs:
        qb = qname.encode("ascii") + b"\x00"
        l_qname = len(qb)
        n_cigar = 1 if cigar_str and cigar_str != "*" else 0
        if cigar_str and "S" in cigar_str and "M" in cigar_str:
            # Parse simple S/M CIGAR for softclip fixture (only one M op + two S ops -> 3 ops)
            parts = []
            num = ""
            for ch in cigar_str:
                if ch.isdigit():
                    num += ch
                else:
                    code = {"M": 0, "I": 1, "D": 2, "S": 4}[ch]
                    parts.append((int(num) << 4) | code)
                    num = ""
            n_cigar = len(parts)
            cigar_bytes = b"".join(struct.pack("<I", p) for p in parts)
        else:
            cigar_bytes = struct.pack("<I", (len(seq) << 4) | 0) if n_cigar else b""

        packed = encode_bases(seq)
        if qual is None:
            qual_bytes = bytes([40] * len(seq))  # Phred 40 -> ASCII 'I'
        elif len(qual) == 0 and len(seq) > 0:
            qual_bytes = bytes([40] * len(seq))
        else:
            qual_bytes = bytes(qual)
        core = make_bam_core(flag, n_cigar, len(seq), l_qname)
        body = qb + cigar_bytes + packed + qual_bytes
        rb = core + body
        out += struct.pack("<i", len(rb)) + rb
    return bytes(out)


def expected_yielded_rows(recs):
    """Mirror rustkmer BAM reader inclusion (KMC -fbam verified) for matching SAM."""
    rows = []
    for qname, flag, seq, _qual, _cig in recs:
        if (flag & 0x900) or len(seq) == 0:
            continue
        s = seq
        if flag & 0x10:
            s = rc(s)
        rows.append((qname, s))
    return rows


def main():
    here = os.path.dirname(os.path.abspath(__file__))
    recs = build_records()
    raw = build_bam_raw(recs)
    bam_bytes = pack_bgzf(raw)
    bam_path = os.path.join(here, "sample_reads.bam")
    with open(bam_path, "wb") as f:
        f.write(bam_bytes)

    rows = expected_yielded_rows(recs)
    sam_lines = ["@HD\tVN:1.4\tSO:unsorted", "@SQ\tSN:chr1\tLN:100000"]
    for idx, (qname, seq) in enumerate(rows):
        # Vary flags (non-secondary/supplementary) in SAM to prove field-10 SEQ handling;
        # SAM reader takes SEQ verbatim as specified.
        sam_lines.append(
            f"{qname}\t0\tchr1\t{101 + (idx % 1000)}\t60\t{len(seq)}M\t*\t0\t0\t{seq}\t{'I' * len(seq)}"
        )
    # Add SAM `*` SEQ record (must be skipped by SEQ parsing)
    sam_lines.append("sam_star_seq\t4\t*\t0\t0\t*\t*\t0\t0\t*\t*")
    sam_path = os.path.join(here, "sample_reads.sam")
    with open(sam_path, "w", encoding="ascii", newline="\n") as f:
        f.write("\n".join(sam_lines) + "\n")

    print(f"BAM uncompressed={len(raw)} compressed={len(bam_bytes)} -> {bam_path}")
    print(f"SAM yielded rows={len(rows)} (+1 '*' row) -> {sam_path}")


if __name__ == "__main__":
    main()
