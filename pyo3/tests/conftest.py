"""Pytest configuration and self-contained fixtures for pyrustkmer tests.

All database fixtures are generated on demand in a session-scoped temporary
directory using `PyCounter`, so tests never depend on untracked external data
paths and never skip when inputs are absent.
"""

import itertools
import sys
from pathlib import Path

import pytest
import pyrustkmer


def _count_keys(counter, keys_with_counts):
    for kmer, count in keys_with_counts:
        for _ in range(count):
            counter.add_kmer(kmer)


def _generate_k7_keys(target: int, aaa_prefix_target: int = 120):
    keys = []
    seen = set()
    for tail in itertools.product("ACGT", repeat=4):
        kmer = "AAA" + "".join(tail)
        if kmer not in seen:
            seen.add(kmer)
            keys.append(kmer)
            if len(keys) == aaa_prefix_target:
                break
    # Ensure well-known probe keys exist with deterministic distinct counts.
    for extra in ("AAAAAAA", "CCCCCCC", "TTTTTTT", "GGGGGGG"):
        if extra not in seen:
            seen.add(extra)
            keys.append(extra)
    for comb in itertools.product("CGT", repeat=7):
        if len(keys) >= target:
            break
        kmer = "".join(comb)
        if kmer not in seen:
            seen.add(kmer)
            keys.append(kmer)
    return keys[:target]


def _build_fixture_databases(data_dir: Path):
    import pyrustkmer as m

    # tiny_test.rkdb: k=7 non-canonical, 600 distinct keys (>=120 under AAA*).
    tiny_keys = _generate_k7_keys(600, 120)
    tiny_counter = m.PyCounter(7, False)
    tiny_items = []
    for idx, kmer in enumerate(tiny_keys):
        count = 9 if kmer == "AAAAAAA" else (idx % 7) + 1
        tiny_items.append((kmer, count))
    _count_keys(tiny_counter, tiny_items)
    tiny_path = data_dir / "tiny_test.rkdb"
    tiny_counter.save_database(str(tiny_path))

    # small_test.rkdb: k=7 non-canonical, 5000 distinct keys (supports limit=1000 export).
    small_keys = _generate_k7_keys(5000, 300)
    small_counter = m.PyCounter(7, False)
    small_items = [(kmer, (idx % 5) + 1) for idx, kmer in enumerate(small_keys)]
    _count_keys(small_counter, small_items)
    small_path = data_dir / "small_test.rkdb"
    small_counter.save_database(str(small_path))

    # small_test_k33_C.rkdb: k=33 canonical, 60 distinct canonical k-mers.
    c33 = m.PyCounter(33, True)
    c33_items = []
    for idx in range(60):
        suffix = format(idx, "03d")
        seq = ("ACGT" * 10)[: 33 - len(suffix)] + suffix
        # Make valid ACGT DNA of exact length 33 with index encoded via 4-mers.
        idx_dna = ""
        v = idx
        for _ in range(4):
            idx_dna = "ACGT"[v % 4] + idx_dna
            v //= 4
        seq = ("ACGT" * 8)[:29] + idx_dna
        assert len(seq) == 33
        c33_items.append((seq, (idx % 6) + 1))
    _count_keys(c33, c33_items)
    c33_path = data_dir / "small_test_k33_C.rkdb"
    c33.save_database(str(c33_path))

    # canonical_test.rkdb: k=7 canonical=True with known keys AAATTT (self-RC) and ACGTACG.
    canon = m.PyCounter(7, True)
    canon_items = [("AAATTTT", 11), ("AAAAAAA", 7), ("CCCCCCC", 13), ("ACGTAAC", 5), ("GGGTTTA", 3)]
    _count_keys(canon, canon_items)
    canon_path = data_dir / "canonical_test.rkdb"
    canon.save_database(str(canon_path))

    # empty_test.rkdb: valid 42-byte v2 database header with total_kmers=0 and no body.
    # (PyCounter.save_database intentionally rejects saving an empty counter.)
    empty_hdr = bytearray(tiny_path.read_bytes()[:42])
    empty_hdr[10:18] = (0).to_bytes(8, "little")
    empty_hdr[26:34] = (42).to_bytes(8, "little")
    empty_hdr[34:42] = (0).to_bytes(8, "little")
    empty_path = data_dir / "empty_test.rkdb"
    empty_path.write_bytes(bytes(empty_hdr))

    # k33 canonical database and empty database metadata for session consumers.
    _ = (canon_path, empty_path)


@pytest.fixture(scope="session")
def pyo3_test_data_dir(tmp_path_factory) -> Path:
    """Session-scoped directory holding freshly generated .rkdb fixtures."""
    data_dir = tmp_path_factory.mktemp("pyo3_test_databases")
    _build_fixture_databases(data_dir)
    return data_dir


@pytest.fixture(scope="session")
def pyo3_test_databases(pyo3_test_data_dir) -> dict:
    """Metadata for all generated test databases."""
    info = {}
    for name in (
        "tiny_test.rkdb",
        "small_test.rkdb",
        "small_test_k33_C.rkdb",
        "canonical_test.rkdb",
        "empty_test.rkdb",
    ):
        p = pyo3_test_data_dir / name
        assert p.is_file(), f"Generated fixture database missing: {p}"
        db = pyrustkmer.PyDatabase(str(p), pyrustkmer.LoadMode.Preload)
        info[name] = {
            "kmer_size": db.kmer_size,
            "total_kmers": db.total_kmers,
            "canonical": db.canonical,
            "file_size": p.stat().st_size,
        }
    return info


@pytest.fixture
def tiny_db_path(pyo3_test_data_dir) -> str:
    """Path to tiny k=7 database (600 distinct keys)."""
    db_file = pyo3_test_data_dir / "tiny_test.rkdb"
    assert db_file.is_file(), f"Tiny fixture database missing: {db_file}"
    return str(db_file)


@pytest.fixture
def small_db_path(pyo3_test_data_dir) -> str:
    """Path to small k=7 database (5000 distinct keys)."""
    db_file = pyo3_test_data_dir / "small_test.rkdb"
    assert db_file.is_file(), f"Small fixture database missing: {db_file}"
    return str(db_file)


@pytest.fixture
def k33_db_path(pyo3_test_data_dir) -> str:
    """Path to k=33 canonical database."""
    db_file = pyo3_test_data_dir / "small_test_k33_C.rkdb"
    assert db_file.is_file(), f"k=33 fixture database missing: {db_file}"
    return str(db_file)


@pytest.fixture
def canonical_db_path(pyo3_test_data_dir) -> str:
    """Path to k=7 canonical database."""
    db_file = pyo3_test_data_dir / "canonical_test.rkdb"
    assert db_file.is_file()
    return str(db_file)


@pytest.fixture
def empty_db_path(pyo3_test_data_dir) -> str:
    """Path to valid empty k=7 database."""
    db_file = pyo3_test_data_dir / "empty_test.rkdb"
    assert db_file.is_file()
    return str(db_file)


@pytest.fixture
def pyo3_module():
    """Import and return the installed pyrustkmer module (must never skip)."""
    assert "pyrustkmer" in sys.modules
    return pyrustkmer


@pytest.fixture
def PyDatabase(pyo3_module):
    assert hasattr(pyo3_module, "PyDatabase")
    return pyo3_module.PyDatabase


@pytest.fixture
def PyCounter(pyo3_module):
    assert hasattr(pyo3_module, "PyCounter")
    return pyo3_module.PyCounter


@pytest.fixture
def PyFuzzyQuery(pyo3_module):
    assert hasattr(pyo3_module, "PyFuzzyQuery")
    return pyo3_module.PyFuzzyQuery


@pytest.fixture
def PyPrefixQuery(pyo3_module):
    assert hasattr(pyo3_module, "PyPrefixQuery")
    return pyo3_module.PyPrefixQuery


@pytest.fixture
def LoadMode(pyo3_module):
    assert hasattr(pyo3_module, "LoadMode")
    return pyo3_module.LoadMode
