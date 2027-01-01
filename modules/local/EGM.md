# modules/local

## Overview

Local Nextflow process modules wrapping rustkmer subcommands for nf-core-style pipelines. Each module directory holds a `main.nf` (process definition with input/output channels, `ext` options, and a script block invoking the `rustkmer` binary) and a `meta.yml` (tool metadata, input/output documentation). No container directive is set; the binary resolves from `PATH` or `ext.rustkmer_bin`.

## Subdirectories & Boundaries

- `rustkmer_count`: [./rustkmer_count/EGM.md](./rustkmer_count/EGM.md) — `RUSTKMER_COUNT` process wrapping `rustkmer count`; FASTA/FASTQ reads → `${prefix}.rkdb` (RKDB v3), label `process_medium`, k default 21, canonical default true.
- `rustkmer_histogram`: [./rustkmer_histogram/EGM.md](./rustkmer_histogram/EGM.md) — `RUSTKMER_HISTOGRAM` process wrapping `rustkmer histogram --database … --db-format auto`; database → `${prefix}.hist` (coverage<TAB>frequency), label `process_small`.
- `rustkmer_query_per_read`: [./rustkmer_query_per_read/EGM.md](./rustkmer_query_per_read/EGM.md) — `RUSTKMER_QUERY_PER_READ` process wrapping `rustkmer query --per-read --file-list …`; database + FASTQs → `${prefix}.per_read.tsv`, label `process_small`.
