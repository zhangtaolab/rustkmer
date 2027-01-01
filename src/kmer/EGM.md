# kmer — K-mer Representation & Operations

## Overview

K-mer encoding, decoding, canonicalization, and window extraction for genomic
sequences with `k` in `1..=64`. Bases are 2-bit packed (`A=00, C=01, G=10,
T=11`), right-aligned in the low `2*k` bits of a `u64` (legacy path, `k <= 32`)
or `u128` (`k <= 64`). The canonical form is the numeric minimum of the forward
encoding and its reverse complement. This package owns the ONE shared skip-N
window extractor (`for_each_window`) consumed by every counting surface
(`src/count`, PyO3 bindings), a runtime-dispatched SIMD encoder for `k <= 32`,
and a u128 encoding validation harness. Python bindings use u128-only encoding;
u64 functions remain for CLI backward compatibility.

## Interface

- `Kmer` value type (`value: u128`, `k_size: u8`): `new`, `value`, `k_size`,
  `fits_in_u64` (`k <= 32`), `as_u64` — [src/kmer/mod.rs:Kmer]
- Crate re-exports: `canonical_kmer`, `encode_kmer`, `encode_kmer_u64`,
  `encode_kmer_u128`, `decode_kmer`, `decode_kmer_u64`, `decode_kmer_u128` —
  [src/kmer/mod.rs]
- Encoding limits: `MAX_KMER_SIZE_IN_U64 = 32`, `MAX_KMER_SIZE_IN_U128 = 64` —
  [src/kmer/encoding.rs:MAX_KMER_SIZE_IN_U64]
- u64 codec: `encode_kmer`, `encode_kmer_bytes`, `decode_kmer`,
  `reverse_complement`, `validate_sequence`, `has_ambiguous_bases` —
  [src/kmer/encoding.rs:encode_kmer_bytes]
- u128 codec: `encode_kmer_u128`, `encode_kmer_bytes_u128`, `decode_kmer_u128`,
  `encode_kmer_auto` (returns `(u128, k, is_u128)`), `reverse_complement_u128`,
  bit-parallel `reverse_complement_u64` —
  [src/kmer/encoding.rs:encode_kmer_bytes_u128]
- `RollingEncoder` (PAR-03, `k` in `1..=32`): `new(k, canonical)`, `k`,
  `canonical_mode`, `mask`, `for_each`, `try_for_each` — O(1) per window,
  stateless across calls — [src/kmer/encoding.rs:RollingEncoder]
- `RollingKmerEncoder` (`k` in `1..=64`, stateful): `new`, `reset`,
  `push(byte, canonical) -> Option<u128>` —
  [src/kmer/encoding.rs:RollingKmerEncoder]
- Canonical helpers: `canonical_kmer`, `is_canonical`, `get_both_orientations`,
  `canonical_kmer_u128`, `is_canonical_u128`; re-exports `RollingEncoder` —
  [src/kmer/canonical.rs:canonical_kmer_u128]
- Shared window extractor: `for_each_window(seq, k, canonical, emit)` returning
  `WindowSummary { emitted, skipped }`; errors `WindowError::InvalidK` /
  `WindowError::Emit` — [src/kmer/extract.rs:for_each_window]
- Sequence operations: `extract_kmers`, `extract_kmers_filter_ambiguous`,
  `filter_sequence`, `count_extractable_kmers`, `analyze_sequence_quality`,
  `reverse_complement_bits`, `reverse_complement` (string), `canonical_kmer` —
  [src/kmer/operations.rs:extract_kmers]
- SIMD: `SimdBackend { Scalar, Neon, Avx2, Sse2 }` with `detect_native`,
  `current`, `parse_override`; `pack8_codes_be`, `map_codes_scalar`;
  `SimdKmerEncoder` with `new`, `with_backend`, `backend`, `k`,
  `canonical_mode`, `encode_into`, `try_for_each` —
  [src/kmer/simd_encode.rs:SimdKmerEncoder]
- Validation: `MAX_KMER_SIZE = 64`, `validate_u128_encoding_all_lengths`,
  `validate_kmer_length`, `ValidationResult`, `ValidationReport` (`generate`,
  `print_summary`), `ValidationSummary` —
  [src/kmer/validation.rs:ValidationReport]

## Invariants

- Base codes are fixed: `A=0, C=1, G=2, T=3`; encoders accept uppercase and
  lowercase ACGT and reject any other byte with `KmerError::InvalidCharacter` —
  [src/kmer/encoding.rs:encode_kmer_bytes]
- Encoded values occupy the low `2*k` bits (MSB-first within them); every
  `RollingEncoder` window equals the low `2*k` bits of
  `encode_kmer_bytes_u128` over that window (or its canonical minimum) —
  [src/kmer/encoding.rs:RollingEncoder]
- `k` validation: u64 encoders reject `len > 32`; `encode_kmer_bytes_u128`
  rejects empty or `len > 64`; `for_each_window` rejects `k` outside `1..=64`
  with `WindowError::InvalidK`; `RollingEncoder::new` rejects `k = 0` or
  `k > 32` — [src/kmer/extract.rs:for_each_window]
- Canonical = `min(forward, reverse_complement)` numerically, for both u64 and
  u128 paths — [src/kmer/canonical.rs:canonical_kmer]
- Skip-N semantics: any window containing a non-ACGT byte is skipped and
  counted, never emitted; every call starts from fresh state so no window spans
  a record boundary; `emitted + skipped == len - k + 1` when `len >= k`, else
  both zero — [src/kmer/extract.rs:WindowSummary]
- `RollingEncoder` resets forward value, reverse value, and valid-run length on
  every non-ACGT byte; the forward mask is exactly `2*k` bits, with `k = 32`
  using `u64::MAX` instead of overflowing `1 << 64` —
  [src/kmer/encoding.rs:RollingEncoder::new]
- `RollingKmerEncoder` carries state across `push` calls; callers MUST `reset`
  between records — [src/kmer/encoding.rs:RollingKmerEncoder::reset]
- `SimdKmerEncoder` is restricted to `k` in `1..=32`; unsupported backends are
  rejected at construction; emitted bit order and skip counts match
  `RollingEncoder` (`skipped = (len - k + 1) - emitted`) —
  [src/kmer/simd_encode.rs:SimdKmerEncoder::with_backend]
- `reverse_complement_bits` errors for `k > 32`; `reverse_complement_u64`
  returns 0 outside `1..=32` — [src/kmer/operations.rs:reverse_complement_bits]
- `extract_kmers` errors on `k = 0` or sequence shorter than `k`, and returns
  an empty `Vec` when the whole sequence contains ambiguous bases —
  [src/kmer/operations.rs:extract_kmers]
- `for_each_window` routes `k <= 32` through `RollingEncoder` and `k` in
  `33..=64` through the per-window `encode_kmer_bytes_u128` reference path;
  emission stops at the first sink error — [src/kmer/extract.rs:for_each_window]

## Side Effects

- `SimdBackend::current` reads the `RUSTKMER_SIMD` environment variable
  (`auto`/`scalar`/`neon`/`avx2`/`sse2`) once and caches the result in a
  `LazyLock`; unsupported overrides fall back to the native backend —
  [src/kmer/simd_encode.rs:SimdBackend::current]
- SIMD mapping kernels execute `unsafe` `target_feature` intrinsics (NEON /
  AVX2 / SSE2) gated by compile-target and runtime feature detection —
  [src/kmer/simd_encode.rs:map_codes_neon_block]
- `extract_kmers` emits `log::warn!` records for individually skipped invalid
  k-mers — [src/kmer/operations.rs:extract_kmers]
- `ValidationReport::print_summary` emits `log::info!` records —
  [src/kmer/validation.rs:ValidationReport::print_summary]
- No disk, network, or lock access: all codecs and extractors are pure
  functions over caller-owned buffers.

## Verification

- Run: `cargo test --offline --locked`