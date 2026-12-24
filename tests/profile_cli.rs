use std::fs;
use std::path::{Path, PathBuf};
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

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/profile/ara_F1_21.hist")
}

fn profile_arguments(input: &Path, output: &Path) -> Vec<String> {
    vec![
        "profile".to_owned(),
        "--input".to_owned(),
        input.display().to_string(),
        "--output-dir".to_owned(),
        output.display().to_string(),
        "--ploidy".to_owned(),
        "2".to_owned(),
        "--kmer-length".to_owned(),
        "21".to_owned(),
        "--lambda".to_owned(),
        "22".to_owned(),
        "--topology".to_owned(),
        "0".to_owned(),
    ]
}

fn assert_xml_well_formed(document: &str) {
    let mut stack = Vec::new();
    let mut root_count = 0;
    let mut remainder = document;
    while let Some(start) = remainder.find('<') {
        let end = remainder[start..]
            .find('>')
            .map(|offset| start + offset)
            .expect("unterminated XML tag");
        let tag = &remainder[start + 1..end];
        remainder = &remainder[end + 1..];
        if tag.starts_with('?') || tag.starts_with('!') {
            continue;
        }
        if let Some(closing) = tag.strip_prefix('/') {
            let name = closing.split_whitespace().next().unwrap();
            assert_eq!(stack.pop(), Some(name), "mismatched closing tag {name}");
        } else if !tag.ends_with('/') {
            let name = tag.split_whitespace().next().unwrap();
            if stack.is_empty() {
                root_count += 1;
            }
            stack.push(name);
        }
    }
    assert!(stack.is_empty(), "unclosed XML tags: {stack:?}");
    assert_eq!(root_count, 1, "document must have exactly one root element");
    assert!(document.contains("<svg xmlns=\"http://www.w3.org/2000/svg\""));
}

fn normalized_files(directory: &Path) -> Vec<(String, String)> {
    let mut names: Vec<_> = fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    let raw_directory = directory.display().to_string();
    // JSON strings escape Windows path separators (\ -> \\); replace the
    // escaped form first so raw replacement cannot match half a separator.
    let escaped_directory = raw_directory.replace('\\', "\\\\");
    names
        .into_iter()
        .map(|name| {
            let content = fs::read_to_string(directory.join(&name)).unwrap();
            (
                name,
                content
                    .replace(&escaped_directory, "<OUTPUT>")
                    .replace(&raw_directory, "<OUTPUT>"),
            )
        })
        .collect()
}

#[test]
fn profile_help_and_argument_validation_are_useful() {
    let help = run(&strings(&["profile", "--help"]));
    assert!(help.status.success());
    let help = String::from_utf8_lossy(&help.stdout);
    for option in [
        "--input",
        "--output-dir",
        "--kmer-length",
        "--ploidy",
        "--topology",
        "--lambda",
        "--bias",
        "--repetitiveness",
        "--transform-exp",
        "--max-kmercov",
        "--rounds",
        "--start-shift",
    ] {
        assert!(help.contains(option), "missing {option} in help");
    }

    let missing = run(&strings(&["profile"]));
    assert!(!missing.status.success());

    let temporary = tempfile::tempdir().unwrap();
    let input = temporary.path().join("tiny.hist");
    fs::write(&input, "1 10\n2 20\n3 10\n").unwrap();
    for (index, extra) in [
        vec!["--ploidy", "0"],
        vec!["--ploidy", "7"],
        vec!["--kmer-length", "0"],
        vec!["--kmer-length", "65"],
        vec!["--topology", "-2"],
        vec!["--topology", "2"],
        vec!["--lambda", "0"],
        vec!["--lambda", "NaN"],
        vec!["--bias", "-1"],
        vec!["--repetitiveness", "1.1"],
        vec!["--transform-exp", "-1"],
        vec!["--max-kmercov", "0"],
        vec!["--rounds", "0"],
        vec!["--start-shift", "0"],
    ]
    .into_iter()
    .enumerate()
    {
        let output = temporary.path().join(format!("invalid-{index}"));
        let mut arguments = profile_arguments(&input, &output);
        for pair in extra.chunks(2) {
            if let Some(position) = arguments.iter().position(|value| value == pair[0]) {
                arguments[position + 1] = pair[1].to_owned();
            } else {
                arguments.extend(strings(pair));
            }
        }
        let result = run(&arguments);
        assert!(!result.status.success(), "unexpected success for {extra:?}");
        assert!(
            !output.exists(),
            "invalid options created output for {extra:?}"
        );
        assert!(!stderr(&result).is_empty());
    }
}

#[test]
fn malformed_profile_input_fails_without_output() {
    let temporary = tempfile::tempdir().unwrap();
    let input = temporary.path().join("bad.hist");
    let output = temporary.path().join("out");
    fs::write(&input, "1 10 30\n").unwrap();
    let result = run(&profile_arguments(&input, &output));
    assert!(!result.status.success());
    assert!(stderr(&result).contains("exactly two columns"));
    assert!(!output.exists());
}

#[test]
fn arabidopsis_profile_cli_outputs_are_auditable_xml_and_deterministic() {
    let temporary = tempfile::tempdir().unwrap();
    let first = temporary.path().join("first");
    let second = temporary.path().join("second");
    for output in [&first, &second] {
        let result = run(&profile_arguments(&fixture(), output));
        assert!(result.status.success(), "{}", stderr(&result));
    }

    let report: Value =
        serde_json::from_str(&fs::read_to_string(first.join("report.json")).unwrap()).unwrap();
    assert_eq!(report["schema_version"], "1.0");
    assert_eq!(report["rustkmer_version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(report["input"]["sha256"].as_str().unwrap().len(), 64);
    assert_eq!(report["options"]["ploidy"], 2);
    assert_eq!(report["options"]["kmer_length"], 21);
    assert_eq!(report["options"]["transform_exp"], 1.0);
    assert_eq!(report["selected"]["converged"], true);
    let lambda = report["selected"]["lambda"].as_f64().unwrap();
    assert!((21.5..=23.0).contains(&lambda), "lambda={lambda}");
    let heterozygosity = report["estimates"]["heterozygosity"]["estimate"]
        .as_f64()
        .unwrap();
    assert!((0.009..=0.012).contains(&heterozygosity));
    let length = report["estimates"]["genome_haploid_length"]["estimate"]
        .as_f64()
        .unwrap();
    assert!(
        (145_000_000.0..=160_000_000.0).contains(&length),
        "length={length}"
    );
    let error_rate = report["estimates"]["read_error_rate"].as_f64().unwrap();
    assert!(
        (0.0025..=0.0045).contains(&error_rate),
        "error={error_rate}"
    );
    let fit = report["model_scores"]["all"]["l1_fit"].as_f64().unwrap();
    assert!((0.0..=1.0).contains(&fit));
    assert!(report["candidate_count"].as_u64().unwrap() >= 4);
    assert_eq!(report["input"]["histogram_bins"], 24_742);

    let summary = fs::read_to_string(first.join("summary.txt")).unwrap();
    for text in [
        "Genome Haploid Length",
        "Genome Unique Length",
        "Genome Repeat Length",
        "Heterozygosity",
        "Homozygosity",
        "Repetitiveness",
        "Read Duplication / Bias",
        "Read Error Rate",
        "Model Fit",
        "selected round",
        "selected peak",
        "Warnings",
        "estimate +/- 2SE",
    ] {
        assert!(summary.contains(text), "summary lacks {text}");
    }

    let model = fs::read_to_string(first.join("model.tsv")).unwrap();
    let mut lines = model.lines();
    assert_eq!(
        lines.next(),
        Some("coverage\tobserved\tfull_model\tunique_model\trepeat_model\terror_residual")
    );
    let rows: Vec<_> = lines.collect();
    assert_eq!(rows.len(), 24_742);
    assert!(rows.iter().any(|line| {
        line.split_whitespace()
            .nth(5)
            .and_then(|value| value.parse::<f64>().ok())
            .is_some_and(|value| value < 0.0)
    }));
    for row in rows {
        assert_eq!(row.split_whitespace().count(), 6);
        let repeat = row
            .split_whitespace()
            .nth(4)
            .unwrap()
            .parse::<f64>()
            .unwrap();
        assert!(repeat >= 0.0);
    }

    let candidates: Value =
        serde_json::from_str(&fs::read_to_string(first.join("candidates.json")).unwrap()).unwrap();
    let candidates = candidates["candidates"].as_array().unwrap();
    assert_eq!(
        candidates.len(),
        report["candidate_count"].as_u64().unwrap() as usize
    );
    assert_eq!(
        candidates
            .iter()
            .filter(|candidate| candidate["selected"] == true)
            .count(),
        1
    );
    for candidate in candidates {
        for field in [
            "round",
            "topology",
            "peak",
            "converged",
            "fitting_rss",
            "post_error_rss",
            "score",
            "lambda",
            "heterozygosity",
            "reason",
        ] {
            assert!(candidate.get(field).is_some(), "candidate lacks {field}");
        }
    }
    assert!(fs::read_to_string(first.join("progress.txt"))
        .unwrap()
        .contains("done"));
    for plot in ["plot.svg", "plot.log.svg"] {
        assert_xml_well_formed(&fs::read_to_string(first.join(plot)).unwrap());
    }
    assert!(fs::read_to_string(first.join("plot.log.svg"))
        .unwrap()
        .contains("log10(max(frequency, 1))"));

    assert_eq!(normalized_files(&first), normalized_files(&second));
}
