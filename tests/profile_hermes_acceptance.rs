use rustkmer::profile::{fit_histogram, FitOptions, Histogram, Model, ModelSpec};
use serde_json::Value;

fn close(actual: f64, expected: f64, label: &str) {
    let tolerance = 1e-10 * (1.0 + expected.abs());
    assert!(
        (actual - expected).abs() <= tolerance,
        "{label}: actual={actual:.17e}, expected={expected:.17e}, tolerance={tolerance:.3e}"
    );
}

#[test]
fn independent_oracle_coefficients_match_for_p1_through_p6() {
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/profile/genomescope_oracle.json")).unwrap();
    let cases = fixture["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 6);
    for case in cases {
        let ploidy = case["ploidy"].as_u64().unwrap() as usize;
        let k = case["k"].as_u64().unwrap() as u32;
        let d = case["repetitiveness"].as_f64().unwrap();
        let rates: Vec<f64> = case["rates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_f64().unwrap())
            .collect();
        let model = Model::new(ModelSpec {
            ploidy,
            kmer_length: k,
            topology: 0,
        })
        .unwrap();
        let actual = model.coefficients(d, &rates[1..]).unwrap();
        for (field, values) in [
            ("nucleotide_rates", &actual.nucleotide_rates),
            ("kmer_rates", &actual.kmer_rates),
        ] {
            let expected = case[if field == "nucleotide_rates" {
                "rates"
            } else {
                "s"
            }]
            .as_array()
            .unwrap();
            assert_eq!(values.len(), expected.len());
            for (index, (&actual, expected)) in values.iter().zip(expected).enumerate() {
                close(
                    actual,
                    expected.as_f64().unwrap(),
                    &format!("p={ploidy} {field}[{index}]"),
                );
            }
        }
        for (field, values) in [
            ("alpha", &actual.alpha),
            ("alpha_unique", &actual.unique_alpha),
        ] {
            let expected = case[field].as_array().unwrap();
            assert_eq!(values.len(), expected.len() + 1);
            close(values[0], 0.0, &format!("p={ploidy} {field}[0]"));
            for (index, (&actual, expected)) in values[1..].iter().zip(expected).enumerate() {
                close(
                    actual,
                    expected.as_f64().unwrap(),
                    &format!("p={ploidy} {field}[{}]", index + 1),
                );
            }
        }
    }
}

#[test]
fn arabidopsis_f1_recovers_documented_diploid_parameter_ranges() {
    let histogram = Histogram::parse(include_str!("fixtures/profile/ara_F1_21.hist")).unwrap();
    assert_eq!(histogram.bins().len(), 24_742);
    let fit = fit_histogram(
        &histogram,
        &FitOptions {
            model: ModelSpec {
                ploidy: 2,
                kmer_length: 21,
                topology: 0,
            },
            initial_lambda: Some(22.0),
            ..FitOptions::default()
        },
    )
    .unwrap();
    println!("Arabidopsis independent fit: {fit:#?}");
    assert!(
        (20.0..=24.0).contains(&fit.parameters.lambda),
        "lambda={}",
        fit.parameters.lambda
    );
    assert_eq!(fit.parameters.heterozygosity.len(), 1);
    assert!(
        (0.008..=0.013).contains(&fit.parameters.heterozygosity[0]),
        "heterozygosity={}",
        fit.parameters.heterozygosity[0]
    );
    assert!(
        (0.01..=0.08).contains(&fit.parameters.repetitiveness),
        "repetitiveness={}",
        fit.parameters.repetitiveness
    );
    assert!(
        (0.2..=0.8).contains(&fit.parameters.bias),
        "bias={}",
        fit.parameters.bias
    );
}
