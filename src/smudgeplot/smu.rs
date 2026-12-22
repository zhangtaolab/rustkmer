use crate::smudgeplot::{SmudgeplotError, SmudgeplotResult};
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::io::{BufRead, Write};

/// One nonzero cell of a sparse two-dimensional coverage-pair histogram.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SmuRow {
    /// Minor coverage (`min(count_u, count_v)`).
    pub cov_b: u32,
    /// Major coverage (`max(count_u, count_v)`).
    pub cov_a: u32,
    /// Number of pairs represented by this cell.
    pub freq: u64,
}

impl SmuRow {
    pub fn new(cov_b: u32, cov_a: u32, freq: u64) -> SmudgeplotResult<Self> {
        let row = Self { cov_b, cov_a, freq };
        row.validate()?;
        Ok(row)
    }

    pub fn total(self) -> u64 {
        u64::from(self.cov_a) + u64::from(self.cov_b)
    }

    pub(crate) fn validate(self) -> SmudgeplotResult<()> {
        if self.cov_b == 0 || self.cov_a < self.cov_b || self.freq == 0 {
            return Err(SmudgeplotError::InvalidSmuRow(format!(
                "expected covA >= covB > 0 and freq > 0, got ({}, {}, {})",
                self.cov_b, self.cov_a, self.freq
            )));
        }
        self.cov_a
            .checked_add(self.cov_b)
            .ok_or(SmudgeplotError::ArithmeticOverflow("SMU total coverage"))?;
        Ok(())
    }
}

/// A validated sparse SMU table, ordered by total coverage then minor coverage.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SmuTable {
    rows: Vec<SmuRow>,
}

impl SmuTable {
    /// Build a table, merging duplicate coordinates with checked `u64` addition.
    pub fn from_rows(rows: impl IntoIterator<Item = SmuRow>) -> SmudgeplotResult<Self> {
        let mut cells = BTreeMap::<(u32, u32), u64>::new();
        for row in rows {
            row.validate()?;
            let freq = cells.entry((row.cov_b, row.cov_a)).or_insert(0);
            *freq = freq
                .checked_add(row.freq)
                .ok_or(SmudgeplotError::ArithmeticOverflow("SMU cell frequency"))?;
        }
        let mut rows: Vec<_> = cells
            .into_iter()
            .map(|((cov_b, cov_a), freq)| SmuRow { cov_b, cov_a, freq })
            .collect();
        rows.sort_by(compare_total_minor);
        Ok(Self { rows })
    }

    /// Parse the headerless, unsigned, three-column `(covB, covA, freq)` format.
    pub fn read_from<R: BufRead>(reader: R) -> SmudgeplotResult<Self> {
        let mut rows = Vec::new();
        for (line_index, line) in reader.lines().enumerate() {
            let line_number = line_index + 1;
            let line = line?;
            let fields: Vec<_> = line.split_whitespace().collect();
            if fields.len() != 3 {
                return Err(parse_error(
                    line_number,
                    "expected exactly three whitespace-separated columns",
                ));
            }
            if fields
                .iter()
                .any(|field| field.is_empty() || !field.bytes().all(|b| b.is_ascii_digit()))
            {
                return Err(parse_error(
                    line_number,
                    "all columns must contain unsigned decimal integers only",
                ));
            }
            let cov_b = fields[0]
                .parse::<u32>()
                .map_err(|_| parse_error(line_number, "covB is outside the supported u32 range"))?;
            let cov_a = fields[1]
                .parse::<u32>()
                .map_err(|_| parse_error(line_number, "covA is outside the supported u32 range"))?;
            let freq = fields[2]
                .parse::<u64>()
                .map_err(|_| parse_error(line_number, "freq is outside the supported u64 range"))?;
            let row = SmuRow::new(cov_b, cov_a, freq)
                .map_err(|error| parse_error(line_number, &error.to_string()))?;
            rows.push(row);
        }
        Self::from_rows(rows)
    }

    pub fn parse_str(input: &str) -> SmudgeplotResult<Self> {
        Self::read_from(std::io::Cursor::new(input.as_bytes()))
    }

    /// Write headerless tab-separated rows in canonical SMU order.
    pub fn write_to<W: Write>(&self, mut writer: W) -> SmudgeplotResult<()> {
        for row in &self.rows {
            writeln!(writer, "{}\t{}\t{}", row.cov_b, row.cov_a, row.freq)?;
        }
        Ok(())
    }

    pub fn rows(&self) -> &[SmuRow] {
        &self.rows
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }
}

fn compare_total_minor(left: &SmuRow, right: &SmuRow) -> Ordering {
    left.total()
        .cmp(&right.total())
        .then_with(|| left.cov_b.cmp(&right.cov_b))
}

fn parse_error(line: usize, message: &str) -> SmudgeplotError {
    SmudgeplotError::SmuParse {
        line,
        message: message.to_string(),
    }
}
