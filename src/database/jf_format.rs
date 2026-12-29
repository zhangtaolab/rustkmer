//! Clean-room pure-Rust reader and writer for Jellyfish `.jf` databases (`binary/sorted`).
//!
//! Layout specification (frozen in `docs/implementation/phase-22-interop-release-plan.md` §2):
//! - 9-byte ASCII decimal `hsize` (length of the header block excluding these 9 bytes),
//!   followed by `hsize` bytes containing one JSON object padded with trailing NUL bytes.
//! - Body starts at byte offset `9 + hsize` and consists of fixed-size records of
//!   `ceil(key_len/8)` little-endian key bytes (right-aligned `2*k`-bit value, 2-bit A=0,C=1,G=2,T=3)
//!   followed by `counter_len` little-endian count bytes.
//! - Records are ordered by `(pos(key), key)` where `pos(key) = (matrix1.times(key)) & (size - 1)`,
//!   not by numeric key order. Writers must sort by `(pos, key)` so `jellyfish query` is exact too.
//!
//! Internal rustkmer `u128` keys are right-aligned in the low `2*k` bits (identical to `.jf` `kv`).

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;

use serde::Serialize;

use crate::database::format::DatabaseHeader;
use crate::error::{ProcessingError, ProcessingResult};
use crate::io::atomic::{AtomicFileWriter, OverwritePolicy};

const PREFIX_LEN: usize = 9;
const MAX_HEADER_BYTES: u64 = 64 * 1024 * 1024;

/// Decoded header metadata of a Jellyfish `binary/sorted` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JfHeader {
    pub k: u16,
    pub canonical: bool,
    pub key_bits: u32,
    pub key_bytes: usize,
    pub counter_bytes: usize,
    pub distinct: u64,
    pub data_offset: u64,
    pub file_size: u64,
}

fn invalid(msg: impl Into<String>) -> ProcessingError {
    ProcessingError::invalid_input(msg)
}

fn invalid_io(msg: &str, e: std::io::Error) -> ProcessingError {
    ProcessingError::with_context(msg.to_string(), e)
}

/// Cheap content sniff for the `.jf` header prefix (ASCII decimal length followed by `{`).
pub fn is_jf_magic(head: &[u8]) -> bool {
    if head.len() < 10 || head[9] != b'{' {
        return false;
    }
    if !head[..9].iter().all(|b| b.is_ascii_digit()) {
        return false;
    }
    std::str::from_utf8(&head[..9])
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .is_some_and(|v| v > 0 && v <= MAX_HEADER_BYTES)
}

fn key_bits_mask(key_bits: u32) -> u128 {
    u128::MAX >> (128 - key_bits)
}

/// Read and validate only the `.jf` header (without reading records).
pub fn read_jf_header(path: &Path) -> ProcessingResult<JfHeader> {
    let mut file = File::open(path).map_err(|e| {
        ProcessingError::with_context(format!("Cannot open Jellyfish file {}", path.display()), e)
    })?;
    let file_size = file
        .metadata()
        .map_err(|e| invalid_io("Cannot stat Jellyfish file", e))?
        .len();
    if file_size < (PREFIX_LEN as u64) {
        return Err(invalid(format!(
            "Truncated Jellyfish header in {}: file has {} bytes",
            path.display(),
            file_size
        )));
    }

    let mut prefix = [0u8; PREFIX_LEN];
    file.read_exact(&mut prefix)
        .map_err(|e| invalid_io("Cannot read Jellyfish header length prefix", e))?;
    if !prefix.iter().all(|b| b.is_ascii_digit()) {
        return Err(invalid(format!(
            "Invalid Jellyfish header length prefix in {}",
            path.display()
        )));
    }
    let prefix_str = std::str::from_utf8(&prefix)
        .map_err(|_| invalid("Jellyfish header prefix is not ASCII"))?;
    let hsize: u64 = prefix_str
        .parse()
        .map_err(|_| invalid("Jellyfish header length prefix is not a valid integer"))?;
    let data_offset = (PREFIX_LEN as u64)
        .checked_add(hsize)
        .ok_or_else(|| invalid("Jellyfish header offset overflow"))?;
    if !(2..=MAX_HEADER_BYTES).contains(&hsize) || data_offset > file_size {
        return Err(invalid(format!(
            "Invalid Jellyfish header size {} (file size {}) in {}",
            hsize,
            file_size,
            path.display()
        )));
    }

    let mut hbuf = vec![0u8; hsize as usize];
    file.read_exact(&mut hbuf)
        .map_err(|e| invalid_io("Truncated Jellyfish JSON header", e))?;
    let mut stream = serde_json::Deserializer::from_slice(&hbuf).into_iter::<serde_json::Value>();
    let val = stream
        .next()
        .ok_or_else(|| invalid("Empty Jellyfish JSON header"))?
        .map_err(|e| invalid(format!("Invalid Jellyfish JSON header: {e}")))?;
    let obj = val
        .as_object()
        .ok_or_else(|| invalid("Jellyfish header JSON is not an object"))?;

    let format = obj
        .get("format")
        .and_then(|v| v.as_str())
        .ok_or_else(|| invalid("Jellyfish header missing string `format`"))?;
    if format != "binary/sorted" {
        return Err(invalid(format!(
            "Unsupported Jellyfish format {format:?}: only \"binary/sorted\" databases are supported"
        )));
    }

    let key_bits_u64 = obj
        .get("key_len")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| invalid("Jellyfish header missing integer `key_len`"))?;
    if !(2..=128).contains(&key_bits_u64) || key_bits_u64 % 2 != 0 {
        return Err(invalid(format!(
            "Unsupported Jellyfish key_len {key_bits_u64} bits: expected even 2..=128 (k=1..=64)"
        )));
    }
    let key_bits = key_bits_u64 as u32;
    let key_bytes = (key_bits as usize).div_ceil(8);

    let counter_u64 = obj
        .get("counter_len")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| invalid("Jellyfish header missing integer `counter_len`"))?;
    if !(1..=8).contains(&counter_u64) {
        return Err(invalid(format!(
            "Invalid Jellyfish counter_len {counter_u64}: expected 1..=8 bytes"
        )));
    }
    let counter_bytes = counter_u64 as usize;

    let canonical = obj
        .get("canonical")
        .and_then(|v| v.as_bool())
        .ok_or_else(|| invalid("Jellyfish header missing boolean `canonical`"))?;

    let stride = (key_bytes + counter_bytes) as u64;
    let body_len = file_size - data_offset;
    if body_len % stride != 0 {
        return Err(invalid(format!(
            "Corrupt or truncated Jellyfish body: {} bytes is not a multiple of record size {}",
            body_len, stride
        )));
    }
    let distinct = body_len / stride;

    Ok(JfHeader {
        k: (key_bits / 2) as u16,
        canonical,
        key_bits,
        key_bytes,
        counter_bytes,
        distinct,
        data_offset,
        file_size,
    })
}

pub(crate) fn decode_key_and_count(rec: &[u8], hdr: &JfHeader) -> (u128, u64) {
    let kb = hdr.key_bytes;
    let mut kbuf = [0u8; 16];
    kbuf[..kb].copy_from_slice(&rec[..kb]);
    let key_internal = u128::from_le_bytes(kbuf) & key_bits_mask(hdr.key_bits);

    let cb = &rec[kb..kb + hdr.counter_bytes];
    let mut cbuf = [0u8; 8];
    cbuf[..cb.len()].copy_from_slice(cb);
    let count = u64::from_le_bytes(cbuf);
    (key_internal, count)
}

/// Read all `(internal_key_u128, u64 count)` records from a `.jf` file.
///
/// Output is sorted by internal key (strictly ascending unique keys; duplicate keys, if any,
/// are merged with checked `u64` addition). Callers converting to `.rkdb` may filter zero counts.
pub fn read_jf_pairs(path: &Path) -> ProcessingResult<(JfHeader, Vec<(u128, u64)>)> {
    let hdr = read_jf_header(path)?;
    let mut file = File::open(path).map_err(|e| invalid_io("Cannot reopen Jellyfish file", e))?;
    file.seek(SeekFrom::Start(hdr.data_offset))
        .map_err(|e| invalid_io("Cannot seek to Jellyfish data offset", e))?;

    let stride = hdr.key_bytes + hdr.counter_bytes;
    let total =
        usize::try_from(hdr.distinct).map_err(|_| invalid("Jellyfish record count too large"))?;
    let mut raw_pairs: Vec<(u128, u64)> = Vec::with_capacity(total.min(16 * 1024 * 1024));
    let chunk_records = 65_536usize;
    let mut buf = vec![0u8; chunk_records * stride];
    let mut remaining = total;
    let mut reader = BufReader::with_capacity(4 * 1024 * 1024, file);

    while remaining > 0 {
        let nrec = remaining.min(chunk_records);
        let nbytes = nrec * stride;
        reader
            .read_exact(&mut buf[..nbytes])
            .map_err(|e| invalid_io("Truncated Jellyfish records while reading", e))?;
        for rec in buf[..nbytes].chunks_exact(stride) {
            raw_pairs.push(decode_key_and_count(rec, &hdr));
        }
        remaining -= nrec;
    }

    // Sort + adjacent merge produces identical sorted unique non-zero pairs to BTreeMap insertion
    // while avoiding tens of millions of individual tree-node heap allocations.
    raw_pairs.sort_unstable_by_key(|p| p.0);
    let mut out: Vec<(u128, u64)> = Vec::with_capacity(raw_pairs.len());
    for (k, c) in raw_pairs {
        if c == 0 {
            continue;
        }
        if let Some(last) = out.last_mut() {
            if last.0 == k {
                last.1 = last.1.checked_add(c).ok_or_else(|| {
                    ProcessingError::overflow("u64 count overflow merging .jf keys")
                })?;
                continue;
            }
        }
        out.push((k, c));
    }
    Ok((hdr, out))
}

#[derive(Serialize)]
struct MatrixJson {
    c: u32,
    r: u32,
    identity: bool,
    columns: Vec<u64>,
}

#[derive(Serialize)]
struct JfJsonHeader {
    alignment: u32,
    canonical: bool,
    cmdline: [&'static str; 2],
    counter_len: u8,
    format: &'static str,
    key_len: u32,
    matrix1: MatrixJson,
    max_reprobe: u32,
    size: u64,
    val_len: u32,
}

#[inline]
fn splitmix64_next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// GF(2) matrix-vector product matching Jellyfish `RectangularBinaryMatrix::times_loop`.
pub fn matrix_times(kv: u128, columns: &[u64]) -> u64 {
    let c = columns.len();
    let mut res: u64 = 0;
    for b in 0..c {
        if (kv >> b) & 1 != 0 {
            res ^= columns[c - 1 - b];
        }
    }
    res
}

fn build_deterministic_matrix(key_bits: u32) -> (u32, Vec<u64>) {
    let c = key_bits;
    let r = 20u32.min(c).max(1);
    let rmask = (1u64 << r) - 1;
    let mut state = 0x524B_4A46_3233_3031u64 ^ (u64::from(key_bits) << 32);
    let mut cols = Vec::with_capacity(c as usize);
    for _ in 0..c {
        let mut v = splitmix64_next(&mut state) & rmask;
        while v == 0 {
            v = splitmix64_next(&mut state) & rmask;
        }
        cols.push(v);
    }
    (r, cols)
}

/// Serialize a sorted-or-unsorted collection of internal `(u128 key, u64 count)` pairs into a
/// Jellyfish 2.3.1-compatible `.jf` `binary/sorted` file (atomically via [`AtomicFileWriter`]).
///
/// Counts must be `> 0` (zero-count entries are omitted). Counter byte width is 4 when all counts
/// fit in `u32`, else 8 so full `u64` counts are preserved exactly.
pub fn write_jf_file(
    path: &Path,
    k: u16,
    canonical: bool,
    pairs: &[(u128, u64)],
    policy: OverwritePolicy,
) -> ProcessingResult<()> {
    if !(1..=64).contains(&k) {
        return Err(ProcessingError::usage(format!(
            "Jellyfish output supports k in 1..=64, got {k}"
        )));
    }
    let key_bits = u32::from(k) * 2;
    let kb = (key_bits as usize).div_ceil(8);

    let mut merged: BTreeMap<u128, u64> = BTreeMap::new();
    for &(ki, c) in pairs {
        if c == 0 {
            continue;
        }
        let kv = ki & key_bits_mask(key_bits);
        let e = merged.entry(kv).or_insert(0);
        *e = e
            .checked_add(c)
            .ok_or_else(|| ProcessingError::overflow("u64 count overflow writing .jf"))?;
    }

    let max_count = merged.values().copied().max().unwrap_or(0);
    let cw: usize = if max_count <= u64::from(u32::MAX) {
        4
    } else {
        8
    };

    let n = merged.len() as u64;
    let size: u64 = n
        .saturating_mul(2)
        .max(1024)
        .checked_next_power_of_two()
        .ok_or_else(|| ProcessingError::overflow("Jellyfish hash size overflow"))?;
    let mask = size - 1;

    let (r, columns) = build_deterministic_matrix(key_bits);
    let mut ordered: Vec<(u64, u128, u64)> = Vec::with_capacity(merged.len());
    for (kv, cnt) in merged {
        let pos = matrix_times(kv, &columns) & mask;
        ordered.push((pos, kv, cnt));
    }
    ordered.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    let json_hdr = JfJsonHeader {
        alignment: 8,
        canonical,
        cmdline: ["rustkmer", "convert"],
        counter_len: cw as u8,
        format: "binary/sorted",
        key_len: key_bits,
        matrix1: MatrixJson {
            c: key_bits,
            r,
            identity: false,
            columns,
        },
        max_reprobe: 126,
        size,
        val_len: 7,
    };
    let js = serde_json::to_vec(&json_hdr)
        .map_err(|e| ProcessingError::new(format!("Failed to serialize .jf JSON header: {e}")))?;
    let total_block = (PREFIX_LEN + js.len())
        .checked_add(7)
        .ok_or_else(|| invalid("Jellyfish header block size overflow"))?
        & !7usize;
    let hsize = total_block - PREFIX_LEN;
    if hsize >= 1_000_000_000 {
        return Err(ProcessingError::overflow(
            "Jellyfish header exceeds 9-digit limit",
        ));
    }

    let mut atomic = AtomicFileWriter::with_capacity(path, policy, 4 * 1024 * 1024)?;
    let mut chunk = Vec::with_capacity(256 * 1024);
    let prefix = format!("{hsize:09}");
    chunk.extend_from_slice(prefix.as_bytes());
    chunk.extend_from_slice(&js);
    let pad_target = total_block;
    while chunk.len() < pad_target {
        chunk.push(0);
    }
    atomic
        .write_all(&chunk)
        .map_err(|e| invalid_io("Failed writing Jellyfish header block", e))?;

    let mut rec_buf = Vec::with_capacity(256 * 1024);
    for (_, kv, cnt) in ordered {
        let kb_bytes = kv.to_le_bytes();
        rec_buf.extend_from_slice(&kb_bytes[..kb]);
        let cb_bytes = cnt.to_le_bytes();
        rec_buf.extend_from_slice(&cb_bytes[..cw]);
        if rec_buf.len() >= 256 * 1024 {
            atomic
                .write_all(&rec_buf)
                .map_err(|e| invalid_io("Failed writing Jellyfish records", e))?;
            rec_buf.clear();
        }
    }
    if !rec_buf.is_empty() {
        atomic
            .write_all(&rec_buf)
            .map_err(|e| invalid_io("Failed writing final Jellyfish records", e))?;
    }
    atomic.commit()?;
    Ok(())
}

/// Build a [`DatabaseHeader`] describing an external `.jf` database for reader compatibility.
pub fn jf_database_header(hdr: &JfHeader, sorted_pairs_len: u64) -> DatabaseHeader {
    let mut h = DatabaseHeader::new(hdr.k as u8, sorted_pairs_len, hdr.canonical);
    h.sorted = true;
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitmix_and_matrix_deterministic() {
        let (r1, c1) = build_deterministic_matrix(42);
        let (r2, c2) = build_deterministic_matrix(42);
        assert_eq!(r1, 20);
        assert_eq!(r1, r2);
        assert_eq!(c1, c2);
        assert_eq!(c1.len(), 42);
        assert!(c1.iter().all(|&v| v != 0 && v < (1u64 << 20)));
        assert_eq!(matrix_times(0, &c1), 0);
        // bit b multiplies columns[c-1-b]
        assert_eq!(matrix_times(1, &c1), c1[c1.len() - 1]);
        assert_eq!(matrix_times(2, &c1), c1[c1.len() - 2]);
        assert_eq!(matrix_times(1 << (c1.len() - 1), &c1), c1[0]);
    }

    #[test]
    fn magic_sniff_rules() {
        assert!(is_jf_magic(b"000001327{"));
        assert!(!is_jf_magic(b"RKDB\x03\x00"));
        assert!(!is_jf_magic(b"abc"));
        assert!(!is_jf_magic(b"000001327["));
        assert!(!is_jf_magic(b"999999999{"));
    }
}
