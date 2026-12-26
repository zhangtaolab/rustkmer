#!/usr/bin/env python3
"""Smoke-test and package a built `rustkmer` binary for a GitHub Release archive.

Archive layout matches `[package.metadata.binstall]` (`bin-dir = "{ bin }{ bin-ext }"`):
the binary sits at the root of the archive (`rustkmer` on Unix, `rustkmer.exe` on Windows).
Archives are named `rustkmer-<version>-<target>.tar.gz` (Unix) or `.zip` (Windows).
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import random
import subprocess
import sys
import tarfile
import tempfile
import zipfile
from pathlib import Path


def smoke_test_binary(binary: Path, expected_version: str | None = None, work_dir: Path | None = None) -> dict:
    tmp = Path(tempfile.mkdtemp(prefix="rk_bin_smoke_")) if work_dir is None else Path(work_dir)
    tmp.mkdir(parents=True, exist_ok=True)
    ver = subprocess.run([str(binary), "--version"], capture_output=True, text=True, timeout=30)
    if ver.returncode != 0:
        raise RuntimeError(f"{binary} --version failed rc={ver.returncode}: {ver.stderr}")
    ver_out = ver.stdout.strip()
    if expected_version and expected_version not in ver_out:
        raise RuntimeError(f"binary version {ver_out!r} does not contain expected {expected_version!r}")

    rng = random.Random(12345)
    genome = "".join(rng.choice("ACGT") for _ in range(20_000))
    fq = tmp / "smoke.fq"
    with fq.open("w", encoding="utf-8") as fh:
        for i in range(4000):
            s = rng.randrange(len(genome) - 100)
            seq = genome[s:s + 100]
            fh.write(f"@s{i}\n{seq}\n+\n{'I'*len(seq)}\n")
    db = tmp / "smoke.rkdb"
    hist = tmp / "smoke.hist"
    c = subprocess.run(
        [str(binary), "count", "-k", "21", "-C", "-i", str(fq), "-o", str(db)],
        capture_output=True,
        text=True,
        timeout=60,
    )
    if c.returncode != 0:
        raise RuntimeError(f"count smoke failed rc={c.returncode}: {c.stderr[-500:]}")
    h = subprocess.run(
        [str(binary), "histogram", "--database", str(db), "-o", str(hist)],
        capture_output=True,
        text=True,
        timeout=60,
    )
    if h.returncode != 0 or not hist.is_file() or hist.stat().st_size == 0:
        raise RuntimeError(f"histogram smoke failed rc={h.returncode}: {h.stderr[-500:]}")
    return {"version_line": ver_out, "histogram_bytes": hist.stat().st_size}


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def make_archive(binary: Path, version: str, target: str, out_dir: Path) -> Path:
    out_dir.mkdir(parents=True, exist_ok=True)
    arc_name = "rustkmer.exe" if target.endswith("-pc-windows-msvc") else "rustkmer"
    if target.endswith("-pc-windows-msvc"):
        out_path = out_dir / f"rustkmer-{version}-{target}.zip"
        with zipfile.ZipFile(out_path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
            zf.write(binary, arcname=arc_name)
        return out_path
    out_path = out_dir / f"rustkmer-{version}-{target}.tar.gz"
    with tarfile.open(out_path, "w:gz") as tf:
        info = tf.gettarinfo(str(binary), arcname=arc_name)
        info.mode = 0o755
        with binary.open("rb") as fh:
            tf.addfile(info, fh)
    return out_path


def expected_macho_arch(target: str) -> str:
    if target == "aarch64-apple-darwin":
        return "arm64"
    if target == "x86_64-apple-darwin":
        return "x86_64"
    raise ValueError(f"expected apple-darwin target for Mach-O arch check, got {target!r}")


def lipo_check_macho(binary: Path, target: str) -> dict:
    want = expected_macho_arch(target)
    r = subprocess.run(["lipo", "-archs", str(binary)], capture_output=True, text=True, timeout=30)
    if r.returncode != 0:
        raise RuntimeError(f"lipo failed on {binary}: {r.stderr}")
    archs = r.stdout.split()
    if want not in archs:
        raise RuntimeError(f"binary {binary} archs {archs} do not include expected {want}")
    return {"mode": "lipo-arch-check", "archs": archs, "expected_arch": want}


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--binary", type=Path, required=True)
    ap.add_argument("--version", required=True)
    ap.add_argument("--target", required=True)
    ap.add_argument("--out-dir", type=Path, required=True)
    ap.add_argument("--skip-smoke", action="store_true")
    ap.add_argument(
        "--arch-only",
        action="store_true",
        help="Cross-architecture macOS target: verify Mach-O CPU arch via lipo -archs instead of executing foreign-arch binary",
    )
    args = ap.parse_args(argv)

    binary = args.binary.resolve()
    if not binary.is_file():
        print(f"binary missing: {binary}", file=sys.stderr)
        return 2
    info: dict = {}
    if args.arch_only:
        info = lipo_check_macho(binary, args.target)
    elif not args.skip_smoke:
        info = smoke_test_binary(binary, args.version)
    arch = make_archive(binary, args.version, args.target, args.out_dir)
    sha = sha256_file(arch)
    digest_path = arch.with_name(arch.name + ".sha256")
    digest_path.write_text(f"{sha}  {arch.name}\n", encoding="utf-8")
    print(json.dumps({"ok": True, "archive": str(arch), "sha256": sha, "smoke": info}, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
