# RUSTKMER_QUERY_PER_READ (Nextflow Module)

## Overview
Local Nextflow process module wrapping the `rustkmer query --per-read` CLI: computes per-read hit-rate statistics for FASTA/FASTQ query files against a k-mer database (RKDB, `.jf`, or KMC, sniffed via `--db-format auto`), emitting a TSV table. Follows the nf-core-style local module convention (`main.nf` process + `meta.yml` metadata contract) used across `modules/local/`.

## Interface
- Process `RUSTKMER_QUERY_PER_READ` [modules/local/rustkmer_query_per_read/main.nf:RUSTKMER_QUERY_PER_READ].
- Input channel: `tuple val(meta), path(db), path(fastqs)` — Groovy sample-metadata map, a k-mer database file, and one or more FASTA/FASTQ query files (compressed or plain per `meta.yml`) [modules/local/rustkmer_query_per_read/main.nf:input; modules/local/rustkmer_query_per_read/meta.yml:input].
- Output channels: `tsv` = `tuple val(meta), path("${task.ext.prefix ?: meta.id}.per_read.tsv")`; `versions` = `path "versions.yml"` [modules/local/rustkmer_query_per_read/main.nf:output].
- Script block writes `query_inputs.list` via a quoted heredoc (`cat > query_inputs.list <<'RK_LIST_EOF'` with Nextflow `${fastqs.join('\n')}`, one path per line, space-safe), then invokes `${rk_bin} query ${db} --per-read --file-list query_inputs.list --db-format auto -f tsv -o ${prefix}.per_read.tsv ${args}` [modules/local/rustkmer_query_per_read/main.nf:script].
- Caller-tunable `task.ext` options: `args` (extra CLI args, default `''`), `prefix` (output prefix, default `meta.id`), `rustkmer_bin` (binary name/path, default `rustkmer` on PATH), `when` (execution gate) [modules/local/rustkmer_query_per_read/main.nf:args, prefix, rk_bin; modules/local/rustkmer_query_per_read/main.nf:when].
- Resource label `process_small`; task tag `"$meta.id"` [modules/local/rustkmer_query_per_read/main.nf:label, tag].
- No `container` directive is declared in this module; the binary is resolved from PATH or overridden via `ext.rustkmer_bin` [modules/local/rustkmer_query_per_read/main.nf:rk_bin].
- `meta.yml` metadata: `name: RUSTKMER_QUERY_PER_READ`; tool `rustkmer` (MIT license, homepage `https://github.com/zhangtaolab/rustkmer`); inputs `meta` (map), `db` (file), `fastqs` (file); outputs `meta` (map), `tsv` (file, pattern `*.per_read.tsv`, header `read_id, total_valid_windows, matched_windows, matched_fraction, mean_count`), `versions` (file, pattern `versions.yml`); author `@zhangtaolab` [modules/local/rustkmer_query_per_read/meta.yml:name, tools, input, output, authors].

## Invariants
- `meta` must contain `id` unless `ext.prefix` is set, since the output filename is `${task.ext.prefix ?: meta.id}.per_read.tsv` [modules/local/rustkmer_query_per_read/main.nf:output; modules/local/rustkmer_query_per_read/meta.yml:input.meta].
- The `meta` map is propagated unchanged from input to the `tsv` output tuple [modules/local/rustkmer_query_per_read/main.nf:input, output].
- Query inputs are always passed through `--file-list query_inputs.list` (one path per line via the quoted heredoc) so single/multiple files and paths with spaces are handled uniformly [modules/local/rustkmer_query_per_read/main.nf:script comment, heredoc].
- Output format is fixed to TSV (`-f tsv`) and database format to auto-detection (`--db-format auto`) in the script block [modules/local/rustkmer_query_per_read/main.nf:script].
- The process runs only when `task.ext.when == null || task.ext.when` [modules/local/rustkmer_query_per_read/main.nf:when].
- `versions.yml` is always written; the recorded rustkmer version falls back to `unknown` if `--version` output cannot be parsed as `X.Y.Z` [modules/local/rustkmer_query_per_read/main.nf:VERSION].

## Side Effects
- Creates the intermediate `query_inputs.list` file in the Nextflow task work directory [modules/local/rustkmer_query_per_read/main.nf:heredoc].
- Executes the `rustkmer query` binary in the task work directory, writing `${prefix}.per_read.tsv` [modules/local/rustkmer_query_per_read/main.nf:script].
- Runs `${rk_bin} --version` and writes `versions.yml` keyed by `${task.process}` [modules/local/rustkmer_query_per_read/main.nf:VERSION, echo].

## Verification
- None (Nextflow modules; run via nextflow)
