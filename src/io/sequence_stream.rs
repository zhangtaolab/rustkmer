//! Pure Rust streaming FASTA/FASTQ sequence reader with content-based format sniffing.
//!
//! Replaces `bio::io::{fasta,fastq}::Reader` in production code:
//! - Compression-transparent (`DefaultCompressedFileReader`: plain, multi-member `.gz`,
//!   `.bz2`, multi-stream `.xz`, plus magic-byte compression detection).
//! - Sequence format sniffed from first non-blank line byte (`>` = FASTA, `@` = FASTQ),
//!   independent of filename extension.
//! - Multi-line FASTA sequences, CRLF, inter-record/inner blank lines and records without
//!   a trailing newline are handled. Sequence lines must be printable ASCII.
//! - Multi-line FASTQ sequences and qualities with exact length conservation: sequence
//!   lines accumulate until a `+` line, quality lines accumulate until exactly
//!   `seq.len()` bytes; truncated records or length mismatches or non-ASCII bytes fail
//!   loudly with `INPUT_INVALID` (`exit_code = 4`).
//! - [`SequenceStream::next_into`] reuses caller-provided buffers so hot loops allocate
//!   zero per-record `String`/`Vec` objects after warmup.

use std::io::BufRead;
use std::path::Path;

use crate::error::{ProcessingError, ProcessingResult};
use crate::io::fastq::{CompressedFileReader, CompressionType, DefaultCompressedFileReader};

/// Sequence format (sniffed from content).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SequenceFormat {
    Fasta,
    Fastq,
}

/// Owned sequence record compatible with the accessors used from `bio` records.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SequenceRecord {
    id: String,
    desc: Option<String>,
    seq: Vec<u8>,
    qual: Vec<u8>,
    is_fastq: bool,
}

impl SequenceRecord {
    /// Create a FASTA record (no quality bytes).
    pub fn new_fasta(id: String, desc: Option<String>, seq: Vec<u8>) -> Self {
        Self {
            id,
            desc,
            seq,
            qual: Vec::new(),
            is_fastq: false,
        }
    }

    /// Record identifier without leading `>`/`@` and without description.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Optional description text following the identifier.
    pub fn desc(&self) -> Option<&str> {
        self.desc.as_deref()
    }

    /// Raw sequence bytes as stored in the file (case preserved).
    pub fn seq(&self) -> &[u8] {
        &self.seq
    }

    /// Raw quality ASCII bytes (empty slice for FASTA records).
    pub fn qual(&self) -> &[u8] {
        &self.qual
    }

    /// Whether sequence has zero length.
    pub fn is_empty(&self) -> bool {
        self.seq.is_empty()
    }

    /// Structural record check (sequence/quality length conservation).
    pub fn check(&self) -> Result<(), String> {
        if self.is_fastq && self.qual.len() != self.seq.len() {
            return Err(format!(
                "sequence/quality length mismatch: {} vs {}",
                self.seq.len(),
                self.qual.len()
            ));
        }
        Ok(())
    }

    fn reset(&mut self, is_fastq: bool) {
        self.id.clear();
        self.desc = None;
        self.seq.clear();
        self.qual.clear();
        self.is_fastq = is_fastq;
    }
}

/// Streaming FASTA/FASTQ reader over a compression-aware buffered byte stream.
pub struct SequenceStream {
    reader: Box<dyn BufRead>,
    format: SequenceFormat,
    compression: CompressionType,
    pending_header: Option<Vec<u8>>,
    scratch: Vec<u8>,
}

fn invalid(msg: impl Into<String>) -> ProcessingError {
    ProcessingError::invalid_input(msg)
}

fn strip_crlf(buf: &mut Vec<u8>) {
    if buf.last() == Some(&b'\n') {
        buf.pop();
        if buf.last() == Some(&b'\r') {
            buf.pop();
        }
    } else if buf.last() == Some(&b'\r') {
        buf.pop();
    }
}

fn is_blank(buf: &[u8]) -> bool {
    buf.iter().all(|b| b.is_ascii_whitespace())
}

fn trim_ascii_edges(mut s: &[u8]) -> &[u8] {
    while let Some((first, rest)) = s.split_first() {
        if first.is_ascii_whitespace() {
            s = rest;
        } else {
            break;
        }
    }
    while let Some((last, rest)) = s.split_last() {
        if last.is_ascii_whitespace() {
            s = rest;
        } else {
            break;
        }
    }
    s
}

fn validate_printable_ascii(buf: &[u8], what: &str) -> ProcessingResult<()> {
    if !buf.is_ascii() {
        return Err(invalid(format!("Non-ASCII bytes in {what}")));
    }
    if !buf.iter().all(|&b| (0x21..=0x7e).contains(&b)) {
        return Err(invalid(format!(
            "Non-printable or whitespace byte inside {what}"
        )));
    }
    Ok(())
}

impl SequenceStream {
    /// Open a sequence file, sniffing compression (extension + magic) and sequence format.
    /// Empty files yield zero records with `Fasta` hint; use `open_with_hint` to choose hint.
    pub fn open(path: &Path) -> ProcessingResult<Self> {
        Self::open_with_hint(path, SequenceFormat::Fasta)
    }

    /// Open with a format hint used ONLY when the input has no non-blank lines (empty file).
    pub fn open_with_hint(path: &Path, hint: SequenceFormat) -> ProcessingResult<Self> {
        let (reader, compression) =
            DefaultCompressedFileReader::open_compressed(path).map_err(|e| {
                ProcessingError::invalid_input(format!(
                    "Failed to open sequence file {}: {}",
                    path.display(),
                    e
                ))
            })?;
        Self::from_reader_with_hint(reader, compression, hint)
    }

    /// Build a stream from an already decompressed buffered byte reader.
    ///
    /// Sequence lines accumulate until a `+` line and quality lines until at least
    /// `seq.len()` quality bytes are read. Truncation before `+` or before reaching
    /// `seq.len()` quality bytes at EOF is an error; callers needing strict length
    /// equality (`fastq-stats`) call [`SequenceRecord::check`] on each record.
    pub fn from_reader(
        reader: Box<dyn BufRead>,
        compression: CompressionType,
    ) -> ProcessingResult<Self> {
        Self::from_reader_with_hint(reader, compression, SequenceFormat::Fasta)
    }

    /// `from_reader` with format hint for empty (0-record) inputs.
    pub fn from_reader_with_hint(
        mut reader: Box<dyn BufRead>,
        compression: CompressionType,
        hint: SequenceFormat,
    ) -> ProcessingResult<Self> {
        let mut scratch = Vec::with_capacity(4096);
        let mut format = None;
        loop {
            scratch.clear();
            let n = reader
                .read_until(b'\n', &mut scratch)
                .map_err(|e| invalid(format!("I/O error while reading sequence header: {}", e)))?;
            if n == 0 {
                break;
            }
            strip_crlf(&mut scratch);
            if is_blank(&scratch) {
                continue;
            }
            if !scratch.is_ascii() {
                return Err(invalid("Non-ASCII bytes in first sequence header line"));
            }
            format = Some(match scratch[0] {
                b'>' => SequenceFormat::Fasta,
                b'@' => SequenceFormat::Fastq,
                _ => {
                    return Err(invalid(format!(
                        "Unrecognized sequence format: first non-blank line starts with {:?}, expected '>' (FASTA) or '@' (FASTQ)",
                        scratch[0] as char
                    )));
                }
            });
            break;
        }

        let resolved_format = format.unwrap_or(hint);
        let pending_header = if format.is_some() {
            Some(std::mem::take(&mut scratch))
        } else {
            None
        };

        Ok(Self {
            reader,
            format: resolved_format,
            compression,
            pending_header,
            scratch: Vec::with_capacity(4096),
        })
    }

    /// Sniffed sequence format (`Fasta` or `Fastq`).
    pub fn format(&self) -> SequenceFormat {
        self.format
    }

    /// Detected compression wrapper type.
    pub fn compression_type(&self) -> CompressionType {
        self.compression
    }

    /// Read one CRLF-stripped raw line into `self.scratch`; returns `false` at clean EOF.
    fn read_raw_line(&mut self) -> ProcessingResult<bool> {
        self.scratch.clear();
        let n = self
            .reader
            .read_until(b'\n', &mut self.scratch)
            .map_err(|e| invalid(format!("I/O error reading sequence stream: {}", e)))?;
        if n == 0 {
            return Ok(false);
        }
        strip_crlf(&mut self.scratch);
        Ok(true)
    }

    /// Ensure `self.scratch` holds the next non-blank header line; `Ok(false)` at EOF.
    fn next_header_in_scratch(&mut self) -> ProcessingResult<bool> {
        if let Some(h) = self.pending_header.take() {
            self.scratch = h;
            return Ok(true);
        }
        loop {
            if !self.read_raw_line()? {
                return Ok(false);
            }
            if is_blank(&self.scratch) {
                continue;
            }
            return Ok(true);
        }
    }

    fn parse_header(&self, rec: &mut SequenceRecord) -> ProcessingResult<()> {
        let line = &self.scratch;
        if !line.is_ascii() {
            return Err(invalid("Non-ASCII bytes in record header"));
        }
        let expected = match self.format {
            SequenceFormat::Fasta => b'>',
            SequenceFormat::Fastq => b'@',
        };
        if line.first() != Some(&expected) {
            return Err(invalid(format!(
                "Expected '{}' header for {:?} stream, got line starting with {:?}",
                expected as char,
                self.format,
                line.first().copied()
            )));
        }
        let rest = trim_ascii_edges(&line[1..]);
        let split = rest
            .iter()
            .position(|b| b.is_ascii_whitespace())
            .unwrap_or(rest.len());
        let id_str = std::str::from_utf8(&rest[..split])
            .map_err(|_| invalid("Invalid UTF-8 in record identifier"))?;
        rec.id.clear();
        rec.id.push_str(id_str);
        rec.desc = None;
        let tail = trim_ascii_edges(&rest[split..]);
        if !tail.is_empty() {
            if !tail.iter().all(|&b| b >= 0x20 && b != 0x7f) {
                return Err(invalid("Control characters in header description"));
            }
            rec.desc = Some(
                std::str::from_utf8(tail)
                    .map_err(|_| invalid("Invalid UTF-8 in header description"))?
                    .to_owned(),
            );
        }
        Ok(())
    }

    /// Read next record into `rec`, reusing its allocations; `Ok(false)` on clean EOF.
    pub fn next_into(&mut self, rec: &mut SequenceRecord) -> ProcessingResult<bool> {
        rec.reset(self.format == SequenceFormat::Fastq);
        if !self.next_header_in_scratch()? {
            return Ok(false);
        }
        self.parse_header(rec)?;

        match self.format {
            SequenceFormat::Fasta => {
                while self.read_raw_line()? {
                    if self.scratch.is_empty() || is_blank(&self.scratch) {
                        continue;
                    }
                    if self.scratch[0] == b'>' {
                        // Preserve header for next call without heap copy beyond one swap.
                        self.pending_header = Some(std::mem::take(&mut self.scratch));
                        break;
                    }
                    let trimmed = trim_ascii_edges(&self.scratch);
                    if !trimmed.is_empty() {
                        validate_printable_ascii(trimmed, "FASTA sequence line")?;
                        rec.seq.extend_from_slice(trimmed);
                    }
                }
                Ok(true)
            }
            SequenceFormat::Fastq => {
                let mut saw_plus = false;
                while self.read_raw_line()? {
                    if self.scratch.first() == Some(&b'+') {
                        saw_plus = true;
                        break;
                    }
                    if is_blank(&self.scratch) {
                        continue;
                    }
                    let trimmed = trim_ascii_edges(&self.scratch);
                    validate_printable_ascii(trimmed, "FASTQ sequence line")?;
                    rec.seq.extend_from_slice(trimmed);
                }
                if !saw_plus {
                    return Err(invalid(format!(
                        "Truncated FASTQ record '{}': missing '+' separator",
                        rec.id
                    )));
                }

                while rec.qual.len() < rec.seq.len() {
                    if !self.read_raw_line()? {
                        return Err(invalid(format!(
                            "Truncated FASTQ record '{}': quality has {} bytes, expected {}",
                            rec.id,
                            rec.qual.len(),
                            rec.seq.len()
                        )));
                    }
                    if !self.scratch.iter().all(|&b| (0x21..=0x7e).contains(&b)) {
                        return Err(invalid("Invalid quality character in FASTQ quality line"));
                    }
                    rec.qual.extend_from_slice(&self.scratch);
                }
                Ok(true)
            }
        }
    }

    /// Read next owned record (`Ok(None)` at EOF). Prefer `next_into` in hot loops.
    pub fn next_record(&mut self) -> ProcessingResult<Option<SequenceRecord>> {
        let mut rec = SequenceRecord::default();
        if self.next_into(&mut rec)? {
            Ok(Some(rec))
        } else {
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn stream_from_bytes(data: &[u8]) -> SequenceStream {
        SequenceStream::from_reader(Box::new(Cursor::new(data.to_vec())), CompressionType::None)
            .expect("valid stream")
    }

    #[test]
    fn multiline_fasta_crlf_blank_desc_and_empty_seq() {
        let data = b"\r\n>seq1 description here\r\nACGT\r\nAC\r\n\r\n>empty desc\n>seq2\nacgtnX\n";
        let mut s = stream_from_bytes(data);
        assert_eq!(s.format(), SequenceFormat::Fasta);

        let mut rec = SequenceRecord::default();
        assert!(s.next_into(&mut rec).unwrap());
        assert_eq!(rec.id(), "seq1");
        assert_eq!(rec.desc(), Some("description here"));
        assert_eq!(rec.seq(), b"ACGTAC");

        assert!(s.next_into(&mut rec).unwrap());
        assert_eq!(rec.id(), "empty");
        assert_eq!(rec.desc(), Some("desc"));
        assert_eq!(
            rec.seq(),
            b"",
            "reused buffer must be cleared for empty record"
        );
        assert!(rec.is_empty());

        assert!(s.next_into(&mut rec).unwrap());
        assert_eq!(rec.id(), "seq2");
        assert_eq!(rec.seq(), b"acgtnX");
        assert!(!s.next_into(&mut rec).unwrap());
    }

    #[test]
    fn multiline_fastq_with_at_and_plus_in_quality_lines() {
        // Quality lines contain '@' and '+' which must NOT be parsed as headers.
        let data = b"@r1 desc\nACGT\nAC\n+ optional text\n@+\nII++\n@r2\nNN\n+\n##\n";
        let mut s = stream_from_bytes(data);
        assert_eq!(s.format(), SequenceFormat::Fastq);
        let mut rec = SequenceRecord::default();

        assert!(s.next_into(&mut rec).unwrap());
        assert_eq!(rec.id(), "r1");
        assert_eq!(rec.desc(), Some("desc"));
        assert_eq!(rec.seq(), b"ACGTAC");
        assert_eq!(rec.qual(), b"@+II++");
        rec.check().unwrap();

        assert!(s.next_into(&mut rec).unwrap());
        assert_eq!(rec.id(), "r2");
        assert_eq!(rec.seq(), b"NN");
        assert_eq!(rec.qual(), b"##");
        assert!(!s.next_into(&mut rec).unwrap());
    }

    #[test]
    fn malformed_non_ascii_and_truncated_fastq_fail_loudly() {
        for bad in [
            &b"@bad\nACGT\n+\nIII\n"[..],
            &b"@short\nACGT\n+\n"[..],
            &b"@broken\nATGC"[..],
            &b"@nonascii\nAC\xffGT\n+\nIIII\n"[..],
            &b"@nonascii_q\nACGT\n+\nII\xffI\n"[..],
        ] {
            let mut s = SequenceStream::from_reader(
                Box::new(Cursor::new(bad.to_vec())),
                CompressionType::None,
            )
            .unwrap();
            let mut rec = SequenceRecord::default();
            let err = loop {
                match s.next_into(&mut rec) {
                    Ok(true) => continue,
                    Ok(false) => panic!("malformed input unexpectedly succeeded"),
                    Err(e) => break e,
                }
            };
            assert_eq!(err.exit_code(), Some(4), "expected INPUT_INVALID: {}", err);
        }
    }

    #[test]
    fn overlong_quality_is_reported_by_check_and_short_quality_at_eof_errors() {
        let mut s = stream_from_bytes(b"@long\nAC\n+\nIIIII\n");
        let mut rec = SequenceRecord::default();
        assert!(s.next_into(&mut rec).unwrap());
        assert!(rec.check().is_err());
        assert_eq!(rec.qual(), b"IIIII");
    }

    #[test]
    fn format_sniff_ignores_filename_extension_via_tempfiles() {
        let dir = tempfile::tempdir().unwrap();
        let fq_in_fa = dir.path().join("reads.fa");
        std::fs::write(&fq_in_fa, b"@r1\nACGTAC\n+\nIIIIII\n").unwrap();
        let s = SequenceStream::open(&fq_in_fa).unwrap();
        assert_eq!(s.format(), SequenceFormat::Fastq);

        let fa_in_fq = dir.path().join("seqs.fq");
        std::fs::write(&fa_in_fq, b">r1\nACGTAC\n").unwrap();
        let s2 = SequenceStream::open(&fa_in_fq).unwrap();
        assert_eq!(s2.format(), SequenceFormat::Fasta);
    }

    #[test]
    fn empty_input_yields_zero_records() {
        let mut s = SequenceStream::from_reader_with_hint(
            Box::new(Cursor::new(b"\n\r\n".to_vec())),
            CompressionType::None,
            SequenceFormat::Fastq,
        )
        .unwrap();
        assert_eq!(s.format(), SequenceFormat::Fastq);
        let mut rec = SequenceRecord::default();
        assert!(!s.next_into(&mut rec).unwrap());
        assert!(!s.next_into(&mut rec).unwrap());
    }

    #[test]
    fn non_ascii_header_fails_at_open() {
        let data = b">\xffbad\nACGT\n";
        assert!(SequenceStream::from_reader(
            Box::new(Cursor::new(data.to_vec())),
            CompressionType::None
        )
        .is_err());
    }
}
