# RUSTKMER_COUNT (Nextflow Module)

## Overview
Local Nextflow process module wrapping the `rustkmer count` CLI: counts k-mers from FASTA/FASTQ reads (plain or compressed, magic-sniffed per `meta.yml`) into a rustkmer RKDB database. Follows the nf-core-style local module convention (`main.nf` process + `meta.yml` metadata contract) used across `modules/local/`.

## Interface
- Process `RUSTKMER_COUNT` [modules/local/rustkmer_count/main.nf:RUSTKMER_COUNT].
- Input channel: `tuple val(meta), path(reads)` — Groovy sample-metadata map plus one or more FASTA/FASTQ files [modules/local/rustkmer_count/main.nf:input].
- Output channels: `db` = `tuple val(meta), path("${task.ext.prefix ?: meta.id}.rkdb")`; `versions` = `path "versions.yml"` [modules/local/rustkmer_count/main.nf:output].
- Script block invokes `${rk_bin} count -k ${k} ${canon_flag} -i ${reads} -o ${prefix}.rkdb -t ${task.cpus} ${args}` [modules/local/rustkmer_count/main.nf:script].
- Caller-tunable `task.ext` options: `args` (extra CLI args, default `''`), `prefix` (output prefix, default `meta.id`), `rustkmer_bin` (binary name/path, default `rustkmer` on PATH), `k` (k-mer size, default `21`), `canonical` (default `true`, emits `-C`), `when` (execution gate) [modules/local/rustkmer_count/main.nf:args, prefix, rk_bin, k, canon_flag; modules/local/rustkmer_count/main.nf:when].
- Resource label `process_medium`; task tag `"$meta.id"` [modules/local/rustkmer_count/main.nf:label, tag].
- No `container` directive is declared in this module; the binary is resolved from PATH or overridden via `ext.rustkmer_bin` [modules/local/rustkmer_count/main.nf:rk_bin comment].
- `meta.yml` metadata: `name: RUSTKMER_COUNT`; tool `rustkmer` (MIT license, homepage `https://github.com/zhangtaolab/rustkmer`, documentation `docs/cli-contract.md`); inputs `meta` (map) and `reads` (file); outputs `meta` (map), `db` (file, pattern `*.rkdb`, described as RKDB v3), `versions` (file, pattern `versions.yml`); author `@zhangtaolab` [modules/local/rustkmer_count/meta.yml:name, tools, input, output, authors].

## Invariants
- `meta` must contain `id` unless `ext.prefix` is set, since the output filename is `${task.ext.prefix ?: meta.id}.rkdb` [modules/local/rustkmer_count/main.nf:output; modules/local/rustkmer_count/meta.yml:input.meta].
- The `meta` map is propagated unchanged from input to the `db` output tuple [modules/local/rustkmer_count/main.nf:input, output].
- Canonical counting is the default: `canon_flag` is `-C` when `task.ext.canonical` is `null` or truthy, empty only when explicitly falsy [modules/local/rustkmer_count/main.nf:canon_flag].
- k-mer size defaults to 21 when `task.ext.k` is unset [modules/local/rustkmer_count/main.nf:k].
- The process runs only when `task.ext.when == null || task.ext.when` [modules/local/rustkmer_count/main.nf:when].
- `versions.yml` is always written; the recorded rustkmer version falls back to `unknown` if `--version` output cannot be parsed as `X.Y.Z` [modules/local/rustkmer_count/main.nf:VERSION].

## Side Effects
- Executes the `rustkmer count` binary in the Nextflow task work directory, writing `${prefix}.rkdb` [modules/local/rustkmer_count/main.nf:script].
- Runs `${rk_bin} --version` and writes `versions.yml` keyed by `${task.process}` [modules/local/rustkmer_count/main.nf:VERSION, echo].
- Consumes `task.cpus` threads via the `-t` flag [modules/local/rustkmer_count/main.nf:script].

## Verification
- None (Nextflow modules; run via nextflow)
