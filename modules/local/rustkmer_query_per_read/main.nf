process RUSTKMER_QUERY_PER_READ {
    tag "$meta.id"
    label 'process_small'

    input:
    tuple val(meta), path(db), path(fastqs)

    output:
    tuple val(meta), path("${task.ext.prefix ?: meta.id}.per_read.tsv"), emit: tsv
    path "versions.yml",                                                emit: versions

    when:
    task.ext.when == null || task.ext.when

    script:
    def args = task.ext.args ?: ''
    def prefix = task.ext.prefix ?: "${meta.id}"
    def rk_bin = task.ext.rustkmer_bin ?: 'rustkmer'
    """
    # Write one input path per line via a quoted heredoc; Nextflow joins the list with
    # newlines so paths containing spaces stay intact (unquoted printf word-split them).
    cat > query_inputs.list <<'RK_LIST_EOF'
    ${fastqs.join('\n')}
    RK_LIST_EOF
    ${rk_bin} query \\
        ${db} \\
        --per-read \\
        --file-list query_inputs.list \\
        --db-format auto \\
        -f tsv \\
        -o ${prefix}.per_read.tsv \\
        ${args}

    VERSION=\$(${rk_bin} --version 2>/dev/null | grep -oE '[0-9]+\\.[0-9]+\\.[0-9]+' | head -n 1 || true)
    echo -e "${task.process}:\\n    rustkmer: \${VERSION:-unknown}" > versions.yml
    """
}
