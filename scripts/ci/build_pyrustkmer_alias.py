#!/usr/bin/env python3
"""Build and validate the zero-top-level `pyrustkmer` metadata-only alias wheel (B4 终裁 C 方案).

The alias distribution `pyrustkmer` ships ONLY `<dist>.dist-info/` files (zero top-level
module files) and declares `Requires-Dist: rustkmer>=<major>.<minor>` (lower bound only:
no upper bound, no exact pin). The real Python extension is shipped inside the primary
`rustkmer` wheel under import package name `pyrustkmer`.
"""
from __future__ import annotations

import argparse
import base64
import csv
import hashlib
import io
import json
import sys
import zipfile
from pathlib import Path


def b64_sha256(data: bytes) -> str:
    return "sha256=" + base64.urlsafe_b64encode(hashlib.sha256(data).digest()).decode("ascii").rstrip("=")


def default_lower_bound(version: str) -> str:
    parts = version.lstrip("v").split(".")
    if len(parts) < 2:
        raise ValueError(f"version must have major.minor: {version!r}")
    return f"{int(parts[0])}.{int(parts[1])}"


def build_alias_wheel(out_dir: Path, version: str, lower_bound: str | None = None) -> Path:
    out_dir = Path(out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    lb = lower_bound or default_lower_bound(version)
    info = f"pyrustkmer-{version}.dist-info"
    metadata = (
        "Metadata-Version: 2.1\n"
        "Name: pyrustkmer\n"
        f"Version: {version}\n"
        "Summary: Zero-file compatibility alias for the rustkmer distribution (imports pyrustkmer)\n"
        f"Requires-Dist: rustkmer>={lb}\n"
    ).encode("utf-8")
    wheel_meta = (
        "Wheel-Version: 1.0\n"
        "Generator: rustkmer-alias-builder (scripts/ci/build_pyrustkmer_alias.py)\n"
        "Root-Is-Purelib: true\n"
        "Tag: py3-none-any\n"
    ).encode("utf-8")

    files: dict[str, bytes] = {
        f"{info}/METADATA": metadata,
        f"{info}/WHEEL": wheel_meta,
    }
    rec_buf = io.StringIO()
    writer = csv.writer(rec_buf, lineterminator="\n")
    for name, content in files.items():
        writer.writerow([name, b64_sha256(content), str(len(content))])
    rec_path = f"{info}/RECORD"
    writer.writerow([rec_path, "", ""])
    files[rec_path] = rec_buf.getvalue().encode("utf-8")

    whl = out_dir / f"pyrustkmer-{version}-py3-none-any.whl"
    with zipfile.ZipFile(whl, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        for name, content in files.items():
            zf.writestr(name, content)
    return whl


def validate_alias_wheel(wheel_path: Path) -> list[str]:
    """Validate alias wheel layout, metadata constraint and RECORD integrity."""
    errors: list[str] = []
    wheel_path = Path(wheel_path)
    with zipfile.ZipFile(wheel_path) as zf:
        names = zf.namelist()
        dist_info_dirs = {n.split("/", 1)[0] for n in names if ".dist-info" in n}
        for n in names:
            if not n.startswith("pyrustkmer-") or ".dist-info/" not in n:
                errors.append(f"alias wheel contains non-dist-info / top-level file: {n}")
        if len(dist_info_dirs) != 1:
            errors.append(f"expected exactly 1 dist-info dir, got {dist_info_dirs}")
        info = next(iter(dist_info_dirs))
        meta = zf.read(f"{info}/METADATA").decode("utf-8")
        if "Name: pyrustkmer\n" not in meta:
            errors.append("METADATA missing Name: pyrustkmer")
        req_lines = [line for line in meta.splitlines() if line.startswith("Requires-Dist:")]
        if len(req_lines) != 1:
            errors.append(f"expected exactly 1 Requires-Dist line, got {req_lines}")
        else:
            req = req_lines[0].split(":", 1)[1].strip()
            if not req.startswith("rustkmer>=") or "<" in req or "==" in req or ";" in req:
                errors.append(f"alias Requires-Dist must be lower-bound-only rustkmer>=X.Y, got {req!r}")
        wheel_txt = zf.read(f"{info}/WHEEL").decode("utf-8")
        if "Root-Is-Purelib: true" not in wheel_txt or "Tag: py3-none-any" not in wheel_txt:
            errors.append("WHEEL must declare Root-Is-Purelib: true and Tag: py3-none-any")

        # Verify RECORD entries and hashes.
        rec_rows = list(csv.reader(zf.read(f"{info}/RECORD").decode("utf-8").splitlines()))
        rec_map = {row[0]: row for row in rec_rows}
        for n in names:
            if n not in rec_map:
                errors.append(f"RECORD missing entry for {n}")
            elif n.endswith("/RECORD"):
                if rec_map[n][1] or rec_map[n][2]:
                    errors.append("RECORD self entry must have empty hash and size")
            else:
                content = zf.read(n)
                if rec_map[n][1] != b64_sha256(content) or rec_map[n][2] != str(len(content)):
                    errors.append(f"RECORD hash/size mismatch for {n}")
    return errors


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--version", help="alias wheel version (e.g. 0.6.0)")
    ap.add_argument("--out-dir", type=Path, default=Path("dist-alias"))
    ap.add_argument("--lower-bound", default=None, help="override rustkmer lower bound (default major.minor)")
    ap.add_argument("--check", type=Path, default=None, help="validate an existing alias wheel instead of building")
    args = ap.parse_args(argv)

    if args.check:
        errs = validate_alias_wheel(args.check)
        print(json.dumps({"ok": not errs, "wheel": str(args.check), "errors": errs}, indent=2))
        return 1 if errs else 0

    if not args.version:
        ap.error("--version is required when building")
    whl = build_alias_wheel(args.out_dir, args.version, args.lower_bound)
    errs = validate_alias_wheel(whl)
    print(json.dumps({"ok": not errs, "wheel": str(whl), "errors": errs}, indent=2))
    return 1 if errs else 0


if __name__ == "__main__":
    sys.exit(main())
