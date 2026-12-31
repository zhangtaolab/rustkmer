//! Descriptive smudge-structure weight summary grouped by nominal ploidy model sets.

use serde_json::{json, Value};

use super::SmudgeContainer;

pub const PLOIDY_INTERPRETATION: &str = "descriptive smudge-structure weight summary, not an evolutionary ploidy proof; hybrid/allopolyploid spectra and divergence can shift weights; combine with profile model fits and cytology";

const MODELS: [(&str, u8, &[&str]); 3] = [
    ("2n", 2, &["AA", "AB"]),
    ("3n", 3, &["AAA", "AAB", "ABB", "BBB"]),
    ("4n", 4, &["AAAA", "AAAB", "AABB", "ABBB", "BBBB"]),
];

/// Compute per-model covered fractions (denominator: sum of assigned fishnet
/// `relative_size` fractions, matching `fishnet_summary.structures[].fraction`).
pub fn ploidy_model_summary(containers: &[SmudgeContainer], unassigned_fraction: f64) -> Value {
    let mut models: Vec<Value> = MODELS
        .iter()
        .map(|(label, ploidy, allowed)| {
            let mut present: Vec<(String, f64)> = containers
                .iter()
                .map(|c| (c.structure.label(), c.relative_size))
                .filter(|(name, _)| allowed.contains(&name.as_str()))
                .collect();
            present.sort_by(|a, b| a.0.cmp(&b.0));
            let covered_fraction: f64 = present.iter().map(|(_, f)| *f).sum();
            let mut by_weight = present.clone();
            by_weight.sort_by(|a, b| {
                b.1.partial_cmp(&a.1)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| a.0.cmp(&b.0))
            });
            let dominant: Vec<String> = by_weight
                .into_iter()
                .take(3)
                .map(|(name, _)| name)
                .collect();
            let present_json: Vec<Value> = present
                .into_iter()
                .map(|(name, fraction)| json!({"structure": name, "fraction": fraction}))
                .collect();
            json!({
                "label": label,
                "ploidy": ploidy,
                "covered_fraction": covered_fraction,
                "present_structures": present_json,
                "dominant_structures": dominant,
            })
        })
        .collect();
    models.sort_by(|a, b| {
        let fa = a["covered_fraction"].as_f64().unwrap_or(0.0);
        let fb = b["covered_fraction"].as_f64().unwrap_or(0.0);
        fb.partial_cmp(&fa)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a["ploidy"].as_u64().cmp(&b["ploidy"].as_u64()))
    });
    let top = models[0]["label"].clone();
    json!({
        "denominator": "assigned_fishnet_fraction",
        "unassigned_fraction": unassigned_fraction,
        "models": models,
        "top_model_label": top,
        "interpretation": PLOIDY_INTERPRETATION,
    })
}

/// Render a short human-readable appendix for `summary.txt`.
pub fn ploidy_summary_section(summary: &Value) -> String {
    let mut out = String::from(
        "\nPloidy-model structure weight summary (denominator: assigned_fishnet_fraction):\n",
    );
    if let Some(models) = summary["models"].as_array() {
        for model in models {
            out.push_str(&format!(
                "- {}: covered_fraction = {:.6}, dominant_structures = {}\n",
                model["label"].as_str().unwrap_or("?"),
                model["covered_fraction"].as_f64().unwrap_or(0.0),
                model["dominant_structures"]
                    .as_array()
                    .map(|labels| labels
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", "))
                    .unwrap_or_default(),
            ));
        }
    }
    out.push_str(&format!(
        "top_model_label: {}\n{}\n",
        summary["top_model_label"].as_str().unwrap_or("2n"),
        summary["interpretation"]
            .as_str()
            .unwrap_or(PLOIDY_INTERPRETATION)
    ));
    out
}
