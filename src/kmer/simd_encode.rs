//! Phase 19 runtime-dispatched SIMD k-mer encoder (`k <= 32`) with 2-bit packing and
//! `N`-mask run scanning.
//!
//! - Runtime backend selection (never forces `-C target-cpu=native`): aarch64 NEON,
//!   x86_64 AVX2 / SSE2 when detected via `is_x86_feature_detected!`, and portable scalar.
//!   The environment variable `RUSTKMER_SIMD` (`auto`, `scalar`, `neon`, `avx2`, `sse2`)
//!   can force a backend for differential testing (falls back to `Scalar` if unsupported).
//! - SIMD maps 16 (or 32 on AVX2) ASCII bytes to 2-bit codes `0..3` and invalid code `0xFF`
//!   for any non-ACGT byte (uppercase and lowercase ACGT both valid, matching
//!   [`crate::kmer::encoding::RollingEncoder`]).
//! - Codes are packed to MSB-first 2-bit bytes and (when canonical) reverse-complement bytes;
//!   windows are emitted per contiguous ACGT run with branch-free O(1) packed-word loads.
//!
//! Bit order matches `encode_kmer_bytes`: for k bases, first base is in the most significant
//! 2-bit pair and last base in the least significant pair.

use std::sync::LazyLock;

use crate::error::KmerError;

use super::encoding::MAX_KMER_SIZE_IN_U64;

/// Runtime-selected SIMD implementation for base-to-code mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SimdBackend {
    /// Portable scalar byte loop.
    Scalar,
    /// AArch64 NEON (`uint8x16_t`, baseline on all aarch64 CPUs).
    Neon,
    /// x86_64 AVX2 (`__m256i`, runtime-detected).
    Avx2,
    /// x86_64 SSE2 (`__m128i`, runtime-detected).
    Sse2,
}

impl SimdBackend {
    /// Detect native backend availability without reading environment overrides.
    pub fn detect_native() -> Self {
        #[cfg(target_arch = "aarch64")]
        {
            SimdBackend::Neon
        }
        #[cfg(target_arch = "x86_64")]
        {
            if is_x86_feature_detected!("avx2") {
                SimdBackend::Avx2
            } else if is_x86_feature_detected!("sse2") {
                SimdBackend::Sse2
            } else {
                SimdBackend::Scalar
            }
        }
        #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
        {
            SimdBackend::Scalar
        }
    }

    /// Resolve backend from `RUSTKMER_SIMD` (cached after first read) or native default.
    pub fn current() -> Self {
        static CACHED: LazyLock<SimdBackend> = LazyLock::new(|| {
            let native = SimdBackend::detect_native();
            match std::env::var("RUSTKMER_SIMD") {
                Ok(raw) => SimdBackend::parse_override(&raw, native),
                Err(_) => native,
            }
        });
        *CACHED
    }

    /// Pure helper resolving an explicit override string against a native backend.
    pub fn parse_override(raw: &str, native: SimdBackend) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "scalar" => SimdBackend::Scalar,
            "neon" => {
                if cfg!(target_arch = "aarch64") {
                    SimdBackend::Neon
                } else {
                    native
                }
            }
            "avx2" => {
                #[cfg(target_arch = "x86_64")]
                {
                    if is_x86_feature_detected!("avx2") {
                        return SimdBackend::Avx2;
                    }
                }
                native
            }
            "sse2" => {
                #[cfg(target_arch = "x86_64")]
                {
                    if is_x86_feature_detected!("sse2") {
                        return SimdBackend::Sse2;
                    }
                }
                native
            }
            _ => native,
        }
    }
}

/// Constant 2-bit complement + reverse table for a packed 4-base byte (`base0` at bits 7..6).
/// Not used for window extraction alignment (which packs `codes` directly at exact positions);
/// kept for tests verifying byte-level RC consistency.
#[inline]
fn complement2(code: u8) -> u8 {
    3 - code
}

/// Pack 8 code bytes (`c_i` in byte `i` of `codes8`) into big-endian 2-bit `u16`
/// (`c0` in bits 15..14, ..., `c7` in bits 1..0). Caller masks invalid `0xFF` codes with `& 3`.
#[inline]
pub fn pack8_codes_be(codes8: u64) -> u16 {
    let x = codes8 & 0x0303_0303_0303_0303;
    // Gather into little-endian 2-bit positions (c0 at bits 0..1 ... c7 at bits 14..15).
    let a = (x | (x >> 6)) & 0x0F0F_0F0F_0F0F_0F0F;
    let b = (a | (a >> 12)) & 0x00FF_00FF_00FF_00FF;
    let c = (b | (b >> 24)) as u16;
    // Reverse bit order then restore within-pair bit order -> big-endian 2-bit stream.
    let r = c.reverse_bits();
    ((r & 0x5555) << 1) | ((r >> 1) & 0x5555)
}

/// Map arbitrary bytes to 2-bit codes (`A/a=0, C/c=1, G/g=2, T/t=3`, anything else `0xFF`) — scalar.
pub fn map_codes_scalar(input: &[u8], out: &mut [u8]) {
    debug_assert_eq!(input.len(), out.len());
    for (src, dst) in input.iter().zip(out.iter_mut()) {
        *dst = match src {
            b'A' | b'a' => 0,
            b'C' | b'c' => 1,
            b'G' | b'g' => 2,
            b'T' | b't' => 3,
            _ => 0xFF,
        };
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
fn map_codes_neon_block(chunk: &[u8; 16], out: &mut [u8; 16]) {
    // SAFETY: NEON is enabled for this function and on every aarch64 target; pointers refer to
    // live 16-byte arrays `chunk` and `out` of exact matching length.
    unsafe {
        use std::arch::aarch64::*;
        let v = vld1q_u8(chunk.as_ptr());
        let is_a = vorrq_u8(vceqq_u8(v, vdupq_n_u8(b'A')), vceqq_u8(v, vdupq_n_u8(b'a')));
        let is_c = vorrq_u8(vceqq_u8(v, vdupq_n_u8(b'C')), vceqq_u8(v, vdupq_n_u8(b'c')));
        let is_g = vorrq_u8(vceqq_u8(v, vdupq_n_u8(b'G')), vceqq_u8(v, vdupq_n_u8(b'g')));
        let is_t = vorrq_u8(vceqq_u8(v, vdupq_n_u8(b'T')), vceqq_u8(v, vdupq_n_u8(b't')));
        let valid = vorrq_u8(vorrq_u8(is_a, is_c), vorrq_u8(is_g, is_t));
        // C: 1, G: 2, T: 3, A: 0 -> (is_c & 1) | (is_g & 2) | (is_t & 3) since masks are 0 or 0xFF.
        let c_bits = vandq_u8(is_c, vdupq_n_u8(1));
        let g_bits = vandq_u8(is_g, vdupq_n_u8(2));
        let t_bits = vandq_u8(is_t, vdupq_n_u8(3));
        let codes = vorrq_u8(vorrq_u8(c_bits, g_bits), t_bits);
        // Where invalid (~valid has 0xFF lanes), force 0xFF.
        let full = vorrq_u8(codes, vmvnq_u8(valid));
        vst1q_u8(out.as_mut_ptr(), full);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn map_codes_avx2_block(chunk: &[u8; 32], out: &mut [u8; 32]) {
    // SAFETY: AVX2 checked at construction/dispatch; pointers are valid 32-byte arrays.
    unsafe {
        use std::arch::x86_64::*;
        let v = _mm256_loadu_si256(chunk.as_ptr() as *const __m256i);
        let a = _mm256_or_si256(
            _mm256_cmpeq_epi8(v, _mm256_set1_epi8(b'A' as i8)),
            _mm256_cmpeq_epi8(v, _mm256_set1_epi8(b'a' as i8)),
        );
        let c = _mm256_or_si256(
            _mm256_cmpeq_epi8(v, _mm256_set1_epi8(b'C' as i8)),
            _mm256_cmpeq_epi8(v, _mm256_set1_epi8(b'c' as i8)),
        );
        let g = _mm256_or_si256(
            _mm256_cmpeq_epi8(v, _mm256_set1_epi8(b'G' as i8)),
            _mm256_cmpeq_epi8(v, _mm256_set1_epi8(b'g' as i8)),
        );
        let t = _mm256_or_si256(
            _mm256_cmpeq_epi8(v, _mm256_set1_epi8(b'T' as i8)),
            _mm256_cmpeq_epi8(v, _mm256_set1_epi8(b't' as i8)),
        );
        let valid = _mm256_or_si256(_mm256_or_si256(a, c), _mm256_or_si256(g, t));
        let c_bits = _mm256_and_si256(c, _mm256_set1_epi8(1));
        let g_bits = _mm256_and_si256(g, _mm256_set1_epi8(2));
        let t_bits = _mm256_and_si256(t, _mm256_set1_epi8(3));
        let codes = _mm256_or_si256(_mm256_or_si256(c_bits, g_bits), t_bits);
        let full = _mm256_or_si256(codes, _mm256_andnot_si256(valid, _mm256_set1_epi8(-1)));
        _mm256_storeu_si256(out.as_mut_ptr() as *mut __m256i, full);
    }
}

/// Reusable SIMD/rolling k-mer encoder for `k` in `1..=32` with zero per-record heap allocation.
#[derive(Debug)]
pub struct SimdKmerEncoder {
    k: usize,
    canonical: bool,
    /// Window right-shift to isolate top `2*k` bits (`64 - 2*k`, `0` for `k = 32`).
    window_shift: u32,
    mask: u64,
    backend: SimdBackend,
    codes: Vec<u8>,
    packed_fwd: Vec<u8>,
    packed_rc: Vec<u8>,
}

impl SimdKmerEncoder {
    /// Build encoder for `k` in `1..=32`; uses runtime-detected default SIMD backend.
    pub fn new(k: usize, canonical: bool) -> Result<Self, KmerError> {
        Self::with_backend(k, canonical, SimdBackend::current())
    }

    /// Build encoder with an explicit backend (must be supported by current CPU).
    pub fn with_backend(
        k: usize,
        canonical: bool,
        backend: SimdBackend,
    ) -> Result<Self, KmerError> {
        if !(1..=MAX_KMER_SIZE_IN_U64).contains(&k) {
            return Err(KmerError::InvalidKmerSize(k as u32));
        }
        match backend {
            SimdBackend::Neon if !cfg!(target_arch = "aarch64") => {
                return Err(KmerError::InvalidKmerSize(k as u32));
            }
            SimdBackend::Avx2 => {
                #[cfg(target_arch = "x86_64")]
                if !is_x86_feature_detected!("avx2") {
                    return Err(KmerError::InvalidKmerSize(k as u32));
                }
                #[cfg(not(target_arch = "x86_64"))]
                return Err(KmerError::InvalidKmerSize(k as u32));
            }
            SimdBackend::Sse2 => {
                #[cfg(target_arch = "x86_64")]
                if !is_x86_feature_detected!("sse2") {
                    return Err(KmerError::InvalidKmerSize(k as u32));
                }
                #[cfg(not(target_arch = "x86_64"))]
                return Err(KmerError::InvalidKmerSize(k as u32));
            }
            _ => {}
        }
        let mask = if k == MAX_KMER_SIZE_IN_U64 {
            u64::MAX
        } else {
            (1u64 << (2 * k)) - 1
        };
        Ok(Self {
            k,
            canonical,
            window_shift: 64 - (2 * k) as u32,
            mask,
            backend,
            codes: Vec::new(),
            packed_fwd: Vec::new(),
            packed_rc: Vec::new(),
        })
    }

    /// Active backend for this encoder.
    pub fn backend(&self) -> SimdBackend {
        self.backend
    }

    /// K-mer length.
    pub fn k(&self) -> usize {
        self.k
    }

    /// Canonical mode flag.
    pub fn canonical_mode(&self) -> bool {
        self.canonical
    }

    /// Fill `self.codes` using the selected backend (SIMD vector mapping + scalar tail).
    fn map_all_codes(&mut self, seq: &[u8]) {
        self.codes.resize(seq.len(), 0xFF);
        match self.backend {
            SimdBackend::Scalar => map_codes_scalar(seq, &mut self.codes),
            SimdBackend::Neon => {
                #[cfg(target_arch = "aarch64")]
                {
                    let mut i = 0usize;
                    while i + 16 <= seq.len() {
                        let mut block = [0u8; 16];
                        let mut out = [0u8; 16];
                        block.copy_from_slice(&seq[i..i + 16]);
                        // SAFETY: backend is Neon on aarch64 (baseline feature).
                        unsafe { map_codes_neon_block(&block, &mut out) };
                        self.codes[i..i + 16].copy_from_slice(&out);
                        i += 16;
                    }
                    if i < seq.len() {
                        map_codes_scalar(&seq[i..], &mut self.codes[i..]);
                    }
                }
            }
            SimdBackend::Avx2 => {
                #[cfg(target_arch = "x86_64")]
                {
                    let mut i = 0usize;
                    while i + 32 <= seq.len() {
                        let mut block = [0u8; 32];
                        let mut out = [0u8; 32];
                        block.copy_from_slice(&seq[i..i + 32]);
                        // SAFETY: Avx2 backend validated via is_x86_feature_detected at construction.
                        unsafe { map_codes_avx2_block(&block, &mut out) };
                        self.codes[i..i + 32].copy_from_slice(&out);
                        i += 32;
                    }
                    while i + 16 <= seq.len() {
                        #[cfg(target_arch = "x86_64")]
                        {
                            if is_x86_feature_detected!("sse2") {
                                let mut b16 = [0u8; 16];
                                let mut o16 = [0u8; 16];
                                b16.copy_from_slice(&seq[i..i + 16]);
                                // SAFETY: sse2 feature detected in branch above.
                                unsafe { map_codes_sse2_impl(&b16, &mut o16) };
                                self.codes[i..i + 16].copy_from_slice(&o16);
                            } else {
                                map_codes_scalar(&seq[i..i + 16], &mut self.codes[i..i + 16]);
                            }
                        }
                        i += 16;
                    }
                    if i < seq.len() {
                        map_codes_scalar(&seq[i..], &mut self.codes[i..]);
                    }
                }
            }
            SimdBackend::Sse2 => {
                #[cfg(target_arch = "x86_64")]
                {
                    let mut i = 0usize;
                    while i + 16 <= seq.len() {
                        let mut b16 = [0u8; 16];
                        let mut o16 = [0u8; 16];
                        b16.copy_from_slice(&seq[i..i + 16]);
                        // SAFETY: Sse2 backend validated via is_x86_feature_detected at construction.
                        unsafe { map_codes_sse2_impl(&b16, &mut o16) };
                        self.codes[i..i + 16].copy_from_slice(&o16);
                        i += 16;
                    }
                    if i < seq.len() {
                        map_codes_scalar(&seq[i..], &mut self.codes[i..]);
                    }
                }
            }
        }
    }

    /// Pack valid bases from `self.codes[0..len]` into `packed_fwd` (`& 3` per code).
    fn pack_forward(&mut self, len: usize) {
        let n_bytes = len.div_ceil(4);
        // Pad with 16 zero bytes so any 8-byte big-endian load at base offset <= len is in-bounds.
        self.packed_fwd.resize(n_bytes + 16, 0);
        let codes = &self.codes;
        let mut i = 0usize;
        let mut out = 0usize;
        while i + 8 <= len {
            let w0 = u64::from_le_bytes(codes[i..i + 8].try_into().expect("8-byte slice"));
            let b0 = pack8_codes_be(w0).to_be_bytes();
            self.packed_fwd[out] = b0[0];
            self.packed_fwd[out + 1] = b0[1];
            i += 8;
            out += 2;
        }
        while i < len {
            let mut byte = 0u8;
            for m in 0..4 {
                let c = if i + m < len { codes[i + m] & 3 } else { 0 };
                byte |= c << (6 - 2 * m);
            }
            self.packed_fwd[out] = byte;
            out += 1;
            i += 4;
        }
        self.packed_fwd[n_bytes..n_bytes + 16].fill(0);
    }

    /// Build `packed_rc` directly at exact base positions from `codes` (handles non-multiple-of-4 `L`).
    fn pack_reverse_complement(&mut self, len: usize) {
        let n_bytes = len.div_ceil(4);
        self.packed_rc.resize(n_bytes + 16, 0);
        let codes = &self.codes;
        for (dst, slot) in self.packed_rc.iter_mut().enumerate().take(n_bytes) {
            let mut byte = 0u8;
            for m in 0..4 {
                let stream_pos = dst * 4 + m;
                let c = if stream_pos < len {
                    complement2(codes[len - 1 - stream_pos] & 3)
                } else {
                    0
                };
                byte |= c << (6 - 2 * m);
            }
            *slot = byte;
        }
        self.packed_rc[n_bytes..n_bytes + 16].fill(0);
    }

    #[inline(always)]
    fn extract_fwd(packed: &[u8], base_start: usize, window_shift: u32) -> u64 {
        let byte_off = base_start >> 2;
        let bit_off = (base_start & 3) as u32 * 2;
        // Load 8 bytes + top bits of 9th byte to cover a 64-bit window starting at bit_off.
        // `packed` is padded with >=16 trailing zero bytes so `byte_off + 9` is in bounds.
        let w = u64::from_be_bytes(
            packed[byte_off..byte_off + 8]
                .try_into()
                .expect("padded 8-byte window load"),
        );
        let aligned = (w << bit_off) | ((packed[byte_off + 8] as u64) >> (8 - bit_off));
        aligned >> window_shift
    }

    /// Encode all valid windows of `seq` into `out` (appended, `u64` keys) and return skipped windows.
    ///
    /// `k` must be `<= 32` (guaranteed by constructor). Skip semantics match `RollingEncoder`:
    /// `skipped = (seq.len() - k + 1).saturating_sub(emitted)` when `seq.len() >= k`, else `0`.
    pub fn encode_into(&mut self, seq: &[u8], out: &mut Vec<u64>) -> u64 {
        let k = self.k;
        if seq.len() < k {
            return 0;
        }
        self.map_all_codes(seq);
        self.pack_forward(seq.len());
        if self.canonical {
            self.pack_reverse_complement(seq.len());
        }

        let canonical = self.canonical;
        let wshift = self.window_shift;
        let mask = self.mask;
        let len = seq.len();
        let codes = &self.codes;
        let pf = &self.packed_fwd;
        let prc = &self.packed_rc;

        let mut emitted: u64 = 0;
        let mut i = 0usize;
        while i < len {
            while i < len && codes[i] > 3 {
                i += 1;
            }
            if i >= len {
                break;
            }
            let run_start = i;
            while i < len && codes[i] <= 3 {
                i += 1;
            }
            let run_end = i;
            if run_end - run_start < k {
                continue;
            }
            let last_start = run_end - k;
            let mut s = run_start;
            if canonical {
                while s <= last_start {
                    let fwd = Self::extract_fwd(pf, s, wshift) & mask;
                    let rc_start = len - k - s;
                    let rev = Self::extract_fwd(prc, rc_start, wshift) & mask;
                    out.push(fwd.min(rev));
                    emitted += 1;
                    s += 1;
                }
            } else {
                while s <= last_start {
                    out.push(Self::extract_fwd(pf, s, wshift) & mask);
                    emitted += 1;
                    s += 1;
                }
            }
        }

        let total_windows = (len - k + 1) as u64;
        total_windows - emitted
    }

    /// Streaming emit form (no per-window Vec output; for sequential / hash-map accumulation).
    pub fn try_for_each<E, F>(&mut self, seq: &[u8], mut emit: F) -> Result<u64, E>
    where
        F: FnMut(u64) -> Result<(), E>,
    {
        let k = self.k;
        if seq.len() < k {
            return Ok(0);
        }
        self.map_all_codes(seq);
        self.pack_forward(seq.len());
        if self.canonical {
            self.pack_reverse_complement(seq.len());
        }
        let canonical = self.canonical;
        let wshift = self.window_shift;
        let mask = self.mask;
        let len = seq.len();
        let codes = &self.codes;
        let pf = &self.packed_fwd;
        let prc = &self.packed_rc;

        let mut emitted: u64 = 0;
        let mut i = 0usize;
        while i < len {
            while i < len && codes[i] > 3 {
                i += 1;
            }
            if i >= len {
                break;
            }
            let run_start = i;
            while i < len && codes[i] <= 3 {
                i += 1;
            }
            let run_end = i;
            if run_end - run_start < k {
                continue;
            }
            let last_start = run_end - k;
            for s in run_start..=last_start {
                let fwd = Self::extract_fwd(pf, s, wshift) & mask;
                let key = if canonical {
                    let rev = Self::extract_fwd(prc, len - k - s, wshift) & mask;
                    fwd.min(rev)
                } else {
                    fwd
                };
                emit(key)?;
                emitted += 1;
            }
        }
        Ok(((len - k + 1) as u64) - emitted)
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
fn map_codes_sse2_impl(chunk: &[u8; 16], out: &mut [u8; 16]) {
    // SAFETY: SSE2 feature enabled on this function; slice lengths are fixed at 16.
    unsafe {
        use std::arch::x86_64::*;
        let v = _mm_loadu_si128(chunk.as_ptr() as *const __m128i);
        let a = _mm_or_si128(
            _mm_cmpeq_epi8(v, _mm_set1_epi8(b'A' as i8)),
            _mm_cmpeq_epi8(v, _mm_set1_epi8(b'a' as i8)),
        );
        let c = _mm_or_si128(
            _mm_cmpeq_epi8(v, _mm_set1_epi8(b'C' as i8)),
            _mm_cmpeq_epi8(v, _mm_set1_epi8(b'c' as i8)),
        );
        let g = _mm_or_si128(
            _mm_cmpeq_epi8(v, _mm_set1_epi8(b'G' as i8)),
            _mm_cmpeq_epi8(v, _mm_set1_epi8(b'g' as i8)),
        );
        let t = _mm_or_si128(
            _mm_cmpeq_epi8(v, _mm_set1_epi8(b'T' as i8)),
            _mm_cmpeq_epi8(v, _mm_set1_epi8(b't' as i8)),
        );
        let valid = _mm_or_si128(_mm_or_si128(a, c), _mm_or_si128(g, t));
        let c_bits = _mm_and_si128(c, _mm_set1_epi8(1));
        let g_bits = _mm_and_si128(g, _mm_set1_epi8(2));
        let t_bits = _mm_and_si128(t, _mm_set1_epi8(3));
        let codes = _mm_or_si128(_mm_or_si128(c_bits, g_bits), t_bits);
        let full = _mm_or_si128(codes, _mm_andnot_si128(valid, _mm_set1_epi8(-1)));
        _mm_storeu_si128(out.as_mut_ptr() as *mut __m128i, full);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kmer::encoding::RollingEncoder;

    fn reference_encode(seq: &[u8], k: usize, canonical: bool) -> (Vec<u64>, u64) {
        let enc = RollingEncoder::new(k, canonical).unwrap();
        let mut v = Vec::new();
        let skipped = enc.for_each(seq, |val| v.push(val));
        (v, skipped)
    }

    #[test]
    fn pack8_exhaustive_4_pow_8_matches_encode_kmer_bytes() {
        // Exhaustively test all 4^8 = 65,536 8-base sequences via pack8_codes_be.
        for code in 0..(1u32 << 16) {
            let mut seq = [0u8; 8];
            let letters = *b"ACGT";
            let mut v = code;
            for b in &mut seq {
                *b = letters[(v & 3) as usize];
                v >>= 2;
            }
            let mut codes8 = 0u64;
            for (i, &b) in seq.iter().enumerate() {
                let c = match b {
                    b'A' => 0u64,
                    b'C' => 1,
                    b'G' => 2,
                    _ => 3,
                };
                codes8 |= c << (8 * i);
            }
            let packed = pack8_codes_be(codes8);
            // Extract first 4 bases from packed u16 high byte.
            let hi_byte = (packed >> 8) as u8;
            let lo_byte = (packed & 0xFF) as u8;
            assert_eq!(hi_byte, pack4_scalar(&seq[0..4]));
            assert_eq!(lo_byte, pack4_scalar(&seq[4..8]));
        }
    }

    fn pack4_scalar(s: &[u8]) -> u8 {
        let mut out = 0u8;
        for &b in s {
            let c = match b {
                b'A' => 0u8,
                b'C' => 1,
                b'G' => 2,
                _ => 3,
            };
            out = (out << 2) | c;
        }
        out
    }

    #[test]
    fn all_256_bytes_matrix_differential_against_rolling_encoder() {
        let ks = [1usize, 2, 3, 5, 7, 15, 16, 21, 31, 32];
        let base = b"ACGTNacgtACGTACGTNNacgtACGTACGTACGTNNACGT";
        #[allow(unused_mut)]
        let mut backends = vec![SimdBackend::Scalar, SimdBackend::detect_native()];
        #[cfg(target_arch = "x86_64")]
        {
            if is_x86_feature_detected!("avx2") {
                backends.push(SimdBackend::Avx2);
            }
            if is_x86_feature_detected!("sse2") {
                backends.push(SimdBackend::Sse2);
            }
        }
        for &backend in &backends {
            for k in ks {
                for canonical in [false, true] {
                    for byte in 0u16..=255u16 {
                        for pos in [0usize, 1, k - 1, k, k + 1, 20, 35] {
                            let mut seq = base.to_vec();
                            if pos >= seq.len() {
                                seq.resize(pos + 8, b'G');
                            }
                            seq[pos] = byte as u8;
                            let (want, want_skipped) = reference_encode(&seq, k, canonical);
                            let mut enc =
                                SimdKmerEncoder::with_backend(k, canonical, backend).unwrap();
                            let mut got = Vec::new();
                            let got_skipped = enc.encode_into(&seq, &mut got);
                            assert_eq!(
                                (got.as_slice(), got_skipped),
                                (want.as_slice(), want_skipped),
                                "mismatch backend={backend:?} k={k} canonical={canonical} byte={byte} pos={pos}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn random_sequences_lengths_and_runs_match_reference() {
        let alphabet = b"ACGTacgtNNNXx-\t\x80\xff";
        let mut s = 0x12345678u64;
        for trial in 0..3_000usize {
            s = s
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let len = (s % 220) as usize;
            let mut seq = Vec::with_capacity(len);
            for _ in 0..len {
                s ^= s << 13;
                s ^= s >> 7;
                s ^= s << 17;
                seq.push(alphabet[(s as usize) % alphabet.len()]);
            }
            let k = (trial % 32) + 1;
            for canonical in [false, true] {
                let (want, ws) = reference_encode(&seq, k, canonical);
                let mut e_scalar =
                    SimdKmerEncoder::with_backend(k, canonical, SimdBackend::Scalar).unwrap();
                let mut e_native =
                    SimdKmerEncoder::with_backend(k, canonical, SimdBackend::detect_native())
                        .unwrap();
                let mut v1 = Vec::new();
                let mut v2 = Vec::new();
                let sk1 = e_scalar.encode_into(&seq, &mut v1);
                let sk2 = e_native.try_for_each(&seq, |v| {
                    v2.push(v);
                    Ok::<(), ()>(())
                });
                assert_eq!((v1.as_slice(), sk1), (want.as_slice(), ws));
                assert_eq!(sk2.unwrap(), ws);
                assert_eq!(v2, want);
            }
        }
    }
}
