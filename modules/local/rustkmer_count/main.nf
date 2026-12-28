process RUSTKMER_COUNT {
    tag "$meta.id"
    label 'process_medium'

    // Binary name/path can be overridden per-caller via ext.rustkmer_bin (defaults to PATH `rustkmer`).

    input:
    tuple val(meta), path(reads)

    output:
    tuple val(meta), path("${task.ext.prefix ?: meta.id}.rkdb"), emit: db
    path "versions.yml",                                        emit: versions

    when:
    task.ext.when == null || task.ext.when

    script:
    def args = task.ext.args ?: ''
    def prefix = task.ext.prefix ?: "${meta.id}"
    def rk_bin = task.ext.rustkmer_bin ?: 'rustkmer'
    def k = task.ext.k ?: 21
    def canon_flag = (task.ext.canonical == null ? true : task.ext.canonical) ? '-C' : ''
    """
    ${rk_bin} count \\
        -k ${k} \\
        ${canon_flag} \\
        -i ${reads} \\
        -o ${prefix}.rkdb \\
        -t ${task.cpus} \\
        ${args}

    VERSION=\$(${rk_bin} --version 2>/dev/null | grep -oE '[0-9]+\\.[0-9]+\\.[0-9]+' | head -n 1 || true)
    echo -e "${task.process}:\\n    rustkmer: \${VERSION:-unknown}" > versions.yml
    """
}
