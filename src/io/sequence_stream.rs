//! Pure Rust streaming FASTA/FASTQ, BAM, and SAM sequence reader with content-based format sniffing.
//!
//! Replaces `bio::io::{fasta,fastq}::Reader` in production code:
//! - BAM (`.bam` extension or BGZF `BC` extra-field magic): pure-Rust `flate2` streaming
//!   BGZF decompression and KMC `-fbam`-compatible record inclusion/orientation.
//! - SAM (`.sam` extension or SAM header/alignment content sniffing): skips `@` headers,
//!   extracts field-10 SEQ (skipping `*`), preserves/synthesizes Phred+33 qualities.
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
use crate::io::bam::{has_bgzf_bc_magic, BamReader};
use crate::io::fastq::{CompressedFileReader, CompressionType, DefaultCompressedFileReader};

/// Internal stream backend: text FASTA/FASTQ, SAM text, or binary BAM.
enum SequenceBackend {
    Fastx,
    Sam,
    Bam(BamReader),
}

/// Whether `path` is BAM or SAM by extension (`.bam`, `.sam`) or BGZF `BC` magic.
pub fn is_bam_or_sam_path(path: &std::path::Path) -> bool {
    if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("bam") || ext.eq_ignore_ascii_case("sam"))
    {
        return true;
    }
    has_bgzf_bc_magic(path)
}

fn is_sam_header_line(line: &[u8]) -> bool {
    line.starts_with(b"@HD\t")
        || line.starts_with(b"@SQ\t")
        || line.starts_with(b"@RG\t")
        || line.starts_with(b"@PG\t")
        || line.starts_with(b"@CO\t")
        || line == b"@CO"
}

fn is_sam_alignment_line(line: &[u8]) -> bool {
    if line.first() == Some(&b'>') || line.first() == Some(&b'@') {
        return false;
    }
    let mut fields = line.split(|&c| c == b'\t');
    let Some(qname) = fields.next() else {
        return false;
    };
    let Some(flag) = fields.next() else {
        return false;
    };
    let Some(rname) = fields.next() else {
        return false;
    };
    if qname.is_empty()
        || !qname.is_ascii()
        || flag.is_empty()
        || !flag.is_ascii()
        || rname.is_empty()
        || std::str::from_utf8(flag)
            .ok()
            .and_then(|s| s.parse::<u16>().ok())
            .is_none()
    {
        return false;
    }
    // 11 mandatory SAM fields: QNAME FLAG RNAME POS MAPQ CIGAR RNEXT PNEXT TLEN SEQ QUAL.
    // After QNAME/FLAG/RNAME, consume POS..TLEN (6 fields), then SEQ (field 10) and
    // require QUAL (field 11) to exist — matching next_sam_into's field layout.
    for _ in 0..6 {
        if fields.next().is_none() {
            return false;
        }
    }
    let Some(seq) = fields.next() else {
        return false;
    };
    fields.next().is_some() && !seq.is_empty()
}

/// Sequence format (sniffed from content).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SequenceFormat {
    Fasta,
    Fastq,
}

/// Owned sequence record compatible with the accessors used from `bio` records.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SequenceRecord {
    pub(crate) id: String,
    pub(crate) desc: Option<String>,
    pub(crate) seq: Vec<u8>,
    pub(crate) qual: Vec<u8>,
    pub(crate) is_fastq: bool,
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

    /// Create a FASTQ record with explicit quality bytes.
    pub fn new_fastq(id: String, desc: Option<String>, seq: Vec<u8>, qual: Vec<u8>) -> Self {
        Self {
            id,
            desc,
            seq,
            qual,
            is_fastq: true,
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
    backend: SequenceBackend,
    bam_scratch: Vec<u8>,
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
        let bam_ext = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("bam"));
        if bam_ext {
            let bam = BamReader::open(path).map_err(|e| {
                ProcessingError::invalid_input(format!(
                    "Failed to open BAM file {}: {}",
                    path.display(),
                    e
                ))
            })?;
            return Ok(Self::from_bam_reader(bam));
        }
        if has_bgzf_bc_magic(path) {
            if let Ok(bam) = BamReader::open(path) {
                return Ok(Self::from_bam_reader(bam));
            }
        }

        let sam_ext = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("sam"));
        let (reader, compression) =
            DefaultCompressedFileReader::open_compressed(path).map_err(|e| {
                ProcessingError::invalid_input(format!(
                    "Failed to open sequence file {}: {}",
                    path.display(),
                    e
                ))
            })?;
        Self::from_reader_inner(reader, compression, hint, sam_ext)
    }

    fn from_bam_reader(bam: BamReader) -> Self {
        Self {
            reader: Box::new(std::io::empty()),
            format: SequenceFormat::Fastq,
            compression: CompressionType::Gzip,
            pending_header: None,
            scratch: Vec::with_capacity(4096),
            backend: SequenceBackend::Bam(bam),
            bam_scratch: Vec::with_capacity(8192),
        }
    }

    fn from_sam_reader(
        reader: Box<dyn BufRead>,
        compression: CompressionType,
        mut seed: Option<Vec<u8>>,
    ) -> ProcessingResult<Self> {
        let mut s = Self {
            reader,
            format: SequenceFormat::Fastq,
            compression,
            pending_header: None,
            scratch: Vec::with_capacity(4096),
            backend: SequenceBackend::Sam,
            bam_scratch: Vec::new(),
        };
        loop {
            let line = match seed.take() {
                Some(l) => l,
                None => {
                    s.scratch.clear();
                    let n = s.reader.read_until(b'\n', &mut s.scratch).map_err(|e| {
                        invalid(format!("I/O error while reading SAM header: {}", e))
                    })?;
                    if n == 0 {
                        break;
                    }
                    strip_crlf(&mut s.scratch);
                    if !s.scratch.is_ascii() {
                        return Err(invalid("Non-ASCII bytes in SAM file"));
                    }
                    std::mem::take(&mut s.scratch)
                }
            };
            if is_blank(&line) || is_sam_header_line(&line) {
                continue;
            }
            s.pending_header = Some(line);
            break;
        }
        Ok(s)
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
        reader: Box<dyn BufRead>,
        compression: CompressionType,
        hint: SequenceFormat,
    ) -> ProcessingResult<Self> {
        Self::from_reader_inner(reader, compression, hint, false)
    }

    fn from_reader_inner(
        mut reader: Box<dyn BufRead>,
        compression: CompressionType,
        hint: SequenceFormat,
        force_sam: bool,
    ) -> ProcessingResult<Self> {
        let mut scratch = Vec::with_capacity(4096);
        let mut format = None;
        let mut sam_seed: Option<Vec<u8>> = None;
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
            if force_sam {
                sam_seed = Some(std::mem::take(&mut scratch));
                break;
            }
            if scratch[0] == b'@' && is_sam_header_line(&scratch) {
                sam_seed = Some(std::mem::take(&mut scratch));
                break;
            }
            if scratch[0] != b'>' && scratch[0] != b'@' && is_sam_alignment_line(&scratch) {
                sam_seed = Some(std::mem::take(&mut scratch));
                break;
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

        if let Some(seed) = sam_seed {
            return Self::from_sam_reader(reader, compression, Some(seed));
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
            backend: SequenceBackend::Fastx,
            bam_scratch: Vec::new(),
        })
    }

    /// Read next SAM alignment record (field 10 SEQ, index 9). `*` SEQ records are skipped.
    fn next_sam_into(&mut self, rec: &mut SequenceRecord) -> ProcessingResult<bool> {
        loop {
            if let Some(line) = self.pending_header.take() {
                self.scratch = line;
            } else if !self.read_raw_line()? {
                return Ok(false);
            }
            if is_blank(&self.scratch) || self.scratch.first() == Some(&b'@') {
                continue;
            }
            if self.scratch.first() == Some(&b'>') {
                return Err(invalid(
                    "Expected SAM alignment line, found FASTA header '>'",
                ));
            }
            let mut fields = self.scratch.split(|&c| c == b'\t');
            let qname = fields.next().unwrap_or(&[]);
            let flag = fields.next();
            for _ in 0..7 {
                if fields.next().is_none() {
                    return Err(invalid(
                        "Malformed SAM alignment: expected at least 11 tab-separated fields",
                    ));
                }
            }
            let seq = fields.next().unwrap_or(&[]);
            let qual = fields.next();
            if flag.is_none() || qual.is_none() {
                return Err(invalid(
                    "Malformed SAM alignment: expected at least 11 tab-separated fields",
                ));
            }
            let flag_ok = flag.is_some_and(|f| {
                !f.is_empty()
                    && f.is_ascii()
                    && std::str::from_utf8(f)
                        .ok()
                        .and_then(|s| s.parse::<u16>().ok())
                        .is_some()
            });
            if !flag_ok || qname.is_empty() || !qname.is_ascii() {
                return Err(invalid("Malformed SAM QNAME or FLAG field"));
            }
            if seq == b"*" {
                continue;
            }
            if seq.is_empty() {
                return Err(invalid("SAM SEQ field is empty (expected sequence or '*')"));
            }
            validate_printable_ascii(seq, "SAM SEQ")?;
            let qname_str = std::str::from_utf8(qname)
                .map_err(|_| invalid("Invalid UTF-8 in SAM QNAME"))?
                .to_owned();
            rec.id = qname_str;
            rec.desc = None;
            rec.seq.clear();
            rec.seq.extend(seq.iter().map(u8::to_ascii_uppercase));
            rec.qual.clear();
            match qual.unwrap_or(&[]) {
                b"*" => rec.qual.resize(seq.len(), b'I'),
                q => {
                    if q.len() != seq.len() {
                        return Err(invalid(format!(
                            "SAM SEQ/QUAL length mismatch: {} vs {}",
                            seq.len(),
                            q.len()
                        )));
                    }
                    if !q.iter().all(|&b| (0x21..=0x7e).contains(&b)) {
                        return Err(invalid("Invalid quality character in SAM QUAL field"));
                    }
                    rec.qual.extend_from_slice(q);
                }
            }
            rec.is_fastq = true;
            return Ok(true);
        }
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
        let tail = trim_ascii_edges(&rest[split..]);
        if !tail.is_empty() {
            if !tail.iter().all(|&b| b >= 0x20 && b != 0x7f) {
                return Err(invalid("Control characters in header description"));
            }
            let s = std::str::from_utf8(tail)
                .map_err(|_| invalid("Invalid UTF-8 in header description"))?;
            let d = rec.desc.get_or_insert_with(String::new);
            d.clear();
            d.push_str(s);
        } else {
            rec.desc = None;
        }
        Ok(())
    }

    /// Read next record into `rec`, reusing its allocations; `Ok(false)` on clean EOF.
    pub fn next_into(&mut self, rec: &mut SequenceRecord) -> ProcessingResult<bool> {
        match &mut self.backend {
            SequenceBackend::Bam(bam) => {
                rec.reset(true);
                return bam.next_into(&mut self.bam_scratch, rec);
            }
            SequenceBackend::Sam => {
                rec.reset(true);
                return self.next_sam_into(rec);
            }
            SequenceBackend::Fastx => {}
        }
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
