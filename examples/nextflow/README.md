# Local Nextflow test pipeline for `modules/local/` (Phase 22c)

This directory provides a runnable DSL2 test workflow that exercises the three
in-repository nf-core-style local Nextflow modules under `modules/local/`:

1. `RUSTKMER_COUNT` (`modules/local/rustkmer_count/`) — counts reads into an RKDB `.rkdb` database.
2. `RUSTKMER_HISTOGRAM` (`modules/local/rustkmer_histogram/`) — writes a Jellyfish-compatible two-column `.hist` histogram from the database.
3. `RUSTKMER_QUERY_PER_READ` (`modules/local/rustkmer_query_per_read/`) — computes per-read hit-rate metrics against the database using `query --per-read`.

## Prerequisites

- **Java 17+** (`java -version`; Nextflow 24+ requires Java 17 or newer).
- **Nextflow 23+** (`nextflow -version`; tested locally on Nextflow **26.10.9** with Temurin JDK 17.0.21 — modules use Nextflow-26-compatible strict syntax for `output` path templates).
- A built `rustkmer` binary (release recommended):

```bash
cargo build --release --locked
export RK_BIN="$PWD/target/release/rustkmer"
```

## Run locally (without polluting the repository)

`nextflow` writes a `work/` directory and `.nextflow.log` in the **current working
directory**, so run from a scratch directory (or pass `-w /tmp/...`):

```bash
mkdir -p /tmp/rk-nf-demo && cd /tmp/rk-nf-demo
python3 - <<'PY'
import random
rng = random.Random(42)
genome = "".join(rng.choice("ACGT") for _ in range(30_000))
with open("reads.fq", "w") as fh:
    for i in range(2000):
        s = rng.randrange(len(genome) - 120)
        seq = genome[s:s+120]
        fh.write(f"@r{i}\n{seq}\n+\n{'I'*120}\n")
PY

nextflow run /path/to/rustkmer/examples/nextflow/main.nf \
  -profile test \
  --input "$PWD/reads.fq" \
  --outdir "$PWD/results" \
  --rustkmer_bin "/path/to/rustkmer/target/release/rustkmer" \
  -w "$PWD/work"
```

Expected published outputs under `results/`:

| Path | Producer module | Description |
|---|---|---|
| `results/RUSTKMER_COUNT/<sample>.rkdb` | `RUSTKMER_COUNT` | RKDB v3 k-mer database |
| `results/RUSTKMER_COUNT/versions.yml` | `RUSTKMER_COUNT` | Software version manifest |
| `results/RUSTKMER_HISTOGRAM/<sample>.hist` | `RUSTKMER_HISTOGRAM` | Two-column `coverage<TAB>frequency` histogram |
| `results/RUSTKMER_HISTOGRAM/versions.yml` | `RUSTKMER_HISTOGRAM` | Software version manifest |
| `results/RUSTKMER_QUERY_PER_READ/<sample>.per_read.tsv` | `RUSTKMER_QUERY_PER_READ` | Per-read `read_id`, `total_valid_windows`, `matched_windows`, `matched_fraction`, `mean_count` |
| `results/RUSTKMER_QUERY_PER_READ/versions.yml` | `RUSTKMER_QUERY_PER_READ` | Software version manifest |

On this self-counted toy dataset every read's ACGT-only windows are present in its
own database, so `matched_fraction` is `1.0` for every record and the histogram
matches an independent Python `collections.Counter` canonical histogram bin-for-bin.

## Parameters (`nextflow.config`)

| Parameter | Default | Meaning |
|---|---|---|
| `input` | `null` (required at run time) | Path to one FASTA/FASTQ file (plain or gz/bz2/xz/zst; magic sniffed) |
| `outdir` | `results` | Directory where module outputs and `versions.yml` files are published (subfolder per process name) |
| `k` | `21` | K-mer length (`1..=64`) passed to `RUSTKMER_COUNT` |
| `canonical` | `true` | Pass `-C` canonical counting to `RUSTKMER_COUNT` |
| `rustkmer_bin` | `rustkmer` | Binary path passed via `ext.rustkmer_bin` to all three modules |

Automated verification lives in
`scripts/bench/tests/test_p22_workflow_wrappers.py` (runs pure-Python structural
contracts everywhere; runs the full Nextflow and Snakemake pipelines end-to-end
against an independent Python `Counter` oracle when `nextflow`/JDK 17+ or
`snakemake` are available, and skips gracefully when they are not installed).
