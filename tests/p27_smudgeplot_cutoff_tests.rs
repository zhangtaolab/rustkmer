use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;

fn run(arguments: &[String]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rustkmer"))
        .args(arguments)
        .output()
        .expect("run rustkmer")
}

fn strings(arguments: &[&str]) -> Vec<String> {
    arguments.iter().map(|value| (*value).to_owned()).collect()
}

#[test]
fn cutoff_l_default_and_json_contract() {
    let temp = tempfile::tempdir().unwrap();
    let hist = temp.path().join("hist.tsv");
    let mut content = String::from("# coverage\tfrequency\nheader\trow\n\n");
    for cov in 1..=19u32 {
        content.push_str(&format!("{cov}\t{}\n", 120 - cov * 5));
    }
    content.push_str("20\t5\n21\t30\n22\t40\n20\t0\n");
    fs::write(&hist, content).unwrap();
    let h = hist.display().to_string();

    let explicit = run(&strings(&["smudgeplot-cutoff", &h, "L"]));
    assert!(
        explicit.status.success(),
        "{}",
        String::from_utf8_lossy(&explicit.stderr)
    );
    assert_eq!(explicit.stdout, b"25\n");
    assert!(explicit.stderr.is_empty());

    let default = run(&strings(&["smudgeplot-cutoff", &h]));
    assert!(default.status.success());
    assert_eq!(default.stdout, explicit.stdout);

    let json = run(&strings(&[
        "smudgeplot-cutoff",
        &h,
        "l",
        "--format",
        "json",
    ]));
    assert!(json.status.success());
    let value: Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(value["boundary"], "L");
    assert_eq!(value["threshold"], 25);
    assert_eq!(value["lower_count"], 25);
    assert_eq!(value["local_minimum_coverage"], 20);
    assert_eq!(value["input_sha256"].as_str().unwrap().len(), 64);
}

#[test]
fn cutoff_u_and_error_exit_codes() {
    let temp = tempfile::tempdir().unwrap();
    let hist = temp.path().join("hist.tsv");
    let content = String::from("1\t9980\n20\t15\n50\t5\n");
    fs::write(&hist, content).unwrap();
    let u = run(&strings(&[
        "smudgeplot-cutoff",
        &hist.display().to_string(),
        "u",
    ]));
    assert!(u.status.success());
    assert!(String::from_utf8_lossy(&u.stderr).contains("We discourage using"));
    assert_eq!(u.stdout, b"20\n");

    let missing = run(&strings(&[
        "smudgeplot-cutoff",
        &temp.path().join("nope.tsv").display().to_string(),
    ]));
    assert_eq!(missing.status.code(), Some(4));

    let empty = temp.path().join("empty.tsv");
    fs::write(&empty, "# only comments\nnot numeric\n").unwrap();
    let empty_out = run(&strings(&[
        "smudgeplot-cutoff",
        &empty.display().to_string(),
    ]));
    assert_eq!(empty_out.status.code(), Some(4));

    let sparse_huge = temp.path().join("huge.tsv");
    fs::write(&sparse_huge, "60000000\t1\n").unwrap();
    assert_eq!(
        run(&strings(&[
            "smudgeplot-cutoff",
            &sparse_huge.display().to_string(),
        ]))
        .status
        .code(),
        Some(4)
    );

    let bad_boundary = run(&strings(&[
        "smudgeplot-cutoff",
        &hist.display().to_string(),
        "X",
    ]));
    assert_eq!(bad_boundary.status.code(), Some(2));
}

fn synthetic_reads() -> String {
    // Build isolated Hamming-1 k-mer pairs (clean degree-1 pair graph) plus
    // singleton k-mers whose multiplicity histogram has a valley at coverage 8
    // (ys[7]=40, ys[8]=5, ys[9]=20 -> L = max(10, round(10)) = 10).
    const K: usize = 21;
    fn hamming(a: &str, b: &str) -> usize {
        a.bytes().zip(b.bytes()).filter(|(x, y)| x != y).count()
    }
    fn next_random(state: &mut u64) -> u64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state
    }
    fn random_kmer(state: &mut u64) -> String {
        (0..K)
            .map(|_| b"ACGT"[(next_random(state) & 3) as usize] as char)
            .collect()
    }
    let mut state = 0x1234_5678_9abc_def0u64;
    let mut chosen: Vec<String> = Vec::new();
    let mut pairs: Vec<(String, String)> = Vec::new();
    while pairs.len() < 80 {
        let s = random_kmer(&mut state);
        let pos = (next_random(&mut state) as usize) % K;
        let replacement = match s.as_bytes()[pos] {
            b'A' => 'C',
            b'C' => 'G',
            b'G' => 'T',
            _ => 'A',
        };
        let mut t = s.clone();
        t.replace_range(pos..pos + 1, &replacement.to_string());
        if chosen
            .iter()
            .any(|x| hamming(&s, x) <= 2 || hamming(&t, x) <= 2)
        {
            continue;
        }
        chosen.push(s.clone());
        chosen.push(t.clone());
        pairs.push((s, t));
    }
    let mut singles: Vec<String> = Vec::new();
    while singles.len() < 125 {
        let s = random_kmer(&mut state);
        if chosen
            .iter()
            .chain(singles.iter())
            .any(|x| hamming(&s, x) <= 2)
        {
            continue;
        }
        singles.push(s);
    }
    let mut seq_counts: Vec<(String, usize)> = Vec::new();
    for (i, s) in singles.into_iter().enumerate() {
        let count = match i {
            0..=59 => 6,
            60..=99 => 7,
            100..=104 => 8,
            _ => 9,
        };
        seq_counts.push((s, count));
    }
    for (i, (s, t)) in pairs.into_iter().enumerate() {
        let count = if i % 2 == 0 { 12 } else { 13 };
        seq_counts.push((s, count));
        seq_counts.push((t, count));
    }
    let mut fastq = String::new();
    let mut id = 0;
    for (seq, count) in seq_counts {
        for _ in 0..count {
            fastq.push_str(&format!("@r{id}\n{seq}\n+\n{}\n", "I".repeat(K)));
            id += 1;
        }
    }
    fastq
}

#[test]
fn smudgeplot_auto_lower_count_v2_v3_and_ploidy_summary() {
    let temp = tempfile::tempdir().unwrap();
    let reads = temp.path().join("reads.fq");
    fs::write(&reads, synthetic_reads()).unwrap();

    for (version, extra) in [(2u32, vec!["--format-version", "2"]), (3, vec![])] {
        let db = temp.path().join(format!("db{version}.rkdb"));
        let mut count_args = strings(&[
            "count",
            "-k",
            "21",
            "-i",
            &reads.display().to_string(),
            "-o",
            &db.display().to_string(),
        ]);
        count_args.extend(strings(&extra));
        let counted = run(&count_args);
        assert!(
            counted.status.success(),
            "{}",
            String::from_utf8_lossy(&counted.stderr)
        );

        let auto_out = temp.path().join(format!("out_auto_{version}"));
        let auto = run(&strings(&[
            "smudgeplot",
            "--database",
            &db.display().to_string(),
            "-o",
            &auto_out.display().to_string(),
            "--auto-lower-count",
            "--lambda",
            "20",
        ]));
        assert!(
            auto.status.success(),
            "v{version}: {}",
            String::from_utf8_lossy(&auto.stderr)
        );
        assert!(
            String::from_utf8_lossy(&auto.stderr).contains("info: auto-estimated lower_count L=")
        );
        let report: Value =
            serde_json::from_str(&fs::read_to_string(auto_out.join("report.json")).unwrap())
                .unwrap();
        assert!(
            report["options"]["pair_search"]["lower_count"]
                .as_u64()
                .unwrap()
                >= 10
        );
        let ploidy = &report["ploidy_model_summary"];
        assert_eq!(ploidy["models"].as_array().unwrap().len(), 3);
        assert!(matches!(
            ploidy["top_model_label"].as_str().unwrap(),
            "2n" | "3n" | "4n"
        ));
        let summary_txt = fs::read_to_string(auto_out.join("summary.txt")).unwrap();
        assert!(summary_txt.contains("Ploidy-model structure weight summary"));
        assert!(summary_txt.contains("descriptive, not evolutionary ploidy"));

        let explicit_out = temp.path().join(format!("out_explicit_{version}"));
        let explicit = run(&strings(&[
            "smudgeplot",
            "--database",
            &db.display().to_string(),
            "-o",
            &explicit_out.display().to_string(),
            "-L",
            "10",
            "--lambda",
            "20",
        ]));
        assert!(
            explicit.status.success(),
            "v{version} explicit: {}",
            String::from_utf8_lossy(&explicit.stderr)
        );
        let explicit_report: Value =
            serde_json::from_str(&fs::read_to_string(explicit_out.join("report.json")).unwrap())
                .unwrap();
        assert_eq!(explicit_report["options"]["pair_search"]["lower_count"], 10);
        assert_eq!(
            explicit_report["ploidy_model_summary"]["models"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
    }
}

#[test]
fn auto_lower_count_missing_database_does_not_create_output() {
    let temp = tempfile::tempdir().unwrap();
    let out = temp.path().join("out_missing");
    let result = run(&strings(&[
        "smudgeplot",
        "--database",
        &temp.path().join("missing.rkdb").display().to_string(),
        "--auto-lower-count",
        "-o",
        &out.display().to_string(),
    ]));
    assert!(!result.status.success());
    assert!(!Path::new(&out).exists());
}
