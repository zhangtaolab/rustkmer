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
