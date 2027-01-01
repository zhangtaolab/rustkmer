# RUSTKMER_HISTOGRAM (Nextflow Module)

## Overview
Local Nextflow process module wrapping the `rustkmer histogram` CLI: computes a two-column Jellyfish-compatible coverage/frequency histogram from an RKDB, `.jf`, or KMC database (format sniffed via `--db-format auto`). Follows the nf-core-style local module convention (`main.nf` process + `meta.yml` metadata contract) used across `modules/local/`.

## Interface
- Process `RUSTKMER_HISTOGRAM` [modules/local/rustkmer_histogram/main.nf:RUSTKMER_HISTOGRAM].
- Input channel: `tuple val(meta), path(db)` — Groovy sample-metadata map plus a k-mer database file (`.rkdb`, `.jf`, or KMC prefix per `meta.yml`) [modules/local/rustkmer_histogram/main.nf:input; modules/local/rustkmer_histogram/meta.yml:input.db].
- Output channels: `hist` = `tuple val(meta), path("${task.ext.prefix ?: meta.id}.hist")`; `versions` = `path "versions.yml"` [modules/local/rustkmer_histogram/main.nf:output].
- Script block invokes `${rk_bin} histogram --database ${db} --db-format auto -o ${prefix}.hist ${args}` [modules/local/rustkmer_histogram/main.nf:script].
- Caller-tunable `task.ext` options: `args` (extra CLI args, default `''`), `prefix` (output prefix, default `meta.id`), `rustkmer_bin` (binary name/path, default `rustkmer` on PATH), `when` (execution gate) [modules/local/rustkmer_histogram/main.nf:args, prefix, rk_bin; modules/local/rustkmer_histogram/main.nf:when].
- Resource label `process_small`; task tag `"$meta.id"` [modules/local/rustkmer_histogram/main.nf:label, tag].
- No `container` directive is declared in this module; the binary is resolved from PATH or overridden via `ext.rustkmer_bin` [modules/local/rustkmer_histogram/main.nf:rk_bin].
- `meta.yml` metadata: `name: RUSTKMER_HISTOGRAM`; tool `rustkmer` (MIT license, homepage `https://github.com/zhangtaolab/rustkmer`); inputs `meta` (map) and `db` (file); outputs `meta` (map), `hist` (file, pattern `*.hist`, two-column coverage<TAB>frequency "rk-jf" format), `versions` (file, pattern `versions.yml`); author `@zhangtaolab` [modules/local/rustkmer_histogram/meta.yml:name, tools, input, output, authors].

## Invariants
- `meta` must contain `id` unless `ext.prefix` is set, since the output filename is `${task.ext.prefix ?: meta.id}.hist` [modules/local/rustkmer_histogram/main.nf:output; modules/local/rustkmer_histogram/meta.yml:input.meta].
- The `meta` map is propagated unchanged from input to the `hist` output tuple [modules/local/rustkmer_histogram/main.nf:input, output].
- Database format is always auto-detected: `--db-format auto` is hardcoded in the script block [modules/local/rustkmer_histogram/main.nf:script].
- The process runs only when `task.ext.when == null || task.ext.when` [modules/local/rustkmer_histogram/main.nf:when].
- `versions.yml` is always written; the recorded rustkmer version falls back to `unknown` if `--version` output cannot be parsed as `X.Y.Z` [modules/local/rustkmer_histogram/main.nf:VERSION].

## Side Effects
- Executes the `rustkmer histogram` binary in the Nextflow task work directory, writing `${prefix}.hist` [modules/local/rustkmer_histogram/main.nf:script].
- Runs `${rk_bin} --version` and writes `versions.yml` keyed by `${task.process}` [modules/local/rustkmer_histogram/main.nf:VERSION, echo].

## Verification
- None (Nextflow modules; run via nextflow)
