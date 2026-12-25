#!/usr/bin/env bash
# Cross-platform version sync helper for rustkmer five-source versioning.
# Usage:
#   ./scripts/sync_versions.sh <X.Y.Z>   # set all versions to X.Y.Z
#   ./scripts/sync_versions.sh          # align pyo3/Bioconda to root Cargo.toml version
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

TARGET_VERSION="${1:-}"

python3 - "$ROOT_DIR" "$TARGET_VERSION" <<'PY'
import re
import sys
import tomllib
from pathlib import Path

root = Path(sys.argv[1])
arg_v = sys.argv[2]

cargo_path = root / "Cargo.toml"
cargo_text = cargo_path.read_text(encoding="utf-8")
cur = tomllib.loads(cargo_text)["package"]["version"]
new = arg_v or cur

if arg_v and not re.fullmatch(r"\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?", new):
    raise SystemExit(f"invalid semver version: {new!r}")

def replace_pkg_version(text: str, version: str) -> str:
    # Replace first `version = "..."` inside [package] block only.
    m = re.search(r'(?m)^\[package\]\s*$', text)
    if not m:
        raise SystemExit("no [package] section found")
    rest = text[m.end():]
    new_rest, n = re.subn(r'(?m)^version\s*=\s*"[^"]+"', f'version = "{version}"', rest, count=1)
    if n != 1:
        raise SystemExit("package version line not found")
    return text[:m.end()] + new_rest

cargo_text = replace_pkg_version(cargo_text, new)
cargo_path.write_text(cargo_text, encoding="utf-8")

pyo3_cargo = root / "pyo3" / "Cargo.toml"
ptext = replace_pkg_version(pyo3_cargo.read_text(encoding="utf-8"), new)
ptext, n_dep = re.subn(
    r'(?m)^(rustkmer\s*=\s*\{\s*path\s*=\s*"\.\."\s*,\s*version\s*=\s*")[^"]+("\s*\}\s*)$',
    lambda m: m.group(1) + new + m.group(2),
    ptext,
)
if n_dep != 1:
    raise SystemExit("expected exactly one rustkmer path dependency line with version in pyo3/Cargo.toml")
pyo3_cargo.write_text(ptext, encoding="utf-8")

# pyproject.toml intentionally uses dynamic = ["version"] resolved by maturin from pyo3/Cargo.toml.
pyproject = root / "pyo3" / "pyproject.toml"
py_text = pyproject.read_text(encoding="utf-8")
if 'dynamic = ["version"]' not in py_text and 'dynamic = ["version"]'.replace('"', "'") not in py_text:
    raise SystemExit("pyo3/pyproject.toml must declare dynamic = [\"version\"]")

meta = root / "packaging" / "bioconda" / "meta.yaml"
mtext = meta.read_text(encoding="utf-8")
mtext = re.sub(r'(?m)^(\s*version:\s*)"[^"]+"', lambda m: f'{m.group(1)}"{new}"', mtext, count=1)
mtext = re.sub(r'(?m)^(\s*rev:\s*)v\S+', lambda m: f"{m.group(1)}v{new}", mtext, count=1)
meta.write_text(mtext, encoding="utf-8")
print(f"synced Cargo.toml, pyo3/Cargo.toml and Bioconda meta.yaml to {new}; pyproject uses dynamic version")
PY

cargo check --offline --lib --quiet
(cd pyo3 && cargo check --offline --lib --quiet)
python3 scripts/ci/check_version_sync.py --allow-missing-tag
