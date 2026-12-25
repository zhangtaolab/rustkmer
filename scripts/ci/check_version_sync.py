#!/usr/bin/env python3
"""Five-source version consistency and PyPI/Cargo manifest check (P2-5, §Phase 18 18b).

Sources checked:
  1. root `Cargo.toml` `[package].version` (crates.io / Cargo candidate; `Cargo.lock` cross-checked)
  2. `pyo3/Cargo.toml` `[package].version` (`rustkmer-pyo3` and `pyrustkmer.__version__` via
     `CARGO_PKG_VERSION`; `pyo3/Cargo.lock` cross-checked)
  3. PyPI `pyo3/pyproject.toml` version (`project.version` when static; when `"version"` is in
     `project.dynamic` it is resolved from `pyo3/Cargo.toml` `[package].version`, which is
     maturin's dynamic version source)
  4. Bioconda recipe `packaging/bioconda/meta.yaml` `package.version`
  5. Git tag without leading `v` (`--tag` or `GITHUB_REF_NAME` on tag builds; skipped in PR CI
     when `--allow-missing-tag` is passed and no tag is supplied)

Formal release `X.Y.Z`: all five must be strictly identical strings.
Prerelease (`0.6.0-rc.1` semver vs PEP 440 `0.6.0rc1` / `0.6.0.dev0`): normalized base version
must be equal and semver/PEP 440 prerelease tokens must normalize to the same PEP 440 form.

Pure Python stdlib only (`tomllib` from Python 3.11+).
"""
from __future__ import annotations

import argparse
import json
import re
import sys
import tomllib
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent.parent

BASE_RE = re.compile(r"^(\d+\.\d+\.\d+)(?:[-.]?(.*))?$")


def normalize_base_version(v: str) -> str:
    v = v.strip().lstrip("v")
    m = BASE_RE.match(v)
    if not m:
        raise ValueError(f"unrecognized version string: {v!r}")
    return m.group(1)


def to_pep440(v: str) -> str:
    """Convert a semver-ish or PEP 440-ish version string to canonical PEP 440 form."""
    v = v.strip().lstrip("v")
    m = BASE_RE.match(v)
    if not m:
        raise ValueError(f"unrecognized version string: {v!r}")
    base, tail = m.group(1), (m.group(2) or "").strip()
    if not tail:
        return base
    tail = tail.lstrip("-").strip()
    t = tail.lower()
    for sep in (".", "_"):
        if sep in t:
            head, num = t.split(sep, 1)
            if head in ("alpha", "a"):
                return f"{base}a{int(num)}"
            if head in ("beta", "b"):
                return f"{base}b{int(num)}"
            if head in ("rc", "pre", "preview"):
                return f"{base}rc{int(num)}"
            if head == "dev":
                return f"{base}.dev{int(num)}"
            raise ValueError(f"unsupported prerelease tag in {v!r}: {tail!r}")
    m2 = re.fullmatch(r"(alpha|beta|pre|dev|rc|a|b)(\d+)", t)
    if m2:
        kind, num = m2.group(1), int(m2.group(2))
        mapping = {"alpha": "a", "a": "a", "beta": "b", "b": "b", "rc": "rc", "pre": "rc", "dev": ".dev"}
        mapped = mapping[kind]
        return f"{base}{mapped}{num}"
    raise ValueError(f"unsupported prerelease tag in {v!r}: {tail!r}")


def versions_match(a: str, b: str) -> bool:
    """Formal versions require exact equality; prereleases use PEP 440 normalized equality."""
    a_clean = a.strip().lstrip("v")
    b_clean = b.strip().lstrip("v")
    formal_a = bool(re.fullmatch(r"\d+\.\d+\.\d+", a_clean))
    formal_b = bool(re.fullmatch(r"\d+\.\d+\.\d+", b_clean))
    if formal_a or formal_b:
        return a_clean == b_clean
    try:
        if normalize_base_version(a_clean) != normalize_base_version(b_clean):
            return False
        return to_pep440(a_clean) == to_pep440(b_clean)
    except ValueError:
        return False


def _lock_package_version(lock_path: Path, pkg_name: str) -> str | None:
    if not lock_path.is_file():
        return None
    text = lock_path.read_text(encoding="utf-8")
    pattern = re.compile(
        r'(?ms)^\[\[package\]\]\s*\nname = "' + re.escape(pkg_name) + r'"\s*\nversion = "([^"]+)"'
    )
    m = pattern.search(text)
    return m.group(1) if m else None


def read_bioconda_version(meta_path: Path) -> str:
    text = meta_path.read_text(encoding="utf-8")
    # Restrict to the top-level `package:` block (stop at next top-level key).
    lines = text.splitlines()
    in_pkg = False
    for line in lines:
        if re.match(r"^package\s*:\s*$", line):
            in_pkg = True
            continue
        if in_pkg and re.match(r"^\S", line):
            break
        if in_pkg:
            m = re.match(r'^\s+version\s*:\s*["\']?([^"\'\s#]+)["\']?\s*$', line)
            if m:
                return m.group(1)
    raise ValueError(f"could not find package.version in {meta_path}")


def collect_sources(root: Path) -> tuple[dict[str, str], list[str]]:
    errors: list[str] = []
    sources: dict[str, str] = {}

    cargo_toml = root / "Cargo.toml"
    root_pkg = tomllib.loads(cargo_toml.read_text(encoding="utf-8"))["package"]
    sources["root_cargo"] = root_pkg["version"]

    pyo3_pkg = tomllib.loads((root / "pyo3" / "Cargo.toml").read_text(encoding="utf-8"))["package"]
    sources["pyo3_cargo"] = pyo3_pkg["version"]
    pyo3_dep = pyo3_pkg.get("dependencies", {}).get("rustkmer", {})
    if isinstance(pyo3_dep, dict) and pyo3_dep.get("version") and pyo3_dep["version"] != root_pkg["version"]:
        errors.append(
            f"pyo3/Cargo.toml rustkmer path dependency version {pyo3_dep['version']} != root {root_pkg['version']}"
        )

    pyproject = tomllib.loads((root / "pyo3" / "pyproject.toml").read_text(encoding="utf-8"))["project"]
    if "version" in pyproject:
        sources["pypi_pyproject"] = str(pyproject["version"])
    elif "version" in pyproject.get("dynamic", []):
        # maturin resolves dynamic version from the Cargo package at manifest-path.
        sources["pypi_pyproject"] = pyo3_pkg["version"]
    else:
        errors.append("pyo3/pyproject.toml has neither static project.version nor dynamic=['version']")
        sources["pypi_pyproject"] = ""

    sources["bioconda_recipe"] = read_bioconda_version(root / "packaging" / "bioconda" / "meta.yaml")

    # Lockfile version cross-checks (P2-5: locks must not drift from manifests).
    for label, lock_rel, pkg in (
        ("Cargo.lock rustkmer", "Cargo.lock", "rustkmer"),
        ("pyo3/Cargo.lock rustkmer", "pyo3/Cargo.lock", "rustkmer"),
        ("pyo3/Cargo.lock rustkmer-pyo3", "pyo3/Cargo.lock", "rustkmer-pyo3"),
    ):
        lock_v = _lock_package_version(root / lock_rel, pkg)
        expected = sources["pyo3_cargo"] if pkg == "rustkmer-pyo3" else sources["root_cargo"]
        if lock_v != expected:
            errors.append(f"{label} lock version {lock_v} != manifest {expected}")

    return sources, errors


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--root", type=Path, default=REPO)
    ap.add_argument("--tag", default=None, help="git tag (with or without leading v); defaults to GITHUB_REF_NAME if tag-like")
    ap.add_argument("--allow-missing-tag", action="store_true", help="PR mode: allow omitting tag source (checks 4 file sources)")
    ap.add_argument("--require-tag", action="store_true", help="Require a tag source to be provided")
    args = ap.parse_args(argv)

    import os

    tag = args.tag
    if not tag:
        ref = os.environ.get("GITHUB_REF_NAME", "")
        if ref.startswith("v") and re.match(r"^v\d+\.\d+\.\d+", ref):
            tag = ref

    errors: list[str] = []
    sources, file_errors = collect_sources(args.root)
    errors.extend(file_errors)

    keys = ["root_cargo", "pyo3_cargo", "pypi_pyproject", "bioconda_recipe"]
    ref = sources["root_cargo"]
    for k in keys[1:]:
        if sources.get(k) != ref:
            # Use versions_match in case prerelease string syntax differs across ecosystems.
            if not (sources.get(k) and versions_match(ref, sources[k])):
                errors.append(f"source {k}={sources.get(k)!r} != root_cargo={ref!r}")

    if tag is not None:
        tag_ver = tag[1:] if tag.startswith("v") else tag
        sources["git_tag"] = tag_ver
        if not versions_match(ref, tag_ver):
            errors.append(f"git tag version {tag_ver!r} != Cargo version {ref!r}")
    elif args.require_tag or not args.allow_missing_tag:
        errors.append("no git tag provided (use --tag vX.Y.Z or --allow-missing-tag for PR checks)")

    report = {"ok": not errors, "sources": sources, "errors": errors}
    print(json.dumps(report, indent=2))
    if errors:
        for e in errors:
            print(f"version-sync ERROR: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
