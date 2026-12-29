#!/usr/bin/env python3
"""End-to-end own-conda-channel install verification on clean platforms (Phase 22d A1).

For each requested conda subdir (`linux-aarch64`, `linux-64`, `osx-arm64`, `osx-64`):
1. Packages the prebuilt `rustkmer` binary for that platform into `<channel>/<subdir>/` via
   `build_conda_binary_package.py` (which maintains `repodata.json` and `noarch/repodata.json`).
2. Installs the package using `micromamba install` with `--override-channels -c file://<channel>` in a
   **clean environment with no external package repositories** (for Linux: a fresh `ubuntu:24.04`
   container run with `--network none` and no conda/micromamba preinstalled).
3. Verifies the installed binary's `rustkmer --version` and runs a real `rustkmer count` on a known
   fixture FASTQ, comparing the dumped k-mer counts against direct counting with the reference binary.

Supports remote macOS verification on an Apple Silicon host via `--mac-ssh-host` (uses only a fresh
`/tmp` scratch directory on the remote host; never touches any checkout on that host). Never uploads
packages to anaconda.org or any public channel (public publishing requires explicit user approval).

Pure Python stdlib.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

from build_conda_binary_package import build_package

ALL_PLATFORMS = ["linux-aarch64", "linux-64", "osx-arm64", "osx-64"]


def sha256_file(p: Path) -> str:
    h = hashlib.sha256()
    with p.open("rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def run_linux_container_test(
    platform: str,
    channel_dir: Path,
    mm_binary: Path,
    version: str,
    fixture_fq: Path,
    work_dir: Path,
    timeout: int = 300,
) -> dict:
    docker_plat = "linux/arm64" if platform == "linux-aarch64" else "linux/amd64"
    work_dir.mkdir(parents=True, exist_ok=True)
    # Independent Python stdlib oracle over the exact input FASTQ bytes (expected keys/counts inside container).
    expected_map = python_canonical_counts(fixture_fq, 21)
    expected_file = work_dir / f"expected_{platform}.tsv"
    expected_file.write_text("".join(f"{k}\t{v}\n" for k, v in sorted(expected_map.items())), encoding="utf-8")

    script = (
        "set -e; export MAMBA_ROOT_PREFIX=/tmp/rk_mm_root; "
        "micromamba create -y -q -p /opt/rk_env --override-channels -c file:///channel > /dev/null 2>&1; "
        f"micromamba install -y -p /opt/rk_env --override-channels -c file:///channel rustkmer={version}; "
        "/opt/rk_env/bin/rustkmer --version; "
        "/opt/rk_env/bin/rustkmer count -k 21 -C -i /input.fq -o /tmp/installed_count.rkdb > /dev/null 2>&1; "
        "/opt/rk_env/bin/rustkmer dump /tmp/installed_count.rkdb -f text > /tmp/installed.dump; "
        "grep -v '^#' /tmp/installed.dump | sort > /tmp/installed.sorted; "
        "cmp /tmp/installed.sorted /expected.tsv && echo CONDA_FUNCTIONAL_VERIFY_OK"
    )

    cmd = [
        "docker", "run", "--rm",
        "--platform", docker_plat,
        "--network", "none",
        "-e", "SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt",
        "-v", "/etc/ssl/certs/ca-certificates.crt:/etc/ssl/certs/ca-certificates.crt:ro",
        "-v", f"{channel_dir.resolve()}:/channel:ro",
        "-v", f"{mm_binary.resolve()}:/usr/local/bin/micromamba:ro",
        "-v", f"{fixture_fq.resolve()}:/input.fq:ro",
        "-v", f"{expected_file.resolve()}:/expected.tsv:ro",
        "ubuntu:24.04", "bash", "-c", script,
    ]
    p = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
    out = p.stdout + "\n" + p.stderr
    ok = p.returncode == 0 and "CONDA_FUNCTIONAL_VERIFY_OK" in out and f"rustkmer {version}" in out
    return {
        "platform": platform,
        "clean_env": f"docker ubuntu:24.04 {docker_plat} --network none (no preinstalled rustkmer/conda)",
        "install_tool": "micromamba install -y -p /opt/rk_env --override-channels -c file:///channel rustkmer=" + version,
        "rc": p.returncode,
        "pass": ok,
        "stdout_tail": out[-1200:],
    }


def python_canonical_counts(fq: Path, k: int) -> dict[str, int]:
    comp = str.maketrans("ACGT", "TGCA")
    cnt: dict[str, int] = {}
    text = fq.read_text()
    lines = text.splitlines()
    # handle FASTQ or FASTA
    seqs = []
    if lines and lines[0].startswith("@"):
        for i in range(0, len(lines), 4):
            seqs.append(lines[i + 1].strip().upper())
    else:
        cur = ""
        for l in lines:
            if l.startswith(">"):
                if cur:
                    seqs.append(cur)
                cur = ""
            else:
                cur += l.strip().upper()
        if cur:
            seqs.append(cur)
    for s in seqs:
        for i in range(len(s) - k + 1):
            w = s[i : i + k]
            if all(c in "ACGT" for c in w):
                rc = w.translate(comp)[::-1]
                c = w if w < rc else rc
                cnt[c] = cnt.get(c, 0) + 1
    return cnt


def run_macos_ssh_test(
    host: str,
    channel_dir: Path,
    mm_binary: Path,
    version: str,
    platform: str,
    fixture_fq: Path,
    timeout: int = 600,
) -> dict:
    remote_base = f"/tmp/rk_conda_fallback_test_{os.getpid()}"
    expected_map = python_canonical_counts(fixture_fq, 21)
    exp_local = Path("/tmp") / f"rk_ch_expected_{os.getpid()}_{platform}.txt"
    exp_local.write_text("".join(f"{k}\t{v}\n" for k, v in sorted(expected_map.items())), encoding="utf-8")
    local_pack = Path("/tmp") / f"rk_ch_pack_{os.getpid()}.tar.gz"
    if local_pack.exists():
        local_pack.unlink()
    subprocess.run(["tar", "-czf", str(local_pack), "-C", str(channel_dir), "."], check=True)

    subprocess.run(["ssh", "-o", "BatchMode=yes", host, f"mkdir -p {remote_base}"], check=True, capture_output=True, timeout=30)
    subprocess.run(["scp", "-q", str(local_pack), str(mm_binary), str(fixture_fq), str(exp_local), f"{host}:{remote_base}/"], check=True, capture_output=True, timeout=180)
    script = (
        f"set -e; cd {remote_base}; mkdir -p ch mm; tar -xzf {local_pack.name} -C ch; "
        f"chmod +x {mm_binary.name}; export MAMBA_ROOT_PREFIX={remote_base}/mm_root; "
        f"./{mm_binary.name} create -y -q -p {remote_base}/env --override-channels -c file://{remote_base}/ch > /dev/null 2>&1; "
        f"./{mm_binary.name} install -y -p {remote_base}/env --override-channels -c file://{remote_base}/ch rustkmer={version}; "
        f"{remote_base}/env/bin/rustkmer --version; "
        f"{remote_base}/env/bin/rustkmer count -k 21 -C -i {fixture_fq.name} -o {remote_base}/out.rkdb > /dev/null 2>&1; "
        f"{remote_base}/env/bin/rustkmer dump {remote_base}/out.rkdb -f text | grep -v '^#' | sort > {remote_base}/got.txt; "
        f"diff -u {exp_local.name} {remote_base}/got.txt && echo MACOS_CONDA_VERIFY_OK; "
        f"cd /tmp && rm -rf {remote_base}"
    )
    # Cleanup local staging tarball afterwards
    try:
        p = subprocess.run(["ssh", "-o", "BatchMode=yes", host, script], capture_output=True, text=True, timeout=timeout)
    finally:
        local_pack.unlink(missing_ok=True)
        subprocess.run(["ssh", "-o", "BatchMode=yes", host, f"rm -rf {remote_base}"], capture_output=True, timeout=30)
    out = p.stdout + p.stderr
    ok = p.returncode == 0 and "MACOS_CONDA_VERIFY_OK" in out
    return {
        "platform": platform,
        "clean_env": f"ssh {host} fresh {remote_base} (micromamba isolated prefix, cleaned up after run)",
        "rc": p.returncode,
        "pass": ok,
        "stdout_tail": out[-1200:],
    }


def run_macos_local_test(
    channel_dir: Path,
    mm_binary: Path,
    version: str,
    platform: str,
    fixture_fq: Path,
    timeout: int = 600,
) -> dict:
    """Run micromamba install verification directly on the current macOS host (no ssh)."""
    import tempfile

    with tempfile.TemporaryDirectory(prefix="rk_conda_local_test_") as tmp:
        base = Path(tmp)
        local_pack = base / "ch.tar.gz"
        subprocess.run(["tar", "-czf", str(local_pack), "-C", str(channel_dir), "."], check=True)
        mm_dest = base / "micromamba"
        shutil.copy2(mm_binary, mm_dest)
        mm_dest.chmod(0o755)
        shutil.copy2(fixture_fq, base / fixture_fq.name)
        expected_map = python_canonical_counts(fixture_fq, 21)
        exp_path = base / "expected.txt"
        exp_path.write_text("".join(f"{k}\t{v}\n" for k, v in sorted(expected_map.items())), encoding="utf-8")
        script = (
            f"set -e; cd {base}; mkdir -p ch mm_root; tar -xzf {local_pack.name} -C ch; "
            f"export MAMBA_ROOT_PREFIX={base}/mm_root; "
            f"{mm_dest} create -y -q -p {base}/env --override-channels -c file://{base}/ch > /dev/null 2>&1; "
            f"{mm_dest} install -y -p {base}/env --override-channels -c file://{base}/ch rustkmer={version}; "
            f"{base}/env/bin/rustkmer --version; "
            f"{base}/env/bin/rustkmer count -k 21 -C -i {fixture_fq.name} -o {base}/out.rkdb > /dev/null 2>&1; "
            f"{base}/env/bin/rustkmer dump {base}/out.rkdb -f text | grep -v '^#' | sort > {base}/got.txt; "
            f"diff -u {exp_path} {base}/got.txt && echo MACOS_CONDA_VERIFY_OK"
        )
        p = subprocess.run(["bash", "-c", script], capture_output=True, text=True, timeout=timeout)
    out = p.stdout + p.stderr
    return {
        "platform": platform,
        "clean_env": f"local macOS native fresh temporary prefix (micromamba {platform}, cleaned up after run)",
        "rc": p.returncode,
        "pass": p.returncode == 0 and "MACOS_CONDA_VERIFY_OK" in out,
        "stdout_tail": out[-1200:],
    }

def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--version", required=True)
    ap.add_argument("--channel-dir", type=Path, required=True, help="Local conda channel root directory to populate and test")
    ap.add_argument("--work-dir", type=Path, required=True)
    ap.add_argument("--platforms", default="linux-aarch64,linux-64")
    ap.add_argument("--binary-linux-aarch64", type=Path)
    ap.add_argument("--binary-linux-64", type=Path)
    ap.add_argument("--binary-osx-arm64", type=Path)
    ap.add_argument("--binary-osx-64", type=Path)
    ap.add_argument("--mm-linux-aarch64", type=Path, default=Path("/tmp/p22d_mm/micromamba-linux-aarch64"))
    ap.add_argument("--mm-linux-64", type=Path, default=Path("/tmp/p22d_mm/micromamba-linux-64"))
    ap.add_argument("--mm-osx-arm64", type=Path, help="Path to macOS arm64 micromamba binary (or URL auto-downloaded by caller)")
    ap.add_argument("--fixture-fq", type=Path, default=Path("tests/fixtures/input_formats/plain.fq"))
    ap.add_argument("--mac-ssh-host", default=None, help="Optional SSH host (e.g. macstudio) to verify osx-* packages on real macOS")
    ap.add_argument("--out-json", type=Path, required=True)
    args = ap.parse_args(argv)

    args.channel_dir.mkdir(parents=True, exist_ok=True)
    args.work_dir.mkdir(parents=True, exist_ok=True)
    requested = [p.strip() for p in args.platforms.split(",") if p.strip()]
    results = []
    for plat in requested:
        bin_arg = getattr(args, f"binary_{plat.replace('-', '_')}", None)
        if bin_arg is None or not Path(bin_arg).is_file():
            results.append({"platform": plat, "pass": False, "skipped_reason": f"missing prebuilt binary for {plat} (--binary-{plat})"})
            continue
        pkg = build_package(Path(bin_arg), args.version, plat, args.channel_dir)
        entry = {"platform": plat, "package": pkg}
        if plat.startswith("linux-"):
            mm = args.mm_linux_aarch64 if plat == "linux-aarch64" else args.mm_linux_64
            t = run_linux_container_test(plat, args.channel_dir, mm, args.version, args.fixture_fq, args.work_dir)
            entry.update(t)
        else:
            mm_local = args.mm_osx_arm64 or Path("/tmp/p22d_mm/micromamba-osx-arm64")
            if sys.platform == "darwin":
                t = run_macos_local_test(args.channel_dir, mm_local, args.version, plat, args.fixture_fq)
            elif not args.mac_ssh_host:
                entry.update({"pass": False, "skipped_reason": "macOS platform requested on non-darwin host without --mac-ssh-host"})
                results.append(entry)
                continue
            else:
                t = run_macos_ssh_test(args.mac_ssh_host, args.channel_dir, mm_local, args.version, plat, args.fixture_fq)
            entry.update(t)
        results.append(entry)
        print(f"[conda-verify] {plat}: pass={entry.get('pass')} reason={entry.get('skipped_reason', 'ran')}", flush=True)

    all_pass = bool(results) and all(r.get("pass") for r in results)
    report = {
        "schema_version": 1,
        "version": args.version,
        "date": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "channel_dir": str(args.channel_dir.resolve()),
        "platforms_requested": requested,
        "all_pass": all_pass,
        "results": results,
    }
    args.out_json.parent.mkdir(parents=True, exist_ok=True)
    args.out_json.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(json.dumps({"all_pass": all_pass, "platforms": [r.get("platform") for r in results]}, indent=2))
    return 0 if all_pass else 1


if __name__ == "__main__":
    raise SystemExit(main())
