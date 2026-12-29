//! Strict reader for `# rustkmer-text v1` text k-mer count tables.
//!
//! Per the P15 format contract (§3.3-B):
//! - Magic `RKDB` always routes to binary parsing (never text fallback).
//! - Non-RKDB files are accepted ONLY when the first line strictly matches
//!   `# rustkmer-text v1 k=<k> canonical=<0|1> total=<N>`; bare headerless TSV or
//!   arbitrary text is rejected with `INPUT_INVALID` (exit code 4).
//! - Body rules: no NUL bytes anywhere; exactly `total` data lines; LF line
//!   endings (CRLF tolerated by stripping a single trailing `\r`, final newline
//!   mandatory); every line `^[ACGT]{k}\t[0-9]+$` with count fitting `u32`; keys
//!   globally unique; on `canonical=1` every key must satisfy `min(s, rc) == s`.
//! - Bounded memory budget; exceeding it fails loudly and suggests `convert` to
//!   `.rkdb` rather than silently returning `0` or OOMing.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

use crate::database::format::{DatabaseHeader, KmerEntry, DATABASE_MAGIC, DATABASE_VERSION};
use crate::error::{ProcessingError, ProcessingResult};
use crate::kmer::canonical::canonical_kmer_u128;
use crate::kmer::encoding::encode_kmer_bytes_u128;

/// Magic prefix of a text database header line.
pub const TEXT_MAGIC_PREFIX: &str = "# rustkmer-text v1";

/// Upper bound on the estimated in-memory budget for a single text table (8 GiB).
const MAX_TEXT_BUDGET_BYTES: u64 = 8 * 1024 * 1024 * 1024;

/// Maximum k supported by 2-bit `u128` packing.
const MAX_TEXT_K: u32 = 64;

/// Content-level database file kind detected from leading bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DatabaseFileKind {
    /// Binary `.rkdb` v2 (or legacy `RKDB` magic with non-v3 version handled by v2 reader) starting with `RKDB` magic.
    Binary,
    /// Binary `.rkdb` v3 (`RKDB` magic and `version == 3` u16 LE at bytes 4..6).
    BinaryV3,
    /// Text count table starting with a valid `# rustkmer-text v1 ...` header.
    Text,
    /// Jellyfish `.jf` database (`binary/sorted`), sniffed from 9-digit ASCII header length + `{`.
    Jellyfish,
    /// KMC `.kmc_pre`/`.kmc_suf` database, sniffed from `KMCP` marker.
    Kmc,
    /// KFF v1 `.kff` database, sniffed from `KFF` leading signature.
    Kff,
    /// Native large-k (`k > 64`) sorted binary container starting with 8-byte `RKDBK1\0\0` magic.
    LargeK,
}

/// User-facing `--db-format` selector for database commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum DbFormatArg {
    /// Auto-detect database container format from content bytes (magic/header sniffing)
    #[value(name = "auto")]
    Auto,
    /// Require RKDB v2 or v3 container
    #[value(name = "rkdb")]
    Rkdb,
    /// Require Jellyfish `.jf` (`binary/sorted`) container
    #[value(name = "jf", alias = "jellyfish")]
    Jf,
    /// Require KMC `.kmc_pre`/`.kmc_suf` container (prefix, .kmc_pre, or .kmc_suf path)
    #[value(name = "kmc")]
    Kmc,
    /// Require KFF (K-mer File Format) `.kff` container
    #[value(name = "kff")]
    Kff,
}

/// Detect database kind and enforce an optional explicit `--db-format` constraint.
pub fn resolve_db_kind(path: &Path, hint: DbFormatArg) -> ProcessingResult<DatabaseFileKind> {
    let kind = detect_database_file_kind(path)?;
    let ok = match hint {
        DbFormatArg::Auto => true,
        // `--db-format rkdb` accepts any native RustKmer database container, including
        // the large-k (k > 64) RKDBK1 container alongside RKDB v2/v3.
        DbFormatArg::Rkdb => matches!(
            kind,
            DatabaseFileKind::Binary | DatabaseFileKind::BinaryV3 | DatabaseFileKind::LargeK
        ),
        DbFormatArg::Jf => kind == DatabaseFileKind::Jellyfish,
        DbFormatArg::Kmc => kind == DatabaseFileKind::Kmc,
        DbFormatArg::Kff => kind == DatabaseFileKind::Kff,
    };
    if !ok {
        return Err(ProcessingError::invalid_input(format!(
            "Database {} has detected format {:?}, which does not match requested --db-format {:?}",
            path.display(),
            kind,
            hint
        )));
    }
    Ok(kind)
}

fn invalid_format(path: &Path) -> ProcessingError {
    ProcessingError::invalid_input(format!(
        "Unrecognized database format for '{}': missing RKDB magic and strict '# rustkmer-text v1 k=<k> canonical=<0|1> total=<N>' header",
        path.display()
    ))
}

/// Detect database file kind from content bytes (magic/header sniffing, never bare extension).
pub fn detect_database_file_kind(path: &Path) -> ProcessingResult<DatabaseFileKind> {
    if !path.is_file() && crate::database::kmc_format::kmc_files_exist(path) {
        let (pre, _) = crate::database::kmc_format::resolve_kmc_paths(path)?;
        let mut pf = File::open(&pre).map_err(|e| {
            ProcessingError::with_context(format!("Cannot open database {}", pre.display()), e)
        })?;
        let mut m = [0u8; 4];
        let pn = pf.read(&mut m).unwrap_or(0);
        if pn == 4 && m == *b"KMCP" {
            return Ok(DatabaseFileKind::Kmc);
        }
        return Err(invalid_format(path));
    }

    let file = File::open(path).map_err(|e| {
        ProcessingError::with_context(format!("Cannot open database {}", path.display()), e)
    })?;
    let mut reader = BufReader::new(file);
    let mut head = [0u8; 16];
    let n = reader
        .read(&mut head)
        .map_err(|e| ProcessingError::with_context("Cannot read database header", e))?;
    // Check the 8-byte large-k magic BEFORE 4-byte `RKDB` so `RKDBK1\0\0` never
    // routes to the v2/v3 u128 readers.
    if n >= 8 && head[0..8] == crate::largek::LARGEK_MAGIC {
        return Ok(DatabaseFileKind::LargeK);
    }
    if n >= 4 && head[0..4] == DATABASE_MAGIC[..] {
        if n >= 6 && u16::from_le_bytes([head[4], head[5]]) == 3 {
            return Ok(DatabaseFileKind::BinaryV3);
        }
        return Ok(DatabaseFileKind::Binary);
    }
    if n >= 4 && head[0..4] == *b"KMCP" {
        crate::database::kmc_format::resolve_kmc_paths(path)?;
        return Ok(DatabaseFileKind::Kmc);
    }
    if crate::database::jf_format::is_jf_magic(&head[..n]) {
        return Ok(DatabaseFileKind::Jellyfish);
    }
    if crate::database::kff_format::is_kff_magic(&head[..n]) {
        return Ok(DatabaseFileKind::Kff);
    }

    // Non-RKDB: must begin with a strictly valid text header line.
    let mut reader = BufReader::new(File::open(path).map_err(|e| {
        ProcessingError::with_context(format!("Cannot open database {}", path.display()), e)
    })?);
    let mut first = String::new();
    let bytes = reader.read_line(&mut first).map_err(|e| {
        ProcessingError::invalid_input(format!("Invalid text header encoding: {}", e))
    })?;
    if bytes == 0 || !first.ends_with('\n') {
        return Err(invalid_format(path));
    }
    let trimmed = first.trim_end_matches(['\r', '\n']);
    if trimmed.starts_with(TEXT_MAGIC_PREFIX) && parse_header_line(trimmed).is_ok() {
        Ok(DatabaseFileKind::Text)
    } else {
        Err(invalid_format(path))
    }
}

/// Strictly validated in-memory text database.
#[derive(Debug, Clone)]
pub struct TextDbReader {
    header: DatabaseHeader,
    entries: Vec<KmerEntry>,
    index: HashMap<u128, u32>,
}

struct ParsedTextHeader {
    k: usize,
    canonical: bool,
    total: u64,
}

impl TextDbReader {
    /// Open and strictly validate a headered text database from disk.
    pub fn from_file(path: &Path) -> ProcessingResult<Self> {
        let file = File::open(path).map_err(|e| {
            ProcessingError::with_context(
                format!("Cannot open text database {}", path.display()),
                e,
            )
        })?;
        let mut reader = BufReader::new(file);

        let first_line =
            read_next_text_line(&mut reader, 1)?.ok_or_else(|| invalid_format(path))?;
        if !first_line.starts_with(TEXT_MAGIC_PREFIX) {
            return Err(invalid_format(path));
        }
        let parsed = parse_header_line(&first_line)?;

        // Budget guard applied before any bulk allocation.
        let per_row = (parsed.k as u64).saturating_mul(4).saturating_add(48);
        let est_bytes = parsed.total.saturating_mul(per_row);
        if est_bytes > MAX_TEXT_BUDGET_BYTES {
            return Err(ProcessingError::invalid_input(format!(
                "Text database exceeds memory budget: declared total={} estimated {} bytes > {} byte budget; convert to .rkdb first",
                parsed.total, est_bytes, MAX_TEXT_BUDGET_BYTES
            )));
        }

        let initial_cap = (parsed.total.min(1_000_000)) as usize;
        let mut entries = Vec::with_capacity(initial_cap);
        let mut index = HashMap::with_capacity(initial_cap);

        let mut line_no: u64 = 1;
        loop {
            line_no += 1;
            let line = match read_next_text_line(&mut reader, line_no)? {
                Some(l) => l,
                None => break,
            };

            if line.is_empty() || line.starts_with('#') {
                return Err(ProcessingError::invalid_input(format!(
                    "Unexpected blank or comment line {} in text database body",
                    line_no
                )));
            }

            let (seq, cnt_str) = line.split_once('\t').ok_or_else(|| {
                ProcessingError::invalid_input(format!("Line {} missing TAB separator", line_no))
            })?;
            if cnt_str.contains('\t') || seq.is_empty() || cnt_str.is_empty() {
                return Err(ProcessingError::invalid_input(format!(
                    "Line {} must have exactly one TAB-separated SEQ and COUNT field",
                    line_no
                )));
            }

            if seq.len() != parsed.k || !seq.bytes().all(|b| matches!(b, b'A' | b'C' | b'G' | b'T'))
            {
                return Err(ProcessingError::invalid_input(format!(
                    "Line {} sequence {:?} must be {} uppercase ACGT bases",
                    line_no, seq, parsed.k
                )));
            }
            if !cnt_str.bytes().all(|b| b.is_ascii_digit()) {
                return Err(ProcessingError::invalid_input(format!(
                    "Line {} count {:?} is not an unsigned integer",
                    line_no, cnt_str
                )));
            }
            let count: u32 = cnt_str.parse().map_err(|_| {
                ProcessingError::invalid_input(format!(
                    "Line {} count {} exceeds u32 range",
                    line_no, cnt_str
                ))
            })?;

            let encoded = encode_kmer_bytes_u128(seq.as_bytes()).map_err(|e| {
                ProcessingError::invalid_input(format!(
                    "Line {} sequence cannot be encoded: {}",
                    line_no, e
                ))
            })?;
            if parsed.canonical {
                let canon = canonical_kmer_u128(encoded, parsed.k).map_err(|e| {
                    ProcessingError::invalid_input(format!(
                        "Line {} canonical check failed: {}",
                        line_no, e
                    ))
                })?;
                if canon != encoded {
                    return Err(ProcessingError::invalid_input(format!(
                        "Line {} sequence {} is not canonical while canonical=1",
                        line_no, seq
                    )));
                }
            }

            if index.insert(encoded, count).is_some() {
                return Err(ProcessingError::invalid_input(format!(
                    "Duplicate k-mer key {} at line {}",
                    seq, line_no
                )));
            }
            entries.push(KmerEntry {
                kmer: encoded,
                count,
            });

            if (entries.len() as u64) > parsed.total {
                return Err(ProcessingError::invalid_input(format!(
                    "Text database has more than declared total={} rows (at least {} seen)",
                    parsed.total,
                    entries.len()
                )));
            }
        }

        let row_count = entries.len() as u64;
        if row_count != parsed.total {
            return Err(ProcessingError::invalid_input(format!(
                "Text database row count mismatch: header total={} but {} data rows read",
                parsed.total, row_count
            )));
        }

        let file_size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        let header = DatabaseHeader {
            magic: *DATABASE_MAGIC,
            version: DATABASE_VERSION,
            kmer_size: parsed.k as u8,
            canonical: parsed.canonical,
            // Non-indexed text table: never advertised as binary-searchable.
            sorted: false,
            total_kmers: row_count,
            unique_kmers: row_count,
            data_offset: 42,
            index_offset: 0,
            file_size,
        };

        Ok(Self {
            header,
            entries,
            index,
        })
    }

    /// Database header synthesized from validated text content.
    pub fn get_info(&self) -> &DatabaseHeader {
        &self.header
    }

    /// All entries in file order.
    pub fn entries(&self) -> &[KmerEntry] {
        &self.entries
    }

    /// Look up a single k-mer sequence (case-sensitive ACGT).
    pub fn query_kmer(&self, kmer: &str) -> ProcessingResult<Option<u32>> {
        if kmer.len() != self.header.kmer_size as usize {
            return Ok(None);
        }
        let encoded = match encode_kmer_bytes_u128(kmer.as_bytes()) {
            Ok(e) => e,
            Err(_) => return Ok(None),
        };
        let encoded = if self.header.canonical {
            canonical_kmer_u128(encoded, self.header.kmer_size as usize)?
        } else {
            encoded
        };
        Ok(self.index.get(&encoded).copied())
    }

    /// Look up multiple k-mers in input order (missing keys map to count 0).
    pub fn query_multiple(&self, kmers: &[String]) -> ProcessingResult<Vec<(String, u32)>> {
        let mut out = Vec::with_capacity(kmers.len());
        for k in kmers {
            let count = self.query_kmer(k)?.unwrap_or(0);
            out.push((k.clone(), count));
        }
        Ok(out)
    }
}

fn read_next_text_line<R: BufRead>(
    reader: &mut R,
    line_no: u64,
) -> ProcessingResult<Option<String>> {
    let mut line = String::new();
    let n = reader.read_line(&mut line).map_err(|e| {
        ProcessingError::invalid_input(format!("Cannot read line {}: {}", line_no, e))
    })?;
    if n == 0 {
        return Ok(None);
    }
    if line.contains('\0') {
        return Err(ProcessingError::invalid_input(format!(
            "Line {} contains NUL byte",
            line_no
        )));
    }
    if !line.ends_with('\n') {
        return Err(ProcessingError::invalid_input(format!(
            "Line {} missing trailing LF newline",
            line_no
        )));
    }
    let body = &line[..line.len() - 1];
    let body = body.strip_suffix('\r').unwrap_or(body);
    Ok(Some(body.to_string()))
}

fn parse_header_line(line: &str) -> ProcessingResult<ParsedTextHeader> {
    let tokens: Vec<&str> = line.split(' ').collect();
    if tokens.len() != 6
        || tokens[0] != "#"
        || tokens[1] != "rustkmer-text"
        || tokens[2] != "v1"
        || tokens[3].is_empty()
        || tokens[4].is_empty()
        || tokens[5].is_empty()
    {
        return Err(ProcessingError::invalid_input(format!(
            "Malformed text database header (expected '# rustkmer-text v1 k=<k> canonical=<0|1> total=<N>'): {:?}",
            line
        )));
    }
    let k_str = tokens[3]
        .strip_prefix("k=")
        .ok_or_else(|| ProcessingError::invalid_input("Header field 4 must be k=<k>"))?;
    if k_str.is_empty() || !k_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ProcessingError::invalid_input("Header k must be digits"));
    }
    let k: u32 = k_str
        .parse()
        .map_err(|_| ProcessingError::invalid_input("Header k out of range"))?;
    if !(1..=MAX_TEXT_K).contains(&k) {
        return Err(ProcessingError::invalid_input(format!(
            "Header k={} outside 1..=64",
            k
        )));
    }

    let canonical = match tokens[4] {
        "canonical=0" => false,
        "canonical=1" => true,
        _ => {
            return Err(ProcessingError::invalid_input(
                "Header canonical must be canonical=0 or canonical=1",
            ))
        }
    };

    let total_str = tokens[5]
        .strip_prefix("total=")
        .ok_or_else(|| ProcessingError::invalid_input("Header field 6 must be total=<N>"))?;
    if total_str.is_empty() || !total_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ProcessingError::invalid_input(
            "Header total must be digits",
        ));
    }
    let total: u64 = total_str
        .parse()
        .map_err(|_| ProcessingError::invalid_input("Header total out of u64 range"))?;

    Ok(ParsedTextHeader {
        k: k as usize,
        canonical,
        total,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn write_temp(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("rk_text_reader_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join(format!("{}_{}", name, std::line!()));
        let mut f = File::create(&p).unwrap();
        f.write_all(bytes).unwrap();
        p
    }

    #[test]
    fn headered_valid_tsv_round_trips() {
        let p = write_temp(
            "valid_h.txt",
            b"# rustkmer-text v1 k=3 canonical=0 total=2\nACG\t5\nTTG\t2\n",
        );
        assert_eq!(
            detect_database_file_kind(&p).unwrap(),
            DatabaseFileKind::Text
        );
        let r = TextDbReader::from_file(&p).unwrap();
        assert_eq!(r.get_info().total_kmers, 2);
        assert!(!r.get_info().canonical);
        assert!(!r.get_info().sorted);
        assert_eq!(r.query_kmer("ACG").unwrap(), Some(5));
        assert_eq!(r.query_kmer("AAA").unwrap(), None);
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn headered_crlf_lines_accepted() {
        let p = write_temp(
            "crlf.txt",
            b"# rustkmer-text v1 k=3 canonical=0 total=2\r\nACG\t5\r\nTTG\t2\r\n",
        );
        let r = TextDbReader::from_file(&p).unwrap();
        assert_eq!(r.query_kmer("TTG").unwrap(), Some(2));
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn bare_tsv_and_garbage_rejected_rc4() {
        for (i, bytes) in [
            &b"ACG\t5\nTTG\t2\n"[..],
            &b"hello world\n"[..],
            &b""[..],
            &b"# rustkmer-text v1 bad header\nACG\t5\n"[..],
        ]
        .iter()
        .enumerate()
        {
            let p = write_temp(&format!("bare_{}", i), bytes);
            assert!(
                detect_database_file_kind(&p).is_err(),
                "case {} should fail sniff",
                i
            );
            assert!(TextDbReader::from_file(&p).is_err());
            let _ = std::fs::remove_file(p);
        }
    }

    #[test]
    fn malformed_inputs_rejected_with_exit_4() {
        let bad: &[&[u8]] = &[
            b"# rustkmer-text v1 k=3 canonical=0 total=1\nACG\t5",
            b"# rustkmer-text v1 k=3 canonical=0 total=2\nACG\t5\n",
            b"# rustkmer-text v1 k=3 canonical=0 total=1\nACG\t5\nACG\t7\n",
            b"# rustkmer-text v1 k=3 canonical=0 total=1\nACG\t5\nTTG\t2\n",
            b"# rustkmer-text v1 k=3 canonical=1 total=1\nTGT\t5\n",
            b"# rustkmer-text v1 k=3 canonical=0 total=2\nACG\txyz\nTTG\t2\n",
            b"# rustkmer-text v1 k=3 canonical=0 total=2\nACG\t5\n\n",
            b"# rustkmer-text v1 k=3 canonical=0 total=1\nACG\t5\0\n",
            b"# rustkmer-text v1 k=3 canonical=0 total=2\nAAAA\t1\nACG\t2\n",
            b"# rustkmer-text v1 k=999999999 canonical=0 total=999999999999\n",
        ];
        for (i, bytes) in bad.iter().enumerate() {
            let p = write_temp(&format!("bad_{}", i), bytes);
            let err = TextDbReader::from_file(&p).unwrap_err();
            assert_eq!(
                err.exit_code(),
                Some(4),
                "case {} expected exit code 4: {:?}",
                i,
                err
            );
            let _ = std::fs::remove_file(p);
        }
    }
}
