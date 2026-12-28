//! Phase 22b input extension offline contract tests (zstd multi-frame, magic sniff,
//! @list/--file-list/comma/stdin inputs, query --per-read, dump --format fasta).
//!
//! Uses committed fixtures under `tests/fixtures/input_formats/` and pure stdlib/Rust
//! brute-force oracles so it runs identically on CI without external Python 3.14 or JF.

use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use rustkmer::database::pairs_io::read_db_pairs_u64;
use rustkmer::kmer::encoding::decode_kmer_u128;
use serde_json::Value;

fn fx_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/input_formats")
}

fn fx(name: &str) -> PathBuf {
    fx_dir().join(name)
}

fn run_cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rustkmer"))
        .args(args)
        .output()
        .expect("spawn rustkmer")
}

fn run_cli_stdin(args: &[&str], input_bytes: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rustkmer"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rustkmer with piped stdin");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(input_bytes)
        .expect("write child stdin");
    drop(child.stdin.take());
    child.wait_with_output().expect("wait child")
}

macro_rules! assert_ok {
    ($out:expr, $ctx:expr $(,)?) => {{
        let out_ref = $out;
        assert!(
            out_ref.status.success(),
            "{} failed (status={:?}):\nstdout={}\nstderr={}",
            $ctx,
            out_ref.status.code(),
            String::from_utf8_lossy(&out_ref.stdout),
            String::from_utf8_lossy(&out_ref.stderr)
        );
    }};
    ($out:expr $(,)?) => {
        assert_ok!($out, "cli command")
    };
}

fn pairs_map(db: &Path) -> BTreeMap<String, u64> {
    let pairs = read_db_pairs_u64(db).unwrap();
    let k = rustkmer::database::pairs_io::read_db_summary_info(db)
        .unwrap()
        .kmer_size as usize;
    let mut m = BTreeMap::new();
    for (key, c) in pairs {
        m.insert(decode_kmer_u128(key, k), c);
    }
    m
}

fn non_comment_kv_map(text: &str) -> BTreeMap<u64, u64> {
    let mut m = BTreeMap::new();
    for l in text.lines() {
        let l = l.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let mut it = l.split_whitespace();
        let k: u64 = it.next().unwrap().parse().unwrap();
        let v: u64 = it.next().unwrap().parse().unwrap();
        if v > 0 {
            m.insert(k, v);
        }
    }
    m
}

#[test]
fn zstd_and_misnamed_magic_containers_match_plain_and_stdin_bytes() {
    let m: Value =
        serde_json::from_str(&std::fs::read_to_string(fx("manifest.json")).unwrap()).unwrap();
    let dir = tempfile::tempdir().unwrap();

    for canonical in [false, true] {
        let mut ref_pairs: Option<BTreeMap<String, u64>> = None;
        for item in m["valid_equivalent_inputs"].as_array().unwrap() {
            let fname = item["file"].as_str().unwrap();
            let path = fx(fname);
            let out_v3 = dir.path().join(format!("out_{fname}_{canonical}.rkdb"));
            let os = path.to_string_lossy().to_string();
            let os_out = out_v3.to_string_lossy().to_string();
            let mut args = vec![
                "count",
                "-k",
                "21",
                "-i",
                &os,
                "-o",
                &os_out,
                "--format-version",
                "3",
                "-t",
                "2",
            ];
            if canonical {
                args.push("-C");
            }
            assert_ok!(&run_cli(&args), &format!("count {fname} canon={canonical}"));
            let got = pairs_map(&out_v3);
            assert!(!got.is_empty(), "{fname} produced empty map");

            if let Some(ref r) = ref_pairs {
                assert_eq!(
                    &got, r,
                    "container {fname} keys/counts differ from plain.fq (canonical={canonical})"
                );
            } else {
                ref_pairs = Some(got);
            }

            // Stdin '-' carrying exact raw file bytes must produce byte-identical v3 RKDB.
            let out_stdin = dir.path().join(format!("stdin_{fname}_{canonical}.rkdb"));
            let os_stdin = out_stdin.to_string_lossy().to_string();
            let mut sargs = vec![
                "count",
                "-k",
                "21",
                "-i",
                "-",
                "-o",
                &os_stdin,
                "--format-version",
                "3",
                "-t",
                "2",
            ];
            if canonical {
                sargs.push("-C");
            }
            let raw_bytes = std::fs::read(&path).unwrap();
            assert_ok!(
                &run_cli_stdin(&sargs, &raw_bytes),
                &format!("stdin count {fname}"),
            );
            assert_eq!(
                std::fs::read(&out_stdin).unwrap(),
                std::fs::read(&out_v3).unwrap(),
                "stdin v3 bytes must equal -i file v3 bytes for {fname} canonical={canonical}"
            );
        }
    }
}

#[test]
fn comma_at_list_file_list_and_permuted_order_are_byte_identical_v3() {
    let dir = tempfile::tempdir().unwrap();
    let lines: Vec<String> = std::fs::read_to_string(fx("plain.fq"))
        .unwrap()
        .lines()
        .map(|s| s.to_string())
        .collect();
    let total_recs = lines.len() / 4;
    let mut parts = Vec::new();
    for p in 0..3usize {
        let start = p * total_recs / 3;
        let end = (p + 1) * total_recs / 3;
        let mut body = String::new();
        for i in start..end {
            for off in 0..4 {
                body.push_str(&lines[i * 4 + off]);
                body.push('\n');
            }
        }
        let fp = dir.path().join(format!("part{p}.fq"));
        std::fs::write(&fp, body).unwrap();
        parts.push(fp);
    }
    let p0 = parts[0].to_string_lossy().to_string();
    let p1 = parts[1].to_string_lossy().to_string();
    let p2 = parts[2].to_string_lossy().to_string();

    let out_base = dir.path().join("base.rkdb");
    assert_ok!(&run_cli(&[
        "count",
        "-k",
        "21",
        "-C",
        "-i",
        &p0,
        "-i",
        &p1,
        "-i",
        &p2,
        "-o",
        out_base.to_str().unwrap(),
        "--format-version",
        "3",
    ]));
    let base_bytes = std::fs::read(&out_base).unwrap();

    // Comma list
    let out_comma = dir.path().join("comma.rkdb");
    let joined = format!("{p0},{p1},{p2}");
    assert_ok!(&run_cli(&[
        "count",
        "-k",
        "21",
        "-C",
        "-i",
        &joined,
        "-o",
        out_comma.to_str().unwrap(),
        "--format-version",
        "3",
    ]));
    assert_eq!(
        std::fs::read(&out_comma).unwrap(),
        base_bytes,
        "comma list v3 bytes differ"
    );

    // Permuted -i order
    let out_perm = dir.path().join("perm.rkdb");
    assert_ok!(&run_cli(&[
        "count",
        "-k",
        "21",
        "-C",
        "-i",
        &p2,
        "-i",
        &p0,
        "-i",
        &p1,
        "-o",
        out_perm.to_str().unwrap(),
        "--format-version",
        "3",
    ]));
    assert_eq!(
        std::fs::read(&out_perm).unwrap(),
        base_bytes,
        "permuted -i order v3 bytes differ"
    );

    // @list with comments, blank lines, and relative filenames resolved relative to list dir
    let sub = dir.path().join("listdir");
    std::fs::create_dir_all(&sub).unwrap();
    for (i, src) in parts.iter().enumerate() {
        std::fs::copy(src, sub.join(format!("p{i}.fq"))).unwrap();
    }
    let at_file = sub.join("inputs.txt");
    std::fs::write(
        &at_file,
        "# comment at top\n\np1.fq\n# another comment\np0.fq\np2.fq\n",
    )
    .unwrap();
    let at_arg = format!("@{}", at_file.display());
    let out_at = dir.path().join("at.rkdb");
    assert_ok!(&run_cli(&[
        "count",
        "-k",
        "21",
        "-C",
        "-i",
        &at_arg,
        "-o",
        out_at.to_str().unwrap(),
        "--format-version",
        "3",
    ]));
    assert_eq!(
        std::fs::read(&out_at).unwrap(),
        base_bytes,
        "@list v3 bytes differ"
    );

    // --file-list without -i
    let fl_file = sub.join("flag_list.txt");
    std::fs::write(&fl_file, "p0.fq\np2.fq\np1.fq\n").unwrap();
    let out_fl = dir.path().join("fl.rkdb");
    assert_ok!(&run_cli(&[
        "count",
        "-k",
        "21",
        "-C",
        "--file-list",
        fl_file.to_str().unwrap(),
        "-o",
        out_fl.to_str().unwrap(),
        "--format-version",
        "3",
    ]));
    assert_eq!(
        std::fs::read(&out_fl).unwrap(),
        base_bytes,
        "--file-list v3 bytes differ"
    );

    // Literal filename containing comma is NOT split when the literal file exists.
    let comma_named = dir.path().join("literal,comma.fq");
    std::fs::copy(&parts[0], &comma_named).unwrap();
    let out_lit = dir.path().join("lit.rkdb");
    assert_ok!(&run_cli(&[
        "count",
        "-k",
        "21",
        "-C",
        "-i",
        comma_named.to_str().unwrap(),
        "-o",
        out_lit.to_str().unwrap(),
        "--format-version",
        "3",
    ]));
    let expected_part0 = dir.path().join("expected_part0.rkdb");
    assert_ok!(&run_cli(&[
        "count",
        "-k",
        "21",
        "-C",
        "-i",
        &p0,
        "-o",
        expected_part0.to_str().unwrap(),
        "--format-version",
        "3",
    ]));
    assert_eq!(
        read_db_pairs_u64(&out_lit).unwrap(),
        read_db_pairs_u64(&expected_part0).unwrap()
    );
}

#[test]
fn histogram_and_fastq_stats_accept_zstd_lists_and_magic() {
    let dir = tempfile::tempdir().unwrap();
    let h_plain = dir.path().join("h_plain.tsv");
    let h_zst = dir.path().join("h_zst.tsv");
    let h_disg = dir.path().join("h_disg.tsv");
    let h_fl = dir.path().join("h_fl.tsv");

    assert_ok!(&run_cli(&[
        "histogram",
        "-i",
        fx("plain.fq").to_str().unwrap(),
        "-k",
        "21",
        "-o",
        h_plain.to_str().unwrap(),
    ]));
    assert_ok!(&run_cli(&[
        "histogram",
        "-i",
        fx("multi.zst").to_str().unwrap(),
        "-k",
        "21",
        "-o",
        h_zst.to_str().unwrap(),
    ]));
    assert_ok!(&run_cli(&[
        "histogram",
        "-i",
        fx("zst_disguised_as_fq.fq").to_str().unwrap(),
        "-k",
        "21",
        "-o",
        h_disg.to_str().unwrap(),
    ]));

    let fl = dir.path().join("fl.txt");
    std::fs::write(&fl, format!("# list\n{}\n", fx("skippable.zst").display())).unwrap();
    assert_ok!(&run_cli(&[
        "histogram",
        "--file-list",
        fl.to_str().unwrap(),
        "-k",
        "21",
        "-o",
        h_fl.to_str().unwrap(),
    ]));

    let expected = non_comment_kv_map(&std::fs::read_to_string(&h_plain).unwrap());
    for p in [&h_zst, &h_disg, &h_fl] {
        assert_eq!(
            non_comment_kv_map(&std::fs::read_to_string(p).unwrap()),
            expected,
            "histogram mismatch for {}",
            p.display()
        );
    }

    // fastq-stats JSON totals equivalence across zst and plain
    let fs_plain = dir.path().join("fs_plain.json");
    let fs_zst = dir.path().join("fs_zst.json");
    assert_ok!(&run_cli(&[
        "fastq-stats",
        "-i",
        fx("plain.fq").to_str().unwrap(),
        "-k",
        "21",
        "-o",
        fs_plain.to_str().unwrap(),
    ]));
    assert_ok!(&run_cli(&[
        "fastq-stats",
        "-i",
        fx("multi.zst").to_str().unwrap(),
        "-k",
        "21",
        "-o",
        fs_zst.to_str().unwrap(),
    ]));
    let v1: Value = serde_json::from_str(&std::fs::read_to_string(fs_plain).unwrap()).unwrap();
    let v2: Value = serde_json::from_str(&std::fs::read_to_string(fs_zst).unwrap()).unwrap();
    assert_eq!(
        v1["totals"], v2["totals"],
        "fastq-stats totals differ between zst and plain"
    );
}

#[test]
fn query_per_read_matches_independent_rust_brute_force() {
    let dir = tempfile::tempdir().unwrap();
    let k = 21usize;
    let host_db = dir.path().join("host.rkdb");
    let host_fq = dir.path().join("host.fq");
    let hs1 = "ACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTAC";
    let hs2 = "TTTTACGTACGTACGTACGTACGTACGTACGTACGTACGT";
    std::fs::write(
        &host_fq,
        format!(
            "@h1\n{hs1}\n+\n{}\n@h2\n{hs2}\n+\n{}\n",
            "I".repeat(hs1.len()),
            "I".repeat(hs2.len())
        ),
    )
    .unwrap();
    assert_ok!(&run_cli(&[
        "count",
        "-k",
        "21",
        "-C",
        "-i",
        host_fq.to_str().unwrap(),
        "-o",
        host_db.to_str().unwrap(),
        "--format-version",
        "3",
    ]));

    // Independent oracle: host DB key->count map read back via dump pairs, then per-read math.
    let host_pairs = read_db_pairs_u64(&host_db).unwrap();
    let mut host_map: HashMap<u128, u64> = HashMap::new();
    for (k_enc, c) in host_pairs {
        host_map.insert(k_enc, c);
    }

    let queries = [
        (
            "r_clean",
            "ACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTAC".to_string(),
        ),
        (
            "r_polluted_n",
            "TTTTTTTTTTNACGTACGTACGTACGTACGTACGTACGTACGTACGT".to_string(),
        ),
        ("r_short", "ACGTA".to_string()),
        ("r_all_n", "NNNNNNNNNNNNNNNNNNNNNNNNNN".to_string()),
    ];
    let qfq = dir.path().join("queries.fq");
    let mut qtext = String::new();
    for (id, seq) in &queries {
        qtext.push_str(&format!("@{id}\n{seq}\n+\n{}\n", "I".repeat(seq.len())));
    }
    std::fs::write(&qfq, &qtext).unwrap();

    // Build expected using canonical_kmer_u128 of encode_kmer_bytes_u128 on uppercase windows
    use rustkmer::kmer::canonical::canonical_kmer_u128;
    use rustkmer::kmer::encoding::encode_kmer_bytes_u128;
    let mut expected_rows = Vec::new();
    for (id, seq) in &queries {
        let mut tv = 0u64;
        let mut mw = 0u64;
        let mut sc = 0u128;
        let bytes = seq.as_bytes();
        if seq.len() >= k {
            for i in 0..=(seq.len() - k) {
                let w = &bytes[i..i + k];
                if w.iter().all(|b| matches!(b, b'A' | b'C' | b'G' | b'T')) {
                    let enc = encode_kmer_bytes_u128(w).unwrap();
                    let canon = canonical_kmer_u128(enc, k).unwrap();
                    let cnt = host_map.get(&canon).copied().unwrap_or(0);
                    tv += 1;
                    if cnt >= 1 {
                        mw += 1;
                    }
                    sc += u128::from(cnt);
                }
            }
        }
        let frac = if tv > 0 { mw as f64 / tv as f64 } else { 0.0 };
        let mean = if tv > 0 { sc as f64 / tv as f64 } else { 0.0 };
        expected_rows.push((id.to_string(), tv, mw, frac, mean));
    }

    // TSV mode
    let out_tsv = run_cli(&[
        "query",
        host_db.to_str().unwrap(),
        "--per-read",
        "-s",
        qfq.to_str().unwrap(),
        "-f",
        "tsv",
    ]);
    assert_ok!(&out_tsv, "query --per-read tsv");
    let tsv_text = String::from_utf8(out_tsv.stdout).unwrap();
    let tlines: Vec<&str> = tsv_text.lines().collect();
    assert_eq!(
        tlines[0],
        "read_id\ttotal_valid_windows\tmatched_windows\tmatched_fraction\tmean_count"
    );
    assert_eq!(tlines.len() - 1, expected_rows.len());
    for (line, (id, tv, mw, frac, mean)) in tlines[1..].iter().zip(expected_rows.iter()) {
        let p: Vec<&str> = line.split('\t').collect();
        assert_eq!(p[0], id.as_str());
        assert_eq!(p[1].parse::<u64>().unwrap(), *tv);
        assert_eq!(p[2].parse::<u64>().unwrap(), *mw);
        assert!((p[3].parse::<f64>().unwrap() - *frac).abs() < 1e-12);
        assert!((p[4].parse::<f64>().unwrap() - *mean).abs() < 1e-12);
    }

    // JSON mode
    let out_json = run_cli(&[
        "query",
        host_db.to_str().unwrap(),
        "--per-read",
        "-s",
        qfq.to_str().unwrap(),
        "-f",
        "json",
    ]);
    assert_ok!(&out_json, "query --per-read json");
    let jv: Value = serde_json::from_slice(&out_json.stdout).unwrap();
    assert_eq!(jv.as_array().unwrap().len(), expected_rows.len());

    // stdin -s - mode
    let out_stdin = run_cli_stdin(
        &[
            "query",
            host_db.to_str().unwrap(),
            "--per-read",
            "-s",
            "-",
            "-f",
            "tsv",
        ],
        qtext.as_bytes(),
    );
    assert_ok!(&out_stdin, "query --per-read stdin");
    assert_eq!(String::from_utf8(out_stdin.stdout).unwrap(), tsv_text);
}

#[test]
fn dump_format_fasta_matches_jellyfish_style_and_help_discloses_non_lossless() {
    let dir = tempfile::tempdir().unwrap();
    let rk = fx_dir().join("nonexistent.rkdb");
    assert!(!rk.exists());
    // Use an existing fixture DB produced via count
    let db = dir.path().join("db.rkdb");
    assert_ok!(&run_cli(&[
        "count",
        "-k",
        "21",
        "-C",
        "-i",
        fx("plain.fq").to_str().unwrap(),
        "-o",
        db.to_str().unwrap(),
        "--format-version",
        "3",
    ]));
    let src_map = pairs_map(&db);

    let out = run_cli(&["dump", db.to_str().unwrap(), "--format", "fasta"]);
    assert_ok!(&out, "dump --format fasta stdout");
    let text = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(lines.len(), src_map.len() * 2);
    let mut got = BTreeMap::new();
    for chunk in lines.chunks_exact(2) {
        assert!(chunk[0].starts_with('>'));
        let c: u64 = chunk[0][1..].parse().unwrap();
        got.insert(chunk[1].to_string(), c);
    }
    assert_eq!(got, src_map);

    let out_file = dir.path().join("out.fa");
    assert_ok!(&run_cli(&[
        "dump",
        db.to_str().unwrap(),
        "--format",
        "fasta",
        "-o",
        out_file.to_str().unwrap(),
    ]));
    assert_eq!(std::fs::read_to_string(&out_file).unwrap(), text);

    let help = run_cli(&["dump", "--help"]);
    assert_ok!(&help, "dump --help");
    let htxt = String::from_utf8(help.stdout).unwrap().to_lowercase();
    assert!(
        htxt.contains("not lossless") || htxt.contains("non-lossless"),
        "dump help must disclose non-lossless FASTA export: {htxt}"
    );
}

#[test]
fn corrupt_zstd_inputs_fail_nonzero_without_partial_outputs() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["truncated.zst", "trailing_garbage.zst"] {
        let bad = fx(name);
        for (tag, extra) in [
            ("mem", Vec::<&str>::new()),
            ("bucket", vec!["--engine", "bucket", "--memory", "64MiB"]),
        ] {
            let out_db = dir.path().join(format!("{name}_{tag}.rkdb"));
            let s_out = out_db.to_str().unwrap();
            let s_in = bad.to_str().unwrap();
            let mut args = vec![
                "count",
                "-k",
                "21",
                "-i",
                s_in,
                "-o",
                s_out,
                "--format-version",
                "3",
            ];
            args.extend(extra);
            let out = run_cli(&args);
            assert!(
                !out.status.success(),
                "corrupt zst {name} ({tag}) must fail non-zero"
            );
            assert!(
                !out_db.exists(),
                "corrupt zst must not leave partial DB {}",
                out_db.display()
            );
        }
        // Also plain renamed corrupt zst disguised with .fq extension must not be treated as plain!
        let disg = dir.path().join(format!("disg_{name}.fq"));
        std::fs::copy(&bad, &disg).unwrap();
        let out_disg = dir.path().join(format!("disg_out_{name}.rkdb"));
        let od = run_cli(&[
            "count",
            "-k",
            "21",
            "-i",
            disg.to_str().unwrap(),
            "-o",
            out_disg.to_str().unwrap(),
            "--format-version",
            "3",
        ]);
        assert!(
            !od.status.success(),
            "disguised corrupt zst .fq must fail via magic sniff, not plain scan"
        );
        assert!(!out_disg.exists());

        // histogram and fastq-stats fail non-zero too
        let oh = run_cli(&[
            "histogram",
            "-i",
            bad.to_str().unwrap(),
            "-k",
            "21",
            "-o",
            dir.path().join("x.tsv").to_str().unwrap(),
        ]);
        assert!(!oh.status.success(), "histogram -i corrupt zst must fail");
        let of = run_cli(&[
            "fastq-stats",
            "-i",
            bad.to_str().unwrap(),
            "-k",
            "21",
            "-o",
            dir.path().join(format!("{name}_fs.json")).to_str().unwrap(),
        ]);
        assert!(!of.status.success(), "fastq-stats -i corrupt zst must fail");
    }
}
