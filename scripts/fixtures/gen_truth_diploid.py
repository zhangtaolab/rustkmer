#!/usr/bin/env python3
"""Deterministic ground-truth diploid FASTQ generator for Report 02 §6.2.

Ground truth is constructed explicitly and saved to JSON, with zero reliance on
unpersisted shell heredocs:
- haploid length L = 50,000 bp (haplotype A drawn uniformly from ACGT with fixed seed)
- heterozygosity het = 0.01 exactly: 500 distinct positions chosen by rng.sample,
  each replaced by a different base on haplotype B
- per-haplotype physical depth D = 30x via exact number of 120 bp reads per haplotype:
  n_reads_per_hap = round(L * D / L_read) = 12,500 reads per haplotype
- Pure-Python, standard library only, fixed seed = 20261225.
"""
from __future__ import annotations
import json, random
from pathlib import Path

SEED = 20261225
L_HAP = 50_000
HET = 0.01
DEPTH_HAP = 30
READ_LEN = 120
K = 31

def revcomp(s: str) -> str:
    return s.translate(str.maketrans("ACGT", "TGCA"))[::-1]

SUB_CHOICES = {"A": "CGT", "C": "AGT", "G": "ACT", "T": "ACG"}


def generate_case(
    out_dir: Path,
    *,
    name: str,
    L: int,
    het: float,
    depth: float,
    err: float,
    seed: int,
    k: int = K,
    ploidy: int = 2,
    read_len: int = READ_LEN,
) -> dict:
    """Generate a parameterized ground-truth (poly)ploid FASTQ case.

    - `het` is branch substitution rate per non-reference homolog relative to reference
      haplotype 0 (`round(L * het)` exact distinct SNP positions per homolog).
    - `depth` is physical read depth per haplotype; total reads = ploidy * round(L*depth/read_len).
    - `err` is uniform per-base substitution error rate applied independently to reads.
    - Pure Python stdlib, fully deterministic given `seed`.
    """
    out_dir = Path(out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    if L <= read_len:
        raise ValueError(f"L ({L}) must exceed read_len ({read_len})")
    if ploidy < 1:
        raise ValueError("ploidy must be >= 1")
    rng = random.Random(seed)
    bases = ("A", "C", "G", "T")
    hap_ref = "".join(rng.choice(bases) for _ in range(L))
    haps = [hap_ref]
    for _ in range(1, ploidy):
        n_snp = round(L * het)
        positions = sorted(rng.sample(range(L), n_snp))
        lst = list(hap_ref)
        for p in positions:
            lst[p] = SUB_CHOICES[lst[p]][rng.randrange(3)]
        haps.append("".join(lst))

    n_reads_hap = max(1, round(L * depth / read_len))
    max_start = L - read_len
    trans = str.maketrans("ACGT", "TGCA")
    err_rng = random.Random(seed ^ 0x5DEECE66)
    fq_path = out_dir / f"{name}.fq"
    with fq_path.open("w") as fh:
        buf = []
        idx = 0
        for hs in haps:
            for _ in range(n_reads_hap):
                st = rng.randint(0, max_start)
                s = hs[st:st + read_len]
                if rng.random() < 0.5:
                    s = s.translate(trans)[::-1]
                if err > 0.0:
                    arr = list(s)
                    for j in range(read_len):
                        if err_rng.random() < err:
                            arr[j] = SUB_CHOICES[arr[j]][err_rng.randrange(3)]
                    s = "".join(arr)
                buf.append(f"@read_{idx}\n{s}\n+\n{'I' * read_len}\n")
                idx += 1
                if len(buf) >= 5000:
                    fh.write("".join(buf))
                    buf.clear()
        if buf:
            fh.write("".join(buf))

    return {
        "name": name,
        "L_hap_bp": L,
        "het_branch": het,
        "depth_per_haplotype": depth,
        "err": err,
        "seed": seed,
        "k": k,
        "ploidy": ploidy,
        "read_length": read_len,
        "total_reads": idx,
        "theoretical_error_kmer_fraction": 1.0 - (1.0 - err) ** k,
        "fastq": str(fq_path),
    }


def main(out_dir: Path):
    out_dir.mkdir(parents=True, exist_ok=True)
    rng = random.Random(SEED)
    bases = ["A", "C", "G", "T"]
    hap_a = "".join(rng.choice(bases) for _ in range(L_HAP))
    n_snps = round(L_HAP * HET)
    snp_pos = sorted(rng.sample(range(L_HAP), n_snps))
    b_list = list(hap_a)
    for p in snp_pos:
        orig = b_list[p]
        choices = [c for c in bases if c != orig]
        b_list[p] = rng.choice(choices)
    hap_b = "".join(b_list)

    (out_dir / "hapA.fa").write_text(f">hapA\n{hap_a}\n")
    (out_dir / "hapB.fa").write_text(f">hapB\n{hap_b}\n")

    n_reads_hap = round(L_HAP * DEPTH_HAP / READ_LEN)
    reads = []
    for hname, seq in (("A", hap_a), ("B", hap_b)):
        for r in range(n_reads_hap):
            start = rng.randint(0, L_HAP - READ_LEN)
            s = seq[start:start + READ_LEN]
            # 50% strand orientation (both strands sequenced; canonical -C merges strand orientation)
            if rng.random() < 0.5:
                s = revcomp(s)
            reads.append(f"@read_{hname}_{r}\n{s}\n+\n{'I' * READ_LEN}\n")
    rng.shuffle(reads)
    fq = out_dir / "truth_diploid.fq"
    fq.write_text("".join(reads))

    # Also a 1%-error version with deterministic substitution errors
    rng_err = random.Random(SEED + 1)
    err_reads = []
    n_err_bases = 0
    for block in reads:
        lines = block.strip().split("\n")
        seq = list(lines[1])
        for j in range(len(seq)):
            if rng_err.random() < 0.01:
                orig = seq[j]
                seq[j] = rng_err.choice([c for c in bases if c != orig])
                n_err_bases += 1
        lines[1] = "".join(seq)
        err_reads.append("\n".join(lines) + "\n")
    fq_err = out_dir / "truth_diploid_err1pct.fq"
    fq_err.write_text("".join(err_reads))

    gt = {
        "seed": SEED,
        "L_hap_bp": L_HAP,
        "diploid_span_bp": 2 * L_HAP,
        "n_snp_sites": n_snps,
        "het_exact_realized": n_snps / L_HAP,
        "read_length": READ_LEN,
        "n_reads_per_haplotype": n_reads_hap,
        "total_reads": 2 * n_reads_hap,
        "total_bases": 2 * n_reads_hap * READ_LEN,
        "per_haplotype_physical_depth": DEPTH_HAP,
        "k": K,
        "expected_homozygous_kmer_depth": 2 * DEPTH_HAP * (READ_LEN - K + 1) / READ_LEN,
        "expected_heterozygous_alt_kmer_depth": DEPTH_HAP * (READ_LEN - K + 1) / READ_LEN,
        "clean_fastq": str(fq),
        "err1pct_fastq": str(fq_err),
        "err1pct_realized_substitution_rate": n_err_bases / (2 * n_reads_hap * READ_LEN),
    }
    (out_dir / "ground_truth.json").write_text(json.dumps(gt, indent=2))
    print(json.dumps(gt, indent=2))
    return gt

if __name__ == "__main__":
    import sys
    main(Path(sys.argv[1]))
