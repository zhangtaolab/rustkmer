//! Integration tests for Phase 15 PR-15.2 CLI parameter contract fixes.

use std::fs;
use std::path::PathBuf;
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

fn make_fasta(dir: &std::path::Path, name: &str, content: &str) -> PathBuf {
    let p = dir.join(name);
    fs::write(&p, content).unwrap();
    p
}

#[test]
fn count_without_o_is_rejected_with_exit_2() {
    let dir = tempfile::tempdir().unwrap();
    let fa = make_fasta(dir.path(), "a.fa", ">s\nACGTACGTACGT\n");
    let out = run(&["count", "-k", "5", "-i", fa.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(2), "expected rc=2 when -o missing");
    // No stray database files created in temp dir (only input fa).
    let entries: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
    assert_eq!(entries.len(), 1);
}

#[test]
fn count_supports_dash_t_threads_and_rejects_unknown_format() {
    let dir = tempfile::tempdir().unwrap();
    let fa = make_fasta(dir.path(), "a.fa", ">s\nACGTACGTACGTACGT\n");
    let db = dir.path().join("out.rkdb");
    let out = run(&[
        "count",
        "-k",
        "5",
        "-t",
        "2",
        "-i",
        fa.to_str().unwrap(),
        "-o",
        db.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!String::from_utf8_lossy(&out.stderr).contains("DEBUG:"));

    let bad_fmt = run(&[
        "count",
        "-k",
        "5",
        "--format",
        "yaml",
        "-i",
        fa.to_str().unwrap(),
        "-o",
        db.to_str().unwrap(),
    ]);
    assert_eq!(
        bad_fmt.status.code(),
        Some(2),
        "unknown --format must exit 2"
    );
}

#[test]
fn merge_repeated_i_flags_and_single_input_guard() {
    let dir = tempfile::tempdir().unwrap();
    let fa1 = make_fasta(dir.path(), "a1.fa", ">s\nACGTAACGTA\n");
    let fa2 = make_fasta(dir.path(), "a2.fa", ">s\nACGTATTTTT\n");
    let d1 = dir.path().join("d1.rkdb");
    let d2 = dir.path().join("d2.rkdb");
    assert!(run(&[
        "count",
        "-k",
        "5",
        "-i",
        fa1.to_str().unwrap(),
        "-o",
        d1.to_str().unwrap()
    ])
    .status
    .success());
    assert!(run(&[
        "count",
        "-k",
        "5",
        "-i",
        fa2.to_str().unwrap(),
        "-o",
        d2.to_str().unwrap()
    ])
    .status
    .success());

    let merged = dir.path().join("m.rkdb");
    let out = run(&[
        "merge",
        "-i",
        d1.to_str().unwrap(),
        "-i",
        d2.to_str().unwrap(),
        "-o",
        merged.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "merge -i a -i b failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let q = run(&["query", merged.to_str().unwrap(), "ACGTA"]);
    assert!(
        String::from_utf8_lossy(&q.stdout).contains("ACGTA\t3"),
        "expected ACGTA count=3: {}",
        String::from_utf8_lossy(&q.stdout)
    );

    // Single input must still be rejected by semantic check (<2 databases).
    let single = run(&[
        "merge",
        "-i",
        d1.to_str().unwrap(),
        "-o",
        merged.to_str().unwrap(),
    ]);
    assert!(
        !single.status.success(),
        "merge with 1 input must still fail"
    );
}

#[test]
fn k257_error_message_states_real_range_1_to_256() {
    let dir = tempfile::tempdir().unwrap();
    let fa = make_fasta(dir.path(), "a.fa", ">s\nACGTACGTACGTACGTACGTACGT\n");
    let db = dir.path().join("o.rkdb");
    let out = run(&[
        "count",
        "-k",
        "257",
        "-i",
        fa.to_str().unwrap(),
        "-o",
        db.to_str().unwrap(),
    ]);
    assert!(!out.status.success());
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("1 and 256"),
        "expected '1 and 256' in stderr: {stderr}"
    );
    assert!(
        !stderr.contains("1 and 127"),
        "stale 127 message leaked: {stderr}"
    );
}

#[test]
fn binary_stdout_dash_matches_file_bytes_for_both_engines() {
    let dir = tempfile::tempdir().unwrap();
    let fa = make_fasta(dir.path(), "a.fa", ">s\nACGTACGTACGTACGTAATTTGGGG\n");
    for engine in ["countengine", "compact"] {
        let fdb = dir.path().join(format!("{engine}.rkdb"));
        let file_run = run(&[
            "count",
            "-k",
            "7",
            "--engine",
            engine,
            "-i",
            fa.to_str().unwrap(),
            "-o",
            fdb.to_str().unwrap(),
        ]);
        assert!(
            file_run.status.success(),
            "{engine} file run failed: {}",
            String::from_utf8_lossy(&file_run.stderr)
        );

        let stdout_run = run(&[
            "count",
            "-k",
            "7",
            "--engine",
            engine,
            "-i",
            fa.to_str().unwrap(),
            "-o",
            "-",
        ]);
        assert!(
            stdout_run.status.success(),
            "{engine} stdout run failed: {}",
            String::from_utf8_lossy(&stdout_run.stderr)
        );
        assert_eq!(
            stdout_run.stdout,
            fs::read(&fdb).unwrap(),
            "{engine} -o - stdout bytes must equal -o file.rkdb bytes"
        );
    }
}

/// macOS default `ulimit -n` (RLIMIT_NOFILE soft limit) is 256. Sorted compact output
/// must not keep all 256 bucket spill files open simultaneously (EMFILE on stock macOS).
#[cfg(unix)]
#[test]
fn compact_sorted_write_respects_low_fd_limit_like_default_macos() {
    let dir = tempfile::tempdir().unwrap();
    let fa = make_fasta(
        dir.path(),
        "a.fa",
        ">s\nACGTACGTACGTACGTAATTTGGGGACGTACGTACGTACGTAATTTGGGG\n",
    );
    let fdb = dir.path().join("compact_low_fd.rkdb");
    let mut cmd = Command::new(bin());
    cmd.args([
        "count",
        "-k",
        "7",
        "--engine",
        "compact",
        "-i",
        fa.to_str().unwrap(),
        "-o",
        fdb.to_str().unwrap(),
    ]);
    use std::os::unix::process::CommandExt;
    unsafe {
        cmd.pre_exec(|| {
            let lim = libc::rlimit {
                rlim_cur: 256,
                rlim_max: 256,
            };
            if libc::setrlimit(libc::RLIMIT_NOFILE, &lim) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let out = cmd.output().expect("run compact under RLIMIT_NOFILE=256");
    assert!(
        out.status.success(),
        "compact sorted write must succeed under macOS default RLIMIT_NOFILE=256: stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );

    // Output bytes must be identical to a run without the tight fd limit.
    let fdb_ref = dir.path().join("compact_normal_fd.rkdb");
    let ref_out = run(&[
        "count",
        "-k",
        "7",
        "--engine",
        "compact",
        "-i",
        fa.to_str().unwrap(),
        "-o",
        fdb_ref.to_str().unwrap(),
    ]);
    assert!(
        ref_out.status.success(),
        "reference run failed: {}",
        String::from_utf8_lossy(&ref_out.stderr)
    );
    assert_eq!(
        fs::read(&fdb).unwrap(),
        fs::read(&fdb_ref).unwrap(),
        "compact output must not depend on fd limit / spill grouping"
    );
}
