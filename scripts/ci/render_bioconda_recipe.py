#!/usr/bin/env python3
"""Render a self-contained URL+SHA256 Bioconda `meta.yaml` from a source tarball.

Used in two places:
1. CI / release preflight: renders against the `cargo package` `.crate` tarball (or a
   `git archive` source tarball) so `rattler-build` / `conda-build` can build and run
   `rustkmer --version` offline-locally against an exact URL + SHA256 before the tag exists.
2. Release job: renders against the published GitHub Release source tarball URL and its
   `SHA256SUMS` entry for the upstream `bioconda/bioconda-recipes` PR (upstream merge is
   explicitly NOT a `0.6.0` blocking gate per plan §18b).
"""
from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path


def render_recipe(
    version: str,
    tarball_url: str,
    sha256: str,
    cargo_build_args: str = "--locked",
    number: int = 0,
) -> str:
    if len(sha256) != 64 or any(c not in "0123456789abcdefABCDEF" for c in sha256):
        raise ValueError(f"sha256 must be 64 hex chars, got {sha256!r}")
    return f'''package:
  name: rustkmer
  version: "{version}"

source:
  url: {tarball_url}
  sha256: {sha256.lower()}

build:
  number: {number}
  script:
    - cargo install {cargo_build_args} --path . --root "$PREFIX"

requirements:
  build:
    - rust
  run:
    - libgcc

tests:
  - script: |
      rustkmer --version
      rustkmer count --help

about:
  homepage: https://github.com/zhangtaolab/rustkmer
  repository: https://github.com/zhangtaolab/rustkmer
  license: MIT
  license_file: LICENSE
  summary: High-performance k-mer counting, querying and genome profiling in pure Rust

extra:
  recipe-maintainers:
    - forrestzhang
'''


def sha256_file(path: Path) -> str:
    import hashlib

    h = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--version", required=True)
    ap.add_argument("--url", default=None, help="tarball URL; defaults to file:// URI of --tarball")
    ap.add_argument("--tarball", type=Path, default=None, help="local tarball path (also supplies sha256 unless --sha256 given)")
    ap.add_argument("--sha256", default=None)
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--cargo-args", default="--locked")
    args = ap.parse_args(argv)

    sha = args.sha256 or (sha256_file(args.tarball) if args.tarball else None)
    url = args.url or (args.tarball.resolve().as_uri() if args.tarball else None)
    if not sha or not url:
        ap.error("provide --url + --sha256 or --tarball")
    try:
        text = render_recipe(args.version, url, sha, args.cargo_args)
    except ValueError as exc:
        print(f"render ERROR: {exc}", file=sys.stderr)
        return 2
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(text, encoding="utf-8")
    print(json.dumps({"ok": True, "out": str(args.out), "url": url, "sha256": sha}, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
