# audit_gate/upstream — Upstream Audit Reproduction Suites

## Overview
Standalone, deterministic reproduction suites for defects and reference behaviors of the
audited upstream `rustkmer` commit `03db7ec3c5e26dbf4f3bb6cb2814204ad9eb32e0`
(`zhangtaolab/rustkmer`, branch `dev`). Both scripts are pure Python stdlib CLI harnesses:
they build synthetic FASTA / `.rkdb` v2 fixtures, drive prebuilt `rustkmer` binaries (and an
optional Jellyfish binary and a venv Python with the `pyrustkmer` PyO3 wheel) via
`subprocess`, compare observed behavior against independent Python oracles, and emit
machine-readable evidence JSON consumed by the parent gate
(`scripts/audit_gate/run_gate.py`, see `../EGM.md`). They never modify tracked repository
sources; default standalone `--out`/`--workdir` create untracked dirs inside the repo tree
(the gate redirects them to its work dir).

## Interface
- `reproduce_audit.py:main` — CLI entry (`python3 reproduce_audit.py`): flags `--binary`
  (rustkmer release binary; default falls back to `target/release/rustkmer` in this repo),
  `--jellyfish` (default `/home/forrest/.local/bin/jellyfish`), `--py-python` (venv Python
  for the PyO3 probe), `--out` (evidence dir, default `<script dir>/evidence`). Runs checks
  `S01_count_exactness`, `S02_count_gz_bz2_xz` (controls) and `D01_count_without_o` …
  `D16_pyo3_contract_and_stubs` (defects; `D14_prefix_query_verified_behavior` is rewritten
  in-place into a positive control), then writes `<out>/reproduction_results.json` with
  `meta` / `summary` / `checks`. Returns 0 on completion; uncaught exceptions (e.g. a missing
  `--binary`) propagate non-zero.
  [scripts/audit_gate/upstream/reproduce_audit.py:main]
- `reproduce_audit.py` evidence record contract — every check dict carries `id`, `kind`
  (`"defect"` | `"control"`), `severity`, `title`, `reproduced`, `metrics`; `reproduced=True`
  means the run matched the report assertion (bug reproduced for defects, correct behavior
  confirmed for controls). `summary` exposes `total_checks`, `reproduced_true`,
  `reproduced_false_ids`, `defect_checks_total`, `defects_confirmed`, `control_checks_total`,
  `controls_passed`. [scripts/audit_gate/upstream/reproduce_audit.py:add]
  [scripts/audit_gate/upstream/reproduce_audit.py:main]
- `reproduce_audit.py` helpers — `run(cmd, input_text, timeout=60)` subprocess wrapper
  returning `cmd/rc/stdout/stderr/wall_s`; `revcomp`; `write_text`; `parse_data_rows`
  (dump TSV → `{kmer: count}`, skips `#` lines); `read_rkdb_header` (RKDB v2 header fields
  incl. `sorted`/`canonical` flag bits and size-formula check); `write_minimal_rkdb`
  (spec-conformant RKDB v2 fixture writer, format derived from `src/database/format.rs`);
  module-level `RESULTS` accumulator and `SCRATCH_ROOT` (hardcoded to
  `/home/forrest/.hermes/profiles/coder/cache/scratch`, falling back to
  `tempfile.gettempdir()` when absent; `--binary` likewise prefers a scratch-worktree binary
  before the repo fallback).
  [scripts/audit_gate/upstream/reproduce_audit.py:run]
  [scripts/audit_gate/upstream/reproduce_audit.py:parse_data_rows]
  [scripts/audit_gate/upstream/reproduce_audit.py:read_rkdb_header]
  [scripts/audit_gate/upstream/reproduce_audit.py:write_minimal_rkdb]
  [scripts/audit_gate/upstream/reproduce_audit.py:SCRATCH_ROOT]
- `reproduce_addendum_bugs.py:main` — CLI entry: `--mode {buggy,expected}` (default
  `buggy`), `--workdir` (default `<script dir>/repro_run`), `--rk-release`, `--rk-debug`,
  `--python`, `--worktree` (read-only source worktree for source-line assertions),
  `--json-out`. Exit codes: `2` if the release binary is missing, `0` iff all checks pass,
  `1` otherwise. `buggy` mode asserts every documented bug reproduces; `expected` mode
  asserts biologically/mathematically correct behavior (fails while bugs remain).
  [scripts/audit_gate/upstream/reproduce_addendum_bugs.py:main]
- `reproduce_addendum_bugs.py:Suite` — harness class: `check(cid, name, ok_buggy,
  ok_expected, observed, note)` records a pass/fail per mode; `rk(args, debug, stdin)`
  selects release vs debug binary; `build_fixtures`, `run_positive_controls`, `run_fuzzy`,
  `run_hybrid`, `run_query`, `run_merge_overflow`, `run_pyo3`, `run_source_gate_checks`,
  `write_report`. Check IDs include `POS_COUNT_ORACLE`, `POS_UNSORTED_PRELOAD_EXACT`,
  `POS_PURE_PREFIX_x/p`, `POS_MERGE_NORMAL_SUM`, `POS_MERGE_MC_DEFAULT_GUARD`,
  `POS_FUZZ_PARAM_GUARDS_ENFORCED`, `POS_MERGE_MC_PREFIX_CACHE_EXACT`,
  `C1_FUZZ_CANONICAL_DOUBLE_COUNT`, `C2_FUZZ_NONCAN_CROSS_STRAND`,
  `C1B_FUZZ_ONEKEY_DOUBLED`, `C2B_FUZZ_DEFAULT_M0_CROSS_STRAND_EXACT`,
  `C8A_FUZZ_METADATA_AND_PROFILE`, `C8B_FUZZ_BATCH_SIZE_UNUSED`,
  `C3_HYBRID_SORTED_RANGE_END_DROPPED`,
  `C9_HYBRID_SYNTAX_NOOP_MATCH_AND_HARDCODED_CLAIMS`,
  `C4A_EMPTY_DB_DISK_QUERY_DEBUG_PANIC`, `C4B_EMPTY_DB_RELEASE_SILENT_IERR_SWALLOWED`,
  `C5A_UNSORTED_NONPRELOAD_QUERY_SILENT_FAILURE`,
  `C5B_POSITIONAL_OMITS_ZERO_ROWS_INCONSISTENT_WITH_BATCH`,
  `C6_MERGE_U32_OVERFLOW_ROUTE_AND_PROFILE_MISMATCH`, `PYO3_PROBE_EXECUTED`,
  `C7A_PYO3_MEMORYMAPPED_QUERY_RETURNS_ZERO`, `C7B_PYO3_FORCE_LAZY_MODE_BREAKS_LOOKUP`,
  `C7C_PYO3_LAZY_PREFIX_EMPTY`, `C10_PYO3_QUERY_FUZZY_PLACEHOLDER_STUB`,
  `C11_PYO3_DUMP_HEX_ALL_MODES`, `C7E_PYO3_PREFIX_COUNTS_ARE_STRINGS`,
  `C1B_PYO3_PYFUZZYQUERY_CANONICAL_DOUBLE_COUNT`.
  [scripts/audit_gate/upstream/reproduce_addendum_bugs.py:Suite]
  [scripts/audit_gate/upstream/reproduce_addendum_bugs.py:Suite.check]
- `reproduce_addendum_bugs.py` helpers — `enc`/`dec` (2-bit ACGT packing), `revcomp`,
  `canon`, `hamming`, `sha256_file`, `write_rkdb` (42-byte header
  `struct "<4sHBBHQB7sQQ"` + 20-byte `"<QQI"` records), `read_rkdb_raw`, `run_cmd`
  (timeout → `rc=-999`), `parse_lines_tsv`; constant `BASE_COMMIT`; `PYO3_PROBE_CODE`
  (probe source executed in the `--python` interpreter, JSON framed by
  `PYO3_JSON_BEGIN`/`PYO3_JSON_END`).
  [scripts/audit_gate/upstream/reproduce_addendum_bugs.py:write_rkdb]
  [scripts/audit_gate/upstream/reproduce_addendum_bugs.py:read_rkdb_raw]
  [scripts/audit_gate/upstream/reproduce_addendum_bugs.py:run_cmd]
  [scripts/audit_gate/upstream/reproduce_addendum_bugs.py:PYO3_PROBE_CODE]
  [scripts/audit_gate/upstream/reproduce_addendum_bugs.py:BASE_COMMIT]

## Invariants
- RKDB v2 fixture layout is fixed: 42-byte header (magic `RKDB`, version u16=2 at offset 4,
  k u8 at 6, total_kmers u64 LE at 10, flags byte 18 with bit0=sorted / bit1=canonical,
  data_offset u64 LE at 26 = 42, index_offset u64 LE at 34 = 0) followed by 20-byte records
  (u128 LE 2-bit-packed k-mer + u32 LE count); both writers and readers must agree with it.
  [scripts/audit_gate/upstream/reproduce_audit.py:write_minimal_rkdb]
  [scripts/audit_gate/upstream/reproduce_audit.py:read_rkdb_header]
  [scripts/audit_gate/upstream/reproduce_addendum_bugs.py:write_rkdb]
  [scripts/audit_gate/upstream/reproduce_addendum_bugs.py:read_rkdb_raw]
- Every check is classified `defect` vs `control` (audit) or carries paired
  `ok_buggy`/`ok_expected` assertions (addendum); `reproduced`/`pass` semantics must stay
  mode-relative — never flip a defect assertion into a control without updating `kind`.
  [scripts/audit_gate/upstream/reproduce_audit.py:add]
  [scripts/audit_gate/upstream/reproduce_addendum_bugs.py:Suite.check]
- Count oracles are computed per FASTA record and never span record boundaries; ground
  truth is independent Python counting (`Counter`/window loops), not the binary under test.
  [scripts/audit_gate/upstream/reproduce_audit.py:main]
  [scripts/audit_gate/upstream/reproduce_addendum_bugs.py:Suite.run_positive_controls]
- The `--worktree` checkout is read-only: used solely for source-line assertions
  (`self.batch_size` references, `matches_pattern` no-op, stub tests); no writes into it.
  [scripts/audit_gate/upstream/reproduce_addendum_bugs.py:Suite.run_fuzzy]
  [scripts/audit_gate/upstream/reproduce_addendum_bugs.py:Suite.run_hybrid]
- Both suites target the pinned upstream commit `03db7ec…`; evidence `meta`/report records
  binary SHA-256 so results stay attributable to exact binaries.
  [scripts/audit_gate/upstream/reproduce_audit.py:main]
  [scripts/audit_gate/upstream/reproduce_addendum_bugs.py:Suite.write_report]

## Side Effects
- Creates a private scratch workdir via `tempfile.mkdtemp(prefix="repro_audit_",
  dir=SCRATCH_ROOT)` and writes all fixtures/intermediate DBs there; writes the evidence
  JSON `<out>/reproduction_results.json` (creates `--out` dir).
  [scripts/audit_gate/upstream/reproduce_audit.py:main]
- Creates `--workdir` and `--workdir/fixtures`, writes synthetic `.rkdb`/FASTA/batch
  fixtures and the probe script, and writes the report JSON
  (default `<workdir>/repro_results_<mode>.json`, or `--json-out`).
  [scripts/audit_gate/upstream/reproduce_addendum_bugs.py:Suite.build_fixtures]
  [scripts/audit_gate/upstream/reproduce_addendum_bugs.py:Suite.write_report]
- Spawns external processes: `rustkmer` release/debug binaries, optional `jellyfish`, and
  the venv Python running the embedded PyO3 probe; captures stdout/stderr/return codes.
  [scripts/audit_gate/upstream/reproduce_audit.py:run]
  [scripts/audit_gate/upstream/reproduce_addendum_bugs.py:run_cmd]
- Reads binary files for SHA-256 metadata; addendum optionally reads a prior CI log
  (`gate_checks_03db7ec/pytest_ci_exact.log` under the scratch root) read-only.
  [scripts/audit_gate/upstream/reproduce_audit.py:main]
  [scripts/audit_gate/upstream/reproduce_addendum_bugs.py:Suite.run_source_gate_checks]
- Prints per-check status lines and a summary to stdout.
  [scripts/audit_gate/upstream/reproduce_audit.py:add]
  [scripts/audit_gate/upstream/reproduce_addendum_bugs.py:Suite.check]

## Verification
- Run: `python3 -m unittest discover -s scripts/audit_gate/tests` (nearest test suite;
  these upstream scripts are standalone CLI harnesses without their own unittest dir —
  the gate tests exercise their evidence contract via `run_gate`).
- Manual reproduction (record only): `python3 scripts/audit_gate/upstream/reproduce_audit.py --binary <rustkmer> --out <evidence-dir>`;
  `python3 scripts/audit_gate/upstream/reproduce_addendum_bugs.py --mode buggy --rk-release <rustkmer>`.
