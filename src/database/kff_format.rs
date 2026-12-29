//! Clean-room pure-Rust reader and writer for KFF v1 (K-mer File Format) `.kff` files,
//! interoperable with KMC 3.2.4 (`kmc -okff`, `kmc_tools info`, `kmc_tools transform`).
//!
//! Layout (KFF v1 specification + byte-verified against KMC 3.2.4 `-okff` output):
//! - File header: `KFF` (3B) + major (1B, 1) + minor (1B, 0) + encoding (1B; `0x1b` = A:0,C:1,G:2,T:3,
//!   with A in bits 7..6, C in 5..4, G in 3..2, T in 1..0) + U unique flag (1B) + C canonical flag (1B)
//!   + `free_size` u32 BE (4B) + `free_block` (`free_size` bytes).
//! - All multi-byte integers are **big-endian** (KFF spec).
//! - `'v'` section: `'v'` + `nb_vars` u64 BE + (`name\0` + value u64 BE) per variable. Declares the
//!   scope variables (`k`, `max`, `data_size`, `ordered`, and in footer `first_index`, `min_count`,
//!   `max_count`, `counter_size`, `footer_size`) until the next `'v'` section.
//! - `'r'` (raw) section: `'r'` + `nb_blocks` u64 BE + blocks. Each block:
//!   - `n` kmers in block: omitted (n=1) when `max <= 1`; otherwise big-endian unsigned integer of
//!     1 byte (`max <= 255`), 2 bytes (`max <= 65535`), 4 bytes (`max <= u32::MAX`), or 8 bytes.
//!   - `seq`: `n + k - 1` bases in 2 bits per nucleotide (per header encoding byte), right-aligned
//!     in `ceil(2*(n+k-1)/8)` big-endian bytes (high padding bits of first byte are zero/ignored).
//!     Kmer `j` (0..n) occupies bases `j..j+k` of this sequence. KMC writes one kmer per block (`max=1`)
//!     with sequence value equal to the standard right-aligned 2-bit kmer integer.
//!   - `data`: `n * data_size` bytes (`data_size` bytes big-endian per kmer count; KMC writes 1, 2, or 4).
//! - `'i'` (index) section: `'i'` + `nb_sections` u64 BE + (`section_type` u8 + `delta` i64 BE) *
//!   `nb_sections` + `next_index` i64 BE (8B). Deltas are relative to the end of the index section.
//! - Footer `'v'` section followed by 3-byte trailing marker `KFF` (last 3 bytes of file).
//!
//! Canonical KFF (`C=1`) stores canonical k-mers (`min(s, rc(s))` in A<C<G<T order); non-canonical
//! KFF (`C=0`, KMC `-b`) stores forward-strand k-mers. Both map directly to rustkmer's right-aligned
//! low `2*k` bits `u128` key convention (identical to `encode_kmer_bytes_u128`).

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;

use rayon::prelude::*;

use crate::database::format::DatabaseHeader;
use crate::error::{ProcessingError, ProcessingResult};
use crate::io::atomic::{AtomicFileWriter, OverwritePolicy};

const FILE_MAGIC: &[u8; 3] = b"KFF";
const KMC_STANDARD_ENCODING: u8 = 0x1b; // A=0, C=1, G=2, T=3

/// Decoded KFF header and aggregate section metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KffHeader {
    pub version_major: u8,
    pub version_minor: u8,
    /// Raw header encoding byte (`0x1b` for A=0,C=1,G=2,T=3).
    pub encoding: u8,
    /// Header `U` flag: all k-mers unique in the file.
    pub unique: bool,
    /// Header `C` flag: k-mers stored in canonical form.
    pub canonical: bool,
    /// K-mer length from data scope `k` variable.
    pub k: u16,
    /// Counter byte width (`data_size` of data scopes, or footer `counter_size`).
    pub counter_size: u64,
    /// Whether data sections declare `ordered = 1`.
    pub ordered: bool,
    pub min_count: Option<u64>,
    pub max_count: Option<u64>,
    pub first_index: Option<u64>,
    /// Sum of `nb_blocks` over all raw (`'r'`) sections.
    pub total_blocks: u64,
    /// Sum of block k-mer counts `n` over all raw (`'r'`) sections (distinct count when `U=1`).
    pub total_kmers: u64,
    pub file_size: u64,
}

fn invalid(msg: impl Into<String>) -> ProcessingError {
    ProcessingError::invalid_input(msg)
}

fn invalid_io(msg: &str, e: std::io::Error) -> ProcessingError {
    ProcessingError::with_context(msg.to_string(), e)
}

/// Cheap content sniff for KFF files (`KFF` leading signature).
pub fn is_kff_magic(head: &[u8]) -> bool {
    head.starts_with(FILE_MAGIC)
}

fn validate_encoding(encoding: u8) -> ProcessingResult<[u8; 4]> {
    // encoding byte: bits 7..6 = code of A, 5..4 = code of C, 3..2 = code of G, 1..0 = code of T.
    let codes = [
        encoding >> 6,
        (encoding >> 4) & 3,
        (encoding >> 2) & 3,
        encoding & 3,
    ];
    let mut seen = 0u8;
    for &c in &codes {
        if seen & (1 << c) != 0 {
            return Err(invalid(format!(
                "Invalid KFF encoding byte {encoding:#04x}: codes for A,C,G,T must be a permutation of 0..=3"
            )));
        }
        seen |= 1 << c;
    }
    // sym_to_base[code] = standard 2-bit base index (A=0, C=1, G=2, T=3)
    let mut sym_to_base = [0u8; 4];
    for (base_idx, &code) in codes.iter().enumerate() {
        sym_to_base[code as usize] = base_idx as u8;
    }
    Ok(sym_to_base)
}

fn checked_range(pos: u64, len: u64, end: u64) -> ProcessingResult<()> {
    let stop = pos
        .checked_add(len)
        .ok_or_else(|| invalid("KFF offset overflow"))?;
    if stop > end {
        return Err(invalid(format!(
            "Truncated KFF file: need {len} bytes at offset {pos}, but section data ends at {end}"
        )));
    }
    Ok(())
}

fn read_exact_bounded<R: Read>(
    reader: &mut R,
    buf: &mut [u8],
    pos: &mut u64,
    end: u64,
) -> ProcessingResult<()> {
    checked_range(*pos, buf.len() as u64, end)?;
    reader
        .read_exact(buf)
        .map_err(|e| invalid_io("Truncated KFF while reading section", e))?;
    *pos += buf.len() as u64;
    Ok(())
}

fn read_u8<R: Read>(r: &mut R, pos: &mut u64, end: u64) -> ProcessingResult<u8> {
    let mut b = [0u8; 1];
    read_exact_bounded(r, &mut b, pos, end)?;
    Ok(b[0])
}

fn read_u64_be<R: Read>(r: &mut R, pos: &mut u64, end: u64) -> ProcessingResult<u64> {
    let mut b = [0u8; 8];
    read_exact_bounded(r, &mut b, pos, end)?;
    Ok(u64::from_be_bytes(b))
}

fn skip_bounded<R: Read + Seek>(
    r: &mut R,
    len: u64,
    pos: &mut u64,
    end: u64,
) -> ProcessingResult<()> {
    checked_range(*pos, len, end)?;
    if len > 0 {
        let off = i64::try_from(len).map_err(|_| invalid("KFF skip length overflow"))?;
        r.seek(SeekFrom::Current(off))
            .map_err(|e| invalid_io("Failed seeking over KFF section bytes", e))?;
        *pos += len;
    }
    Ok(())
}

fn read_nb_kmer<R: Read>(r: &mut R, max: u64, pos: &mut u64, end: u64) -> ProcessingResult<u64> {
    if max <= 1 {
        return Ok(1);
    }
    let w = if max <= u64::from(u8::MAX) {
        1
    } else if max <= u64::from(u16::MAX) {
        2
    } else if max <= u64::from(u32::MAX) {
        4
    } else {
        8
    };
    let mut b = [0u8; 8];
    read_exact_bounded(r, &mut b[8 - w..], pos, end)?;
    Ok(u64::from_be_bytes(b))
}

/// Extract 2-bit symbol `base_idx` (0 = first base from left) from `seq_bytes` big-endian bytes
/// where the sequence occupies the low `seq_bits = 2*seq_len` bits (right-aligned).
#[inline]
fn extract_2bit_symbol(seq: &[u8], seq_bits: usize, base_idx: usize) -> u8 {
    let lsb_bit = seq_bits - 2 * (base_idx + 1);
    let byte_from_left = seq.len() - 1 - (lsb_bit >> 3);
    let off = lsb_bit & 7;
    if off <= 6 {
        (seq[byte_from_left] >> off) & 3
    } else {
        ((seq[byte_from_left] >> 7) & 1) | ((seq[byte_from_left - 1] & 1) << 1)
    }
}

fn decode_be_uint(bytes: &[u8]) -> u64 {
    let mut v: u64 = 0;
    for &b in bytes {
        v = (v << 8) | u64::from(b);
    }
    v
}

/// Shared sequential scanner for KFF sections.
///
/// When `collect` is true, decodes and returns all non-zero `(key_u128, count_u64)` records
/// (sorted, strictly ascending unique keys after merging duplicates with checked u64 addition).
fn scan_kff(path: &Path, collect: bool) -> ProcessingResult<(KffHeader, Vec<(u128, u64)>)> {
    let mut file = File::open(path).map_err(|e| {
        ProcessingError::with_context(format!("Cannot open KFF file {}", path.display()), e)
    })?;
    let file_size = file
        .metadata()
        .map_err(|e| invalid_io("Cannot stat KFF file", e))?
        .len();
    if file_size < 15 {
        return Err(invalid(format!(
            "KFF file too short: {} bytes (minimum 15)",
            file_size
        )));
    }
    // Verify trailing 3-byte KFF signature.
    file.seek(SeekFrom::End(-3))
        .map_err(|e| invalid_io("Cannot seek to KFF trailing marker", e))?;
    let mut tail = [0u8; 3];
    file.read_exact(&mut tail)
        .map_err(|e| invalid_io("Cannot read KFF trailing marker", e))?;
    if &tail != FILE_MAGIC {
        return Err(invalid("Missing KFF marker at end of file"));
    }
    file.seek(SeekFrom::Start(0))
        .map_err(|e| invalid_io("Cannot rewind KFF file", e))?;
    let data_end = file_size - 3;

    let mut r = BufReader::with_capacity(1024 * 1024, file);
    let mut pos: u64 = 0;
    let mut fixed = [0u8; 12];
    read_exact_bounded(&mut r, &mut fixed, &mut pos, data_end)?;
    if &fixed[..3] != FILE_MAGIC {
        return Err(invalid("Missing KFF marker at beginning of file"));
    }
    let version_major = fixed[3];
    let version_minor = fixed[4];
    let encoding = fixed[5];
    let unique = fixed[6] != 0;
    let canonical = fixed[7] != 0;
    let free_size = u64::from(u32::from_be_bytes([
        fixed[8], fixed[9], fixed[10], fixed[11],
    ]));
    skip_bounded(&mut r, free_size, &mut pos, data_end)?;

    let sym_to_base = validate_encoding(encoding)?;
    let identity_encoding = sym_to_base.iter().enumerate().all(|(i, &b)| i as u8 == b);

    let mut scope: BTreeMap<String, u64> = BTreeMap::new();
    let mut k_opt: Option<u16> = None;
    let mut counter_size: Option<u64> = None;
    let mut ordered = true;
    let mut min_count: Option<u64> = None;
    let mut max_count: Option<u64> = None;
    let mut first_index: Option<u64> = None;
    let mut total_blocks: u64 = 0;
    let mut total_kmers: u64 = 0;

    let mut pairs: Vec<(u128, u64)> = Vec::new();
    let mut seq_buf: Vec<u8> = Vec::new();
    let mut data_buf: Vec<u8> = Vec::new();

    while pos < data_end {
        let section_start = pos;
        let tag = read_u8(&mut r, &mut pos, data_end)?;
        match tag {
            b'v' => {
                let nb_vars = read_u64_be(&mut r, &mut pos, data_end)?;
                if nb_vars > (data_end - pos) / 9 {
                    return Err(invalid(format!(
                        "Corrupt KFF 'v' section at offset {section_start}: nb_vars={nb_vars} exceeds remaining section bytes"
                    )));
                }
                scope.clear();
                for _ in 0..nb_vars {
                    // Read NUL-terminated variable name.
                    let mut name_bytes = Vec::with_capacity(16);
                    loop {
                        let b = read_u8(&mut r, &mut pos, data_end)?;
                        if b == 0 {
                            break;
                        }
                        if name_bytes.len() >= 4096 {
                            return Err(invalid("KFF variable name exceeds 4096 bytes"));
                        }
                        name_bytes.push(b);
                    }
                    let name = String::from_utf8(name_bytes)
                        .map_err(|_| invalid("KFF variable name is not valid ASCII/UTF-8"))?;
                    let val = read_u64_be(&mut r, &mut pos, data_end)?;
                    scope.insert(name, val);
                }
                if k_opt.is_none() {
                    if let Some(&kv) = scope.get("k") {
                        if !(1..=64).contains(&kv) {
                            return Err(invalid(format!(
                                "Unsupported KFF k={kv}: direct u128 key reader supports k in 1..=64"
                            )));
                        }
                        k_opt = Some(kv as u16);
                    }
                }
                if let Some(&mc) = scope.get("min_count") {
                    min_count = Some(mc);
                }
                if let Some(&mc) = scope.get("max_count") {
                    max_count = Some(mc);
                }
                if let Some(&fi) = scope.get("first_index") {
                    first_index = Some(fi);
                }
                if let Some(&cs) = scope.get("counter_size") {
                    counter_size = Some(cs);
                }
            }
            b'r' => {
                let k_val = scope.get("k").copied().ok_or_else(|| {
                    invalid("KFF raw section missing required 'k' value declaration")
                })?;
                if !(1..=64).contains(&k_val) {
                    return Err(invalid(format!(
                        "Unsupported KFF k={k_val}: direct u128 key reader supports k in 1..=64"
                    )));
                }
                let k_sec = k_val as u16;
                match k_opt {
                    Some(prev_k) if prev_k != k_sec => {
                        return Err(invalid(format!(
                            "KFF file has multiple k values ({prev_k} and {k_sec}); only single-k KFF supported"
                        )));
                    }
                    Some(_) => {}
                    None => k_opt = Some(k_sec),
                }
                let max_v = scope
                    .get("max")
                    .copied()
                    .ok_or_else(|| invalid("KFF raw section missing required 'max' value"))?;
                if max_v == 0 {
                    return Err(invalid("KFF raw section declares max=0"));
                }
                let data_size = scope
                    .get("data_size")
                    .copied()
                    .ok_or_else(|| invalid("KFF raw section missing required 'data_size' value"))?;
                if data_size > 8 {
                    return Err(invalid(format!(
                        "Unsupported KFF data_size={data_size}: expected 0..=8 bytes per counter"
                    )));
                }
                if let Some(&ord) = scope.get("ordered") {
                    ordered = ord != 0;
                }
                counter_size = Some(data_size);

                let nb_blocks = read_u64_be(&mut r, &mut pos, data_end)?;
                total_blocks = total_blocks
                    .checked_add(nb_blocks)
                    .ok_or_else(|| invalid("KFF total_blocks overflow"))?;

                let key_mask: u128 = if k_sec == 64 {
                    u128::MAX
                } else {
                    (1u128 << (2 * u32::from(k_sec))) - 1
                };

                for _ in 0..nb_blocks {
                    let n = read_nb_kmer(&mut r, max_v, &mut pos, data_end)?;
                    if n == 0 || n > max_v {
                        return Err(invalid(format!(
                            "Invalid KFF block size n={n} (expected 1..=max={max_v}) at offset {pos}"
                        )));
                    }
                    total_kmers = total_kmers
                        .checked_add(n)
                        .ok_or_else(|| invalid("KFF total_kmers overflow"))?;

                    let seq_bases = n
                        .checked_add(k_val - 1)
                        .ok_or_else(|| invalid("KFF block sequence length overflow"))?;
                    let seq_bits_u64 = seq_bases
                        .checked_mul(2)
                        .ok_or_else(|| invalid("KFF block sequence bit length overflow"))?;
                    let seq_bytes_u64 = seq_bits_u64.div_ceil(8);
                    let data_len_u64 = n
                        .checked_mul(data_size)
                        .ok_or_else(|| invalid("KFF block data length overflow"))?;

                    if !collect || data_size == 0 {
                        skip_bounded(&mut r, seq_bytes_u64, &mut pos, data_end)?;
                        skip_bounded(&mut r, data_len_u64, &mut pos, data_end)?;
                        continue;
                    }

                    let seq_bytes = usize::try_from(seq_bytes_u64)
                        .map_err(|_| invalid("KFF block sequence byte length overflow"))?;
                    seq_buf.resize(seq_bytes, 0);
                    read_exact_bounded(&mut r, &mut seq_buf, &mut pos, data_end)?;

                    let data_len = usize::try_from(data_len_u64)
                        .map_err(|_| invalid("KFF block data byte length overflow"))?;
                    data_buf.resize(data_len, 0);
                    read_exact_bounded(&mut r, &mut data_buf, &mut pos, data_end)?;

                    let seq_bits = usize::try_from(seq_bits_u64)
                        .map_err(|_| invalid("KFF seq_bits usize overflow"))?;
                    let k_usize = k_val as usize;
                    let ds = data_size as usize;
                    if identity_encoding && seq_bits <= 128 {
                        let mut full = [0u8; 16];
                        full[16 - seq_bytes..].copy_from_slice(&seq_buf);
                        let seq_val = u128::from_be_bytes(full)
                            & if seq_bits == 128 {
                                u128::MAX
                            } else {
                                (1u128 << seq_bits) - 1
                            };
                        for j in 0..(n as usize) {
                            let shift = seq_bits - 2 * (j + k_usize);
                            let kv = (seq_val >> shift) & key_mask;
                            let cnt = decode_be_uint(&data_buf[j * ds..(j + 1) * ds]);
                            if cnt != 0 {
                                pairs.push((kv, cnt));
                            }
                        }
                    } else {
                        for j in 0..(n as usize) {
                            let mut kv: u128 = 0;
                            for b in 0..k_usize {
                                let raw_sym = extract_2bit_symbol(&seq_buf, seq_bits, j + b);
                                kv = (kv << 2) | u128::from(sym_to_base[raw_sym as usize]);
                            }
                            kv &= key_mask;
                            let cnt = decode_be_uint(&data_buf[j * ds..(j + 1) * ds]);
                            if cnt != 0 {
                                pairs.push((kv, cnt));
                            }
                        }
                    }
                }
            }
            b'i' => {
                let nb_sections = read_u64_be(&mut r, &mut pos, data_end)?;
                let bytes_to_skip = nb_sections
                    .checked_mul(9)
                    .and_then(|v| v.checked_add(8))
                    .ok_or_else(|| invalid("KFF index section size overflow"))?;
                skip_bounded(&mut r, bytes_to_skip, &mut pos, data_end)?;
            }
            b'm' => {
                return Err(invalid(format!(
                    "Unsupported KFF minimizer ('m') section at offset {section_start}: only raw ('r') KFF sections are supported (KMC writes raw sections)"
                )));
            }
            other => {
                return Err(invalid(format!(
                    "Unknown KFF section type byte {other:#x} at offset {section_start}"
                )));
            }
        }
    }

    if pos != data_end {
        return Err(invalid(format!(
            "KFF section stream ended at offset {pos}, expected trailing marker at {data_end}"
        )));
    }

    let k = k_opt.ok_or_else(|| invalid("KFF file has no 'k' value declaration"))?;
    let counter_size = counter_size.unwrap_or(4);

    if collect {
        pairs.par_sort_unstable_by_key(|p| p.0);
        // In-place compaction: merge duplicate keys with checked u64 sum, no second Vec.
        let mut w = 0usize;
        for r_idx in 0..pairs.len() {
            let (key, cnt) = pairs[r_idx];
            if w > 0 && pairs[w - 1].0 == key {
                let last = &mut pairs[w - 1];
                last.1 = last.1.checked_add(cnt).ok_or_else(|| {
                    ProcessingError::overflow("u64 count overflow merging KFF keys")
                })?;
            } else {
                pairs[w] = (key, cnt);
                w += 1;
            }
        }
        pairs.truncate(w);
    }

    let hdr = KffHeader {
        version_major,
        version_minor,
        encoding,
        unique,
        canonical,
        k,
        counter_size,
        ordered,
        min_count,
        max_count,
        first_index,
        total_blocks,
        total_kmers,
        file_size,
    };
    Ok((hdr, pairs))
}

/// Read and validate KFF header and aggregate section metadata (without storing k-mer pairs).
pub fn read_kff_header(path: &Path) -> ProcessingResult<KffHeader> {
    scan_kff(path, false).map(|(h, _)| h)
}

/// Read all `(internal_key_u128, u64 count)` records from a `.kff` file.
///
/// Returns sorted, strictly ascending unique keys (duplicate keys merged with checked `u64`
/// addition; zero-count entries omitted). Keys are right-aligned 2-bit values with A=0, C=1, G=2, T=3
/// matching `encode_kmer_bytes_u128`. Canonical KFF files yield canonical k-mers; non-canonical KFF
/// files (`-b`) yield forward-strand k-mers as stored.
pub fn read_kff_pairs(path: &Path) -> ProcessingResult<(KffHeader, Vec<(u128, u64)>)> {
    scan_kff(path, true)
}

fn encode_v_section(vars: &[(&[u8], u64)]) -> Vec<u8> {
    let mut out = Vec::with_capacity(32 + vars.len() * 20);
    out.push(b'v');
    out.extend_from_slice(&(vars.len() as u64).to_be_bytes());
    for &(name, val) in vars {
        out.extend_from_slice(name);
        out.push(0);
        out.extend_from_slice(&val.to_be_bytes());
    }
    out
}

/// SWAR reverse-complement canonicalization for a right-aligned `2*k`-bit key (`k` in `1..=64`).
/// Returns `min(kv, revcomp(kv))` when `canonical` is true, else `kv` unchanged.
#[inline]
fn canonical_kv_if_needed(kv: u128, canonical: bool, k: usize) -> u128 {
    if !canonical {
        return kv;
    }
    let mask: u128 = if k == 64 {
        u128::MAX
    } else {
        (1u128 << (2 * k)) - 1
    };
    let mut v = !kv & mask;
    v = ((v & 0x3333_3333_3333_3333_3333_3333_3333_3333u128) << 2)
        | ((v >> 2) & 0x3333_3333_3333_3333_3333_3333_3333_3333u128);
    v = ((v & 0x0F0F_0F0F_0F0F_0F0F_0F0F_0F0F_0F0F_0F0Fu128) << 4)
        | ((v >> 4) & 0x0F0F_0F0F_0F0F_0F0F_0F0F_0F0F_0F0F_0F0Fu128);
    let rc = v.swap_bytes() >> (128 - 2 * k);
    kv.min(rc)
}

/// Serialize `(u128 key, u64 count)` pairs into a KFF v1 file readable by KMC `kmc_tools`
/// (`kmc_tools info`, `kmc_tools transform ... dump/compact`) and by [`read_kff_pairs`].
///
/// Output is atomically written via [`AtomicFileWriter`] honoring `policy` (`NoClobber` -> exit code 3).
/// Layout mirrors KMC's own `-okff` structure: `v` scope (`k`, `max=1`, `data_size`, `ordered=1`) +
/// single sorted raw `'r'` section (`max=1` blocks) + `'i'` index section referencing the `'v'` and
/// `'r'` sections + footer `'v'` (`first_index`, `min_count`, `max_count`, `counter_size`, `footer_size`)
/// + trailing `KFF` marker.
///
/// Zero-count inputs are omitted and duplicate keys are merged (`checked_add`). When `canonical` is
/// true, keys are canonicalized (`min(kmer, revcomp)`) before writing and header `C=1` is set.
/// Counter byte width is 4 when all counts fit in `u32` (KMC-compatible), else 8 (lossless u64 for
/// rustkmer readers; KMC native counters are limited to u32).
pub fn write_kff_file(
    path: &Path,
    k: u16,
    canonical: bool,
    pairs: &[(u128, u64)],
    policy: OverwritePolicy,
) -> ProcessingResult<()> {
    if !(1..=64).contains(&k) {
        return Err(ProcessingError::usage(format!(
            "KFF output supports k in 1..=64, got {k}"
        )));
    }
    let k_usize = usize::from(k);
    let key_mask: u128 = if k == 64 {
        u128::MAX
    } else {
        (1u128 << (2 * u32::from(k))) - 1
    };

    // Fast path: input is already strictly ascending, non-zero, in-range, and already
    // canonical when required (e.g. exported directly from a canonical RKDB). Then the
    // sorted/deduplicated set is `pairs` itself — no BTreeMap or re-canonicalization needed.
    let mut fast_min = u64::MAX;
    let mut fast_max = 0u64;
    let mut fast_ok = pairs.windows(2).all(|w| w[0].0 < w[1].0);
    if fast_ok {
        for &(ki, c) in pairs {
            if c == 0
                || (ki & !key_mask) != 0
                || canonical_kv_if_needed(ki, canonical, k_usize) != ki
            {
                fast_ok = false;
                break;
            }
            fast_min = fast_min.min(c);
            fast_max = fast_max.max(c);
        }
    }

    let slow_pairs: Vec<(u128, u64)> = if fast_ok {
        Vec::new()
    } else {
        let mut v: Vec<(u128, u64)> = Vec::with_capacity(pairs.len());
        for &(ki, c) in pairs {
            if c == 0 {
                continue;
            }
            let kv = canonical_kv_if_needed(ki & key_mask, canonical, k_usize);
            v.push((kv, c));
        }
        if !v.is_sorted_by_key(|p| p.0) {
            if v.len() >= 65_536 {
                v.par_sort_unstable_by_key(|p| p.0);
            } else {
                v.sort_unstable_by_key(|p| p.0);
            }
        }
        let mut write_idx = 0usize;
        for read_idx in 0..v.len() {
            let (key, cnt) = v[read_idx];
            if write_idx > 0 && v[write_idx - 1].0 == key {
                let last = &mut v[write_idx - 1];
                last.1 = last
                    .1
                    .checked_add(cnt)
                    .ok_or_else(|| ProcessingError::overflow("u64 count overflow writing KFF"))?;
            } else {
                v[write_idx] = (key, cnt);
                write_idx += 1;
            }
        }
        v.truncate(write_idx);
        v
    };
    let out: &[(u128, u64)] = if fast_ok { pairs } else { &slow_pairs };

    let (min_count, max_count) = if out.is_empty() {
        (1, 0)
    } else if fast_ok {
        (fast_min, fast_max)
    } else {
        let mut mn = u64::MAX;
        let mut mx = 0u64;
        for &(_, c) in out {
            mn = mn.min(c);
            mx = mx.max(c);
        }
        (mn, mx)
    };
    let cw: usize = if max_count <= u64::from(u32::MAX) {
        4
    } else {
        8
    };
    let footer_max_count = if out.is_empty() {
        u64::from(u32::MAX)
    } else {
        max_count
    };

    let seq_bytes = (usize::from(k) * 2).div_ceil(8);
    let mut atomic = AtomicFileWriter::with_capacity(path, policy, 4 * 1024 * 1024)?;
    let mut pos: u64 = 0;
    let mut write_all = |buf: &[u8], pos: &mut u64| -> ProcessingResult<()> {
        atomic
            .write_all(buf)
            .map_err(|e| invalid_io("Failed writing KFF file", e))?;
        *pos += buf.len() as u64;
        Ok(())
    };

    // File header: 12 bytes (free_size = 0).
    let mut file_hdr = [0u8; 12];
    file_hdr[..3].copy_from_slice(FILE_MAGIC);
    file_hdr[3] = 1; // major
    file_hdr[4] = 0; // minor
    file_hdr[5] = KMC_STANDARD_ENCODING;
    file_hdr[6] = 1; // unique (we emit unique keys)
    file_hdr[7] = if canonical { 1 } else { 0 };
    write_all(&file_hdr, &mut pos)?;

    // Scope 'v' section: k, max=1, data_size, ordered=1 (same variable order as KMC).
    let scope_sec = encode_v_section(&[
        (b"k", u64::from(k)),
        (b"max", 1),
        (b"data_size", cw as u64),
        (b"ordered", 1),
    ]);
    write_all(&scope_sec, &mut pos)?;

    // Single raw 'r' section with nb_blocks = number of pairs.
    let r_start = pos;
    let n_pairs = u64::try_from(out.len()).map_err(|_| invalid("KFF pair count overflow"))?;
    write_all(b"r", &mut pos)?;
    write_all(&n_pairs.to_be_bytes(), &mut pos)?;

    let mut rec_buf = Vec::with_capacity(4 * 1024 * 1024);
    for (kv, cnt) in out {
        let kb = kv.to_be_bytes();
        rec_buf.extend_from_slice(&kb[16 - seq_bytes..]);
        let cb = cnt.to_be_bytes();
        rec_buf.extend_from_slice(&cb[8 - cw..]);
        if rec_buf.len() >= 4 * 1024 * 1024 {
            write_all(&rec_buf, &mut pos)?;
            rec_buf.clear();
        }
    }
    if !rec_buf.is_empty() {
        write_all(&rec_buf, &mut pos)?;
    }

    // Index 'i' section referencing initial 'v' and the 'r' section (relative to index end).
    let pos_i = pos;
    let nb_index_entries: u64 = 2;
    let index_len: u64 = 1 + 8 + nb_index_entries * 9 + 8;
    let index_end = pos_i
        .checked_add(index_len)
        .ok_or_else(|| invalid("KFF index offset overflow"))?;
    let rel_v = (12i64)
        .checked_sub(i64::try_from(index_end).map_err(|_| invalid("KFF index offset overflow"))?)
        .ok_or_else(|| invalid("KFF relative offset overflow"))?;
    let rel_r = i64::try_from(r_start)
        .map_err(|_| invalid("KFF offset overflow"))?
        .checked_sub(i64::try_from(index_end).map_err(|_| invalid("KFF index offset overflow"))?)
        .ok_or_else(|| invalid("KFF relative offset overflow"))?;

    let mut index_sec = Vec::with_capacity(index_len as usize);
    index_sec.push(b'i');
    index_sec.extend_from_slice(&nb_index_entries.to_be_bytes());
    index_sec.push(b'v');
    index_sec.extend_from_slice(&rel_v.to_be_bytes());
    index_sec.push(b'r');
    index_sec.extend_from_slice(&rel_r.to_be_bytes());
    index_sec.extend_from_slice(&0i64.to_be_bytes());
    write_all(&index_sec, &mut pos)?;

    // Footer 'v' section (with self-referential footer_size byte length).
    let footer_tmp = encode_v_section(&[
        (b"first_index", pos_i),
        (b"min_count", min_count),
        (b"max_count", footer_max_count),
        (b"counter_size", cw as u64),
        (b"footer_size", 0),
    ]);
    let footer_size = footer_tmp.len() as u64;
    let footer_sec = encode_v_section(&[
        (b"first_index", pos_i),
        (b"min_count", min_count),
        (b"max_count", footer_max_count),
        (b"counter_size", cw as u64),
        (b"footer_size", footer_size),
    ]);
    write_all(&footer_sec, &mut pos)?;
    write_all(FILE_MAGIC, &mut pos)?;
    drop(write_all);

    atomic.commit()?;
    Ok(())
}

/// Build a [`DatabaseHeader`] describing an external `.kff` database for reader compatibility.
pub fn kff_database_header(hdr: &KffHeader, sorted_pairs_len: u64) -> DatabaseHeader {
    let mut h = DatabaseHeader::new(hdr.k as u8, sorted_pairs_len, hdr.canonical);
    h.version = 2;
    h.sorted = true;
    h.file_size = hdr.file_size;
    h
}
