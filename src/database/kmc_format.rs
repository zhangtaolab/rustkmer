//! Clean-room pure-Rust reader for KMC `.kmc_pre` / `.kmc_suf` databases (KMC 3.2.4 layout).
//!
//! Supports `kmc_version = 0x200` (KMC2/KMC3 default) and `kmc_version = 0` (KMC1 sorted, e.g.
//! produced by `kmc_tools transform ... sort`). Layout specification is frozen in
//! `docs/implementation/phase-22-interop-release-plan.md` §3 and verified byte-for-byte against
//! `kmc_tools transform <db> dump -s` across k=21/25/31, canonical and `-b` databases.
//!
//! KMC writing is intentionally not provided in 1.0.0; users export `.rkdb` or text and convert
//! with official `kmc_tools`.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::error::{ProcessingError, ProcessingResult};

/// Decoded KMC header parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KmcHeader {
    pub k: u16,
    pub canonical: bool,
    pub counter_size: u32,
    pub lut_prefix_len: u32,
    pub signature_len: u32,
    pub min_count: u32,
    pub max_count: u64,
    pub total_kmers: u64,
    pub kmc_version: u32,
    pub suf_size: usize,
}

fn invalid(msg: impl Into<String>) -> ProcessingError {
    ProcessingError::invalid_input(msg)
}

fn invalid_io(msg: &str, e: std::io::Error) -> ProcessingError {
    ProcessingError::with_context(msg.to_string(), e)
}

/// Cheap magic sniff for `.kmc_pre` bytes.
pub fn is_kmc_magic(head: &[u8]) -> bool {
    head.starts_with(b"KMCP")
}

fn strip_kmc_ext(s: &str) -> &str {
    if let Some(stripped) = s.strip_suffix(".kmc_pre") {
        stripped
    } else if let Some(stripped) = s.strip_suffix(".kmc_suf") {
        stripped
    } else {
        s
    }
}

/// Resolve user-supplied KMC path (prefix, `.kmc_pre`, or `.kmc_suf`) to existing `(.kmc_pre, .kmc_suf)` paths.
pub fn resolve_kmc_paths(path: &Path) -> ProcessingResult<(PathBuf, PathBuf)> {
    let s = path.to_string_lossy();
    let base = strip_kmc_ext(&s);
    let pre = PathBuf::from(format!("{base}.kmc_pre"));
    let suf = PathBuf::from(format!("{base}.kmc_suf"));
    if !pre.is_file() || !suf.is_file() {
        return Err(invalid(format!(
            "KMC database requires both '{}' and '{}' to exist",
            pre.display(),
            suf.display()
        )));
    }
    Ok((pre, suf))
}

/// Return `true` if `path` resolves to an existing pair of KMC files.
pub fn kmc_files_exist(path: &Path) -> bool {
    let s = path.to_string_lossy();
    let base = strip_kmc_ext(&s);
    PathBuf::from(format!("{base}.kmc_pre")).is_file()
        && PathBuf::from(format!("{base}.kmc_suf")).is_file()
}

fn take_u8(buf: &[u8], pos: &mut usize) -> ProcessingResult<u8> {
    let b = *buf
        .get(*pos)
        .ok_or_else(|| invalid("Truncated KMC header byte field"))?;
    *pos = pos
        .checked_add(1)
        .ok_or_else(|| invalid("KMC header cursor overflow"))?;
    Ok(b)
}

fn take_u32(buf: &[u8], pos: &mut usize) -> ProcessingResult<u32> {
    let end = pos
        .checked_add(4)
        .ok_or_else(|| invalid("KMC header cursor overflow"))?;
    let sl = buf
        .get(*pos..end)
        .ok_or_else(|| invalid("Truncated KMC header u32 field"))?;
    *pos = end;
    Ok(u32::from_le_bytes([sl[0], sl[1], sl[2], sl[3]]))
}

fn take_u64(buf: &[u8], pos: &mut usize) -> ProcessingResult<u64> {
    let end = pos
        .checked_add(8)
        .ok_or_else(|| invalid("KMC header cursor overflow"))?;
    let sl = buf
        .get(*pos..end)
        .ok_or_else(|| invalid("Truncated KMC header u64 field"))?;
    *pos = end;
    let mut a = [0u8; 8];
    a.copy_from_slice(sl);
    Ok(u64::from_le_bytes(a))
}

fn read_exact_at(file: &mut File, offset: u64, buf: &mut [u8]) -> ProcessingResult<()> {
    file.seek(SeekFrom::Start(offset))
        .map_err(|e| invalid_io("KMC seek failed", e))?;
    file.read_exact(buf)
        .map_err(|e| invalid_io("KMC unexpected EOF during read", e))
}

/// Read and validate KMC header parameters (without loading LUT or suffix records).
pub fn read_kmc_header(path: &Path) -> ProcessingResult<KmcHeader> {
    parse_kmc_layout_for_path(path).map(|(hdr, _, _)| hdr)
}

pub(crate) fn parse_kmc_layout_for_path(path: &Path) -> ProcessingResult<(KmcHeader, u64, u64)> {
    let (pre_path, suf_path) = resolve_kmc_paths(path)?;
    let pre_len = std::fs::metadata(&pre_path)
        .map_err(|e| invalid_io("Cannot stat .kmc_pre", e))?
        .len();
    let suf_len = std::fs::metadata(&suf_path)
        .map_err(|e| invalid_io("Cannot stat .kmc_suf", e))?
        .len();
    if pre_len < 80 || suf_len < 8 {
        return Err(invalid("KMC files too short to contain valid headers"));
    }

    let mut pre = File::open(&pre_path).map_err(|e| invalid_io("Cannot open .kmc_pre", e))?;
    let mut suf = File::open(&suf_path).map_err(|e| invalid_io("Cannot open .kmc_suf", e))?;

    let mut pre_head = [0u8; 4];
    read_exact_at(&mut pre, 0, &mut pre_head)?;
    let mut pre_tail_magic = [0u8; 4];
    read_exact_at(&mut pre, pre_len - 4, &mut pre_tail_magic)?;
    if &pre_head != b"KMCP" || &pre_tail_magic != b"KMCP" {
        return Err(invalid(".kmc_pre missing KMCP leading or trailing marker"));
    }

    let mut suf_head = [0u8; 4];
    read_exact_at(&mut suf, 0, &mut suf_head)?;
    let mut suf_tail = [0u8; 4];
    read_exact_at(&mut suf, suf_len - 4, &mut suf_tail)?;
    if &suf_head != b"KMCS" || &suf_tail != b"KMCS" {
        return Err(invalid(".kmc_suf missing KMCS leading or trailing marker"));
    }

    let mut trailer = [0u8; 8];
    read_exact_at(&mut pre, pre_len - 12, &mut trailer)?;
    let kmc_version = u32::from_le_bytes([trailer[0], trailer[1], trailer[2], trailer[3]]);
    if kmc_version != 0 && kmc_version != 0x200 {
        return Err(invalid(format!(
            "Unsupported KMC version marker {kmc_version:#x} (expected 0 or 0x200)"
        )));
    }
    let header_offset = u64::from(trailer[4]);
    let back = header_offset
        .checked_add(8)
        .ok_or_else(|| invalid("KMC header offset overflow"))?;
    if header_offset < 37 {
        return Err(invalid(
            "KMC header_offset smaller than parameter header size",
        ));
    }
    let hpos = pre_len
        .checked_sub(back)
        .ok_or_else(|| invalid("KMC header_offset underflow"))?;

    let read_len = header_offset.min(64);
    let mut hbuf = vec![0u8; read_len as usize];
    read_exact_at(&mut pre, hpos, &mut hbuf)?;

    let mut pos = 0usize;
    let k_raw = take_u32(&hbuf, &mut pos)?;
    let mode = take_u32(&hbuf, &mut pos)?;
    let counter_size = take_u32(&hbuf, &mut pos)?;
    let lut_prefix_len = take_u32(&hbuf, &mut pos)?;
    let signature_len = if kmc_version == 0x200 {
        take_u32(&hbuf, &mut pos)?
    } else {
        0
    };
    let min_count = take_u32(&hbuf, &mut pos)?;
    let max_count_lo = take_u32(&hbuf, &mut pos)?;
    let total_kmers = take_u64(&hbuf, &mut pos)?;
    let both_raw = take_u8(&hbuf, &mut pos)?;
    let max_count = if kmc_version == 0 {
        let hi = take_u32(&hbuf, &mut pos)?;
        u64::from(max_count_lo) | (u64::from(hi) << 32)
    } else {
        u64::from(max_count_lo)
    };

    if k_raw == 0 || k_raw > 64 {
        return Err(invalid(format!(
            "Unsupported KMC k={k_raw}: rustkmer direct KMC reader supports k in 1..=64"
        )));
    }
    if mode != 0 {
        return Err(invalid(format!(
            "Unsupported KMC mode {mode} (Quake-compatible counters are not supported)"
        )));
    }
    if counter_size > 8 {
        return Err(invalid(format!(
            "Invalid KMC counter_size {counter_size} (expected 0..=8)"
        )));
    }
    if lut_prefix_len > k_raw || (k_raw - lut_prefix_len) % 4 != 0 {
        return Err(invalid(format!(
            "Invalid KMC lut_prefix_length {lut_prefix_len} for k={k_raw}"
        )));
    }
    if lut_prefix_len >= 31 {
        return Err(invalid(format!(
            "KMC lut_prefix_length {lut_prefix_len} too large for safe LUT indexing"
        )));
    }
    let suf_size = ((k_raw - lut_prefix_len) / 4) as usize;
    let rec_size = suf_size
        .checked_add(counter_size as usize)
        .ok_or_else(|| invalid("KMC record size overflow"))?;
    let suf_body_len = suf_len - 8;
    let required_suf = total_kmers
        .checked_mul(rec_size as u64)
        .ok_or_else(|| invalid("KMC suffix byte count overflow"))?;
    if required_suf > suf_body_len {
        return Err(invalid(format!(
            "Truncated .kmc_suf: header declares {} records of {} bytes ({} bytes), body has {} bytes",
            total_kmers, rec_size, required_suf, suf_body_len
        )));
    }

    let size_inner = (pre_len - 8)
        .checked_sub(4)
        .ok_or_else(|| invalid("KMC pre size underflow"))?;
    let whole_lut_size: u64 = if kmc_version == 0x200 {
        if signature_len >= 31 {
            return Err(invalid(format!(
                "KMC signature_len {signature_len} out of supported bounds"
            )));
        }
        let shift = 2u32 * signature_len;
        let sig_map_size = (1u64 << shift)
            .checked_add(1)
            .ok_or_else(|| invalid("KMC signature_map_size overflow"))?;
        let sig_bytes = sig_map_size
            .checked_mul(4)
            .ok_or_else(|| invalid("KMC signature_map byte size overflow"))?;
        let tail_block = header_offset
            .checked_add(8)
            .ok_or_else(|| invalid("KMC header block size overflow"))?;
        let used = sig_bytes
            .checked_add(tail_block)
            .ok_or_else(|| invalid("KMC LUT area arithmetic overflow"))?;
        let lut_area_bytes = size_inner
            .checked_sub(used)
            .ok_or_else(|| invalid("KMC LUT area size underflow (corrupt header)"))?;
        lut_area_bytes / 8
    } else {
        1u64 << (2u32 * lut_prefix_len)
    };

    let lut_end = 12u64
        .checked_add(
            whole_lut_size
                .checked_mul(8)
                .ok_or_else(|| invalid("KMC LUT byte overflow"))?,
        )
        .ok_or_else(|| invalid("KMC LUT end overflow"))?;
    if lut_end > pre_len {
        return Err(invalid(format!(
            "KMC LUT area [12..{lut_end}) exceeds .kmc_pre file size {pre_len}"
        )));
    }

    let hdr = KmcHeader {
        k: k_raw as u16,
        canonical: both_raw == 0,
        counter_size,
        lut_prefix_len,
        signature_len,
        min_count,
        max_count,
        total_kmers,
        kmc_version,
        suf_size,
    };
    Ok((hdr, whole_lut_size, hpos))
}

/// Read all KMC records and return `(header, sorted_unique_internal_pairs)` matching
/// `kmc_tools transform <db> dump` default semantics (including header min/max count filtering).
pub fn read_kmc_pairs(path: &Path) -> ProcessingResult<(KmcHeader, Vec<(u128, u64)>)> {
    use memmap2::MmapOptions;
    use rayon::prelude::*;

    let (hdr, whole_lut_size, _hpos) = parse_kmc_layout_for_path(path)?;
    let (pre_path, suf_path) = resolve_kmc_paths(path)?;
    let mut pre = File::open(&pre_path).map_err(|e| invalid_io("Cannot open .kmc_pre", e))?;

    let lut_bytes_len =
        usize::try_from(whole_lut_size * 8).map_err(|_| invalid("KMC LUT too large for memory"))?;
    let mut lut_raw = vec![0u8; lut_bytes_len];
    read_exact_at(&mut pre, 12, &mut lut_raw)?;
    let mut lut: Vec<u64> = Vec::with_capacity(whole_lut_size as usize);
    for chunk in lut_raw.chunks_exact(8) {
        let mut a = [0u8; 8];
        a.copy_from_slice(chunk);
        lut.push(u64::from_le_bytes(a));
    }
    if hdr.kmc_version == 0 {
        if lut.is_empty() {
            return Err(invalid("KMC1 LUT is unexpectedly empty"));
        }
        let last = lut.len() - 1;
        lut[last] = hdr.total_kmers;
    }

    // Memory-map `.kmc_suf` so all suffix records are read via contiguous slices with zero per-record
    // read() syscalls (replacing `total` individual 10-20 byte read_exact calls on a raw File).
    let suf_file = File::open(&suf_path).map_err(|e| invalid_io("Cannot open .kmc_suf", e))?;
    // SAFETY: read-only mapping; record slices are bounds-checked before iteration below.
    let suf_mmap = unsafe { MmapOptions::new().map(&suf_file) }
        .map_err(|e| invalid_io("Cannot mmap .kmc_suf", e))?;

    let pre_mask: u64 = if hdr.lut_prefix_len == 0 {
        0
    } else {
        (1u64 << (2u32 * hdr.lut_prefix_len)) - 1
    };
    let suf_bits = 2u32 * (u32::from(hdr.k) - hdr.lut_prefix_len);
    let rec_size = hdr.suf_size + hdr.counter_size as usize;
    let suf_size = hdr.suf_size;
    let counter_size = hdr.counter_size as usize;
    let min_count = u64::from(hdr.min_count);
    let max_count = hdr.max_count;
    let total = hdr.total_kmers;
    let total_usize =
        usize::try_from(total).map_err(|_| invalid("KMC total_kmers usize overflow"))?;
    let body_bytes = total
        .checked_mul(rec_size as u64)
        .and_then(|v| v.checked_add(4))
        .ok_or_else(|| invalid("KMC suffix byte size overflow"))?;
    if body_bytes > suf_mmap.len() as u64 {
        return Err(invalid("Truncated .kmc_suf record body in mmap"));
    }

    let mut pairs: Vec<(u128, u64)> = Vec::with_capacity(total_usize);
    let mut lut_pos = 0usize;
    for (i, rec) in suf_mmap[4..body_bytes as usize]
        .chunks_exact(rec_size)
        .enumerate()
    {
        let i_u64 = i as u64;
        while lut_pos < lut.len() && lut[lut_pos] == i_u64 {
            lut_pos += 1;
        }
        if lut_pos >= lut.len() {
            return Err(invalid(format!(
                "Corrupt KMC LUT: cursor exhausted at suffix index {i_u64} of {total}"
            )));
        }
        let prefix_val = (lut_pos as u64) & pre_mask;

        let mut sval: u128 = 0;
        for &b in &rec[..suf_size] {
            sval = (sval << 8) | u128::from(b);
        }
        let full: u128 = if suf_bits >= 128 {
            sval
        } else {
            sval | (u128::from(prefix_val) << suf_bits)
        };
        let key_internal = full;

        let mut cnt: u64 = 1;
        if counter_size != 0 {
            let mut cbuf = [0u8; 8];
            cbuf[..counter_size].copy_from_slice(&rec[suf_size..suf_size + counter_size]);
            cnt = u64::from_le_bytes(cbuf);
        }

        if counter_size != 0 && (cnt < min_count || cnt > max_count) {
            continue;
        }
        if cnt == 0 {
            continue;
        }
        pairs.push((key_internal, cnt));
    }

    // Parallel sort + in-place adjacent compaction produces the identical ascending unique pairs
    // (skipping count 0, summing duplicates with checked u64 addition) without allocating a second Vec.
    pairs.par_sort_unstable_by_key(|p| p.0);
    let mut w = 0usize;
    for r in 0..pairs.len() {
        let (k, c) = pairs[r];
        if w > 0 && pairs[w - 1].0 == k {
            let last = &mut pairs[w - 1];
            last.1 = last
                .1
                .checked_add(c)
                .ok_or_else(|| ProcessingError::overflow("u64 count overflow merging KMC keys"))?;
        } else {
            pairs[w] = (k, c);
            w += 1;
        }
    }
    pairs.truncate(w);

    Ok((hdr, pairs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn take_helpers_bounds_safe() {
        let data = [1u8, 2, 3, 4, 5, 6, 7, 8, 9];
        let mut p = 0usize;
        assert_eq!(
            take_u32(&data, &mut p).unwrap(),
            u32::from_le_bytes([1, 2, 3, 4])
        );
        assert_eq!(
            take_u32(&data, &mut p).unwrap(),
            u32::from_le_bytes([5, 6, 7, 8])
        );
        assert!(take_u8(&data, &mut p).is_ok());
        assert!(take_u8(&data, &mut p).is_err());
    }

    #[test]
    fn kmc_magic_and_missing_pair_errors() {
        assert!(is_kmc_magic(b"KMCP\x00\x00"));
        assert!(!is_kmc_magic(b"KMCS"));
        let err = resolve_kmc_paths(Path::new("/nonexistent/prefix_xyz")).unwrap_err();
        assert_eq!(err.exit_code(), Some(4));
        assert_eq!(err.error_code(), "INPUT_INVALID");
    }
}
