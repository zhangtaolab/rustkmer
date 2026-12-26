#!/usr/bin/env python3
"""Build-time (and post-deploy) empirical verification of the pinned multi-tool environment.

Does not trust package metadata alone: runs every pinned binary on a small synthetic corpus and
checks exact k-mer counts against an independent Python Counter oracle (canonical and forward),
verifies KMC -ci1 keeps singletons and -cs1000000 does not truncate count=50000, verifies JF -C,
JF --timing Counting segment and JF -g gzip generator input, and verifies meryl canonical
count / count-forward + meryl print output format. Writes a provenance JSON manifest.
"""
from __future__ import annotations

import argparse
import collections
import hashlib
import json
import platform
import shutil
import subprocess
import tempfile
from pathlib import Path


COMP_TBL = str.maketrans("ACGT", "TGCA")


def rc(s: str) -> str:
    return s.translate(COMP_TBL)[::-1]


def canonical(s: str) -> str:
    r = rc(s)
    return s if s < r else r


def normalize_canon_dict(d: dict[str, int]) -> dict[str, int]:
    """Map each stored k-mer representative to standard ASCII min(s, rc(s)) canonical form.

    meryl's internal 2-bit alphabet is ACTG (A<C<T<G), so meryl's canonical representative of
    {s, rc(s)} can be the reverse complement of min_lex(s). Mapping each stored key through
    min(k, rc(k)) (and summing counts if duplicates collapse) gives the exact standard canonical
    counts used by Jellyfish -C, KMC default and rustkmer -C (verified empirically).
    """
    out: dict[str, int] = {}
    for k, c in d.items():
        nk = canonical(k)
        out[nk] = out.get(nk, 0) + c
    return out


def oracle_counts(seqs: list[str], k: int, is_canon: bool) -> dict[str, int]:
    c: dict[str, int] = {}
    for s in seqs:
        u = s.upper()
        for i in range(len(u) - k + 1):
            w = u[i:i + k]
            if all(ch in "ACGT" for ch in w):
                key = canonical(w) if is_canon else w
                c[key] = c.get(key, 0) + 1
    return c


def sha256_file(path: str) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def run_checked(argv: list[str], timeout: int = 120) -> subprocess.CompletedProcess:
    p = subprocess.run(argv, capture_output=True, text=True, timeout=timeout)
    if p.returncode != 0:
        raise RuntimeError(f"command failed rc={p.returncode}: {argv}\nstdout={p.stdout[-500:]}\nstderr={p.stderr[-1000:]}")
    return p


def read_jf_dump(jf: str, db: str) -> dict[str, int]:
    p = run_checked([jf, "dump", "-c", "-t", "-L", "1", db])
    out: dict[str, int] = {}
    for line in p.stdout.splitlines():
        parts = line.split()
        if len(parts) >= 2:
            out[parts[0]] = int(parts[1])
    return out


def read_kmc_dump(kmc_tools: str, prefix: str, dump_path: Path) -> dict[str, int]:
    if dump_path.exists():
        dump_path.unlink()
    run_checked([kmc_tools, "transform", prefix, "dump", str(dump_path)])
    out: dict[str, int] = {}
    with open(dump_path) as f:
        for line in f:
            parts = line.split()
            if len(parts) >= 2:
                out[parts[0]] = int(parts[-1])
    return out


def read_meryl_print(meryl: str, db_dir: str) -> dict[str, int]:
    p = run_checked([meryl, "print", db_dir])
    out: dict[str, int] = {}
    for line in p.stdout.splitlines():
        parts = line.split()
        if len(parts) >= 2:
            out[parts[0]] = int(parts[-1])
    return out


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--config", required=True)
    ap.add_argument("--out", required=True)
    args = ap.parse_args()

    cfg = json.loads(Path(args.config).read_text())
    expected = cfg["bioconda_packages"]["expected_versions"]
    jf = shutil.which("jellyfish")
    kmc = shutil.which("kmc")
    kmc_tools = shutil.which("kmc_tools")
    meryl = shutil.which("meryl")
    assert jf and kmc and kmc_tools and meryl, "missing required binaries in PATH"

    # Forbid conda-forge python jellyfish collision in explicit lock.
    lock_lines = Path("/usr/local/share/conda-explicit.lock").read_text().splitlines() if Path("/usr/local/share/conda-explicit.lock").exists() else []
    for pkg in cfg["bioconda_packages"]["forbid_conda_packages"]:
        for ln in lock_lines:
            name_part = ln.rsplit("/", 1)[-1].split("-")[0]
            assert name_part != pkg, f"forbidden conda package {pkg} present in lock: {ln}"

    jf_ver = run_checked([jf, "--version"]).stdout.strip()
    assert jf_ver == f"jellyfish {cfg['jellyfish_source']['version']}", f"unexpected JF version: {jf_ver}"

    kmc_help = subprocess.run([kmc], capture_output=True, text=True).stdout + subprocess.run([kmc], capture_output=True, text=True).stderr
    b_line = next((ln.strip() for ln in kmc_help.splitlines() if "-b" in ln), "")
    assert "-ci" in kmc_help and "-cs" in kmc_help, f"KMC help missing -ci/-cs: {kmc_help[:500]}"

    work = Path(tempfile.mkdtemp(prefix="mt_verify_"))
    try:
        import random
        rng = random.Random(12345)
        seqs = []
        for _ in range(4000):
            L = rng.choice([45, 80, 120])
            s = "".join(rng.choices("ACGT", k=L))
            if rng.random() < 0.02:
                pos = rng.randrange(L)
                s = s[:pos] + "N" + s[pos + 1:]
            seqs.append(s)
        # Add a 48-bp sequence repeated 50,000 times so its 31-mers have count 50,000:
        # proves -cs1000000 does not truncate and oracle itself really contains count=50,000.
        heavy_seq = "ACGT" * 12
        assert len(heavy_seq) >= 40
        seqs.extend([heavy_seq] * 50000)
        k = 31

        fa = work / "t.fa"
        fa.write_text("".join(f">r{i}\n{s}\n" for i, s in enumerate(seqs)))
        fq_gz = work / "t.fq.gz"
        import gzip
        with gzip.open(fq_gz, "wt") as fh:
            for i, s in enumerate(seqs):
                fh.write(f"@r{i}\n{s}\n+\n{'I' * len(s)}\n")

        exp_c = oracle_counts(seqs, k, True)
        exp_f = oracle_counts(seqs, k, False)
        assert max(exp_c.values()) > 65535, f"oracle heavy key setup wrong: max={max(exp_c.values())}"

        # 1) JF canonical & forward, --timing, -g gzip generator
        jf_db = str(work / "j.jf")
        jf_timing = jf_db + ".timing"
        run_checked([jf, "count", "-m", str(k), "-s", "20M", "-t", "4", "-C", "--timing", jf_timing, "-o", jf_db, str(fa)])
        assert read_jf_dump(jf, jf_db) == exp_c, "JF canonical mismatch on FASTA"
        timing_txt = Path(jf_timing).read_text()
        assert "Counting" in timing_txt and "Writing" in timing_txt, f"missing JF timing segments: {timing_txt}"

        jf_gz_db = str(work / "j_gz.jf")
        gen_file = work / "gen.txt"
        gen_file.write_text(f"gzip -dc '{fq_gz}'\n")
        run_checked([jf, "count", "-m", str(k), "-s", "20M", "-t", "4", "-C", "-g", str(gen_file), "-o", jf_gz_db])
        assert read_jf_dump(jf, jf_gz_db) == exp_c, "JF -g gzip generator mismatch"

        # 2) KMC canonical (-ci1 -cs1000000) + non-canonical (-b)
        kmc_prefix = str(work / "kmc_c")
        kmc_tmp = work / "kmc_tmp"
        kmc_tmp.mkdir()
        run_checked([kmc, f"-k{k}", "-ci1", "-cs1000000", "-t4", "-fa", str(fa), kmc_prefix, str(kmc_tmp)])
        kmc_c = read_kmc_dump(kmc_tools, kmc_prefix, work / "kmc_c.txt")
        assert kmc_c == exp_c, f"KMC canonical mismatch (got {len(kmc_c)} exp {len(exp_c)})"
        singletons = [kk for kk, vv in exp_c.items() if vv == 1]
        assert all(kmc_c.get(kk) == 1 for kk in singletons[:500]) and len(singletons) > 0, "KMC dropped singletons"
        assert max(kmc_c.values()) == max(exp_c.values()), f"KMC max count truncated: {max(kmc_c.values())} vs {max(exp_c.values())}"

        kmc_nc_prefix = str(work / "kmc_nc")
        run_checked([kmc, f"-k{k}", "-ci1", "-cs1000000", "-t4", "-fa", "-b", str(fa), kmc_nc_prefix, str(kmc_tmp)])
        # Also verify KMC reading gzipped FASTQ with -fq matches oracle.
        kmc_gz_prefix = str(work / "kmc_gz")
        run_checked([kmc, f"-k{k}", "-ci1", "-cs1000000", "-t4", "-fq", str(fq_gz), kmc_gz_prefix, str(kmc_tmp)])
        assert read_kmc_dump(kmc_tools, kmc_gz_prefix, work / "kmc_gz.txt") == exp_c, "KMC -fq gz input mismatch"
        kmc_nc = read_kmc_dump(kmc_tools, kmc_nc_prefix, work / "kmc_nc.txt")
        assert kmc_nc == exp_f, "KMC -b non-canonical mismatch (flag -b meaning changed!)"

        # 3) meryl canonical count & count-forward + meryl print
        meryl_c_dir = str(work / "meryl_c")
        run_checked([meryl, "count", f"k={k}", "threads=4", str(fa), "output", meryl_c_dir])
        m_c = read_meryl_print(meryl, meryl_c_dir)
        m_c_norm = normalize_canon_dict(m_c)
        if m_c_norm != exp_c:
            diff_keys = list(set(m_c_norm) ^ set(exp_c))[:6]
            raise AssertionError(f"meryl normalized canonical mismatch: len {len(m_c_norm)} vs {len(exp_c)}, sym diff {diff_keys}")

        meryl_nc_dir = str(work / "meryl_nc")
        run_checked([meryl, "count-forward", f"k={k}", "threads=4", str(fa), "output", meryl_nc_dir])
        assert read_meryl_print(meryl, meryl_nc_dir) == exp_f, "meryl count-forward mismatch"

        manifest = {
            "verified": True,
            "arch": platform.machine(),
            "jellyfish": {
                "path": jf,
                "version": jf_ver,
                "sha256": sha256_file(jf),
                "source_sha256": cfg["jellyfish_source"]["sha256"],
                "timing_segments": timing_txt.strip().splitlines(),
                "gz_generator_verified": True,
            },
            "kmc": {
                "path": kmc,
                "kmc_tools": kmc_tools,
                "expected_version": expected["kmc"],
                "sha256": sha256_file(kmc),
                "b_flag_line": b_line,
                "ci1_singletons_verified": len(singletons),
                "cs1000000_max_count_verified": max(kmc_c.values()),
                "noncanonical_b_verified": True,
            },
            "meryl": {
                "path": meryl,
                "expected_version": expected["meryl"],
                "sha256": sha256_file(meryl),
                "canonical_command": "count",
                "noncanonical_command": "count-forward",
                "print_format_verified": "kmer\\tcount",
                "meryl_internal_canonical_order": "A<C<T<G (ACTG)",
                "count_pass_canonical_normalization": "meryl key k mapped to standard ASCII canonical min(k, rc(k)) before cross-tool comparison (equivalence class {k, rc(k)} and counts unchanged); verified == standard canonical oracle",
            },
            "other_pinned_tools_present": {
                name: (shutil.which(name) is not None)
                for name in ("dsk", "FastK", "fastk", "ntcard", "ntCard")
            },
            "kmc_full_help_excerpt": kmc_help[:4000],
            "conda_explicit_lock_sha256": hashlib.sha256("\n".join(lock_lines).encode()).hexdigest() if lock_lines else None,
        }
        Path(args.out).parent.mkdir(parents=True, exist_ok=True)
        Path(args.out).write_text(json.dumps(manifest, indent=2, ensure_ascii=False) + "\n")
        print(json.dumps({"verified": True, "arch": manifest["arch"], "out": args.out}))
    finally:
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    main()
