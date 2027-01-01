# Nextflow Test Pipeline

## Overview

A DSL2 Nextflow workflow (`main.nf`) with `nextflow.config` that exercises the three in-repo nf-core-style local modules under `modules/local/` — `rustkmer_count`, `rustkmer_histogram`, and `rustkmer_query_per_read` (all present, verified). It counts reads into per-sample RKDB databases, computes histograms from those databases, and measures per-read hit rates of each sample's reads against its own database. The human-written `README.md` in this directory documents prerequisites (Java 17+, Nextflow 23+) and a scratch-directory run recipe.

## Interface

- Entry: `nextflow run examples/nextflow/main.nf -profile test --input reads.fq --outdir results` (run command recorded in the file header; `include ... from` paths resolve relative to `main.nf`) [examples/nextflow/main.nf:workflow].
- `workflow` — builds `ch_reads` from `params.input` (a single path or a list), checks file existence, and attaches meta `[id: f.baseName, single_end: true]`; calls `RUSTKMER_COUNT(ch_reads)`, then `RUSTKMER_HISTOGRAM(RUSTKMER_COUNT.out.db)`, then joins each database with its reads by meta (`by: 0`) for `RUSTKMER_QUERY_PER_READ`; mixes the three modules' `versions` channels into `ch_versions` [examples/nextflow/main.nf:ch_reads] [examples/nextflow/main.nf:ch_perread_in] [examples/nextflow/main.nf:ch_versions].
- Included modules: `RUSTKMER_COUNT` from `../../modules/local/rustkmer_count/main.nf`, `RUSTKMER_HISTOGRAM` from `../../modules/local/rustkmer_histogram/main.nf`, `RUSTKMER_QUERY_PER_READ` from `../../modules/local/rustkmer_query_per_read/main.nf` [examples/nextflow/main.nf:include].
- `nextflow.config` — params `input=null` (required at run time), `outdir='results'`, `k=21`, `canonical=true`, `rustkmer_bin='rustkmer'`; process defaults `executor='local'`, `cpus=2`, `memory='2 GB'`; `withName` blocks pass `ext.rustkmer_bin` to all three modules and `ext.k`/`ext.canonical` to `RUSTKMER_COUNT`; the `test` profile sets `k=21`, `canonical=true` [examples/nextflow/nextflow.config:params] [examples/nextflow/nextflow.config:process].

## Invariants

- `nextflow.enable.dsl = 2` [examples/nextflow/main.nf:nextflow.enable.dsl].
- Input files must exist (`file(p, checkIfExists: true)`); every input is treated as single-end with sample id equal to the file baseName [examples/nextflow/main.nf:ch_reads].
- Per-read query inputs are joined to their own sample's database by meta key (`join(..., by: 0)`), so hit-rate is measured against the self-counted database [examples/nextflow/main.nf:ch_perread_in].
- Counting defaults are k=21 with canonical counting; the executed binary is whatever `params.rustkmer_bin` resolves to (default `rustkmer` on PATH) [examples/nextflow/nextflow.config:params].

## Side Effects

- Module outputs (databases, histograms, per-read metrics, `versions.yml`) are published via the process-level `publishDir` directive to `${params.outdir}/<process name>` with `mode: 'copy'` and `overwrite: true` [examples/nextflow/nextflow.config:publishDir].
- The workflow executes the `rustkmer` binary through the three local modules (which live outside this directory, under `modules/local/`).
- `ch_versions` is assembled but the workflow declares no `emit:` block; version manifests reach `outdir` through the `publishDir` directive as module outputs [examples/nextflow/main.nf:ch_versions].

## Verification

- None (illustrative example scripts; run directly)