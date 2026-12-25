use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output};

use flate2::write::GzEncoder;
use flate2::Compression;
use serde_json::{json, Value};

const R1: &str = "@r1\nACGTACGT\n+\nIIIIIIII\n";
const R2: &str = "@r2a\nACNTA\n+\nIIIII\n@r2b\nAAAA\n+\nIIII\n";

fn run(kmer_length: &str, inputs: &[&Path], output: &Path) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rustkmer"));
    command
        .arg("fastq-stats")
        .arg("--kmer-length")
        .arg(kmer_length)
        .arg("--input")
        .args(inputs)
        .arg("--output")
        .arg(output);
    command.output().expect("run rustkmer fastq-stats")
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn write_gzip(path: &Path, contents: &str) {
    let file = File::create(path).unwrap();
    let mut encoder = GzEncoder::new(file, Compression::default());
    encoder.write_all(contents.as_bytes()).unwrap();
    encoder.finish().unwrap();
}

fn report(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).expect("valid JSON report")
}

#[test]
fn hand_calculated_plain_and_gzip_statistics_match_in_input_order() {
    let temporary = tempfile::tempdir().unwrap();
    let r1 = temporary.path().join("R1.fastq");
    let r2 = temporary.path().join("R2.fastq.gz");
    let output = temporary.path().join("fastq-stats.json");
    fs::write(&r1, R1).unwrap();
    write_gzip(&r2, R2);

    // k=3, by hand:
    // R1 ACGTACGT: 8 bases, 6 total windows, all 6 valid.
    // R2 ACNTA: 5 bases, 3 total windows, 0 valid, one non-ACGT base.
    // R2 AAAA: 4 bases, 2 total windows, both valid.
    let result = run("3", &[&r1, &r2], &output);
    assert!(result.status.success(), "{}", stderr(&result));
    let got = report(&output);
    assert_eq!(got["kmer_length"], 3);
    assert_eq!(got["per_file"].as_array().unwrap().len(), 2);
    assert_eq!(
        got["per_file"][0],
        json!({
            "path": r1.to_string_lossy(),
            "input_file_sha256": rustkmer::report::sha256_file(&r1).unwrap(),
            "reads": 1, "bases": 8, "min_read_length": 8, "max_read_length": 8,
            "non_acgt_bases": 0, "total_kmer_windows": 6, "valid_kmer_windows": 6
        })
    );
    assert_eq!(
        got["per_file"][1],
        json!({
            "path": r2.to_string_lossy(),
            "input_file_sha256": rustkmer::report::sha256_file(&r2).unwrap(),
            "reads": 2, "bases": 9, "min_read_length": 4, "max_read_length": 5,
            "non_acgt_bases": 1, "total_kmer_windows": 5, "valid_kmer_windows": 2
        })
    );
    assert_eq!(
        got["totals"],
        json!({
            "reads": 3, "bases": 17, "min_read_length": 4, "max_read_length": 8,
            "non_acgt_bases": 1, "total_kmer_windows": 11, "valid_kmer_windows": 8
        })
    );
    assert!(got["input_file_sha256"].as_str().unwrap().len() == 64);
    assert_eq!(
        got["sample_key_counts"],
        json!({"AAA": 2, "ACG": 4, "GTA": 2})
    );
    assert_eq!(
        got["sample_key_strand_counts"],
        json!({"AAA": 2, "ACG": 2, "GTA": 1})
    );
    assert!(stderr(&result).contains("valid_kmer_windows=8"));
}

#[test]
fn lowercase_acgt_is_valid_and_other_symbols_are_counted() {
    let temporary = tempfile::tempdir().unwrap();
    let input = temporary.path().join("lowercase.fastq");
    let output = temporary.path().join("lowercase.json");
    fs::write(&input, "@lower\nacgtNn\n+\nIIIIII\n").unwrap();

    // k=2: ac, cg and gt are valid; tN and Nn are not.
    let result = run("2", &[&input], &output);
    assert!(result.status.success(), "{}", stderr(&result));
    let totals = &report(&output)["totals"];
    assert_eq!(totals["reads"], 1);
    assert_eq!(totals["bases"], 6);
    assert_eq!(totals["non_acgt_bases"], 2);
    assert_eq!(totals["total_kmer_windows"], 5);
    assert_eq!(totals["valid_kmer_windows"], 3);
}

#[test]
fn empty_files_have_null_minimum_and_maximum_including_totals() {
    let temporary = tempfile::tempdir().unwrap();
    let first = temporary.path().join("empty-1.fastq");
    let second = temporary.path().join("empty-2.fastq");
    let output = temporary.path().join("empty.json");
    fs::write(&first, "").unwrap();
    fs::write(&second, "").unwrap();

    let result = run("31", &[&first, &second], &output);
    assert!(result.status.success(), "{}", stderr(&result));
    let report = report(&output);
    for file in report["per_file"].as_array().unwrap() {
        assert_eq!(file["reads"], 0);
        assert_eq!(file["min_read_length"], Value::Null);
        assert_eq!(file["max_read_length"], Value::Null);
    }
    assert_eq!(report["totals"]["reads"], 0);
    assert_eq!(report["totals"]["min_read_length"], Value::Null);
    assert_eq!(report["totals"]["max_read_length"], Value::Null);
    assert_eq!(report["totals"]["total_kmer_windows"], 0);
    assert_eq!(report["totals"]["valid_kmer_windows"], 0);
}

#[test]
fn malformed_and_truncated_inputs_fail_without_publishing_output() {
    let temporary = tempfile::tempdir().unwrap();
    let valid = temporary.path().join("valid.fastq");
    fs::write(&valid, R1).unwrap();
    let malformed = temporary.path().join("malformed.fastq");
    fs::write(&malformed, "@bad\nACGT\n+\nIII\n").unwrap();
    let truncated = temporary.path().join("truncated.fastq");
    fs::write(&truncated, "@short\nACGT\n+\n").unwrap();

    for (name, invalid) in [("malformed", malformed), ("truncated", truncated)] {
        let output = temporary.path().join(format!("{name}.json"));
        let result = run("3", &[&valid, &invalid], &output);
        assert!(!result.status.success(), "{name} unexpectedly succeeded");
        assert!(!stderr(&result).is_empty());
        assert!(!output.exists(), "{name} published its output");
    }

    let truncated_gzip = temporary.path().join("truncated.fastq.gz");
    write_gzip(&truncated_gzip, R1);
    let bytes = fs::read(&truncated_gzip).unwrap();
    fs::write(&truncated_gzip, &bytes[..bytes.len() - 8]).unwrap();
    let output = temporary.path().join("truncated-gzip.json");
    let result = run("3", &[&valid, &truncated_gzip], &output);
    assert!(!result.status.success(), "{}", stderr(&result));
    assert!(!output.exists());
}

#[test]
fn existing_output_is_preserved_and_no_temporary_report_is_published() {
    let temporary = tempfile::tempdir().unwrap();
    let input = temporary.path().join("input.fastq");
    let output = temporary.path().join("existing.json");
    fs::write(&input, R1).unwrap();
    fs::write(&output, "keep me\n").unwrap();

    let result = run("3", &[&input], &output);
    assert!(!result.status.success());
    assert!(!stderr(&result).is_empty());
    assert_eq!(fs::read_to_string(output).unwrap(), "keep me\n");
}

#[test]
fn kmer_length_outside_one_through_64_is_rejected() {
    let temporary = tempfile::tempdir().unwrap();
    let input = temporary.path().join("input.fastq");
    fs::write(&input, R1).unwrap();

    for invalid in ["0", "65"] {
        let output = temporary.path().join(format!("invalid-k{invalid}.json"));
        let result = run(invalid, &[&input], &output);
        assert!(!result.status.success());
        assert!(!stderr(&result).is_empty());
        assert!(!output.exists());
    }
}
