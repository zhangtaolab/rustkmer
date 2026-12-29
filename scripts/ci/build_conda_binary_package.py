#!/usr/bin/env python3
"""Build a relocatable conda `.tar.bz2` package from a prebuilt `rustkmer` binary and maintain a local conda channel.

Used for the Phase 22 / A1 own-channel four-platform fallback (`linux-64`, `linux-aarch64`, `osx-64`, `osx-arm64`):
- Packages release prebuilt (static musl on Linux, native on macOS) binaries into standard conda `.tar.bz2`
  archives (`bin/rustkmer` + `info/index.json` + `info/files`) with deterministic metadata (mtime=0, uid/gid=0).
- Pure Python stdlib (`tarfile`, `bz2`, `json`, `hashlib`) — zero external compression tools or compilers needed.
- Writes/updates `<channel_dir>/<subdir>/repodata.json` so `conda install` / `mamba install --override-channels
  -c file://<channel_dir> rustkmer=<version>` works offline in a clean container or macOS environment.

Note: `repodata.json` records `md5` and `sha256` and package sizes as required by conda clients.
"""
from __future__ import annotations

import argparse
import bz2
import hashlib
import io
import json
import platform as py_platform
import tarfile
from pathlib import Path

PLATFORMS = {
    "linux-64": ("linux", "x86_64"),
    "linux-aarch64": ("linux", "aarch64"),
    "osx-64": ("osx", "x86_64"),
    "osx-arm64": ("osx", "arm64"),
}


def build_package(
    binary_path: Path,
    version: str,
    conda_platform: str,
    out_dir: Path,
    build_string: str = "0",
    extra_depends: list[str] | None = None,
) -> dict:
    if conda_platform not in PLATFORMS:
        raise ValueError(f"unsupported conda platform {conda_platform!r}; expected one of {sorted(PLATFORMS)}")
    os_name, arch = PLATFORMS[conda_platform]
    binary_path = Path(binary_path)
    if not binary_path.is_file():
        raise FileNotFoundError(f"binary not found: {binary_path}")

    data = binary_path.read_bytes()
    subdir = conda_platform
    info_index = {
        "name": "rustkmer",
        "version": version,
        "build": build_string,
        "build_number": 0,
        "subdir": subdir,
        "arch": arch,
        "platform": os_name,
        "depends": list(extra_depends or []),
        "license": "MIT",
        "size": len(data),
        "noarch": "generic" if False else None,
    }
    info_index.pop("noarch", None)

    out_dir = Path(out_dir) / subdir
    out_dir.mkdir(parents=True, exist_ok=True)
    filename = f"rustkmer-{version}-{build_string}.tar.bz2"
    out_path = out_dir / filename

    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w", format=tarfile.PAX_FORMAT) as tf:
        def add_bytes(name: str, payload: bytes, mode: int):
            ti = tarfile.TarInfo(name=name)
            ti.size = len(payload)
            ti.mode = mode
            ti.mtime = 0
            ti.uid = 0
            ti.gid = 0
            ti.uname = ""
            ti.gname = ""
            tf.addfile(ti, io.BytesIO(payload))

        add_bytes("bin/rustkmer", data, 0o755)
        add_bytes("info/index.json", (json.dumps(info_index, sort_keys=True) + "\n").encode("utf-8"), 0o644)
        add_bytes("info/files", b"bin/rustkmer\n", 0o644)
    compressed = bz2.compress(buf.getvalue(), compresslevel=9)
    out_path.write_bytes(compressed)

    pkg_sha256 = hashlib.sha256(compressed).hexdigest()
    pkg_md5 = hashlib.md5(compressed).hexdigest()
    pkg_size = len(compressed)

    # Update local channel repodata.json for this subdir.
    repodata_path = out_dir / "repodata.json"
    if repodata_path.exists():
        repodata = json.loads(repodata_path.read_text(encoding="utf-8"))
    else:
        repodata = {"info": {"subdir": subdir}, "packages": {}, "packages.conda": {}}
    repodata.setdefault("info", {})["subdir"] = subdir
    repodata.setdefault("packages", {})
    repodata.setdefault("packages.conda", {})

    pkg_entry = dict(info_index)
    pkg_entry.update({"md5": pkg_md5, "sha256": pkg_sha256, "size": pkg_size})
    repodata["packages"][filename] = pkg_entry
    # Remove superseded versions/builds of rustkmer in this subdir? Keep them (conda resolves =version fine).
    repodata["packages"] = dict(sorted(repodata["packages"].items()))
    repodata_path.write_text(json.dumps(repodata, indent=2, sort_keys=True) + "\n", encoding="utf-8")

    # Conda clients require a `noarch` subdir index on any channel root, even if empty.
    noarch_dir = Path(out_dir).parent / "noarch"
    noarch_dir.mkdir(parents=True, exist_ok=True)
    noarch_repo = noarch_dir / "repodata.json"
    if not noarch_repo.exists():
        noarch_repo.write_text(
            json.dumps({"info": {"subdir": "noarch"}, "packages": {}, "packages.conda": {}}, indent=2, sort_keys=True) + "\n",
            encoding="utf-8",
        )

    return {
        "filename": filename,
        "subdir": subdir,
        "package_path": str(out_path.resolve()),
        "repodata_path": str(repodata_path.resolve()),
        "sha256": pkg_sha256,
        "md5": pkg_md5,
        "size_bytes": pkg_size,
        "version": version,
    }


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--binary", type=Path, required=True, help="Path to prebuilt rustkmer executable")
    ap.add_argument("--version", default=None, help="Package version (default from root Cargo.toml)")
    ap.add_argument("--platform", choices=sorted(PLATFORMS), default=None, help="Conda subdir (default auto from host arch/OS)")
    ap.add_argument("--out-dir", type=Path, required=True, help="Channel root directory")
    ap.add_argument("--build-string", default="0")
    args = ap.parse_args(argv)

    version = args.version
    if not version:
        import tomllib
        with open(Path(__file__).resolve().parents[2] / "Cargo.toml", "rb") as fh:
            version = tomllib.load(fh)["package"]["version"]

    plat = args.platform
    if plat is None:
        mach = py_platform.machine().lower()
        is_linux = py_platform.system().lower() == "linux"
        if is_linux:
            plat = "linux-64" if mach in ("x86_64", "amd64") else "linux-aarch64"
        else:
            plat = "osx-64" if mach in ("x86_64", "amd64") else "osx-arm64"

    result = build_package(args.binary, version, plat, args.out_dir, build_string=args.build_string)
    print(json.dumps(result, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
