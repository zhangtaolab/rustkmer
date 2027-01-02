//! Dependency-free SVG port of the GitHub Smudgeplot heatmap layout.
//!
//! Visual references (never executed by rustkmer):
//! - https://github.com/KamilSJaron/smudgeplot/blob/master/src/smudgeplot/smudgeplot.py
//! - https://github.com/KamilSJaron/smudgeplot/blob/v0.2.5/R/plot_smudgeplot.R
//! - https://github.com/KamilSJaron/smudgeplot/blob/v0.2.5/R/get_smudge_container.R
//! - https://github.com/KamilSJaron/smudgeplot/blob/v0.2.5/R/plot_legend.R
//!
//! The main panel is the reference 40×40 weighted 2-D histogram. SMU frequencies
//! supply the weights of the compressed pairs; no KDE or external plotting engine
//! is involved. Diagonal display-frequency doubling follows the current Python
//! renderer, while marginal histograms always retain the original frequencies.

use anyhow::{bail, Result};

use crate::report::svg::{self, Scale};
use crate::smudgeplot::{LocalAggregation, SmuTable, SmudgeplotAnalysis};

const FIREBRICK: &str = "#b22222";
const HEATMAP_BINS: usize = 40;
pub(crate) const VIRIDIS_32: [&str; 32] = [
    "#440154", "#470d60", "#48196b", "#482474", "#472e7c", "#453882", "#414286", "#3e4b89",
    "#3a548c", "#365d8d", "#32658e", "#2e6d8e", "#2b758e", "#287d8e", "#25858e", "#228c8d",
    "#20948c", "#1e9c89", "#20a386", "#25ab82", "#2db27d", "#39ba76", "#48c16e", "#58c765",
    "#6acd5b", "#7ed34f", "#92d742", "#a8db34", "#bedf26", "#d4e21b", "#e9e41a", "#fde725",
];

#[derive(Clone, Copy, Debug)]
struct HeatmapCell {
    total: u64,
    minor_ratio: f64,
    frequency: u64,
    display_frequency: f64,
}

#[derive(Debug)]
struct HeatmapMatrix {
    densities: Vec<f64>,
    maximum_density: f64,
}

#[derive(Debug)]
struct Histogram {
    minimum: f64,
    maximum: f64,
    weights: Vec<f64>,
    maximum_weight: f64,
}

pub(super) fn render(
    table: &SmuTable,
    aggregation: &LocalAggregation,
    analysis: &SmudgeplotAnalysis,
    logarithmic: bool,
) -> Result<String> {
    let cells = collect_cells(table);
    if cells.is_empty() {
        bail!("Smudgeplot heatmap requires at least one SMU cell");
    }
    let minimum_total = cells.iter().map(|cell| cell.total).min().unwrap();
    let maximum_total = cells.iter().map(|cell| cell.total).max().unwrap();
    let y_minimum = minimum_total as f64 - 1.0;
    let y_maximum = (100.0_f64)
        .max(10.0 * analysis.lambda)
        .min(maximum_total as f64);
    let scale = Scale::new(120.0, 300.0, 740.0, 700.0, 0.0, 0.5, y_minimum, y_maximum)?;
    let matrix = rasterize(&cells, scale);
    let mut document = svg::start(
        1200,
        1200,
        if logarithmic {
            "rustkmer Smudgeplot log10 heatmap"
        } else {
            "rustkmer Smudgeplot linear heatmap"
        },
        "GitHub-style Viridis heatmap with weighted marginal histograms, structure fractions, and kmer-pair colour legend",
    );

    svg::text(
        &mut document,
        120.0,
        48.0,
        "rustkmer smudgeplot",
        28.0,
        "start",
        "black",
        true,
    );
    svg::text(
        &mut document,
        120.0,
        78.0,
        if logarithmic {
            "log10 heatmap"
        } else {
            "linear heatmap"
        },
        19.0,
        "start",
        "black",
        false,
    );

    draw_top_histogram(&mut document, &cells, scale);
    draw_right_histogram(&mut document, &cells, scale);
    draw_main_heatmap(&mut document, &matrix, scale, logarithmic);
    draw_main_axes(&mut document, scale, analysis.lambda);
    draw_expected_structures(&mut document, analysis, scale);
    draw_legend(&mut document, matrix.maximum_density, logarithmic);
    draw_structure_table(&mut document, analysis, scale);
    svg::text(
        &mut document,
        1140.0,
        1045.0,
        &format!("1n = {:.2}", analysis.lambda),
        20.0,
        "end",
        "black",
        false,
    );
    svg::text(
        &mut document,
        1140.0,
        1073.0,
        &format!("err = {:.2}%", aggregation.stats.error_fraction * 100.0),
        17.0,
        "end",
        "black",
        false,
    );
    Ok(svg::finish(document))
}

fn collect_cells(table: &SmuTable) -> Vec<HeatmapCell> {
    table
        .rows()
        .iter()
        .map(|row| {
            let total = u64::from(row.cov_a) + u64::from(row.cov_b);
            let diagonal_multiplier = if row.cov_a == row.cov_b { 2.0 } else { 1.0 };
            HeatmapCell {
                total,
                minor_ratio: f64::from(row.cov_b) / total as f64,
                frequency: row.freq,
                // Current GitHub plotting code doubles diagonal cells only for
                // heatmap colour, not for either weighted marginal histogram.
                display_frequency: row.freq as f64 * diagonal_multiplier,
            }
        })
        .collect()
}

fn rasterize(cells: &[HeatmapCell], scale: Scale) -> HeatmapMatrix {
    let mut densities = vec![0.0; HEATMAP_BINS * HEATMAP_BINS];
    for cell in cells {
        let total = cell.total as f64;
        if total < scale.y_min || total > scale.y_max {
            continue;
        }
        let x_index = ((cell.minor_ratio - scale.x_min) / (scale.x_max - scale.x_min)
            * HEATMAP_BINS as f64)
            .floor()
            .clamp(0.0, (HEATMAP_BINS - 1) as f64) as usize;
        let y_index = ((total - scale.y_min) / (scale.y_max - scale.y_min) * HEATMAP_BINS as f64)
            .floor()
            .clamp(0.0, (HEATMAP_BINS - 1) as f64) as usize;
        densities[y_index * HEATMAP_BINS + x_index] += cell.display_frequency;
    }
    let maximum_density = densities.iter().copied().fold(0.0_f64, f64::max);
    HeatmapMatrix {
        densities,
        maximum_density,
    }
}

fn draw_main_heatmap(
    document: &mut String,
    matrix: &HeatmapMatrix,
    scale: Scale,
    logarithmic: bool,
) {
    document.push_str(&format!(
        "<g id=\"heatmap-cells\" data-frequency-scale=\"{}\" data-grid=\"40x40\" data-max-density=\"{:.6}\">\n",
        if logarithmic { "log10" } else { "linear" },
        matrix.maximum_density
    ));
    for y_index in 0..HEATMAP_BINS {
        for x_index in 0..HEATMAP_BINS {
            let density = matrix.densities[y_index * HEATMAP_BINS + x_index];
            let x_min =
                scale.x_min + x_index as f64 * (scale.x_max - scale.x_min) / HEATMAP_BINS as f64;
            let x_max = scale.x_min
                + (x_index + 1) as f64 * (scale.x_max - scale.x_min) / HEATMAP_BINS as f64;
            let y_min =
                scale.y_min + y_index as f64 * (scale.y_max - scale.y_min) / HEATMAP_BINS as f64;
            let y_max = scale.y_min
                + (y_index + 1) as f64 * (scale.y_max - scale.y_min) / HEATMAP_BINS as f64;
            let x = scale.x(x_min);
            let width = scale.x(x_max) - x;
            let y = scale.y(y_max);
            let height = scale.y(y_min) - y;
            let colour = VIRIDIS_32[colour_index(density, matrix.maximum_density, logarithmic)];
            svg::rect(document, x, y, width, height, colour, Some(colour));
        }
    }
    document.push_str("</g>\n");
}

fn draw_main_axes(document: &mut String, scale: Scale, lambda: f64) {
    let bottom = scale.top + scale.height;
    svg::line(
        document, scale.left, scale.top, scale.left, bottom, "black", 1.2, None,
    );
    svg::line(
        document,
        scale.left,
        bottom,
        scale.left + scale.width,
        bottom,
        "black",
        1.2,
        None,
    );
    for (value, label) in [
        (0.2, "1/5"),
        (0.25, "1/4"),
        (1.0 / 3.0, "1/3"),
        (0.4, "2/5"),
        (0.5, "1/2"),
    ] {
        let x = scale.x(value);
        svg::line(document, x, bottom, x, bottom + 7.0, "black", 1.0, None);
        svg::text(
            document,
            x,
            bottom + 30.0,
            label,
            18.0,
            "middle",
            "black",
            false,
        );
    }
    for copies in 2..=8 {
        let coverage = copies as f64 * lambda;
        if coverage < scale.y_min || coverage > scale.y_max {
            continue;
        }
        let y = scale.y(coverage);
        svg::line(
            document,
            scale.left - 7.0,
            y,
            scale.left,
            y,
            "black",
            1.0,
            None,
        );
        svg::text(
            document,
            scale.left - 12.0,
            y + 6.0,
            &format!("{copies}n"),
            18.0,
            "end",
            "black",
            false,
        );
    }
    svg::text(
        document,
        scale.left + scale.width / 2.0,
        bottom + 82.0,
        "Normalized minor kmer coverage: B / (A + B)",
        22.0,
        "middle",
        "black",
        false,
    );
    document.push_str(&format!(
        "<text x=\"38.000\" y=\"{:.3}\" transform=\"rotate(-90 38.000 {:.3})\" font-family=\"sans-serif\" font-size=\"22.0\" text-anchor=\"middle\" fill=\"black\">Total coverage of the kmer pair: A + B</text>\n",
        scale.top + scale.height / 2.0,
        scale.top + scale.height / 2.0
    ));
}

fn draw_top_histogram(document: &mut String, cells: &[HeatmapCell], scale: Scale) {
    let histogram = weighted_histogram(cells, 60, true);
    let baseline = 260.0;
    let height = 150.0;
    let step = (histogram.maximum - histogram.minimum) / histogram.weights.len() as f64;
    document.push_str("<g id=\"top-histogram\">\n");
    for (index, &weight) in histogram.weights.iter().enumerate() {
        if weight <= 0.0 {
            continue;
        }
        let left_value = histogram.minimum + index as f64 * step;
        let right_value = left_value + step;
        let x = scale.x(left_value);
        let width = scale.x(right_value) - x;
        let bar_height = height * weight / histogram.maximum_weight;
        svg::rect(
            document,
            x,
            baseline - bar_height,
            width,
            bar_height,
            FIREBRICK,
            Some(FIREBRICK),
        );
    }
    document.push_str("</g>\n");
}

fn draw_right_histogram(document: &mut String, cells: &[HeatmapCell], scale: Scale) {
    let minimum_total = cells.iter().map(|cell| cell.total).min().unwrap();
    let maximum_total = cells.iter().map(|cell| cell.total).max().unwrap();
    // The reference uses one bin per integer coverage. More than one bin per
    // vertical pixel cannot change the SVG appearance, so bound pathological
    // allocations while retaining the same weighted distribution.
    let bins = (maximum_total - minimum_total).clamp(1, 700) as usize;
    let histogram = weighted_histogram(cells, bins, false);
    let step = (histogram.maximum - histogram.minimum) / histogram.weights.len() as f64;
    document.push_str("<g id=\"right-histogram\">\n");
    for (index, &weight) in histogram.weights.iter().enumerate() {
        if weight <= 0.0 {
            continue;
        }
        let lower = histogram.minimum + index as f64 * step;
        let upper = lower + step;
        if upper < scale.y_min || lower > scale.y_max {
            continue;
        }
        let y = scale.y(upper);
        let bar_height = scale.y(lower) - y;
        let width = 240.0 * weight / histogram.maximum_weight;
        svg::rect(
            document,
            900.0,
            y,
            width,
            bar_height,
            FIREBRICK,
            Some(FIREBRICK),
        );
    }
    document.push_str("</g>\n");
}

fn weighted_histogram(cells: &[HeatmapCell], bins: usize, minor: bool) -> Histogram {
    let bins = bins.max(1);
    let value = |cell: &HeatmapCell| {
        if minor {
            cell.minor_ratio
        } else {
            cell.total as f64
        }
    };
    let mut minimum = cells.iter().map(value).fold(f64::INFINITY, f64::min);
    let mut maximum = cells.iter().map(value).fold(f64::NEG_INFINITY, f64::max);
    if maximum <= minimum {
        minimum -= 0.5;
        maximum += 0.5;
    }
    let mut weights = vec![0.0; bins];
    let span = maximum - minimum;
    for cell in cells {
        let position = (value(cell) - minimum) / span * bins as f64;
        let index = (position.floor() as usize).min(bins - 1);
        weights[index] += cell.frequency as f64;
    }
    let maximum_weight = weights.iter().copied().fold(0.0_f64, f64::max).max(1.0);
    Histogram {
        minimum,
        maximum,
        weights,
        maximum_weight,
    }
}

fn draw_expected_structures(document: &mut String, analysis: &SmudgeplotAnalysis, scale: Scale) {
    document.push_str("<g id=\"expected-structures\">\n");
    for container in &analysis.fishnet.containers {
        if container.relative_size <= 0.05 {
            continue;
        }
        let structure = container.structure;
        let copies = f64::from(structure.copy_number());
        let x_value = f64::from(structure.b) / copies;
        let y_value = copies * analysis.lambda;
        if y_value < scale.y_min || y_value > scale.y_max {
            continue;
        }
        let anchor = if (x_value - 0.5).abs() < 1e-12 {
            "end"
        } else {
            "middle"
        };
        svg::text(
            document,
            scale.x(x_value),
            scale.y(y_value) + 6.0,
            &structure.short_label(),
            19.0,
            anchor,
            "black",
            false,
        );
    }
    document.push_str("</g>\n");
}

fn draw_structure_table(document: &mut String, analysis: &SmudgeplotAnalysis, scale: Scale) {
    let mut containers = analysis.fishnet.containers.iter().collect::<Vec<_>>();
    containers.sort_by(|left, right| {
        right
            .relative_size
            .total_cmp(&left.relative_size)
            .then_with(|| left.structure.cmp(&right.structure))
    });
    document.push_str("<g id=\"structure-fractions\">\n");
    let maximum_rows = ((scale.height - 15.0) / 25.0).floor().max(0.0) as usize;
    let table_rows = containers
        .iter()
        .filter(|container| container.relative_size >= 0.03)
        .count()
        .min(maximum_rows);
    svg::rect(
        document,
        895.0,
        scale.top + 10.0,
        265.0,
        table_rows as f64 * 25.0 + 18.0,
        "white",
        None,
    );
    let mut row = 0usize;
    for container in containers {
        if container.relative_size < 0.03 {
            continue;
        }
        let y = scale.top + 30.0 + row as f64 * 25.0;
        if y > scale.top + scale.height - 10.0 {
            break;
        }
        svg::text(
            document,
            910.0,
            y,
            &container.structure.short_label(),
            17.0,
            "start",
            "black",
            false,
        );
        svg::text(
            document,
            1135.0,
            y,
            &format!("{:.2}", container.relative_size),
            17.0,
            "end",
            "black",
            false,
        );
        row += 1;
    }
    document.push_str("</g>\n");
}

fn draw_legend(document: &mut String, maximum_density: f64, logarithmic: bool) {
    let left = 910.0;
    let top = 110.0;
    let width = 46.0;
    let height = 150.0;
    svg::text(
        document,
        1020.0,
        94.0,
        if logarithmic {
            "log kmer pairs"
        } else {
            "kmer pairs"
        },
        20.0,
        "middle",
        "black",
        true,
    );
    document.push_str("<g id=\"colour-legend\">\n");
    for row in 0..32 {
        let colour = VIRIDIS_32[31 - row];
        let y = top + row as f64 * height / 32.0;
        svg::rect(
            document,
            left,
            y,
            width,
            height / 32.0 + 0.2,
            colour,
            Some(colour),
        );
    }
    for tick in 0..=6 {
        let y = top + height - tick as f64 * height / 6.0;
        let value = legend_value(maximum_density, tick, logarithmic);
        svg::text(
            document,
            left + width + 12.0,
            y + 5.0,
            &format_legend_tick(value),
            15.0,
            "start",
            "black",
            false,
        );
    }
    document.push_str("</g>\n");
}

pub(crate) fn colour_index(frequency: f64, maximum: f64, logarithmic: bool) -> usize {
    if frequency <= 0.0 || maximum <= 0.0 {
        return 0;
    }
    let (value, denominator) = if logarithmic {
        (frequency.max(1.0).log10(), maximum.max(1.0).log10())
    } else {
        (frequency, maximum)
    };
    if denominator <= 0.0 {
        return 0;
    }
    (31.0 * value / denominator)
        .round_ties_even()
        .clamp(0.0, 31.0) as usize
}

pub(crate) fn legend_value(maximum: f64, tick: usize, logarithmic: bool) -> f64 {
    let fraction = tick as f64 / 6.0;
    if logarithmic {
        10.0_f64.powf(maximum.max(1.0).log10() * fraction)
    } else {
        maximum * fraction
    }
}

pub(crate) fn format_legend_tick(value: f64) -> String {
    let rounded = rounded_legend_value(value);
    let mut text = if rounded >= 10.0 {
        format!("{rounded:.0}")
    } else if rounded >= 1.0 {
        format!("{rounded:.1}")
    } else {
        format!("{rounded:.2}")
    };
    if text.contains('.') {
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
    }
    text
}

pub(crate) fn rounded_legend_value(value: f64) -> f64 {
    let step = if value > 1000.0 {
        1000.0
    } else if value > 100.0 {
        100.0
    } else {
        return value;
    };
    (value / step).round_ties_even() * step
}

#[cfg(test)]
mod tests {
    use super::{
        colour_index, format_legend_tick, legend_value, rasterize, weighted_histogram, HeatmapCell,
        VIRIDIS_32,
    };
    use crate::report::svg::Scale;

    #[test]
    fn viridis_palette_matches_reference_and_small_legends_stay_informative() {
        assert_eq!(VIRIDIS_32.len(), 32);
        assert_eq!(VIRIDIS_32[0], "#440154");
        assert_eq!(VIRIDIS_32[31], "#fde725");
        assert_eq!(format_legend_tick(0.0), "0");
        assert_eq!(format_legend_tick(1.0), "1");
        assert_eq!(format_legend_tick(2.5), "2.5");
        assert_eq!(format_legend_tick(32.0), "32");
        assert_eq!(format_legend_tick(1000.0), "1000");
    }

    #[test]
    fn matrix_aggregates_weighted_cells_on_the_reference_40_by_40_grid() {
        let scale = Scale::new(0.0, 0.0, 400.0, 400.0, 0.0, 0.5, 0.0, 100.0).expect("scale");
        let cells = [
            HeatmapCell {
                total: 40,
                minor_ratio: 0.5,
                frequency: 3,
                display_frequency: 6.0,
            },
            HeatmapCell {
                total: 40,
                minor_ratio: 0.5,
                frequency: 2,
                display_frequency: 2.0,
            },
        ];
        let matrix = rasterize(&cells, scale);
        assert_eq!(matrix.densities.len(), 1600);
        assert_eq!(matrix.maximum_density, 8.0);
        assert_eq!(matrix.densities.iter().sum::<f64>(), 8.0);
        assert_eq!(
            matrix
                .densities
                .iter()
                .filter(|density| **density > 0.0)
                .count(),
            1
        );
    }

    #[test]
    fn colour_indices_cover_full_ramp_without_affecting_analysis() {
        assert_eq!(colour_index(200.0, 200.0, false), 31);
        assert_eq!(colour_index(50.0, 200.0, false), 8);
        assert_eq!(colour_index(1.0, 1000.0, true), 0);
        assert_eq!(colour_index(1000.0, 1000.0, true), 31);
        assert_eq!(colour_index(0.0, 1000.0, true), 0);
    }

    #[test]
    fn marginal_histograms_use_raw_frequency_not_diagonal_display_frequency() {
        let cells = vec![HeatmapCell {
            total: 40,
            minor_ratio: 0.5,
            frequency: 3,
            display_frequency: 6.0,
        }];
        let histogram = weighted_histogram(&cells, 10, true);
        assert_eq!(histogram.weights.iter().sum::<f64>(), 3.0);
        assert_eq!(histogram.maximum_weight, 3.0);
    }

    #[test]
    fn logarithmic_legend_spans_raw_frequency_orders_of_magnitude() {
        assert_eq!(legend_value(1000.0, 0, true), 1.0);
        assert!((legend_value(1000.0, 3, true) - 10.0_f64.powf(1.5)).abs() < 1e-10);
        assert_eq!(legend_value(1000.0, 6, true), 1000.0);
        assert_eq!(legend_value(1000.0, 6, false), 1000.0);
    }
}
