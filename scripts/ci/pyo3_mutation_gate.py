#!/usr/bin/env python3
"""Phase 17 mutation-RED gate for PyO3 database contract tests.

Injects three canonical mutants into `pyo3/src/database.rs` one at a time:
  1. `query_exact` returned count + 1;
  2. `query_prefix` always returns an empty match dict;
  3. `dump` emits a constant DNA key string for every record.

Each mutant rebuilds a release wheel, installs it with `--force-reinstall --no-deps`
into an isolated venv and runs `tests/test_p17_contract.py`. A mutant is KILLED iff
pytest exits non-zero; if any mutant survives (`rc == 0`) the gate exits 1.
Always restores `database.rs` byte-for-byte (verified via SHA-256).
"""

from __future__ import annotations

import argparse
from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]
DB_RS = ROOT / "pyo3" / "src" / "database.rs"


@dataclass(frozen=True)
class Mutant:
    name: str
    anchor: str
    replacement: str


MUTANTS = [
    Mutant(
        name="query_exact_count_plus_one",
        anchor=(
            "let count = self\n"
            "            .reader\n"
            "            .query_kmer(kmer)\n"
            "            .map_err(py_invalid)?\n"
            "            .unwrap_or(0);"
        ),
        replacement=(
            "let count = self\n"
            "            .reader\n"
            "            .query_kmer(kmer)\n"
            "            .map_err(py_invalid)?\n"
            "            .unwrap_or(0) + 1;"
        ),
    ),
    Mutant(
        name="query_prefix_always_empty",
        anchor=(
            "    fn query_prefix(&self, prefix: &str) -> PyResult<PyPrefixQueryResult> {\n"
            "        self.prefix_result_for(prefix)\n"
            "    }"
        ),
        replacement=(
            "    fn query_prefix(&self, prefix: &str) -> PyResult<PyPrefixQueryResult> {\n"
            "        let _ = prefix;\n"
            "        Ok(PyPrefixQueryResult {\n"
            "            matches: HashMap::new(), start_index: 0, end_index: 0, block_size: 0,\n"
            "            is_sorted: true, total_matches: 0, query_time_ms: 0,\n"
            "        })\n"
            "    }"
        ),
    ),
    Mutant(
        name="dump_constant_string",
        anchor="kmer: decode_kmer_u128(entry.kmer, k),",
        replacement='kmer: "AAAAA".to_string(),',
    ),
]


def apply_mutation(source: str, mutant: Mutant) -> str:
    occurrences = source.count(mutant.anchor)
    if occurrences != 1:
        raise RuntimeError(
            f"Mutation anchor for {mutant.name} must appear exactly once, found {occurrences}"
        )
    return source.replace(mutant.anchor, mutant.replacement, 1)


def _venv_python(venv_dir: Path) -> str:
    for candidate in (venv_dir / "bin" / "python", venv_dir / "Scripts" / "python.exe"):
        if candidate.exists():
            return str(candidate)
    raise RuntimeError(f"No python executable in venv {venv_dir}")


def _maturin_bin(venv_dir: Path) -> str:
    for candidate in (venv_dir / "bin" / "maturin", venv_dir / "Scripts" / "maturin.exe"):
        if candidate.exists():
            return str(candidate)
    found = shutil.which("maturin")
    if found:
        return found
    raise RuntimeError(f"maturin not found in {venv_dir} or PATH")


def _install_wheel(py_bin: str, venv_dir: Path, wheel: Path, offline: bool) -> None:
    pip_check = subprocess.run(
        [py_bin, "-m", "pip", "--version"], capture_output=True, text=True
    )
    if pip_check.returncode == 0:
        cmd = [
            py_bin, "-m", "pip", "install",
            "--force-reinstall", "--no-deps", "--no-index", str(wheel),
        ]
        subprocess.run(cmd, check=True, capture_output=True, text=True)
        return
    uv = shutil.which("uv") or "/home/forrest/.local/bin/uv"
    cmd = [
        uv, "pip", "install", "--python", py_bin,
        "--reinstall", "--no-deps", str(wheel),
    ]
    env = dict(os.environ)
    if offline:
        env["UV_OFFLINE"] = "1"
    subprocess.run(cmd, check=True, capture_output=True, text=True, env=env)


def run_gate(venv_dir: Path, work_dir: Path, offline: bool = True) -> dict:
    original_bytes = DB_RS.read_bytes()
    original_sha = hashlib.sha256(original_bytes).hexdigest()
    py_bin = _venv_python(venv_dir)
    maturin = _maturin_bin(venv_dir)

    cargo_env = dict(os.environ)
    if offline:
        cargo_env["CARGO_NET_OFFLINE"] = "true"
    # Fast deterministic rebuild per mutant (override slow LTO for mutation loop only).
    cargo_env["CARGO_PROFILE_RELEASE_LTO"] = "false"
    cargo_env["CARGO_PROFILE_RELEASE_CODEGEN_UNITS"] = "16"

    results = []
    try:
        for mutant in MUTANTS:
            mutated = apply_mutation(original_bytes.decode("utf-8"), mutant)
            DB_RS.write_bytes(mutated.encode("utf-8"))
            t0 = time.time()
            wheel_out = work_dir / f"wheels_{mutant.name}"
            if wheel_out.exists():
                shutil.rmtree(wheel_out)
            wheel_out.mkdir(parents=True)

            build = subprocess.run(
                [maturin, "build", "--release", "--out", str(wheel_out)],
                cwd=str(ROOT / "pyo3"),
                env=cargo_env,
                capture_output=True,
                text=True,
                timeout=600,
            )
            if build.returncode != 0:
                raise RuntimeError(
                    f"Mutant {mutant.name} failed to compile (invalid mutant):\n"
                    f"{build.stdout[-3000:]}\n{build.stderr[-3000:]}"
                )
            wheels = sorted(wheel_out.glob("rustkmer-*.whl"), key=lambda p: p.stat().st_mtime)
            if not wheels:
                wheels = sorted(
                    (w for w in wheel_out.glob("pyrustkmer-*.whl") if not w.name.endswith("-py3-none-any.whl")),
                    key=lambda p: p.stat().st_mtime,
                )
            if not wheels:
                raise RuntimeError(f"No wheel produced for mutant {mutant.name}")
            _install_wheel(py_bin, venv_dir, wheels[-1], offline)

            pytest_proc = subprocess.run(
                [py_bin, "-m", "pytest", "tests/test_p17_contract.py", "-q", "--tb=short"],
                cwd=str(ROOT / "pyo3"),
                env=cargo_env,
                capture_output=True,
                text=True,
                timeout=300,
            )
            elapsed = round(time.time() - t0, 2)
            killed = pytest_proc.returncode != 0
            results.append({
                "mutant": mutant.name,
                "pytest_rc": pytest_proc.returncode,
                "killed": killed,
                "elapsed_s": elapsed,
                "tail": "\n".join(pytest_proc.stdout.strip().splitlines()[-8:]),
            })
            status = "KILLED" if killed else "SURVIVED"
            print(f"[mutation] {mutant.name}: {status} (pytest rc={pytest_proc.returncode}, {elapsed}s)")
            if not killed:
                print(pytest_proc.stdout[-4000:])
                print(pytest_proc.stderr[-2000:])
    finally:
        DB_RS.write_bytes(original_bytes)
        restored_sha = hashlib.sha256(DB_RS.read_bytes()).hexdigest()
        if restored_sha != original_sha:
            raise RuntimeError("CRITICAL: database.rs SHA-256 did not restore after mutation gate")
        print(f"[mutation] source restored byte-identical sha256={restored_sha[:16]}...")

    killed_count = sum(1 for r in results if r["killed"])
    summary = {"killed": killed_count, "total": len(MUTANTS), "results": results}
    if killed_count != len(MUTANTS):
        raise RuntimeError(f"Mutation gate failed: only {killed_count}/{len(MUTANTS)} mutants killed")
    return summary


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--venv", default=None, help="Existing venv with maturin, pytest, numpy")
    parser.add_argument("--work-dir", default=None)
    parser.add_argument("--no-offline", action="store_true", help="Allow cargo online fetching")
    args = parser.parse_args()

    tmp_ctx = None
    if args.work_dir:
        work_dir = Path(args.work_dir)
        work_dir.mkdir(parents=True, exist_ok=True)
    else:
        tmp_ctx = tempfile.TemporaryDirectory(prefix="rk_mut_gate_")
        work_dir = Path(tmp_ctx.name)

    venv_dir = Path(args.venv) if args.venv else work_dir / "venv"
    if not (venv_dir / "bin" / "python").exists() and not (venv_dir / "Scripts" / "python.exe").exists():
        subprocess.run([sys.executable, "-m", "venv", str(venv_dir)], check=True)
        py_bin = _venv_python(venv_dir)
        subprocess.run(
            [py_bin, "-m", "pip", "install", "maturin>=1.0,<2.0", "pytest>=7.0", "numpy"],
            check=True,
        )

    try:
        summary = run_gate(venv_dir, work_dir, offline=not args.no_offline)
        print(json.dumps(summary, indent=2))
        return 0
    except Exception as exc:  # noqa: BLE001
        print(f"[mutation] FAILED: {exc}", file=sys.stderr)
        return 1
    finally:
        if tmp_ctx is not None:
            tmp_ctx.cleanup()


if __name__ == "__main__":
    sys.exit(main())
