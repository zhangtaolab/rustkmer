"""Phase 17 Python contract, compatibility-snapshot and coverage tests.

All tests are deterministic, self-contained and never skip. The known fixture DB
contains exactly three 5-mers: AACTG=7, AACTT=5, CGTTA=3 (non-canonical, sorted).
"""

import csv
import gc
import importlib.metadata
import io
import json
import os
from pathlib import Path
import sys
import warnings

import pytest
import pyrustkmer

MODES = [
    pyrustkmer.LoadMode.Preload,
    pyrustkmer.LoadMode.MemoryMapped,
    pyrustkmer.LoadMode.Lazy,
]
ALL_MODE_NAMES = ["Preload", "MemoryMapped", "Lazy"]


@pytest.fixture(scope="module")
def known_db_path(tmp_path_factory):
    d = tmp_path_factory.mktemp("known_p17")
    c = pyrustkmer.PyCounter(5, False)
    for kmer, cnt in (("AACTG", 7), ("AACTT", 5), ("CGTTA", 3)):
        for _ in range(cnt):
            c.add_kmer(kmer)
    p = d / "known_k5.rkdb"
    c.save_database(str(p))
    return str(p)


@pytest.fixture(scope="module")
def canonical_k5_path(tmp_path_factory):
    d = tmp_path_factory.mktemp("canon_p17")
    c = pyrustkmer.PyCounter(5, True)
    # AACTG and its reverse complement CAGTT fold to the same canonical key.
    for _ in range(7):
        c.add_kmer("AACTG")
    for _ in range(3):
        c.add_kmer("CAGTT")
    for _ in range(4):
        c.add_kmer("GGGGG")
    p = d / "canon_k5.rkdb"
    c.save_database(str(p))
    return str(p)


def test_import_location_version_and_clean_public_surface(known_db_path):
    so_path = Path(pyrustkmer.__file__).resolve()
    prefix_norm = os.path.normcase(str(Path(sys.prefix).resolve()))
    assert os.path.normcase(str(so_path)).startswith(prefix_norm + os.sep), (
        f"pyrustkmer imported from outside venv ({sys.prefix}): {so_path}"
    )
    if so_path.name == "__init__.py":
        natives = list(so_path.parent.glob("*.so")) + list(so_path.parent.glob("*.pyd"))
        assert natives, f"No native extension binary inside package dir {so_path.parent}"
        assert os.path.normcase(str(natives[0].resolve())).startswith(prefix_norm + os.sep)
    dist_version = importlib.metadata.version("pyrustkmer")
    assert pyrustkmer.__version__ == dist_version

    db_public = set(dir(pyrustkmer.PyDatabase))
    assert "test_method" not in db_public
    assert not [n for n in db_public if n.endswith("_impl")]
    for cls in (pyrustkmer.PyFuzzyQuery, pyrustkmer.PyPrefixQuery, pyrustkmer.PyExtendedPrefixQuery):
        assert not [n for n in dir(cls) if n.endswith("_impl")]

    required = {
        "query_exact", "query_exact_batch", "query_prefix", "dump", "get_all_kmers",
        "get_stats", "query_fuzzy", "fuzzy_query", "force_lazy_mode", "query",
        "query_batch", "export_to_file", "export_to_json", "export_to_csv", "export_all_kmers",
        "merge", "exists", "get_memory_usage", "database_info", "query_hybrid",
    }
    assert required.issubset(db_public)

    lm = pyrustkmer.LoadMode
    assert lm.MemoryMapped is not None
    assert not hasattr(lm, "Memory")
    for m in (lm.Preload, lm.MemoryMapped, lm.Lazy):
        assert str(m)  # enum repr/str works


@pytest.mark.parametrize("mode", MODES)
def test_all_modes_unified_exact_batch_prefix_dump_and_stats(known_db_path, mode):
    db = pyrustkmer.PyDatabase(known_db_path, mode)
    expected_map = {"AACTG": 7, "AACTT": 5, "CGTTA": 3}

    assert db.kmer_size == 5
    assert db.path == known_db_path
    assert db.load_mode == mode
    assert db.is_loaded is True
    assert db.total_kmers == 3
    assert db.unique_kmers == 3
    assert db.canonical is False
    assert "PyDatabase" in repr(db)

    r = db.query_exact("AACTG")
    assert (r.kmer, r.count, r.found) == ("AACTG", 7, True)
    assert db.query_exact("aactg").count == 7
    assert db.query("AACTG").count == 7
    missing = db.query_exact("CCCCC")
    assert (missing.kmer, missing.count, missing.found) == ("CCCCC", 0, False)

    with pytest.raises(ValueError):
        db.query_exact("ACGT")
    with pytest.raises(ValueError):
        db.query_exact("AACNG")
    with pytest.raises(TypeError):
        db.query(["AACTG", "CCCCC"])

    qb = db.query_batch(["AACTG", "CCCCC"])
    assert set(qb) == {"AACTG", "CCCCC"}
    assert qb["AACTG"].count == 7 and qb["CCCCC"].count == 0
    qb2 = db.query_exact_batch(["CGTTA"])
    assert qb2["CGTTA"].count == 3
    assert db.exists("AACTG") is True
    assert db.exists("CCCCC") is False

    # Prefix: int counts and exact dict.
    pr = db.query_prefix("AA")
    assert pr.matches == {"AACTG": 7, "AACTT": 5}
    assert all(isinstance(v, int) for v in pr.matches.values())
    assert pr.total_matches == 2
    assert isinstance(pr.is_sorted, bool)
    assert pr.start_index <= pr.end_index
    assert pr.block_size >= 0
    assert pr.query_time_ms >= 0
    assert "PyPrefixQueryResult" in repr(pr)

    pj = json.loads(pr.to_json())
    assert pj["total_matches"] == 2 and len(pj["matches"]) == 2
    assert all(isinstance(row[1], int) for row in pj["matches"])
    assert "kmer,count" in pr.to_csv()
    assert "kmer\tcount" in pr.to_tsv()
    assert "Total matches: 2" in pr.to_table()
    assert db.query_prefix("").matches == {}
    assert db.query_prefix("").total_matches == 0
    assert db.query_prefix_optimized("AA").total_matches == 2
    pb = db.query_prefix_batch(["AA", "CG", "TT"])
    assert len(pb) == 3 and pb[0].total_matches == 2 and pb[2].total_matches == 0

    # Pattern / hybrid queries on unified reader.
    hm = db.query_hybrid("AACT{N}")
    assert hm == {"AACTG": 7, "AACTT": 5}
    assert all(isinstance(v, int) for v in hm.values())
    hb = db.query_hybrid_batch(["AACT{N}", "CGTT{N}"])
    assert len(hb) == 2 and hb[0] == {"AACTG": 7, "AACTT": 5} and hb[1] == {"CGTTA": 3}
    assert db.extract_by_prefix("AA") == {"AACTG": 7, "AACTT": 5}
    assert db.extract_by_pattern("CGTT{N}") == {"CGTTA": 3}
    assert "prefix" in db.parse_pattern("AACT{N}")
    assert "prefix" in db.parse_pattern_string("AACT{N}")

    # Dump returns DNA keys with exact counts and limit/offset pagination.
    dumped = db.dump()
    assert isinstance(dumped, list) and len(dumped) == 3
    assert {x.kmer: x.count for x in dumped} == expected_map
    for x in dumped:
        assert isinstance(x.kmer, str) and all(ch in "ACGT" for ch in x.kmer)
        assert x.found == (x.count > 0)
    assert [x.kmer for x in db.dump(None, 0)] == [x.kmer for x in dumped]
    assert [x.kmer for x in db.dump(2, 1)] == [x.kmer for x in dumped[1:3]]
    assert db.dump(0) == []
    assert db.dump(None, 999) == []
    all_k = db.get_all_kmers()
    assert {x.kmer: x.count for x in all_k} == expected_map
    assert len(db.get_all_kmers(2, 1)) == 2
    ea = db.export_all_kmers(2, 0)
    assert len(ea) == 2

    # Stats: real file byte size (never 0).
    stats = db.get_stats()
    assert stats.file_size == os.path.getsize(known_db_path)
    assert stats.file_size > 42
    assert stats.kmer_size == 5 and stats.total_kmers == 3 and stats.unique_kmers == 3
    assert isinstance(stats.is_sorted, bool) and stats.canonical is False
    sj = json.loads(stats.to_json())
    assert sj["file_size"] == stats.file_size
    assert "file_size" in stats.to_csv() and "file_size" in stats.to_tsv()
    assert "file_size" in repr(stats)

    mem = db.get_memory_usage()
    assert mem["file_size"] == str(os.path.getsize(known_db_path))
    assert set(mem) >= {"mode", "preloaded_map", "file_size"}
    assert db.database_info()["total_kmers"] == "3"


@pytest.mark.parametrize("mode", MODES)
def test_all_modes_unified_fuzzy_and_force_lazy_noop(known_db_path, mode):
    db = pyrustkmer.PyDatabase(known_db_path, mode)
    before_mode = db.load_mode

    exact = db.query_fuzzy("AACTG", 0)
    assert exact.query_kmer == "AACTG"
    assert exact.total_matches == 1
    assert exact.total_count == 7
    assert exact.mutation_tolerance == 0
    assert exact.has_position_mutations is False
    assert exact.exact_match is not None
    assert exact.exact_match.kmer == "AACTG"
    assert exact.exact_match.sequence == exact.exact_match.kmer
    assert exact.exact_match.distance == 0 and exact.exact_match.hamming_distance == 0
    assert exact.exact_match.match_type == "exact"
    assert exact.exact_match.effective_mutations == 0
    assert exact.exact_match.mutation_positions == []
    assert "PyFuzzyMatch" in repr(exact.exact_match)

    one = db.query_fuzzy("AACTG", 1)
    assert one.total_matches == 2
    assert one.total_count == 12
    assert {m.kmer: m.count for m in one.matches} == {"AACTG": 7, "AACTT": 5}
    assert all(m.distance is not None for m in one.matches)
    non_exact = [m for m in one.matches if m.kmer == "AACTT"][0]
    assert non_exact.match_type == "substitution"
    assert non_exact.distance == 1 and non_exact.effective_mutations == 1
    assert non_exact.mutation_positions == [4]
    assert one.get_matches_by_distance(1)[0].kmer == "AACTT"
    top = one.get_top_matches(1)
    assert len(top) == 1 and top[0].kmer == "AACTG"
    fj = json.loads(one.to_json())
    assert fj["total_matches"] == 2 and fj["total_count"] == 12
    assert "kmer,count" in one.to_csv() and "kmer\tcount" in one.to_tsv()
    assert "PyFuzzyResult" in repr(one)
    assert db.fuzzy_query("AACTG", 1).total_count == 12

    with pytest.raises(ValueError):
        db.query_fuzzy("AAA", 1)
    with pytest.raises(ValueError):
        db.query_fuzzy("AAAXX", 1)

    # force_lazy_mode is a deprecated no-op with stderr-visible warning and no state change.
    with warnings.catch_warnings(record=True) as caught:
        warnings.simplefilter("always")
        ret = db.force_lazy_mode()
    assert ret is None
    assert any("force_lazy_mode" in str(w.message) for w in caught)
    assert db.load_mode == before_mode
    still = db.query_exact("AACTG")
    assert still.count == 7 and still.found is True
    assert db.query_prefix("AA").matches == {"AACTG": 7, "AACTT": 5}


@pytest.mark.parametrize("mode", MODES)
def test_default_load_mode_pathlike_and_pyfuzzyquery_sources(known_db_path, mode):
    # Default load_mode=Preload without second argument, plus pathlib.Path input.
    db_default = pyrustkmer.PyDatabase(Path(known_db_path))
    assert db_default.load_mode == pyrustkmer.LoadMode.Preload
    assert db_default.query_exact("AACTG").count == 7

    db = pyrustkmer.PyDatabase(known_db_path, mode)
    fq_from_db = pyrustkmer.PyFuzzyQuery(db)
    assert fq_from_db.kmer_size == 5
    r1 = fq_from_db.query_fuzzy("AACTG", 1)
    assert r1.total_matches == 2 and r1.total_count == 12 and len(r1.matches) == 2
    assert fq_from_db.fuzzy_query("AACTG", 1).total_matches == 2

    fq_from_str = pyrustkmer.PyFuzzyQuery(known_db_path)
    fq_from_path = pyrustkmer.PyFuzzyQuery(Path(known_db_path))
    for fq in (fq_from_str, fq_from_path):
        assert fq.kmer_size == 5
        assert fq.query_fuzzy("AACTG", 1).total_matches == 2
        assert fq.fuzzy_query("AACTG", 0).total_matches == 1
        pm = fq.fuzzy_query_with_position_mutations("AACTG", 1, "4:1", None)
        assert pm.query_kmer == "AACTG"
        pm2 = fq.query_fuzzy_position("AACTG", 1, "4:1", 1)
        assert pm2.total_matches == pm.total_matches and len(pm2.matches) <= 1
        assert "PyFuzzyQuery" in repr(fq)
        with pytest.raises(ValueError):
            fq.query_fuzzy("AACTGA", 1)
        with pytest.raises(ValueError):
            fq.query_fuzzy("AAAXX", 1)
        with pytest.raises(ValueError):
            fq.fuzzy_query_with_position_mutations("AACTG", 1, "badconfig", None)

    with pytest.raises(TypeError):
        pyrustkmer.PyFuzzyQuery(12345)


@pytest.mark.parametrize("mode", MODES)
def test_canonical_database_fold_and_non_double_count(canonical_k5_path, mode):
    db = pyrustkmer.PyDatabase(canonical_k5_path, mode)
    assert db.canonical is True
    assert db.query_exact("AACTG").count == 10
    assert db.query_exact("CAGTT").count == 10  # canonicalizes query
    keys = {x.kmer: x.count for x in db.dump()}
    assert keys == {"AACTG": 10, "CCCCC": 4}
    assert db.query_exact("GGGGG").count == 4  # reverse-complement query canonicalizes to CCCCC
    fuzzy = db.query_fuzzy("AACTG", 1)
    kmers = [m.kmer for m in fuzzy.matches]
    assert len(kmers) == len(set(kmers)), "canonical fuzzy keys must be deduplicated"
    assert fuzzy.total_matches == len(set(kmers))
    assert fuzzy.total_count == sum(m.count for m in fuzzy.matches)


@pytest.mark.parametrize("mode_name", ALL_MODE_NAMES)
def test_unsorted_database_prefix_and_exact_consistency(tmp_path, mode_name):
    # Build a 4-entry database via PyCounter then permute records and clear sorted flag.
    c = pyrustkmer.PyCounter(5, False)
    for kmer, cnt in (("AACTG", 7), ("AACTT", 5), ("CGTTA", 3), ("TTTTT", 2)):
        for _ in range(cnt):
            c.add_kmer(kmer)
    p = tmp_path / "base.rkdb"
    c.save_database(str(p))
    raw = bytearray(p.read_bytes())
    total = int.from_bytes(raw[10:18], "little")
    assert total == 4
    header = bytearray(raw[:42])
    header[18] &= ~1  # clear sorted flag
    recs = [bytes(raw[42 + i * 20 : 42 + (i + 1) * 20]) for i in range(total)]
    shuffled = [recs[2], recs[0], recs[3], recs[1]]
    up = tmp_path / "unsorted.rkdb"
    up.write_bytes(bytes(header) + b"".join(shuffled))

    mode = getattr(pyrustkmer.LoadMode, mode_name)
    db = pyrustkmer.PyDatabase(str(up), mode)
    assert db.query_exact("AACTG").count == 7
    assert db.query_exact("TTTTT").count == 2
    assert db.query_prefix("AA").matches == {"AACTG": 7, "AACTT": 5}
    assert {x.kmer: x.count for x in db.dump()} == {
        "AACTG": 7, "AACTT": 5, "CGTTA": 3, "TTTTT": 2,
    }
    assert db.query_fuzzy("AACTG", 1).total_matches == 2


def test_corrupt_files_raise_clean_python_exceptions(tmp_path, known_db_path):
    with pytest.raises(FileNotFoundError):
        pyrustkmer.PyDatabase(tmp_path / "missing.rkdb")
    with pytest.raises(Exception):
        pyrustkmer.PyPrefixQuery(tmp_path / "missing.rkdb")
    with pytest.raises(Exception):
        pyrustkmer.PyExtendedPrefixQuery(tmp_path / "missing.rkdb")
    with pytest.raises(Exception):
        pyrustkmer.PyFuzzyQuery(str(tmp_path / "missing.rkdb"))

    orig = Path(known_db_path).read_bytes()

    bad_magic = bytearray(orig)
    bad_magic[0:4] = b"XXXX"
    bm = tmp_path / "bad_magic.rkdb"
    bm.write_bytes(bytes(bad_magic))

    bad_off = bytearray(orig)
    bad_off[26:34] = (1_000_042).to_bytes(8, "little")
    bo = tmp_path / "bad_off.rkdb"
    bo.write_bytes(bytes(bad_off))

    trunc = tmp_path / "trunc.rkdb"
    trunc.write_bytes(orig[:-20])

    extra = tmp_path / "extra.rkdb"
    extra.write_bytes(orig + b"\x00\x00")

    huge = bytearray(orig)
    huge[10:18] = (2**63).to_bytes(8, "little")
    hp = tmp_path / "huge.rkdb"
    hp.write_bytes(bytes(huge))

    for bad in (bm, bo, trunc, extra, hp):
        for mode in MODES:
            with pytest.raises(ValueError):
                pyrustkmer.PyDatabase(str(bad), mode)
        with pytest.raises(Exception):
            pyrustkmer.PyPrefixQuery(str(bad))
        with pytest.raises(Exception):
            pyrustkmer.PyFuzzyQuery(str(bad))


def test_empty_database_all_modes(empty_db_path, tmp_path):
    for mode in MODES:
        db = pyrustkmer.PyDatabase(empty_db_path, mode)
        assert db.total_kmers == 0
        assert db.query_exact("AAAAAAA").count == 0 and db.query_exact("AAAAAAA").found is False
        assert db.query_prefix("AA").matches == {} and db.query_prefix("AA").total_matches == 0
        assert db.dump() == []
        assert db.get_all_kmers() == []
        assert db.query_fuzzy("AAAAAAA", 1).total_matches == 0
        assert db.query_fuzzy("AAAAAAA", 1).total_count == 0
        assert db.get_stats().file_size == os.path.getsize(empty_db_path) == 42
        out_tsv = tmp_path / f"empty_{mode}.tsv"
        assert db.export_to_file(str(out_tsv)) == 0
        assert out_tsv.read_text() == ""
        out_js = tmp_path / f"empty_{mode}.json"
        assert db.export_to_json(str(out_js)) == 0
        assert json.loads(out_js.read_text()) == []
        out_csv = tmp_path / f"empty_{mode}.csv"
        assert db.export_to_csv(str(out_csv)) == 0
        rows = list(csv.DictReader(io.StringIO(out_csv.read_text())))
        assert rows == []


def test_handles_survive_source_replace_and_gc(known_db_path, tmp_path):
    copy_path = tmp_path / "copy.rkdb"
    copy_path.write_bytes(Path(known_db_path).read_bytes())
    handles = [pyrustkmer.PyDatabase(str(copy_path), m) for m in MODES]
    del handles
    # Reopen fresh handles and exercise GC pressure.
    keep = [pyrustkmer.PyDatabase(str(copy_path), m) for m in MODES]
    tmp_handle = pyrustkmer.PyDatabase(str(copy_path))
    del tmp_handle
    gc.collect()
    if os.name == "posix":
        # Atomic replacement of path must not invalidate existing open mmap inodes.
        replacement = tmp_path / "replacement.rkdb"
        c = pyrustkmer.PyCounter(5, False)
        for _ in range(2):
            c.add_kmer("CCCCC")
        c.save_database(str(replacement))
        os.replace(replacement, copy_path)
    for h in keep:
        assert h.query_exact("AACTG").count == 7
        assert {x.kmer: x.count for x in h.dump()} == {"AACTG": 7, "AACTT": 5, "CGTTA": 3}


def test_py_prefix_query_full_surface(known_db_path, tmp_path):
    for src in (Path(known_db_path), known_db_path):
        q = pyrustkmer.PyPrefixQuery(src)
        assert q.is_loaded() is True
        assert q.kmer_size() == 5
        assert q.database_info()["kmer_size"] == "5"
        assert "PyPrefixQuery(" in repr(q)
        m1 = q.query_prefix("AA")
        assert m1 == {"AACTG": 7, "AACTT": 5} and all(isinstance(v, int) for v in m1.values())
        assert q.query_prefix("") == {}
        hm = q.query_hybrid("AACT{N}")
        assert hm == {"AACTG": 7, "AACTT": 5}
        with pytest.raises(ValueError):
            q.query_hybrid("")
        assert "prefix" in q.parse_pattern("AACT{N}")
    with pytest.raises(Exception):
        pyrustkmer.PyPrefixQuery(tmp_path / "nonexistent_k5.rkdb")


def test_py_extended_prefix_query_full_surface(known_db_path, tmp_path):
    with pytest.raises(Exception):
        pyrustkmer.PyExtendedPrefixQuery(tmp_path / "nonexistent_k5.rkdb")
    ext = pyrustkmer.PyExtendedPrefixQuery(Path(known_db_path))
    assert "PyExtendedPrefixQuery" in repr(ext)
    results_objs = [
        ext.query_with_metrics("AA"),
        ext.query_hybrid_with_metrics("AACT{N}"),
        ext.query_with_metrics_string("AA"),
        ext.query_prefix_metrics("AA"),
        ext.query_hybrid_metrics("AACT{N}"),
        ext.query_prefix_metrics_string("AA"),
    ]
    for m in results_objs:
        assert m.total_matches == len(m.results) == 2
        assert all(isinstance(v, int) for v in m.results.values())
        assert m.execution_time_ms >= 0
        assert 0 <= m.start_index <= m.end_index
        assert m.block_size >= 0
        assert "PyPrefixQueryMetrics" in repr(m)

    b1 = ext.batch_query(["AA", "CG", "TT"])
    assert set(b1) == {"AA", "CG", "TT"} and b1["AA"].total_matches == 2 and b1["TT"].total_matches == 0
    b2 = ext.query_prefix_batch_metrics(["AA", "CG"])
    assert len(b2) == 2 and b2["CG"].results == {"CGTTA": 3}


def test_formatter_and_rustkmer_error_types():
    fmt = pyrustkmer.PyFormatter(True, "json")
    assert fmt.canonical is True
    assert fmt.format_kmer("acgt") == "ACGT"
    assert fmt.format_count(42) == '{"count": 42}'
    fmt.canonical = False
    assert fmt.canonical is False
    assert fmt.format_kmer("acgt") == "acgt"
    fmt.format_style = "verbose"
    assert fmt.format_style == "verbose"
    assert fmt.format_count(5) == "K-mer count: 5"
    fmt.format_style = "compact"
    assert fmt.format_style == "compact"
    assert fmt.format_count(5) == "5"

    err = pyrustkmer.RustKmerError("boom", "TestError")
    assert str(err) == "TestError: boom"
    assert repr(err) == "RustKmerError('TestError', 'boom')"
    assert err.message == "boom" and err.error_type == "TestError"


def test_export_methods_and_callbacks_full(known_db_path, tmp_path):
    db = pyrustkmer.PyDatabase(known_db_path, pyrustkmer.LoadMode.MemoryMapped)
    expected = {"AACTG": 7, "AACTT": 5, "CGTTA": 3}

    tsv = tmp_path / "exp.tsv"
    seen = []
    n = db.export_to_file(str(tsv), progress_callback=lambda c, t: seen.append((c, t)))
    assert n == 3 and seen[-1] == (3, 3)
    parsed = dict(line.split("\t") for line in tsv.read_text().strip().splitlines())
    assert {k: int(v) for k, v in parsed.items()} == expected

    js = tmp_path / "exp.json"
    seen_j = []
    nj = db.export_to_json(Path(js), limit=2, offset=1, progress_callback=lambda c, t: seen_j.append(c))
    assert nj == 2 and seen_j == [1, 2]
    arr = json.loads(js.read_text())
    assert len(arr) == 2 and all(isinstance(x["count"], int) for x in arr)

    cs = tmp_path / "exp.csv"
    assert db.export_to_csv(cs) == 3
    rows = list(csv.DictReader(io.StringIO(cs.read_text())))
    assert {r["kmer"]: int(r["count"]) for r in rows} == expected
