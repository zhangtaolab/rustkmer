# RustKmer PyO3 Python Bindings

High-performance Python bindings for the RustKmer k-mer counting and querying library using PyO3.

## Features

- **High Performance**: Native Rust extensions with minimal Python overhead
- **Memory Efficient**: Optimized memory usage for large genomic datasets
- **Flexible Loading**: Choose between Preload, MemoryMapped, or Lazy loading modes
- **Complete API**: Full access to k-mer counting, database querying, and fuzzy matching
- **Pythonic Interface**: Clean, intuitive Python API design
- **Compatible**: Works with Python 3.10+

## Database Loading Modes

The `PyDatabase` class supports three loading modes to balance performance and memory usage:

### LoadMode.Preload
- **Description**: Copies the data region into an in-memory byte slice (`Vec<u8>`) and runs the same binary-search lookup as the other modes
- **Performance**: Fastest query speed (sub-millisecond)
- **Memory Usage**: High (holds the whole data region in memory)
- **Best For**: Applications with frequent queries on the same database

### LoadMode.MemoryMapped
- **Description**: Uses memory-mapped file access for balanced performance
- **Performance**: Good query speed with moderate memory usage
- **Memory Usage**: Low to Moderate (OS manages caching)
- **Best For**: Large databases where memory is limited

### LoadMode.Lazy
- **Description**: Reads through the same OS mmap path with on-demand page access (lowest upfront copying)
- **Performance**: Slower queries but no memory overhead for unused k-mers
- **Memory Usage**: Very Low (OS pages in only what is touched; no separate index structure)
- **Best For**: Applications with infrequent queries or very large databases

## Installation

```bash
# Install from source
maturin develop --release

# Or with pip (when published; distribution name is `rustkmer`, import module `pyrustkmer`)
pip install rustkmer
```

> **Note:** the package is not yet published to PyPI. Do not run `pip install pyrustkmer` —
> that name belongs to an unrelated third-party package. Build from source (above) until
> the `rustkmer` distribution is published.

### Dev-venv pitfall: a stale package directory shadows a hand-copied extension

A hand-installed `pyrustkmer.so` can be present and still never load: Python
gives a regular package directory precedence over a same-named extension module
inside the same `sys.path` entry. If `site-packages/` contains both a
`pyrustkmer/` package directory (left behind by an older install, e.g. the stale
0.4.1 layout) and a top-level `pyrustkmer.so` copied in by hand, the package
directory wins — the new `.so` is silently never imported and you keep running
old code with no error.

```bash
# Everything named pyrustkmer* in this environment's site-packages
python -c "import sysconfig, pathlib; sp = pathlib.Path(sysconfig.get_paths()['platlib']); print('\n'.join(str(p) for p in sorted(sp.glob('pyrustkmer*'))))"

# The file Python actually imported
python -c "import pyrustkmer; print(pyrustkmer.__file__)"
```

If the listing shows both a `pyrustkmer` directory and a top-level
`pyrustkmer.so`, the `.so` is shadowed. The `__file__` line alone cannot
distinguish the states, because it names `pyrustkmer/__init__.py` in the healthy
maturin layout too — the coexistence in the listing is the decisive signal.
`pyo3/tests/test_version.py` fails with a structural diagnostic on exactly this
layout.

Prefer `maturin develop --release`, whose package layout is self-consistent. If
the `.so` must be hand-installed, first remove the shadowing package directory:
delete `site-packages/pyrustkmer/` and its `pyrustkmer-*.dist-info/`, then copy
`pyrustkmer.so` into `site-packages/`. The correct modern layout is a
`pyrustkmer/` package directory containing `__init__.py` (the shim) plus the
native extension inside it; a top-level `.so` alongside that directory is the
broken shape.

## Quick Start

```python
from pyrustkmer import PyDatabase, PyCounter, LoadMode

# Create a k-mer counter
counter = PyCounter(21, canonical=True)

# Add sequences to count k-mers
counter.add_sequence("ATCGATCGATCGATCG")

# Get statistics
stats = counter.get_stats()
print(f"Counted {stats.unique_kmers} unique k-mers")

# Load database with different modes
# Preload: Fastest queries, highest memory usage
db_preload = PyDatabase("genome.rkdb", LoadMode.Preload)

# MemoryMapped: Balanced performance
db_mmap = PyDatabase("genome.rkdb", LoadMode.MemoryMapped)

# Lazy: Lowest memory usage, binary search
db_lazy = PyDatabase("genome.rkdb", LoadMode.Lazy)

# Query k-mers using unified API
result = db_preload.query_exact("ATCGATCGATCGATCG")
print(f"K-mer count: {result.count}")

# Check memory usage
memory_info = db_preload.get_memory_usage()
print(f"Memory usage: {memory_info}")

# Batch query
results = db_preload.query_exact_batch(["ATCGATCGATCGATCG", "GGGGGGGGGGGGGGGGGGGGG"])
print(f"Batch results: {len(results)} queries processed")
```

## Native Set Algebra, Filtering & v3 Save

All bindings below execute in-process through `rustkmer::algebra` (PyO3 native extension, no subprocesses) and release the GIL while running:

```python
from pyrustkmer import PyCounter, PyDatabase, algebra, filter_expr, algebra_similarity

# PyCounter saves v2 by default (byte-identical to CLI v2); pass format_version=3 for compact u64 v3 output.
counter = PyCounter(21, canonical=True)
counter.add_sequence("ACGTACGTACGTACGTACGTACGT")
counter.save_database("v3.rkdb", format_version=3)

# Set algebra -> atomically written .rkdb (default overwrite=False raises FileExistsError if present)
summary = algebra("intersect('a.rkdb', 'b.rkdb') | at-least(3)", "out.rkdb", format_version=3)
# Returns: {'distinct_keys': ..., 'k': 21, 'canonical': True, 'format_version': 3}

# Unary filter / arithmetic pipeline on one database
filter_expr("greater-than(5) | decrease(2)", "out.rkdb", "filtered.rkdb", overwrite=True)

# Exact rational similarity without materializing an output database
ratio = algebra_similarity("a.rkdb", "b.rkdb", metric="jaccard")
# Returns: {'num': '...', 'den': '...', 'value': ...}  (metrics: jaccard, weighted-jaccard, containment-a-in-b, containment-b-in-a)
```

Blocking database opens, batch/exact/prefix/pattern/fuzzy queries, dumps, non-callback exports and merges also release the GIL so Python worker threads can run concurrently.

## Unified Query API

The unified query interface provides consistent naming:

### Exact Query Methods
```python
# Single k-mer query
result = db.query_exact("ATGCGATGCTAGCGCTAGCTAG")

# Batch query
results = db.query_exact_batch(["AAAAA", "TTTTT", "CCCCC"])
```

### Prefix Query Methods
```python
# Optimized prefix query
results = db.query_prefix("ATGCG")

# Batch prefix query
prefixes = ["ATG", "CGA", "GCT"]
results = db.query_prefix_batch(prefixes)
```

### Hybrid Query Methods (Wildcard Support)
```python
# Pattern-based hybrid query with {N} syntax
result = db.query_hybrid("ATGCG{N3}CGAT")

# Batch hybrid query
patterns = ["ATG{1}CGAT", "CGA{2}TGC"]
results = db.query_hybrid_batch(patterns)

# Parse pattern syntax
info = db.parse_pattern("ATGCG{N3}CGAT")
# Returns: {'prefix': 'ATGCG', 'suffix': 'CGAT', 'n_count': 3, ...}
```

### Fuzzy Query Methods
```python
from pyrustkmer import PyFuzzyQuery

fuzzy = PyFuzzyQuery(db)
result = fuzzy.query_fuzzy("ATNNN", max_mutations=2)
```

## Legacy API (Backward Compatible)

The legacy methods are still available as silent aliases of the unified methods (no
deprecation warning is emitted; only `force_lazy_mode()` prints a deprecation warning):

```python
# Old methods (silent aliases; prefer the unified API)
result = db.query("ATGCGATGCTAGCGCTAGCTAG")  # Use query_exact() instead
result = db.fuzzy_query("ATNNN", max_mutations=2)  # Use PyFuzzyQuery.query_fuzzy() instead
result = db.query_prefix_optimized("ATGCG")  # Use query_prefix() instead
```

## Formatter Methods

All query results support multiple output formats:

### PyQueryResult Formatting
```python
result = db.query_exact("ATGCGATGCTAGCGCTAGCTAG")
print(result.to_json())
print(result.to_csv())
print(result.to_tsv())
```

### PyPrefixQueryResult Formatting
```python
results = db.query_prefix("ATGCG")
print(results.to_json())
print(results.to_csv())
print(results.to_tsv())
print(results.to_table())  # ASCII table format
```

### PyFuzzyResult Formatting
```python
fuzzy = PyFuzzyQuery(db)
result = fuzzy.query_fuzzy("ATNNN", max_mutations=2)
print(result.to_json())
print(result.to_csv())
print(result.to_tsv())
```

### PyDatabaseStats Formatting
```python
stats = db.get_stats()
print(stats.to_json())
print(stats.to_csv())
print(stats.to_tsv())
```

## API Reference

### PyCounter
High-performance k-mer counter for counting k-mers in DNA sequences.

**Available Methods:**
- `add_kmer(kmer)` - Add single k-mer
- `add_sequence(sequence)` - Add from sequence string
- `add_from_fasta(path)` - Read FASTA file
- `add_from_fastq(path)` - Read FASTQ file
- `get_count(kmer)` - Query specific k-mer count
- `get_all_counts()` - Get all counts as dict
- `reset()` - Clear counter
- `save_database(path)` - Save to RKDB format
- `get_stats()` - Get counter statistics
- `is_empty()` - Check if empty
- `kmer_length` (property) - Get k-mer size
- `canonical` (property) - Get canonical mode flag

### PyDatabase
Efficient database querying for k-mer count lookups.

**Query Methods:**
- `query_exact(kmer)` - Single exact k-mer query
- `query_exact_batch(kmers)` - Batch exact queries
- `query_prefix(prefix)` - Prefix-based queries
- `query_prefix_batch(prefixes)` - Batch prefix queries
- `query_hybrid(pattern)` - Pattern queries with {N} wildcards
- `query_hybrid_batch(patterns)` - Batch pattern queries
- `parse_pattern(pattern)` - Parse hybrid pattern syntax

**Fuzzy Query:**
Use `PyFuzzyQuery` class for fuzzy matching with mutations.

**Utility Methods:**
- `get_stats()` - Get database statistics
- `get_memory_usage()` - Get memory usage info
- `database_info()` - Get database metadata
- `exists(kmer)` - Check if k-mer exists
- `export_all_kmers()` - Export all k-mers
- `dump(limit, offset)` - Paginated database dump

**Merge (static method):**
- `PyDatabase.merge(databases, output, *, max_memory=None, merge_mode="auto", format_version=None)` - Merge exactly the listed databases (does not include the instance it is called on); releases the GIL

### PyFuzzyQuery
Advanced fuzzy matching with wildcard and mutation support.

**Methods:**
- `query_fuzzy(pattern, max_mutations)` - Fuzzy k-mer query

### PyFormatter
K-mer result formatting utilities.

**Methods:**
- `format_kmer(kmer)` - Format k-mer string
- `format_count(count)` - Format count result
- `canonical` - Get/Set canonical k-mer mode

## Test Suite

### Test Coverage

#### PyCounter Tests (`test_counter.py`, 94 test functions)
- Basic creation, k-mer sizes, invalid inputs
- Add k-mer, add sequence, get count
- Reset, is_empty, get_stats
- Canonical mode, FASTA/FASTQ files
- Save database, edge cases, memory usage

#### Result Formatting Tests (spread across `test_core.py` / `test_export.py`; no dedicated `test_formatter.py`)
- PyQueryResult formatting (to_json, to_csv, to_tsv, to_dict)
- PyPrefixQueryResult formatting (to_json, to_csv, to_tsv, to_table)
- PyFuzzyResult formatting (to_json, to_csv, to_tsv)
- PyDatabaseStats formatting (to_json, to_csv, to_tsv)
- Format consistency, edge cases, integration tests

#### API Tests
- Module import and class detection
- Method signature verification
- Legacy vs new API compatibility

### Running Tests

```bash
# Run all tests with coverage
pytest pyo3/tests/ -v --cov=pyrustkmer

# Run specific test file
pytest pyo3/tests/test_counter.py -v

# Run with coverage report
pytest pyo3/tests/ --cov-report=term-missing --cov-report=html
```

## Build Status

### Current Version: 1.0.0

**Build Status:** ✅ Successful
- All PyO3 compilation errors resolved
- pytest suite green with zero skips/failures (`pyo3-pytest`); Rust LLVM coverage ≥80% (`pyo3-rust-coverage`)
- New unified API methods properly exported

### Build Warnings
The crate builds warning-clean under `cargo clippy --all-targets -- -D warnings`. The unused symbols listed in older revisions (`RustKmerResult`, `QueryResultSerializable`, `PrefixQueryResultSerializable`, `validate_kmer`, `py_string_to_string`, `string_vec_to_py_list`) have since been removed.

## Requirements

- Python 3.10+ (`pyo3/pyproject.toml` `requires-python = ">=3.10"`)
- Rust toolchain (1.87+, `pyo3/Cargo.toml` `rust-version`)
- maturin build tool
- numpy>=1.21

## Version History

### v1.0.0 (Current)
- Tracks rustkmer core `1.0.0`; `pyrustkmer.__version__` exports the crate version.
- Default v3 output; unified streaming set-algebra executor; legacy query methods are silent aliases.

### v0.4.1 (historical)
- ✅ Fixed Python module export issues
- ✅ Added unified query API methods (query_exact, query_prefix, etc.)
- ✅ Improved PyFuzzyQuery integration
- ✅ Enhanced formatter output options
- ✅ Unified query API export fixes

### v0.4.0
- Initial PyO3 binding release
- Basic k-mer counting and querying
- Multiple load modes (Preload, MemoryMapped, Lazy)
- Fuzzy query support

## Migration Guide

### Phase 9: Python counting now skips N-containing windows

Python counting (`add_sequence`, `add_from_fasta`, `add_from_fastq`) now
applies the CLI's skip-N semantics (D2): every length-k window containing a
non-ACGT byte is skipped and never counted, and windows never span record
boundaries. The previous behavior stripped non-ACGT bases and joined the
flanks, creating chimeric k-mers.

The user-visible change, measured by the N-read differential on the same
nine-case fixture at k=21:

- The Python nine-case total drops from **70** to **37**, matching the CLI's
  **37**.
- **33** chimeric k-mers are eliminated, concentrated in the four affected
  cases `n_at_window_end`, `n_at_window_start`, `multiple_n`, and
  `lowercase_n`; the N-free control is unchanged at 2 distinct / 10 total.

`total_kmers` is therefore smaller on N-containing reads — by design, not
data loss. The removed k-mers were artifacts of joining bases across a
skipped position, and the old total is not preserved by adding flank-joined
windows back.

Whitespace and every other non-ACGT byte now break windows instead of being
stripped: `PyCounter(7).add_sequence("ACG TACG ACGT")` counts nothing.

FASTA/FASTQ parsing now uses the strict shared parser, so malformed input
raises `ValueError` carrying the parse context instead of being silently
misparsed. There is no new API and no Python-visible skipped-window counter.

`pyrustkmer.__version__` is now exported, so a stale extension is easy to
spot. Rebuild the extension after upgrading:

```bash
env -u CONDA_PREFIX VIRTUAL_ENV="$PWD/.venv313" PATH="$PWD/.venv313/bin:$PATH" .venv313/bin/maturin develop --release --manifest-path pyo3/Cargo.toml
```

Then confirm the version in that interpreter:

```bash
.venv313/bin/python -c "import pyrustkmer; print(pyrustkmer.__version__)"
```

### Upgrading from v0.4.0 to v0.4.1

**Old API (still works as silent aliases of the unified methods):**
```python
result = db.query("ATGCGATGCTAGCGCTAGCTAG")
result = db.fuzzy_query("ATNNN", max_mutations=2)
result = db.query_prefix_optimized("ATGCG")
```

**New API (Recommended):**
```python
result = db.query_exact("ATGCGATGCTAGCGCTAGCTAG")
result = PyFuzzyQuery(db).query_fuzzy("ATNNN", max_mutations=2)
result = db.query_prefix("ATGCG")
```

### Performance Benefits

The unified API provides:
- **66% memory reduction**: Single PyDatabase instance instead of 3
- **3x faster loading**: No duplicate database loading
- **Simplified API**: Single entry point for all query types
- **Better batch processing**: Reduced Python/Rust boundary crossing

## License

MIT License

## See Also

- [RustKmer Main README](../README.md) - Core library documentation
- [User Guide](../USER_GUIDE.md) - Comprehensive usage guide
- [Installation Guide](../INSTALL.md) - Detailed installation procedures
