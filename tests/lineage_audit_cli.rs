use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use flate2::write::GzEncoder;
use flate2::Compression;
use serde_json::{json, Value};

struct Pipeline {
    fastq_stats: PathBuf,
    database: PathBuf,
    histogram: PathBuf,
}

fn rustkmer(arguments: &[String]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rustkmer"))
        .args(arguments)
        .output()
        .expect("run rustkmer")
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        stderr(output)
    );
}

fn write_fastq_gzip(path: &Path, records: &[(&str, &str)]) {
    let file = File::create(path).unwrap();
    let mut encoder = GzEncoder::new(file, Compression::default());
    for (id, sequence) in records {
        let quality = "I".repeat(sequence.len());
        write!(encoder, "@{id}\n{sequence}\n+\n{quality}\n").unwrap();
    }
    encoder.finish().unwrap();
}

fn prepare_pipeline(root: &Path) -> Pipeline {
    let first = root.join("R1.fastq.gz");
    let second = root.join("R2.fastq.gz");
    let fastq_stats = root.join("fastq-stats.json");
    let database = root.join("reads.rkdb");
    let histogram = root.join("reads.hist");
    write_fastq_gzip(&first, &[("first", "ACGTACGT")]);
    write_fastq_gzip(&second, &[("second", "TACGTA"), ("ambiguous", "ACNTA")]);

    let output = rustkmer(&[
        "fastq-stats".to_owned(),
        "--kmer-length".to_owned(),
        "3".to_owned(),
        "--input".to_owned(),
        first.display().to_string(),
        second.display().to_string(),
        "--output".to_owned(),
        fastq_stats.display().to_string(),
    ]);
    assert_success(&output);

    let output = rustkmer(&[
        "count".to_owned(),
        "-k".to_owned(),
        "3".to_owned(),
        "-C".to_owned(),
        "--threads".to_owned(),
        "2".to_owned(),
        "--size".to_owned(),
        "100".to_owned(),
        "-i".to_owned(),
        first.display().to_string(),
        second.display().to_string(),
        "-o".to_owned(),
        database.display().to_string(),
        "--format-version".to_owned(),
        "2".to_owned(),
        "--format".to_owned(),
        "binary".to_owned(),
        "--quiet".to_owned(),
    ]);
    assert_success(&output);

    let output = rustkmer(&[
        "histogram".to_owned(),
        "--database".to_owned(),
        database.display().to_string(),
        "--output".to_owned(),
        histogram.display().to_string(),
    ]);
    assert_success(&output);

    Pipeline {
        fastq_stats,
        database,
        histogram,
    }
}

fn lineage_arguments(
    fastq_stats: &Path,
    database: &Path,
    histogram: &Path,
    output: &Path,
    expected_reads: Option<u64>,
    expected_bases: Option<u64>,
) -> Vec<String> {
    let mut arguments = vec![
        "lineage-audit".to_owned(),
        "--fastq-stats".to_owned(),
        fastq_stats.display().to_string(),
        "--database".to_owned(),
        database.display().to_string(),
        "--histogram".to_owned(),
        histogram.display().to_string(),
        "--output".to_owned(),
        output.display().to_string(),
    ];
    if let Some(expected) = expected_reads {
        arguments.extend(["--expected-reads".to_owned(), expected.to_string()]);
    }
    if let Some(expected) = expected_bases {
        arguments.extend(["--expected-bases".to_owned(), expected.to_string()]);
    }
    arguments
}

fn run_lineage(
    pipeline: &Pipeline,
    output: &Path,
    expected_reads: Option<u64>,
    expected_bases: Option<u64>,
) -> Output {
    rustkmer(&lineage_arguments(
        &pipeline.fastq_stats,
        &pipeline.database,
        &pipeline.histogram,
        output,
        expected_reads,
        expected_bases,
    ))
}

fn read_report(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).expect("valid lineage audit JSON")
}

#[test]
fn real_gzip_pipeline_passes_hand_contract_and_is_deterministic() {
    let temporary = tempfile::tempdir().unwrap();
    let pipeline = prepare_pipeline(temporary.path());
    assert_eq!(
        fs::read_to_string(&pipeline.histogram).unwrap(),
        "1\t0\n2\t0\n3\t0\n4\t1\n5\t0\n6\t1\n"
    );
    let fastq = read_report(&pipeline.fastq_stats);
    assert_eq!(fastq["totals"]["reads"], 3);
    assert_eq!(fastq["totals"]["bases"], 19);
    assert_eq!(fastq["totals"]["total_kmer_windows"], 13);
    assert_eq!(fastq["totals"]["valid_kmer_windows"], 10);

    let first = temporary.path().join("lineage-1.json");
    let output = run_lineage(&pipeline, &first, Some(3), Some(19));
    assert_success(&output);
    let report = read_report(&first);
    assert_eq!(
        report["inputs"],
        json!({
            "fastq_stats": pipeline.fastq_stats.to_string_lossy(),
            "database": pipeline.database.to_string_lossy(),
            "histogram": pipeline.histogram.to_string_lossy()
        })
    );
    assert_eq!(report["expected"], json!({ "reads": 3, "bases": 19 }));
    assert_eq!(
        report["fastq"],
        json!({
            "reads": 3, "bases": 19, "kmer_length": 3,
            "total_kmer_windows": 13, "valid_kmer_windows": 10
        })
    );
    assert_eq!(
        report["database"],
        json!({
            "kmer_length": 3, "distinct_kmers": 2, "observations": 10, "max_coverage": 6
        })
    );
    assert_eq!(
        report["histogram"],
        json!({
            "rows": 6, "max_coverage": 6, "distinct_kmers": 2, "observations": 10
        })
    );
    assert_eq!(
        report["checks"],
        json!({
            "fastq_kmer_length_matches_database": true,
            "fastq_valid_windows_match_database_observations": true,
            "fastq_valid_windows_match_histogram_observations": true,
            "database_observations_match_histogram_observations": true,
            "database_distinct_matches_histogram_distinct": true,
            "histogram_rows_strictly_increasing": true,
            "histogram_frequency_vector_matches": true,
            "expected_reads": true,
            "expected_bases": true,
            "content_sample_identity_matches": true,
            "metadata_k_and_min_count_bin_consistent": true
        })
    );
    assert_eq!(report["status"], "pass");
    assert_eq!(report["diagnostics"], json!([]));
    assert_eq!(report["content_identity"]["performed"], true);
    assert_eq!(report["content_identity"]["database_canonical"], true);
    assert_eq!(report["content_identity"]["count_threshold_t"], 4);
    assert_eq!(report["content_identity"]["eligible_keys"], 2);
    assert_eq!(report["content_identity"]["hit_keys"], 2);
    assert_eq!(report["content_identity"]["count_exact_keys"], 2);
    assert_eq!(report["content_identity"]["count_exact_fraction"], 1.0);
    assert!(report["content_identity"]["indistinguishability_boundary"]
        .as_str()
        .unwrap()
        .contains("SAME genome"));

    let second = temporary.path().join("lineage-2.json");
    let output = run_lineage(&pipeline, &second, Some(3), Some(19));
    assert_success(&output);
    assert_eq!(fs::read(&first).unwrap(), fs::read(&second).unwrap());
}

#[test]
fn missing_zero_frequency_row_fails_even_when_naive_totals_still_match() {
    let temporary = tempfile::tempdir().unwrap();
    let pipeline = prepare_pipeline(temporary.path());
    let contents = fs::read_to_string(&pipeline.histogram).unwrap();
    let truncated = contents
        .lines()
        .filter(|line| !line.starts_with("5\t"))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(&pipeline.histogram, format!("{truncated}\n")).unwrap();

    let output_path = temporary.path().join("missing-zero.json");
    let output = run_lineage(&pipeline, &output_path, None, None);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("coverage 6"));
    let report = read_report(&output_path);
    assert_eq!(report["status"], "fail");
    assert_eq!(report["database"]["distinct_kmers"], 2);
    assert_eq!(report["database"]["observations"], 10);
    assert_eq!(report["histogram"]["distinct_kmers"], 2);
    assert_eq!(report["histogram"]["observations"], 10);
    assert_eq!(
        report["checks"]["database_observations_match_histogram_observations"],
        true
    );
    assert_eq!(
        report["checks"]["database_distinct_matches_histogram_distinct"],
        true
    );
    assert_eq!(
        report["checks"]["histogram_frequency_vector_matches"],
        false
    );
}

#[test]
fn wrong_histogram_frequency_emits_a_fail_report() {
    let temporary = tempfile::tempdir().unwrap();
    let pipeline = prepare_pipeline(temporary.path());
    let contents = fs::read_to_string(&pipeline.histogram).unwrap();
    fs::write(&pipeline.histogram, contents.replace("3\t0", "3\t1")).unwrap();

    let output_path = temporary.path().join("wrong-frequency.json");
    let output = run_lineage(&pipeline, &output_path, None, None);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("frequency 1, expected 0"));
    let report = read_report(&output_path);
    assert_eq!(report["status"], "fail");
    assert_eq!(
        report["checks"]["histogram_frequency_vector_matches"],
        false
    );
}

#[test]
fn wrong_rkdb_k_emits_a_fail_report() {
    let temporary = tempfile::tempdir().unwrap();
    let pipeline = prepare_pipeline(temporary.path());
    let mut database = fs::read(&pipeline.database).unwrap();
    database[6] = 4;
    fs::write(&pipeline.database, database).unwrap();

    let output_path = temporary.path().join("wrong-k.json");
    let output = run_lineage(&pipeline, &output_path, None, None);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("FASTQ k=3"));
    let report = read_report(&output_path);
    assert_eq!(report["status"], "fail");
    assert_eq!(report["database"]["kmer_length"], 4);
    assert_eq!(
        report["checks"]["fastq_kmer_length_matches_database"],
        false
    );
    assert_eq!(report["checks"]["histogram_frequency_vector_matches"], true);
}

#[test]
fn expected_count_checks_are_independent_and_existing_output_is_preserved() {
    let temporary = tempfile::tempdir().unwrap();
    let pipeline = prepare_pipeline(temporary.path());

    let reads_output = temporary.path().join("wrong-reads.json");
    let output = run_lineage(&pipeline, &reads_output, Some(4), None);
    assert!(!output.status.success());
    let report = read_report(&reads_output);
    assert_eq!(report["status"], "fail");
    assert_eq!(report["checks"]["expected_reads"], false);
    assert_eq!(report["checks"]["expected_bases"], Value::Null);

    let bases_output = temporary.path().join("wrong-bases.json");
    let output = run_lineage(&pipeline, &bases_output, None, Some(20));
    assert!(!output.status.success());
    let report = read_report(&bases_output);
    assert_eq!(report["status"], "fail");
    assert_eq!(report["checks"]["expected_reads"], Value::Null);
    assert_eq!(report["checks"]["expected_bases"], false);

    let existing = temporary.path().join("existing.json");
    fs::write(&existing, "keep me\n").unwrap();
    let output = run_lineage(&pipeline, &existing, Some(4), Some(20));
    assert!(!output.status.success());
    assert!(stderr(&output).contains("already exists"));
    assert_eq!(fs::read_to_string(existing).unwrap(), "keep me\n");
}

#[test]
fn duplicate_nonmonotonic_and_extra_rows_fail_full_vector_validation() {
    let temporary = tempfile::tempdir().unwrap();
    let pipeline = prepare_pipeline(temporary.path());
    let valid = fs::read_to_string(&pipeline.histogram).unwrap();
    let cases = [
        (
            "duplicate",
            "1\t0\n2\t0\n2\t0\n3\t0\n4\t1\n5\t0\n6\t1\n".to_owned(),
            false,
        ),
        (
            "nonmonotonic",
            "1\t0\n3\t0\n2\t0\n4\t1\n5\t0\n6\t1\n".to_owned(),
            false,
        ),
        ("extra", format!("{valid}7\t0\n"), true),
    ];

    for (name, contents, strictly_increasing) in cases {
        fs::write(&pipeline.histogram, contents).unwrap();
        let output_path = temporary.path().join(format!("{name}.json"));
        let output = run_lineage(&pipeline, &output_path, None, None);
        assert!(!output.status.success(), "{name} unexpectedly passed");
        let report = read_report(&output_path);
        assert_eq!(report["status"], "fail");
        assert_eq!(
            report["checks"]["histogram_frequency_vector_matches"], false,
            "{name}"
        );
        assert_eq!(
            report["checks"]["histogram_rows_strictly_increasing"], strictly_increasing,
            "{name}"
        );
        assert_eq!(report["histogram"]["observations"], 10, "{name}");
        assert_eq!(report["histogram"]["distinct_kmers"], 2, "{name}");
    }
}

#[test]
fn malformed_json_schema_histogram_and_rkdb_fail_without_a_report() {
    let temporary = tempfile::tempdir().unwrap();
    let pipeline = prepare_pipeline(temporary.path());
    let malformed_json = temporary.path().join("malformed.json");
    let wrong_schema = temporary.path().join("wrong-schema.json");
    let malformed_histogram = temporary.path().join("malformed.hist");
    let truncated_database = temporary.path().join("truncated.rkdb");
    fs::write(&malformed_json, "not JSON\n").unwrap();
    fs::write(&wrong_schema, "{\"kmer_length\":3}\n").unwrap();
    fs::write(&malformed_histogram, "1\t0\n2\n").unwrap();
    let database = fs::read(&pipeline.database).unwrap();
    fs::write(&truncated_database, &database[..database.len() - 1]).unwrap();

    let cases = [
        (
            "malformed-json",
            malformed_json.as_path(),
            pipeline.database.as_path(),
            pipeline.histogram.as_path(),
        ),
        (
            "wrong-schema",
            wrong_schema.as_path(),
            pipeline.database.as_path(),
            pipeline.histogram.as_path(),
        ),
        (
            "malformed-histogram",
            pipeline.fastq_stats.as_path(),
            pipeline.database.as_path(),
            malformed_histogram.as_path(),
        ),
        (
            "truncated-database",
            pipeline.fastq_stats.as_path(),
            truncated_database.as_path(),
            pipeline.histogram.as_path(),
        ),
    ];
    for (name, fastq_stats, database, histogram) in cases {
        let output_path = temporary.path().join(format!("{name}-audit.json"));
        let output = rustkmer(&lineage_arguments(
            fastq_stats,
            database,
            histogram,
            &output_path,
            None,
            None,
        ));
        assert!(!output.status.success(), "{name} unexpectedly passed");
        assert!(!stderr(&output).is_empty(), "{name} had no diagnostic");
        assert!(!output_path.exists(), "{name} published a report");
    }
}
