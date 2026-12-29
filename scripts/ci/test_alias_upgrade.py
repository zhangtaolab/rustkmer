#!/usr/bin/env python3
"""Offline 4-scenario `pip` upgrade contract test for `rustkmer` + `pyrustkmer` alias (B4 C 方案).

Two layers of verification:

Layer 0 — genuine unmodified release wheel (`0.6.0`):
  - `pyrustkmer.__version__ == importlib.metadata.version("rustkmer") == "0.6.0"` (exact plan CI rule);
  - the imported native extension file is owned by the `rustkmer` distribution (`m.files('rustkmer')`);
  - `pip check` is 0, `RECORD` intersection between `rustkmer` and `pyrustkmer` is empty,
    and `pyrustkmer` alias owns zero files outside its own `.dist-info`.

Layers 1-4 — the four upgrade scenarios from `forum/pip_alias_experiment/reproduce_pip_alias.py`:
  1. `pip install -U rustkmer`
  2. `pip install -U pyrustkmer`
  3. `pip install -U rustkmer pyrustkmer`
  4. `pip install -U rustkmer==0.7.0`

For each scenario we assert `pip check` == 0, empty RECORD overlap, zero alias top-level files,
`import pyrustkmer` loads a native `.so` that belongs to the `rustkmer` distribution's installed
files (proving upgrades update module code from `rustkmer` and alias never shadows it), and
after `pip uninstall -y pyrustkmer` `import pyrustkmer` STILL works from `rustkmer`.

Note on synthetic version-stamped wheels: for offline `--no-index` upgrades above `0.6.0` we
repack the REAL compiled wheel at dist versions `0.7.0` and `0.8.0` (identical native `.so`
bytes, updated `dist-info` path/METADATA `Version`/RECORD). The native binary's compiled
`CARGO_PKG_VERSION` (`__version__`) deliberately stays `0.6.0` — it is NEVER faked — so in
repacked scenarios we assert module-file ownership by `m.files('rustkmer')` instead of
compiled `CARGO_PKG_VERSION`, while `__version__ == version('rustkmer')` is asserted on the
genuine unmodified build in Layer 0 (and in CI `pyo3-pytest`).

All pip calls run with `--no-index --find-links <local wheelhouse>` (zero network access).
A tiny stub `numpy` wheel is placed ONLY in the local wheelhouse so pip can satisfy the real
`rustkmer` wheel's `Requires-Dist: numpy>=1.21` metadata offline without touching PyPI;
`import pyrustkmer` is pure Rust PyO3 and does not import numpy at import time.
"""
from __future__ import annotations

import argparse
import csv
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from build_pyrustkmer_alias import b64_sha256, build_alias_wheel, validate_alias_wheel  # noqa: E402


def repack_rustkmer_wheel(src_wheel: Path, out_dir: Path, new_version: str) -> Path:
    """Repack a real rustkmer wheel with a new dist version for offline resolver testing.

    Native files (`pyrustkmer/...`) are byte-identical; only dist-info path prefix, METADATA
    `Version:` field and RECORD hashes are updated. METADATA dependencies stay untouched.
    """
    out_dir.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(src_wheel) as zin:
        raw_names = zin.namelist()
        info_old = next(n.split("/", 1)[0] for n in raw_names if n.endswith(".dist-info/METADATA"))
        dist_name = info_old[: -len(".dist-info")].rsplit("-", 1)[0]
        info_new = f"{dist_name}-{new_version}.dist-info"

        contents: dict[str, bytes] = {}
        for n in raw_names:
            if n.endswith(".dist-info/RECORD"):
                continue
            target = info_new + n[len(info_old):] if n.startswith(info_old + "/") else n
            data = zin.read(n)
            if target == f"{info_new}/METADATA":
                lines = data.decode("utf-8").splitlines()
                lines = [f"Version: {new_version}" if l.startswith("Version:") else l for l in lines]
                data = ("\n".join(lines) + "\n").encode("utf-8")
            contents[target] = data

        rec_path = f"{info_new}/RECORD"
        buf = io.StringIO()
        writer = csv.writer(buf, lineterminator="\n")
        for name in sorted(contents):
            writer.writerow([name, b64_sha256(contents[name]), str(len(contents[name]))])
        writer.writerow([rec_path, "", ""])
        contents[rec_path] = buf.getvalue().encode("utf-8")

    stem_parts = src_wheel.stem.split("-")
    tag_tail = stem_parts[2:] if len(stem_parts) >= 5 else ["py3", "none", "any"]
    whl = out_dir / ("-".join([dist_name, new_version] + tag_tail) + ".whl")
    with zipfile.ZipFile(whl, "w", compression=zipfile.ZIP_DEFLATED) as zout:
        for name, data in contents.items():
            zout.writestr(name, data)
    return whl


def build_stub_numpy(wheelhouse: Path) -> Path:
    info = "numpy-2.0.0.dist-info"
    files = {
        "numpy/__init__.py": b"# offline resolver stub for alias upgrade testing\n__version__ = '2.0.0'\n",
        f"{info}/METADATA": b"Metadata-Version: 2.1\nName: numpy\nVersion: 2.0.0\n",
        f"{info}/WHEEL": b"Wheel-Version: 1.0\nGenerator: test-stub\nRoot-Is-Purelib: true\nTag: py3-none-any\n",
    }
    rec_lines = [f"{k},{b64_sha256(v)},{len(v)}" for k, v in files.items()]
    rec_lines.append(f"{info}/RECORD,,")
    files[f"{info}/RECORD"] = ("\n".join(rec_lines) + "\n").encode()
    whl = wheelhouse / "numpy-2.0.0-py3-none-any.whl"
    with zipfile.ZipFile(whl, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        for k, v in files.items():
            zf.writestr(k, v)
    return whl


def venv_python(venv_dir: Path) -> Path:
    return venv_dir / ("Scripts/python.exe" if os.name == "nt" else "bin/python")


def run(cmd: list[str]) -> subprocess.CompletedProcess:
    return subprocess.run(cmd, capture_output=True, text=True, timeout=180)


def make_venv(path: Path) -> Path:
    if path.exists():
        shutil.rmtree(path)
    mk = run([sys.executable, "-m", "venv", "--without-pip", str(path)])
    if mk.returncode != 0:
        raise RuntimeError(f"venv creation failed: {mk.stderr}")
    return venv_python(path)


def make_pip(venv_py: Path):
    def pip(*args: str) -> subprocess.CompletedProcess:
        return run([sys.executable, "-m", "pip", "--python", str(venv_py), *args])

    return pip


PROBE_CODE = r"""
import importlib.machinery, importlib.metadata as m, json, pathlib, pyrustkmer
rf = {str(p) for p in (m.files('rustkmer') or [])}
af = {str(p) for p in (m.files('pyrustkmer') or [])}
top = sorted(p for p in af if not (p.startswith('pyrustkmer-') and '.dist-info/' in p))
mod_p = pathlib.Path(pyrustkmer.__file__).resolve()
pkg_dir = mod_p.parent
if mod_p.suffix not in ('.so', '.pyd', '.dylib'):
    cands = []
    for suf in importlib.machinery.EXTENSION_SUFFIXES:
        cands.extend(sorted(pkg_dir.glob('pyrustkmer*' + suf)))
        cands.extend(sorted(pkg_dir.glob('*' + suf)))
    assert cands, f'no native .so found next to {mod_p}'
    native_p = cands[0].resolve()
else:
    native_p = mod_p
purelib = pathlib.Path(m.distribution('rustkmer').locate_file('')).resolve()
try:
    rel_native = str(native_p.relative_to(purelib))
except ValueError:
    rel_native = '<outside-purelib>'
print(json.dumps({
  'mod_ver': getattr(pyrustkmer, '__version__', None),
  'rustkmer_ver': m.version('rustkmer'),
  'alias_ver': m.version('pyrustkmer'),
  'record_overlap': sorted(rf & af),
  'alias_top_level_files': top,
  'native_in_rustkmer_files': rel_native in rf,
  'rel_native': rel_native,
  'has_pydb': hasattr(pyrustkmer, 'PyDatabase'),
}))
"""


def probe_module(vp: Path) -> dict:
    pr = run([str(vp), "-c", PROBE_CODE])
    if pr.returncode != 0:
        raise RuntimeError(f"module probe failed rc={pr.returncode}: {pr.stderr[-500:]}")
    return json.loads(pr.stdout.strip().splitlines()[-1])


def run_genuine_precheck(wheelhouse: Path, root: Path, v0: str = "0.6.0") -> dict:
    vp = make_venv(root / "venv_genuine_precheck")
    pip = make_pip(vp)
    r = pip("install", "--no-index", "--find-links", str(wheelhouse), "-q", f"rustkmer=={v0}", f"pyrustkmer=={v0}")
    errors: list[str] = []
    if r.returncode != 0:
        errors.append(f"initial install failed: {r.stderr[-400:]}")
    chk = pip("check") if not errors else None
    if chk is not None and chk.returncode != 0:
        errors.append(f"pip check failed: {chk.stdout}")
    info: dict = {}
    if not errors:
        info = probe_module(vp)
        if info["mod_ver"] != info["rustkmer_ver"] or info["rustkmer_ver"] != v0:
            errors.append(f"pyrustkmer.__version__ ({info['mod_ver']}) != version('rustkmer') ({info['rustkmer_ver']}) != 0.6.0")
        if not info["native_in_rustkmer_files"]:
            errors.append(f"native binary {info['rel_native']} not listed in m.files('rustkmer')")
        if info["record_overlap"] or info["alias_top_level_files"]:
            errors.append(f"alias layout overlap/top-level violation: {info}")
    return {"scenario": "genuine_precheck", "ok": not errors, "versions": info, "errors": errors}


def run_scenario(name: str, upgrade_args: list[str], wheelhouse: Path, root: Path, v0: str = "0.6.0") -> dict:
    vp = make_venv(root / f"venv_{name}")
    pip = make_pip(vp)

    base_install = ["install", "--no-index", "--find-links", str(wheelhouse), "-q"]
    r_init = pip(*base_install, f"rustkmer=={v0}", f"pyrustkmer=={v0}")
    errors: list[str] = []
    if r_init.returncode != 0:
        errors.append(f"initial install failed rc={r_init.returncode}: {r_init.stderr[-400:]}")

    r_up = pip(*base_install, "-U", *upgrade_args) if r_init.returncode == 0 else r_init
    if r_up.returncode != 0:
        errors.append(f"upgrade {upgrade_args} failed rc={r_up.returncode}: {r_up.stderr[-400:]}")

    chk = pip("check") if not errors else None
    if chk is not None and chk.returncode != 0:
        errors.append(f"pip check failed: {(chk.stdout + chk.stderr).strip()[:400]}")

    versions: dict = {}
    if not errors:
        try:
            versions = probe_module(vp)
        except RuntimeError as exc:
            errors.append(str(exc))
            versions = {}
        if versions:
            if versions["record_overlap"]:
                errors.append(f"RECORD intersection non-empty: {versions['record_overlap']}")
            if versions["alias_top_level_files"]:
                errors.append(f"alias installed top-level files: {versions['alias_top_level_files']}")
            if not versions["has_pydb"]:
                errors.append("imported pyrustkmer lacks PyDatabase")
            if not versions["mod_ver"]:
                errors.append("pyrustkmer.__version__ missing/empty")
            if not versions["native_in_rustkmer_files"]:
                errors.append(f"imported native binary {versions.get('rel_native')} not owned by m.files('rustkmer')")

    r_un = pip("uninstall", "-y", "pyrustkmer") if not errors else None
    if r_un is not None and r_un.returncode != 0:
        errors.append(f"pip uninstall pyrustkmer failed: {r_un.stderr[-300:]}")
    post_ok = False
    if r_un is not None and r_un.returncode == 0:
        post_code = (
            "import importlib.metadata as m, pathlib, pyrustkmer\n"
            "rf = {str(p) for p in (m.files('rustkmer') or [])}\n"
            "loc = pathlib.Path(m.distribution('rustkmer').locate_file('')).resolve()\n"
            "p = pathlib.Path(pyrustkmer.__file__).resolve().parent\n"
            "ok = any(str(f.resolve()).startswith(str(p) + '/') for f in (pathlib.Path(str(loc / x)).resolve() for x in rf))\n"
            "assert ok and pyrustkmer.__version__\n"
        )
        post = run([str(vp), "-c", post_code])
        post_ok = post.returncode == 0
        if not post_ok:
            errors.append(f"import after uninstalling alias failed or module not from rustkmer: {post.stderr[-300:]}")

    return {
        "scenario": name,
        "upgrade_cmd": upgrade_args,
        "ok": not errors,
        "post_uninstall_import_from_rustkmer_ok": post_ok,
        "versions": versions,
        "errors": errors,
    }


def run_all(rustkmer_wheel: Path, work_dir: Path | None = None) -> dict:
    rustkmer_wheel = rustkmer_wheel.resolve()
    cleanup = work_dir is None
    root = Path(work_dir) if work_dir is not None else Path(tempfile.mkdtemp(prefix="rk_alias_4sc_"))
    root.mkdir(parents=True, exist_ok=True)
    try:
        wheelhouse = root / "wheelhouse"
        if wheelhouse.exists():
            shutil.rmtree(wheelhouse)
        wheelhouse.mkdir(parents=True, exist_ok=True)
        import re
        stem_parts = rustkmer_wheel.stem.split("-")
        v0 = stem_parts[1] if len(stem_parts) >= 2 else "0.6.0"
        m_ver = re.match(r"^(\d+)\.(\d+)\.(\d+)", v0)
        if not m_ver:
            return {"ok": False, "errors": [f"cannot parse base version from wheel {rustkmer_wheel.name}"]}
        maj, mino, _pat = (int(m_ver.group(1)), int(m_ver.group(2)), int(m_ver.group(3)))
        # Construct strictly higher upgrade targets so `-U` upgrades work at 1.0.0 and beyond.
        v1 = f"{maj}.{mino + 1}.0"
        v2 = f"{maj}.{mino + 2}.0"
        # Genuine unmodified base wheel + repacks at higher versions for offline upgrade resolution.
        shutil.copy2(rustkmer_wheel, wheelhouse / rustkmer_wheel.name)
        for v in (v1, v2):
            repack_rustkmer_wheel(rustkmer_wheel, wheelhouse, v)
            build_alias_wheel(wheelhouse, v)
        build_alias_wheel(wheelhouse, v0)
        val_errs = validate_alias_wheel(wheelhouse / f"pyrustkmer-{v0}-py3-none-any.whl")
        if val_errs:
            return {"ok": False, "errors": [f"alias wheel invalid: {val_errs}"]}
        build_stub_numpy(wheelhouse)

        precheck = run_genuine_precheck(wheelhouse, root, v0)
        scenarios = [
            ("up_primary", ["rustkmer"]),
            ("up_alias", ["pyrustkmer"]),
            ("up_both", ["rustkmer", "pyrustkmer"]),
            ("up_primary_pinned", [f"rustkmer=={v1}"]),
        ]
        results = [precheck] + [run_scenario(n, u, wheelhouse, root, v0) for n, u in scenarios]
        ok = all(r["ok"] for r in results)
        return {"ok": ok, "results": results}
    finally:
        if cleanup:
            shutil.rmtree(root, ignore_errors=True)


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--rustkmer-wheel", type=Path, required=True, help="built primary rustkmer-*.whl wheel")
    ap.add_argument("--work-dir", type=Path, default=None)
    ap.add_argument("--report", type=Path, default=None)
    args = ap.parse_args(argv)
    report = run_all(args.rustkmer_wheel, args.work_dir)
    text = json.dumps(report, indent=2)
    print(text)
    if args.report:
        args.report.write_text(text + "\n", encoding="utf-8")
    return 0 if report["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
