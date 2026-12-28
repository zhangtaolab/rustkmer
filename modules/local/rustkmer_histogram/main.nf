process RUSTKMER_HISTOGRAM {
    tag "$meta.id"
    label 'process_small'

    input:
    tuple val(meta), path(db)

    output:
    tuple val(meta), path("${task.ext.prefix ?: meta.id}.hist"), emit: hist
    path "versions.yml",                                        emit: versions

    when:
    task.ext.when == null || task.ext.when

    script:
    def args = task.ext.args ?: ''
    def prefix = task.ext.prefix ?: "${meta.id}"
    def rk_bin = task.ext.rustkmer_bin ?: 'rustkmer'
    """
    ${rk_bin} histogram \\
        --database ${db} \\
        --db-format auto \\
        -o ${prefix}.hist \\
        ${args}

    VERSION=\$(${rk_bin} --version 2>/dev/null | grep -oE '[0-9]+\\.[0-9]+\\.[0-9]+' | head -n 1 || true)
    echo -e "${task.process}:\\n    rustkmer: \${VERSION:-unknown}" > versions.yml
    """
}
