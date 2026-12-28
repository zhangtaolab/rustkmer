# Local nf-core-style Nextflow modules (`modules/local/`)

This directory contains small, self-contained Nextflow DSL2 modules for `rustkmer`,
ready for downstream pipelines today without waiting on upstream `nf-core/modules`
review (upstream submission is planned for a `1.1` milestone per the roadmap).

Each module follows nf-core conventions:
- `process` naming in `UPPER_SNAKE_CASE`, `tag "$meta.id"`, `label`, `when:` guard, and `ext.args` pass-through;
- standard `tuple val(meta), ...` input/output channels plus `emit:` named channels;
- a `versions.yml` report emitted in every task directory;
- `meta.yml` metadata file alongside `main.nf`;
- `ext.rustkmer_bin` override (default `rustkmer` on `PATH`) so callers can point at a specific build or conda binary.

## Available modules

| Module directory | Process | Input channel | Named outputs | Description |
|---|---|---|---|---|
| `modules/local/rustkmer_count/` | `RUSTKMER_COUNT` | `tuple val(meta), path(reads)` | `db` (`${prefix}.rkdb`), `versions` | Count k-mers (`ext.k` default 21, `ext.canonical` default `true`) with `count`; magic-sniffs gz/bz2/xz/zst. |
| `modules/local/rustkmer_histogram/` | `RUSTKMER_HISTOGRAM` | `tuple val(meta), path(db)` | `hist` (`${prefix}.hist`), `versions` | `histogram --database <db> --db-format auto` (reads `.rkdb`, `.jf`, or KMC); writes two-column `rk-jf` `.hist`. |
| `modules/local/rustkmer_query_per_read/` | `RUSTKMER_QUERY_PER_READ` | `tuple val(meta), path(db), path(fastqs)` | `tsv` (`${prefix}.per_read.tsv`), `versions` | `query <db> --per-read --file-list ... -f tsv` per-read hit-rate table (supports multiple read files). |

## Reusable minimal example in your own pipeline

```groovy
nextflow.enable.dsl = 2

include { RUSTKMER_COUNT }     from '/path/to/rustkmer/modules/local/rustkmer_count/main.nf'
include { RUSTKMER_HISTOGRAM } from '/path/to/rustkmer/modules/local/rustkmer_histogram/main.nf'

workflow {
    ch_reads = Channel.of(tuple([id: 'sample1'], file('sample1.fq.gz')))
    RUSTKMER_COUNT(ch_reads)
    RUSTKMER_HISTOGRAM(RUSTKMER_COUNT.out.db)
}
```

Override binary or count parameters in `nextflow.config`:

```groovy
process {
    withName: RUSTKMER_COUNT {
        ext.rustkmer_bin = '/usr/local/bin/rustkmer'
        ext.k = 31
        ext.canonical = true
    }
}
```

## Local end-to-end test pipeline

A ready-to-run workflow using these three modules lives at
[`examples/nextflow/main.nf`](../examples/nextflow/main.nf) (config:
[`examples/nextflow/nextflow.config`](../examples/nextflow/nextflow.config)).
Requires **Java 17+** and **Nextflow 23+** (tested locally on Nextflow 26.10.9 with Temurin JDK 17):

```bash
cargo build --release --locked
nextflow run examples/nextflow/main.nf -profile test \
  --input /path/to/reads.fq \
  --outdir /tmp/rk-nf-results \
  --rustkmer_bin "$PWD/target/release/rustkmer"
```
