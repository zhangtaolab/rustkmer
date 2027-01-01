# Modules Blueprint

## System Overview

Nextflow module definitions for running rustkmer inside pipelines. The tree currently holds local process modules under `modules/local`, each wrapping one rustkmer subcommand (`count`, `histogram`, `query --per-read`) as an nf-core-style process with `meta` propagation, `ext` options, and `versions.yml` emission.

## Subdirectories & System Boundaries

- `local`: [./local/EGM.md](./local/EGM.md) — local Nextflow process modules (`RUSTKMER_COUNT`, `RUSTKMER_HISTOGRAM`, `RUSTKMER_QUERY_PER_READ`).

## Global Invariants

- Every module propagates the `meta` map unchanged from input to output; output prefix is `${task.ext.prefix ?: meta.id}` (so `meta.id` is required unless `ext.prefix` is set) (`[modules/local/rustkmer_count/main.nf:output]`).
- `versions.yml` is always emitted; the tool version falls back to `unknown` if `--version` parsing fails (`[modules/local/rustkmer_count/main.nf:VERSION]`).
- Each process runs only when `task.ext.when == null || task.ext.when` (`[modules/local/rustkmer_count/main.nf:when]`).

## Global Side Effects

- Modules execute the `rustkmer` binary in the task work directory and write the declared outputs plus `versions.yml`; the binary resolves from `PATH` or `ext.rustkmer_bin` (default `rustkmer`) (`[modules/local/rustkmer_count/main.nf:script]`).
- `rustkmer_query_per_read` creates an intermediate `query_inputs.list` to pass multiple FASTQ paths via `--file-list` (`[modules/local/rustkmer_query_per_read/main.nf:printf]`).

## System Verification

- Run: `None` (Nextflow modules; run via `nextflow`)
