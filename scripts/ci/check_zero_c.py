#!/usr/bin/env python3
"""Zero-C/C++ dependency gate for rustkmer (pure Rust policy).

Runs `cargo metadata --format-version 1 --filter-platform <host>` and checks
the reachable non-dev dependency graph of every workspace package:

  1. No package links to a native C/C++ library (`links` field) outside the
     pure-Rust FFI/runtime-marker allowlist.
  2. No resolved build-dependency edge points to a C/C++ build driver
     (cc, cmake, cxx, cxx-build, autotools, bindgen).
  3. No explicitly banned native C/C++ wrapper, stale, or archived crate is present.

Pure evaluation logic (`evaluate_metadata`) is separated from subprocess
execution so it is unit-testable with synthetic metadata fixtures.
"""
from __future__ import annotations

import argparse
import json
from pathlib import Path
import subprocess
import sys
import tomllib

# Packages that only declare extern symbols already present in the runtime
# (OS libc, Python interpreter) or use links purely as an internal pure-Rust
# build coordination marker. None compile C/C++ source files.
ALLOWED_LINKS: dict[str, set[str]] = {
    "libc": {"c"},
    "rayon-core": {"rayon-core"},
    "pyo3": {"pyo3-python"},
    "pyo3-ffi": {"python"},
    "pyo3-build-config": {"pyo3-build-config"},
}

BUILD_DRIVER_BANS: set[str] = {
    "cc",
    "cmake",
    "cxx",
    "cxx-build",
    "autotools",
    "bindgen",
}

NATIVE_OR_POLICY_CRATE_BANS: set[str] = {
    "libz-sys",
    "libz-ng-sys",
    "bzip2-sys",
    "lzma-sys",
    "zstd-sys",
    "libdeflate-sys",
    "libdeflater",
    "openssl-sys",
    "ring",
    "jemalloc-sys",
    "tikv-jemalloc-sys",
    "libmimalloc-sys",
    "sys-info",  # compiles C (cc + links="info") and unmaintained since 2021
    "bincode",  # official repository archived on GitHub
    "lzma-rs",  # unmaintained since 2023-01 (replaced by lzma-rust2)
    "xz2",  # C lzma-sys wrapper (replaced by lzma-rust2)
}


def host_target_triple() -> str:
    r = subprocess.run(["rustc", "-vV"], capture_output=True, text=True, check=True)
    for line in r.stdout.splitlines():
        if line.startswith("host:"):
            return line.split(":", 1)[1].strip()
    raise RuntimeError("could not parse host triple from rustc -vV")


def evaluate_metadata(metadata: dict, label: str) -> list[str]:
    """Evaluate a platform-filtered cargo metadata document. Returns error strings."""
    errors: list[str] = []
    pkgs = {p["id"]: p for p in metadata.get("packages", [])}
    nodes = {n["id"]: n for n in (metadata.get("resolve") or {}).get("nodes", [])}
    roots = [m for m in metadata.get("workspace_members", []) if m in nodes]

    # Traverse reachable nodes via normal (kind=None) or build (kind='build')
    # dependency kinds, excluding dev-only edges.
    visited: set[str] = set()
    stack = list(roots)
    while stack:
        nid = stack.pop()
        if nid in visited or nid not in nodes:
            continue
        visited.add(nid)
        node = nodes[nid]
        for edge in node.get("deps", []):
            kinds = [dk.get("kind") for dk in (edge.get("dep_kinds") or [])]
            if any(k is None or k == "build" for k in kinds):
                stack.append(edge["pkg"])

    for pid in sorted(visited):
        p = pkgs.get(pid)
        node = nodes.get(pid)
        if not p or not node:
            continue
        name, ver = p["name"], p.get("version", "?")

        links = p.get("links")
        if links is not None and links not in ALLOWED_LINKS.get(name, set()):
            errors.append(
                f"{label}: forbidden native `links` on {name}@{ver}: {links!r} (not in pure-Rust allowlist)"
            )
        if name in NATIVE_OR_POLICY_CRATE_BANS:
            errors.append(f"{label}: banned crate in non-dev dependency graph: {name}@{ver}")

        for edge in node.get("deps", []):
            kinds = [dk.get("kind") for dk in (edge.get("dep_kinds") or [])]
            if "build" in kinds:
                target_name = pkgs.get(edge["pkg"], {}).get("name", edge.get("name", "?"))
                if target_name in BUILD_DRIVER_BANS:
                    errors.append(
                        f"{label}: {name}@{ver} has resolved build-dependency on C/C++ build driver `{target_name}`"
                    )
    return errors


def check_lockfile_names(lock_path: Path) -> list[str]:
    """Assert Cargo.lock contains no banned native/stale/archived package names."""
    errors: list[str] = []
    if not lock_path.is_file():
        return [f"missing lockfile: {lock_path}"]
    data = tomllib.loads(lock_path.read_text(encoding="utf-8"))
    # Cargo.lock is cross-platform (e.g. walkdir 3.1.1 declares a DragonFly-only
    # `cc` build-dep). Bare `cc` is therefore forbidden in the resolved host
    # non-dev build graph above, while lockfile bans target actual C libraries
    # and policy-banned crates that must never be in our lockfile at all.
    banned = NATIVE_OR_POLICY_CRATE_BANS
    found = sorted({p["name"] for p in data.get("package", []) if p.get("name") in banned})
    if found:
        errors.append(f"{lock_path}: lockfile still lists banned packages: {found}")
    return errors


def run_for_manifest(manifest_path: Path, target_triple: str) -> tuple[list[str], int]:
    cmd = [
        "cargo",
        "metadata",
        "--format-version",
        "1",
        "--manifest-path",
        str(manifest_path),
        "--filter-platform",
        target_triple,
    ]
    r = subprocess.run(cmd, capture_output=True, text=True, timeout=600)
    if r.returncode != 0:
        raise RuntimeError(f"cargo metadata failed for {manifest_path}: {r.stderr.strip()[-2000:]}")
    metadata = json.loads(r.stdout)
    return evaluate_metadata(metadata, str(manifest_path)), len((metadata.get("resolve") or {}).get("nodes", []))


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--repo-root", type=Path, default=Path(__file__).resolve().parents[2])
    args = ap.parse_args()

    root = args.repo_root.resolve()
    target = host_target_triple()
    all_errors: list[str] = []
    for rel in ("Cargo.toml", "pyo3/Cargo.toml"):
        mp = root / rel
        if not mp.is_file():
            print(f"[zero-c] missing manifest {mp}", file=sys.stderr)
            return 2
        errs, nnodes = run_for_manifest(mp, target)
        lock_path = mp.parent / "Cargo.lock"
        errs.extend(check_lockfile_names(lock_path))
        all_errors.extend(errs)
        print(f"[zero-c] checked {rel} ({nnodes} non-dev nodes) and {lock_path.name}")

    if all_errors:
        print("[zero-c] FAILED:", file=sys.stderr)
        for e in all_errors:
            print(f"  - {e}", file=sys.stderr)
        return 1
    print("[zero-c] PASS: pure-Rust non-dev graph (no C/C++ build drivers, native C libs, or banned stale/archived crates).")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
