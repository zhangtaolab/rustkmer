---
last_mapped_commit: 7703aabaf15fbd85fdb013af583fd5c8f3743ec5
last_mapped_at: 2026-12-30
---
# External Integrations

**Analysis Date:** 2026-12-30

## APIs & External Services

**Runtime library and CLI (`src/`, `pyo3/src/`):**
- **None.** `rustkmer` and `pyrustkmer` make zero outbound network calls and embed no HTTP/cloud/database client. Evidence:
  - `Cargo.toml` and `pyo3/Cargo.toml` contain no HTTP/network crates (`reqwest`, `ureq`, `hyper`, `curl`, `tokio`, etc.) — only local file, compression, hashing, serialization, and threading crates.
  - Searching `src/` for `reqwest`/`ureq`/`hyper`/`curl` finds no matches; all I/O goes through `std::fs` (`File::open`, `BufReader`, `AtomicFileWriter` in `src/io/atomic.rs`), `memmap2`, or stdin (`-` token in `src/io/input_specs.rs`, spooled to a `tempfile::TempDir`).

**CI / release / metadata scripts only (not shipped in wheel or binary):**
- **GitHub REST API** — `scripts/ci/check_ci_green.py:97` queries `https://api.github.com/repos/{repo}/commits/{sha}/check-runs` via Python stdlib `urllib.request` to verify required CI checks are green before release (invoked in `.github/workflows/release.yml` `preflight` with `GITHUB_TOKEN: ${{ secrets.GITHUB_TOKEN }}`).
- **Zenodo REST API + DOI resolver** — `scripts/ci/zenodo_post_release.py` uses `urllib.request` against `DEFAULT_ZENODO = "https://zenodo.org"` and verifies `https://doi.org/<doi>` returns HTTP 200 for both the release DOI and concept DOI. Subcommands `verify` and `supplement` run in `release.yml` job `zenodo-post-archive` (`needs: [github-release]`, `continue-on-error: true` — explicitly non-blocking after publication).
- **HTTP link liveness checks** — `scripts/ci/check_manifest_metadata.py` (`--check-http --include-pages`, used by `.github/workflows/docs.yml` job `verify-pages`) fetches declared repository/documentation/project URLs and `https://zhangtaolab.org/rustkmer/` via `urllib.request` and requires HTTP 200.

## Data Storage

**Databases:**
- **External database servers (PostgreSQL/MySQL/Redis/SQLite/etc.): None.** `rustkmer` persists everything to local filesystem files (`.rkdb`, `.jf`, `.kff`, text histograms, TSV/CSV/JSON reports).
  - Atomic file writes go through `AtomicFileWriter` with `OverwritePolicy` (`src/io/atomic.rs`); merge scratch directories use `tempfile::TempDir` (`rustkmer-merge-*`) with RAII cleanup in `src/database/temp_lifecycle.rs`.
  - Memory-mapped reads use `memmap2` (`Mmap`, `MmapOptions`) on immutable binary containers.

**File Storage:**
- Local filesystem only. Read inputs via path, `@list` files, `--file-list` files, comma-separated `-i` lists, or stdin `-` (`src/io/input_specs.rs`). Never call `Path::resolve()` on a venv `bin/python` path in gate scripts (`scripts/audit_gate/README.md` warns this strips `pyvenv.cfg`).

**Caching:**
- **External cache services: None.** In-process prefix caches (`src/database/format.rs` `PREFIX_CACHE_*`, `src/database/prefix_cache_merge.rs`, `src/database/prefix_query_optimized.rs`) and OS page cache via mmap. CI caches `~/.cargo/registry`, `~/.cargo/git`, `target`, and `pyo3/target` via `actions/cache@v4` with per-job cache-key namespaces (`.github/workflows/ci.yml` comments explain cache-slot isolation to avoid concurrent writers).

## File Format Integrations

All container detection is **content-first (magic/header sniffing), never bare extension** — see `detect_database_file_kind` in `src/database/text_reader.rs:108` and `resolve_db_kind` (enforces `--db-format` `auto`|`rkdb`|`jf`|`kmc`|`kff`). Note `RKDBK1\0\0` (8 bytes) is checked BEFORE the 4-byte `RKDB` prefix so large-k files never route to v2/v3 readers.

**1. Native `RKDB` v2 (`src/database/format.rs`)**
- Magic `b"RKDB"`, version `2` (`DATABASE_VERSION = 2`), `data_offset = 42` (42-byte header, `RKDB_V2_RECORD_SIZE = 20` — 16-byte `u128` LE key + 4-byte `u32` LE count).
- Legacy track: written with `--format-version 2`, and default for `--engine compact` (`src/cli/commands/count.rs:77`). Counts are `u32` (unlike v3's exact `u64`).
- Also the default target of `scripts/audit_gate/run_gate.py` `--inject-format-version 2` POSIX wrapper scripts (`gate_bin_v2`) so pinned upstream audit scripts exercise v2.

**2. Native `.rkdb` v3 (`src/database/format_v3.rs`, spec `docs/rkdb-v3-spec.md`)**
- Default `count` output when `--format-version` is omitted and `--engine countengine` is active (`src/cli/commands/count.rs:77`). Always lexicographically sorted (`V3_FLAG_SORTED = 1`), canonical flag `V3_FLAG_CANONICAL = 2`, exact `u64` counts with separate `total_distinct` and `total_observations`.
- Layout: fixed 64-byte header (`FIXED_HEADER_SIZE = 64`; header byte `10` = `codec`), deterministic Meta TLV section (`RKMT` magic, tags `0x0001`–`0x0021` including `TAG_RUSTKMER_VERSION`, `TAG_GIT_COMMIT`, `TAG_INPUT_DIGESTS`, `TAG_ARCHIVE_UNCOMPRESSED_SIZE` `0x0020`, `TAG_ARCHIVE_UNCOMPRESSED_SHA256` `0x0021` verified with `sha2`), bucket directory (`RKIX` 16B header + `V3_DIR_ENTRY_SIZE = 48` byte entries + packed `u32` block offsets for O(1) block lookup), blocks of at most 512 keys (`DEFAULT_BLOCK_KEYS = 512`, 8-byte block header), big-endian keys `ceil(2k/8)` bytes and little-endian counts of block `count_width` in `{1,2,4,8}`. No `bincode` (banned in zero-C script as archived).
- Codecs (header byte 10, `src/database/format_v3.rs:38-44`):
  - `CODEC_NONE = 0`: uncompressed canonical v3; directly memory-mapped and point-queryable.
  - `CODEC_GZIP = 1`: whole-file pure-Rust `flate2` gzip archive of canonical `codec=0` bytes with outer header and uncompressed size + SHA-256 TLV integrity fields. Opening for mmap/point-query (`V3FileReader`, `query`/`dump`/`stats`) fails with an actionable `convert --decompress` hint; decompression verifies size and SHA-256 and restores **byte-identical** `codec=0` bytes. `info` and `convert` read `codec=1` directly.
  - `CODEC_ZLIB_BLOCKS = 2` (`--compress-blocks` on `count`/`merge`/`convert`, `compress_param = "block-delta-zlib"`): per-block delta+zlib compression where blocks remain independently addressable via `RKIX`, so direct point lookup works without full-file decompression. Cannot combine with `--format-version 2` or `--engine compact`.

**3. Large-k `RKDBK1` container (`src/largek/store.rs`, `src/largek/kmer.rs`)**
- Magic `b"RKDBK1\0\0"` (`LARGEK_MAGIC`), 24-byte header: `[magic 8B][k u16 LE][canonical u8][flags u8][reserved/count_width u32][record_count u64 LE]`. Byte 12 (`count_width`): `0` (legacy alias for `8`) or `1`, `2`, `4`, `8` bytes per count.
- Fixed-stride records (`stride = ceil(2*k/8) + count_width`) sorted strictly ascending with no duplicate keys; big-endian key bytes of low `2k` bits + little-endian count. Supports `BigKmer` k-mer lengths `1..=256` (`src/largek/kmer.rs:36`), with `k > 64` routed on a separate clean path (`src/largek/mod.rs:4`). Memory-mapped binary-searchable (`--db-format rkdb` accepts v2, v3, and `RKDBK1` per `resolve_db_kind`).

**4. Jellyfish `.jf` (`src/database/jf_format.rs`)**
- Clean-room pure-Rust reader AND writer for `binary/sorted` `.jf` (frozen spec in `docs/implementation/phase-22-interop-release-plan.md` §2).
- Layout: 9-byte ASCII decimal `hsize` + `hsize`-byte NUL-padded JSON header (`MAX_HEADER_BYTES = 64 MiB`), then fixed-size records of `ceil(key_len/8)` little-endian 2-bit key bytes (`A=0,C=1,G=2,T=3`) + `counter_len` little-endian count bytes. Records MUST be sorted by `(pos(key), key)` where `pos(key) = (matrix1.times(key)) & (size - 1)` — writers use this hash order (not numeric key order) so external `jellyfish query` is exact too.
- Magic sniff `is_jf_magic`: bytes `0..9` ASCII digits parsing to `1..=64 MiB` and byte `9 == b'{'`.
- CLI: `rustkmer convert -i in.rkdb -o out.jf --output-format jf` (or `.jf` output extension auto-selects JF). `--output-format jf` rejects `--compress`, `--decompress`, `--compress-blocks`, and `--format-version` (`src/cli/commands/convert.rs:133`). Reading `.jf` works across `query`, `histogram`, `stats`, `dump`, `info`, and `convert` via `--db-format auto` or `jf`.

**5. KMC `.kmc_pre` / `.kmc_suf` and KFF `.kff`**
- **KMC `.kmc_pre`/`.kmc_suf` (`src/database/kmc_format.rs`):**
  - Read-only clean-room reader for `kmc_version = 0x200` (KMC2/KMC3 default) and `kmc_version = 0` (KMC1 sorted, e.g. `kmc_tools transform <db> sort`). Magic `b"KMCP"` on `.kmc_pre`.
  - `resolve_kmc_paths` accepts a bare prefix, `.kmc_pre`, or `.kmc_suf` path and requires both files to exist. Unsorted KMC lookup vs sorted scan is handled internally.
  - KMC pair **writing is intentionally not provided** (`kmc_format.rs:6`: "KMC writing is intentionally not provided in 1.0.0; users export `.rkdb` or text and convert with official `kmc_tools`"). Never implement a fake partial KMC writer without byte-exact `kmc_tools` parity.
- **KFF v1 `.kff` (`src/database/kff_format.rs`):**
  - Clean-room reader AND writer interoperable with KMC 3.2.4 (`kmc -okff`, `kmc_tools info`, `kmc_tools transform`).
  - Big-endian layout: `KFF` + `1` + `0` version bytes + encoding byte `0x1b` (`A=0,C=1,G=2,T=3`) + `U` unique flag + `C` canonical flag + u32 BE `free_size` + free block; `'v'` variable sections (`nb_vars` u64 BE + `name\0` + u64 BE values declaring `k`, `max`, `data_size`, `ordered`, etc.); `'r'` raw sections with block k-mer count (`n`, omitted when `max<=1`, else 1/2/4/8-byte BE by `max`), `n+k-1` 2-bit sequence in BE bytes, and `n*data_size` BE counts; `'i'` index section (`section_type` u8 + `delta` i64 BE + `next_index` i64 BE); trailing footer `'v'` section and final 3-byte `KFF` marker. Canonical flag `C=1` uses `min(s, rc(s))` matching rustkmer's low `2*k` `u128` convention.
  - Write via `rustkmer convert --output-format kff` or `.kff` output extension (same flag incompatibilities as `.jf`).

**6. Sequence input formats and compression (`src/io/sequence_stream.rs`, `src/io/bam.rs`, `src/io/fastq.rs`, `src/io/zstd.rs`)**
- `DefaultCompressedFileReader` / `SequenceStreamReader` sniff compression by magic + extension:
  - gzip (`.gz` or `1f 8b` magic): `flate2::read::MultiGzDecoder` (handles concatenated gzip members).
  - bzip2 (`.bz2` or `BZh` magic): `bzip2::read::MultiBzDecoder` (multi-member; single-member `BzDecoder` would silently stop early — `src/io/fastq.rs:103`).
  - xz (`.xz` or `FD 37 7A 58 5A 00` magic): `lzma_rust2::XzReader::new(reader, true)` (multi-stream enabled).
  - zstd (`.zst` or `28 b5 2f fd` magic, or leading skippable frame `0x184D2A50..=0x184D2A5F` — `src/io/fastq.rs:78-91`): `ZstdMultiFrameReader` (`src/io/zstd.rs`) over `ruzstd::decoding::FrameDecoder` decoding multi-frame and skippable frames, rejecting trailing garbage and windows >64 MiB. Sniff order in `DefaultCompressedFileReader` checks leading bytes first and falls back to file extension (`src/io/fastq.rs:91`) so a non-gzip `.gz` fails loudly rather than silently reading raw bytes.
- Sequence formats:
  - **FASTA** (`>` first non-blank byte) and **FASTQ** (`@`, multi-line aware in `src/io/fastq.rs`); sequence format sniffed from content, not extension.
  - **BAM/BGZF** (`src/io/bam.rs`): pure-Rust streaming decoder over BGZF multi-member gzip (`BC` extra subfield `SI1=0x42 SI2=0x43 SLEN=2`, `BSIZE = total_block_bytes - 1`), `BAM\x01` header, 32-byte core (`refID`, `pos`, `l_qname`, `mapq`, `bin`, `n_cigar_op`, `flag`, `l_seq`, `next_refID`, `next_pos`, `tlen`), packed 4-bit SEQ (`=ACMGRSVTWYHKDBN`), QUAL, aux tags. Sanity caps: 64 MiB max alignment block and 64 MiB header text. Flag/orientation inclusion matches KMC 3.2.4 `-fbam` and is empirically cross-checked with htslib/pysam (`tests/bam_sam_and_filter_reads_tests.rs`).
  - **SAM** (`.sam` or `@` header / 11-field tab-separated content sniffing): skips `@` header lines, extracts column 10 (index 9) `SEQ`, skips `*` SEQ records, validates FLAG/SEQ/QUAL lengths (`src/io/sequence_stream.rs:424`).

**7. Text, tabular, and report outputs**
- Text database dump/reader format with strict header `# rustkmer-text v1 k=<k> canonical=<0|1> total=<N>` recognized by `src/database/text_reader.rs` (`invalid_format` error string); auto-detected alongside binary containers.
- Histogram text files (2-column coverage/frequency consumable by `rustkmer profile -i` — also emitted by the native streaming ntCard estimator in `src/profile/ntcard.rs`).
- TSV/CSV exports via `csv` (`src/output/text.rs`, `src/cli/commands/dump.rs`), sequence-level FASTA export via `dump --format fasta`, per-read query output via `query --per-read` (`.github/workflows/release.yml` release notes).
- JSON reports via `serde_json` (e.g. `lineage-audit` producing `*.lineage-audit.json` — see `examples/snakemake/Snakefile` and `src/lineage.rs`) and `src/config/` TOML config handling (`toml` crate).
- SVG report rendering in `src/report/svg.rs` and smudgeplot `.smu` pair format in `src/smudgeplot/smu.rs`.

## External Bioinformatics CLI Tools (Oracle / Benchmark Interop)

These are **external subprocesses** invoked by Python scripts (`subprocess.run`), never linked Rust dependencies. Production `rustkmer`/`pyrustkmer` never require them.

- **Jellyfish 2.3.1** (`jellyfish`):
  - Commands used: `count -m K -s {80M|160M|320M} -t T -o OUT --timing ... -C`, `stats`, `dump -c [-t] [-L 1]`, `query`, `histo`, `merge -o`, `info`, `--version`.
  - CI `audit-gate` and `release.yml` `preflight` install Ubuntu's prebuilt `jellyfish` via `apt-get install -y --no-install-recommends jellyfish`.
  - `scripts/bench/multi_tool/Dockerfile` and `config.json` build Jellyfish `2.3.1` from source (`https://github.com/gmarcais/Jellyfish/releases/download/v2.3.1/jellyfish-2.3.1.tar.gz`, SHA-256 `ee032b57257948ca0f0610883099267572c91a635eecbd88ae5d8974c2430fcd`, `CXXFLAGS="-O3 -DNDEBUG -std=c++11" --disable-htslib`).
  - **Operational caveat (verified in `scripts/bench/multi_tool/README.md`):** Jellyfish 2.3.1 has NO built-in zlib/bz2/lzma input decompressor — positional `.gz` inputs fail. When benchmarking JF on compressed inputs, pass external generators (`-g` command file) or pipe `gzip -dc | jellyfish ... /dev/stdin` and include decompressor cost (`jellyfish_pipe_argv` in `scripts/bench/multi_tool/aligner.py`, decompressors `gzip -dc`, `bzip2 -dc`, `xz -dc` in `config.json`).
- **KMC 3.2.4** (`kmc` and `kmc_tools`):
  - `kmc` flags aligned for fair comparison: `-kK -ci1 -cs1000000 -tT (-fa|-fq) [-b] IN OUT_PREFIX TMP_DIR` (`-ci1` keeps singletons; `-cs1000000` prevents 16-bit count truncation; `-fa` for FASTA, `-fq` for FASTQ; `-b` non-canonical) — `scripts/bench/multi_tool/aligner.py:115` and `config.json`. KMC reads BAM via `-fbam` (cross-checked in `tests/bam_sam_and_filter_reads_tests.rs`) and emits KFF v1 via `-okff` (`src/database/kff_format.rs`).
  - `kmc_tools` invocations: `kmc_tools transform <prefix> dump [-s] <file>` and `kmc_tools info`. The string `kmc_dump` in `scripts/bench/multi_tool/` is a helper function `kmc_dump_argv` (`aligner.py:132`) and temp dump filename prefix in `run_benchmark.py` — there is **no** separate `kmc_dump` binary.
- **meryl 1.4.2** (Canu):
  - `meryl count k=K threads=T IN output OUT_DIR` (canonical) or `count-forward` (non-canonical); `meryl print OUT_DIR` (emits `kmer\tcount`); `meryl statistics <db>` (`scripts/bench/p21_algebra_gates.py:216`, `aligner.py`).
  - Used as the algebra set-operation golden oracle in `scripts/bench/p21_algebra_gates.py`, `p21a_meryl_golden.py`, `p21b_random_ast_oracle.py`, and the 3-way JF merge gate `p21c_meryl_jf_merge_gate.py`.
  - **Canonical alphabet quirk (`scripts/bench/multi_tool/README.md`):** meryl uses `A<C<T<G` (`ACTG`), not ASCII `A<C<G<T`, so ~17% of meryl canonical keys are reverse complements of rustkmer's canonical keys. Normalize with `count_pass.normalize_canon_dict` (`scripts/bench/multi_tool/count_pass.py`) or compare `distinct`/`total_observations` invariants before asserting key-level equality.
- **DSK 2.3.3, FastK 1.2, ntCard 1.2.2:** pinned Bioconda packages in `scripts/bench/multi_tool/config.json` and Dockerfile (`bioconda::dsk=2.3.3`, `bioconda::fastk=1.2`, `bioconda::ntcard=1.2.2`) for multi-tool context/benchmarking (`dsk_count_argv` in `aligner.py`). Note `src/profile/ntcard.rs` is a native pure-Rust implementation of the ntCard statistical model (Mohamadi et al. 2017), not a wrapper around the `ntCard` binary. Never `conda install jellyfish` — conda-forge `jellyfish` is an unrelated Python string-distance package and Bioconda's is old 2.2.10 (`config.json` `forbid_conda_packages: ["jellyfish"]`).

## Python Package Integration (PyO3 / maturin)

- **Build backend:** `maturin` (`build-backend = "maturin"`, `requires = ["maturin>=1.0,<2.0"]`) driven by `pyo3/pyproject.toml` and `pyo3/Cargo.toml` (`[lib] name = "pyrustkmer"`, `crate-type = ["cdylib"]`).
- **Crate naming vs distribution naming:**
  - PyPI **distribution name** is `rustkmer` (`[project] name = "rustkmer"` in `pyo3/pyproject.toml`, `version` dynamic from `pyo3/Cargo.toml`).
  - Python **import module name** is `pyrustkmer` (`[tool.maturin] module-name = "pyrustkmer"`, `[pymodule] fn pyrustkmer(m: &Bound<'_, PyModule>)` in `pyo3/src/lib.rs`). Users write `import pyrustkmer`, NOT `import rustkmer`.
  - Secondary zero-file **alias wheel** distribution `pyrustkmer` is built by `scripts/ci/build_pyrustkmer_alias.py` containing only `METADATA`/`WHEEL`/`RECORD` (`py3-none-any`) with `Requires-Dist: rustkmer>=0.6` — it lets legacy `pip install pyrustkmer` users upgrade cleanly without shipping conflicting files. Verified offline across 4 install/upgrade scenarios by `scripts/ci/test_alias_upgrade.py` (CI job `pyo3-alias-wheel`, release job `pypi-alias`).
- **Exported Python API (`pyo3/src/lib.rs`):**
  - Classes: `PyDatabase`, `PyDatabaseStats`, `PyQueryResult`, `PyPrefixQueryResult`, `LoadMode`, `PyCounter`, `PyCounterStats`, `PyFuzzyQuery`, `PyFuzzyResult`, `PyFuzzyMatch`, `PyPrefixQuery`, `PyExtendedPrefixQuery`, `PyPrefixQueryMetrics`, `PyFormatter`, exception `RustKmerError`.
  - Functions: `algebra`, `algebra_similarity`, `filter_expr` (from `pyo3/src/algebra_py.rs`), and module attribute `__version__ = env!("CARGO_PKG_VERSION")` (used as a stale-`.so` tripwire by `pyo3/tests/test_version.py`).
  - Long-running Rust calls release the Python GIL via `py.detach(...)` (e.g. `PyCounter` counting, `PyDatabase.save_database` sorting and `merge`); concurrent use is tested in `pyo3/tests/test_counter_concurrency.py` and `pyo3/tests/test_v3_algebra_gil.py`.
- **Pytest and Python quality config (`pyo3/pyproject.toml`):**
  - `[tool.pytest.ini_options]`: `testpaths = ["tests"]`, `python_files = ["test_*.py"]`, markers `slow`, `performance`, `integration`, `addopts = ["-v"]`, deprecation warnings ignored. Coverage flags are intentionally omitted from `addopts` because `pytest-cov` cannot trace compiled Rust — real coverage is gated on `pyo3/src` via LLVM tools (below).
  - `[tool.black]` (`line-length = 88`, `target-version = ['py311']`) and `[tool.mypy]` (`python_version = "3.11"`, strict typed-def settings). Note `.pre-commit-config.yaml` hooks point at `python/*.py` paths from an older layout; PyO3 Python tests live in `pyo3/tests/`.

## Audit, Interop, and Benchmark Harness Scripts

**Audit contract gate (`scripts/audit_gate/`):**
- `scripts/audit_gate/run_gate.py` runs the SHA-256-pinned upstream reproduction scripts `upstream/reproduce_audit.py` (19 checks: 16 `defect` + 3 `control`; always exits 0 and writes `reproduction_results.json`) and `upstream/reproduce_addendum_bugs.py` (28 checks on healthy PyO3 probe: 8 `POS_*` controls + 20 defect checks; exit code reflects failures).
- Exactly one compatibility patch, `scripts/audit_gate/c11_dna_decode.patch`, is applied: a 2-line DNA passthrough in `hex_to_dna` because `PyDatabase.dump()` now returns DNA strings (`AACTG`) instead of hex and `int("AACTG", 16)` would crash the unmodified script.
- Modes (`--phase`): `baseline` (asserts unmodified RED state), `ratchet` (default CI mode; enforces exact check counts `19`/`28`, 11 positive controls passing in all modes, `manifest.json` `ratchet.locked_fixed_*` IDs never regressing, and `min_audit_fixed`/`min_addendum_fixed` floors), `P15`/`P16`/`P17`/`all`, and `--require-all-green` (alias for `P17`: all 16+20 defects fixed). CI runs `--phase ratchet` and `--phase P17` (`.github/workflows/ci.yml` job `audit-gate`) passing `--jellyfish "$(command -v jellyfish)"` and the maturin-built wheel directory `--pyo3-wheel-dir pyo3/target/wheels`.
- Because upstream scripts hardcode v2's 42B/20B layout, `run_gate.py` defaults to `--inject-format-version 2` (writes `sh` wrapper binaries `gate_bin_v2`/`gate_bin_v2_dbg` that append `--format-version 2` only to `count`/`merge` calls lacking it), and ALSO runs native v3 contract tests `scripts/audit_gate/tests/test_v3_contract.py` against the real unwrapped binary and fresh PyO3 extension in an isolated offline venv (requiring 0 skips/failures/errors).
- Unit tests for the runner use stdlib unittest: `python3 -m unittest discover -s scripts/audit_gate/tests -v`. `scripts/audit_gate/` itself does **not** invoke `kmc`/`kmc_tools` — KMC/KFF/meryl cross-tool gates live in `scripts/bench/` (below).

**Cross-tool interop gates (`scripts/bench/`):**
- `scripts/bench/p22_interop_gates.py`: runs real `jellyfish` (`--jellyfish` or `PATH`) and `kmc`/`kmc_tools` (`--kmc-dir` or `PATH`, fails if missing). Verifies `.rkdb -> .jf` matches `jellyfish dump -c -t`, `jellyfish histo` bin-for-bin (0 diff), and `jellyfish query` samples; verifies KMC `.kmc_pre/.kmc_suf` → `.rkdb`/`.jf` against `kmc_tools transform <prefix> dump` and `dump -s` truth; tests cross-tool bridge KMC → rustkmer → `.jf` validated by `jellyfish dump/histo/query`. KFF interop is covered alongside `.jf`/KMC in Phase 22 gates and `tests/` (`grep` `kff` in `tests/`).
- `scripts/bench/p21c_meryl_jf_merge_gate.py`: three-way merge oracle using `meryl`, `jellyfish merge`/`count`, and `rustkmer merge` (explicit `--format-version 3`).

**Release & CI verification scripts (`scripts/ci/`):**
- `check_zero_c.py` — zero-C/C++ dependency gate run in `ci.yml` `audit-gate` and `release.yml` `preflight`:
  1. Evaluates platform-filtered `cargo metadata --format-version 1 --filter-platform <host>` for root and `pyo3` manifests (non-dev graph). `ALLOWED_LINKS` permits only `libc: {c}`, `rayon-core`, `pyo3`/`pyo3-ffi` (`python`/`pyo3-python`), and `pyo3-build-config` (FFI/runtime markers that compile zero C).
  2. `BUILD_DRIVER_BANS` rejects build-dep edges to `cc`, `cmake`, `cxx`, `cxx-build`, `autotools`, `bindgen`.
  3. `NATIVE_OR_POLICY_CRATE_BANS` + lockfile name scan reject `libz-sys`, `libz-ng-sys`, `bzip2-sys`, `lzma-sys`, `zstd-sys`, `libdeflate-sys`/`libdeflater`, `openssl-sys`, `ring`, `jemalloc-sys`, `mimalloc-sys`, `sys-info`, `bincode`, `lzma-rs`.
  - **Rule for adding Rust dependencies:** pure-Rust only; never introduce a crate pulling `*-sys` C builds or `cc` build scripts (e.g. use `flate2` `zlib-rs`, `libbz2-rs-sys` via `bzip2`, `lzma-rust2`, `ruzstd` — never `xz2`/`flate2` default `miniz_oxide`/`libz-sys` changes or C allocators like `jemalloc`/`mimalloc`).
- `check_version_sync.py` — 5-source version consistency check (`root_cargo`, `pyo3_cargo`, `pypi_pyproject`, `bioconda_recipe`, plus git tag `vX.Y.Z` with `--require-tag` on tag pushes or `--allow-missing-tag` on branch CI). Update versions via `scripts/sync_versions.sh`, which rewrites `Cargo.toml`, `pyo3/Cargo.toml`, and `packaging/bioconda/meta.yaml` and runs `cargo check --offline --lib`.
- `check_manifest_metadata.py` — verifies repository/documentation URLs and package metadata match across manifests.
- `pyo3_rust_coverage.sh` — runs LLVM coverage (`llvm-tools-preview`: `llvm-profdata` + `llvm-cov`) over `pyo3/src` during pytest and enforces `--threshold 80` (CI job `pyo3-rust-coverage`).
- `pyo3_mutation_gate.py` — injects 3 source mutants into `pyo3/src` and rebuilds each time to verify pytest catches them (mutation-RED, CI job `pyo3-mutation-red`); CI then runs `git diff --exit-code -- pyo3/src/` to guarantee restoration.
- Wheel/release helpers: `build_pyrustkmer_alias.py`, `test_alias_upgrade.py`, `verify_release_wheel.py` (native import smoke, version and `lipo`/`--expect-arch` checks), `package_release_binary.py` (archive + smoke test), `render_bioconda_recipe.py` (URL+SHA256 release recipe), `build_conda_binary_package.py` / `test_conda_channel_install.py` (conda channel fallback verification), `check_ci_green.py` (GitHub check-runs gate), `zenodo_post_release.py` (Zenodo DOI verification/supplementary deposit). Unit tests in `scripts/ci/tests` run via `unittest discover`.

**Benchmark harness (`scripts/bench/`, `.github/workflows/benchmark.yml`):**
- `bench.py` — CLI benchmark harness (`--mode synthetic` for CI with no external dataset/JF dependency; real-input modes on human-scale WGS data). Runs `jellyfish count`/`stats`/`dump` when Jellyfish comparator arms are enabled (`bench.py:829`, `:871`, `:1567`).
- `compare.py` — baseline regression gate comparing `results.json` against committed per-platform baselines `scripts/bench/baselines/bench_baseline.linux.json` and `bench_baseline.darwin.json` (`--wall-threshold 0.25 --rss-threshold 0.15 --wall-advisory`): **peak RSS at 15% remains the hard gate**; wall time is advisory due to GitHub runner noise. Exit codes: `0` pass, `1` regression, `2` invalid input — never swallowed.
- `thread_scaling.py` — PROF-02 standing gate: measures `t1`/`t4`/`t16` scaling (`--measure-only`) then asserts both speedups >= 1.3 on verdict (`thread_scaling.py --current thread_scaling.json`).
- `python_bench.py` — Python surface benchmark (`maturin build --release -m pyo3/Cargo.toml`); informational artifact upload only (no CI baseline gate).
- `render_report.py` + `benchmark.yml` job `report-sync`: mechanically renders `docs/benchmark-report.md` and fails on any `git diff --exit-code docs/benchmark-report.md` — do not hand-edit benchmark numbers in that report; re-render with the script.
- `scripts/bench/multi_tool/` — pinned reproducible Docker benchmark (`Dockerfile`, `build_container.sh`, `config.json`, `conda-explicit.aarch64.lock`, `verified_environment.aarch64.json`) built on `debian:bookworm-slim` with SHA-256-verified micromamba `2.10.0-1`. `verify_install.py` gates image build on exact Python `Counter` oracle parity (canonical/non-canonical, `-ci1` singletons, counts up to 500,000, `-fq` gz, JF `--timing` and `-g`). `run_benchmark.py`, `aligner.py`, `count_pass.py` implement parameter-aligned runs and the `count_pass` admission check (never JF's default-truncated `histo` sum).
- Milestone/phase benchmark & gate scripts: `phase10.py`–`phase13.py`, `p15_abba_benchmark.py`, `p19_abba_benchmark.py` / `p19_correctness_matrix.py` / `p19_per_core_gate.py`, `p20_exit_gates.py`, `p21_algebra_gates.py`, `p21a_meryl_golden.py`, `p21b_random_ast_oracle.py`, `p21d_label_golden.py`, `p22_a4_modes_bench.py`, `p22_input_gates.py`, `p22_species_consistency.py`, `n_read_differential.py` (N-skip differential oracle). Harness unit tests in `scripts/bench/tests` run via `python3 -m unittest discover -s scripts/bench/tests -t .` (executed in `benchmark.yml`).
- `scripts/verify_profile_truth_gate.py` — run in `ci.yml` job `profile-truth-gate` (`--binary target/release/rustkmer --suite pr`): checks `profile` scientific truth **without `--lambda` tuning**, including Arabidopsis F1 fixture `tests/fixtures/profile/ara_F1_21.hist` (`k=21` recovering ~154.97 Mbp haploid length with `grade=high` and finite CI) plus pre-registered synthetic diploid/polyploid truth cases (`docs/release-runbook.md`).

## Workflow, Package, and Deployment Integrations

- **Workflow managers (wrappers around the `rustkmer` CLI, not compiled deps):**
  - Snakemake example: `examples/snakemake/Snakefile` (`--config rustkmer_bin=...`, validates `1 <= K <= 64`, runs `count` + `histogram` + `lineage-audit`).
  - Nextflow/nf-core-style modules: `examples/nextflow/main.nf`, `examples/nextflow/nextflow.config`, and `modules/local/rustkmer_count/main.nf`, `modules/local/rustkmer_histogram/main.nf`, `modules/local/rustkmer_query_per_read/main.nf` (emit `.rkdb` outputs and `versions.yml` for nf-core version reporting).
- **CI pipelines (`.github/workflows/`):**
  - `ci.yml` (PR/push to `dev` and `main`, `permissions: contents: read`, `pull_request` never `pull_request_target`): jobs `fmt`, `clippy-root` (3 OS), `test-root` (3 OS), `audit-gate` (Ubuntu + apt Jellyfish + maturin + zero-C + version checks + ratchet & P17), `pyo3-build` (clippy + `cargo test --locked --lib` panic-unwind test + `maturin build` on 3 OS), `pyo3-pytest` (clean venv `--no-index --no-deps` wheel install, release CLI on PATH, zero skipped/failed/error pytest enforced by parsing `pytest_junit.xml`), `pyo3-rust-coverage`, `pyo3-mutation-red`, `pyo3-alias-wheel`, `profile-truth-gate`. No `continue-on-error` or `|| true` on gates.
  - `benchmark.yml`: jobs `benchmark` (Linux/macOS gate) and `report-sync`.
  - `docs.yml`: MkDocs build strict (`mkdocs build -f mkdocs.docs.yml -d site --strict`) using `docs/requirements.txt` (`mkdocs>=1.6,<2`, `mkdocs-material>=9.5`, `pymdown-extensions>=10`), deploys to GitHub Pages (`actions/deploy-pages@v4`, `pages: write` + `id-token: write`), then verifies `https://zhangtaolab.org/rustkmer/` HTTP 200.
  - `release.yml` (tag `v*` or `workflow_dispatch` with `publish` bool default false): `preflight` → parallel `build-binaries` (5 targets) and `pypi-wheels` (Linux x86_64/aarch64 + Windows x64 × CPython 3.10–3.14), `pypi-wheels-macos` (5 CPython versions consolidated per arm64/x86_64 job), `pypi-sdist`, `pypi-alias`, plus `github-release` (signed/attested archives with SHA256SUMS via `actions/attest-build-provenance@v2` and `softprops/action-gh-release@v2`), `publish-pypi` (`pypa/gh-action-pypi-publish@release/v1` under GitHub environment `pypi` using OIDC Trusted Publishing), `publish-crates-io` (`rust-lang/crates-io-auth-action@v1` OIDC token → `CARGO_REGISTRY_TOKEN` → `cargo publish --locked`), `bioconda-check` (pinned `rattler-build` v0.82.0 SHA-256-verified musl binary builds `packaging/bioconda/meta.yaml` against `conda-forge`), and non-blocking `zenodo-post-archive`. Publishing jobs run only on tag pushes or `workflow_dispatch` with `inputs.publish == true`.

## Authentication & Identity

**Auth Provider:**
- **Application/library auth: None.** No user accounts, API keys, OAuth, or login flows in `src/` or `pyo3/`.
- **CI release identity (GitHub Actions OIDC / ephemeral tokens only):**
  - PyPI Trusted Publishing via GitHub OIDC (`id-token: write` permission and `environment: pypi` in `release.yml` `publish-pypi` — no `PYPI_TOKEN` secret).
  - crates.io OIDC via `rust-lang/crates-io-auth-action@v1` issuing a short-lived `CARGO_REGISTRY_TOKEN` (`release.yml` `publish-crates-io` — no static crates token).
  - GitHub Releases / attestation tokens: `GITHUB_TOKEN` scoped per-job (`contents: write` only in `github-release` job, `checks: read` in `preflight`), plus `id-token: write` and `attestations: write` for `attest-build-provenance`.
  - Optional post-release archival token: `secrets.ZENODO_TOKEN` passed as env `ZENODO_TOKEN` to `scripts/ci/zenodo_post_release.py` (never printed or committed). `.gitignore` excludes `.env` files; keep all credentials out of tracked files.

## Monitoring & Observability

**Error Tracking:**
- **External service (Sentry/etc.): None.** Errors propagate as `ProcessingError` (`thiserror`, `src/error.rs`) in Rust, non-zero exit codes on CLI, and `RustKmerError` Python exceptions in `pyrustkmer` (`pyo3/src/errors.rs`).

**Logs:**
- `log` facade (`log = "0.4"`) in library code with `env_logger` (`0.11`) initialization in CLI entry point; runtime level controlled by `RUST_LOG` (e.g. `RUST_LOG=warn` surfaces PyCounter `build_global` pool warnings per `pyo3/Cargo.toml` comment). Progress bars for interactive CLI runs use `indicatif` (`0.18`), with `-q`/`--quiet` suppression used by benchmark scripts.

## Webhooks & Callbacks

**Incoming:**
- None hosted by `rustkmer`. GitHub Actions reacts to repository `pull_request`, `push` (branch/tag), and `workflow_dispatch` events via GitHub's native webhook integration (not a server endpoint maintained in this repo).

**Outgoing:**
- GitHub Releases + GitHub's Zenodo integration triggers Zenodo archiving asynchronously; `scripts/ci/zenodo_post_release.py` polls/verifies the resulting DOI and runs a supplementary deposit retry (`supplement`) if needed, deliberately never blocking release publication. No custom outgoing HTTP callbacks exist.

---

*Integration audit: 2026-12-30*
