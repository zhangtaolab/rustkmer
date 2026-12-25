//! Unified query contract for positional, `-b` batch, `-i` interactive and sequence modes.
//!
//! Implements §3.4-1:
//! - `InvalidKeyPolicy`:
//!   - `Zero` (default): lowercase `acgt` uppercased; valid keys output `<UPPER>\t<count>`;
//!     invalid tokens (wrong length or non-ACGT like `N`) output `<RAW>\t0` without
//!     querying the DB, stderr summary `invalid_keys=N` (`rc=0` when at least one valid
//!     key exists, `rc=4` when zero valid keys exist).
//!   - `Error`: precheck whole batch before querying; any invalid token returns `rc=4`
//!     and writes zero output bytes.
//!   - `Skip`: skip invalid tokens (`skipped N invalid lines` on stderr); zero valid
//!     keys returns `rc=4`.
//! - `QueryFormat`: `tsv` (`key\tcount`, default), `plain` (count column only),
//!   `json` (`[{"key":...,"count":...}]` valid JSON array), `csv` (`key,count` header).
//! - Internal probe set is sorted and deduplicated (one batched DB probe call) while
//!   output preserves original input order and duplicate multiplicity.

use std::collections::HashMap;

use serde::Serialize;

use crate::database::UnifiedQueryReader;
use crate::error::{ProcessingError, ProcessingResult};

/// Policy for tokens that are not valid length-`k` ACGT k-mers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvalidKeyPolicy {
    Zero,
    Error,
    Skip,
}

impl InvalidKeyPolicy {
    pub fn parse(name: &str) -> ProcessingResult<Self> {
        match name {
            "zero" => Ok(Self::Zero),
            "error" => Ok(Self::Error),
            "skip" => Ok(Self::Skip),
            other => Err(ProcessingError::usage(format!(
                "Unknown invalid-key policy '{}': expected zero, error, or skip",
                other
            ))),
        }
    }
}

/// Output row serialization format for `query`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryFormat {
    Tsv,
    Plain,
    Json,
    Csv,
}

impl QueryFormat {
    pub fn parse(name: &str) -> ProcessingResult<Self> {
        match name {
            "tsv" => Ok(Self::Tsv),
            "plain" => Ok(Self::Plain),
            "json" => Ok(Self::Json),
            "csv" => Ok(Self::Csv),
            other => Err(ProcessingError::usage(format!(
                "Unknown query format '{}': expected tsv, plain, json, or csv",
                other
            ))),
        }
    }
}

/// Summary counts for one token batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueryBatchStats {
    pub total_tokens: usize,
    pub valid_keys: usize,
    pub invalid_keys: usize,
}

/// Successful token batch result (formatted output bytes + stats for stderr).
#[derive(Debug)]
pub struct QueryTokenResult {
    pub output: Vec<u8>,
    pub stats: QueryBatchStats,
}

/// A valid k-mer check: exact byte length `k` and ASCII A/C/G/T (case-insensitive).
#[inline]
pub fn is_valid_kmer_token(token: &str, k: usize) -> bool {
    token.len() == k
        && token
            .bytes()
            .all(|b| matches!(b, b'A' | b'C' | b'G' | b'T' | b'a' | b'c' | b'g' | b't'))
}

#[derive(Serialize)]
struct JsonRow<'a> {
    key: &'a str,
    count: u32,
}

fn push_csv_field(out: &mut Vec<u8>, field: &str) {
    if field
        .bytes()
        .any(|b| matches!(b, b',' | b'"' | b'\n' | b'\r'))
    {
        out.push(b'"');
        for &b in field.as_bytes() {
            if b == b'"' {
                out.extend_from_slice(b"\"\"");
            } else {
                out.push(b);
            }
        }
        out.push(b'"');
    } else {
        out.extend_from_slice(field.as_bytes());
    }
}

/// Incremental formatter shared by whole-batch and streaming sequence modes.
/// For `json`, `start`/`push_row`/`finish` emit one valid `[...]` array.
pub struct RowFormatter {
    format: QueryFormat,
    started: bool,
    emitted_rows: usize,
}

impl RowFormatter {
    pub fn new(format: QueryFormat) -> Self {
        Self {
            format,
            started: false,
            emitted_rows: 0,
        }
    }

    pub fn start(&mut self, out: &mut Vec<u8>) {
        if self.started {
            return;
        }
        match self.format {
            QueryFormat::Json => out.push(b'['),
            QueryFormat::Csv => out.extend_from_slice(b"key,count\n"),
            QueryFormat::Tsv | QueryFormat::Plain => {}
        }
        self.started = true;
    }

    pub fn push_row(&mut self, out: &mut Vec<u8>, key: &str, count: u32) {
        self.start(out);
        match self.format {
            QueryFormat::Tsv => {
                out.extend_from_slice(key.as_bytes());
                out.push(b'\t');
                out.extend_from_slice(count.to_string().as_bytes());
                out.push(b'\n');
            }
            QueryFormat::Plain => {
                out.extend_from_slice(count.to_string().as_bytes());
                out.push(b'\n');
            }
            QueryFormat::Csv => {
                push_csv_field(out, key);
                out.push(b',');
                out.extend_from_slice(count.to_string().as_bytes());
                out.push(b'\n');
            }
            QueryFormat::Json => {
                if self.emitted_rows > 0 {
                    out.push(b',');
                }
                // Serialization of string key + u32 cannot fail on String writer.
                if let Ok(json) = serde_json::to_vec(&JsonRow { key, count }) {
                    out.extend_from_slice(&json);
                }
            }
        }
        self.emitted_rows += 1;
    }

    pub fn finish(&mut self, out: &mut Vec<u8>) {
        self.start(out);
        if self.format == QueryFormat::Json {
            out.extend_from_slice(b"]\n");
        }
    }
}

/// Unified query service over a [`UnifiedQueryReader`].
pub struct QueryService<'a> {
    reader: &'a mut UnifiedQueryReader,
}

impl<'a> QueryService<'a> {
    pub fn new(reader: &'a mut UnifiedQueryReader) -> Self {
        Self { reader }
    }

    /// Query an already-validated list of uppercase k-mers in sorted/deduplicated
    /// internal order and map counts back to the exact input order and multiplicity.
    pub fn query_valid_upper(&mut self, valid_upper_keys: &[String]) -> ProcessingResult<Vec<u32>> {
        if valid_upper_keys.is_empty() {
            return Ok(Vec::new());
        }
        let mut unique_keys: Vec<String> = valid_upper_keys.to_vec();
        unique_keys.sort_unstable();
        unique_keys.dedup();

        let probed = self.reader.query_multiple(&unique_keys)?;
        if probed.len() != unique_keys.len() {
            return Err(ProcessingError::database_error(
                "Internal query batch returned mismatched result count",
            ));
        }
        let mut counts: HashMap<&str, u32> = HashMap::with_capacity(unique_keys.len());
        for (key, (_, count)) in unique_keys.iter().zip(probed) {
            counts.insert(key.as_str(), count);
        }
        Ok(valid_upper_keys
            .iter()
            .map(|k| counts.get(k.as_str()).copied().unwrap_or(0))
            .collect())
    }

    /// Execute token queries atomically under `policy`. Any policy violation or
    /// all-invalid input returns `Err` (`exit_code = 4`) before producing output bytes.
    pub fn run_tokens(
        &mut self,
        tokens: &[String],
        policy: InvalidKeyPolicy,
        only_present: bool,
        format: QueryFormat,
    ) -> ProcessingResult<QueryTokenResult> {
        let k = self.reader.get_info().kmer_size as usize;
        let mut upper_or_none: Vec<Option<String>> = Vec::with_capacity(tokens.len());
        let mut valid_count = 0usize;
        let mut invalid_count = 0usize;
        let mut first_invalid: Option<&str> = None;

        for token in tokens {
            if is_valid_kmer_token(token, k) {
                valid_count += 1;
                upper_or_none.push(Some(token.to_ascii_uppercase()));
            } else {
                invalid_count += 1;
                if first_invalid.is_none() {
                    first_invalid = Some(token.as_str());
                }
                upper_or_none.push(None);
            }
        }

        if policy == InvalidKeyPolicy::Error {
            if let Some(bad) = first_invalid {
                return Err(ProcessingError::invalid_input(format!(
                    "Invalid k-mer '{}' (expected length {} with only A/C/G/T bases); invalid_keys={}",
                    bad, k, invalid_count
                )));
            }
            if valid_count == 0 {
                return Err(ProcessingError::invalid_input(
                    "No valid k-mer keys to query (valid_keys=0)",
                ));
            }
        } else if valid_count == 0 {
            return Err(ProcessingError::invalid_input(format!(
                "No valid k-mer keys to query (valid_keys=0, invalid_keys={}, policy={})",
                invalid_count,
                match policy {
                    InvalidKeyPolicy::Zero => "zero",
                    InvalidKeyPolicy::Skip => "skip",
                    InvalidKeyPolicy::Error => "error",
                }
            )));
        }

        let valid_upper: Vec<String> = upper_or_none.iter().flatten().cloned().collect();
        let queried_counts = self.query_valid_upper(&valid_upper)?;

        let mut out = Vec::with_capacity(tokens.len().saturating_mul(16));
        let mut fmt = RowFormatter::new(format);
        fmt.start(&mut out);
        let mut cursor = 0usize;
        for (token, maybe_upper) in tokens.iter().zip(&upper_or_none) {
            match maybe_upper {
                Some(upper) => {
                    let count = queried_counts.get(cursor).copied().unwrap_or(0);
                    cursor += 1;
                    if !only_present || count > 0 {
                        fmt.push_row(&mut out, upper, count);
                    }
                }
                None => {
                    // Under zero policy invalid tokens report count 0 (filtered by --only-present).
                    if policy == InvalidKeyPolicy::Zero && !only_present {
                        fmt.push_row(&mut out, token, 0);
                    }
                }
            }
        }
        fmt.finish(&mut out);

        Ok(QueryTokenResult {
            output: out,
            stats: QueryBatchStats {
                total_tokens: tokens.len(),
                valid_keys: valid_count,
                invalid_keys: invalid_count,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_token_rules() {
        assert!(is_valid_kmer_token("ACGTA", 5));
        assert!(is_valid_kmer_token("acgta", 5));
        assert!(!is_valid_kmer_token("ACGTN", 5));
        assert!(!is_valid_kmer_token("AC", 5));
        assert!(!is_valid_kmer_token("ACXTA", 5));
    }

    #[test]
    fn formatter_json_csv_plain_tsv_shapes() {
        let mut fmt = RowFormatter::new(QueryFormat::Json);
        let mut buf = Vec::new();
        fmt.start(&mut buf);
        fmt.push_row(&mut buf, "ACGT", 3);
        fmt.push_row(&mut buf, "a,\"b", 0);
        fmt.finish(&mut buf);
        let v: serde_json::Value = serde_json::from_slice(&buf).unwrap();
        assert_eq!(v[0]["key"], "ACGT");
        assert_eq!(v[0]["count"], 3);
        assert_eq!(v[1]["key"], "a,\"b");

        let mut empty = Vec::new();
        let mut efmt = RowFormatter::new(QueryFormat::Json);
        efmt.finish(&mut empty);
        assert_eq!(empty, b"[]\n");

        let mut csv = Vec::new();
        let mut cfmt = RowFormatter::new(QueryFormat::Csv);
        cfmt.start(&mut csv);
        cfmt.push_row(&mut csv, "a,b", 2);
        cfmt.finish(&mut csv);
        assert_eq!(csv, b"key,count\n\"a,b\",2\n");

        let mut plain = Vec::new();
        let mut pfmt = RowFormatter::new(QueryFormat::Plain);
        pfmt.push_row(&mut plain, "ACGT", 7);
        pfmt.finish(&mut plain);
        assert_eq!(plain, b"7\n");
    }
}
