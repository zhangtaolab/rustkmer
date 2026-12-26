#!/usr/bin/env python3
"""Pinned audit reproduction gate runner for rustkmer (stdlib only).

Locks the two original upstream audit scripts by SHA-256, applies the single
registered 2-line C11 patch in a temporary copy (never mutating upstream),
runs both scripts against real release/debug binaries and a freshly built
PyO3 extension in an isolated venv, and checks exact per-phase invariants.

Exit codes:
  0: gate assertions passed
  1: gate assertions failed (bugs still present or controls broken)
  2: setup / integrity error (hash mismatch, build failure, missing binary)
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import sysconfig
import tempfile
import struct
import zipfile


class GateSetupError(RuntimeError):
    """Infrastructure, build, or integrity failure (exit code 2)."""


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def load_manifest(gate_dir: Path) -> dict:
    mpath = gate_dir / "manifest.json"
    if not mpath.is_file():
        raise GateSetupError(f"missing manifest: {mpath}")
    try:
        return json.loads(mpath.read_text(encoding="utf-8"))
    except json.JSONDecodeError as e:
        raise GateSetupError(f"invalid manifest JSON: {e}") from e


def verify_upstream_integrity(gate_dir: Path, manifest: dict) -> None:
    for rel, expected_sha in manifest["sha256"].items():
        p = gate_dir / rel
        if not p.is_file():
            raise GateSetupError(f"missing pinned file: {p}")
        actual = sha256_file(p)
        if actual != expected_sha:
            raise GateSetupError(
                f"SHA-256 mismatch for {rel}: expected {expected_sha}, got {actual} "
                "(refusing to run modified upstream scripts or patch)"
            )


def apply_c11_patch(gate_dir: Path, work_dir: Path) -> Path:
    """Apply the registered patch to a temporary copy; return patched script path."""
    dest_dir = work_dir / "patched_addendum"
    dest_dir.mkdir(parents=True, exist_ok=True)
    dest = dest_dir / "reproduce_addendum_bugs.py"
    shutil.copyfile(gate_dir / "upstream" / "reproduce_addendum_bugs.py", dest)
    patch_path = (gate_dir / "c11_dna_decode.patch").resolve()
    r = subprocess.run(
        ["git", "apply", "--whitespace=nowarn", str(patch_path)],
        cwd=str(dest_dir),
        capture_output=True,
        text=True,
    )
    if r.returncode != 0:
        raise GateSetupError(f"failed to apply C11 patch: {r.stderr.strip()}")
    # Sanity check: upstream original must still be untouched (SHA verified).
    return dest


def resolve_venv_python(path: Path) -> Path:
    """Return absolute path to a venv python WITHOUT dereferencing its symlink.

    Python locates a virtualenv via pyvenv.cfg next to the invoked executable
    path; resolving bin/python -> /usr/bin/python3 would discard the venv.
    """
    return Path(os.path.abspath(os.fspath(path)))


def normalize_phase(phase: str, require_all_green: bool) -> str:
    if require_all_green:
        return "P17"
    if phase == "all":
        return "P17"
    return phase


def evaluate_audit_report(
    report: dict, manifest: dict, phase: str, ratchet_cfg: dict | None = None
) -> tuple[list[str], dict]:
    errors: list[str] = []
    acfg = manifest["audit"]
    checks = report.get("checks")
    summary = report.get("summary") or {}
    if not isinstance(checks, list):
        return ["audit JSON missing 'checks' list"], {}

    defect_ids = set(acfg["defect_ids"])
    control_ids = set(acfg["control_ids"])
    got_ids = [c.get("id") for c in checks]
    if len(checks) != acfg["total_checks"] or summary.get("total_checks") != acfg["total_checks"]:
        errors.append(
            f"audit expected {acfg['total_checks']} checks, got len={len(checks)} summary={summary.get('total_checks')}"
        )
    if len(set(got_ids)) != len(got_ids) or set(got_ids) != (defect_ids | control_ids):
        errors.append("audit check IDs do not match pinned ID set exactly")

    by_id = {c.get("id"): c for c in checks}
    n_defect = sum(1 for c in checks if c.get("kind") == "defect")
    n_ctrl = sum(1 for c in checks if c.get("kind") == "control")
    defects_confirmed = sum(1 for c in checks if c.get("kind") == "defect" and c.get("reproduced") is True)
    controls_passed = sum(1 for c in checks if c.get("kind") == "control" and c.get("reproduced") is True)

    if summary.get("defect_checks_total") != n_defect or n_defect != len(defect_ids):
        errors.append(f"audit defect_checks_total mismatch: summary={summary.get('defect_checks_total')} actual={n_defect}")
    if summary.get("control_checks_total") != n_ctrl or n_ctrl != len(control_ids):
        errors.append(f"audit control_checks_total mismatch: summary={summary.get('control_checks_total')} actual={n_ctrl}")
    if summary.get("defects_confirmed") != defects_confirmed:
        errors.append("audit summary.defects_confirmed disagrees with item checks")
    if summary.get("controls_passed") != controls_passed:
        errors.append("audit summary.controls_passed disagrees with item checks")

    for cid in sorted(control_ids):
        if by_id.get(cid, {}).get("reproduced") is not True:
            errors.append(f"audit positive control failed: {cid}")

    fixed_ids = {cid for cid in defect_ids if by_id.get(cid, {}).get("reproduced") is False}
    ratchet_cfg = ratchet_cfg or {}

    if phase == "baseline":
        if fixed_ids:
            errors.append(f"baseline expected all 16 defects reproduced, but unexpectedly fixed={sorted(fixed_ids)}")
    elif phase in ("P15", "P16"):
        req = set(manifest["phases"][phase]["audit_required_false"]) | set(ratchet_cfg.get("locked_fixed_audit_ids", []))
        still = sorted(cid for cid in req if by_id.get(cid, {}).get("reproduced") is not False)
        if still:
            errors.append(f"audit defects still reproduced (required False) for {phase}: {still}")
    elif phase == "P17":
        remaining = sorted(defect_ids - fixed_ids)
        if remaining:
            errors.append(f"audit defects still reproduced (require all-green): {remaining}")
    elif phase == "ratchet":
        locked = set(ratchet_cfg.get("locked_fixed_audit_ids", []))
        still = sorted(cid for cid in locked if by_id.get(cid, {}).get("reproduced") is not False)
        if still:
            errors.append(f"audit locked-fixed defects regressed: {still}")
        min_fixed = int(ratchet_cfg.get("min_audit_fixed", 0))
        if len(fixed_ids) < min_fixed:
            errors.append(f"audit ratchet requires >= {min_fixed} fixed defects, observed {len(fixed_ids)}")

    return errors, {
        "audit_fixed_defects": len(fixed_ids),
        "audit_controls_passed": controls_passed,
    }


def evaluate_addendum_report(
    expected: dict,
    expected_rc: int,
    buggy: dict,
    buggy_rc: int,
    manifest: dict,
    phase: str,
    ratchet_cfg: dict | None = None,
) -> tuple[list[str], dict]:
    errors: list[str] = []
    dcfg = manifest["addendum"]
    pos_ids = set(dcfg["positive_control_ids"])
    defect_ids = set(dcfg["defect_ids"])
    total_expected = dcfg["healthy_total_checks"]
    ratchet_cfg = ratchet_cfg or {}

    parsed: dict[str, dict[str, bool]] = {}
    for label, rep, rc in (("expected", expected, expected_rc), ("buggy", buggy, buggy_rc)):
        checks = rep.get("checks") if isinstance(rep, dict) else None
        artifacts = rep.get("artifacts") if isinstance(rep, dict) else {}
        if not isinstance(checks, list):
            errors.append(f"ADDENDUM {label} JSON missing checks list")
            parsed[label] = {}
            continue
        passed = sum(1 for c in checks if c.get("pass") is True)
        failed = sum(1 for c in checks if c.get("pass") is False)
        total = rep.get("total_checks")
        if total != total_expected or len(checks) != total_expected:
            errors.append(
                f"ADDENDUM {label} unhealthy check count: total_checks={total} len={len(checks)} (expected {total_expected}; "
                "did PyO3 probe fail/exit early?)"
            )
        ids = [c.get("id") for c in checks]
        if len(set(ids)) != len(ids) or set(ids) != (pos_ids | defect_ids):
            errors.append(f"ADDENDUM {label} check IDs mismatch (PYO3_PROBE_EXECUTED present or items missing)")
        if rep.get("passed") != passed or rep.get("failed") != failed or passed + failed != len(checks):
            errors.append(f"ADDENDUM {label} passed/failed summary inconsistent with items")
        expected_rc_val = 0 if (rep.get("failed") or 0) == 0 else 1
        if rc != expected_rc_val:
            errors.append(f"ADDENDUM {label} process exit {rc} inconsistent with failed={rep.get('failed')} (expected {expected_rc_val})")
        if artifacts.get("pyo3_probe_rc") != 0:
            errors.append(f"ADDENDUM {label} PyO3 probe failed rc={artifacts.get('pyo3_probe_rc')}")
        by_id = {c.get("id"): c for c in checks}
        for pid in sorted(pos_ids):
            if by_id.get(pid, {}).get("pass") is not True:
                errors.append(f"ADDENDUM {label} positive control failed: {pid}")
        parsed[label] = {str(c.get("id")): c.get("pass") is True for c in checks}

    exp_map = parsed.get("expected", {})
    bug_map = parsed.get("buggy", {})
    exp_fixed = {cid for cid in defect_ids if exp_map.get(cid) is True}
    bug_still_buggy = {cid for cid in defect_ids if bug_map.get(cid) is True}

    if phase == "baseline":
        if expected.get("passed") != 8 or expected.get("failed") != 20 or expected_rc != 1:
            errors.append(
                f"baseline expected ADDENDUM expected-mode 8/28 pass (failed=20, exit=1), got "
                f"{expected.get('passed')}/28 pass (failed={expected.get('failed')}, exit={expected_rc})"
            )
        if buggy.get("passed") != 28 or buggy.get("failed") != 0 or buggy_rc != 0:
            errors.append(
                f"baseline expected ADDENDUM buggy-mode 28/28 pass (exit=0), got "
                f"{buggy.get('passed')}/28 pass (exit={buggy_rc})"
            )
    elif phase in ("P15", "P16"):
        req = set(manifest["phases"][phase]["addendum_expected_required_pass"]) | set(
            ratchet_cfg.get("locked_fixed_addendum_ids", [])
        )
        not_passing = sorted(cid for cid in req if exp_map.get(cid) is not True)
        if not_passing:
            errors.append(f"ADDENDUM expected-mode items not passing for {phase}: {not_passing}")
    elif phase == "P17":
        if expected.get("passed") != 28 or expected.get("failed") != 0 or expected_rc != 0:
            errors.append(f"ADDENDUM all-green expected mode failed: passed={expected.get('passed')}")
        if buggy.get("passed") != 8 or buggy.get("failed") != 20 or buggy_rc != 1:
            errors.append(f"ADDENDUM all-green buggy mode failed: passed={buggy.get('passed')}")
        buggy_pass_ids = {cid for cid, ok in bug_map.items() if ok}
        if buggy_pass_ids != pos_ids:
            errors.append(f"ADDENDUM buggy-mode passing IDs not equal to 8 POS controls: {sorted(buggy_pass_ids)}")
    elif phase == "ratchet":
        locked = set(ratchet_cfg.get("locked_fixed_addendum_ids", []))
        missing = sorted(cid for cid in locked if exp_map.get(cid) is not True)
        if missing:
            errors.append(f"ADDENDUM locked-fixed defects regressed in expected mode: {missing}")
        min_fixed = int(ratchet_cfg.get("min_addendum_fixed", 0))
        if len(exp_fixed) < min_fixed:
            errors.append(f"ADDENDUM ratchet requires >= {min_fixed} fixed defects, observed {len(exp_fixed)}")

    return errors, {
        "addendum_fixed_defects": len(exp_fixed),
        "addendum_expected_passed": expected.get("passed"),
        "addendum_buggy_passed": buggy.get("passed"),
    }


def render_gate_wrapper(real_bin: str, inject_version: str | None = None) -> str:
    """Render a transparent exec wrapper for count/merge format-version pinning."""
    qbin = shlex.quote(str(real_bin))
    if inject_version is None:
        return f"#!/usr/bin/env bash\nexec {qbin} \"$@\"\n"
    qv = shlex.quote(str(inject_version))
    return (
        "#!/bin/sh\n"
        "if [ \"${1:-}\" = \"count\" ] || [ \"${1:-}\" = \"merge\" ]; then\n"
        "  _has_fv=0\n"
        "  for _a in \"$@\"; do\n"
        "    case \"$_a\" in --format-version|--format-version=*) _has_fv=1 ;; esac\n"
        "  done\n"
        f"  if [ \"$_has_fv\" = \"0\" ]; then exec {qbin} \"$@\" --format-version {qv}; fi\n"
        "fi\n"
        f"exec {qbin} \"$@\"\n"
    )


def write_gate_wrapper(real_bin: Path, out_path: Path, inject_version: str | None = None) -> Path:
    out_path.write_text(render_gate_wrapper(str(real_bin.resolve()), inject_version), encoding="utf-8")
    out_path.chmod(0o755)
    return out_path


def normalize_inject_version(raw: str | None) -> str | None:
    if raw is None or str(raw).strip().lower() in ("", "none", "passthrough", "off"):
        return None
    return str(raw).strip()


def gate_wrapper_paths(work_dir: Path, inject_version: str | None) -> tuple[Path, Path]:
    """Return wrapper paths (release/debug) per the §6.5-4 gate_bin_v2 naming contract."""
    ver = normalize_inject_version(inject_version)
    if ver is None:
        return work_dir / "gate_bin_passthrough", work_dir / "gate_bin_passthrough_dbg"
    if ver == "2":
        return work_dir / "gate_bin_v2", work_dir / "gate_bin_v2_dbg"
    return work_dir / f"gate_bin_v{ver}", work_dir / f"gate_bin_v{ver}_dbg"


def verify_v2_wrapper_on_real_binary(
    rel_wrapper: Path, dbg_wrapper: Path, real_rel: Path, child_env: dict, work_dir: Path
) -> None:
    """Self-check the §6.5-4 wrapper against the real binary before running upstream scripts."""
    chk_dir = work_dir / "wrapper_self_check"
    chk_dir.mkdir(parents=True, exist_ok=True)
    fa = chk_dir / "tiny.fa"
    fa.write_text(">r1\nACGTACGTACGTACGTACGTACGT\n>r2\nTTGCAACTGTACGTACGTACGTAC\n", encoding="utf-8")

    def run_or_setup(cmd: list[str]) -> subprocess.CompletedProcess:
        r = subprocess.run(cmd, env=child_env, capture_output=True, timeout=60)
        if r.returncode != 0:
            raise GateSetupError(f"wrapper self-check command failed rc={r.returncode}: {cmd}\n{r.stderr.decode(errors='replace')[-800:]}")
        return r

    def version_of(p: Path) -> int:
        b = p.read_bytes()
        if len(b) < 6 or b[:4] != b"RKDB":
            raise GateSetupError(f"wrapper output is not RKDB: {p}")
        return struct.unpack_from("<H", b, 4)[0]

    default_out = chk_dir / "default.rkdb"
    run_or_setup([str(rel_wrapper), "count", "-k", "11", "-i", str(fa), "-o", str(default_out)])
    if version_of(default_out) != 2:
        raise GateSetupError("gate_bin_v2 failed to pin default count output to format version 2")

    explicit_v3 = chk_dir / "explicit_v3.rkdb"
    run_or_setup([str(rel_wrapper), "count", "-k", "11", "-i", str(fa), "-o", str(explicit_v3), "--format-version", "3"])
    if version_of(explicit_v3) != 3:
        raise GateSetupError("gate_bin_v2 overrode an explicit --format-version 3 (must pass through)")

    merge_default = chk_dir / "merge_default.rkdb"
    run_or_setup([str(rel_wrapper), "merge", "-i", str(default_out), "-i", str(default_out), "-o", str(merge_default), "-q"])
    if version_of(merge_default) != 2:
        raise GateSetupError("gate_bin_v2 failed to pin default merge output to format version 2")

    # Debug wrapper also pins count to v2.
    dbg_default = chk_dir / "dbg_default.rkdb"
    run_or_setup([str(dbg_wrapper), "count", "-k", "11", "-i", str(fa), "-o", str(dbg_default)])
    if version_of(dbg_default) != 2:
        raise GateSetupError("gate_bin_v2_dbg failed to pin default count output to format version 2")

    # Non-count/merge exec transparency: exact exit code and stdout must equal direct binary invocation.
    missing = chk_dir / "missing_db.rkdb"
    direct = subprocess.run([str(real_rel), "query", str(missing), "ACGTACGTACG"], capture_output=True, timeout=30)
    wrapped = subprocess.run([str(rel_wrapper), "query", str(missing), "ACGTACGTACG"], capture_output=True, timeout=30)
    if direct.returncode != wrapped.returncode or direct.stdout != wrapped.stdout:
        raise GateSetupError(
            f"gate_bin_v2 altered passthrough behavior: rc {wrapped.returncode} vs {direct.returncode}"
        )


def run_checked(cmd: list[str], cwd: Path | None = None, env: dict | None = None, timeout: int = 900) -> subprocess.CompletedProcess:
    r = subprocess.run(cmd, cwd=str(cwd) if cwd else None, env=env, capture_output=True, text=True, timeout=timeout)
    if r.returncode != 0:
        raise GateSetupError(
            f"command failed (rc={r.returncode}): {' '.join(cmd)}\nstdout tail:\n{r.stdout[-1500:]}\nstderr tail:\n{r.stderr[-1500:]}"
        )
    return r


def cargo_target_dir(manifest_path: Path) -> Path:
    r = run_checked(
        ["cargo", "metadata", "--no-deps", "--format-version", "1", "--manifest-path", str(manifest_path)]
    )
    return Path(json.loads(r.stdout)["target_directory"])


def libpython_env(base_python: str) -> dict:
    env = dict(os.environ)
    r = subprocess.run(
        [base_python, "-c", "import sysconfig; print(sysconfig.get_config_var('LIBDIR') or '')"],
        capture_output=True,
        text=True,
    )
    libdir = r.stdout.strip()
    if libdir and Path(libdir).is_dir():
        cur = env.get("LD_LIBRARY_PATH", "")
        env["LD_LIBRARY_PATH"] = f"{libdir}:{cur}" if cur else libdir
    return env


def build_pyo3_venv(
    repo_root: Path,
    base_python: str,
    work_dir: Path,
    pyo3_wheel_dir: Path | None = None,
    pyo3_so: Path | None = None,
) -> tuple[Path, dict]:
    """Create an isolated venv containing the current commit's pyrustkmer extension.

    Returns (venv_python_path, child_process_env_with_ld_library_path).
    No network or pip install needed: wheels are plain zips unpacked directly
    into site-packages; cargo builds produce libpyrustkmer.so directly.
    """
    if pyo3_wheel_dir is None and pyo3_so is None:
        py_manifest = repo_root / "pyo3" / "Cargo.toml"
        env = libpython_env(base_python)
        env["PYO3_PYTHON"] = str(base_python)
        target_dir = cargo_target_dir(py_manifest)
        run_checked(
            ["cargo", "build", "--release", "--manifest-path", str(py_manifest)],
            env=env,
            timeout=1200,
        )
        candidate_so = target_dir / "release" / ("libpyrustkmer.dll" if os.name == "nt" else "libpyrustkmer.so")
        if not candidate_so.is_file():
            raise GateSetupError(f"built PyO3 shared library not found at {candidate_so}")
        pyo3_so = candidate_so

    venv_dir = work_dir / "pyo3_venv"
    run_checked([base_python, "-m", "venv", "--without-pip", str(venv_dir)], timeout=120)
    venv_python = venv_dir / ("Scripts/python.exe" if os.name == "nt" else "bin/python")
    purelib = Path(
        run_checked([str(venv_python), "-c", "import sysconfig; print(sysconfig.get_paths()['purelib'])"]).stdout.strip()
    )
    purelib.mkdir(parents=True, exist_ok=True)

    if pyo3_wheel_dir is not None:
        wheels = sorted(Path(pyo3_wheel_dir).glob("pyrustkmer-*.whl")) + sorted(
            Path(pyo3_wheel_dir).glob("rustkmer-*.whl")
        )
        if len(wheels) != 1:
            raise GateSetupError(f"expected exactly 1 wheel in {pyo3_wheel_dir}, found {[str(w) for w in wheels]}")
        with zipfile.ZipFile(wheels[0]) as zf:
            zf.extractall(purelib)
    else:
        assert pyo3_so is not None
        shutil.copyfile(pyo3_so, purelib / "pyrustkmer.so")

    child_env = libpython_env(base_python)
    r = subprocess.run(
        [str(venv_python), "-c", "import pyrustkmer, sys; assert pyrustkmer.__file__.startswith(sys.prefix), pyrustkmer.__file__; print(pyrustkmer.__file__)"],
        capture_output=True,
        text=True,
        env=child_env,
        timeout=60,
    )
    if r.returncode != 0:
        raise GateSetupError(f"pyrustkmer failed to import from isolated venv: {r.stderr.strip()}")
    return venv_python, child_env


def find_jellyfish(explicit: str | None) -> str:
    if explicit:
        p = Path(explicit)
        if not p.is_file():
            raise GateSetupError(f"--jellyfish path not found: {p}")
        return str(p.resolve())
    for cand in [Path.home() / ".local" / "bin" / "jellyfish"]:
        if cand.is_file():
            return str(cand)
    found = shutil.which("jellyfish")
    if not found:
        raise GateSetupError("jellyfish binary not found; pass --jellyfish explicitly")
    return found


def build_arg_parser() -> argparse.ArgumentParser:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--repo-root", type=Path, default=None)
    ap.add_argument("--phase", choices=["baseline", "ratchet", "P15", "P16", "P17", "all"], default="ratchet")
    ap.add_argument("--require-all-green", action="store_true", help="Equivalent to --phase P17")
    ap.add_argument("--work-dir", type=Path, default=None, help="Directory for gate artifacts (default: fresh temp dir)")
    ap.add_argument("--release-bin", type=Path, default=None)
    ap.add_argument("--debug-bin", type=Path, default=None)
    ap.add_argument("--skip-cargo-build", action="store_true", help="Do not run cargo build for CLI binaries")
    ap.add_argument("--py-bin", default=sys.executable, help="Base Python interpreter used to build/load PyO3")
    ap.add_argument("--pyo3-venv-python", type=Path, default=None, help="Reuse an existing venv python with pyrustkmer installed")
    ap.add_argument("--pyo3-wheel-dir", type=Path, default=None, help="Directory containing a built pyrustkmer wheel")
    ap.add_argument("--pyo3-so", type=Path, default=None, help="Prebuilt libpyrustkmer.so path")
    ap.add_argument("--jellyfish", default=None)
    ap.add_argument(
        "--inject-format-version",
        default="2",
        help="Pin count/merge lacking an explicit --format-version to version N via transparent gate_bin_v2 wrappers (default: 2 per §6.5-4; pass 'none' for pure passthrough)",
    )
    ap.add_argument("--report-json", type=Path, default=None, help="Write gate summary JSON here")
    return ap


def main() -> int:
    args = build_arg_parser().parse_args()

    gate_dir = Path(__file__).resolve().parent
    repo_root = args.repo_root.resolve() if args.repo_root else Path(
        run_checked(["git", "rev-parse", "--show-toplevel"], cwd=gate_dir).stdout.strip()
    )
    phase = normalize_phase(args.phase, args.require_all_green)
    work_dir = args.work_dir.resolve() if args.work_dir else Path(tempfile.mkdtemp(prefix="rk_audit_gate_"))
    work_dir.mkdir(parents=True, exist_ok=True)

    try:
        manifest = load_manifest(gate_dir)
        ratchet_cfg = manifest["ratchet"]
        verify_upstream_integrity(gate_dir, manifest)
        patched_addendum = apply_c11_patch(gate_dir, work_dir)
        jf = find_jellyfish(args.jellyfish)

        if args.release_bin:
            rel_bin = args.release_bin.resolve()
        else:
            if not args.skip_cargo_build:
                run_checked(["cargo", "build", "--release"], cwd=repo_root, timeout=1800)
            rel_bin = cargo_target_dir(repo_root / "Cargo.toml") / "release" / "rustkmer"
        if args.debug_bin:
            dbg_bin = args.debug_bin.resolve()
        else:
            if not args.skip_cargo_build:
                run_checked(["cargo", "build"], cwd=repo_root, timeout=1800)
            dbg_bin = cargo_target_dir(repo_root / "Cargo.toml") / "debug" / "rustkmer"
        if not rel_bin.is_file() or not dbg_bin.is_file():
            raise GateSetupError(f"missing binaries: release={rel_bin.exists()} debug={dbg_bin.exists()}")

        if args.pyo3_venv_python:
            venv_py = resolve_venv_python(args.pyo3_venv_python)
            child_env = libpython_env(str(args.py_bin))
        else:
            venv_py, child_env = build_pyo3_venv(
                repo_root,
                str(args.py_bin),
                work_dir,
                pyo3_wheel_dir=args.pyo3_wheel_dir.resolve() if args.pyo3_wheel_dir else None,
                pyo3_so=args.pyo3_so.resolve() if args.pyo3_so else None,
            )

        inject_ver = normalize_inject_version(args.inject_format_version)
        gate_rel_path, gate_dbg_path = gate_wrapper_paths(work_dir, inject_ver)
        gate_rel = write_gate_wrapper(rel_bin, gate_rel_path, inject_ver)
        gate_dbg = write_gate_wrapper(dbg_bin, gate_dbg_path, inject_ver)
        if inject_ver == "2":
            verify_v2_wrapper_on_real_binary(gate_rel, gate_dbg, rel_bin, child_env, work_dir)

        print(f"[gate] work_dir={work_dir}")
        print(f"[gate] phase={phase} release={rel_bin} debug={dbg_bin} py={venv_py}")

        audit_out = work_dir / "reproduce_audit_out"
        r_audit = subprocess.run(
            [
                sys.executable,
                str(gate_dir / "upstream" / "reproduce_audit.py"),
                "--binary",
                str(gate_rel),
                "--jellyfish",
                jf,
                "--py-python",
                str(venv_py),
                "--out",
                str(audit_out),
            ],
            env=child_env,
            capture_output=True,
            text=True,
            timeout=900,
        )
        audit_json_path = audit_out / "reproduction_results.json"
        if not audit_json_path.is_file():
            raise GateSetupError(f"reproduce_audit.py did not write JSON (rc={r_audit.returncode}): {r_audit.stderr[-1500:]}")
        audit_report = json.loads(audit_json_path.read_text(encoding="utf-8"))

        add_reports: dict[str, tuple[dict, int]] = {}
        for mode in ("expected", "buggy"):
            json_out = work_dir / f"addendum_{mode}.json"
            r_add = subprocess.run(
                [
                    sys.executable,
                    str(patched_addendum),
                    "--mode",
                    mode,
                    "--workdir",
                    str(work_dir / f"addendum_work_{mode}"),
                    "--rk-release",
                    str(gate_rel),
                    "--rk-debug",
                    str(gate_dbg),
                    "--python",
                    str(venv_py),
                    "--worktree",
                    str(repo_root),
                    "--json-out",
                    str(json_out),
                ],
                env=child_env,
                capture_output=True,
                text=True,
                timeout=900,
            )
            if not json_out.is_file():
                raise GateSetupError(
                    f"ADDENDUM {mode} crashed without writing JSON (rc={r_add.returncode}):\n{r_add.stderr[-2000:]}"
                )
            add_reports[mode] = (json.loads(json_out.read_text(encoding="utf-8")), r_add.returncode)

        exp_rep, exp_rc = add_reports["expected"]
        bug_rep, bug_rc = add_reports["buggy"]
        # Phase 20d: native RKDB v3 invariants run on the REAL, unwrapped binary with current PyO3.
        v3_script = repo_root / "tests" / "test_v3_contract.py"
        v3_report_path = work_dir / "v3_native_contract.json"
        if not v3_script.is_file():
            raise GateSetupError(f"native v3 invariant suite missing: {v3_script}")
        r_v3 = subprocess.run(
            [
                str(venv_py),
                str(v3_script),
                "--binary",
                str(rel_bin),
                "--debug-binary",
                str(dbg_bin),
                "--report-json",
                str(v3_report_path),
            ],
            cwd=str(repo_root),
            env=child_env,
            capture_output=True,
            text=True,
            timeout=600,
        )
        v3_summary: dict = {}
        if v3_report_path.is_file():
            v3_summary = json.loads(v3_report_path.read_text(encoding="utf-8"))
        v3_errors: list[str] = []
        if (
            r_v3.returncode != 0
            or not v3_summary.get("ok")
            or v3_summary.get("skipped", 1) != 0
            or v3_summary.get("tests_run", 0) < 6
        ):
            v3_errors.append(
                f"native v3 contract failed (rc={r_v3.returncode}, summary={v3_summary}): "
                f"{r_v3.stdout[-1500:]}\n{r_v3.stderr[-2500:]}"
            )

        e1, s1 = evaluate_audit_report(audit_report, manifest, phase, ratchet_cfg)
        e2, s2 = evaluate_addendum_report(exp_rep, exp_rc, bug_rep, bug_rc, manifest, phase, ratchet_cfg)
        all_errors = e1 + e2 + v3_errors
        summary = {
            "phase": phase,
            "ok": not all_errors,
            "errors": all_errors,
            "gate_wrapper_format_version": inject_ver,
            "stats": {**s1, **s2},
            "v3_native": v3_summary,
            "work_dir": str(work_dir),
        }
        if args.report_json:
            args.report_json.parent.mkdir(parents=True, exist_ok=True)
            args.report_json.write_text(json.dumps(summary, indent=2), encoding="utf-8")
        print(json.dumps(summary, indent=2))
        return 0 if not all_errors else 1
    except GateSetupError as e:
        print(f"[gate] SETUP ERROR: {e}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
