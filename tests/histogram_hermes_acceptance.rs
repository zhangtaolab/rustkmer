use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::Path;
use std::process::{Command, Output};

use flate2::write::GzEncoder;
use flate2::Compression;
use rustkmer::database::format::{DatabaseHeader, KmerEntry};

fn rustkmer(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rustkmer"))
        .args(arguments)
        .output()
        .expect("run rustkmer")
}

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "rustkmer failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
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

fn write_rkdb(path: &Path, counts: &[u32]) {
    let file = File::create(path).unwrap();
    let mut writer = BufWriter::new(file);
    DatabaseHeader::new(31, counts.len() as u64, true)
        .write_to(&mut writer)
        .unwrap();
    for (index, count) in counts.iter().copied().enumerate() {
        KmerEntry::new(index as u128, count)
            .write_to(&mut writer)
            .unwrap();
    }
    writer.flush().unwrap();
}

#[test]
fn hermes_hand_built_rkdb_has_independently_calculated_bins() {
    let temporary = tempfile::tempdir().unwrap();
    let database = temporary.path().join("hand.rkdb");
    let histogram = temporary.path().join("hand.hist");
    // Six distinct records with counts {1,1,3,5,5,5}:
    // distinct = 2+1+3 = 6; weighted = 2*1 + 1*3 + 3*5 = 20.
    write_rkdb(&database, &[1, 1, 3, 5, 5, 5]);

    let output = rustkmer(&[
        "histogram",
        "--database",
        database.to_str().unwrap(),
        "--output",
        histogram.to_str().unwrap(),
    ]);
    assert_success(&output);
    assert_eq!(
        fs::read_to_string(histogram).unwrap(),
        "1\t2\n2\t0\n3\t1\n4\t0\n5\t3\n"
    );
    let diagnostics = String::from_utf8_lossy(&output.stderr);
    assert!(diagnostics.contains("distinct_entries=6"));
    assert!(diagnostics.contains("weighted_kmer_total=20"));
    assert!(diagnostics.contains("max_coverage=5"));
}

#[test]
fn hermes_two_gzipped_fastq_files_to_histogram_matches_manual_canonical_enumeration() {
    let temporary = tempfile::tempdir().unwrap();
    let first = temporary.path().join("first.fastq.gz");
    let second = temporary.path().join("second.fastq.gz");
    let database = temporary.path().join("reads.rkdb");
    let histogram = temporary.path().join("reads.hist");
    let fastq_stats = temporary.path().join("fastq-stats.json");
    write_fastq_gzip(&first, &[("first", "ACGTACGT")]);
    write_fastq_gzip(&second, &[("second", "TACGTA"), ("ambiguous", "ACNTA")]);

    // k=3, canonical = min(kmer, reverse-complement), lexicographically:
    // ACGTACGT -> ACG,ACG,GTA,GTA,ACG,ACG = ACG:4, GTA:2.
    // TACGTA   -> GTA,ACG,ACG,GTA          = ACG:2, GTA:2.
    // Combined = ACG:6, GTA:4; 6+4 observations = all 10 valid windows.
    let output = rustkmer(&[
        "count",
        "-k",
        "3",
        "-C",
        "--threads",
        "2",
        "--size",
        "100",
        "-i",
        first.to_str().unwrap(),
        second.to_str().unwrap(),
        "-o",
        database.to_str().unwrap(),
        "--format",
        "binary",
        "--quiet",
    ]);
    assert_success(&output);

    // The ambiguous read adds three total k=3 windows but zero valid windows.
    // Therefore the independent FASTQ audit must predict the exact count total.
    let output = rustkmer(&[
        "fastq-stats",
        "--kmer-length",
        "3",
        "--input",
        first.to_str().unwrap(),
        second.to_str().unwrap(),
        "--output",
        fastq_stats.to_str().unwrap(),
    ]);
    assert_success(&output);
    let audit: serde_json::Value =
        serde_json::from_slice(&fs::read(&fastq_stats).unwrap()).unwrap();
    assert_eq!(audit["totals"]["reads"], 3);
    assert_eq!(audit["totals"]["bases"], 19);
    assert_eq!(audit["totals"]["min_read_length"], 5);
    assert_eq!(audit["totals"]["max_read_length"], 8);
    assert_eq!(audit["totals"]["non_acgt_bases"], 1);
    assert_eq!(audit["totals"]["total_kmer_windows"], 13);
    assert_eq!(audit["totals"]["valid_kmer_windows"], 10);

    let output = rustkmer(&[
        "histogram",
        "--database",
        database.to_str().unwrap(),
        "--output",
        histogram.to_str().unwrap(),
    ]);
    assert_success(&output);
    assert_eq!(
        fs::read_to_string(histogram).unwrap(),
        "1\t0\n2\t0\n3\t0\n4\t1\n5\t0\n6\t1\n"
    );
    let diagnostics = String::from_utf8_lossy(&output.stderr);
    assert!(diagnostics.contains("distinct_entries=2"));
    assert!(diagnostics.contains("weighted_kmer_total=10"));
    assert!(diagnostics.contains("max_coverage=6"));
}
