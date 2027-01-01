# Snakemake Example Workflow

## Overview

Minimal local Snakemake wrapper (Phase 18 §18a item 6) exercising a rustkmer provenance chain: `count` → `histogram` → `fastq-stats` → `lineage-audit`. Config-driven via `config.example.json` (`rustkmer_bin`, `outdir`, `samples`, `k`, `canonical`, `threads`). Unlike the Nextflow example, this workflow exercises the `fastq-stats` and `lineage-audit` CLI surface.

## Interface

- `rule all` aggregates the database, histogram, and lineage-audit outputs (`[examples/snakemake/Snakefile:rule all]`).
- `rule count_db`: `{RK} count -k {K} {CANON_FLAG} -i {input.reads} -o {output.db} -t {params.threads}` (`[examples/snakemake/Snakefile:count_db]`).
- `rule db_histogram`: `{RK} histogram --database {input.db} -o {output.hist}` (`[examples/snakemake/Snakefile:db_histogram]`).
- `rule fastq_stats_report`: `{RK} fastq-stats -i {input.reads} -k {K} -o {output.stats}` (`[examples/snakemake/Snakefile:fastq_stats_report]`).
- `rule lineage_audit_report`: `{RK} lineage-audit --fastq-stats {input.stats} --database {input.db} --histogram {input.hist} --output {output.audit}` (`[examples/snakemake/Snakefile:lineage_audit_report]`).
- Config defaults: `RK = shlex.quote(rustkmer_bin)` (default `rustkmer`), `K = 31`, `CANONICAL = True` (`-C`), `OUTDIR = results`, `THREADS = 2`, `SAMPLES = ["reads.fq"]` (`[examples/snakemake/Snakefile:RK]`, `[examples/snakemake/config.example.json]`).

## Invariants

- `k` validated `1..=64` (else `ValueError`); `samples` must list at least one FASTQ/FASTA path (else `ValueError`) (`[examples/snakemake/Snakefile:K]`).
- `canonical` defaults to `True`, emitting `-C` (`[examples/snakemake/Snakefile:CANON_FLAG]`).
- The binary path is shell-quoted via `shlex.quote` (`[examples/snakemake/Snakefile:RK]`).

## Side Effects

- Executes `rustkmer count`/`histogram`/`fastq-stats`/`lineage-audit` in `shell` rules; writes `sample.k{K}.rkdb`, `sample.k{K}.hist`, `reads.k{K}.fastq-stats.json`, and `sample.lineage-audit.json` under `OUTDIR` (`[examples/snakemake/Snakefile:count_db]`, `[examples/snakemake/Snakefile:lineage_audit_report]`).

## Verification

- Run: `None` (Snakemake example; `snakemake -s examples/snakemake/Snakefile --cores 2 --config rustkmer_bin=… samples='["reads.fq"]' k=31 canonical=True`)
