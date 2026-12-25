use std::io::BufRead;

use super::error::{ProfileError, Result};

/// One strictly ordered pair in a two-column k-mer histogram.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HistogramBin {
    pub coverage: u64,
    pub frequency: u64,
}

/// Aggregate counts are kept in `u128` so ordinary `u64` inputs cannot overflow
/// a `u64` coverage-times-frequency sum.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HistogramStats {
    pub total_distinct: u128,
    pub total_kmers: u128,
    pub max_coverage: u64,
}

/// A parsed histogram. Duplicate and decreasing coverage values are rejected;
/// zero coverage and zero frequency are both valid.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Histogram {
    bins: Vec<HistogramBin>,
}

impl Histogram {
    /// Parse exactly two unsigned-integer columns separated by ASCII whitespace.
    /// Blank lines, comments, headers, and extra columns are not accepted.
    pub fn parse(input: &str) -> Result<Self> {
        let mut bins = Vec::new();
        for (index, line) in input.lines().enumerate() {
            let line_number = index + 1;
            let fields: Vec<&str> = line.split_whitespace().collect();
            if fields.len() != 2 {
                return Err(ProfileError::MalformedRow { line: line_number });
            }
            let coverage = parse_integer(fields[0], line_number, 1)?;
            let frequency = parse_integer(fields[1], line_number, 2)?;
            if let Some(previous) = bins.last().map(|bin: &HistogramBin| bin.coverage) {
                if coverage <= previous {
                    return Err(ProfileError::NonIncreasingCoverage {
                        line: line_number,
                        previous,
                        found: coverage,
                    });
                }
            }
            bins.push(HistogramBin {
                coverage,
                frequency,
            });
        }
        if bins.is_empty() {
            return Err(ProfileError::EmptyHistogram);
        }
        Ok(Self { bins })
    }

    pub fn from_reader<R: BufRead>(reader: R) -> Result<Self> {
        let mut input = String::new();
        for line in reader.lines() {
            input.push_str(&line?);
            input.push('\n');
        }
        Self::parse(&input)
    }

    pub fn from_bins(bins: Vec<HistogramBin>) -> Result<Self> {
        if bins.is_empty() {
            return Err(ProfileError::EmptyHistogram);
        }
        for (index, pair) in bins.windows(2).enumerate() {
            if pair[1].coverage <= pair[0].coverage {
                return Err(ProfileError::NonIncreasingCoverage {
                    line: index + 2,
                    previous: pair[0].coverage,
                    found: pair[1].coverage,
                });
            }
        }
        Ok(Self { bins })
    }

    pub fn bins(&self) -> &[HistogramBin] {
        &self.bins
    }

    pub fn statistics(&self) -> Result<HistogramStats> {
        let mut total_distinct = 0_u128;
        let mut total_kmers = 0_u128;
        for bin in &self.bins {
            total_distinct = total_distinct
                .checked_add(u128::from(bin.frequency))
                .ok_or(ProfileError::StatisticsOverflow)?;
            let weighted = u128::from(bin.coverage)
                .checked_mul(u128::from(bin.frequency))
                .ok_or(ProfileError::StatisticsOverflow)?;
            total_kmers = total_kmers
                .checked_add(weighted)
                .ok_or(ProfileError::StatisticsOverflow)?;
        }
        Ok(HistogramStats {
            total_distinct,
            total_kmers,
            max_coverage: self.bins.last().map_or(0, |bin| bin.coverage),
        })
    }
}

fn parse_integer(field: &str, line: usize, column: usize) -> Result<u64> {
    field
        .parse::<u64>()
        .map_err(|_| ProfileError::InvalidInteger {
            line,
            column,
            value: field.to_owned(),
        })
}

/// Two-column histogram input convention (§3.5-D-1).
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, clap::ValueEnum)]
pub enum HistFormat {
    /// `coverage<TAB>frequency` (rustkmer / Jellyfish histo style, default)
    #[value(name = "rk-jf")]
    RkJf,
    /// Reversed column order `frequency<TAB>count` (`frequency` = distinct-mer count first column, coverage second column)
    #[value(name = "meryl")]
    Meryl,
}

impl HistFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RkJf => "rk-jf",
            Self::Meryl => "meryl",
        }
    }
}

/// Echoed input histogram summary and integrity guard results (§3.5-D-1/2).
#[derive(Clone, Debug, serde::Serialize)]
pub struct HistogramInputSummary {
    pub hist_format: String,
    pub numeric_rows: usize,
    pub total_distinct: u64,
    pub total_kmer_observations: u64,
    pub min_coverage: u64,
    pub max_coverage: u64,
    pub coverage_monotonic_increasing: bool,
    pub comments_and_headers_tolerated: bool,
    pub histogram_truncation_suspected: bool,
}

fn looks_like_hist_header(fields: &[&str]) -> bool {
    let joined = fields.join(" ").to_ascii_lowercase();
    joined.contains("coverage")
        || joined.contains("frequency")
        || joined.contains("count")
        || joined.contains("cov")
        || joined.contains("freq")
}

/// Tolerant histogram parser for the CLI (`profile`):
/// - tolerates `#` comments, blank lines and a leading column header row;
/// - supports `--hist-format rk-jf|meryl` explicit column orders;
/// - in `rk-jf` mode detects non-increasing first column (reversed column order
///   signature) and returns `SuspectedColumnOrder` (mapped to CLI exit code 4);
/// - detects FastK `32,767` clip pileup and isolated terminal overflow spikes.
pub fn parse_histogram_input(
    input: &str,
    format: HistFormat,
) -> Result<(Histogram, HistogramInputSummary)> {
    let mut raw_pairs: Vec<(u64, u64, usize)> = Vec::new();
    let mut skipped_meta_lines = 0usize;
    let mut header_skipped = false;

    for (index, raw) in input.lines().enumerate() {
        let line_number = index + 1;
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            skipped_meta_lines += 1;
            continue;
        }
        let fields: Vec<&str> = trimmed.split_whitespace().collect();
        if fields.len() != 2 {
            if raw_pairs.is_empty() && !header_skipped && looks_like_hist_header(&fields) {
                header_skipped = true;
                skipped_meta_lines += 1;
                continue;
            }
            return Err(ProfileError::MalformedRow { line: line_number });
        }
        let parse_col = |col: usize| -> Result<Option<u64>> {
            match fields[col].parse::<u64>() {
                Ok(v) => Ok(Some(v)),
                Err(_) => {
                    if raw_pairs.is_empty() && !header_skipped && looks_like_hist_header(&fields) {
                        Ok(None)
                    } else {
                        Err(ProfileError::InvalidInteger {
                            line: line_number,
                            column: col + 1,
                            value: fields[col].to_owned(),
                        })
                    }
                }
            }
        };
        let Some(a) = parse_col(0)? else {
            header_skipped = true;
            skipped_meta_lines += 1;
            continue;
        };
        let Some(b) = parse_col(1)? else {
            header_skipped = true;
            skipped_meta_lines += 1;
            continue;
        };
        raw_pairs.push((a, b, line_number));
    }

    if raw_pairs.is_empty() {
        return Err(ProfileError::EmptyHistogram);
    }

    if format == HistFormat::RkJf {
        for pair in raw_pairs.windows(2) {
            let prev_c1 = pair[0].0;
            let cur_c1 = pair[1].0;
            if cur_c1 <= prev_c1 {
                return Err(ProfileError::SuspectedColumnOrder(format!(
                    "first column is not increasing ({} -> {} at line {}); reversed frequency/coverage columns suspected",
                    prev_c1, cur_c1, pair[1].2
                )));
            }
        }
    }

    let mut bins = Vec::with_capacity(raw_pairs.len());
    for (a, b, _) in &raw_pairs {
        let (coverage, frequency) = match format {
            HistFormat::RkJf => (*a, *b),
            HistFormat::Meryl => (*b, *a),
        };
        bins.push(HistogramBin {
            coverage,
            frequency,
        });
    }
    let histogram = Histogram::from_bins(bins)?;
    let stats = histogram.statistics()?;
    let min_coverage = histogram.bins().first().map_or(0, |b| b.coverage);
    let max_coverage = stats.max_coverage;
    let last_freq = histogram.bins().last().map_or(0, |b| b.frequency);
    let prev_nonzero = histogram
        .bins()
        .iter()
        .rev()
        .skip(1)
        .find(|b| b.frequency > 0)
        .map_or(0, |b| b.frequency);

    let fastk_clip_32767 = max_coverage == 32_767 && last_freq > 100;
    let terminal_overflow_spike =
        last_freq > 10_000 && prev_nonzero > 0 && last_freq > 50u64.saturating_mul(prev_nonzero);
    let histogram_truncation_suspected = fastk_clip_32767 || terminal_overflow_spike;

    Ok((
        histogram,
        HistogramInputSummary {
            hist_format: format.as_str().to_owned(),
            numeric_rows: raw_pairs.len(),
            total_distinct: u64::try_from(stats.total_distinct)
                .map_err(|_| ProfileError::StatisticsOverflow)?,
            total_kmer_observations: u64::try_from(stats.total_kmers)
                .map_err(|_| ProfileError::StatisticsOverflow)?,
            min_coverage,
            max_coverage,
            coverage_monotonic_increasing: true,
            comments_and_headers_tolerated: skipped_meta_lines > 0,
            histogram_truncation_suspected,
        },
    ))
}
