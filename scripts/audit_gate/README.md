# Audit Contract Gate (`scripts/audit_gate`)

Runs the two original audit reproduction scripts against the current repository **without modifying upstream assertions**, using SHA-256 pinning and a single registered compatibility patch.

## Why one patch (`C11`) is unavoidable

`upstream/reproduce_addendum_bugs.py` computes `decoded_pre = [hex_to_dna(h) for h in dp_k]` **before** the `or` short-circuit in `expected_hex_all`. Once `PyDatabase.dump()` correctly returns DNA strings (`AACTG`), `int("AACTG", 16)` raises an uncaught `ValueError` and crashes the script itself.

`c11_dna_decode.patch` adds only a 2-line DNA passthrough to `hex_to_dna`:

- Hex output (legacy `dump()`): still decoded by the original `int(h, 16)` path.
- DNA output (fixed `dump()`): passes through unchanged and satisfies `expected_hex_all`.

Nothing else in either upstream script is modified. Original files live untouched in `upstream/` and their SHA-256 hashes are verified on every run.

## Verified baseline numbers (`fd0fd2a`, patched script)

- `reproduce_audit.py`:
  - Always **exits 0** (it never uses exit code to report failures); writes `<--out>/reproduction_results.json`.
  - 19 checks total = **16 `kind="defect"`** + **3 `kind="control"`** (`D14` is reclassified to `control` dynamically).
  - At baseline: 16/16 defects `reproduced=true`, 3/3 controls `reproduced=true`.
- `reproduce_addendum_bugs.py` (patched):
  - **28 checks** when the PyO3 probe succeeds: **8 `POS_*` positive controls** (including `POS_PURE_PREFIX_x` and `POS_PURE_PREFIX_p`) + **20 defect checks**.
  - `PYO3_PROBE_EXECUTED` is only emitted on probe failure (early return → `total_checks` drops to 22). Therefore healthy-run checks assert `total_checks == 28` and `artifacts.pyo3_probe_rc == 0`.
  - Exit code is `0 iff failed == 0 else 1`.
  - Baseline: `--mode expected` → 8 passed / 20 failed / exit 1; `--mode buggy` → 28 passed / 0 failed / exit 0.

## Modes

- `--phase baseline`: asserts the exact baseline RED state above. Used to validate the gate runner itself on unmodified `dev`.
- `--phase ratchet` (**default; used by CI job `audit contract ratchet`**): strict, non-bypassable ratchet. Enforces:
  - exact check counts (19 and 28) and full PyO3 probe execution;
  - exit-code/JSON consistency;
  - all 11 positive controls (3 `control` + 8 `POS_*`) passing in every mode;
  - every ID in `manifest.json` `ratchet.locked_fixed_*` staying fixed;
  - at least `ratchet.min_audit_fixed` / `min_addendum_fixed` defects fixed.
- `--phase P15` / `P16` / `P17` / `--require-all-green`: milestone-level gates. `P17` (or `--require-all-green`) requires all 16 audit defects and all 20 ADDENDUM defects fixed (`expected` 28/28, `buggy` 8/28 with only the 8 `POS_*` passing).

## Updating the ratchet when a PR fixes defects

When a PR fixes a defect (verified by its `reproduced` flipping to `false` or ADDENDUM `expected` `pass` flipping to `true`), update `manifest.json` `ratchet`:

- Add its exact ID to `locked_fixed_audit_ids` and/or `locked_fixed_addendum_ids`.
- Bump `min_audit_fixed` / `min_addendum_fixed` to the new achieved totals.

Never remove an ID from `locked_fixed_*` to make CI pass.

## Running locally

```bash
# Full run (builds release/debug CLI and PyO3 .so via cargo, creates isolated venv offline)
python3 scripts/audit_gate/run_gate.py --phase ratchet

# Fast re-run reusing a prepared venv (no cargo build)
python3 scripts/audit_gate/run_gate.py --phase ratchet --skip-cargo-build \
  --pyo3-venv-python /tmp/rk_audit_gate_XXX/pyo3_venv/bin/python

# Unit tests for the gate runner itself
python3 -m unittest discover -s scripts/audit_gate/tests -v
```

Note: `--pyo3-venv-python` is intentionally **not** `Path.resolve()`d because `venv/bin/python` is a symlink and resolving it would strip the virtualenv's `pyvenv.cfg` context.

## v3 forward compatibility (Phase 20+)

`reproduce_audit.py` and `reproduce_addendum_bugs.py` hardcode the v2 binary layout (42B header, 20B records).

**Since Phase 20d the gate defaults to the v2 track (`--inject-format-version 2`)**: it writes `gate_bin_v2` and `gate_bin_v2_dbg` (POSIX `sh` `exec` wrappers) and passes them as `--binary`, `--rk-release`, and `--rk-debug` to the two upstream scripts. They append `--format-version 2` only to `count`/`merge` invocations lacking an explicit `--format-version` flag (`--format-version=...` also counts as explicit); every other subcommand and explicit version flag passes straight through via `exec` (preserving stdout, stderr, and exit code). `run_gate.py` self-verifies this contract against the real binary before running the upstream scripts. Pass `--inject-format-version none` for pure passthrough.

Because the upstream scripts run on the v2 track, `run_gate.py` also runs the **native v3 invariant suite** `tests/test_v3_contract.py` against the real, unwrapped release binary with the freshly built PyO3 extension in the isolated venv (requiring `0` skips, `0` failures, `0` errors). Equivalent v3 coverage additionally lives in `tests/rkdb_v3_contract_tests.rs`, `tests/rkdb_v3_reader_contract_tests.rs`, `tests/rkdb_v3_memory_contract_tests.rs`, `tests/rkdb_v3_provenance_tests.rs` and `pyo3/tests/test_v3_database_reader.py`.
