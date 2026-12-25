use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::Path;
use std::process::{Command, Output};

use rustkmer::database::format::{DatabaseHeader, KmerEntry};
use rustkmer::profile::histogram::Histogram;

const SMALL_COUNTS: [u32; 4] = [1, 2, 2, 4];
const SMALL_HISTOGRAM: &str = "1\t1\n2\t2\n3\t0\n4\t1\n";

fn run(arguments: &[String]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rustkmer"))
        .args(arguments)
        .output()
        .expect("run rustkmer")
}

fn histogram_arguments(database: &Path, output: &Path) -> Vec<String> {
    vec![
        "histogram".to_owned(),
        "--database".to_owned(),
        database.display().to_string(),
        "--output".to_owned(),
        output.display().to_string(),
    ]
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn write_database(path: &Path, counts: &[u32]) {
    let file = File::create(path).unwrap();
    let mut writer = BufWriter::new(file);
    DatabaseHeader::new(21, counts.len() as u64, true)
        .write_to(&mut writer)
        .unwrap();
    for (index, &count) in counts.iter().enumerate() {
        KmerEntry::new(index as u128, count)
            .write_to(&mut writer)
            .unwrap();
    }
    writer.flush().unwrap();
}

#[test]
fn small_database_produces_the_hand_calculated_histogram_and_summary() {
    let temporary = tempfile::tempdir().unwrap();
    let database = temporary.path().join("small.rkdb");
    let output = temporary.path().join("small.hist");
    write_database(&database, &SMALL_COUNTS);

    let result = run(&histogram_arguments(&database, &output));
    assert!(result.status.success(), "{}", stderr(&result));
    assert_eq!(fs::read_to_string(&output).unwrap(), SMALL_HISTOGRAM);

    // Hand calculation: distinct = 1 + 2 + 1 = 4; weighted = 1*1 + 2*2 + 4*1 = 9.
    let diagnostics = stderr(&result);
    for expected in [
        "k=21",
        "distinct_entries=4",
        "weighted_kmer_total=9",
        "max_coverage=4",
    ] {
        assert!(diagnostics.contains(expected), "missing {expected}");
    }
}

#[test]
fn histogram_totals_match_independent_hand_calculations() {
    let temporary = tempfile::tempdir().unwrap();
    let database = temporary.path().join("small.rkdb");
    let output = temporary.path().join("small.hist");
    write_database(&database, &SMALL_COUNTS);
    assert!(run(&histogram_arguments(&database, &output))
        .status
        .success());

    let contents = fs::read_to_string(output).unwrap();
    let bins: Vec<(u128, u128)> = contents
        .lines()
        .map(|line| {
            let mut fields = line.split('\t');
            let coverage = fields.next().unwrap().parse().unwrap();
            let frequency = fields.next().unwrap().parse().unwrap();
            assert!(fields.next().is_none());
            (coverage, frequency)
        })
        .collect();
    let distinct: u128 = bins.iter().map(|&(_, frequency)| frequency).sum();
    let weighted: u128 = bins
        .iter()
        .map(|&(coverage, frequency)| coverage * frequency)
        .sum();
    assert_eq!(distinct, 4);
    assert_eq!(weighted, 9);
}

#[test]
fn profile_parser_accepts_all_ordered_bins_including_zero_frequency() {
    let temporary = tempfile::tempdir().unwrap();
    let database = temporary.path().join("small.rkdb");
    let output = temporary.path().join("small.hist");
    write_database(&database, &SMALL_COUNTS);
    assert!(run(&histogram_arguments(&database, &output))
        .status
        .success());

    let histogram = Histogram::parse(&fs::read_to_string(output).unwrap()).unwrap();
    let bins: Vec<(u64, u64)> = histogram
        .bins()
        .iter()
        .map(|bin| (bin.coverage, bin.frequency))
        .collect();
    assert_eq!(bins, [(1, 1), (2, 2), (3, 0), (4, 1)]);
}

#[test]
fn repeated_cli_runs_are_byte_for_byte_deterministic() {
    let temporary = tempfile::tempdir().unwrap();
    let database = temporary.path().join("small.rkdb");
    let first = temporary.path().join("first.hist");
    let second = temporary.path().join("second.hist");
    write_database(&database, &SMALL_COUNTS);

    for output in [&first, &second] {
        let result = run(&histogram_arguments(&database, output));
        assert!(result.status.success(), "{}", stderr(&result));
    }
    assert_eq!(fs::read(first).unwrap(), fs::read(second).unwrap());
}

#[test]
fn existing_output_is_rejected_without_modification() {
    let temporary = tempfile::tempdir().unwrap();
    let database = temporary.path().join("small.rkdb");
    let output = temporary.path().join("existing.hist");
    write_database(&database, &SMALL_COUNTS);
    fs::write(&output, "keep me\n").unwrap();

    let result = run(&histogram_arguments(&database, &output));
    assert!(!result.status.success());
    assert!(!stderr(&result).is_empty());
    assert_eq!(fs::read_to_string(output).unwrap(), "keep me\n");
}

#[test]
fn invalid_databases_fail_without_publishing_output() {
    let temporary = tempfile::tempdir().unwrap();
    let valid = temporary.path().join("valid.rkdb");
    write_database(&valid, &SMALL_COUNTS);
    let valid_bytes = fs::read(&valid).unwrap();

    let malformed = temporary.path().join("malformed.rkdb");
    fs::write(&malformed, b"not an RKDB database").unwrap();

    let unsupported = temporary.path().join("unsupported.rkdb");
    let mut unsupported_bytes = valid_bytes.clone();
    unsupported_bytes[4..6].copy_from_slice(&1_u16.to_le_bytes());
    fs::write(&unsupported, unsupported_bytes).unwrap();

    let truncated = temporary.path().join("truncated.rkdb");
    fs::write(&truncated, &valid_bytes[..valid_bytes.len() - 1]).unwrap();

    let trailing = temporary.path().join("trailing.rkdb");
    let mut trailing_bytes = valid_bytes;
    trailing_bytes.push(0);
    fs::write(&trailing, trailing_bytes).unwrap();

    for (index, database) in [malformed, unsupported, truncated, trailing]
        .into_iter()
        .enumerate()
    {
        let output = temporary.path().join("invalid-{index}.hist");
        let result = run(&histogram_arguments(&database, &output));
        assert!(
            !result.status.success(),
            "unexpected success for {}",
            database.display()
        );
        assert!(!stderr(&result).is_empty());
        assert!(!output.exists(), "published output for {index}");
    }
}

#[test]
fn empty_database_produces_empty_histogram_with_exit_0() {
    let temporary = tempfile::tempdir().unwrap();
    let empty = temporary.path().join("empty.rkdb");
    write_database(&empty, &[]);
    let output = temporary.path().join("empty.hist");

    let result = run(&histogram_arguments(&empty, &output));
    assert!(
        result.status.success(),
        "empty database histogram must exit 0, stderr: {}",
        stderr(&result)
    );
    assert_eq!(fs::read_to_string(&output).unwrap(), "");
}
