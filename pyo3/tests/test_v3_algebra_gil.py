"""Tests for P23-3 PyO3 features:
- PyCounter.save_database(format_version=3) writing native v3 RKDB files
- Native PyO3 algebra / filter_expr / algebra_similarity functions (in-process, no CLI)
- Deterministic GIL-release verification for database / fuzzy / prefix / algebra calls

All tests are pure PyO3 tests with zero skips (matching CI pyo3-pytest contract).
"""

import struct
import sys
import threading
import time

import pytest

import pyrustkmer


K = 21


def _kmer(seq: str) -> str:
    """Return a deterministic k=21 ACGT sequence from a short seed string."""
    alphabet = "ACGT"
    val = 0
    for ch in seq:
        val = (val * 131 + ord(ch)) & 0xFFFFFFFF
    out = []
    for _ in range(K):
        out.append(alphabet[val & 3])
        val = (val >> 2) ^ (val * 2654435761 & 0xFFFFFFFF)
        val &= 0xFFFFFFFF
    return "".join(out)


def _build_counter(pairs):
    c = pyrustkmer.PyCounter(K, canonical=False, threads=2)
    for kmer, cnt in pairs.items():
        for _ in range(cnt):
            c.add_kmer(kmer)
    return c


def _read_all_pairs(db):
    total = db.unique_kmers
    items = db.dump(limit=total, offset=0)
    assert len(items) == total
    return {it.kmer: it.count for it in items}


def _assert_releases_gil(callable_obj, min_window_s=0.05):
    """Assert that Python bytecode advances in another thread while the Rust call runs.

    Pure-Python busy loop executes bytecode only while holding the GIL. If the
    Rust call never releases the GIL, the background thread's counter stays
    strictly equal to `before` until the Rust call returns.
    """
    prev_interval = sys.getswitchinterval()
    sys.setswitchinterval(0.0002)
    box = [0]
    stop = threading.Event()
    ready = threading.Event()

    def worker():
        ready.set()
        while not stop.is_set():
            box[0] += 1

    t = threading.Thread(target=worker, daemon=True)
    t.start()
    try:
        ready.wait(timeout=5.0)
        # Let the worker enter its busy loop.
        time.sleep(0.01)
        before = box[0]
        deadline = time.monotonic() + min_window_s
        while time.monotonic() < deadline:
            callable_obj()
        after = box[0]
        stop.set()
        t.join(timeout=5.0)
        assert after > before, (
            "background Python thread made zero progress: GIL was held for the entire Rust workload"
        )
    finally:
        stop.set()
        sys.setswitchinterval(prev_interval)


class TestSaveDatabaseV3:
    def test_default_and_explicit_v2_unchanged_and_v3_readable(self, tmp_path):
        pairs = {_kmer(f"k{i}"): (i % 7) + 1 for i in range(50)}
        c = _build_counter(pairs)

        p_default = tmp_path / "default.rkdb"
        p_v2 = tmp_path / "explicit_v2.rkdb"
        p_v3 = tmp_path / "v3.rkdb"
        c.save_database(str(p_default))
        c.save_database(str(p_v2), format_version=2)
        c.save_database(str(p_v3), format_version=3)

        assert p_default.read_bytes() == p_v2.read_bytes()
        assert struct.unpack("<H", p_default.read_bytes()[4:6])[0] == 2
        assert struct.unpack("<H", p_v3.read_bytes()[4:6])[0] == 3

        for mode in (pyrustkmer.LoadMode.Preload, pyrustkmer.LoadMode.MemoryMapped, pyrustkmer.LoadMode.Lazy):
            db = pyrustkmer.PyDatabase(str(p_v3), load_mode=mode)
            got = _read_all_pairs(db)
            assert got == pairs
            for kmer, cnt in list(pairs.items())[:10]:
                assert db.query_exact(kmer).count == cnt

    def test_v3_save_replaces_atomically_and_rejects_bad_version(self, tmp_path):
        c1 = _build_counter({_kmer("a"): 2})
        c2 = _build_counter({_kmer("b"): 5, _kmer("c"): 7})
        p = tmp_path / "target_v3.rkdb"
        c1.save_database(str(p), format_version=3)
        c2.save_database(str(p), format_version=3)
        db = pyrustkmer.PyDatabase(str(p))
        assert _read_all_pairs(db) == {_kmer("b"): 5, _kmer("c"): 7}
        # PyDatabase.merge supports v3 inputs (default v2 output or explicit format_version=3).
        m_v2 = tmp_path / "merged_v2.rkdb"
        m_v3 = tmp_path / "merged_v3.rkdb"
        pyrustkmer.PyDatabase.merge([str(p), str(p)], str(m_v2))
        pyrustkmer.PyDatabase.merge([str(p), str(p)], str(m_v3), format_version=3)
        assert _read_all_pairs(pyrustkmer.PyDatabase(str(m_v2))) == {_kmer("b"): 10, _kmer("c"): 14}
        assert _read_all_pairs(pyrustkmer.PyDatabase(str(m_v3))) == {_kmer("b"): 10, _kmer("c"): 14}
        assert struct.unpack("<H", m_v3.read_bytes()[4:6])[0] == 3

        for bad in (0, 1, 4, 99):
            with pytest.raises(ValueError, match="format_version"):
                c2.save_database(str(tmp_path / f"bad_{bad}.rkdb"), format_version=bad)

        # Missing parent directory: no partial target file left behind.
        missing_target = tmp_path / "does_not_exist_dir" / "out.rkdb"
        with pytest.raises(ValueError):
            c2.save_database(str(missing_target), format_version=3)
        assert not missing_target.exists()

        empty = pyrustkmer.PyCounter(K)
        with pytest.raises(ValueError):
            empty.save_database(str(tmp_path / "empty.rkdb"), format_version=3)


class TestNativeAlgebra:
    def test_algebra_ops_match_python_oracle(self, tmp_path):
        base = [_kmer(f"shared{i}") for i in range(20)]
        a_extra = [_kmer(f"only_a{i}") for i in range(10)]
        b_extra = [_kmer(f"only_b{i}") for i in range(12)]
        a_pairs = {k: (i % 5) + 1 for i, k in enumerate(base + a_extra)}
        b_pairs = {k: (i % 7) + 2 for i, k in enumerate(base[5:] + b_extra)}

        ca = _build_counter(a_pairs)
        cb = _build_counter(b_pairs)
        pa, pb = tmp_path / "a.rkdb", tmp_path / "b.rkdb"
        ca.save_database(str(pa), format_version=3)
        cb.save_database(str(pb), format_version=3)

        # Intersection on counts: sum of counts for shared keys.
        out_sum = tmp_path / "sum.rkdb"
        summary = pyrustkmer.algebra(f"sum('{pa}', '{pb}')", str(out_sum), format_version=3)
        assert summary["format_version"] == 3
        assert summary["k"] == K
        expected_sum = {k: a_pairs.get(k, 0) + b_pairs.get(k, 0) for k in set(a_pairs) | set(b_pairs)}
        assert _read_all_pairs(pyrustkmer.PyDatabase(str(out_sum))) == expected_sum

        # Intersect: keys present in both.
        out_inter = tmp_path / "inter.rkdb"
        pyrustkmer.algebra(f"intersect('{pa}', '{pb}')", str(out_inter), format_version=3)
        got_inter = _read_all_pairs(pyrustkmer.PyDatabase(str(out_inter)))
        assert set(got_inter.keys()) == (set(a_pairs.keys()) & set(b_pairs.keys()))

        # Difference: keys only in A.
        out_diff = tmp_path / "diff.rkdb"
        pyrustkmer.algebra(f"difference('{pa}', '{pb}')", str(out_diff))
        got_diff = _read_all_pairs(pyrustkmer.PyDatabase(str(out_diff)))
        assert set(got_diff.keys()) == (set(a_pairs.keys()) - set(b_pairs.keys()))

    def test_algebra_no_clobber_and_errors(self, tmp_path):
        c = _build_counter({_kmer("x"): 3})
        p = tmp_path / "in.rkdb"
        c.save_database(str(p), format_version=2)
        out = tmp_path / "out.rkdb"
        out.write_bytes(b"PRE_EXISTING")

        with pytest.raises(FileExistsError):
            pyrustkmer.algebra(f"sum('{p}')", str(out), overwrite=False)
        assert out.read_bytes() == b"PRE_EXISTING"

        summary = pyrustkmer.algebra(f"sum('{p}')", str(out), overwrite=True)
        assert summary["distinct_keys"] == 1

        with pytest.raises(ValueError):
            pyrustkmer.algebra("not_a_valid_expr(((", str(tmp_path / "bad.rkdb"))

        with pytest.raises(ValueError):
            pyrustkmer.algebra(f"sum('{p}')", str(tmp_path / "bad_v.rkdb"), format_version=7)

    def test_filter_expr_and_similarity(self, tmp_path):
        pairs = {
            _kmer(f"f{i}"): i + 1
            for i in range(10)
        }
        c = _build_counter(pairs)
        p = tmp_path / "in.rkdb"
        out = tmp_path / "filtered.rkdb"
        c.save_database(str(p), format_version=3)

        pyrustkmer.filter_expr("greater-than(5)", str(p), str(out), format_version=3)
        got = _read_all_pairs(pyrustkmer.PyDatabase(str(out)))
        expected = {k: v for k, v in pairs.items() if v > 5}
        assert got == expected

        # Similarity between two known small sets.
        ka, kb, kc = _kmer("sa"), _kmer("sb"), _kmer("sc")
        assert len({ka, kb, kc}) == 3
        a = _build_counter({ka: 2, kb: 1})
        b = _build_counter({kb: 4, kc: 1})
        pa, pb = tmp_path / "sa.rkdb", tmp_path / "sb.rkdb"
        a.save_database(str(pa))
        b.save_database(str(pb))

        j = pyrustkmer.algebra_similarity(str(pa), str(pb), "jaccard")
        assert int(j["num"]) == 1 and int(j["den"]) == 3
        assert abs(j["value"] - 1.0 / 3.0) < 1e-12

        wj = pyrustkmer.algebra_similarity(str(pa), str(pb), "weighted-jaccard")
        # sum(min) = min(2,0)+min(1,4) = 1; sum(max) = 2+4+1 = 7
        assert int(wj["num"]) == 1 and int(wj["den"]) == 7

        cont = pyrustkmer.algebra_similarity(str(pa), str(pb), "containment-a-in-b")
        assert int(cont["num"]) == 1 and int(cont["den"]) == 2

        with pytest.raises(ValueError, match="Unknown similarity metric"):
            pyrustkmer.algebra_similarity(str(pa), str(pb), "bogus-metric")


class TestGILReleased:
    def test_database_query_dump_prefix_fuzzy_and_merge_release_gil(self, tmp_path):
        # 40,000 distinct keys -> workloads in tens of milliseconds.
        pairs = {_kmer(f"large{i}"): (i % 13) + 1 for i in range(40_000)}
        c = _build_counter(pairs)
        p1, p2 = tmp_path / "large1.rkdb", tmp_path / "large2.rkdb"
        c.save_database(str(p1), format_version=3)
        c.save_database(str(p2), format_version=3)

        db = pyrustkmer.PyDatabase(str(p1), load_mode=pyrustkmer.LoadMode.MemoryMapped)
        keys = list(pairs.keys())[:15_000]
        assert len(db.query_batch(keys)) == len(keys)

        _assert_releases_gil(lambda: db.query_batch(keys))
        _assert_releases_gil(lambda: db.dump(limit=20_000, offset=0))
        _assert_releases_gil(lambda: db.query_fuzzy(_kmer("large100"), max_mutations=1))
        _assert_releases_gil(lambda: db.query_prefix(_kmer("large100")[:8]))

        fq = pyrustkmer.PyFuzzyQuery(str(p1))
        _assert_releases_gil(lambda: fq.fuzzy_query(_kmer("large200"), max_mutations=1))

        pq = pyrustkmer.PyPrefixQuery(str(p1))
        _assert_releases_gil(lambda: pq.query_prefix(_kmer("large300")[:8]))
        epq = pyrustkmer.PyExtendedPrefixQuery(str(p1))
        _assert_releases_gil(lambda: epq.query_with_metrics(_kmer("large300")[:8]))

        _assert_releases_gil(
            lambda: pyrustkmer.PyDatabase.merge([str(p1), str(p2)], str(tmp_path / "merged.rkdb"))
        )

    def test_counter_get_all_counts_and_algebra_release_gil(self, tmp_path):
        pairs = {_kmer(f"ca{i}"): (i % 5) + 1 for i in range(50_000)}
        c = _build_counter(pairs)
        _assert_releases_gil(c.get_all_counts)

        p = tmp_path / "ca.rkdb"
        out = tmp_path / "ca_out.rkdb"
        c.save_database(str(p), format_version=3)
        _assert_releases_gil(
            lambda: pyrustkmer.algebra(f"sum('{p}', '{p}')", str(out), overwrite=True, format_version=3)
        )
        _assert_releases_gil(
            lambda: pyrustkmer.filter_expr("greater-than(1)", str(p), str(out), overwrite=True)
        )
