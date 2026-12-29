//! Phase 16 PR-16A integration tests: unified query contract, formats, sequence mode,
//! and `SequenceStream` vs independent Python reference parser/encoders.

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::Value;
use tempfile::TempDir;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rustkmer")
}

fn run(args: &[&str]) -> Output {
    Command::new(bin())
        .args(args)
        .output()
        .expect("run rustkmer")
}

fn run_stdin(args: &[&str], stdin_data: &str) -> Output {
    let mut child = Command::new(bin())
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rustkmer");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin_data.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn stdout_str(out: &Output) -> String {
    String::from_utf8(out.stdout.clone()).unwrap()
}

fn stderr_str(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn python3_available() -> bool {
    Command::new("python3")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Build a non-canonical k=5 sorted DB with known keys plus an unsorted one and an empty one.
fn build_dbs(dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let fa = dir.join("ref.fa");
    fs::write(&fa, ">a\nACGTAACGTA\n>b\nACGCAACGCAACGCA\n>c\nGGTTT\n").unwrap();
    let sorted = dir.join("sorted.rkdb");
    let o1 = run(&[
        "count",
        "-k",
        "5",
        "-i",
        fa.to_str().unwrap(),
        "-o",
        sorted.to_str().unwrap(),
    ]);
    assert!(o1.status.success(), "count failed: {}", stderr_str(&o1));

    let unsorted = dir.join("unsorted.rkdb");
    let o2 = run(&[
        "count",
        "--format-version",
        "2",
        "-k",
        "5",
        "--no-sort",
        "-i",
        fa.to_str().unwrap(),
        "-o",
        unsorted.to_str().unwrap(),
    ]);
    assert!(
        o2.status.success(),
        "unsorted count failed: {}",
        stderr_str(&o2)
    );

    // Build empty via `count` on FASTA with only Ns (k=5, all windows skipped -> 0 keys).
    let empty = dir.join("empty.rkdb");
    let nfa = dir.join("onlyn.fa");
    fs::write(&nfa, ">n\nNNNNNNNN\n").unwrap();
    let o3 = run(&[
        "count",
        "-k",
        "5",
        "-i",
        nfa.to_str().unwrap(),
        "-o",
        empty.to_str().unwrap(),
    ]);
    assert!(
        o3.status.success(),
        "empty count failed: {}",
        stderr_str(&o3)
    );

    (sorted, unsorted, empty)
}

fn parse_tsv(stdout: &str) -> Vec<(String, u32)> {
    stdout
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| {
            let (k, v) = l
                .split_once('\t')
                .unwrap_or_else(|| panic!("bad TSV line: {}", l));
            (k.to_string(), v.parse::<u32>().expect("u32 count"))
        })
        .collect()
}

fn parse_dump_counts(db: &Path) -> HashMap<String, u32> {
    let out = run(&["dump", db.to_str().unwrap()]);
    assert!(out.status.success(), "dump failed: {}", stderr_str(&out));
    parse_tsv(&stdout_str(&out)).into_iter().collect()
}

#[test]
fn four_entries_policies_formats_and_sortedness_agree() {
    let dir = TempDir::new().unwrap();
    let (sorted, unsorted, _empty) = build_dbs(dir.path());
    let dump_map = parse_dump_counts(&sorted);
    assert_eq!(dump_map.get("ACGTA"), Some(&2));
    assert_eq!(dump_map.get("ACGCA"), Some(&3));

    let mixed = ["ACGTA", "acgca", "ACGTN", "AAAAA", "ACGT", "ACGTA"];
    let mixed_refs: Vec<&str> = mixed.to_vec();
    let batch_file = dir.path().join("batch.txt");
    fs::write(&batch_file, mixed.join("\n") + "\n").unwrap();

    for policy in ["zero", "skip"] {
        let p = format!("--invalid-key-policy={}", policy);
        for extra in [&[][..], &["--only-present"][..]] {
            let mut pos_args = vec!["query", sorted.to_str().unwrap()];
            pos_args.extend(&mixed_refs);
            pos_args.push(&p);
            pos_args.extend(extra);
            let pos = run(&pos_args);

            let mut b_args = vec![
                "query",
                sorted.to_str().unwrap(),
                "-b",
                batch_file.to_str().unwrap(),
                &p,
            ];
            b_args.extend(extra);
            let bat = run(&b_args);

            let mut i_args = vec!["query", sorted.to_str().unwrap(), "-i", &p];
            i_args.extend(extra);
            let int = run_stdin(&i_args, &(mixed.join("\n") + "\n"));

            assert!(
                pos.status.success(),
                "pos rc={} err={}",
                pos.status,
                stderr_str(&pos)
            );
            assert_eq!(pos.status.code(), bat.status.code(), "pos vs batch rc");
            assert_eq!(
                pos.status.code(),
                int.status.code(),
                "pos vs interactive rc"
            );
            assert_eq!(pos.stdout, bat.stdout, "pos vs batch stdout for {policy}");
            assert_eq!(
                pos.stdout, int.stdout,
                "pos vs interactive stdout for {policy}"
            );
            assert_eq!(pos.status.code(), Some(0));

            let rows = parse_tsv(&stdout_str(&pos));
            let expected: Vec<(String, u32)> = mixed
                .iter()
                .filter_map(|t| {
                    let up = t.to_ascii_uppercase();
                    let is_valid =
                        t.len() == 5 && up.bytes().all(|b| matches!(b, b'A' | b'C' | b'G' | b'T'));
                    if !is_valid {
                        return if policy == "zero" && extra.is_empty() {
                            Some(((*t).to_string(), 0))
                        } else {
                            None
                        };
                    }
                    let c = dump_map.get(&up).copied().unwrap_or(0);
                    if extra.contains(&"--only-present") && c == 0 {
                        None
                    } else {
                        Some((up, c))
                    }
                })
                .collect();
            assert_eq!(rows, expected, "policy={policy} extra={extra:?}");

            let err = stderr_str(&pos);
            if policy == "zero" {
                assert!(err.contains("invalid_keys=2"), "stderr: {err}");
            } else {
                assert!(err.contains("skipped 2 invalid lines"), "stderr: {err}");
            }

            // Sorted vs unsorted and -L non-preload consistency.
            let u_pos = run(&[
                "query",
                unsorted.to_str().unwrap(),
                "ACGTA",
                "AAAAA",
                "-L",
                "--invalid-key-policy=zero",
            ]);
            assert!(u_pos.status.success());
            let u_rows = parse_tsv(&stdout_str(&u_pos));
            assert_eq!(u_rows, vec![("ACGTA".into(), 2), ("AAAAA".into(), 0)]);
        }

        // All-invalid inputs must return rc=4 with empty stdout under zero and skip.
        let all_bad = run(&[
            "query",
            sorted.to_str().unwrap(),
            "ACGTN",
            "XX",
            &format!("--invalid-key-policy={}", policy),
        ]);
        assert_eq!(
            all_bad.status.code(),
            Some(4),
            "all-bad stderr {}",
            stderr_str(&all_bad)
        );
        assert!(all_bad.stdout.is_empty());
    }

    // `error` policy: any invalid token in batch -> rc=4 and 0 stdout bytes on all entries.
    for args in [
        vec![
            "query",
            sorted.to_str().unwrap(),
            "ACGTA",
            "ACGTN",
            "--invalid-key-policy=error",
        ],
        vec![
            "query",
            sorted.to_str().unwrap(),
            "-b",
            batch_file.to_str().unwrap(),
            "--invalid-key-policy=error",
        ],
    ] {
        let out = run(&args);
        assert_eq!(out.status.code(), Some(4));
        assert!(
            out.stdout.is_empty(),
            "error policy leaked stdout: {:?}",
            stdout_str(&out)
        );
    }
    let int_err = run_stdin(
        &[
            "query",
            sorted.to_str().unwrap(),
            "-i",
            "--invalid-key-policy=error",
        ],
        "ACGTA\nACGTN\n",
    );
    assert_eq!(int_err.status.code(), Some(4));
    assert!(int_err.stdout.is_empty());
    // Valid-only batch under `error` succeeds with exact same output as `zero`.
    let e_ok = run(&[
        "query",
        sorted.to_str().unwrap(),
        "ACGTA",
        "acgca",
        "--invalid-key-policy=error",
    ]);
    let z_ok = run(&[
        "query",
        sorted.to_str().unwrap(),
        "ACGTA",
        "acgca",
        "--invalid-key-policy=zero",
    ]);
    assert_eq!(e_ok.stdout, z_ok.stdout);
    assert_eq!(stdout_str(&z_ok), "ACGTA\t2\nACGCA\t3\n");
    // Duplicate preservation & input order.
    let dup = run(&[
        "query",
        sorted.to_str().unwrap(),
        "ACGCA",
        "ACGTA",
        "ACGCA",
        "AAAAA",
    ]);
    assert_eq!(stdout_str(&dup), "ACGCA\t3\nACGTA\t2\nACGCA\t3\nAAAAA\t0\n");
}

#[test]
fn query_formats_tsv_plain_json_csv_and_only_present() {
    let dir = TempDir::new().unwrap();
    let (sorted, _, empty) = build_dbs(dir.path());
    let s = sorted.to_str().unwrap();

    let default_out = run(&["query", s, "ACGTA", "ACGTN"]);
    assert_eq!(default_out.status.code(), Some(0));
    assert_eq!(stdout_str(&default_out), "ACGTA\t2\nACGTN\t0\n");

    let plain = run(&["query", s, "ACGTA", "ACGTN", "ACGCA", "-f", "plain"]);
    assert!(plain.status.success());
    assert_eq!(stdout_str(&plain), "2\n0\n3\n");

    let js = run(&["query", s, "ACGTA", "ACGTN", "-f", "json"]);
    assert!(js.status.success(), "json -f failed: {}", stderr_str(&js));
    let v: Value = serde_json::from_slice(&js.stdout).expect("valid JSON array");
    assert_eq!(
        v,
        serde_json::json!([{"key": "ACGTA", "count": 2}, {"key": "ACGTN", "count": 0}])
    );

    let csv = run(&["query", s, "ACGTA", "ACGCA", "-f", "csv"]);
    assert!(csv.status.success());
    assert_eq!(stdout_str(&csv), "key,count\nACGTA,2\nACGCA,3\n");

    let op = run(&["query", s, "ACGTA", "AAAAA", "-f", "json", "--only-present"]);
    let v2: Value = serde_json::from_slice(&op.stdout).unwrap();
    assert_eq!(v2, serde_json::json!([{"key": "ACGTA", "count": 2}]));

    // Empty database queries are rc=0 with 0 counts across formats and -L.
    let e = empty.to_str().unwrap();
    let eq = run(&["query", e, "ACGTA"]);
    assert_eq!(eq.status.code(), Some(0));
    assert_eq!(stdout_str(&eq), "ACGTA\t0\n");
    let el = run(&["query", e, "ACGTA", "-L"]);
    assert_eq!(el.status.code(), Some(0));
    assert_eq!(stdout_str(&el), "ACGTA\t0\n");
}

#[test]
fn sequence_mode_and_stream_match_python_reference_across_five_inputs() {
    if !python3_available() {
        eprintln!("python3 not available; skipping Python reference differential");
        return;
    }
    let dir = TempDir::new().unwrap();

    // Python script writes plain FASTA, FASTQ, 2-member .fa.gz, .fq.bz2, .fq.xz using
    // ONLY stdlib encoders and independently computes expected window stream + counts.
    let py_gen = r#"
import sys, json, gzip, bz2, lzma
from collections import Counter
from pathlib import Path

d = Path(sys.argv[1])
k = 5
fasta_members = [
    b">s1 desc\nACGTACGTNacgtacgt\n>s2\nNNNNN\n>s3\nTTGCA\n",
    b">s4\nacgtACGTN\n",
]
fq_a = (
    b"@r1\nACGTACGTNAC\n+ meta\nIIIIIIIIIII\n"
    b"@r2\nacgtACGT\n+\nHHHHHHHH\n"
)
fq_b = (
    b"@r3\nTTTT\n+\nJJJJ\n"
    b"@r4\nACGTNNACGT\n+\nIIIIIIIIII\n"
)
fq_plain = fq_a + fq_b

(d / "seqs.fa").write_bytes(fasta_members[0] + fasta_members[1])
(d / "seqs.fq").write_bytes(fq_plain)
# Two-member gzip FASTA
(d / "seqs.fa.gz").write_bytes(gzip.compress(fasta_members[0]) + gzip.compress(fasta_members[1]))
# True multi-member bz2 and multi-stream xz (independently compressed members concatenated),
# plus extensionless files to verify magic-byte detection also traverses all members.
(d / "seqs.fq.bz2").write_bytes(bz2.compress(fq_a) + bz2.compress(fq_b))
(d / "seqs.fq.xz").write_bytes(
    lzma.compress(fq_a, format=lzma.FORMAT_XZ) + lzma.compress(fq_b, format=lzma.FORMAT_XZ)
)
(d / "magic_bz2").write_bytes(bz2.compress(fq_a) + bz2.compress(fq_b))
(d / "magic_xz").write_bytes(
    lzma.compress(fq_a, format=lzma.FORMAT_XZ) + lzma.compress(fq_b, format=lzma.FORMAT_XZ)
)

# Independent reference parsers (rules matching documented SequenceStream spec).
def parse_fasta(text):
    seqs = []
    cur = None
    for raw in text.splitlines():
        line = raw.strip()
        if not line:
            continue
        if line.startswith(">"):
            if cur is not None:
                seqs.append(cur)
            cur = ""
        else:
            assert cur is not None
            assert line.isascii() and all(0x21 <= ord(c) <= 0x7e for c in line)
            cur += line
    if cur is not None:
        seqs.append(cur)
    return seqs

def parse_fastq(text):
    lines = [l for l in text.splitlines()]
    seqs = []
    i = 0
    n = len(lines)
    while i < n:
        if lines[i].strip() == "":
            i += 1
            continue
        assert lines[i].startswith("@"), lines[i]
        i += 1
        seq = ""
        while i < n and not lines[i].startswith("+"):
            l = lines[i].strip()
            if l:
                seq += l
            i += 1
        assert i < n and lines[i].startswith("+")
        i += 1
        qual = ""
        while len(qual) < len(seq):
            assert i < n
            qual += lines[i]
            i += 1
        assert len(qual) == len(seq), (len(qual), len(seq))
        seqs.append(seq)
    return seqs

acgt = set("ACGTacgt")
def ref_windows(seqs):
    valid = []
    skipped = 0
    for s in seqs:
        if len(s) < k:
            continue
        run = 0
        for idx, ch in enumerate(s):
            run = run + 1 if ch in acgt else 0
            if idx + 1 >= k:
                if run >= k:
                    valid.append(s[idx+1-k:idx+1].upper())
                else:
                    skipped += 1
    return valid, skipped

expected = {}
for name in ["seqs.fa", "seqs.fq", "seqs.fa.gz", "seqs.fq.bz2", "seqs.fq.xz", "magic_bz2", "magic_xz"]:
    p = d / name
    data = p.read_bytes()
    if name.endswith(".gz"):
        # Python gzip.decompress handles multi-member concatenated streams natively.
        text = gzip.decompress(data).decode("ascii")
    elif name.endswith(".bz2") or name == "magic_bz2":
        text = bz2.decompress(data).decode("ascii")
    elif name.endswith(".xz") or name == "magic_xz":
        text = lzma.decompress(data).decode("ascii")
    else:
        text = data.decode("ascii")
    seqs = parse_fasta(text) if ">" in text.splitlines()[0][:1] else parse_fastq(text)
    valid, skipped = ref_windows(seqs)
    expected[name] = {"valid": valid, "skipped": skipped, "counter": dict(Counter(valid))}

print(json.dumps(expected))
"#;
    let py_out = Command::new("python3")
        .arg("-c")
        .arg(py_gen)
        .arg(dir.path())
        .output()
        .expect("run python generator");
    assert!(
        py_out.status.success(),
        "python generator failed: {}",
        String::from_utf8_lossy(&py_out.stderr)
    );
    let expected: Value = serde_json::from_slice(&py_out.stdout).unwrap();

    // `count` on each of the 5 compressed/format inputs must match Python's Counter
    // of all valid uppercase k=5 windows exactly (verifies SequenceStream inside CountEngine).
    for (idx, name) in [
        "seqs.fa",
        "seqs.fq",
        "seqs.fa.gz",
        "seqs.fq.bz2",
        "seqs.fq.xz",
        "magic_bz2",
        "magic_xz",
    ]
    .iter()
    .enumerate()
    {
        let db_c = dir.path().join(format!("cnt_{}.rkdb", idx));
        let c = run(&[
            "count",
            "-k",
            "5",
            "-i",
            dir.path().join(name).to_str().unwrap(),
            "-o",
            db_c.to_str().unwrap(),
        ]);
        assert!(
            c.status.success(),
            "count {} failed: {}",
            name,
            stderr_str(&c)
        );
        let got_counts = parse_dump_counts(&db_c);
        let exp_map: HashMap<String, u64> =
            serde_json::from_value(expected[name]["counter"].clone()).unwrap();
        let got_u64: HashMap<String, u64> = got_counts
            .iter()
            .map(|(k, &v)| (k.clone(), u64::from(v)))
            .collect();
        assert_eq!(got_u64, exp_map, "count Counter mismatch for {}", name);
    }

    let db = dir.path().join("cnt_0.rkdb");
    let db_counts = parse_dump_counts(&db);

    for name in [
        "seqs.fa",
        "seqs.fq",
        "seqs.fa.gz",
        "seqs.fq.bz2",
        "seqs.fq.xz",
    ] {
        let path = dir.path().join(name);
        let out = run(&[
            "query",
            db.to_str().unwrap(),
            "-s",
            path.to_str().unwrap(),
            "-L",
        ]);
        assert!(
            out.status.success(),
            "{} failed: {}",
            name,
            stderr_str(&out)
        );
        let so = stdout_str(&out);
        assert!(
            !so.contains("Error"),
            "{} leaked error into stdout: {so}",
            name
        );
        let rows = parse_tsv(&so);
        let keys: Vec<String> = rows.iter().map(|r| r.0.clone()).collect();
        let exp_keys: Vec<String> = expected[name]["valid"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect();
        assert_eq!(keys, exp_keys, "window sequence mismatch for {}", name);
        assert!(keys.iter().all(|k| !k.contains('N')));
        for (k, cnt) in &rows {
            assert_eq!(
                *cnt,
                db_counts.get(k).copied().unwrap_or(0),
                "count for {k} in {name}"
            );
        }

        // stderr valid_windows / skipped_windows match reference.
        let err = stderr_str(&out);
        let exp_valid = expected[name]["valid"].as_array().unwrap().len() as u64;
        let exp_skip = expected[name]["skipped"].as_u64().unwrap();
        assert!(
            err.contains(&format!("valid_windows={}", exp_valid))
                && err.contains(&format!("skipped_windows={}", exp_skip)),
            "{} stderr stats mismatch: {}",
            name,
            err
        );

        // --unique-keys emits each distinct valid key exactly once.
        let uq = run(&[
            "query",
            db.to_str().unwrap(),
            "-s",
            path.to_str().unwrap(),
            "--unique-keys",
            "-L",
        ]);
        assert!(uq.status.success());
        let uq_keys: Vec<String> = parse_tsv(&stdout_str(&uq))
            .into_iter()
            .map(|r| r.0)
            .collect();
        let mut exp_uniq = exp_keys.clone();
        exp_uniq.sort();
        exp_uniq.dedup();
        let mut got_sorted = uq_keys.clone();
        got_sorted.sort();
        assert_eq!(got_sorted, exp_uniq, "--unique-keys mismatch on {}", name);
        assert_eq!(
            got_sorted.len(),
            uq_keys.len(),
            "duplicates emitted for {}",
            name
        );
    }
}

#[test]
fn non_ascii_and_truncated_sequence_inputs_fail_loudly() {
    let dir = TempDir::new().unwrap();
    let bad_fa = dir.path().join("bad.fa");
    fs::write(&bad_fa, b">s1\nACGT\xffGT\n").unwrap();
    let out1 = dir.path().join("out1.rkdb");
    let r1 = run(&[
        "count",
        "-k",
        "5",
        "-i",
        bad_fa.to_str().unwrap(),
        "-o",
        out1.to_str().unwrap(),
    ]);
    assert!(!r1.status.success(), "non-ASCII FASTA counted successfully");
    assert!(!out1.exists(), "failed count published output .rkdb");

    let bad_fq = dir.path().join("bad.fq");
    fs::write(&bad_fq, b"@r1\nACGTAC\n+\nIII\n").unwrap();
    let out2 = dir.path().join("out2.rkdb");
    let r2 = run(&[
        "count",
        "-k",
        "5",
        "-i",
        bad_fq.to_str().unwrap(),
        "-o",
        out2.to_str().unwrap(),
    ]);
    assert!(!r2.status.success(), "truncated FASTQ counted successfully");
    assert!(!out2.exists());

    let bad_ascii_fq = dir.path().join("bad_ascii.fq");
    fs::write(&bad_ascii_fq, b"@r1\nACGTAC\n+\nIII\xffI\n").unwrap();
    let r3 = run(&[
        "count",
        "-k",
        "5",
        "-i",
        bad_ascii_fq.to_str().unwrap(),
        "-o",
        dir.path().join("o3.rkdb").to_str().unwrap(),
    ]);
    assert!(
        !r3.status.success(),
        "non-ASCII quality counted successfully"
    );
}

#[test]
fn multi_member_bz2_reads_all_members_and_matches_plain_bytes() {
    use bzip2::write::BzEncoder;
    use bzip2::Compression;
    use rustkmer::io::sequence_stream::SequenceStream;

    let dir = TempDir::new().unwrap();
    let chunks = [
        b"@a0\nACGTTGCAGTCCGATCGTACGATCGTAGCGA\n+\nIIIIIIIIIIIIIIIIIIIIIIIIIIIIIII\n@a1\nTTTTCCCCAAAAGGGGTTTTCCCCAAAAGGGG\n+\nIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIII\n".as_slice(),
        b"@b0\nGATTACAGATTACAGATTACAGATTACAGAT\n+\nIIIIIIIIIIIIIIIIIIIIIIIIIIIIIII\n@b1\nCGATCGATCGATCGATCGATCGATCGATCGA\n+\nIIIIIIIIIIIIIIIIIIIIIIIIIIIIIII\n".as_slice(),
        b"@c0\nATGCATGCATGCATGCATGCATGCATGCATG\n+\nIIIIIIIIIIIIIIIIIIIIIIIIIIIIIII\n".as_slice(),
    ];
    let mut concatenated_bz2 = Vec::new();
    let mut plain = Vec::new();
    for chunk in &chunks {
        let mut enc = BzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(chunk).unwrap();
        let member = enc.finish().unwrap();
        concatenated_bz2.extend_from_slice(&member);
        plain.extend_from_slice(chunk);
    }

    let bz2_path = dir.path().join("multi.fq.bz2");
    fs::write(&bz2_path, &concatenated_bz2).unwrap();
    let magic_path = dir.path().join("bz2_magic_only");
    fs::write(&magic_path, &concatenated_bz2).unwrap();
    let plain_path = dir.path().join("plain.fq");
    fs::write(&plain_path, &plain).unwrap();

    for p in [&bz2_path, &magic_path, &plain_path] {
        let mut stream = SequenceStream::open(p).unwrap();
        let mut seqs = Vec::new();
        while let Some(rec) = stream.next_record().unwrap() {
            seqs.push(rec.seq().to_vec());
        }
        assert_eq!(
            seqs.len(),
            5,
            "expected all 5 records across 3 bz2 members in {:?}",
            p
        );
    }

    let out_plain = dir.path().join("plain.rkdb");
    let out_bz2 = dir.path().join("bz2.rkdb");
    let out_magic = dir.path().join("magic.rkdb");
    for (input, output) in [
        (&plain_path, &out_plain),
        (&bz2_path, &out_bz2),
        (&magic_path, &out_magic),
    ] {
        let res = run(&[
            "count",
            "--format-version",
            "2",
            "-k",
            "21",
            "-i",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "-t",
            "1",
        ]);
        assert!(res.status.success(), "count failed: {}", stderr_str(&res));
    }
    let bp = fs::read(&out_plain).unwrap();
    assert_eq!(
        bp,
        fs::read(&out_bz2).unwrap(),
        "3-member bz2 output differs from plain bytes"
    );
    assert_eq!(
        bp,
        fs::read(&out_magic).unwrap(),
        "extensionless multi-member bz2 output differs from plain bytes"
    );
}
