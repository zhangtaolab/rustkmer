#!/usr/bin/env bash
# LLVM source-based Rust line-coverage gate for pyo3/src (replaces the 4-line shim gate).
#
# Builds an instrumented `pyrustkmer` wheel (RUSTFLAGS="-C instrument-coverage"),
# installs it into an isolated venv, runs the full Python test suite with
# LLVM_PROFILE_FILE set (so fresh Python subprocesses also record profiles),
# verifies failures=0 errors=0 skipped=0 from junit XML, and asserts aggregate
# line coverage of pyo3/src/*.rs >= THRESHOLD (default 80).
set -euo pipefail

THRESHOLD=80
VENV_DIR=""
WORK_DIR=""
REUSE_VENV=0

while [[ $# -gt 0 ]]; do
    case "$1" in
        --threshold) THRESHOLD="$2"; shift 2 ;;
        --venv) VENV_DIR="$2"; shift 2 ;;
        --work-dir) WORK_DIR="$2"; shift 2 ;;
        --reuse-venv) REUSE_VENV=1; shift ;;
        *) echo "Unknown arg: $1" >&2; exit 2 ;;
    esac
done

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
if [[ -z "$WORK_DIR" ]]; then
    WORK_DIR="$(mktemp -d /tmp/rk_pyo3_cov.XXXXXX)"
fi
mkdir -p "$WORK_DIR"
if [[ -z "$VENV_DIR" ]]; then
    VENV_DIR="$WORK_DIR/venv"
fi

VENV_PY="$VENV_DIR/bin/python"
if [[ ! -x "$VENV_PY" ]]; then
    VENV_PY="$VENV_DIR/Scripts/python.exe"
fi

if [[ ! -x "$VENV_PY" ]]; then
    python -m venv "$VENV_DIR"
    VENV_PY="$VENV_DIR/bin/python"
    if [[ ! -x "$VENV_PY" ]]; then VENV_PY="$VENV_DIR/Scripts/python.exe"; fi
    "$VENV_PY" -m pip install --upgrade pip
    "$VENV_PY" -m pip install 'maturin>=1.0,<2.0' 'pytest>=7.0' numpy
fi

# Locate maturin binary (venv bin or PATH).
MATURIN="$VENV_DIR/bin/maturin"
if [[ ! -x "$MATURIN" ]]; then MATURIN="$VENV_DIR/Scripts/maturin.exe"; fi
if [[ ! -x "$MATURIN" ]]; then MATURIN="$(command -v maturin)"; fi

# Install helper into venv if missing and pip is available (CI path).
if ! "$VENV_PY" -c 'import pytest, numpy' 2>/dev/null; then
    if "$VENV_PY" -m pip --version >/dev/null 2>&1; then
        "$VENV_PY" -m pip install 'pytest>=7.0' numpy
    fi
fi

# Locate llvm-profdata and llvm-cov matching rustc.
HOST_TRIPLE="$(rustc -vV | sed -n 's/^host: //p')"
LLVM_BIN_DIR="$(rustc --print sysroot)/lib/rustlib/${HOST_TRIPLE}/bin"
LLVM_PROFDATA="${LLVM_PROFDATA:-$LLVM_BIN_DIR/llvm-profdata}"
LLVM_COV="${LLVM_COV:-$LLVM_BIN_DIR/llvm-cov}"
if [[ ! -x "$LLVM_PROFDATA" ]]; then LLVM_PROFDATA="$(command -v llvm-profdata)"; fi
if [[ ! -x "$LLVM_COV" ]]; then LLVM_COV="$(command -v llvm-cov)"; fi

echo "[cov] llvm-profdata=$LLVM_PROFDATA llvm-cov=$LLVM_COV venv=$VENV_DIR"

# Always ensure release CLI binary is up to date with current sources (used by PyCounter golden
# identity CLI arms and PyO3 v3 fixture tests). GitHub Actions cache restores target/release/rustkmer
# from older commits, so a mere `-x` check can leave a stale binary lacking new CLI flags/subcommands.
# Cargo's own fingerprint check skips compilation in milliseconds when nothing changed. Run before
# exporting RUSTFLAGS so the CLI is a normal non-instrumented binary.
(cd "$ROOT" && cargo build --release --locked --bin rustkmer)

WHEEL_DIR="$ROOT/pyo3/target/cov_wheels"
rm -rf "$WHEEL_DIR"
mkdir -p "$WHEEL_DIR"

export RUSTFLAGS="-C instrument-coverage"
export CARGO_PROFILE_RELEASE_LTO=false
export CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16
export CARGO_PROFILE_RELEASE_STRIP=none
export CARGO_NET_OFFLINE="${CARGO_NET_OFFLINE:-false}"

(cd "$ROOT/pyo3" && "$MATURIN" build --release --out "$WHEEL_DIR")
shopt -s nullglob
cov_whl_candidates=("$WHEEL_DIR"/rustkmer-*.whl "$WHEEL_DIR"/pyrustkmer-*.whl)
shopt -u nullglob
WHEEL=""
for cov_w in "${cov_whl_candidates[@]}"; do
  case "$cov_w" in
    *-py3-none-any.whl) continue ;;
  esac
  if [ -z "$WHEEL" ] || [ "$cov_w" -nt "$WHEEL" ]; then
    WHEEL="$cov_w"
  fi
done
if [ -z "$WHEEL" ]; then
  echo "[cov] ERROR: no compiled rustkmer wheel found in $WHEEL_DIR" >&2
  exit 2
fi

if "$VENV_PY" -m pip --version >/dev/null 2>&1; then
    "$VENV_PY" -m pip install --force-reinstall --no-deps "$WHEEL"
else
    uv pip install --python "$VENV_PY" --reinstall --no-deps "$WHEEL"
fi

SO_PATH="$("$VENV_PY" - <<'PY'
import pathlib
import pyrustkmer

init_or_so = pathlib.Path(pyrustkmer.__file__).resolve()
if init_or_so.suffix in (".so", ".pyd", ".dylib"):
    print(init_or_so)
else:
    pkg_dir = init_or_so.parent
    candidates = []
    for pat in ("pyrustkmer*.so", "pyrustkmer*.pyd", "pyrustkmer*.dylib", "*.so", "*.pyd", "*.dylib"):
        candidates.extend(sorted(pkg_dir.glob(pat)))
    assert candidates, f"No native .so/.pyd/.dylib found next to {init_or_so}"
    print(candidates[0].resolve())
PY
)"
echo "[cov] native extension binary: $SO_PATH"
VENV_REAL="$("$VENV_PY" -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$VENV_DIR")"
SO_REAL="$("$VENV_PY" -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$SO_PATH")"
case "$SO_REAL" in
    "$VENV_REAL"/*) ;;
    *) echo "[cov] ERROR: native binary not inside venv: $SO_REAL (venv $VENV_REAL)" >&2; exit 1 ;;
esac

PROF_DIR="$WORK_DIR/profraw"
rm -rf "$PROF_DIR"
mkdir -p "$PROF_DIR"
JUNIT="$WORK_DIR/pytest_junit.xml"

set +e
(cd "$ROOT/pyo3" && \
    LLVM_PROFILE_FILE="$PROF_DIR/cov_%p.profraw" \
    PATH="$ROOT/target/release:$PATH" \
    "$VENV_PY" -m pytest tests/ -q --tb=short --junitxml="$JUNIT")
PYTEST_RC=$?
set -e

"$VENV_PY" - "$JUNIT" <<'PY'
import sys
import xml.etree.ElementTree as ET

root = ET.parse(sys.argv[1]).getroot()
suites = [root] if root.tag == "testsuite" else list(root.iter("testsuite"))
tests = sum(int(s.attrib.get("tests", 0)) for s in suites)
failures = sum(int(s.attrib.get("failures", 0)) for s in suites)
errors = sum(int(s.attrib.get("errors", 0)) for s in suites)
skipped = sum(int(s.attrib.get("skipped", 0)) for s in suites)
print(f"[cov] junit summary: tests={tests} failures={failures} errors={errors} skipped={skipped}")
assert tests > 0, "no tests collected"
assert failures == 0 and errors == 0, f"pytest failures={failures} errors={errors}"
assert skipped == 0, f"pytest skipped={skipped} (zero-skip contract violated)"
PY
if [[ "$PYTEST_RC" -ne 0 ]]; then
    echo "[cov] pytest exited non-zero: $PYTEST_RC" >&2
    exit "$PYTEST_RC"
fi

# Merge profiles and compute exact pyo3/src line coverage from llvm-cov JSON export.
"$LLVM_PROFDATA" merge -sparse "$PROF_DIR"/cov_*.profraw -o "$PROF_DIR/merged.profdata"
"$LLVM_COV" report "$SO_PATH" -instr-profile="$PROF_DIR/merged.profdata" > "$WORK_DIR/llvm_cov_report.txt"
"$LLVM_COV" export -format=text "$SO_PATH" -instr-profile="$PROF_DIR/merged.profdata" > "$WORK_DIR/llvm_cov_export.json"

"$VENV_PY" - "$WORK_DIR/llvm_cov_export.json" "$ROOT/pyo3/src" "$THRESHOLD" <<'PY'
import json
import os
import sys

export_path, src_dir, threshold = sys.argv[1], os.path.realpath(sys.argv[2]), float(sys.argv[3])
data = json.load(open(export_path))
total_lines = 0
covered_lines = 0
rows = []
for file_cov in data["data"][0]["files"]:
    name = os.path.realpath(file_cov["filename"])
    if name.startswith(src_dir + os.sep) and name.endswith(".rs"):
        lines = file_cov["summary"]["lines"]
        total_lines += lines["count"]
        covered_lines += lines["covered"]
        pct = 100.0 * lines["covered"] / lines["count"] if lines["count"] else 100.0
        rows.append((os.path.relpath(name, src_dir), lines["covered"], lines["count"], pct))

rows.sort()
for rel, cov, cnt, pct in rows:
    print(f"  pyo3/src/{rel:<20} {cov:>5}/{cnt:<5} ({pct:5.1f}%)")
overall = 100.0 * covered_lines / total_lines if total_lines else 0.0
print(f"[cov] pyo3/src aggregate line coverage: {covered_lines}/{total_lines} = {overall:.2f}% (gate >= {threshold:.2f}%)")
if overall < threshold:
    sys.exit(1)
PY
