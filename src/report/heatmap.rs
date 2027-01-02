//! SVG heatmap renderer for a `pan-matrix` similarity/distance matrix.
//!
//! Builds directly on the dependency-free `svg` primitives and reuses the
//! smudgeplot Viridis palette / colour-index / legend-tick helpers (visibility
//! widened, no smudgeplot refactor — design Decision 5). Similarity metrics use a
//! fixed `[0,1]` domain; shared counts use a log10 scale.

use anyhow::{bail, Result};

use crate::pan_matrix::{MatrixMetric, MatrixValues};
use crate::report::smudgeplot::heatmap::{
    colour_index, format_legend_tick, legend_value, VIRIDIS_32,
};
use crate::report::svg;

/// Render an N×N matrix heatmap as a finished SVG document.
///
/// `values` are the matrix entries (counts for `shared`, floats for similarity);
/// `labels` give row/column names in matrix order. The selected `metric`
/// determines the colour scale (log10 for shared counts, linear `[0,1]` for
/// similarity) and is named in the title/legend.
pub fn render_heatmap(
    labels: &[String],
    values: &MatrixValues,
    metric: MatrixMetric,
) -> Result<String> {
    let n = labels.len();
    if n == 0 {
        bail!("heatmap requires at least one sample");
    }

    let logarithmic = matches!(metric, MatrixMetric::Shared);
    let maximum = match values {
        MatrixValues::Counts(rows) => rows
            .iter()
            .flat_map(|r| r.iter())
            .copied()
            .max()
            .unwrap_or(0) as f64,
        MatrixValues::Floats(_) => 1.0,
    };

    let cell_value = |i: usize, j: usize| -> f64 {
        match values {
            MatrixValues::Counts(rows) => rows[i][j] as f64,
            MatrixValues::Floats(rows) => rows[i][j],
        }
    };

    let scale_desc = match metric {
        MatrixMetric::Shared => "shared count, log10 scale",
        MatrixMetric::Containment => "containment (row-normalized), linear [0,1]",
        _ => "similarity, linear [0,1]",
    };

    // Layout: row labels left, rotated column labels top, plot square, legend right.
    let left = 200.0_f64;
    let top = 200.0_f64;
    let plot = 700.0_f64;
    let cell = plot / n as f64;
    let legend_left = left + plot + 60.0;
    let width = (legend_left + 180.0) as u32;
    let height = (top + plot + 60.0) as u32;

    let title = format!("rustkmer pan-matrix heatmap — {scale_desc}");
    let description = format!(
        "{} matrix over {} samples; cell colour encodes the {} value.",
        metric.as_str(),
        n,
        metric.as_str()
    );
    let mut doc = svg::start(width, height, &title, &description);
    svg::text(
        &mut doc,
        left,
        48.0,
        "rustkmer pan-matrix heatmap",
        28.0,
        "start",
        "black",
        true,
    );
    svg::text(&mut doc, left, 78.0, &title, 18.0, "start", "black", false);

    // Cells.
    doc.push_str(&format!(
        "<g id=\"heatmap-cells\" data-metric=\"{}\" data-scale=\"{}\" data-n=\"{}\">\n",
        metric.as_str(),
        if logarithmic { "log10" } else { "linear" },
        n
    ));
    for i in 0..n {
        for j in 0..n {
            let v = cell_value(i, j);
            let colour = VIRIDIS_32[colour_index(v, maximum, logarithmic)];
            let x = left + j as f64 * cell;
            let y = top + i as f64 * cell;
            svg::rect(&mut doc, x, y, cell, cell, colour, Some(colour));
        }
    }
    doc.push_str("</g>\n");

    // Row labels (horizontal, right-aligned to the plot's left edge).
    let label_size = (cell * 0.6).clamp(8.0, 18.0);
    for (i, label) in labels.iter().enumerate() {
        let y = top + i as f64 * cell + cell / 2.0 + label_size / 3.0;
        svg::text(
            &mut doc,
            left - 10.0,
            y,
            label,
            label_size,
            "end",
            "black",
            false,
        );
    }

    // Column labels (rotated -60° above each column).
    for (j, label) in labels.iter().enumerate() {
        let x = left + j as f64 * cell + cell / 2.0;
        let y = top - 10.0;
        doc.push_str(&format!(
            "<text x=\"{x:.1}\" y=\"{y:.1}\" font-size=\"{label_size:.1}\" font-family=\"sans-serif\" text-anchor=\"start\" transform=\"rotate(-60 {x:.1} {y:.1})\">{}</text>\n",
            svg::escape(label)
        ));
    }

    // Plot border.
    svg::line(&mut doc, left, top, left + plot, top, "black", 1.0, None);
    svg::line(&mut doc, left, top, left, top + plot, "black", 1.0, None);
    svg::line(
        &mut doc,
        left,
        top + plot,
        left + plot,
        top + plot,
        "black",
        1.0,
        None,
    );
    svg::line(
        &mut doc,
        left + plot,
        top,
        left + plot,
        top + plot,
        "black",
        1.0,
        None,
    );

    // Colour legend (low at bottom, high at top).
    let legend_top = top;
    let legend_height = 300.0;
    let legend_width = 46.0;
    let legend_title = if logarithmic {
        "log10 value"
    } else {
        "value [0,1]"
    };
    svg::text(
        &mut doc,
        legend_left + legend_width / 2.0,
        legend_top - 16.0,
        legend_title,
        18.0,
        "middle",
        "black",
        true,
    );
    doc.push_str("<g id=\"colour-legend\">\n");
    for row in 0..32 {
        let colour = VIRIDIS_32[31 - row];
        let y = legend_top + row as f64 * legend_height / 32.0;
        svg::rect(
            &mut doc,
            legend_left,
            y,
            legend_width,
            legend_height / 32.0 + 0.2,
            colour,
            Some(colour),
        );
    }
    for tick in 0..=6 {
        let y = legend_top + legend_height - tick as f64 * legend_height / 6.0;
        let value = legend_value(maximum, tick, logarithmic);
        svg::text(
            &mut doc,
            legend_left + legend_width + 12.0,
            y + 5.0,
            &format_legend_tick(value),
            15.0,
            "start",
            "black",
            false,
        );
    }
    doc.push_str("</g>\n");

    Ok(svg::finish(doc))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels() -> Vec<String> {
        vec!["A".to_string(), "B".to_string(), "C".to_string()]
    }

    #[test]
    fn similarity_heatmap_well_formed_and_escaped() {
        let values = MatrixValues::Floats(vec![
            vec![1.0, 0.5, 0.2],
            vec![0.5, 1.0, 0.3],
            vec![0.2, 0.3, 1.0],
        ]);
        let svg = render_heatmap(&labels(), &values, MatrixMetric::Jaccard).unwrap();
        assert!(svg.starts_with("<?xml"));
        assert!(svg.contains("</svg>"));
        assert!(svg.contains("linear [0,1]"));
        assert!(svg.contains("heatmap-cells"));
        assert!(svg.contains("colour-legend"));
    }

    #[test]
    fn shared_heatmap_uses_log_scale() {
        let values =
            MatrixValues::Counts(vec![vec![100, 10, 1], vec![10, 100, 5], vec![1, 5, 100]]);
        let svg = render_heatmap(&labels(), &values, MatrixMetric::Shared).unwrap();
        assert!(svg.contains("log10"));
        assert!(svg.contains("data-scale=\"log10\""));
    }

    #[test]
    fn labels_are_xml_escaped() {
        let labels = vec!["A&B".to_string(), "<C>".to_string(), "D\"E".to_string()];
        let values = MatrixValues::Floats(vec![
            vec![1.0, 0.0, 0.0],
            vec![0.0, 1.0, 0.0],
            vec![0.0, 0.0, 1.0],
        ]);
        let svg = render_heatmap(&labels, &values, MatrixMetric::Jaccard).unwrap();
        assert!(svg.contains("A&amp;B"));
        assert!(svg.contains("&lt;C&gt;"));
        assert!(!svg.contains("<C>"));
    }

    #[test]
    fn empty_labels_rejected() {
        let values = MatrixValues::Floats(vec![]);
        assert!(render_heatmap(&[], &values, MatrixMetric::Jaccard).is_err());
    }
}
