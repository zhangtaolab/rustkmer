//! Integration tests for CLI exit codes (3 for existing output, 141 for SIGPIPE)
//! and atomic database file output guarantees.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rustkmer")
}

fn run(args: &[&str]) -> Output {
    Command::new(bin())
        .args(args)
        .output()
        .expect("run rustkmer")
}

fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn profile_existing_output_dir_returns_exit_3_with_error_code() {
    let dir = tempfile::tempdir().unwrap();
    let existing = dir.path().join("already_here");
    fs::create_dir(&existing).unwrap();
    fs::write(existing.join("stale.txt"), b"keep me").unwrap();

    let input = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/profile/ara_F1_21.hist");
    let mut args = strings(&[
        "profile",
        "--input",
        input.to_str().unwrap(),
        "--output-dir",
    ]);
    args.push(existing.display().to_string());
    args.extend(strings(&[
        "--ploidy",
        "2",
        "--kmer-length",
        "21",
        "--lambda",
        "22",
        "--topology",
        "0",
        "--max-kmercov",
        "200",
    ]));
    let out = Command::new(bin()).args(&args).output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(3),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("error_code: OUTPUT_EXISTS"),
        "stderr: {stderr}"
    );
    assert_eq!(
        fs::read(existing.join("stale.txt")).unwrap(),
        b"keep me",
        "rc=3 must not overwrite non-empty existing directory"
    );
    assert!(!existing.join("report.json").exists());
}

#[test]
fn profile_empty_existing_output_dir_is_reusable() {
    let dir = tempfile::tempdir().unwrap();
    let existing = dir.path().join("empty_reusable");
    fs::create_dir(&existing).unwrap();

    let input = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/profile/ara_F1_21.hist");
    let out = Command::new(bin())
        .args([
            "profile",
            "--input",
            input.to_str().unwrap(),
            "--output-dir",
            existing.to_str().unwrap(),
            "--ploidy",
            "2",
            "--kmer-length",
            "21",
            "--lambda",
            "22",
            "--max-kmercov",
            "200",
        ])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "empty existing directory must be reusable; stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(existing.join("report.json").is_file());
    assert!(existing.join("summary.txt").is_file());
}

#[test]
fn smudgeplot_output_dir_empty_reusable_nonempty_exit3_and_overwrite() {
    let dir = tempfile::tempdir().unwrap();
    let existing = dir.path().join("already_here");
    fs::create_dir(&existing).unwrap();

    let smu = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/smudgeplot/fmlo.smu");
    let run_sm = |overwrite: bool| {
        let mut args = vec![
            "smudgeplot".to_string(),
            "--smu".to_string(),
            smu.to_str().unwrap().to_string(),
            "--output-dir".to_string(),
            existing.to_str().unwrap().to_string(),
            "--min-coverage".to_string(),
            "6".to_string(),
            "--max-coverage".to_string(),
            "400".to_string(),
            "--noise-filter".to_string(),
            "1000".to_string(),
        ];
        if overwrite {
            args.push("--overwrite".to_string());
        }
        Command::new(bin()).args(&args).output().unwrap()
    };

    // §3.3-A: existing EMPTY directory is reusable -> exit 0 and publishes report.
    let first = run_sm(false);
    assert!(
        first.status.success(),
        "empty dir must be reusable: {}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert!(existing.join("report.json").is_file());

    // Once non-empty, running again without --overwrite returns exit 3 + OUTPUT_EXISTS.
    let second = run_sm(false);
    assert_eq!(
        second.status.code(),
        Some(3),
        "stderr: {}",
        String::from_utf8_lossy(&second.stderr)
    );
    let stderr = String::from_utf8_lossy(&second.stderr);
    assert!(
        stderr.contains("error_code: OUTPUT_EXISTS"),
        "stderr: {stderr}"
    );

    // Explicit --overwrite allows atomic replacement -> exit 0.
    let third = run_sm(true);
    assert!(
        third.status.success(),
        "--overwrite failed: {}",
        String::from_utf8_lossy(&third.stderr)
    );
}

#[test]
fn count_produces_exact_database_atomically_without_temp_residue() {
    let dir = tempfile::tempdir().unwrap();
    let fa = dir.path().join("reads.fa");
    fs::write(
        &fa,
        ">s1\nACGTACGTACGTACGTACGTA\n>s2\nACGTACGTACGTACGTACGTA\n",
    )
    .unwrap();
    let db = dir.path().join("result.rkdb");

    let out = run(&[
        "count",
        "-k",
        "21",
        "-i",
        fa.to_str().unwrap(),
        "-o",
        db.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "count failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // Overwrite same path a second time to exercise atomic replacement.
    let out2 = run(&[
        "count",
        "-k",
        "21",
        "-i",
        fa.to_str().unwrap(),
        "-o",
        db.to_str().unwrap(),
    ]);
    assert!(
        out2.status.success(),
        "overwrite failed: {}",
        String::from_utf8_lossy(&out2.stderr)
    );

    let leftover_tmp: Vec<PathBuf> = fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().contains(".tmp."))
                .unwrap_or(false)
        })
        .collect();
    assert!(
        leftover_tmp.is_empty(),
        "staging temp files must be cleaned up: {:?}",
        leftover_tmp
    );

    // Query must read back count=2 for ACGTACGTACGTACGTACGTA.
    let q = run(&["query", db.to_str().unwrap(), "ACGTACGTACGTACGTACGTA"]);
    assert!(
        q.status.success(),
        "query failed: {}",
        String::from_utf8_lossy(&q.stderr)
    );
    assert!(
        String::from_utf8_lossy(&q.stdout).contains("\t2"),
        "expected count 2 in stdout: {}",
        String::from_utf8_lossy(&q.stdout)
    );
}

#[cfg(unix)]
#[test]
fn closed_stdout_pipe_exits_141_silently() {
    // Create a moderately large sorted database so dump writes enough bytes to
    // hit the closed pipe, then use a shell pipeline where reader exits at once.
    let dir = tempfile::tempdir().unwrap();
    let fa = dir.path().join("big.fa");
    let mut seq = String::from(">s\n");
    let mut cur = 0u64;
    for _ in 0..50_000 {
        let mut s = String::new();
        let mut v = cur;
        for _ in 0..21 {
            let b = match v & 3 {
                0 => 'A',
                1 => 'C',
                2 => 'G',
                _ => 'T',
            };
            s.insert(0, b);
            v >>= 2;
        }
        seq.push_str(&s);
        seq.push('\n');
        cur += 3;
    }
    fs::write(&fa, seq).unwrap();
    let db = dir.path().join("big.rkdb");
    let c = run(&[
        "count",
        "-k",
        "21",
        "-i",
        fa.to_str().unwrap(),
        "-o",
        db.to_str().unwrap(),
    ]);
    assert!(c.status.success());

    let script = format!(
        "'{}' dump '{}' | head -n 0 >/dev/null; exit \"${{PIPESTATUS[0]}}\"",
        bin(),
        db.display()
    );
    let out = Command::new("bash").args(["-c", &script]).output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(141),
        "stdout/stderr: {:?}",
        out.stderr
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    let lower = stderr.to_ascii_lowercase();
    assert!(
        !lower.contains("broken pipe")
            && !stderr.contains("error_code:")
            && !stderr.contains("Error:"),
        "BrokenPipe must not emit error text to stderr, stderr was: {stderr}"
    );
}

fn write_small_rkdb(path: &Path, pairs: &[(&str, u32)]) {
    use rustkmer::database::format::{DatabaseHeader, KmerEntry};
    use rustkmer::kmer::encoding::encode_kmer_bytes_u128;

    let mut encoded: Vec<(u128, u32)> = pairs
        .iter()
        .map(|(s, c)| (encode_kmer_bytes_u128(s.as_bytes()).unwrap(), *c))
        .collect();
    encoded.sort_by_key(|(k, _)| *k);

    let mut f = fs::File::create(path).unwrap();
    let mut header = DatabaseHeader::new(5, encoded.len() as u64, false);
    header.sorted = true;
    header.write_to(&mut f).unwrap();
    for (k, count) in encoded {
        KmerEntry::new(k, count).write_to(&mut f).unwrap();
    }
}

#[test]
fn merge_u32_overflow_returns_5_across_all_routes_without_partial_output() {
    let dir = tempfile::tempdir().unwrap();
    let db1 = dir.path().join("ov1.rkdb");
    let db2 = dir.path().join("ov2.rkdb");
    let temp_dir = dir.path().join("tmp");
    fs::create_dir_all(&temp_dir).unwrap();
    write_small_rkdb(&db1, &[("AACGT", u32::MAX - 4), ("TTGCA", 5)]);
    write_small_rkdb(&db2, &[("AACGT", 10), ("TTGCA", 7)]);

    let variants: &[&[&str]] = &[
        &[],
        &["--merge-mode", "memory"],
        &["--merge-mode", "streaming"],
        &["--use-prefix-cache"],
        &["--use-prefix-cache", "--merge-mode", "memory"],
        &["--use-prefix-cache", "--merge-mode", "streaming"],
    ];

    for (idx, extra) in variants.iter().enumerate() {
        let out_path = dir.path().join(format!("out_{}.rkdb", idx));
        let mut args = strings(&[
            "merge",
            "--format-version",
            "2",
            "-i",
            db1.to_str().unwrap(),
            db2.to_str().unwrap(),
            "-o",
            out_path.to_str().unwrap(),
            "--temp-dir",
            temp_dir.to_str().unwrap(),
            "--num-threads",
            "2",
        ]);
        args.extend(strings(extra));
        let out = Command::new(bin()).args(&args).output().expect("run merge");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            out.status.code(),
            Some(5),
            "variant {:?} expected rc=5, stderr: {}",
            extra,
            stderr
        );
        assert!(
            stderr.contains("error_code: OVERFLOW")
                && stderr.to_ascii_lowercase().contains("overflow"),
            "variant {:?} stderr must report overflow: {}",
            extra,
            stderr
        );
        assert!(
            !stderr.contains("panicked at"),
            "variant {:?} must never panic: {}",
            extra,
            stderr
        );
        assert!(
            !out_path.exists(),
            "variant {:?} must not leave partial output file on overflow",
            extra
        );
    }
}

#[test]
fn merge_exact_u32_max_sum_succeeds() {
    let dir = tempfile::tempdir().unwrap();
    let db1 = dir.path().join("b1.rkdb");
    let db2 = dir.path().join("b2.rkdb");
    let out_path = dir.path().join("ok_merged.rkdb");
    write_small_rkdb(&db1, &[("AACGT", u32::MAX - 5), ("TTGCA", 5)]);
    write_small_rkdb(&db2, &[("AACGT", 5), ("TTGCA", 7)]);

    let out = Command::new(bin())
        .args([
            "merge",
            "-i",
            db1.to_str().unwrap(),
            db2.to_str().unwrap(),
            "-o",
            out_path.to_str().unwrap(),
        ])
        .output()
        .expect("run merge");
    assert!(
        out.status.success(),
        "boundary sum == u32::MAX must succeed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let dump = run(&["dump", out_path.to_str().unwrap()]);
    assert!(dump.status.success());
    let text = String::from_utf8_lossy(&dump.stdout);
    assert!(
        text.contains(&format!("AACGT\t{}\n", u32::MAX)),
        "dump: {}",
        text
    );
    assert!(text.contains("TTGCA\t12\n"), "dump: {}", text);
}
