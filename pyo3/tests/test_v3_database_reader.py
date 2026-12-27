"""Phase 20b PyO3 contract tests: PyDatabase, PyPrefixQuery, PyFuzzyQuery over RKDB v3.

Uses a self-contained clean-room Python RKDB v3 writer implemented strictly from
docs/rkdb-v3-spec.md so u64 counts above u32::MAX (e.g. 5_000_000_000) and k=33 keys
exceeding u64::MAX are tested through an independent encoder oracle, plus CLI-generated
v3 fixtures and merge --format-version 3 exact u64 sums. Zero skips required.
"""

from __future__ import annotations

import json
import os
import pathlib
import shutil
import struct
import subprocess

import pytest
import pyrustkmer

LM = pyrustkmer.LoadMode
ALL_MODES = [LM.Preload, LM.MemoryMapped, LM.Lazy]


def _cli_exe() -> str:
    exe = shutil.which("rustkmer")
    if exe:
        return exe
    root = pathlib.Path(__file__).resolve().parents[2]
    for cand in (root / "target" / "release" / "rustkmer", root / "target" / "debug" / "rustkmer"):
        for ext in ("", ".exe"):
            p = cand.with_name(cand.name + ext)
            if p.is_file():
                return str(p)
    raise AssertionError("rustkmer CLI binary not found on PATH or target/release")


def _run_cli(*args: str, check: bool = True) -> subprocess.CompletedProcess:
    p = subprocess.run([_cli_exe(), *[str(a) for a in args]], capture_output=True, text=True)
    if check and p.returncode != 0:
        raise AssertionError(f"CLI failed rc={p.returncode} args={args}\nstdout={p.stdout}\nstderr={p.stderr}")
    return p


def _encode_kmer(seq: str) -> int:
    lut = {"A": 0, "C": 1, "G": 2, "T": 3}
    v = 0
    for ch in seq:
        v = (v << 2) | lut[ch]
    return v


def _revcomp(seq: str) -> str:
    comp = {"A": "T", "T": "A", "C": "G", "G": "C"}
    return "".join(comp[c] for c in reversed(seq))


def _decode_kmer(key: int, k: int) -> str:
    bases = ["A", "C", "G", "T"]
    out = ["A"] * k
    for i in range(k - 1, -1, -1):
        out[i] = bases[key & 3]
        key >>= 2
    return "".join(out)


def _fnv1a64(data: bytes) -> int:
    h = 0xCBF29CE484222325
    for b in data:
        h ^= b
        h = (h * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return h


def write_python_v3(path: pathlib.Path, pairs: list[tuple[int, int]], k: int, canonical: bool) -> None:
    """Clean-room RKDB v3 (codec=none) writer following docs/rkdb-v3-spec.md."""
    assert 1 <= k <= 64
    key_bytes = (2 * k + 7) // 8
    prefix_bits = min(2 * k, 14, max(k, 2))
    flags = 1 | (2 if canonical else 0)

    merged: dict[int, int] = {}
    for key, cnt in pairs:
        if cnt < 1:
            raise ValueError("counts must be >= 1")
        merged[key] = merged.get(key, 0) + cnt
    sorted_keys = sorted(merged)
    total_distinct = len(sorted_keys)
    total_obs = sum(merged.values())

    # Group into contiguous prefix-bit buckets.
    buckets: list[list[tuple[int, int]]] = []
    bucket_ids: list[int] = []
    for key in sorted_keys:
        bid = (key >> (2 * k - prefix_bits)) if 2 * k > prefix_bits else key
        if bucket_ids and bucket_ids[-1] == bid:
            buckets[-1].append((key, merged[key]))
        else:
            bucket_ids.append(bid)
            buckets.append([(key, merged[key])])

    def width_for(m: int) -> int:
        if m <= 0xFF:
            return 1
        if m <= 0xFFFF:
            return 2
        if m <= 0xFFFFFFFF:
            return 4
        return 8

    data = bytearray()
    entries: list[bytes] = []
    block_rels: list[int] = []
    tuple_blob = bytearray()
    max_rc = 0

    for bid, items in zip(bucket_ids, buckets):
        b_first_key = items[0][0]
        b_start_rel = len(data)
        rels_in_b: list[int] = []
        b_bytes_len = 0
        for off in range(0, len(items), 512):
            chunk = items[off : off + 512]
            cw = width_for(max(c for _, c in chunk))
            stride = key_bytes + cw
            block_bytes = 8 + len(chunk) * stride
            rels_in_b.append(b_bytes_len)
            block_rels.append(len(data) - b_start_rel)
            data.extend(struct.pack("<BBHI", cw, 0, len(chunk), block_bytes))
            for key, cnt in chunk:
                data.extend(key.to_bytes(key_bytes, "big"))
                data.extend(cnt.to_bytes(cw, "little"))
            b_bytes_len += block_bytes
        rc = len(items)
        max_rc = max(max_rc, rc)
        # Pack exactly: bucket_id u32, block_count u32, record_count u64, data_offset u64,
        # byte_len u64, first_key u128 LE (16B) = 48 bytes. data_offset patched after layout known.
        ent_wo_off = (
            struct.pack("<IIQ", bid, len(rels_in_b), rc)
            + struct.pack("<Q", 0)
            + struct.pack("<Q", b_bytes_len)
            + b_first_key.to_bytes(16, "little")
        )
        assert len(ent_wo_off) == 48
        entries.append((ent_wo_off, b_start_rel))
        tuple_blob.extend(struct.pack("<I", bid))
        tuple_blob.extend(b_first_key.to_bytes(16, "little"))
        tuple_blob.extend(struct.pack("<Q", rc))
        tuple_blob.extend(struct.pack("<I", len(rels_in_b)))

    split_hash = _fnv1a64(bytes(tuple_blob))
    bucket_count = len(buckets)
    skew = (max_rc / (total_distinct / bucket_count)) if bucket_count and total_distinct else 0.0
    empty_buckets = (1 << prefix_bits) - bucket_count

    tlvs: list[tuple[int, bytes]] = [
        (0x0001, struct.pack("<I", bucket_count)),
        (0x0002, struct.pack("<Q", split_hash)),
        (0x0003, struct.pack("<d", skew)),
        (0x0004, struct.pack("<Q", empty_buckets)),
        (0x0010, b"0.6.0"),
        (0x0011, b"python-oracle"),
        (0x0012, struct.pack("<H", k)),
        (0x0013, struct.pack("<B", 1 if canonical else 0)),
        (0x0014, b"both" if canonical else b"forward"),
        (0x0015, b"none"),
        (0x0018, b""),
    ]
    tlvs.sort(key=lambda x: x[0])
    tlv_body = b"".join(struct.pack("<HI", tag, len(val)) + val for tag, val in tlvs)
    meta_total_bytes = 12 + len(tlv_body)
    meta_bytes = b"RKMT" + struct.pack("<HHI", 1, len(tlvs), meta_total_bytes) + tlv_body

    meta_offset = 64
    data_offset = (meta_offset + len(meta_bytes) + 7) // 8 * 8
    index_offset = data_offset + len(data)

    total_blocks = len(block_rels)
    index_total_bytes = 16 + 48 * bucket_count + 4 * total_blocks
    file_size = index_offset + index_total_bytes

    dir_entries = bytearray()
    for ent_wo_off, b_start_rel in entries:
        # b_start_rel is relative to start of data section == absolute data_offset + b_start_rel
        e = (
            ent_wo_off[:16]
            + struct.pack("<Q", data_offset + b_start_rel)
            + ent_wo_off[24:]
        )
        assert len(e) == 48
        dir_entries.extend(e)

    dir_bytes = (
        b"RKIX"
        + struct.pack("<HHI", 1, 48, bucket_count)
        + struct.pack("<I", index_total_bytes)
        + bytes(dir_entries)
        + b"".join(struct.pack("<I", r) for r in block_rels)
    )
    assert len(dir_bytes) == index_total_bytes

    header = bytearray(64)
    header[0:4] = b"RKDB"
    struct.pack_into("<H", header, 4, 3)
    struct.pack_into("<H", header, 6, k)
    header[8] = flags
    header[9] = key_bytes
    header[10] = 0  # codec=none
    header[11] = prefix_bits
    struct.pack_into("<I", header, 12, 512)
    struct.pack_into("<Q", header, 16, data_offset)
    struct.pack_into("<Q", header, 24, index_offset)
    struct.pack_into("<Q", header, 32, meta_offset)
    struct.pack_into("<Q", header, 40, file_size)
    struct.pack_into("<Q", header, 48, total_distinct)
    struct.pack_into("<Q", header, 56, total_obs)

    blob = bytes(header) + meta_bytes + b"\x00" * (data_offset - meta_offset - len(meta_bytes)) + bytes(data) + dir_bytes
    assert len(blob) == file_size
    path.write_bytes(blob)


@pytest.fixture(scope="module")
def v3_fixtures(tmp_path_factory):
    d = tmp_path_factory.mktemp("p20b_v3_py")
    # Canonical k=11 FASTQ with diverse motifs.
    seqs = []
    st = 0x123456789ABCDEF
    for _ in range(600):
        st = (st * 6364136223846793005 + 1442695040888963407) & 0xFFFFFFFFFFFFFFFF
        s = ""
        for _ in range(11):
            st = (st * 6364136223846793005 + 1442695040888963407) & 0xFFFFFFFFFFFFFFFF
            s += "ACGT"[(st >> 62) & 3]
        seqs.append(s)
    seqs += ["ACGTTACGTAC"] * 40 + ["ACGTTAACGTA"] * 25
    fq = d / "sample.fq"
    with fq.open("w") as f:
        for i, s in enumerate(seqs):
            f.write(f"@r{i}\n{s}\n+\n{'I' * len(s)}\n")
    v2 = d / "sample_v2.rkdb"
    v3 = d / "sample_v3.rkdb"
    _run_cli("count", "-k", "11", "-i", fq, "-o", v2, "-C", "-q")
    _run_cli("count", "-k", "11", "-i", fq, "-o", v3, "-C", "-q", "--format-version", "3")

    # Non-canonical k=11 v3 via convert from v2 (non-canonical count).
    fq_nc = d / "nc.fq"
    with fq_nc.open("w") as f:
        for i, s in enumerate(seqs[:300]):
            f.write(f"@n{i}\n{s}\n+\n{'I' * len(s)}\n")
    v2_nc = d / "nc_v2.rkdb"
    v3_nc = d / "nc_v3.rkdb"
    _run_cli("count", "-k", "11", "-i", fq_nc, "-o", v2_nc, "-q")
    _run_cli("convert", "-i", v2_nc, "-o", v3_nc, "--format-version", "3")

    return {"dir": d, "v2": v2, "v3": v3, "v3_nc": v3_nc}


def _cli_dump_map(db_path: pathlib.Path) -> dict[str, int]:
    p = _run_cli("dump", db_path)
    out: dict[str, int] = {}
    for line in p.stdout.splitlines():
        if not line or line.startswith("#"):
            continue
        parts = line.split("\t")
        if len(parts) != 2:
            continue
        seq, cnt = parts[0].strip(), int(parts[1])
        if seq and all(c in "ACGT" for c in seq):
            out[seq] = cnt
    return out


@pytest.mark.parametrize("mode", ALL_MODES, ids=["Preload", "MemoryMapped", "Lazy"])
def test_pydatabase_v3_matches_cli_dump_and_modes_agree(v3_fixtures, mode):
    v3 = v3_fixtures["v3"]
    db = pyrustkmer.PyDatabase(v3, mode)
    oracle = _cli_dump_map(v3)
    assert len(oracle) > 100

    st = db.get_stats()
    assert st.kmer_size == 11
    assert st.total_kmers == len(oracle)
    assert st.unique_kmers == len(oracle)
    assert st.file_size == os.path.getsize(v3)
    assert st.is_sorted is True
    assert st.canonical is True
    assert db.total_kmers == len(oracle)
    assert db.canonical is True
    assert db.kmer_size == 11

    # Exact queries (including lowercase and reverse complement canonical fold).
    for seq, cnt in list(oracle.items())[:120]:
        r = db.query_exact(seq)
        assert isinstance(r.count, int)
        assert r.count == cnt and r.found is True and r.kmer == seq
        assert db.query_exact(seq.lower()).count == cnt
        assert db.exists(seq) is True
        rc = _revcomp(seq)
        assert db.query_exact(rc).count == cnt
    assert db.query_exact("AAAAAAAAAAA").found is False
    assert db.query_exact("AAAAAAAAAAA").count == 0

    # Batch query
    keys = list(oracle)[:40]
    qb = db.query_batch(keys)
    for k in keys:
        assert qb[k].count == oracle[k]

    # dump / get_all_kmers return DNA keys and exact counts with limit/offset.
    all_rows = db.get_all_kmers()
    assert len(all_rows) == len(oracle)
    dump_map = {r.kmer: r.count for r in all_rows}
    assert dump_map == oracle
    assert all(len(r.kmer) == 11 and set(r.kmer) <= set("ACGT") for r in all_rows)
    sliced = db.dump(limit=10, offset=5)
    assert [(r.kmer, r.count) for r in sliced] == [(r.kmer, r.count) for r in all_rows[5:15]]

    # Prefix and hybrid patterns.
    pfx_map = db.query_prefix("ACG").matches
    exp_pfx = {s: c for s, c in oracle.items() if s.startswith("ACG")}
    assert pfx_map == exp_pfx and len(pfx_map) == db.query_prefix("ACG").total_matches
    assert db.extract_by_prefix("ACG") == exp_pfx
    assert db.query_hybrid("AC{N5}ACGT") == {
        s: c for s, c in oracle.items() if len(s) == 11 and s.startswith("AC") and s.endswith("ACGT")
    }

    # load_mode preserved and force_lazy_mode no-op.
    assert db.load_mode == mode
    db.force_lazy_mode()
    assert db.load_mode == mode
    assert db.query_exact(keys[0]).count == oracle[keys[0]]

    # Non-canonical v3
    v3_nc = v3_fixtures["v3_nc"]
    db_nc = pyrustkmer.PyDatabase(v3_nc, mode)
    nc_oracle = _cli_dump_map(v3_nc)
    assert db_nc.canonical is False
    for s in list(nc_oracle)[:30]:
        assert db_nc.query_exact(s).count == nc_oracle[s]
    assert db_nc.dump(limit=None, offset=0) != []


def test_pydatabase_v3_u64_5e9_and_merge_5e9_all_modes(tmp_path):
    # 5_000_000_000 > u32::MAX (4_294_967_295) — proves exact u64 all the way to Python int.
    seq = "ACGTTGCATCA"  # k=11
    key = _encode_kmer(seq)
    big_v3 = tmp_path / "big_u64_v3.rkdb"
    write_python_v3(big_v3, [(key, 5_000_000_000), (_encode_kmer("TTTTTTTTTTT"), 4_294_967_296)], 11, False)
    info = _run_cli("info", big_v3, "--format", "json")
    ij = json.loads(info.stdout)
    assert ij["total_distinct"] == 2
    assert ij["total_observations"] == 5_000_000_000 + 4_294_967_296

    for mode in ALL_MODES:
        db = pyrustkmer.PyDatabase(big_v3, mode)
        assert db.query_exact(seq).count == 5_000_000_000
        assert isinstance(db.query_exact(seq).count, int)
        assert db.query_exact("TTTTTTTTTTT").count == 4_294_967_296
        dmap = {r.kmer: r.count for r in db.get_all_kmers()}
        assert dmap[seq] == 5_000_000_000 and dmap["TTTTTTTTTTT"] == 4_294_967_296

    # Two DBs with 2.5e9 each -> merge --format-version 3 -> 5_000_000_000 exact read back via PyDatabase.
    a = tmp_path / "a25.rkdb"
    b = tmp_path / "b25.rkdb"
    write_python_v3(a, [(key, 2_500_000_000)], 11, False)
    write_python_v3(b, [(key, 2_500_000_000)], 11, False)
    for idx, extra in enumerate([[], ["--merge-mode", "memory"], ["--use-prefix-cache"]]):
        m_out = tmp_path / f"m25_{idx}.rkdb"
        _run_cli("merge", "-i", a, "-i", b, "-o", m_out, "--format-version", "3", "--quiet", *extra)
        for mode in ALL_MODES:
            db = pyrustkmer.PyDatabase(m_out, mode)
            assert db.query_exact(seq).count == 5_000_000_000
        q = _run_cli("query", m_out, seq)
        assert q.stdout.strip().endswith("5000000000") or "5000000000" in q.stdout


def test_pydatabase_v3_k33_above_u64_keys(tmp_path):
    # k=33: encoded keys exceed 64 bits (first base C/G/T puts 2-bit group in bits 62..65).
    s1 = "G" + "ACGT" * 8  # len 33, starts with G -> key > 2^64
    s2 = "T" + "TGCA" * 8  # len 33, starts with T -> high bits
    assert len(s1) == 33 and len(s2) == 33
    k1 = _encode_kmer(s1)
    k2 = _encode_kmer(s2)
    assert k1 > (1 << 64) and k2 > (1 << 64)
    canon1 = s1 if s1 <= _revcomp(s1) else _revcomp(s1)
    canon2 = s2 if s2 <= _revcomp(s2) else _revcomp(s2)
    ck1 = _encode_kmer(canon1)
    ck2 = _encode_kmer(canon2)
    p = tmp_path / "k33_v3.rkdb"
    write_python_v3(p, [(ck1, 5_000_000_000), (ck2, 99)], 33, True)

    # Also cross-check CLI dump and point query agree on the Python-written v3.
    cli_d = _cli_dump_map(p)
    assert cli_d[canon1] == 5_000_000_000 and cli_d[canon2] == 99

    for mode in ALL_MODES:
        db = pyrustkmer.PyDatabase(p, mode)
        assert db.kmer_size == 33 and db.canonical is True
        assert db.query_exact(canon1).count == 5_000_000_000
        assert db.query_exact(s1).count == 5_000_000_000  # canonical strand fold
        assert db.query_exact(canon2).count == 99
        assert len(db.get_all_kmers()) == 2


def test_pyprefix_and_pyfuzzy_on_v3_match_v2(v3_fixtures):
    v2 = str(v3_fixtures["v2"])
    v3 = str(v3_fixtures["v3"])

    q2 = pyrustkmer.PyPrefixQuery(v2)
    q3 = pyrustkmer.PyPrefixQuery(v3)
    for pfx in ["AC", "ACG", "ACGT", "T"]:
        assert q3.query_prefix(pfx) == q2.query_prefix(pfx)
    assert q3.query_hybrid("AC{N5}ACGT") == q2.query_hybrid("AC{N5}ACGT")

    fq2 = pyrustkmer.PyFuzzyQuery(v2)
    fq3 = pyrustkmer.PyFuzzyQuery(v3)
    fq3_path = pyrustkmer.PyFuzzyQuery(pathlib.Path(v3))
    assert fq3_path.query_fuzzy("ACGTTACGTAC", 1).total_count > 0
    for pattern, m in [("ACGTTACGTAC", 0), ("ACGTTACGTAC", 1), ("ACGTTACGTAC", 2)]:
        r2 = fq2.query_fuzzy(pattern, m)
        r3 = fq3.query_fuzzy(pattern, m)
        assert r3.total_matches == r2.total_matches
        assert r3.total_count == r2.total_count
        map3 = {x.kmer: (x.count, x.distance) for x in r3.matches}
        map2 = {x.kmer: (x.count, x.distance) for x in r2.matches}
        assert map3 == map2
        # PyFuzzyQuery constructed directly from PyDatabase object also works on v3.
        db3 = pyrustkmer.PyDatabase(v3, LM.MemoryMapped)
        fq_from_db = pyrustkmer.PyFuzzyQuery(db3)
        assert fq_from_db.query_fuzzy(pattern, m).total_count == r2.total_count



def test_pydatabase_v3_rejects_corrupt_truncated_and_archive(v3_fixtures, tmp_path):
    v3 = v3_fixtures["v3"]
    raw = v3.read_bytes()
    trunc = tmp_path / "trunc_v3.rkdb"
    trunc.write_bytes(raw[: len(raw) // 2])
    for mode in ALL_MODES:
        with pytest.raises(Exception):
            pyrustkmer.PyDatabase(trunc, mode)

    # Corrupt count_width byte in first block header -> open must reject.
    bad_cw = bytearray(raw)
    data_off = struct.unpack_from("<Q", bad_cw, 16)[0]
    bad_cw[data_off] = 3  # invalid count_width
    bad_file = tmp_path / "bad_cw_v3.rkdb"
    bad_file.write_bytes(bytes(bad_cw))
    for mode in ALL_MODES:
        with pytest.raises(ValueError):
            pyrustkmer.PyDatabase(bad_file, mode)

    # Compressed archive cannot be mmap random-access opened: clean error mentioning convert --decompress.
    arch = tmp_path / "archive.rkdb.gz"
    _run_cli("convert", "-i", v3, "-o", arch, "--compress")
    for mode in ALL_MODES:
        with pytest.raises(ValueError) as ei:
            pyrustkmer.PyDatabase(arch, mode)
        assert "convert --decompress" in str(ei.value)
