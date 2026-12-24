use crate::smudgeplot::smu::{SmuRow, SmuTable};
use crate::smudgeplot::{SmudgeplotError, SmudgeplotResult};
use std::collections::{BTreeMap, BTreeSet};

pub const ERROR_PEAK: i32 = -1;
pub const UNASSIGNED_PEAK: i32 = 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalAggregationConfig {
    pub distance: u32,
    pub noise_filter: u64,
    pub mask_errors: bool,
}

impl Default for LocalAggregationConfig {
    /// Defaults used by the current `all` workflow (not `peak_aggregation`).
    fn default() -> Self {
        Self {
            distance: 2,
            noise_filter: 1000,
            mask_errors: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnnotatedRow {
    pub row: SmuRow,
    /// -1 = error, 0 = noise/unassigned, 1.. = local peak.
    pub peak: i32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AggregationStats {
    pub total: u64,
    pub error: u64,
    pub in_smudges: u64,
    /// Excludes errors but deliberately includes noise label 0.
    pub genomic: u64,
    pub error_fraction: f64,
}

impl Default for AggregationStats {
    fn default() -> Self {
        Self {
            total: 0,
            error: 0,
            in_smudges: 0,
            genomic: 0,
            error_fraction: 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LocalAggregation {
    /// Every input row, sorted by `(covA, covB)`.
    pub rows: Vec<AnnotatedRow>,
    pub stats: AggregationStats,
    /// Minimum covB over all input rows, including rows later called noise.
    pub min_cov_b: Option<u32>,
}

/// Current local aggregation with a deterministic full ordering.
///
/// Processing uses stable frequency-descending order. Equal-frequency rows
/// retain SMU order `(total, minor)`. Neighbor ties retain diamond traversal
/// order (increasing candidate A, then B); only a strictly larger frequency
/// replaces the current best neighbor.
pub fn local_aggregation(
    table: &SmuTable,
    config: &LocalAggregationConfig,
) -> SmudgeplotResult<LocalAggregation> {
    let min_cov_b = table.rows().iter().map(|row| row.cov_b).min();
    let mut processing = table.rows().to_vec();
    processing.sort_by_key(|row| std::cmp::Reverse(row.freq));

    let mut cov2freq = BTreeMap::<(u32, u32), u64>::new();
    let mut cov2peak = BTreeMap::<(u32, u32), i32>::new();
    let mut next_peak = 1i32;

    for row in processing {
        let key = (row.cov_a, row.cov_b);
        cov2freq.insert(key, row.freq);
        if row.freq < config.noise_filter {
            break;
        }
        if config.mask_errors
            && u64::from(row.cov_b)
                < u64::from(min_cov_b.expect("a processed row implies a minimum"))
                    + u64::from(config.distance)
        {
            cov2peak.insert(key, ERROR_PEAK);
            continue;
        }

        let mut best_coordinate = None;
        let mut best_frequency = 0u64;
        let distance = i64::from(config.distance);
        for delta_a in -distance..=distance {
            let remaining = distance - delta_a.abs();
            for delta_b in -remaining..=remaining {
                let candidate_a = i64::from(row.cov_a) + delta_a;
                let candidate_b = i64::from(row.cov_b) + delta_b;
                if candidate_a <= 0 || candidate_b <= 0 {
                    continue;
                }
                let major = candidate_a.max(candidate_b) as u32;
                let minor = candidate_a.min(candidate_b) as u32;
                let neighbor = (major, minor);
                let Some(&peak) = cov2peak.get(&neighbor) else {
                    continue;
                };
                if peak == UNASSIGNED_PEAK {
                    continue;
                }
                let frequency = cov2freq.get(&neighbor).copied().unwrap_or(0);
                if frequency > best_frequency {
                    best_frequency = frequency;
                    best_coordinate = Some(neighbor);
                }
            }
        }

        let peak = match best_coordinate {
            Some(coordinate) => cov2peak[&coordinate],
            None => {
                let peak = next_peak;
                next_peak = next_peak
                    .checked_add(1)
                    .ok_or(SmudgeplotError::ArithmeticOverflow("local peak ID"))?;
                peak
            }
        };
        cov2peak.insert(key, peak);
    }

    let mut rows: Vec<_> = table
        .rows()
        .iter()
        .map(|&row| AnnotatedRow {
            row,
            peak: cov2peak
                .get(&(row.cov_a, row.cov_b))
                .copied()
                .unwrap_or(UNASSIGNED_PEAK),
        })
        .collect();
    rows.sort_by_key(|annotated| (annotated.row.cov_a, annotated.row.cov_b));
    let stats = aggregation_stats(&rows)?;
    Ok(LocalAggregation {
        rows,
        stats,
        min_cov_b,
    })
}

fn aggregation_stats(rows: &[AnnotatedRow]) -> SmudgeplotResult<AggregationStats> {
    let mut stats = AggregationStats::default();
    for annotated in rows {
        stats.total = checked_add(stats.total, annotated.row.freq, "total pair frequency")?;
        match annotated.peak {
            ERROR_PEAK => {
                stats.error = checked_add(stats.error, annotated.row.freq, "error frequency")?
            }
            peak if peak > 0 => {
                stats.in_smudges =
                    checked_add(stats.in_smudges, annotated.row.freq, "in-smudge frequency")?
            }
            _ => {}
        }
    }
    stats.genomic = stats
        .total
        .checked_sub(stats.error)
        .ok_or(SmudgeplotError::ArithmeticOverflow("genomic frequency"))?;
    stats.error_fraction = if stats.total == 0 {
        0.0
    } else {
        stats.error as f64 / stats.total as f64
    };
    Ok(stats)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Structure {
    pub a: u8,
    pub b: u8,
}

impl Structure {
    pub fn new(a: u32, b: u32) -> SmudgeplotResult<Self> {
        if a < 1 || b < 1 || a < b || b > 8 || a > 16 || a + b > 16 {
            return Err(SmudgeplotError::InvalidStructure(format!(
                "expected a >= b >= 1, b <= 8, and a+b <= 16; got {a}A{b}B"
            )));
        }
        Ok(Self {
            a: a as u8,
            b: b as u8,
        })
    }

    /// Uncompressed label such as `AB`, `AAAB`, or `AAAAABB`.
    pub fn label(self) -> String {
        format!(
            "{}{}",
            "A".repeat(self.a as usize),
            "B".repeat(self.b as usize)
        )
    }

    /// Keep labels of length <= 4 unchanged; compress longer labels as `aAbB`.
    pub fn short_label(self) -> String {
        if self.a + self.b <= 4 {
            self.label()
        } else {
            format!("{}A{}B", self.a, self.b)
        }
    }

    pub fn copy_number(self) -> u8 {
        self.a + self.b
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoverageCenter {
    pub cov_a: u32,
    pub cov_b: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SmudgeContainer {
    pub structure: Structure,
    pub rows: Vec<SmuRow>,
    pub size: u64,
    pub mode_center: CoverageCenter,
    pub relative_size: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Fishnet {
    pub lambda: f64,
    /// Containers in current fishnet order: B outer loop, then A.
    pub containers: Vec<SmudgeContainer>,
    /// Non-error rows outside every strict fishnet interval.
    pub unassigned: Vec<AnnotatedRow>,
    /// Full non-error total, including noise and unassigned rows.
    pub genomic_total: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StructuralRow {
    pub row: SmuRow,
    pub peak: i32,
    pub structure: Option<Structure>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LocalReannotation {
    pub rows: Vec<StructuralRow>,
    /// Local peaks merged by identical rounded structure.
    pub containers: Vec<SmudgeContainer>,
    pub warnings: Vec<String>,
}

/// Build strict-open-interval fishnet containers for a candidate lambda.
pub fn build_fishnet(aggregation: &LocalAggregation, lambda: f64) -> SmudgeplotResult<Fishnet> {
    validate_lambda(lambda)?;
    let mut containers = Vec::new();
    let mut assigned = vec![false; aggregation.rows.len()];

    for b in 1..=8u32 {
        for a in b..=(16 - b) {
            let structure = Structure::new(a, b)?;
            let mut selected = Vec::new();
            for (index, annotated) in aggregation.rows.iter().enumerate() {
                if annotated.peak == ERROR_PEAK {
                    continue;
                }
                if inside_interval(annotated.row.cov_b, b, lambda)
                    && inside_interval(annotated.row.cov_a, a, lambda)
                {
                    selected.push(annotated.row);
                    assigned[index] = true;
                }
            }
            if !selected.is_empty() {
                containers.push(container_from_rows(
                    structure,
                    selected,
                    aggregation.stats.genomic,
                )?);
            }
        }
    }

    let unassigned = aggregation
        .rows
        .iter()
        .enumerate()
        .filter(|(index, annotated)| annotated.peak != ERROR_PEAK && !assigned[*index])
        .map(|(_, annotated)| *annotated)
        .collect();
    Ok(Fishnet {
        lambda,
        containers,
        unassigned,
        genomic_total: aggregation.stats.genomic,
    })
}

fn inside_interval(coverage: u32, copies: u32, lambda: f64) -> bool {
    let lower = if copies == 1 {
        0.0
    } else {
        lambda * (f64::from(copies) - 0.5)
    };
    let upper = lambda * (f64::from(copies) + 0.5);
    lower < f64::from(coverage) && f64::from(coverage) < upper
}

/// Assign local peaks to structures using round-ties-even at their mode centers.
pub fn reannotate_local(
    aggregation: &LocalAggregation,
    lambda: f64,
) -> SmudgeplotResult<LocalReannotation> {
    validate_lambda(lambda)?;
    if aggregation.stats.error_fraction >= 0.7 {
        return Ok(LocalReannotation {
            rows: aggregation
                .rows
                .iter()
                .map(|annotated| StructuralRow {
                    row: annotated.row,
                    peak: annotated.peak,
                    structure: None,
                })
                .collect(),
            containers: Vec::new(),
            warnings: vec![format!(
                "error fraction {:.6} is >= 0.7; lambda diagnostics are retained but local reannotation is skipped",
                aggregation.stats.error_fraction
            )],
        });
    }

    let peaks: BTreeSet<i32> = aggregation
        .rows
        .iter()
        .filter_map(|annotated| (annotated.peak > 0).then_some(annotated.peak))
        .collect();
    let mut warnings = Vec::new();
    let mut grouped: Vec<(Structure, Vec<SmuRow>)> = Vec::new();
    let mut peak_structures = BTreeMap::new();

    for peak in peaks {
        let rows: Vec<_> = aggregation
            .rows
            .iter()
            .filter(|annotated| annotated.peak == peak)
            .map(|annotated| annotated.row)
            .collect();
        let mode = mode_center(&rows).expect("a discovered peak has at least one row");
        let rounded_a = (f64::from(mode.cov_a) / lambda).round_ties_even();
        let rounded_b = (f64::from(mode.cov_b) / lambda).round_ties_even();
        if !rounded_a.is_finite()
            || !rounded_b.is_finite()
            || rounded_a < 1.0
            || rounded_b < 1.0
            || rounded_a < rounded_b
            || rounded_a + rounded_b > 16.0
        {
            warnings.push(format!(
                "local peak {peak} at ({}, {}) produced invalid structure a={rounded_a}, b={rounded_b}; skipped",
                mode.cov_b, mode.cov_a
            ));
            continue;
        }
        let structure = Structure::new(rounded_a as u32, rounded_b as u32)?;
        peak_structures.insert(peak, structure);
        if let Some((_, existing)) = grouped
            .iter_mut()
            .find(|(existing_structure, _)| *existing_structure == structure)
        {
            existing.extend(rows);
        } else {
            grouped.push((structure, rows));
        }
    }

    let containers = grouped
        .into_iter()
        .map(|(structure, rows)| container_from_rows(structure, rows, aggregation.stats.genomic))
        .collect::<SmudgeplotResult<Vec<_>>>()?;
    let rows = aggregation
        .rows
        .iter()
        .map(|annotated| StructuralRow {
            row: annotated.row,
            peak: annotated.peak,
            structure: peak_structures.get(&annotated.peak).copied(),
        })
        .collect();
    Ok(LocalReannotation {
        rows,
        containers,
        warnings,
    })
}

fn mode_center(rows: &[SmuRow]) -> Option<CoverageCenter> {
    let mut best: Option<&SmuRow> = None;
    for row in rows {
        if best.is_none_or(|current| row.freq > current.freq) {
            best = Some(row);
        }
    }
    best.map(|row| CoverageCenter {
        cov_a: row.cov_a,
        cov_b: row.cov_b,
    })
}

fn container_from_rows(
    structure: Structure,
    rows: Vec<SmuRow>,
    genomic_total: u64,
) -> SmudgeplotResult<SmudgeContainer> {
    let mut size = 0u64;
    for row in &rows {
        size = checked_add(size, row.freq, "smudge size")?;
    }
    let mode_center = mode_center(&rows).ok_or(SmudgeplotError::InvalidStructure(
        "empty container".to_string(),
    ))?;
    let relative_size = if genomic_total == 0 {
        0.0
    } else {
        size as f64 / genomic_total as f64
    };
    Ok(SmudgeContainer {
        structure,
        rows,
        size,
        mode_center,
        relative_size,
    })
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CopyNumberFraction {
    pub copy_number: u8,
    pub size: u64,
    pub fraction: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StructureSummary {
    pub structure: Structure,
    pub label: String,
    pub short_label: String,
    pub size: u64,
    pub fraction: f64,
}

/// Descriptive fishnet statistics, not an evolutionary ploidy prediction.
#[derive(Debug, Clone, PartialEq)]
pub struct DescriptiveSummary {
    pub copy_numbers: Vec<CopyNumberFraction>,
    pub dominant_copy_number: Option<u8>,
    pub dominant_fraction: f64,
    pub smudges: Vec<StructureSummary>,
    pub top_smudges: Vec<StructureSummary>,
    pub warnings: Vec<String>,
}

impl DescriptiveSummary {
    pub fn from_fishnet(fishnet: &Fishnet) -> SmudgeplotResult<Self> {
        let mut by_copy_number = BTreeMap::<u8, u64>::new();
        let mut smudges = Vec::new();
        for container in &fishnet.containers {
            let copy_number = container.structure.copy_number();
            let size = by_copy_number.entry(copy_number).or_insert(0);
            *size = checked_add(*size, container.size, "copy-number size")?;
            smudges.push(StructureSummary {
                structure: container.structure,
                label: container.structure.label(),
                short_label: container.structure.short_label(),
                size: container.size,
                fraction: container.relative_size,
            });
        }

        let copy_numbers: Vec<_> = by_copy_number
            .into_iter()
            .map(|(copy_number, size)| CopyNumberFraction {
                copy_number,
                size,
                fraction: fraction(size, fishnet.genomic_total),
            })
            .collect();
        let dominant = copy_numbers
            .iter()
            .max_by(|left, right| {
                left.size
                    .cmp(&right.size)
                    // Reverse copy-number ordering so a tie selects the lower value.
                    .then_with(|| right.copy_number.cmp(&left.copy_number))
            })
            .map(|entry| (entry.copy_number, entry.fraction));
        let mut ranked = smudges.clone();
        ranked.sort_by_key(|smudge| std::cmp::Reverse(smudge.size));
        let top_smudges = ranked
            .into_iter()
            .filter(|smudge| smudge.fraction >= 0.03)
            .collect();
        let warnings = vec![
            "Dominant copy number is descriptive and is not a proven evolutionary ploidy."
                .to_string(),
            "AB can also indicate recent duplication/paralogs or erroneous pairs.".to_string(),
            "AAAB and AABB support different copy-number interpretations; do not treat them as interchangeable.".to_string(),
            "Repeats can inflate copy-number signal, while divergent homologs can deflate it."
                .to_string(),
        ];
        Ok(Self {
            copy_numbers,
            dominant_copy_number: dominant.map(|entry| entry.0),
            dominant_fraction: dominant.map_or(0.0, |entry| entry.1),
            smudges,
            top_smudges,
            warnings,
        })
    }
}

fn fraction(size: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        size as f64 / total as f64
    }
}

fn checked_add(left: u64, right: u64, context: &'static str) -> SmudgeplotResult<u64> {
    left.checked_add(right)
        .ok_or(SmudgeplotError::ArithmeticOverflow(context))
}

fn validate_lambda(lambda: f64) -> SmudgeplotResult<()> {
    if !lambda.is_finite() || lambda <= 0.0 {
        return Err(SmudgeplotError::InvalidLambda(
            "lambda must be positive and finite".to_string(),
        ));
    }
    Ok(())
}
