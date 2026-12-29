//! Fixed-width 512-bit (`[u64; 8]`) 2-bit-packed k-mer type for `k` up to 256.

use std::cmp::Ordering;
use std::fmt;
use std::str::FromStr;

use ahash::AHashMap;

use crate::error::{ProcessingError, ProcessingResult};

/// Number of 64-bit limbs (`8 * 64 = 512` bits = `2 * 256` bits for `k = 256`).
pub const BIGKMER_LIMBS: usize = 8;

/// Build a 256-entry table mapping one packed 2-bit byte to its reverse-complement
/// byte: each 2-bit pair `b` maps to complement `3 - b` and moves to the mirrored
/// pair slot (`i -> 3 - i`).
const fn build_rc_byte_table() -> [u8; 256] {
    let mut table = [0u8; 256];
    let mut b = 0usize;
    while b < 256 {
        let mut out = 0u8;
        let mut i = 0u32;
        while i < 4 {
            let pair = ((b >> (2 * i)) & 3) as u8;
            out |= (3 - pair) << (2 * (3 - i));
            i += 1;
        }
        table[b] = out;
        b += 1;
    }
    table
}

static RC_BYTE_TABLE: [u8; 256] = build_rc_byte_table();

/// Right-aligned 2-bit packed DNA k-mer supporting `k` in `1..=256`.
///
/// Limb `0` holds the lowest 64 bits (bases nearest the end of the k-mer); limb
/// `7` holds bits `448..512`. A = 0, C = 1, G = 2, T = 3; the lowest 2 bits are the
/// last nucleotide, matching `encode_kmer_bytes_u128` bit-for-bit for `k <= 64`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct BigKmer(pub [u64; BIGKMER_LIMBS]);

impl fmt::Debug for BigKmer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "BigKmer(")?;
        for limb in self.0.iter().rev() {
            write!(f, "{:016x}", limb)?;
        }
        write!(f, ")")
    }
}

impl BigKmer {
    /// All-zero (`AAAA...`) k-mer value.
    pub const ZERO: Self = Self([0; BIGKMER_LIMBS]);

    /// Strictly encode an ASCII DNA string containing only `A/C/G/T` (case-insensitive).
    pub fn from_dna(s: &str) -> ProcessingResult<Self> {
        Self::from_acgt_bytes(s.as_bytes())
    }

    /// Strictly encode `bytes` (length `1..=256`, only `ACGT`/`acgt`).
    pub fn from_acgt_bytes(bytes: &[u8]) -> ProcessingResult<Self> {
        if bytes.is_empty() || bytes.len() > 256 {
            return Err(ProcessingError::invalid_input(format!(
                "k-mer length {} out of supported range 1..=256",
                bytes.len()
            )));
        }
        let mut limbs = [0u64; BIGKMER_LIMBS];
        for (idx, &byte) in bytes.iter().enumerate() {
            let code = base_code(byte).ok_or_else(|| {
                ProcessingError::invalid_input(format!(
                    "invalid nucleotide byte {:?} at position {}",
                    byte as char, idx
                ))
            })?;
            shift_left_2_or(&mut limbs, u64::from(code));
        }
        Ok(Self(limbs))
    }

    /// Reverse-complement of the low `2k` bits, right-aligned into low `2k` bits.
    ///
    /// Uses a byte-level 2-bit pair reverse+complement lookup table across the
    /// 64-byte big-endian representation and shifts right to right-align `2k` bits.
    pub fn revcomp(&self, k: usize) -> Self {
        debug_assert!((1..=256).contains(&k));
        let mut src = [0u8; 64];
        for (i, &limb) in self.0.iter().enumerate() {
            src[i * 8..(i + 1) * 8].copy_from_slice(&limb.to_le_bytes());
        }
        let mut dst = [0u8; 64];
        for i in 0..64 {
            dst[i] = RC_BYTE_TABLE[usize::from(src[63 - i])];
        }
        let mut out = [0u64; BIGKMER_LIMBS];
        for (i, chunk) in dst.chunks_exact(8).enumerate() {
            let arr: [u8; 8] = chunk.try_into().expect("8-byte chunk");
            out[i] = u64::from_le_bytes(arr);
        }
        let shift = 512 - 2 * k;
        if shift > 0 {
            shr_limbs(&mut out, shift);
        }
        Self(out)
    }

    /// Canonical form `min(forward, reverse_complement)` for length `k`.
    #[inline]
    pub fn canonical_key(&self, k: usize) -> Self {
        let rc = self.revcomp(k);
        if *self <= rc {
            *self
        } else {
            rc
        }
    }

    /// Decode the low `2k` bits back to an uppercase DNA string of length `k`.
    pub fn to_dna_string(&self, k: usize) -> String {
        let mut out = String::with_capacity(k);
        for j in (0..k).rev() {
            let bit_pos = 2 * j;
            let limb = bit_pos / 64;
            let shift = bit_pos % 64;
            let code = (self.0[limb] >> shift) & 3;
            out.push(match code {
                0 => 'A',
                1 => 'C',
                2 => 'G',
                _ => 'T',
            });
        }
        out
    }

    /// Compact big-endian encoding of the low `2k` bits into `kb` bytes.
    pub fn to_be_bytes_compact(&self, kb: usize) -> Vec<u8> {
        assert!((1..=64).contains(&kb), "kb must be in 1..=64");
        let mut full = [0u8; 64];
        for i in 0..BIGKMER_LIMBS {
            full[i * 8..(i + 1) * 8].copy_from_slice(&self.0[BIGKMER_LIMBS - 1 - i].to_be_bytes());
        }
        full[64 - kb..].to_vec()
    }

    /// Decode `kb = ceil(2*k/8)` big-endian compact bytes into the low `2k` bits.
    pub fn from_be_bytes_compact(bytes: &[u8], k: usize) -> Self {
        let kb = (2 * k).div_ceil(8);
        assert!(
            bytes.len() == kb,
            "expected {kb} bytes for k={k}, got {}",
            bytes.len()
        );
        let mut full = [0u8; 64];
        full[64 - kb..].copy_from_slice(bytes);
        if kb * 8 > 2 * k {
            // Zero the unused high bits of the first byte.
            let used_bits = 2 * k - 8 * (kb - 1);
            full[64 - kb] &= (1u8 << used_bits) - 1;
        }
        let mut limbs = [0u64; BIGKMER_LIMBS];
        for i in 0..BIGKMER_LIMBS {
            let arr: [u8; 8] = full[i * 8..(i + 1) * 8].try_into().expect("8-byte chunk");
            limbs[BIGKMER_LIMBS - 1 - i] = u64::from_be_bytes(arr);
        }
        Self(limbs)
    }
}

impl FromStr for BigKmer {
    type Err = ProcessingError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::from_dna(s)
    }
}

impl Ord for BigKmer {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.iter().rev().cmp(other.0.iter().rev())
    }
}

impl PartialOrd for BigKmer {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[inline]
pub(crate) fn base_code(byte: u8) -> Option<u8> {
    match byte {
        b'A' | b'a' => Some(0),
        b'C' | b'c' => Some(1),
        b'G' | b'g' => Some(2),
        b'T' | b't' => Some(3),
        _ => None,
    }
}

#[inline]
fn shift_left_2_or(limbs: &mut [u64; BIGKMER_LIMBS], code: u64) {
    let mut carry = code;
    for limb in limbs.iter_mut() {
        let next_carry = *limb >> 62;
        *limb = (*limb << 2) | carry;
        carry = next_carry;
    }
}

fn shr_limbs(limbs: &mut [u64; BIGKMER_LIMBS], shift: usize) {
    debug_assert!(shift < 512);
    let limb_shift = shift / 64;
    let bit_shift = shift % 64;
    let src = *limbs;
    for (i, slot) in limbs.iter_mut().enumerate() {
        let idx = i + limb_shift;
        let mut v = if idx < BIGKMER_LIMBS {
            src[idx] >> bit_shift
        } else {
            0
        };
        if bit_shift != 0 && idx + 1 < BIGKMER_LIMBS {
            v |= src[idx + 1] << (64 - bit_shift);
        }
        *slot = v;
    }
}

/// Precomputed bit mask of the low `2k` bits across 8 limbs.
fn low_bit_mask(k: usize) -> [u64; BIGKMER_LIMBS] {
    let mut mask = [0u64; BIGKMER_LIMBS];
    if k >= 256 {
        return [u64::MAX; BIGKMER_LIMBS];
    }
    let bits = 2 * k;
    let full = bits / 64;
    let rem = bits % 64;
    for slot in mask.iter_mut().take(full) {
        *slot = u64::MAX;
    }
    if rem != 0 && full < BIGKMER_LIMBS {
        mask[full] = (1u64 << rem) - 1;
    }
    mask
}

/// Bit-reversal + adjacent-pair swap mask (2-bit group lane isolation).
const PAIR_LO_MASK: u64 = 0x5555_5555_5555_5555;

/// Bitwise reverse-complement of the low `2k` bits of `limbs`, right-aligned.
///
/// Produces the exact same result as `BigKmer(limbs).revcomp(k)` without the
/// 256-entry byte table.
#[inline]
pub fn revcomp_bits(limbs: &[u64; BIGKMER_LIMBS], k: usize) -> [u64; BIGKMER_LIMBS] {
    debug_assert!((1..=256).contains(&k));
    let shift = 512 - 2 * k;
    let mut aligned = [0u64; BIGKMER_LIMBS];
    if shift == 0 {
        aligned.copy_from_slice(limbs);
    } else {
        let ls = shift / 64;
        let bs = shift % 64;
        for i in (ls..BIGKMER_LIMBS).rev() {
            let src = i - ls;
            let mut v = limbs[src] << bs;
            if bs != 0 && src > 0 {
                v |= limbs[src - 1] >> (64 - bs);
            }
            aligned[i] = v;
        }
    }

    let mut out = [0u64; BIGKMER_LIMBS];
    for i in 0..BIGKMER_LIMBS {
        let r = aligned[BIGKMER_LIMBS - 1 - i].reverse_bits();
        let swapped = ((r >> 1) & PAIR_LO_MASK) | ((r & PAIR_LO_MASK) << 1);
        out[i] = !swapped;
    }
    let mask = low_bit_mask(k);
    for (slot, m) in out.iter_mut().zip(mask.iter()) {
        *slot &= *m;
    }
    out
}

const BASE_LUT: [u8; 256] = {
    let mut lut = [255u8; 256];
    lut[b'A' as usize] = 0;
    lut[b'a' as usize] = 0;
    lut[b'C' as usize] = 1;
    lut[b'c' as usize] = 1;
    lut[b'G' as usize] = 2;
    lut[b'g' as usize] = 2;
    lut[b'T' as usize] = 3;
    lut[b't' as usize] = 3;
    lut
};

/// Lightweight rolling canonical k-mer scanner maintaining only the forward limbs.
pub struct RollingBigKmerScanner {
    k: usize,
    canonical: bool,
    nlimbs: usize,
    top_limb: usize,
    top_mask: u64,
    fwd: [u64; BIGKMER_LIMBS],
    run_len: usize,
}

impl RollingBigKmerScanner {
    pub fn new(k: usize, canonical: bool) -> Self {
        debug_assert!((1..=256).contains(&k));
        let bits = 2 * k;
        let nlimbs = bits.div_ceil(64);
        let top_limb = nlimbs - 1;
        let rem = bits % 64;
        let top_mask = if rem == 0 {
            u64::MAX
        } else {
            (1u64 << rem) - 1
        };
        Self {
            k,
            canonical,
            nlimbs,
            top_limb,
            top_mask,
            fwd: [0; BIGKMER_LIMBS],
            run_len: 0,
        }
    }

    #[inline(always)]
    pub fn reset(&mut self) {
        self.fwd = [0; BIGKMER_LIMBS];
        self.run_len = 0;
    }

    #[inline(always)]
    pub fn push(&mut self, byte: u8) -> Option<BigKmer> {
        let code = BASE_LUT[byte as usize];
        if code <= 3 {
            let mut carry = u64::from(code);
            for limb in self.fwd[..self.nlimbs].iter_mut() {
                let next = *limb >> 62;
                *limb = (*limb << 2) | carry;
                carry = next;
            }
            self.fwd[self.top_limb] &= self.top_mask;
            self.run_len += 1;
            if self.run_len >= self.k {
                if !self.canonical {
                    return Some(BigKmer(self.fwd));
                }
                let rc = revcomp_bits(&self.fwd, self.k);
                for i in (0..=self.top_limb).rev() {
                    if self.fwd[i] != rc[i] {
                        return Some(BigKmer(if self.fwd[i] < rc[i] { self.fwd } else { rc }));
                    }
                }
                return Some(BigKmer(self.fwd));
            }
            None
        } else {
            self.fwd = [0; BIGKMER_LIMBS];
            self.run_len = 0;
            None
        }
    }
}
/// Incremental skip-N k-mer window scanner over DNA byte streams.
///
/// Non-ACGT bytes (including `N`/`n` and IUPAC ambiguity codes) reset the rolling
/// window (`val = 0, run_len = 0`). Lowercase `a/c/g/t` are accepted.
pub struct BigKmerScanner {
    k: usize,
    canonical: bool,
    mask: [u64; BIGKMER_LIMBS],
    val: BigKmer,
    run_len: usize,
}

impl BigKmerScanner {
    pub fn new(k: usize, canonical: bool) -> Self {
        Self {
            k,
            canonical,
            mask: low_bit_mask(k),
            val: BigKmer::ZERO,
            run_len: 0,
        }
    }

    pub fn reset(&mut self) {
        self.val = BigKmer::ZERO;
        self.run_len = 0;
    }

    /// Push one byte; returns `Some((key, canonicalized))` for each complete window.
    #[inline]
    pub fn push(&mut self, byte: u8) -> Option<BigKmer> {
        if let Some(code) = base_code(byte) {
            shift_left_2_or(&mut self.val.0, u64::from(code));
            for i in 0..BIGKMER_LIMBS {
                self.val.0[i] &= self.mask[i];
            }
            self.run_len += 1;
            if self.run_len >= self.k {
                let key = if self.canonical {
                    self.val.canonical_key(self.k)
                } else {
                    self.val
                };
                return Some(key);
            }
            None
        } else {
            self.val = BigKmer::ZERO;
            self.run_len = 0;
            None
        }
    }

    /// Scan a contiguous batch of sequence records separated by non-ACGT bytes,
    /// accumulating counts into `counts`.
    pub fn count_chunk(
        &mut self,
        bytes: &[u8],
        counts: &mut AHashMap<BigKmer, u64>,
    ) -> ProcessingResult<()> {
        for &b in bytes {
            if let Some(key) = self.push(b) {
                match counts.get_mut(&key) {
                    Some(c) => {
                        *c = c.checked_add(1).ok_or_else(|| {
                            ProcessingError::overflow("large-k count exceeded u64::MAX")
                        })?;
                    }
                    None => {
                        counts.insert(key, 1);
                    }
                }
            }
        }
        Ok(())
    }
}

#[inline]
fn mix64(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Uniform 64-bit hash mixing all 8 limbs of a `BigKmer`.
pub fn hash_big_kmer(key: &BigKmer) -> u64 {
    let mut acc = key.0[0];
    for (i, &limb) in key.0.iter().enumerate().skip(1) {
        acc ^= mix64(limb.wrapping_add((i as u64).wrapping_mul(0x517C_C1B7_2722_0A95)));
        acc = acc.rotate_left(23);
    }
    mix64(acc)
}

/// ntCard subsampler for large (`k > 64`) k-mers using the same top-bit sampling
/// and low-bit bucket index convention as `NtCardChunkSampler`.
#[derive(Debug, Clone, Copy)]
pub struct BigKNtCardSampler {
    kmer_size: usize,
    canonical: bool,
    sample_shift: u32,
    bucket_mask: u64,
}

impl BigKNtCardSampler {
    pub fn new(kmer_size: usize, canonical: bool, sample_bits: u32, bucket_count: usize) -> Self {
        Self {
            kmer_size,
            canonical,
            sample_shift: 64 - sample_bits,
            bucket_mask: (bucket_count as u64) - 1,
        }
    }

    /// Sample all valid k-mers in `bytes` (records separated by non-ACGT bytes),
    /// returning `(windows, sampled_occurrences, hit_bucket_indices)`.
    pub fn sample_chunk(&self, bytes: &[u8]) -> (u64, u64, Vec<u32>) {
        let mut scanner = BigKmerScanner::new(self.kmer_size, self.canonical);
        let mut windows = 0u64;
        let mut sampled = 0u64;
        let mut hits = Vec::new();
        for &b in bytes {
            if let Some(key) = scanner.push(b) {
                windows += 1;
                let h = hash_big_kmer(&key);
                if (h >> self.sample_shift) == 0 {
                    hits.push((h & self.bucket_mask) as u32);
                    sampled += 1;
                }
            }
        }
        (windows, sampled, hits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kmer::encoding::{encode_kmer_bytes_u128, reverse_complement_u128};

    struct XorShift(u64);
    impl XorShift {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
        fn idx(&mut self, n: usize) -> usize {
            (self.next() % (n as u64)) as usize
        }
    }

    fn naive_rc(s: &str) -> String {
        s.bytes()
            .rev()
            .map(|b| match b.to_ascii_uppercase() {
                b'A' => 'T',
                b'C' => 'G',
                b'G' => 'C',
                b'T' => 'A',
                _ => panic!("unexpected"),
            })
            .collect()
    }

    #[test]
    fn matches_u128_encoding_for_k_1_to_64() {
        let mut rng = XorShift(0x9E37_79B9_7F4A_7C15);
        let alphabet = b"ACGTacgt";
        for k in 1..=64usize {
            for _ in 0..64 {
                let s: String = (0..k)
                    .map(|_| alphabet[rng.idx(alphabet.len())] as char)
                    .collect();
                let expected = encode_kmer_bytes_u128(s.as_bytes()).unwrap();
                let got = BigKmer::from_str(&s).unwrap();
                let got_u128 = got.0[1] as u128 * (1u128 << 64) + got.0[0] as u128;
                assert_eq!(got_u128, expected, "k={k} s={s}");
                assert_eq!(got.to_dna_string(k), s.to_ascii_uppercase());
            }
        }
    }

    #[test]
    fn revcomp_matches_naive_and_u128_across_large_k() {
        let mut rng = XorShift(0x1234_5678_9ABC_DEF1);
        for k in [65usize, 67, 100, 128, 129, 200, 255, 256] {
            for _ in 0..32 {
                let s: String = (0..k).map(|_| b"ACGT"[rng.idx(4)] as char).collect();
                let key = BigKmer::from_dna(&s).unwrap();
                let rc = key.revcomp(k);
                assert_eq!(rc.to_dna_string(k), naive_rc(&s));
                // Round-trip: rc(rc(x)) == x
                assert_eq!(rc.revcomp(k), key);
                let compact = key.to_be_bytes_compact((2 * k).div_ceil(8));
                assert_eq!(BigKmer::from_be_bytes_compact(&compact, k), key);
            }
        }
        // Cross-check k <= 64 revcomp with u128 helper.
        for k in [1usize, 2, 13, 32, 64] {
            let s: String = (0..k).map(|i| ['A', 'C', 'G', 'T'][(i * 7) % 4]).collect();
            let u = encode_kmer_bytes_u128(s.as_bytes()).unwrap();
            let key = BigKmer::from_dna(&s).unwrap();
            assert_eq!(key.revcomp(k).0[0], reverse_complement_u128(u, k) as u64);
            assert_eq!(
                key.revcomp(k).0[1],
                (reverse_complement_u128(u, k) >> 64) as u64
            );
        }
    }

    #[test]
    fn revcomp_bits_and_rolling_scanner_match_reference() {
        let mut rng = XorShift(0xDEAD_BEEF_CAFE_BABE);
        for k in [65usize, 66, 67, 100, 127, 128, 129, 151, 200, 255, 256] {
            for _ in 0..300 {
                let s: String = (0..k).map(|_| b"ACGT"[rng.idx(4)] as char).collect();
                let key = BigKmer::from_dna(&s).unwrap();
                assert_eq!(
                    revcomp_bits(&key.0, k),
                    key.revcomp(k).0,
                    "revcomp_bits mismatch k={k}"
                );
            }
            let mut fwd_scan = RollingBigKmerScanner::new(k, false);
            let mut can_scan = RollingBigKmerScanner::new(k, true);
            let mut stream = Vec::new();
            for seg in 0..20 {
                if seg > 0 {
                    stream.extend_from_slice(b"NNnN");
                }
                let len = k + rng.idx(200);
                for _ in 0..len {
                    stream.push(b"ACGTacgt"[rng.idx(8)]);
                }
            }
            let mut naive_fwd = Vec::new();
            let mut naive_can = Vec::new();
            for start in 0..stream.len().saturating_sub(k - 1) {
                let window = &stream[start..start + k];
                if window.iter().all(|b| b"ACGTacgt".contains(b)) {
                    let key = BigKmer::from_acgt_bytes(window).unwrap();
                    naive_fwd.push(key);
                    naive_can.push(key.canonical_key(k));
                }
            }
            let got_fwd: Vec<_> = stream.iter().filter_map(|&b| fwd_scan.push(b)).collect();
            let got_can: Vec<_> = stream.iter().filter_map(|&b| can_scan.push(b)).collect();
            assert_eq!(got_fwd, naive_fwd, "fwd rolling mismatch k={k}");
            assert_eq!(got_can, naive_can, "canonical rolling mismatch k={k}");
        }
    }
    #[test]
    fn ordering_is_numeric_big_endian_limbs() {
        let a = BigKmer([0, 0, 0, 0, 0, 0, 0, 1]);
        let b = BigKmer([u64::MAX, 0, 0, 0, 0, 0, 0, 0]);
        assert!(a > b, "higher limb must dominate all lower limbs");
        let mut v = [BigKmer([3; 8]), BigKmer([1; 8]), BigKmer([2; 8])];
        v.sort();
        assert_eq!(v[0].0[0], 1);
    }
}
