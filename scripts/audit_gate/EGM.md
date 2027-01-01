# audit_gate — Pinned Audit Contract Gate

## Overview
Gate runner that locks the two original upstream audit reproduction scripts by SHA-256,
applies the single registered 2-line C11 compatibility patch to a temporary copy (never
mutating `upstream/`), runs both scripts against real release/debug `rustkmer` binaries and
a freshly built PyO3 extension in an isolated offline venv, and asserts exact per-phase
invariants (check counts, ID sets, exit-code/JSON consistency, positive controls, and a
monotonic fix ratchet). Human-facing operational notes live in `README.md`; the pinned
reproduction suites live in `upstream/`.

## Interface
- `run_gate.py:main` — CLI entry (`python3 scripts/audit_gate/run_gate.py`), stdlib only.
  Flags (from `build_arg_parser`): `--repo-root`, `--phase {baseline,ratchet,P15,P16,P17,all}`
  (default `ratchet`; `--phase all` normalizes to `P17`), `--require-all-green` (≡ `P17`), `--work-dir` (default fresh
  `tempfile.mkdtemp(prefix="rk_audit_gate_")`), `--release-bin`, `--debug-bin`,
  `--skip-cargo-build`, `--py-bin` (default `sys.executable`), `--pyo3-venv-python`,
  `--pyo3-wheel-dir`, `--pyo3-so`, `--jellyfish`, `--inject-format-version` (default `"2"`;
  `none`/`passthrough`/`off`/empty → pure passthrough), `--report-json`. Exit codes:
  `0` gate passed, `1` gate assertions failed (also uncaught subprocess timeouts / malformed report JSON, which exit 1 via traceback rather than `GateSetupError`), `2` setup/integrity error (`GateSetupError`).
  [scripts/audit_gate/run_gate.py:main]
  [scripts/audit_gate/run_gate.py:build_arg_parser]
  [scripts/audit_gate/run_gate.py:GateSetupError]
- `run_gate.py:load_manifest` / `verify_upstream_integrity` — load `manifest.json`; verify
  every `sha256` entry (`upstream/reproduce_audit.py`, `upstream/reproduce_addendum_bugs.py`,
  `c11_dna_decode.patch`) before anything runs; mismatch or missing file → `GateSetupError`.
  [scripts/audit_gate/run_gate.py:load_manifest]
  [scripts/audit_gate/run_gate.py:verify_upstream_integrity]
- `run_gate.py:apply_c11_patch` — copy `upstream/reproduce_addendum_bugs.py` into
  `<work>/patched_addendum/` and `git apply --whitespace=nowarn c11_dna_decode.patch` there;
  returns the patched path. The patch adds only a 2-line DNA passthrough to `hex_to_dna`
  (strings already in `ACGT` are returned unchanged) so the fixed `dump()` no longer crashes
  `int(h, 16)`. [scripts/audit_gate/run_gate.py:apply_c11_patch]
  [scripts/audit_gate/c11_dna_decode.patch:hex_to_dna]
- `run_gate.py:evaluate_audit_report` — asserts audit evidence has exactly
  `manifest.audit.total_checks` (19) checks whose IDs equal `defect_ids ∪ control_ids`
  (16 defects + 3 controls, incl. dynamically reclassified `D14_prefix_query_verified_behavior`),
  summary counters agree with item tallies, and all controls pass; phase rules: `baseline`
  all defects reproduced; `P15`/`P16` `phases[phase].audit_required_false` + ratchet-locked
  IDs must be `reproduced=False`; `P17` all fixed; `ratchet` locked IDs stay fixed and
  `fixed ≥ ratchet.min_audit_fixed`. [scripts/audit_gate/run_gate.py:evaluate_audit_report]
  [scripts/audit_gate/manifest.json:audit]
- `run_gate.py:evaluate_addendum_report` — for both `expected` and `buggy` reports: exactly
  `addendum.healthy_total_checks` (28) checks, IDs equal `positive_control_ids ∪ defect_ids`
  (8 `POS_*` + 20 defects), `passed`/`failed` consistent with items, process exit `0 iff
  failed==0 else 1`, `artifacts.pyo3_probe_rc == 0`, all 8 POS controls pass. Phase rules:
  `baseline` expected 8/28 (exit 1) and buggy 28/28 (exit 0); `P15`/`P16`
  `addendum_expected_required_pass` + locked IDs passing in expected mode; `P17` expected
  28/28 (exit 0), buggy 8/28 (exit 1) with passing IDs exactly the 8 POS controls; `ratchet`
  locked IDs stay passing and `fixed ≥ ratchet.min_addendum_fixed`.
  [scripts/audit_gate/run_gate.py:evaluate_addendum_report]
  [scripts/audit_gate/manifest.json:addendum]
- `run_gate.py` format-version wrappers — `render_gate_wrapper` / `write_gate_wrapper`
  (`sh` `exec` wrapper, chmod 0755; pure-passthrough uses a bash shebang) append `--format-version N` only to `count`/`merge`
  invocations lacking an explicit `--format-version` (also detects `--format-version=`);
  `gate_wrapper_paths` names them `gate_bin_v2`/`gate_bin_v2_dbg` (or
  `gate_bin_passthrough[_dbg]`, `gate_bin_v{N}[_dbg]`);
  `verify_v2_wrapper_on_real_binary` self-checks default count/merge pin to v2, explicit
  `--format-version 3` passes through, and non-count/merge rc+stdout equal direct invocation.
  [scripts/audit_gate/run_gate.py:render_gate_wrapper]
  [scripts/audit_gate/run_gate.py:gate_wrapper_paths]
  [scripts/audit_gate/run_gate.py:verify_v2_wrapper_on_real_binary]
- `run_gate.py:build_pyo3_venv` — offline isolated venv (`venv --without-pip`): either
  `cargo build --release` of `pyo3/Cargo.toml` (with `PYO3_PYTHON`) and copy
  `libpyrustkmer.so` → `site-packages/pyrustkmer.so`, extract exactly one
  `pyrustkmer-*.whl`/`rustkmer-*.whl` from `--pyo3-wheel-dir` via `zipfile`, or copy a
  prebuilt `.so` from `--pyo3-so` into site-packages (no cargo build; cargo runs only when
  both wheel-dir and so are absent); asserts
  `pyrustkmer` imports from inside the venv prefix. `libpython_env` prepends the base
  interpreter's `sysconfig LIBDIR` to `LD_LIBRARY_PATH`; `resolve_venv_python` keeps the
  venv symlink un-resolved so `pyvenv.cfg` stays discoverable.
  [scripts/audit_gate/run_gate.py:build_pyo3_venv]
  [scripts/audit_gate/run_gate.py:libpython_env]
  [scripts/audit_gate/run_gate.py:resolve_venv_python]
- `run_gate.py` native v3 leg — runs repo `tests/test_v3_contract.py` with the venv Python
  against the REAL unwrapped release/debug binaries; requires rc 0, `summary.ok`,
  `skipped == 0`, `tests_run >= 6`; results merged into the gate summary (`v3_native`).
  [scripts/audit_gate/run_gate.py:main]
- `manifest.json` — pinned contract data: `sha256` pins; `audit` (19 checks: 16 defect IDs,
  3 control IDs); `addendum` (28 healthy checks: 8 POS IDs, 20 defect IDs); `ratchet`
  (`min_audit_fixed=16`, `min_addendum_fixed=20`, `locked_fixed_audit_ids` all 16,
  `locked_fixed_addendum_ids` all 20); `phases.P15/P16` required-fix sets, `phases.P17`
  `all_green`. [scripts/audit_gate/manifest.json:ratchet]
  [scripts/audit_gate/manifest.json:phases]
- Subdirectories:
  - `upstream/`: [./upstream/EGM.md](./upstream/EGM.md) — SHA-256-pinned upstream audit
    reproduction suites (`reproduce_audit.py`, `reproduce_addendum_bugs.py`) producing the
    evidence JSON this gate evaluates.

## Invariants
- Upstream scripts and the C11 patch are immutable inputs: SHA-256 verified on every run;
  the gate refuses to run modified files, and the patch is applied only to a temporary copy.
  [scripts/audit_gate/run_gate.py:verify_upstream_integrity]
  [scripts/audit_gate/run_gate.py:apply_c11_patch]
- Healthy evidence shapes are exact: audit 19 checks / addendum 28 checks per mode, unique
  ID sets equal to the manifest unions, summary counters equal item-level tallies, addendum
  exit code equals `0 iff failed==0 else 1`, and `pyo3_probe_rc == 0` (a failed probe emits
  `PYO3_PROBE_EXECUTED` and drops the count — treated as unhealthy).
  [scripts/audit_gate/run_gate.py:evaluate_audit_report]
  [scripts/audit_gate/run_gate.py:evaluate_addendum_report]
- All 11 positive controls (3 audit `control` items + 8 `POS_*`) must pass in every phase
  and both addendum modes. [scripts/audit_gate/run_gate.py:evaluate_audit_report]
  [scripts/audit_gate/run_gate.py:evaluate_addendum_report]
- Ratchet is monotonic: IDs in `ratchet.locked_fixed_*` must never regress; when a PR fixes
  a defect, add its ID and bump the `min_*_fixed` totals — never remove locked IDs to make
  CI pass. [scripts/audit_gate/manifest.json:ratchet]
  [scripts/audit_gate/run_gate.py:evaluate_audit_report]
- Wrapper transparency: version injection touches only `count`/`merge` without an explicit
  `--format-version`; everything else must preserve exit code and stdout exactly, verified
  against the real binary before upstream scripts run when the injected version is exactly
  `"2"` (passthrough / other versions are not self-checked).
  [scripts/audit_gate/run_gate.py:render_gate_wrapper]
  [scripts/audit_gate/run_gate.py:verify_v2_wrapper_on_real_binary]
- The venv Python path must not be symlink-resolved (`pyvenv.cfg` discovery), and the
  imported `pyrustkmer` must live inside the isolated venv prefix.
  [scripts/audit_gate/run_gate.py:resolve_venv_python]
  [scripts/audit_gate/run_gate.py:build_pyo3_venv]
- Native v3 invariants run on the real, unwrapped binaries with 0 skips and ≥6 tests —
  v2 wrapper pinning must not mask v3 regressions.
  [scripts/audit_gate/run_gate.py:main]

## Side Effects
- Builds via cargo unless `--skip-cargo-build`/explicit bins: `cargo build --release` and
  `cargo build` at repo root, plus `cargo build --release` of `pyo3/Cargo.toml`; locates
  target dirs via `cargo metadata --no-deps`.
  [scripts/audit_gate/run_gate.py:main]
  [scripts/audit_gate/run_gate.py:cargo_target_dir]
- Creates the gate work dir (temp by default), patched addendum copy, `pyo3_venv`,
  executable wrapper scripts (chmod 0755), wrapper self-check fixtures, and per-suite
  output dirs; runs `git apply` in the patched copy and `git rev-parse --show-toplevel`
  for repo-root discovery. [scripts/audit_gate/run_gate.py:main]
  [scripts/audit_gate/run_gate.py:apply_c11_patch]
  [scripts/audit_gate/run_gate.py:write_gate_wrapper]
- Spawns child processes with `LD_LIBRARY_PATH` augmented by the base Python's LIBDIR:
  `upstream/reproduce_audit.py`, the patched addendum in `expected` and `buggy` modes
  (with `--worktree <repo_root>` for read-only source assertions), and
  `tests/test_v3_contract.py`; also runs `jellyfish` discovery (`~/.local/bin` or PATH).
  [scripts/audit_gate/run_gate.py:main]
  [scripts/audit_gate/run_gate.py:libpython_env]
  [scripts/audit_gate/run_gate.py:find_jellyfish]
- Writes the gate summary JSON to `--report-json` (`phase`, `ok`, `errors`,
  `gate_wrapper_format_version`, `stats`, `v3_native`, `work_dir`) and prints it to stdout.
  [scripts/audit_gate/run_gate.py:main]

## Verification
- Run: `python3 -m unittest discover -s scripts/audit_gate/tests`
- Full gate (record only): `python3 scripts/audit_gate/run_gate.py --phase ratchet`
