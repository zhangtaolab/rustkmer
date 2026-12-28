# Snakemake wrapper for rustkmer (10-minute quickstart)

This directory provides a small local Snakemake pipeline that drives the native
`rustkmer` binary end to end (no external wrapper dependencies):

1. `count` builds a canonical `.rkdb` database from one or more FASTQ/FASTA files.
2. `histogram --database` writes the matching two-column `coverage<TAB>frequency` histogram.
3. `fastq-stats` audits reads, bases and valid `k`-mer windows and records `input_file_sha256`.
4. `lineage-audit` verifies three-layer lineage consistency (budget, metadata, sampled
   content identity via M1 KMV rules) and returns `rc=0` on consistent data (`rc=4` on mismatches).

## 1. Build `rustkmer` (once, ~1 minute)

```bash
cargo build --release --locked
export RK_BIN="$PWD/target/release/rustkmer"
export RK_REPO="$PWD"
```

## 2. Create a tiny toy FASTQ input (~10 seconds)

```bash
mkdir -p /tmp/rk-snakemake-demo
cd /tmp/rk-snakemake-demo
python3 - <<'PY'
import random
rng = random.Random(42)
genome = "".join(rng.choice("ACGT") for _ in range(20_000))
with open("reads.fq", "w") as fh:
    for i in range(6000):
        s = rng.randrange(len(genome) - 120)
        seq = genome[s:s+120]
        fh.write(f"@r{i}\n{seq}\n+\n{'I'*len(seq)}\n")
PY
```

## 3. Install Snakemake (if not already installed)

```bash
python3 -m pip install --user 'snakemake>=8,<10'
```

## 4. Write a JSON config file and run

Using `--configfile` avoids shell quoting pitfalls of list values:

```bash
python3 - <<'PY'
import json, os
cfg = {
    "rustkmer_bin": os.environ["RK_BIN"],
    "outdir": os.path.join(os.getcwd(), "results"),
    "samples": ["reads.fq"],
    "k": 31,
    "canonical": True,
    "threads": 2,
}
open("config.json", "w").write(json.dumps(cfg, indent=2) + "\n")
PY

snakemake -s "$RK_REPO/examples/snakemake/Snakefile" --cores 2 --configfile config.json --dry-run
snakemake -s "$RK_REPO/examples/snakemake/Snakefile" --cores 2 --configfile config.json
```

Expected outputs under `results/`:

- `sample.k31.rkdb` — counted k-mer database
- `sample.k31.hist` — two-column histogram (`coverage<TAB>frequency`)
- `reads.k31.fastq-stats.json` — FASTQ audit report with `input_file_sha256`
- `sample.lineage-audit.json` — three-layer lineage audit report (lineage audit prints
  `Lineage audit passed: reads=6000, bases=720000, ...` on this toy dataset)

`config.example.json` in this directory is a ready-to-copy template. You can also pass
simple scalar overrides after `--config`, e.g. `--config k=31 canonical=False outdir=results_nc`
(keep complex list values in `--configfile`).

## Configuration keys

| Key | Default | Meaning |
|---|---|---|
| `rustkmer_bin` | `rustkmer` | Path to the `rustkmer` executable (uses `PATH` by default) |
| `samples` | `["reads.fq"]` | List of FASTQ/FASTA inputs (plain or `.gz`/`.bz2`/`.xz`/`.zst` — compression and FASTA/FASTQ kind sniffed by content magic, not filename extension) |
| `k` | `31` | K-mer length in `1..=64` |
| `canonical` | `True` | Pass `-C` canonical counting to `count` |
| `threads` | `2` | Threads passed to `count -t` |
| `outdir` | `results` | Output directory for generated files |

`lineage-audit` is strand-aware: it reads the database header's `canonical` bit and
applies matching canonicalization to sampled FASTQ keys, so both `canonical=True` and
`canonical=False` pass on matching inputs (both modes verified locally on the toy dataset).

## Negative control (lineage tampering)

Tampering `--expected-bases` or feeding a different FASTQ to `lineage-audit` makes it return
non-zero (`rc=4` with diagnostic JSON written), so a Snakemake run fails closed rather than
silently passing inconsistent inputs.
