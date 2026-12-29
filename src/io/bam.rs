//! Pure-Rust streaming BAM (BGZF) decoder (zero-C).
//!
//! BAM files are a multi-member gzip (BGZF) stream. Each BGZF member carries an
//! extra subfield `BC` (`SI1 = 0x42`, `SI2 = 0x43`, `SLEN = 2`) whose payload is
//! `BSIZE = total_block_bytes - 1`, followed by raw deflate data, CRC32 and ISIZE.
//! Decompression uses `flate2::read::MultiGzDecoder` (pure-Rust `zlib-rs` backend),
//! which streams member-by-member and verifies CRC32 and ISIZE without ever
//! loading the decompressed BAM into memory.
//!
//! Uncompressed BAM layout:
//! - magic `BAM\x01`, `l_text i32` + `text[l_text]`, `n_ref i32` + `n_ref` refs
//!   (`l_name i32`, `name[l_name]` NUL-terminated, `l_ref i32`).
//! - Alignment records: `block_size i32` + `block_size` bytes, starting with the
//!   32-byte core (verified empirically against htslib/pysam output and KMC 3.2.4
//!   `-fbam` counts):
//!   - `0..4`   `refID i32 LE`
//!   - `4..8`   `pos i32 LE`
//!   - `8`      `l_qname u8`
//!   - `9`      `mapq u8`
//!   - `10..12` `bin u16 LE`
//!   - `12..14` `n_cigar_op u16 LE`
//!   - `14..16` `flag u16 LE`
//!   - `16..20` `l_seq i32 LE`
//!   - `20..24` `next_refID i32 LE`
//!   - `24..28` `next_pos i32 LE`
//!   - `28..32` `tlen i32 LE`
//! - Variable data after core: QNAME (`l_qname` bytes incl. trailing NUL),
//!   CIGAR (`4 * n_cigar_op` bytes), packed SEQ (`(l_seq + 1) / 2` bytes, nibbles
//!   from `=ACMGRSVTWYHKDBN`), QUAL (`l_seq` Phred bytes), then optional aux tags.

use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

use flate2::read::MultiGzDecoder;

use crate::error::{ProcessingError, ProcessingResult};
use crate::io::sequence_stream::SequenceRecord;

const BAM_MAGIC: &[u8; 4] = b"BAM\x01";
const BAM_CORE_LEN: usize = 32;
const SEQ_NIBBLE_TABLE: &[u8; 16] = b"=ACMGRSVTWYHKDBN";
/// Maximum accepted single alignment block size (64 MiB sanity cap).
const MAX_BLOCK_SIZE: usize = 64 * 1024 * 1024;
const MAX_HEADER_TEXT_LEN: usize = 64 * 1024 * 1024;

fn invalid(msg: impl Into<String>) -> ProcessingError {
    ProcessingError::invalid_input(msg)
}

fn read_exact_or_eof<R: BufRead>(reader: &mut R, buf: &mut [u8]) -> ProcessingResult<bool> {
    let mut filled = 0usize;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => {
                if filled == 0 {
                    return Ok(false);
                }
                return Err(invalid("Truncated BAM stream: unexpected end of file"));
            }
            Ok(n) => filled += n,
            Err(e) => return Err(invalid(format!("BAM decompression/read error: {}", e))),
        }
    }
    Ok(true)
}

fn read_i32_le<R: BufRead>(reader: &mut R, field: &str) -> ProcessingResult<i32> {
    let mut b = [0u8; 4];
    if !read_exact_or_eof(reader, &mut b)? {
        return Err(invalid(format!(
            "Truncated BAM header while reading {field}"
        )));
    }
    Ok(i32::from_le_bytes(b))
}

fn read_vec_exact<R: BufRead>(reader: &mut R, len: usize, what: &str) -> ProcessingResult<Vec<u8>> {
    let mut v = vec![0u8; len];
    if len > 0 && !read_exact_or_eof(reader, &mut v)? {
        return Err(invalid(format!("Truncated BAM {what}")));
    }
    Ok(v)
}

#[inline]
fn le_u16(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}

#[inline]
fn le_i32(b: &[u8], off: usize) -> i32 {
    i32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

/// Check whether `path` begins with a BGZF block header carrying the `BC` extra subfield.
pub fn has_bgzf_bc_magic(path: &Path) -> bool {
    let Ok(mut f) = File::open(path) else {
        return false;
    };
    let mut fixed = [0u8; 12];
    if f.read_exact(&mut fixed).is_err() {
        return false;
    }
    if fixed[0] != 0x1f || fixed[1] != 0x8b || fixed[2] != 8 || (fixed[3] & 0x04) == 0 {
        return false;
    }
    let xlen = le_u16(&fixed, 10) as usize;
    if !(6..=65535).contains(&xlen) {
        return false;
    }
    let mut extra = vec![0u8; xlen];
    if f.read_exact(&mut extra).is_err() {
        return false;
    }
    let mut pos = 0usize;
    while pos + 4 <= extra.len() {
        let si1 = extra[pos];
        let si2 = extra[pos + 1];
        let slen = le_u16(&extra, pos + 2) as usize;
        pos += 4;
        if pos + slen > extra.len() {
            return false;
        }
        if si1 == b'B' && si2 == b'C' && slen == 2 {
            return true;
        }
        pos += slen;
    }
    false
}

/// IUPAC DNA complement for ASCII bases (used for reverse-strand BAM reads).
#[inline]
pub fn complement_base(b: u8) -> u8 {
    match b {
        b'A' => b'T',
        b'C' => b'G',
        b'G' => b'C',
        b'T' => b'A',
        b'M' => b'K',
        b'R' => b'Y',
        b'Y' => b'R',
        b'K' => b'M',
        b'S' => b'S',
        b'W' => b'W',
        b'B' => b'V',
        b'V' => b'B',
        b'D' => b'H',
        b'H' => b'D',
        b'N' => b'N',
        _ => b'N',
    }
}

/// Reverse-complement a sequence in place (matching BAM/SAM strand orientation).
pub fn reverse_complement_seq_inplace(seq: &mut [u8]) {
    let n = seq.len();
    for i in 0..n / 2 {
        let a = complement_base(seq[i]);
        let b = complement_base(seq[n - 1 - i]);
        seq[i] = b;
        seq[n - 1 - i] = a;
    }
    if n % 2 == 1 {
        let mid = &mut seq[n / 2];
        *mid = complement_base(*mid);
    }
}

/// Streaming BAM record reader over a decompressed BAM byte stream.
pub struct BamReader {
    reader: Box<dyn BufRead>,
    header_text: Vec<u8>,
    n_ref: i32,
}

impl BamReader {
    /// Open a BGZF-compressed `.bam` file from disk.
    pub fn open(path: &Path) -> ProcessingResult<Self> {
        let file = File::open(path).map_err(|e| {
            ProcessingError::with_context(format!("Failed to open BAM file {}", path.display()), e)
                .with_exit_code(4, "INPUT_INVALID")
        })?;
        let gz = MultiGzDecoder::new(BufReader::with_capacity(64 * 1024, file));
        let buffered = BufReader::with_capacity(256 * 1024, gz);
        Self::from_decompressed_reader(Box::new(buffered))
    }

    /// Build a reader over an already decompressed BAM byte stream.
    pub fn from_decompressed_reader(mut reader: Box<dyn BufRead>) -> ProcessingResult<Self> {
        let mut magic = [0u8; 4];
        if !read_exact_or_eof(&mut reader, &mut magic)? || &magic != BAM_MAGIC {
            return Err(invalid("Invalid BAM magic (expected 'BAM\\x01')"));
        }
        let l_text = read_i32_le(&mut reader, "l_text")?;
        if !(0..=MAX_HEADER_TEXT_LEN as i32).contains(&l_text) {
            return Err(invalid(format!("Invalid BAM l_text value: {l_text}")));
        }
        let header_text = read_vec_exact(&mut reader, l_text as usize, "header text")?;
        let n_ref = read_i32_le(&mut reader, "n_ref")?;
        if !(0..=10_000_000).contains(&n_ref) {
            return Err(invalid(format!("Invalid BAM n_ref value: {n_ref}")));
        }
        for _ in 0..n_ref {
            let l_name = read_i32_le(&mut reader, "l_name")?;
            if !(1..=16 * 1024 * 1024).contains(&l_name) {
                return Err(invalid(format!("Invalid BAM ref l_name: {l_name}")));
            }
            let _name = read_vec_exact(&mut reader, l_name as usize, "ref name")?;
            let _l_ref = read_i32_le(&mut reader, "l_ref")?;
        }
        Ok(Self {
            reader,
            header_text,
            n_ref,
        })
    }

    /// Raw `@HD`/`@SQ`/... header text (`l_text` bytes).
    pub fn header_text(&self) -> &[u8] {
        &self.header_text
    }

    /// Number of reference sequences (`n_ref`).
    pub fn n_ref(&self) -> i32 {
        self.n_ref
    }

    /// Read next included alignment into `rec`, reusing `scratch` for record bytes.
    ///
    /// Matches KMC 3.2.4 `-fbam` inclusion/orientation (verified locally against KMC):
    /// - skips secondary (`0x100`) and supplementary (`0x800`) alignments, and `l_seq == 0`;
    /// - includes unmapped (`0x4`), QC-fail (`0x200`) and duplicate (`0x400`) records when `l_seq > 0`;
    /// - decodes packed 4-bit SEQ on the forward reference strand; when `flag & 0x10` is set,
    ///   reverse-complements SEQ (and reverses QUAL) back to original sequenced orientation;
    /// - QUAL stores Phred scores (0..=93) which are converted to Phred+33 ASCII; BAM missing
    ///   quality (`0xFF` bytes) is represented as `'I'` repeated `l_seq` times so `check()` passes.
    pub fn next_into(
        &mut self,
        scratch: &mut Vec<u8>,
        rec: &mut SequenceRecord,
    ) -> ProcessingResult<bool> {
        loop {
            let mut sz_buf = [0u8; 4];
            if !read_exact_or_eof(&mut self.reader, &mut sz_buf)? {
                return Ok(false);
            }
            let block_size = le_i32(&sz_buf, 0);
            if block_size < BAM_CORE_LEN as i32 || block_size as usize > MAX_BLOCK_SIZE {
                return Err(invalid(format!(
                    "Invalid BAM record block_size: {block_size}"
                )));
            }
            scratch.resize(block_size as usize, 0);
            if !read_exact_or_eof(&mut self.reader, scratch)? {
                return Err(invalid("Truncated BAM alignment record body"));
            }
            let b = &scratch[..block_size as usize];

            let l_qname = b[8] as usize;
            let n_cigar = le_u16(b, 12) as usize;
            let flag = le_u16(b, 14);
            let l_seq = le_i32(b, 16);
            if l_seq < 0 {
                return Err(invalid(format!("Negative BAM l_seq: {l_seq}")));
            }
            let l_seq_usize = l_seq as usize;

            let qname_start = BAM_CORE_LEN;
            let qname_end = qname_start + l_qname;
            let cigar_end = qname_end + 4 * n_cigar;
            let seq_packed_end = cigar_end + l_seq_usize.div_ceil(2);
            let qual_end = seq_packed_end + l_seq_usize;
            if qual_end > block_size as usize {
                return Err(invalid(format!(
                    "BAM record variable fields exceed block_size ({qual_end} > {block_size})"
                )));
            }

            // Skip secondary/supplementary alignments and empty sequences (KMC -fbam parity).
            if (flag & 0x0900) != 0 || l_seq_usize == 0 {
                continue;
            }

            let qname_bytes = &b[qname_start..qname_end];
            let qname_trimmed = match qname_bytes.iter().position(|&c| c == 0) {
                Some(nul) => &qname_bytes[..nul],
                None => qname_bytes,
            };
            let qname = std::str::from_utf8(qname_trimmed)
                .map_err(|_| invalid("Non-UTF-8 BAM query name"))?
                .to_owned();

            let mut seq = Vec::with_capacity(l_seq_usize);
            for i in 0..l_seq_usize {
                let packed = b[cigar_end + i / 2];
                let nibble = if i % 2 == 0 {
                    packed >> 4
                } else {
                    packed & 0x0f
                };
                let base = SEQ_NIBBLE_TABLE[nibble as usize];
                seq.push(if base == b'=' { b'N' } else { base });
            }

            let raw_qual = &b[seq_packed_end..qual_end];
            let mut qual = if raw_qual.iter().all(|&q| q == 0xff) {
                vec![b'I'; l_seq_usize]
            } else {
                raw_qual
                    .iter()
                    .map(|&q| 33 + q.min(93))
                    .collect::<Vec<u8>>()
            };

            // Reverse-strand mapped records are stored forward-reference aligned; restore original read.
            if (flag & 0x0010) != 0 {
                reverse_complement_seq_inplace(&mut seq);
                qual.reverse();
            }

            rec.id = qname;
            rec.desc = None;
            rec.seq = seq;
            rec.qual = qual;
            rec.is_fastq = true;
            return Ok(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn core_bytes(l_qname: u8, flag: u16, n_cigar: u16, l_seq: i32) -> Vec<u8> {
        let mut c = Vec::with_capacity(32);
        c.extend_from_slice(&0i32.to_le_bytes()); // refID
        c.extend_from_slice(&100i32.to_le_bytes()); // pos
        c.push(l_qname);
        c.push(60); // mapq
        c.extend_from_slice(&4681u16.to_le_bytes()); // bin
        c.extend_from_slice(&n_cigar.to_le_bytes());
        c.extend_from_slice(&flag.to_le_bytes());
        c.extend_from_slice(&l_seq.to_le_bytes());
        c.extend_from_slice(&(-1i32).to_le_bytes());
        c.extend_from_slice(&(-1i32).to_le_bytes());
        c.extend_from_slice(&0i32.to_le_bytes());
        assert_eq!(c.len(), 32);
        c
    }

    fn pack_seq(s: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let nib = |b: u8| SEQ_NIBBLE_TABLE.iter().position(|&x| x == b).unwrap() as u8;
        for i in (0..s.len()).step_by(2) {
            let hi = nib(s[i]) << 4;
            let lo = if i + 1 < s.len() { nib(s[i + 1]) } else { 0 };
            out.push(hi | lo);
        }
        out
    }

    #[test]
    fn decodes_forward_reverse_and_skips_flags() {
        let text = b"@HD\tVN:1.4\n@SQ\tSN:chr1\tLN:1000\n";
        let mut raw = Vec::new();
        raw.extend_from_slice(BAM_MAGIC);
        raw.extend_from_slice(&(text.len() as i32).to_le_bytes());
        raw.extend_from_slice(text);
        raw.extend_from_slice(&1i32.to_le_bytes());
        raw.extend_from_slice(&5i32.to_le_bytes());
        raw.extend_from_slice(b"chr1\0");
        raw.extend_from_slice(&1000i32.to_le_bytes());

        let mut add_rec = |name: &[u8], flag: u16, seq: &[u8]| {
            let mut body = Vec::new();
            body.extend_from_slice(name);
            body.push(0);
            let l_qname = (name.len() + 1) as u8;
            body.extend_from_slice(&((seq.len() as u32) << 4).to_le_bytes());
            body.extend_from_slice(&pack_seq(seq));
            body.extend_from_slice(&vec![40u8; seq.len()]);
            let mut rec_b = core_bytes(l_qname, flag, 1, seq.len() as i32);
            rec_b.extend_from_slice(&body);
            raw.extend_from_slice(&(rec_b.len() as i32).to_le_bytes());
            raw.extend_from_slice(&rec_b);
        };
        add_rec(b"f", 0, b"ACGTTGCAACGA");
        add_rec(b"rev", 0x10, b"ACGTTGCAACGA");
        add_rec(b"sec", 0x100, b"TTTTTTTTTTTT");
        add_rec(b"supp", 0x800, b"TTTTTTTTTTTT");
        add_rec(b"unmap", 0x4, b"AAAACCCCGGGG");
        add_rec(b"empty", 0, b"");

        let cursor = Cursor::new(raw);
        let mut br = BamReader::from_decompressed_reader(Box::new(BufReader::new(cursor))).unwrap();
        let mut scratch = Vec::new();
        let mut rec = SequenceRecord::default();
        let mut got = Vec::new();
        while br.next_into(&mut scratch, &mut rec).unwrap() {
            rec.check().unwrap();
            got.push((rec.id.clone(), String::from_utf8(rec.seq.clone()).unwrap()));
        }
        assert_eq!(
            got,
            vec![
                ("f".to_string(), "ACGTTGCAACGA".to_string()),
                ("rev".to_string(), "TCGTTGCAACGT".to_string()),
                ("unmap".to_string(), "AAAACCCCGGGG".to_string()),
            ]
        );
    }
}
