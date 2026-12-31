//! P27: `query` defaults to non-preloaded lookup for ALL query modes.
//! Default invocations must produce byte-identical stdout (rc=0) to `--no-load` and `--load`,
//! without emitting the `-L` deprecation warning (which `-L` itself still emits).

use std::path::PathBuf;
use std::process::{Command, Output};

use tempfile::TempDir;

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rustkmer"))
        .args(args)
        .output()
        .expect("spawn rustkmer")
}

fn run_ok(args: &[&str]) -> Output {
    let out = run(args);
    assert!(
        out.status.success(),
        "expected rc=0 for {args:?}, got {:?}\nstdout:\n{}\nstderr:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

fn stderr_str(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

struct Fixture {
    _dir: TempDir,
    dbs: Vec<PathBuf>,
    batch: PathBuf,
    reads: PathBuf,
    k1: String,
    k2: String,
    absent: String,
    invalid_short: String,
    invalid_n: String,
}

fn build_fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let k = 15usize;
    let k1 = "ACGTACGTACGTACG".to_string(); // 15-mer, repeated
    let k2 = "TTGCAACGGTTAACG".to_string(); // 15-mer, singleton
    assert_eq!(k1.len(), k);
    assert_eq!(k2.len(), k);
    let absent = "GGGGGGGGGGGGGGG".to_string();

    // Multi-record FASTQ with repeated + singleton 15-mers and N-containing reads.
    let mut fq = String::new();
    let motif = format!("{k1}NNN{k1}{k2}");
    for i in 0..6 {
        fq.push_str(&format!(
            "@read_{i}\n{motif}\n+\n{}\n",
            "I".repeat(motif.len())
        ));
    }
    let singleton_read = format!("{k2}ACACGTGTACAGTAC");
    fq.push_str(&format!(
        "@read_singleton\n{singleton_read}\n+\n{}\n",
        "I".repeat(singleton_read.len())
    ));

    let reads = dir.path().join("reads.fq");
    std::fs::write(&reads, &fq).unwrap();
    let batch = dir.path().join("batch.txt");
    std::fs::write(&batch, format!("{k1}\n{k2}\n{absent}\n")).unwrap();

    let fq_s = reads.to_str().unwrap();
    let v2_sorted = dir.path().join("v2_sorted.rkdb");
    let v2_unsorted = dir.path().join("v2_unsorted.rkdb");
    let v3 = dir.path().join("v3.rkdb");
    let v3_cb = dir.path().join("v3_compress_blocks.rkdb");

    run_ok(&[
        "count",
        "-k",
        "15",
        "-i",
        fq_s,
        "--format-version",
        "2",
        "-o",
        v2_sorted.to_str().unwrap(),
    ]);
    run_ok(&[
        "count",
        "-k",
        "15",
        "-i",
        fq_s,
        "--format-version",
        "2",
        "--no-sort",
        "-o",
        v2_unsorted.to_str().unwrap(),
    ]);
    run_ok(&["count", "-k", "15", "-i", fq_s, "-o", v3.to_str().unwrap()]);
    run_ok(&[
        "count",
        "-k",
        "15",
        "-i",
        fq_s,
        "--compress-blocks",
        "-o",
        v3_cb.to_str().unwrap(),
    ]);

    let jf = dir.path().join("db.jf");
    run_ok(&[
        "convert",
        "-i",
        v3.to_str().unwrap(),
        "-o",
        jf.to_str().unwrap(),
    ]);

    Fixture {
        _dir: dir,
        dbs: vec![v2_sorted, v2_unsorted, v3, v3_cb, jf],
        batch,
        reads,
        k1,
        k2,
        absent,
        invalid_short: "ACGT".to_string(),
        invalid_n: "ACGTNNNNNNNNNNN".to_string(),
    }
}

#[test]
fn default_matches_no_load_and_load_across_modes_and_backends() {
    let fx = build_fixture();
    for db in &fx.dbs {
        let db_s = db.to_str().unwrap();
        let mode_args: Vec<Vec<String>> = vec![
            vec![db_s.into(), fx.k1.clone(), fx.k2.clone(), fx.absent.clone()],
            vec![db_s.into(), "-b".into(), fx.batch.to_str().unwrap().into()],
            vec![db_s.into(), "-s".into(), fx.reads.to_str().unwrap().into()],
            vec![
                db_s.into(),
                "-s".into(),
                fx.reads.to_str().unwrap().into(),
                "--per-read".into(),
            ],
            // Extra coverage: formats, only-present, unique-keys, invalid-key-policy.
            vec![
                db_s.into(),
                fx.k1.clone(),
                fx.absent.clone(),
                "-f".into(),
                "json".into(),
                "--only-present".into(),
            ],
            vec![
                db_s.into(),
                "-s".into(),
                fx.reads.to_str().unwrap().into(),
                "--unique-keys".into(),
                "-f".into(),
                "csv".into(),
            ],
            vec![
                db_s.into(),
                fx.k1.clone(),
                fx.invalid_short.clone(),
                fx.invalid_n.clone(),
                "--invalid-key-policy".into(),
                "skip".into(),
            ],
        ];

        for extra in &mode_args {
            let mut with_sub = vec!["query"];
            with_sub.extend(extra.iter().map(String::as_str));
            let base = with_sub;
            let default_out = run_ok(&base);

            let mut no_load_args = base.clone();
            no_load_args.push("--no-load");
            let no_load_out = run_ok(&no_load_args);

            let mut load_args = base.clone();
            load_args.push("--load");
            let load_out = run_ok(&load_args);

            let mut short_load_args = base.clone();
            short_load_args.push("-l");
            let short_load_out = run_ok(&short_load_args);

            let mut short_no_load_args = base.clone();
            short_no_load_args.push("-L");
            let short_no_load_out = run_ok(&short_no_load_args);

            assert_eq!(
                default_out.stdout, no_load_out.stdout,
                "default vs --no-load stdout mismatch for db={db_s} args={base:?}"
            );
            assert_eq!(
                default_out.stderr, no_load_out.stderr,
                "default vs --no-load stderr mismatch for db={db_s} args={base:?}"
            );
            assert_eq!(
                default_out.stdout, load_out.stdout,
                "default vs --load stdout mismatch for db={db_s} args={base:?}"
            );
            assert_eq!(
                default_out.stdout, short_load_out.stdout,
                "default vs -l stdout mismatch for db={db_s} args={base:?}"
            );
            assert_eq!(
                default_out.stdout, short_no_load_out.stdout,
                "default vs -L stdout mismatch for db={db_s} args={base:?}"
            );

            for out in [&default_out, &no_load_out, &load_out, &short_load_out] {
                assert!(
                    !stderr_str(out).to_lowercase().contains("deprecat"),
                    "unexpected deprecation warning without -L for {base:?}: {}",
                    stderr_str(out)
                );
            }
            assert!(
                stderr_str(&short_no_load_out).contains("deprecat"),
                "-L must emit deprecation warning for {base:?}, stderr: {}",
                stderr_str(&short_no_load_out)
            );
        }
    }
}

#[test]
fn invalid_key_policies_hold_under_new_default() {
    let fx = build_fixture();
    for db in &fx.dbs {
        let db_s = db.to_str().unwrap();
        for policy in ["zero", "skip", "error"] {
            let base = [
                "query",
                db_s,
                &fx.k1,
                &fx.invalid_short,
                &fx.invalid_n,
                "--invalid-key-policy",
                policy,
            ];
            let def = run(&base);
            let mut nl_args = base.to_vec();
            nl_args.push("--no-load");
            let nl = run(&nl_args);
            let mut l_args = base.to_vec();
            l_args.push("-l");
            let ld = run(&l_args);

            assert_eq!(
                def.status.code(),
                nl.status.code(),
                "policy={policy} db={db_s}"
            );
            assert_eq!(
                def.status.code(),
                ld.status.code(),
                "policy={policy} db={db_s}"
            );
            assert_eq!(def.stdout, nl.stdout, "policy={policy} db={db_s}");
            assert_eq!(def.stdout, ld.stdout, "policy={policy} db={db_s}");
            assert_eq!(def.stderr, nl.stderr, "policy={policy} db={db_s}");

            match policy {
                "zero" => {
                    assert_eq!(
                        def.status.code(),
                        Some(0),
                        "zero policy stderr={}",
                        stderr_str(&def)
                    );
                    assert!(
                        stderr_str(&def).contains("invalid_keys=2"),
                        "stderr={}",
                        stderr_str(&def)
                    );
                }
                "skip" => {
                    assert_eq!(
                        def.status.code(),
                        Some(0),
                        "skip policy stderr={}",
                        stderr_str(&def)
                    );
                    assert!(
                        stderr_str(&def).contains("skipped 2 invalid lines"),
                        "stderr={}",
                        stderr_str(&def)
                    );
                }
                "error" => {
                    assert_eq!(
                        def.status.code(),
                        Some(4),
                        "error policy stderr={}",
                        stderr_str(&def)
                    );
                    assert!(
                        def.stdout.is_empty(),
                        "error policy must write zero stdout bytes"
                    );
                }
                _ => unreachable!(),
            }
        }
    }
}
