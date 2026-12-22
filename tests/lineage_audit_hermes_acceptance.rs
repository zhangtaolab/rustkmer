use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::Path;
use std::process::{Command, Output};

use rustkmer::database::format::{DatabaseHeader, KmerEntry};
use serde_json::{json, Value};

fn rustkmer(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rustkmer"))
        .args(arguments)
        .output()
        .expect("run rustkmer")
}

fn write_hand_rkdb(path: &Path) {
    let file = File::create(path).unwrap();
    let mut writer = BufWriter::new(file);
    DatabaseHeader::new(31, 6, true)
        .write_to(&mut writer)
        .unwrap();
    // Independent hand contract: six records, six distinct k-mers, and
    // 1+1+3+5+5+5 = 20 observations. Bins 2 and 4 are explicit zeroes.
    for (index, count) in [1_u32, 1, 3, 5, 5, 5].into_iter().enumerate() {
        KmerEntry::new(index as u128, count)
            .write_to(&mut writer)
            .unwrap();
    }
    writer.flush().unwrap();
}

fn write_hand_fastq_audit(path: &Path, valid_kmer_windows: u64) {
    // Two 50-base reads at k=31 have 2*(50-31+1) = 40 total windows.
    // One all-ACGT read has 20 valid windows; a centred N in the other read
    // invalidates all of its 20 windows. Reads/bases are therefore coherent.
    let report = json!({
        "kmer_length": 31,
        "totals": {
            "reads": 2,
            "bases": 100,
            "min_read_length": 50,
            "max_read_length": 50,
            "non_acgt_bases": 1,
            "total_kmer_windows": 40,
            "valid_kmer_windows": valid_kmer_windows
        }
    });
    let file = File::create(path).unwrap();
    serde_json::to_writer_pretty(file, &report).unwrap();
}

fn run_audit(fastq: &Path, database: &Path, histogram: &Path, output: &Path) -> Output {
    rustkmer(&[
        "lineage-audit",
        "--fastq-stats",
        fastq.to_str().unwrap(),
        "--database",
        database.to_str().unwrap(),
        "--histogram",
        histogram.to_str().unwrap(),
        "--output",
        output.to_str().unwrap(),
        "--expected-reads",
        "2",
        "--expected-bases",
        "100",
    ])
}

fn prepare_hand_inputs(
    root: &Path,
    valid_kmer_windows: u64,
) -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
    let fastq = root.join("hand-fastq-stats.json");
    let database = root.join("hand.rkdb");
    let histogram = root.join("hand.hist");
    write_hand_fastq_audit(&fastq, valid_kmer_windows);
    write_hand_rkdb(&database);
    fs::write(&histogram, "1\t2\n2\t0\n3\t1\n4\t0\n5\t3\n").unwrap();
    (fastq, database, histogram)
}

#[test]
fn hermes_hand_built_lineage_reconciles_zero_bins_and_weighted_total() {
    let temporary = tempfile::tempdir().unwrap();
    let (fastq, database, histogram) = prepare_hand_inputs(temporary.path(), 20);
    let output_path = temporary.path().join("lineage.json");

    let output = run_audit(&fastq, &database, &histogram, &output_path);
    assert!(
        output.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&fs::read(output_path).unwrap()).unwrap();
    assert_eq!(report["status"], "pass");
    assert_eq!(report["fastq"]["reads"], 2);
    assert_eq!(report["fastq"]["bases"], 100);
    assert_eq!(report["fastq"]["total_kmer_windows"], 40);
    assert_eq!(report["fastq"]["valid_kmer_windows"], 20);
    assert_eq!(report["database"]["distinct_kmers"], 6);
    assert_eq!(report["database"]["observations"], 20);
    assert_eq!(report["database"]["max_coverage"], 5);
    assert_eq!(report["histogram"]["rows"], 5);
    assert_eq!(report["histogram"]["distinct_kmers"], 6);
    assert_eq!(report["histogram"]["observations"], 20);
    assert_eq!(report["diagnostics"], json!([]));
    for check in report["checks"].as_object().unwrap().values() {
        assert_eq!(check, &Value::Bool(true));
    }
}

#[test]
fn hermes_independent_fastq_window_mismatch_is_not_hidden_by_matching_derived_stages() {
    let temporary = tempfile::tempdir().unwrap();
    let (fastq, database, histogram) = prepare_hand_inputs(temporary.path(), 19);
    let output_path = temporary.path().join("lineage-fail.json");

    let output = run_audit(&fastq, &database, &histogram, &output_path);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("valid k-mer windows=19"));
    let report: Value = serde_json::from_slice(&fs::read(output_path).unwrap()).unwrap();
    assert_eq!(report["status"], "fail");
    assert_eq!(
        report["checks"]["fastq_valid_windows_match_database_observations"],
        false
    );
    assert_eq!(
        report["checks"]["fastq_valid_windows_match_histogram_observations"],
        false
    );
    assert_eq!(
        report["checks"]["database_observations_match_histogram_observations"],
        true
    );
    assert_eq!(report["checks"]["histogram_frequency_vector_matches"], true);
    assert_eq!(report["database"]["observations"], 20);
    assert_eq!(report["histogram"]["observations"], 20);
}
