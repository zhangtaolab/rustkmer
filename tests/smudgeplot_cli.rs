use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use rustkmer::database::format::RKDatabase;
use rustkmer::kmer::encoding::encode_kmer_u128;
use rustkmer::smudgeplot::{hetmer_histogram_from_rkdb, PairSearchConfig};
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
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/smudgeplot/fmlo.smu")
}

fn smu_arguments(input: &Path, output: &Path) -> Vec<String> {
    vec![
        "smudgeplot".to_owned(),
        "--smu".to_owned(),
        input.display().to_string(),
        "--output-dir".to_owned(),
        output.display().to_string(),
        "--min-coverage".to_owned(),
        "6".to_owned(),
        "--max-coverage".to_owned(),
        "400".to_owned(),
        "--noise-filter".to_owned(),
        "1000".to_owned(),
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
    assert_eq!(root_count, 1);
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
fn smudgeplot_help_required_inputs_and_invalid_values_fail_cleanly() {
    let help = run(&strings(&["smudgeplot", "--help"]));
    assert!(help.status.success());
    let help = String::from_utf8_lossy(&help.stdout);
    for option in [
        "--database",
        "--smu",
        "--output-dir",
        "--lower-count",
        "--max-pair-coverage",
        "--canonical-pairs",
        "--legacy-exclude-minor-500",
        "--lambda",
        "--min-coverage",
        "--max-coverage",
        "--distance",
        "--noise-filter",
        "--no-mask-errors",
    ] {
        assert!(help.contains(option), "missing {option} in help");
    }
    assert!(!run(&strings(&["smudgeplot"])).status.success());
    assert!(!run(&strings(&[
        "smudgeplot",
        "--database",
        "a.rkdb",
        "--smu",
        "b.smu",
        "-o",
        "out",
    ]))
    .status
    .success());

    let temporary = tempfile::tempdir().unwrap();
    let input = temporary.path().join("input.smu");
    fs::write(&input, "20\t20\t2000\n").unwrap();
    for (index, extra) in [
        vec!["--lambda", "0"],
        vec!["--lambda", "NaN"],
        vec!["--min-coverage", "0"],
        vec!["--min-coverage", "10", "--max-coverage", "9"],
        vec!["--noise-filter", "0"],
        vec!["--max-pair-coverage", "1"],
        vec!["--lower-count", "0"],
    ]
    .into_iter()
    .enumerate()
    {
        let output = temporary.path().join(format!("invalid-{index}"));
        let mut arguments = smu_arguments(&input, &output);
        for pair in extra.chunks(2) {
            if let Some(position) = arguments.iter().position(|value| value == pair[0]) {
                arguments[position + 1] = pair[1].to_owned();
            } else {
                arguments.extend(strings(pair));
            }
        }
        let result = run(&arguments);
        assert!(!result.status.success(), "unexpected success for {extra:?}");
        assert!(!output.exists());
    }
}

#[test]
fn two_column_pair_list_is_not_accepted_as_smu() {
    let temporary = tempfile::tempdir().unwrap();
    let input = temporary.path().join("pairs.tsv");
    let output = temporary.path().join("out");
    fs::write(&input, "20\t30\n").unwrap();
    let result = run(&smu_arguments(&input, &output));
    assert!(!result.status.success());
    assert!(stderr(&result).contains("three"));
    assert!(!output.exists());
}

#[test]
fn real_smudgeplot_cli_outputs_match_current_sorted_workflow_and_are_deterministic() {
    let temporary = tempfile::tempdir().unwrap();
    let first = temporary.path().join("first");
    let second = temporary.path().join("second");
    for output in [&first, &second] {
        let result = run(&smu_arguments(&fixture(), output));
        assert!(result.status.success(), "{}", stderr(&result));
    }
    let report: Value =
        serde_json::from_str(&fs::read_to_string(first.join("report.json")).unwrap()).unwrap();
    assert_eq!(report["schema_version"], "1.0");
    assert_eq!(report["input"]["sha256"].as_str().unwrap().len(), 64);
    assert!((report["lambda"].as_f64().unwrap() - 186.29).abs() < 1e-9);
    assert_eq!(report["lambda_source"], "automatic");
    assert_eq!(report["dominant_copy_number"], 3);
    assert_eq!(
        report["dominant_copy_number_interpretation"],
        "descriptive, not evolutionary ploidy"
    );
    let stages = report["lambda_inference"]["stages"].as_array().unwrap();
    assert_eq!(stages.len(), 3);
    for (stage, (start, stop)) in
        stages
            .iter()
            .zip([(6.05, 400.05), (184.15, 187.95), (186.16, 186.54)])
    {
        assert!((stage["start"].as_f64().unwrap() - start).abs() < 1e-9);
        assert!((stage["stop"].as_f64().unwrap() - stop).abs() < 1e-9);
    }
    assert_eq!(stages[0]["best_lambda"].as_f64().unwrap(), 186.05);
    assert_eq!(stages[1]["best_lambda"].as_f64().unwrap(), 186.35);
    // Stage windows are centered on raw float stage best lambdas (never `.trunc()`).
    assert!((stages[1]["start"].as_f64().unwrap() - (186.05 - 1.9)).abs() < 1e-12);
    assert!((stages[2]["start"].as_f64().unwrap() - (186.35 - 0.19)).abs() < 1e-12);
    // Returned lambda must be an evaluated global minimum of centrality.tsv.
    let centrality_tsv = fs::read_to_string(first.join("centrality.tsv")).unwrap();
    let parsed: Vec<(f64, f64)> = centrality_tsv
        .lines()
        .skip(1)
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let p: Vec<&str> = l.split('\t').collect();
            (p[1].parse().unwrap(), p[2].parse().unwrap())
        })
        .collect();
    let min_c = parsed.iter().map(|(_, c)| *c).fold(f64::INFINITY, f64::min);
    let returned_l = report["lambda"].as_f64().unwrap();
    let ret_c = parsed
        .iter()
        .find(|(l, _)| (l - returned_l).abs() < 1e-9)
        .map(|(_, c)| *c)
        .expect("returned lambda present in centrality.tsv");
    assert_eq!(ret_c, min_c);
    let aab = report["fishnet_summary"]["structures"]
        .as_array()
        .unwrap()
        .iter()
        .find(|structure| structure["structure"] == "AAB")
        .expect("AAB fishnet structure");
    assert!((aab["fraction"].as_f64().unwrap() - 0.512).abs() <= 0.001);
    assert_eq!(report["extraction"]["normalized_smu_cells"], 989);
    assert_eq!(report["extraction"]["pair_frequency_total"], 1000);
    assert_eq!(report["centrality"]["status"], "completed");

    assert_eq!(
        fs::read_to_string(first.join("pairs.smu"))
            .unwrap()
            .lines()
            .count(),
        989
    );
    let peaks = fs::read_to_string(first.join("peaks.sma")).unwrap();
    assert_eq!(peaks.lines().next(), Some("covB\tcovA\tfreq\tsmudge"));
    assert_eq!(peaks.lines().count(), 990);
    assert!(peaks.contains("\tAAB\n"));
    let local = fs::read_to_string(first.join("local_peaks.tsv")).unwrap();
    assert_eq!(
        local.lines().next(),
        Some("covB\tcovA\tfreq\tlocal_peak_id\tlocal_structure")
    );
    assert_eq!(local.lines().count(), 990);
    let smudge_report = fs::read_to_string(first.join("smudge_report.tsv")).unwrap();
    assert_eq!(
        smudge_report.lines().next(),
        Some("structure\tsize\tfraction\tmode_covB\tmode_covA\tcentrality")
    );
    assert!(smudge_report.lines().any(|line| line.starts_with("AAB\t")));

    let centrality = fs::read_to_string(first.join("centrality.tsv")).unwrap();
    assert_eq!(
        centrality.lines().next(),
        Some("stage\tlambda\tcentrality\tis_half_lambda")
    );
    let expected_points: usize = stages
        .iter()
        .map(|stage| stage["evaluated_points"].as_u64().unwrap() as usize)
        .sum();
    assert_eq!(centrality.lines().count() - 1, expected_points);
    assert_eq!(
        centrality
            .lines()
            .filter(|line| line.ends_with("\ttrue"))
            .count(),
        1
    );
    for plot in [
        "centrality.svg",
        "smudgeplot.svg",
        "smudgeplot.log10.svg",
        "smudgeplot.points.svg",
    ] {
        assert_xml_well_formed(&fs::read_to_string(first.join(plot)).unwrap());
    }
    let heatmap = fs::read_to_string(first.join("smudgeplot.svg")).unwrap();
    for feature in [
        "id=\"heatmap-cells\" data-frequency-scale=\"linear\" data-grid=\"40x40\"",
        "id=\"top-histogram\"",
        "id=\"right-histogram\"",
        "id=\"colour-legend\"",
        "id=\"structure-fractions\"",
        "#440154",
        "#fde725",
        "#b22222",
        "Normalized minor kmer coverage: B / (A + B)",
    ] {
        assert!(heatmap.contains(feature), "heatmap lacks {feature}");
    }
    let log_heatmap = fs::read_to_string(first.join("smudgeplot.log10.svg")).unwrap();
    assert!(log_heatmap.contains("data-frequency-scale=\"log10\""));
    assert!(log_heatmap.contains("log kmer pairs"));
    assert!(fs::read_to_string(first.join("smudgeplot.points.svg"))
        .unwrap()
        .contains("Radius = 2 + 8*sqrt(freq/max_freq)"));

    let summary = fs::read_to_string(first.join("summary.txt")).unwrap();
    for language in [
        "descriptive, not evolutionary ploidy",
        "duplication/paralogs",
        "homolog divergence",
    ] {
        assert!(
            summary.contains(language),
            "summary lacks warning {language}"
        );
    }
    assert_eq!(normalized_files(&first), normalized_files(&second));
}

#[test]
fn fixed_lambda_omits_centrality_without_implying_a_search() {
    let temporary = tempfile::tempdir().unwrap();
    let output = temporary.path().join("out");
    let mut arguments = smu_arguments(&fixture(), &output);
    arguments.extend(strings(&["--lambda", "186.01"]));
    let result = run(&arguments);
    assert!(result.status.success(), "{}", stderr(&result));
    assert!(!output.join("centrality.tsv").exists());
    assert!(!output.join("centrality.svg").exists());
    let report: Value =
        serde_json::from_str(&fs::read_to_string(output.join("report.json")).unwrap()).unwrap();
    assert_eq!(report["lambda_source"], "supplied");
    assert_eq!(report["centrality"]["status"], "not_run_fixed_lambda");
    assert!(report["lambda_inference"].is_null());
    assert!(fs::read_to_string(output.join("summary.txt"))
        .unwrap()
        .contains("no automatic search is implied"));
}

#[test]
fn direct_rkdb_path_matches_library_pair_extraction() {
    let temporary = tempfile::tempdir().unwrap();
    let records = vec![
        (encode_kmer_u128("AACGA").unwrap(), 20),
        (encode_kmer_u128("CACGA").unwrap(), 30),
    ];
    let database = RKDatabase::from_kmer_pairs(records, 5, true, true).unwrap();
    let database_path = temporary.path().join("pairs.rkdb");
    database.to_file_path(&database_path).unwrap();
    let output = temporary.path().join("out");
    let arguments = strings(&[
        "smudgeplot",
        "--database",
        &database_path.display().to_string(),
        "-L",
        "10",
        "--lambda",
        "20",
        "-o",
        &output.display().to_string(),
    ]);
    let result = run(&arguments);
    assert!(result.status.success(), "{}", stderr(&result));
    let config = PairSearchConfig {
        min_count: 10,
        ..PairSearchConfig::default()
    };
    let expected = hetmer_histogram_from_rkdb(&database, &config).unwrap();
    let mut bytes = Vec::new();
    expected.write_to(&mut bytes).unwrap();
    assert_eq!(
        fs::read_to_string(output.join("pairs.smu")).unwrap(),
        String::from_utf8(bytes).unwrap()
    );
    let report: Value =
        serde_json::from_str(&fs::read_to_string(output.join("report.json")).unwrap()).unwrap();
    assert_eq!(report["input"]["kind"], "rkdb");
    assert_eq!(report["input"]["database_kmer_size"], 5);
    assert_eq!(report["options"]["pair_search"]["lower_count"], 10);
}

#[test]
fn database_requires_explicit_lower_count_before_reading() {
    let temporary = tempfile::tempdir().unwrap();
    let database_path = temporary.path().join("missing.rkdb");
    let output = temporary.path().join("out");
    let arguments = strings(&[
        "smudgeplot",
        "--database",
        &database_path.display().to_string(),
        "-o",
        &output.display().to_string(),
    ]);
    let result = run(&arguments);
    assert!(!result.status.success());
    assert!(!output.exists());
}
