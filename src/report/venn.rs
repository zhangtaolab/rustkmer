//! Schematic Venn view (N=2 or 3) over the overlap presence-pattern table.
//!
//! Regions are labeled with exclusive pattern counts (k-mers present in exactly
//! that subset of samples). The layout is schematic, not area-proportional; it is
//! a thin view over the same primitive as the TSV/upset (design Decision 3).

use std::collections::HashMap;

use anyhow::{bail, Result};

use crate::algebra::kernel::LabelBits;
use crate::report::svg;

fn exclusive(table: &HashMap<[u64; 4], u64>, members: &[usize]) -> u64 {
    let mut m = LabelBits::ZERO;
    for &i in members {
        m = m | LabelBits::single_bit(i);
    }
    table.get(&m.0).copied().unwrap_or(0)
}

const COLORS: [&str; 3] = ["#4c72b0", "#dd8452", "#55a868"];

/// Render a schematic Venn diagram for 2 or 3 samples.
pub fn render_venn(labels: &[String], table: &HashMap<[u64; 4], u64>) -> Result<String> {
    let n = labels.len();
    if !(2..=3).contains(&n) {
        bail!("venn view requires 2 or 3 samples, got {n}");
    }

    let mut doc = svg::start(
        900,
        700,
        "rustkmer overlap venn",
        "Schematic Venn diagram of exclusive k-mer pattern counts.",
    );
    svg::text(
        &mut doc,
        60.0,
        48.0,
        "rustkmer overlap — venn (exclusive counts)",
        26.0,
        "start",
        "black",
        true,
    );

    // Circle centers per N.
    let centers: [(f64, f64); 3] = if n == 2 {
        [(330.0, 360.0), (570.0, 360.0), (0.0, 0.0)]
    } else {
        [(360.0, 300.0), (540.0, 300.0), (450.0, 470.0)]
    };
    let radius = if n == 2 { 200.0 } else { 170.0 };

    doc.push_str("<g id=\"venn-circles\">\n");
    for i in 0..n {
        let (cx, cy) = centers[i];
        svg::circle(&mut doc, cx, cy, radius, COLORS[i], 0.25);
        // Set label near the outer edge.
        let lx = cx
            + if i == 0 {
                -radius - 10.0
            } else {
                radius + 10.0
            };
        let anchor = if i == 0 { "end" } else { "start" };
        svg::text(
            &mut doc,
            lx,
            cy - radius - 6.0,
            &labels[i],
            22.0,
            anchor,
            "black",
            true,
        );
    }
    doc.push_str("</g>\n");

    // Region count labels at schematic positions.
    doc.push_str("<g id=\"venn-counts\">\n");
    if n == 2 {
        svg::text(
            &mut doc,
            250.0,
            360.0,
            &exclusive(table, &[0]).to_string(),
            24.0,
            "middle",
            "black",
            true,
        );
        svg::text(
            &mut doc,
            650.0,
            360.0,
            &exclusive(table, &[1]).to_string(),
            24.0,
            "middle",
            "black",
            true,
        );
        svg::text(
            &mut doc,
            450.0,
            360.0,
            &exclusive(table, &[0, 1]).to_string(),
            24.0,
            "middle",
            "black",
            true,
        );
    } else {
        svg::text(
            &mut doc,
            280.0,
            250.0,
            &exclusive(table, &[0]).to_string(),
            22.0,
            "middle",
            "black",
            true,
        );
        svg::text(
            &mut doc,
            620.0,
            250.0,
            &exclusive(table, &[1]).to_string(),
            22.0,
            "middle",
            "black",
            true,
        );
        svg::text(
            &mut doc,
            450.0,
            560.0,
            &exclusive(table, &[2]).to_string(),
            22.0,
            "middle",
            "black",
            true,
        );
        svg::text(
            &mut doc,
            450.0,
            250.0,
            &exclusive(table, &[0, 1]).to_string(),
            20.0,
            "middle",
            "black",
            true,
        );
        svg::text(
            &mut doc,
            360.0,
            400.0,
            &exclusive(table, &[0, 2]).to_string(),
            20.0,
            "middle",
            "black",
            true,
        );
        svg::text(
            &mut doc,
            540.0,
            400.0,
            &exclusive(table, &[1, 2]).to_string(),
            20.0,
            "middle",
            "black",
            true,
        );
        svg::text(
            &mut doc,
            450.0,
            360.0,
            &exclusive(table, &[0, 1, 2]).to_string(),
            20.0,
            "middle",
            "black",
            true,
        );
    }
    doc.push_str("</g>\n");

    Ok(svg::finish(doc))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::algebra::exec::PairStream;
    use crate::overlap::{build_pattern_table, VecPairStream};
    use std::collections::HashMap;

    fn mk_table(samples: &[Vec<u128>]) -> HashMap<[u64; 4], u64> {
        let mut streams: Vec<Box<dyn PairStream>> = samples
            .iter()
            .map(|v| Box::new(VecPairStream::new(v.clone())) as Box<dyn PairStream>)
            .collect();
        build_pattern_table(&mut streams).unwrap()
    }

    #[test]
    fn venn_two_sets_well_formed() {
        let table = mk_table(&[vec![1, 2, 3], vec![2, 3, 4]]);
        let labels = vec!["A".to_string(), "B".to_string()];
        let svg = render_venn(&labels, &table).unwrap();
        assert!(
            svg.contains("</svg>") && svg.contains("venn-circles") && svg.contains("venn-counts")
        );
    }

    #[test]
    fn venn_three_sets_well_formed() {
        let table = mk_table(&[vec![1, 2, 3], vec![2, 3, 4], vec![3, 4, 5]]);
        let labels = vec!["A".to_string(), "B".to_string(), "C".to_string()];
        let svg = render_venn(&labels, &table).unwrap();
        assert!(svg.contains("</svg>"));
    }

    #[test]
    fn venn_rejects_out_of_range_n() {
        let table = mk_table(&[vec![1]]);
        assert!(render_venn(&["A".to_string()], &table).is_err());
        let four: Vec<String> = (0..4).map(|i| format!("S{i}")).collect();
        assert!(render_venn(&four, &table).is_err());
    }
}
