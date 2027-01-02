//! UpSet view over derived overlap combination counts.
//!
//! A thin view over the same primitive as the TSV/venn: a bar chart of combination
//! cardinalities above a sample-by-combination dot matrix. When the full
//! combination space exceeds the budget, the caller passes the ranked top-k and
//! `partial=true`, and the plot is labeled partial (no zero-count bars for
//! uncomputed combinations — design Decision 3 / M2).

use anyhow::{bail, Result};

use crate::overlap::CombinationCount;
use crate::report::svg;

/// Render an UpSet plot from derived combination counts.
pub fn render_upset(
    labels: &[String],
    combinations: &[CombinationCount],
    partial: bool,
) -> Result<String> {
    let m = combinations.len();
    if m == 0 {
        bail!("upset view requires at least one combination");
    }
    let n = labels.len();
    let max_count = combinations
        .iter()
        .map(|c| c.count)
        .max()
        .unwrap_or(1)
        .max(1);

    let left = 180.0_f64;
    let top = 120.0_f64;
    let bar_height = 220.0_f64;
    let col_width = 46.0_f64;
    let row_height = 30.0_f64;
    let matrix_top = top + bar_height + 40.0;
    let width = (left + m as f64 * col_width + 60.0) as u32;
    let height = (matrix_top + n as f64 * row_height + 60.0) as u32;

    let subtitle = if partial {
        "upset (partial: ranked top-k; full space exceeds budget)"
    } else {
        "upset (full combination space)"
    };
    let mut doc = svg::start(
        width,
        height,
        "rustkmer overlap upset",
        "UpSet plot of exclusive k-mer combination counts.",
    );
    svg::text(
        &mut doc,
        left,
        48.0,
        "rustkmer overlap — upset",
        26.0,
        "start",
        "black",
        true,
    );
    svg::text(
        &mut doc, left, 78.0, subtitle, 18.0, "start", "black", false,
    );

    // Bar chart axis.
    svg::line(
        &mut doc,
        left,
        top + bar_height,
        left + m as f64 * col_width,
        top + bar_height,
        "black",
        1.0,
        None,
    );

    doc.push_str("<g id=\"upset-bars\">\n");
    for (j, c) in combinations.iter().enumerate() {
        let x = left + j as f64 * col_width + 8.0;
        let bw = col_width - 16.0;
        let bh = c.count as f64 / max_count as f64 * bar_height;
        let y = top + bar_height - bh;
        svg::rect(&mut doc, x, y, bw, bh, "#4c72b0", Some("#4c72b0"));
        let cx = x + bw / 2.0;
        svg::text(
            &mut doc,
            cx,
            y - 6.0,
            &c.count.to_string(),
            14.0,
            "middle",
            "black",
            false,
        );
    }
    doc.push_str("</g>\n");

    // Dot matrix: rows = samples, columns = combinations.
    doc.push_str("<g id=\"upset-matrix\">\n");
    for (i, label) in labels.iter().enumerate() {
        let y = matrix_top + i as f64 * row_height + row_height / 2.0;
        svg::text(
            &mut doc,
            left - 12.0,
            y + 5.0,
            label,
            16.0,
            "end",
            "black",
            false,
        );
    }
    for (j, c) in combinations.iter().enumerate() {
        let cx = left + j as f64 * col_width + col_width / 2.0;
        // Connect member dots with a vertical line.
        if c.members.len() > 1 {
            let y0 = matrix_top + c.members[0] as f64 * row_height + row_height / 2.0;
            let y1 =
                matrix_top + c.members[c.members.len() - 1] as f64 * row_height + row_height / 2.0;
            svg::line(&mut doc, cx, y0, cx, y1, "#4c72b0", 2.0, None);
        }
        for i in 0..n {
            let cy = matrix_top + i as f64 * row_height + row_height / 2.0;
            if c.members.contains(&i) {
                svg::circle(&mut doc, cx, cy, 8.0, "#4c72b0", 1.0);
            } else {
                svg::circle(&mut doc, cx, cy, 8.0, "#cccccc", 1.0);
            }
        }
    }
    doc.push_str("</g>\n");

    Ok(svg::finish(doc))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts() -> Vec<CombinationCount> {
        vec![
            CombinationCount {
                members: vec![0, 1],
                degree: 2,
                count: 10,
                fraction: 0.5,
            },
            CombinationCount {
                members: vec![0],
                degree: 1,
                count: 6,
                fraction: 0.3,
            },
            CombinationCount {
                members: vec![1, 2],
                degree: 2,
                count: 4,
                fraction: 0.2,
            },
        ]
    }

    #[test]
    fn upset_full_well_formed() {
        let labels = vec!["A".to_string(), "B".to_string(), "C".to_string()];
        let svg = render_upset(&labels, &counts(), false).unwrap();
        assert!(
            svg.contains("</svg>") && svg.contains("upset-bars") && svg.contains("upset-matrix")
        );
        assert!(svg.contains("full combination space"));
    }

    #[test]
    fn upset_partial_labeled() {
        let labels = vec!["A".to_string(), "B".to_string(), "C".to_string()];
        let svg = render_upset(&labels, &counts(), true).unwrap();
        assert!(svg.contains("partial"));
    }

    #[test]
    fn upset_empty_rejected() {
        assert!(render_upset(&["A".to_string()], &[], false).is_err());
    }
}
