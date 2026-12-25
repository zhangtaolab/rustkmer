#!/usr/bin/env python3
"""Manifest metadata anti-regression and URL checks (Phase 18 §18b item 7, hard CLI gate).

- Forbids `yourusername`, `example.com`, `github.com/rustkmer/` in root `Cargo.toml`,
  `pyo3/Cargo.toml` and `pyo3/pyproject.toml`.
- Asserts `pyproject.toml` uses distribution name `rustkmer` with `dynamic = ["version"]`
  and `[tool.maturin] module-name = "pyrustkmer"`.
- Asserts root Cargo metadata has repository/homepage/documentation/readme and clean `include`.
- `--check-http` fetches declared project URLs (and Pages homepage with `--include-pages`)
  and requires HTTP 200.
"""
from __future__ import annotations

import argparse
import json
import re
import sys
import tomllib
import urllib.request
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent.parent
FORBIDDEN = ("yourusername", "example.com", "github.com/rustkmer/")


def http_status(url: str, timeout: float = 25.0) -> int:
    req = urllib.request.Request(url, headers={"User-Agent": "rustkmer-metadata-check/1.0"})
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        return int(getattr(resp, "status", 200))


def run_checks(root: Path, check_http: bool = False, include_pages: bool = False) -> list[str]:
    errors: list[str] = []
    files = [root / "Cargo.toml", root / "pyo3" / "Cargo.toml", root / "pyo3" / "pyproject.toml"]
    for f in files:
        raw = f.read_text(encoding="utf-8")
        for bad in FORBIDDEN:
            if bad in raw:
                errors.append(f"{f.relative_to(root)} contains forbidden placeholder/URL {bad!r}")

    cargo = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))["package"]
    for field in ("repository", "homepage", "documentation", "readme", "description", "license"):
        if not cargo.get(field):
            errors.append(f"root Cargo.toml missing {field}")
    if cargo.get("repository") != "https://github.com/zhangtaolab/rustkmer":
        errors.append(f"unexpected repository: {cargo.get('repository')}")
    if cargo.get("documentation") != "https://docs.rs/rustkmer":
        errors.append(f"unexpected documentation: {cargo.get('documentation')}")
    if not cargo.get("include"):
        errors.append("root Cargo.toml missing explicit include list (clean cargo package)")

    pyproject_raw = (root / "pyo3" / "pyproject.toml").read_text(encoding="utf-8")
    pyproject = tomllib.loads(pyproject_raw)
    proj = pyproject["project"]
    if proj.get("name") != "rustkmer":
        errors.append(f"pyproject project.name must be rustkmer, got {proj.get('name')!r}")
    if "version" not in proj.get("dynamic", []):
        errors.append("pyproject project.version must be dynamic (from Cargo)")
    maturin_cfg = pyproject.get("tool", {}).get("maturin", {})
    if maturin_cfg.get("module-name") != "pyrustkmer":
        errors.append(f"tool.maturin.module-name must be pyrustkmer, got {maturin_cfg.get('module-name')}")

    urls = {
        "cargo_repository": cargo.get("repository", ""),
        "cargo_homepage": cargo.get("homepage", ""),
        "cargo_documentation": cargo.get("documentation", ""),
        **{f"pyproject_url_{k}": str(v) for k, v in (proj.get("urls") or {}).items()},
    }
    for name, u in urls.items():
        if "zhangtaolab" not in u and "docs.rs/rustkmer" not in u:
            errors.append(f"declared URL {name}={u!r} not under zhangtaolab/docs.rs project namespace")

    pages_url = "https://zhangtaolab.org/rustkmer/"
    if include_pages:
        urls["pages_homepage"] = pages_url

    if check_http:
        for name, u in urls.items():
            if not u.startswith("http"):
                continue
            try:
                code = http_status(u)
            except Exception as exc:  # noqa: BLE001
                errors.append(f"URL check failed for {name} ({u}): {exc}")
                continue
            if code != 200:
                errors.append(f"URL {name} ({u}) returned HTTP {code}, expected 200")

    # CITATION.cff and CHANGELOG.md basic version alignment
    citation = root / "CITATION.cff"
    if not citation.is_file():
        errors.append("CITATION.cff missing")
    else:
        ctext = citation.read_text(encoding="utf-8")
        m = re.search(r'(?m)^version:\s*["\']?([^"\'\s]+)', ctext)
        if not m or m.group(1) != cargo["version"]:
            errors.append(f"CITATION.cff version does not match Cargo {cargo['version']}")

    changelog = root / "CHANGELOG.md"
    if not changelog.is_file():
        errors.append("CHANGELOG.md missing")
    elif f"## [{cargo['version']}]" not in changelog.read_text(encoding="utf-8"):
        errors.append(f"CHANGELOG.md has no section ## [{cargo['version']}]")

    return errors


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--root", type=Path, default=REPO)
    ap.add_argument("--check-http", action="store_true")
    ap.add_argument("--include-pages", action="store_true")
    args = ap.parse_args(argv)
    errors = run_checks(args.root, args.check_http, args.include_pages)
    print(json.dumps({"ok": not errors, "errors": errors}, indent=2))
    for e in errors:
        print(f"metadata ERROR: {e}", file=sys.stderr)
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
