//! Pure-Rust SHA-256 with runtime-dispatched ARMv8 SHA-2 hardware instructions.
//!
//! `sha2` 0.10 without its `asm` feature falls back to scalar software compression on
//! `aarch64` (~480 MB/s). On hosts advertising `sha2` this module uses the standard ARMv8
//! `SHA256H`/`SHA256H2`/`SHA256SU0`/`SHA256SU1` instructions via inline `asm!` (zero C code,
//! zero new dependencies). On hosts without `sha2` (or non-aarch64 targets) it delegates to
//! `sha2::Sha256`. Digests are bit-identical to FIPS 180-2 / `sha2::Sha256`.

use sha2::{Digest, Sha256};

#[cfg(target_arch = "aarch64")]
const H_INIT: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];

#[cfg(target_arch = "aarch64")]
const K32: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "sha2")]
unsafe fn compress_hw(state: &mut [u32; 8], blocks: &[[u8; 64]]) {
    use core::arch::aarch64::*;
    use core::arch::asm;

    #[inline(always)]
    unsafe fn sha256h(mut vd: uint32x4_t, vn: uint32x4_t, vm: uint32x4_t) -> uint32x4_t {
        asm!(
            "SHA256H {:q}, {:q}, {:v}.4S",
            inout(vreg) vd, in(vreg) vn, in(vreg) vm,
            options(pure, nomem, nostack, preserves_flags)
        );
        vd
    }

    #[inline(always)]
    unsafe fn sha256h2(mut vd: uint32x4_t, vn: uint32x4_t, vm: uint32x4_t) -> uint32x4_t {
        asm!(
            "SHA256H2 {:q}, {:q}, {:v}.4S",
            inout(vreg) vd, in(vreg) vn, in(vreg) vm,
            options(pure, nomem, nostack, preserves_flags)
        );
        vd
    }

    #[inline(always)]
    unsafe fn sha256su0(mut vd: uint32x4_t, vn: uint32x4_t) -> uint32x4_t {
        asm!(
            "SHA256SU0 {:v}.4S, {:v}.4S",
            inout(vreg) vd, in(vreg) vn,
            options(pure, nomem, nostack, preserves_flags)
        );
        vd
    }

    #[inline(always)]
    unsafe fn sha256su1(mut vd: uint32x4_t, vn: uint32x4_t, vm: uint32x4_t) -> uint32x4_t {
        asm!(
            "SHA256SU1 {:v}.4S, {:v}.4S, {:v}.4S",
            inout(vreg) vd, in(vreg) vn, in(vreg) vm,
            options(pure, nomem, nostack, preserves_flags)
        );
        vd
    }

    let mut abcd = vld1q_u32(state.as_ptr());
    let mut efgh = vld1q_u32(state.as_ptr().add(4));

    for block in blocks {
        let abcd_orig = abcd;
        let efgh_orig = efgh;

        let mut s0 = vreinterpretq_u32_u8(vrev32q_u8(vld1q_u8(block[0..16].as_ptr())));
        let mut s1 = vreinterpretq_u32_u8(vrev32q_u8(vld1q_u8(block[16..32].as_ptr())));
        let mut s2 = vreinterpretq_u32_u8(vrev32q_u8(vld1q_u8(block[32..48].as_ptr())));
        let mut s3 = vreinterpretq_u32_u8(vrev32q_u8(vld1q_u8(block[48..64].as_ptr())));

        let mut tmp = vaddq_u32(s0, vld1q_u32(K32.as_ptr()));
        let mut prev = abcd;
        abcd = sha256h(prev, efgh, tmp);
        efgh = sha256h2(efgh, prev, tmp);

        tmp = vaddq_u32(s1, vld1q_u32(K32.as_ptr().add(4)));
        prev = abcd;
        abcd = sha256h(prev, efgh, tmp);
        efgh = sha256h2(efgh, prev, tmp);

        tmp = vaddq_u32(s2, vld1q_u32(K32.as_ptr().add(8)));
        prev = abcd;
        abcd = sha256h(prev, efgh, tmp);
        efgh = sha256h2(efgh, prev, tmp);

        tmp = vaddq_u32(s3, vld1q_u32(K32.as_ptr().add(12)));
        prev = abcd;
        abcd = sha256h(prev, efgh, tmp);
        efgh = sha256h2(efgh, prev, tmp);

        for t in (16..64).step_by(16) {
            s0 = sha256su1(sha256su0(s0, s1), s2, s3);
            tmp = vaddq_u32(s0, vld1q_u32(K32.as_ptr().add(t)));
            prev = abcd;
            abcd = sha256h(prev, efgh, tmp);
            efgh = sha256h2(efgh, prev, tmp);

            s1 = sha256su1(sha256su0(s1, s2), s3, s0);
            tmp = vaddq_u32(s1, vld1q_u32(K32.as_ptr().add(t + 4)));
            prev = abcd;
            abcd = sha256h(prev, efgh, tmp);
            efgh = sha256h2(efgh, prev, tmp);

            s2 = sha256su1(sha256su0(s2, s3), s0, s1);
            tmp = vaddq_u32(s2, vld1q_u32(K32.as_ptr().add(t + 8)));
            prev = abcd;
            abcd = sha256h(prev, efgh, tmp);
            efgh = sha256h2(efgh, prev, tmp);

            s3 = sha256su1(sha256su0(s3, s0), s1, s2);
            tmp = vaddq_u32(s3, vld1q_u32(K32.as_ptr().add(t + 12)));
            prev = abcd;
            abcd = sha256h(prev, efgh, tmp);
            efgh = sha256h2(efgh, prev, tmp);
        }

        abcd = vaddq_u32(abcd, abcd_orig);
        efgh = vaddq_u32(efgh, efgh_orig);
    }

    vst1q_u32(state.as_mut_ptr(), abcd);
    vst1q_u32(state.as_mut_ptr().add(4), efgh);
}

enum Backend {
    #[cfg(target_arch = "aarch64")]
    Hw {
        state: [u32; 8],
        buf: [u8; 64],
        len: usize,
    },
    Soft(Sha256),
}

pub struct FastSha256 {
    backend: Backend,
    total_bytes: u64,
}

impl FastSha256 {
    pub fn new() -> Self {
        #[cfg(target_arch = "aarch64")]
        if std::arch::is_aarch64_feature_detected!("sha2") {
            return Self {
                backend: Backend::Hw {
                    state: H_INIT,
                    buf: [0u8; 64],
                    len: 0,
                },
                total_bytes: 0,
            };
        }
        Self {
            backend: Backend::Soft(Sha256::new()),
            total_bytes: 0,
        }
    }

    pub fn update(&mut self, data: &[u8]) {
        #[cfg(target_arch = "aarch64")]
        let mut data = data;
        self.total_bytes = self.total_bytes.saturating_add(data.len() as u64);
        match &mut self.backend {
            Backend::Soft(h) => h.update(data),
            #[cfg(target_arch = "aarch64")]
            Backend::Hw { state, buf, len } => {
                if *len > 0 {
                    let need = 64 - *len;
                    let take = need.min(data.len());
                    buf[*len..*len + take].copy_from_slice(&data[..take]);
                    *len += take;
                    data = &data[take..];
                    if *len == 64 {
                        let block = [*buf];
                        // SAFETY: constructed only when `sha2` feature was runtime-detected.
                        unsafe {
                            compress_hw(state, &block);
                        }
                        *len = 0;
                    }
                }
                let full = data.len() / 64;
                if full > 0 {
                    let blocks_slice = &data[..full * 64];
                    // SAFETY: same `sha2` feature guarantee; input is tightly packed 64-byte blocks.
                    unsafe {
                        let blocks = std::slice::from_raw_parts(
                            blocks_slice.as_ptr() as *const [u8; 64],
                            full,
                        );
                        compress_hw(state, blocks);
                    }
                    data = &data[full * 64..];
                }
                if !data.is_empty() {
                    buf[..data.len()].copy_from_slice(data);
                    *len = data.len();
                }
            }
        }
    }

    pub fn finalize(self) -> [u8; 32] {
        match self.backend {
            Backend::Soft(h) => h.finalize().into(),
            #[cfg(target_arch = "aarch64")]
            Backend::Hw {
                mut state,
                mut buf,
                len,
            } => {
                let bit_len = self.total_bytes.wrapping_mul(8);
                buf[len] = 0x80;
                let mut l = len + 1;
                if l > 56 {
                    for b in buf.iter_mut().skip(l) {
                        *b = 0;
                    }
                    // SAFETY: `Backend::Hw` is constructed only when `sha2` feature detected.
                    unsafe {
                        compress_hw(&mut state, &[buf]);
                    }
                    buf = [0u8; 64];
                    l = 0;
                }
                for b in buf.iter_mut().take(56).skip(l) {
                    *b = 0;
                }
                buf[56..64].copy_from_slice(&bit_len.to_be_bytes());
                // SAFETY: `Backend::Hw` is constructed only when `sha2` feature detected.
                unsafe {
                    compress_hw(&mut state, &[buf]);
                }
                let mut out = [0u8; 32];
                for (i, w) in state.iter().enumerate() {
                    out[i * 4..i * 4 + 4].copy_from_slice(&w.to_be_bytes());
                }
                out
            }
        }
    }
}

/// Drop-in faster replacement for `format_v3::sha256_and_size_of_files` returning identical
/// `(size, sha256)` records in the same canonical sort order.
pub fn sha256_and_size_of_files_fast(
    paths: &[std::path::PathBuf],
) -> crate::error::ProcessingResult<Vec<crate::database::format_v3::V3InputDigest>> {
    use rayon::prelude::*;
    let mut out: Vec<crate::database::format_v3::V3InputDigest> = paths
        .par_iter()
        .map(|p| {
            let mut f = std::fs::File::open(p).map_err(|e| {
                crate::error::ProcessingError::invalid_input(format!(
                    "Failed to open input for SHA-256 {}: {}",
                    p.display(),
                    e
                ))
            })?;
            use std::io::Read;
            let mut hasher = FastSha256::new();
            let mut total: u64 = 0;
            let mut buf = vec![0u8; 4 * 1024 * 1024];
            loop {
                let n = f.read(&mut buf).map_err(|e| {
                    crate::error::ProcessingError::invalid_input(format!(
                        "Failed to read input for SHA-256 {}: {}",
                        p.display(),
                        e
                    ))
                })?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
                total = total.checked_add(n as u64).ok_or_else(|| {
                    crate::error::ProcessingError::invalid_input("input file byte size overflow")
                })?;
            }
            Ok(crate::database::format_v3::V3InputDigest {
                size: total,
                sha256: hasher.finalize(),
            })
        })
        .collect::<crate::error::ProcessingResult<Vec<_>>>()?;
    out.sort_by(|a, b| a.sha256.cmp(&b.sha256).then(a.size.cmp(&b.size)));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_sha256_matches_sha2_crate_across_boundary_lengths() {
        let mut data = Vec::with_capacity(5 * 1024 * 1024 + 137);
        let mut s: u64 = 0x1234_5678_9abc_def0;
        for _ in 0..(5 * 1024 * 1024 + 137) {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1);
            data.push((s >> 33) as u8);
        }
        for &n in &[
            0usize,
            1,
            2,
            55,
            56,
            57,
            63,
            64,
            65,
            119,
            120,
            127,
            128,
            129,
            4095,
            4096,
            65537,
            1024 * 1024 + 3,
        ] {
            let mut h = FastSha256::new();
            for chunk in data[..n].chunks(977) {
                h.update(chunk);
            }
            let got = h.finalize();
            let expect: [u8; 32] = Sha256::digest(&data[..n]).into();
            assert_eq!(got, expect, "digest mismatch at length {n}");
        }
        let mut whole = FastSha256::new();
        whole.update(&data);
        assert_eq!(whole.finalize(), <[u8; 32]>::from(Sha256::digest(&data)));
    }
}
