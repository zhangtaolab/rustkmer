"""Phase 22c A4 workflow wrapper and local Nextflow module verification.

Always runs (CI without external tools): structural/meta contracts on modules and wrappers.
Conditionally runs end-to-end (skipped cleanly when tools are absent or release binary missing):
- Snakemake wrapper (`examples/snakemake/Snakefile`) with independent Python Counter oracle and negative controls.
- Nextflow local modules (`modules/local/` + `examples/nextflow/main.nf`) with independent Python Counter oracle.

Env overrides for tool discovery:
  RUSTKMER_BIN, RUSTKMER_SNAKEMAKE_BIN, RUSTKMER_NEXTFLOW_BIN, JAVA_HOME (must be Java >= 17 for Nextflow).
"""
from __future__ import annotations

import json
import os
import random
import shutil
import subprocess
import tempfile
import unittest
from collections import Counter
from pathlib import Path

REPO = Path(__file__).resolve().parents[3]
LOCAL_MODULES = [
    "rustkmer_count",
    "rustkmer_histogram",
    "rustkmer_query_per_read",
]

_COMP = str.maketrans("ACGT", "TGCA")


def canon_kmer(s: str) -> str:
    rc = s.translate(_COMP)[::-1]
    return s if s <= rc else rc


def python_canonical_hist(fq_path: Path, k: int) -> dict[int, int]:
    cnt: Counter[str] = Counter()
    with fq_path.open() as fh:
        lines = [l.strip() for l in fh if l.strip()]
    for i in range(0, len(lines), 4):
        seq = lines[i + 1].upper()
        for j in range(len(seq) - k + 1):
            w = seq[j : j + k]
            if all(c in "ACGT" for c in w):
                cnt[canon_kmer(w)] += 1
    hist: Counter[int] = Counter(cnt.values())
    return dict(hist)


def read_rk_hist(path: Path) -> dict[int, int]:
    hist: dict[int, int] = {}
    for line in path.read_text().splitlines():
        if not line.strip() or line.startswith("#"):
            continue
        a, b = line.split()[:2]
        if int(b) > 0:
            hist[int(a)] = int(b)
    return hist


def make_toy_fastq(path: Path, n_reads: int, seed: int, genome_len: int = 30_000) -> Path:
    rng = random.Random(seed)
    genome = "".join(rng.choice("ACGT") for _ in range(genome_len))
    with path.open("w") as fh:
        for i in range(n_reads):
            s = rng.randrange(len(genome) - 120)
            seq = genome[s : s + 120]
            fh.write(f"@r{i}\n{seq}\n+\n{'I' * 120}\n")
    return path


def find_rk_binary() -> Path | None:
    env_bin = os.environ.get("RUSTKMER_BIN")
    if env_bin and Path(env_bin).is_file():
        return Path(env_bin)
    rel = REPO / "target/release/rustkmer"
    if rel.is_file():
        return rel
    return None


def find_snakemake() -> str | None:
    cand = os.environ.get("RUSTKMER_SNAKEMAKE_BIN") or shutil.which("snakemake")
    if cand and Path(cand).exists():
        return cand
    local_tmp = Path("/tmp/p22c_tools/sm_venv/bin/snakemake")
    return str(local_tmp) if local_tmp.exists() else None


def java_major(java_bin: str) -> int:
    try:
        p = subprocess.run([java_bin, "-version"], capture_output=True, text=True, timeout=15)
        txt = p.stderr + p.stdout
        import re

        m = re.search(r'version "(\d+)(?:\.(\d+))?', txt)
        if not m:
            return 0
        major = int(m.group(1))
        if major == 1 and m.group(2):
            major = int(m.group(2))
        return major
    except Exception:
        return 0


def find_java17_home() -> str | None:
    for home in [os.environ.get("JAVA_HOME"), "/tmp/p22c_tools/jdk17"]:
        if home and (Path(home) / "bin/java").exists() and java_major(str(Path(home) / "bin/java")) >= 17:
            return home
    sys_java = shutil.which("java")
    if sys_java and java_major(sys_java) >= 17:
        return str(Path(sys_java).resolve().parents[1])
    return None


def find_nextflow() -> str | None:
    cand = os.environ.get("RUSTKMER_NEXTFLOW_BIN") or shutil.which("nextflow")
    if cand and Path(cand).exists():
        return cand
    local_tmp = Path("/tmp/p22c_tools/nextflow")
    return str(local_tmp) if local_tmp.exists() else None


class WorkflowWrapperStaticContractsTests(unittest.TestCase):
    """Pure stdlib structural checks — always run in CI on Python >= 3.11."""

    def test_local_modules_main_nf_and_meta_yml_contracts(self):
        for mod in LOCAL_MODULES:
            d = REPO / "modules/local" / mod
            main_nf = d / "main.nf"
            meta_yml = d / "meta.yml"
            self.assertTrue(main_nf.is_file(), f"missing {main_nf}")
            self.assertTrue(meta_yml.is_file(), f"missing {meta_yml}")
            src = main_nf.read_text()
            self.assertIn("process ", src)
            self.assertIn("input:", src)
            self.assertIn("output:", src)
            self.assertIn("script:", src)
            self.assertIn("versions.yml", src)
            self.assertIn('emit: versions', src)
            self.assertIn("task.ext.rustkmer_bin ?: 'rustkmer'", src)
            # Output template prefix expression and script prefix variable must agree.
            self.assertIn('path("${task.ext.prefix ?: meta.id}', src)
            self.assertIn('def prefix = task.ext.prefix ?: "${meta.id}"', src)

            meta = meta_yml.read_text()
            for key in ("name:", "description:", "keywords:", "tools:", "input:", "output:", "authors:"):
                self.assertIn(key, meta, f"{meta_yml} missing {key}")

    def test_example_workflows_reference_existing_modules_and_valid_config(self):
        nf_main = (REPO / "examples/nextflow/main.nf").read_text()
        for mod in LOCAL_MODULES:
            rel = f"../../modules/local/{mod}/main.nf"
            self.assertIn(rel, nf_main)
            self.assertTrue((REPO / "examples/nextflow" / rel).resolve().is_file())

        cfg = json.loads((REPO / "examples/snakemake/config.example.json").read_text())
        for key in ("rustkmer_bin", "outdir", "samples", "k", "canonical", "threads"):
            self.assertIn(key, cfg)

        snakefile = (REPO / "examples/snakemake/Snakefile").read_text()
        self.assertIn("rule count_db:", snakefile)
        self.assertIn("rule lineage_audit_report:", snakefile)


class SnakemakeEndToEndTests(unittest.TestCase):
    def test_snakemake_pipeline_oracle_and_negative_controls(self):
        rk = find_rk_binary()
        sm = find_snakemake()
        if rk is None or sm is None:
            self.skipTest("requires built target/release/rustkmer (or RUSTKMER_BIN) and snakemake")

        k = 31
        with tempfile.TemporaryDirectory(prefix="p22c_sm_e2e_") as td:
            wd = Path(td)
            fq_a = make_toy_fastq(wd / "reads.fq", 4000, seed=42, genome_len=25_000)
            outdir = wd / "results"
            cfg = {
                "rustkmer_bin": str(rk),
                "outdir": str(outdir),
                "samples": [str(fq_a)],
                "k": k,
                "canonical": True,
                "threads": 2,
            }
            cfg_path = wd / "config.json"
            cfg_path.write_text(json.dumps(cfg, indent=2))
            base_cmd = [sm, "-s", str(REPO / "examples/snakemake/Snakefile"), "--cores", "2", "--configfile", str(cfg_path)]

            p = subprocess.run(base_cmd, cwd=str(wd), capture_output=True, text=True, timeout=180)
            self.assertEqual(p.returncode, 0, f"Snakemake run failed:\n{p.stdout[-1500:]}\n{p.stderr[-2000:]}")

            db = outdir / f"sample.k{k}.rkdb"
            hist = outdir / f"sample.k{k}.hist"
            stats = outdir / f"reads.k{k}.fastq-stats.json"
            audit = outdir / "sample.lineage-audit.json"
            for path in (db, hist, stats, audit):
                self.assertTrue(path.is_file() and path.stat().st_size > 0, f"missing wrapper output {path}")

            self.assertEqual(read_rk_hist(hist), python_canonical_hist(fq_a, k), "histogram must match independent Python Counter")
            self.assertEqual(json.loads(audit.read_text()).get("status"), "pass")

            # Negative control 1: config guard rejects invalid k in Snakefile itself (workflow cannot start).
            bad_cfg = dict(cfg, k=65)
            bad_cfg_path = wd / "bad_config.json"
            bad_cfg_path.write_text(json.dumps(bad_cfg))
            p_bad = subprocess.run(
                [sm, "-s", str(REPO / "examples/snakemake/Snakefile"), "--cores", "2", "--configfile", str(bad_cfg_path), "--dry-run"],
                cwd=str(wd),
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertNotEqual(p_bad.returncode, 0, "Snakefile must fail closed on k=65")

            # Negative control 2: underlying lineage-audit step fails closed on cross-sample mismatch.
            fq_b = make_toy_fastq(wd / "other.fq", 4000, seed=999, genome_len=25_000)
            stats_b = wd / "other.stats.json"
            subprocess.run([str(rk), "fastq-stats", "-i", str(fq_b), "-k", str(k), "-o", str(stats_b)], check=True, capture_output=True)
            neg_out = wd / "neg_audit.json"
            p_neg = subprocess.run(
                [str(rk), "lineage-audit", "--fastq-stats", str(stats_b), "--database", str(db), "--histogram", str(hist), "-o", str(neg_out)],
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertEqual(p_neg.returncode, 4, f"cross-sample lineage audit must fail with rc=4: {p_neg.stderr[-300:]}")


class NextflowEndToEndTests(unittest.TestCase):
    def test_nextflow_local_modules_pipeline_oracle(self):
        rk = find_rk_binary()
        nf = find_nextflow()
        jhome = find_java17_home()
        if rk is None or nf is None or jhome is None:
            self.skipTest("requires built rustkmer, nextflow, and JDK >= 17 (set RUSTKMER_NEXTFLOW_BIN / JAVA_HOME)")

        k = 21
        with tempfile.TemporaryDirectory(prefix="p22c_nf_e2e_") as td:
            wd = Path(td)
            fq = make_toy_fastq(wd / "nf_sample.fq", 1200, seed=123, genome_len=30_000)
            outdir = wd / "results"

            env = dict(os.environ)
            env["JAVA_HOME"] = jhome
            env["JAVA_CMD"] = str(Path(jhome) / "bin/java")
            env["PATH"] = str(Path(jhome) / "bin") + ":" + env.get("PATH", "")
            # Reuse pre-cached Nextflow framework jars if present to avoid network on repeat runs.
            if "NXF_HOME" not in env and Path("/tmp/p22c_tools/nxf_home").is_dir():
                env["NXF_HOME"] = "/tmp/p22c_tools/nxf_home"

            cmd = [
                nf,
                "run",
                str(REPO / "examples/nextflow/main.nf"),
                "-profile",
                "test",
                "--input",
                str(fq),
                "--outdir",
                str(outdir),
                "--rustkmer_bin",
                str(rk),
                "--k",
                str(k),
                "-w",
                str(wd / "work"),
            ]
            p = subprocess.run(cmd, cwd=str(wd), env=env, capture_output=True, text=True, timeout=300)
            self.assertEqual(p.returncode, 0, f"Nextflow run failed:\n{p.stdout[-2000:]}\n{p.stderr[-2500:]}")

            hist = outdir / "RUSTKMER_HISTOGRAM" / "nf_sample.hist"
            db = outdir / "RUSTKMER_COUNT" / "nf_sample.rkdb"
            tsv = outdir / "RUSTKMER_QUERY_PER_READ" / "nf_sample.per_read.tsv"
            for path in (hist, db, tsv):
                self.assertTrue(path.is_file() and path.stat().st_size > 0, f"missing Nextflow module output {path}")

            self.assertEqual(read_rk_hist(hist), python_canonical_hist(fq, k), "Nextflow histogram matches Python Counter")

            lines = tsv.read_text().splitlines()
            self.assertEqual(
                lines[0],
                "read_id\ttotal_valid_windows\tmatched_windows\tmatched_fraction\tmean_count",
            )
            rows = [l.split("\t") for l in lines[1:] if l.strip()]
            self.assertEqual(len(rows), 1200)
            self.assertTrue(all(int(r[1]) == int(r[2]) and float(r[3]) == 1.0 for r in rows), "self-query reads must match 100%")

            for sub in ("RUSTKMER_COUNT", "RUSTKMER_HISTOGRAM", "RUSTKMER_QUERY_PER_READ"):
                vfile = outdir / sub / "versions.yml"
                self.assertTrue(vfile.is_file(), f"missing {vfile}")
                self.assertIn("rustkmer:", vfile.read_text())


if __name__ == "__main__":
    unittest.main()
