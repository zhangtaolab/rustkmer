// Local test pipeline for the nf-core-style local modules under modules/local/.
// Run from any directory (paths in `include ... from` are resolved relative to this file):
//   nextflow run examples/nextflow/main.nf -profile test --input reads.fq --outdir results

nextflow.enable.dsl = 2

include { RUSTKMER_COUNT }         from '../../modules/local/rustkmer_count/main.nf'
include { RUSTKMER_HISTOGRAM }     from '../../modules/local/rustkmer_histogram/main.nf'
include { RUSTKMER_QUERY_PER_READ } from '../../modules/local/rustkmer_query_per_read/main.nf'

workflow {
    // Accept a single file path or a channel of files via params.input
    ch_reads = Channel
        .fromList(params.input instanceof List ? params.input : [params.input])
        .map { p -> file(p, checkIfExists: true) }
        .map { f -> tuple([id: f.baseName, single_end: true], f) }

    // Build per-sample databases
    RUSTKMER_COUNT(ch_reads)

    // Compute histograms from the generated databases
    RUSTKMER_HISTOGRAM(RUSTKMER_COUNT.out.db)

    // Per-read hit-rate of each sample's reads against its own database (100% match expectation)
    ch_perread_in = RUSTKMER_COUNT.out.db
        .join(ch_reads.map { meta, f -> tuple(meta, f) }, by: 0)
        .map { meta, db, reads -> tuple(meta, db, reads) }

    RUSTKMER_QUERY_PER_READ(ch_perread_in)

    // Emit version manifests into outdir for downstream inspection
    ch_versions = RUSTKMER_COUNT.out.versions
        .mix(RUSTKMER_HISTOGRAM.out.versions)
        .mix(RUSTKMER_QUERY_PER_READ.out.versions)
}
