#!/usr/bin/env python3
"""Verify a single built `rustkmer` wheel artifact (structure, metadata, Mach-O arch, optional import smoke).

Two modes:
- Static artifact verification always runs: zip integrity, `Name: rustkmer` and `Version:`
  in METADATA, native extension entry presence (`.so` on Linux/macOS, `.pyd` on Windows),
  and on macOS wheels native `lipo -archs` CPU architecture check when `--expect-arch` is given.
- If `--python <exe>` is provided (only for architecture-matching wheels), additionally installs
  the wheel with host `pip --python <exe>` and runs an isolated `import pyrustkmer` check asserting
  `pyrustkmer.__version__ == importlib.metadata.version("rustkmer") == <version>` and public classes exist.
"""
from __future__ import annotations

import argparse
import json
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path


def resolve_python_exe(python_exe: str) -> str:
    p = str(python_exe)
    if sys.platform.startswith("win"):
        if not p.lower().endswith(".exe") and Path(p + ".exe").is_file():
            return p + ".exe"
    return p


def verify_wheel(
    wheel: Path,
    version: str,
    expect_arch: str | None = None,
    python_exe: str | None = None,
    runner=subprocess.run,
) -> dict:
    wheel = Path(wheel).resolve()
    if not wheel.is_file():
        raise ValueError(f"wheel file missing: {wheel}")
    is_win = any(part.startswith("win") for part in wheel.stem.split("-")[2:])
    ext_suffix = ".pyd" if is_win else ".so"

    with zipfile.ZipFile(wheel) as zf:
        bad = zf.testzip()
        if bad is not None:
            raise ValueError(f"corrupt zip entry in wheel: {bad}")
        names = zf.namelist()
        info_names = [n for n in names if n.endswith(".dist-info/METADATA")]
        if len(info_names) != 1:
            raise ValueError(f"expected 1 METADATA file, got {info_names}")
        meta = zf.read(info_names[0]).decode("utf-8")
        if "Name: rustkmer\n" not in meta or f"Version: {version}\n" not in meta:
            raise ValueError(f"wheel METADATA does not match rustkmer {version}")
        ext_entries = [n for n in names if n.endswith(ext_suffix) and "pyrustkmer" in n]
        if not ext_entries:
            raise ValueError(f"no native {ext_suffix} binary for pyrustkmer in wheel: {names}")

        archs: list[str] = []
        if expect_arch is not None or wheel.name.find("macosx") != -1:
            with tempfile.TemporaryDirectory() as td:
                ext_path = Path(td) / Path(ext_entries[0]).name
                ext_path.write_bytes(zf.read(ext_entries[0]))
                r = runner(["lipo", "-archs", str(ext_path)], capture_output=True, text=True, timeout=30)
                if r.returncode != 0:
                    raise ValueError(f"lipo failed on wheel extension: {r.stderr}")
                archs = r.stdout.split()
                if expect_arch is not None and expect_arch not in archs:
                    raise ValueError(f"wheel extension archs {archs} do not include expected {expect_arch}")

    info = {"wheel": wheel.name, "archs": archs, "import_smoke": False}
    if python_exe:
        python_exe = resolve_python_exe(python_exe)
        r = runner(
            [sys.executable, "-m", "pip", "--python", str(python_exe), "install", "--force-reinstall", "--no-deps", str(wheel)],
            capture_output=True,
            text=True,
            timeout=180,
        )
        if r.returncode != 0:
            raise ValueError(f"pip install wheel failed rc={r.returncode}: {r.stdout[-400:]} {r.stderr[-400:]}")
        code = (
            "import importlib.metadata as m, pyrustkmer\n"
            f"expected = {version!r}\n"
            "assert pyrustkmer.__version__ == m.version('rustkmer') == expected, (pyrustkmer.__version__, m.version('rustkmer'))\n"
            "assert hasattr(pyrustkmer, 'PyCounter') and hasattr(pyrustkmer, 'PyDatabase')\n"
        )
        with tempfile.TemporaryDirectory() as td:
            r2 = runner([str(python_exe), "-c", code], cwd=td, capture_output=True, text=True, timeout=60)
        if r2.returncode != 0:
            raise ValueError(f"import smoke failed rc={r2.returncode}: {r2.stderr[-500:]}")
        info["import_smoke"] = True
    return info


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--wheel", type=Path, required=True)
    ap.add_argument("--version", required=True)
    ap.add_argument("--expect-arch", default=None, help="expected Mach-O arch (arm64 or x86_64) for macOS wheels")
    ap.add_argument("--python", default=None, help="matching-arch Python executable for pip install + import smoke")
    args = ap.parse_args(argv)
    try:
        info = verify_wheel(args.wheel, args.version, args.expect_arch, args.python)
    except ValueError as exc:
        print(json.dumps({"ok": False, "error": str(exc)}, indent=2))
        print(f"wheel verify ERROR: {exc}", file=sys.stderr)
        return 1
    print(json.dumps({"ok": True, **info}, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
