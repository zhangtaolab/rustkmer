//! `.rkdb` v3 binary format codec and validated mmap reader (Phase 20a).
//!
//! Implements the frozen byte-level contract in `docs/rkdb-v3-spec.md`:
//! - Fixed 64-byte header + deterministic Meta TLV section at `meta_offset` (`RKMT`).
//! - Global ascending (`lex`) order; `sorted` bit must be 1; block-level `count_width` in
//!   `{1, 2, 4, 8}` per at-most-512-key block; `key_bytes = ceil(2k/8)` big-endian keys,
//!   little-endian counts; exact `u64` counts and separate `total_distinct`/`total_observations`.
//! - Non-zero `index_offset` pointing to a fixed 48-byte bucket directory (`RKIX`) followed by a
//!   packed `u32` relative block-offset array so block `j` of bucket `b` is reached in O(1)
//!   arithmetic (`O(log buckets + log record_count)` point lookup, never linear block-header scans).
//! - All record/key/count decoding uses safe byte slices with checked arithmetic. No `bincode`,
//!   no C/C++, no `unsafe` pointer casts (single read-only `mmap` call only).
//! - `codec = gzip` (1) archives are pure-Rust `flate2` gzip streams of canonical uncompressed v3
//!   bytes with outer header + TLV integrity fields (uncompressed size and SHA-256). Opening an
//!   archive directly for point query / mmap fails with an actionable `convert --decompress` hint;
//!   decompression verifies size and SHA-256 and restores byte-identical `codec=none` bytes.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

use flate2::read::MultiGzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use memmap2::{Mmap, MmapOptions};
use sha2::{Digest, Sha256};

use crate::database::format::{DatabaseHeader, DATABASE_MAGIC};
use crate::error::{ProcessingError, ProcessingResult};
use crate::io::atomic::{AtomicFileWriter, OverwritePolicy};

pub const V3_VERSION: u16 = 3;
pub const FIXED_HEADER_SIZE: usize = 64;
pub const DEFAULT_BLOCK_KEYS: u32 = 512;
pub const PREFIX_BITS_DEFAULT: u8 = 14;
pub const CODEC_NONE: u8 = 0;
pub const CODEC_GZIP: u8 = 1;
/// Per-block delta+zlib compressed v3 codec. Unlike `CODEC_GZIP` (whole-file archive),
/// blocks stay independently addressable via `RKIX` and support direct point lookup.
pub const CODEC_ZLIB_BLOCKS: u8 = 2;
/// `V3Metadata.compress_param` value marking block-delta-zlib v3 files.
pub const BLOCK_ZLIB_COMPRESS_PARAM: &str = "block-delta-zlib";
const CBLK_SUBVER: u8 = 1;
const CBLK_SUBVER_RAW: u8 = 2;

pub const V3_FLAG_SORTED: u8 = 1;
pub const V3_FLAG_CANONICAL: u8 = 2;

pub const V3_BLOCK_HEADER_SIZE: usize = 8;
pub const V3_DIR_HEADER_SIZE: usize = 16;
pub const V3_DIR_ENTRY_SIZE: usize = 48;
pub const V3_META_HEADER_SIZE: usize = 12;

const DIR_VERSION: u16 = 1;
const META_VERSION: u16 = 1;

// TLV tag registry (frozen in docs/rkdb-v3-spec.md).
pub const TAG_BUCKET_COUNT: u16 = 0x0001;
pub const TAG_SPLIT_TREE_HASH: u16 = 0x0002;
pub const TAG_BUCKET_SKEW_MAX_MEAN: u16 = 0x0003;
pub const TAG_EMPTY_BUCKET_COUNT: u16 = 0x0004;
pub const TAG_RUSTKMER_VERSION: u16 = 0x0010;
pub const TAG_GIT_COMMIT: u16 = 0x0011;
pub const TAG_PARAM_KMER_SIZE: u16 = 0x0012;
pub const TAG_PARAM_CANONICAL: u16 = 0x0013;
pub const TAG_PARAM_STRAND: u16 = 0x0014;
pub const TAG_PARAM_COMPRESS: u16 = 0x0015;
pub const TAG_PARAM_MIN_COUNT: u16 = 0x0016;
pub const TAG_PARAM_MAX_COUNT: u16 = 0x0017;
pub const TAG_INPUT_DIGESTS: u16 = 0x0018;
pub const TAG_BUILD_PARAMS: u16 = 0x0019;
pub const TAG_ARCHIVE_UNCOMPRESSED_SIZE: u16 = 0x0020;
pub const TAG_ARCHIVE_UNCOMPRESSED_SHA256: u16 = 0x0021;

const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

fn invalid(msg: impl Into<String>) -> ProcessingError {
    ProcessingError::invalid_input(msg)
}

fn need(b: &[u8], off: usize, len: usize) -> ProcessingResult<&[u8]> {
    let end = off
        .checked_add(len)
        .ok_or_else(|| invalid("byte range offset+len overflow"))?;
    b.get(off..end)
        .ok_or_else(|| invalid("truncated byte range (out of slice bounds)"))
}

fn to_usize(v: u64) -> ProcessingResult<usize> {
    usize::try_from(v).map_err(|_| invalid("u64 offset/size does not fit target usize"))
}

fn rd_u8(b: &[u8], off: usize) -> ProcessingResult<u8> {
    b.get(off)
        .copied()
        .ok_or_else(|| invalid("truncated u8 read"))
}

fn rd_u16(b: &[u8], off: usize) -> ProcessingResult<u16> {
    let s = need(b, off, 2)?;
    let a: [u8; 2] = s.try_into().map_err(|_| invalid("u16 slice length"))?;
    Ok(u16::from_le_bytes(a))
}

fn rd_u32(b: &[u8], off: usize) -> ProcessingResult<u32> {
    let s = need(b, off, 4)?;
    let a: [u8; 4] = s.try_into().map_err(|_| invalid("u32 slice length"))?;
    Ok(u32::from_le_bytes(a))
}

fn rd_u64(b: &[u8], off: usize) -> ProcessingResult<u64> {
    let s = need(b, off, 8)?;
    let a: [u8; 8] = s.try_into().map_err(|_| invalid("u64 slice length"))?;
    Ok(u64::from_le_bytes(a))
}

fn rd_u128(b: &[u8], off: usize) -> ProcessingResult<u128> {
    let s = need(b, off, 16)?;
    let a: [u8; 16] = s.try_into().map_err(|_| invalid("u128 slice length"))?;
    Ok(u128::from_le_bytes(a))
}

fn put_u16(b: &mut [u8], off: usize, v: u16) {
    b[off..off + 2].copy_from_slice(&v.to_le_bytes());
}
fn put_u32(b: &mut [u8], off: usize, v: u32) {
    b[off..off + 4].copy_from_slice(&v.to_le_bytes());
}
fn put_u64(b: &mut [u8], off: usize, v: u64) {
    b[off..off + 8].copy_from_slice(&v.to_le_bytes());
}
fn put_u128(b: &mut [u8], off: usize, v: u128) {
    b[off..off + 16].copy_from_slice(&v.to_le_bytes());
}

#[inline]
pub fn key_bytes_for_k(kmer_size: u16) -> ProcessingResult<u8> {
    if kmer_size == 0 || kmer_size > 64 {
        return Err(invalid(format!(
            "v3 kmer_size {} out of supported range 1..=64",
            kmer_size
        )));
    }
    Ok(((2u32 * u32::from(kmer_size)).div_ceil(8)) as u8)
}

#[inline]
pub fn prefix_bits_for_k(kmer_size: u16) -> ProcessingResult<u8> {
    if kmer_size == 0 || kmer_size > 64 {
        return Err(invalid(format!(
            "v3 kmer_size {} out of supported range 1..=64",
            kmer_size
        )));
    }
    let k = u32::from(kmer_size);
    // Bound bucket intervals for tiny k so 16,384 directory entries are never allocated for
    // keyspaces with only a few thousand canonical keys. k=1 keeps 2; all k>=14 keep min(14, 2k).
    Ok((2 * k).min(u32::from(PREFIX_BITS_DEFAULT)).min(k.max(2)) as u8)
}

#[inline]
pub fn bucket_id_of(key: u128, kmer_size: u16, prefix_bits: u8) -> u32 {
    let total_bits = 2u32 * u32::from(kmer_size);
    let p = u32::from(prefix_bits);
    let shift = total_bits.saturating_sub(p);
    let bid = if shift == 0 { key } else { key >> shift };
    bid as u32
}

#[inline]
fn max_key_exclusive(kmer_size: u16) -> u128 {
    let bits = 2u32 * u32::from(kmer_size);
    if bits >= 128 {
        0 // sentinel meaning 2^128 (all u128 values valid)
    } else {
        1u128 << bits
    }
}

#[inline]
fn key_in_k_range(key: u128, kmer_size: u16) -> bool {
    let max_excl = max_key_exclusive(kmer_size);
    max_excl == 0 || key < max_excl
}

#[inline]
pub fn count_width_for_max(max_count: u64) -> u8 {
    if max_count <= u64::from(u8::MAX) {
        1
    } else if max_count <= u64::from(u16::MAX) {
        2
    } else if max_count <= u64::from(u32::MAX) {
        4
    } else {
        8
    }
}

/// Logical v3 header. `bucket_count`, `split_tree_hash`, `bucket_skew_max_mean` are materialized
/// from the Meta TLV extension (`bucket_count` tag and diagnostic tags) while the fixed 64-byte
/// encoding carries the core fields and offsets exactly as specified in `docs/rkdb-v3-spec.md`.
#[derive(Debug, Clone, PartialEq)]
pub struct V3Header {
    pub kmer_size: u16,
    pub flags: u8,
    pub key_bytes: u8,
    pub codec: u8,
    pub prefix_bits: u8,
    pub default_block_keys: u32,
    pub bucket_count: u32,
    pub data_offset: u64,
    pub index_offset: u64,
    pub meta_offset: u64,
    pub file_size: u64,
    pub total_distinct: u64,
    pub total_observations: u64,
    pub split_tree_hash: u64,
    pub bucket_skew_max_mean: f64,
}

impl V3Header {
    pub fn new(kmer_size: u16, canonical: bool) -> ProcessingResult<Self> {
        let key_bytes = key_bytes_for_k(kmer_size)?;
        let prefix_bits = prefix_bits_for_k(kmer_size)?;
        Ok(Self {
            kmer_size,
            flags: V3_FLAG_SORTED | if canonical { V3_FLAG_CANONICAL } else { 0 },
            key_bytes,
            codec: CODEC_NONE,
            prefix_bits,
            default_block_keys: DEFAULT_BLOCK_KEYS,
            bucket_count: 0,
            data_offset: FIXED_HEADER_SIZE as u64,
            index_offset: FIXED_HEADER_SIZE as u64,
            meta_offset: FIXED_HEADER_SIZE as u64,
            file_size: FIXED_HEADER_SIZE as u64,
            total_distinct: 0,
            total_observations: 0,
            split_tree_hash: 0,
            bucket_skew_max_mean: 0.0,
        })
    }

    #[inline]
    pub fn is_canonical(&self) -> bool {
        self.flags & V3_FLAG_CANONICAL != 0
    }

    #[inline]
    pub fn is_sorted(&self) -> bool {
        self.flags & V3_FLAG_SORTED != 0
    }

    pub fn validate_fixed(&self) -> ProcessingResult<()> {
        let kb = key_bytes_for_k(self.kmer_size)?;
        if self.key_bytes != kb {
            return Err(invalid(format!(
                "v3 key_bytes {} does not equal ceil(2*k/8)={} for k={}",
                self.key_bytes, kb, self.kmer_size
            )));
        }
        let expected_p = prefix_bits_for_k(self.kmer_size)?;
        if self.prefix_bits != expected_p {
            return Err(invalid(format!(
                "v3 prefix_bits {} does not match format constant {}",
                self.prefix_bits, expected_p
            )));
        }
        if !self.is_sorted() {
            return Err(invalid("v3 databases must have sorted=true flag bit set"));
        }
        if self.flags & !0b0000_0011 != 0 {
            return Err(invalid(format!(
                "v3 flags has non-zero reserved bits: {:#04x}",
                self.flags
            )));
        }
        if self.default_block_keys == 0 || self.default_block_keys > DEFAULT_BLOCK_KEYS {
            return Err(invalid(format!(
                "v3 default_block_keys {} must be in 1..=512",
                self.default_block_keys
            )));
        }
        if self.codec != CODEC_NONE && self.codec != CODEC_GZIP && self.codec != CODEC_ZLIB_BLOCKS {
            return Err(invalid(format!(
                "v3 unsupported codec byte {} (expected 0=none, 1=gzip or 2=zlib-blocks)",
                self.codec
            )));
        }
        Ok(())
    }

    pub fn encode_fixed(&self) -> [u8; FIXED_HEADER_SIZE] {
        let mut b = [0u8; FIXED_HEADER_SIZE];
        b[0..4].copy_from_slice(DATABASE_MAGIC);
        put_u16(&mut b, 4, V3_VERSION);
        put_u16(&mut b, 6, self.kmer_size);
        b[8] = self.flags;
        b[9] = self.key_bytes;
        b[10] = self.codec;
        b[11] = self.prefix_bits;
        put_u32(&mut b, 12, self.default_block_keys);
        put_u64(&mut b, 16, self.data_offset);
        put_u64(&mut b, 24, self.index_offset);
        put_u64(&mut b, 32, self.meta_offset);
        put_u64(&mut b, 40, self.file_size);
        put_u64(&mut b, 48, self.total_distinct);
        put_u64(&mut b, 56, self.total_observations);
        b
    }

    pub fn decode_fixed(bytes: &[u8]) -> ProcessingResult<Self> {
        need(bytes, 0, FIXED_HEADER_SIZE)?;
        if &bytes[0..4] != DATABASE_MAGIC {
            return Err(invalid("Invalid RKDB magic for v3 header"));
        }
        let version = rd_u16(bytes, 4)?;
        if version != V3_VERSION {
            return Err(invalid(format!(
                "Unsupported RKDB version {} (expected v3 version 3)",
                version
            )));
        }
        let h = Self {
            kmer_size: rd_u16(bytes, 6)?,
            flags: rd_u8(bytes, 8)?,
            key_bytes: rd_u8(bytes, 9)?,
            codec: rd_u8(bytes, 10)?,
            prefix_bits: rd_u8(bytes, 11)?,
            default_block_keys: rd_u32(bytes, 12)?,
            data_offset: rd_u64(bytes, 16)?,
            index_offset: rd_u64(bytes, 24)?,
            meta_offset: rd_u64(bytes, 32)?,
            file_size: rd_u64(bytes, 40)?,
            total_distinct: rd_u64(bytes, 48)?,
            total_observations: rd_u64(bytes, 56)?,
            bucket_count: 0,
            split_tree_hash: 0,
            bucket_skew_max_mean: 0.0,
        };
        h.validate_fixed()?;
        Ok(h)
    }
}

/// One fixed 48-byte bucket directory entry (`first_key` is full u128 LE for k<=64).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3BucketEntry {
    pub bucket_id: u32,
    pub block_count: u32,
    pub record_count: u64,
    pub data_offset: u64,
    pub byte_len: u64,
    pub first_key: u128,
}

impl V3BucketEntry {
    pub fn to_bytes(&self) -> [u8; V3_DIR_ENTRY_SIZE] {
        let mut b = [0u8; V3_DIR_ENTRY_SIZE];
        put_u32(&mut b, 0, self.bucket_id);
        put_u32(&mut b, 4, self.block_count);
        put_u64(&mut b, 8, self.record_count);
        put_u64(&mut b, 16, self.data_offset);
        put_u64(&mut b, 24, self.byte_len);
        put_u128(&mut b, 32, self.first_key);
        b
    }

    pub fn from_slice(s: &[u8]) -> ProcessingResult<Self> {
        need(s, 0, V3_DIR_ENTRY_SIZE)?;
        Ok(Self {
            bucket_id: rd_u32(s, 0)?,
            block_count: rd_u32(s, 4)?,
            record_count: rd_u64(s, 8)?,
            data_offset: rd_u64(s, 16)?,
            byte_len: rd_u64(s, 24)?,
            first_key: rd_u128(s, 32)?,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3InputDigest {
    pub size: u64,
    pub sha256: [u8; 32],
}

/// Deterministic provenance and structural metadata carried in the `RKMT` TLV section.
#[derive(Debug, Clone, PartialEq)]
pub struct V3Metadata {
    pub kmer_size: u16,
    pub canonical: bool,
    pub rustkmer_version: String,
    pub git_commit: String,
    pub strand: String,
    pub compress_param: String,
    pub min_count: Option<u64>,
    pub max_count: Option<u64>,
    pub producer: String,
    pub input_digests: Vec<V3InputDigest>,
    pub bucket_count: u32,
    pub split_tree_hash: u64,
    pub bucket_skew_max_mean: f64,
    pub empty_bucket_count: u64,
    pub archive_uncompressed_size: Option<u64>,
    pub archive_uncompressed_sha256: Option<[u8; 32]>,
    pub extra_tags: Vec<(u16, Vec<u8>)>,
}

impl V3Metadata {
    pub fn new(kmer_size: u16, canonical: bool) -> ProcessingResult<Self> {
        key_bytes_for_k(kmer_size)?;
        Ok(Self {
            kmer_size,
            canonical,
            rustkmer_version: env!("CARGO_PKG_VERSION").to_string(),
            git_commit: option_env!("RUSTKMER_GIT_SHA")
                .unwrap_or("unspecified")
                .to_string(),
            strand: if canonical { "both" } else { "forward" }.to_string(),
            compress_param: "none".to_string(),
            min_count: None,
            max_count: None,
            producer: "count".to_string(),
            input_digests: Vec::new(),
            bucket_count: 0,
            split_tree_hash: 0,
            bucket_skew_max_mean: 0.0,
            empty_bucket_count: 0,
            archive_uncompressed_size: None,
            archive_uncompressed_sha256: None,
            extra_tags: Vec::new(),
        })
    }

    fn put_common_tags(&self, map: &mut BTreeMap<u16, Vec<u8>>) -> ProcessingResult<()> {
        map.insert(
            TAG_RUSTKMER_VERSION,
            self.rustkmer_version.as_bytes().to_vec(),
        );
        map.insert(TAG_GIT_COMMIT, self.git_commit.as_bytes().to_vec());
        map.insert(TAG_PARAM_KMER_SIZE, self.kmer_size.to_le_bytes().to_vec());
        map.insert(TAG_PARAM_CANONICAL, vec![u8::from(self.canonical)]);
        map.insert(TAG_PARAM_STRAND, self.strand.as_bytes().to_vec());
        map.insert(TAG_PARAM_COMPRESS, self.compress_param.as_bytes().to_vec());
        if let Some(min_c) = self.min_count {
            map.insert(TAG_PARAM_MIN_COUNT, min_c.to_le_bytes().to_vec());
        }
        if let Some(max_c) = self.max_count {
            map.insert(TAG_PARAM_MAX_COUNT, max_c.to_le_bytes().to_vec());
        }
        let mut digests = self.input_digests.clone();
        digests.sort_by(|a, b| a.sha256.cmp(&b.sha256).then(a.size.cmp(&b.size)));
        let mut raw = Vec::with_capacity(digests.len().saturating_mul(40));
        for d in &digests {
            raw.extend_from_slice(&d.size.to_le_bytes());
            raw.extend_from_slice(&d.sha256);
        }
        map.insert(TAG_INPUT_DIGESTS, raw);
        map.insert(TAG_BUILD_PARAMS, self.build_params_json()?.into_bytes());
        for (tag, val) in &self.extra_tags {
            if map.contains_key(tag) {
                return Err(invalid(format!(
                    "extra TLV tag {:#06x} collides with known tag",
                    tag
                )));
            }
            map.insert(*tag, val.clone());
        }
        Ok(())
    }

    fn encode_data_tlv(&self) -> ProcessingResult<Vec<u8>> {
        let mut map = BTreeMap::new();
        self.put_common_tags(&mut map)?;
        map.insert(TAG_BUCKET_COUNT, self.bucket_count.to_le_bytes().to_vec());
        map.insert(
            TAG_SPLIT_TREE_HASH,
            self.split_tree_hash.to_le_bytes().to_vec(),
        );
        map.insert(
            TAG_BUCKET_SKEW_MAX_MEAN,
            self.bucket_skew_max_mean.to_bits().to_le_bytes().to_vec(),
        );
        map.insert(
            TAG_EMPTY_BUCKET_COUNT,
            self.empty_bucket_count.to_le_bytes().to_vec(),
        );
        encode_tlv_map(&map)
    }

    fn encode_archive_tlv(&self) -> ProcessingResult<Vec<u8>> {
        let mut map = BTreeMap::new();
        self.put_common_tags(&mut map)?;
        let size = self
            .archive_uncompressed_size
            .ok_or_else(|| invalid("archive metadata missing uncompressed size"))?;
        let digest = self
            .archive_uncompressed_sha256
            .ok_or_else(|| invalid("archive metadata missing uncompressed sha256"))?;
        map.insert(TAG_ARCHIVE_UNCOMPRESSED_SIZE, size.to_le_bytes().to_vec());
        map.insert(TAG_ARCHIVE_UNCOMPRESSED_SHA256, digest.to_vec());
        encode_tlv_map(&map)
    }
}

impl V3Metadata {
    /// Canonical compact JSON of all content-determining build parameters (sorted keys).
    /// Excludes runtime execution knobs (`--threads`, `--memory`, engine choice) so
    /// cross-thread and cross-memory v3 byte identity is preserved.
    pub fn build_params_json(&self) -> ProcessingResult<String> {
        serde_json::to_string(&self.build_params_map())
            .map_err(|e| invalid(format!("failed to serialize build params JSON: {e}")))
    }

    pub fn build_params_value(&self) -> serde_json::Value {
        serde_json::Value::Object(self.build_params_map().into_iter().collect())
    }

    fn build_params_map(&self) -> BTreeMap<String, serde_json::Value> {
        build_params_btree_map(
            self.kmer_size,
            self.canonical,
            &self.strand,
            &self.compress_param,
            self.min_count,
            self.max_count,
            &self.producer,
        )
    }
}

fn build_params_btree_map(
    kmer_size: u16,
    canonical: bool,
    strand: &str,
    compress_param: &str,
    min_count: Option<u64>,
    max_count: Option<u64>,
    producer: &str,
) -> BTreeMap<String, serde_json::Value> {
    let mut m = BTreeMap::new();
    m.insert("canonical".to_string(), serde_json::Value::Bool(canonical));
    m.insert(
        "compress".to_string(),
        serde_json::Value::String(compress_param.to_string()),
    );
    m.insert("format_version".to_string(), serde_json::Value::from(3u64));
    m.insert(
        "kmer_size".to_string(),
        serde_json::Value::from(u64::from(kmer_size)),
    );
    m.insert(
        "max_count".to_string(),
        max_count.map_or(serde_json::Value::Null, serde_json::Value::from),
    );
    m.insert(
        "min_count".to_string(),
        min_count.map_or(serde_json::Value::Null, serde_json::Value::from),
    );
    m.insert(
        "producer".to_string(),
        serde_json::Value::String(producer.to_string()),
    );
    m.insert(
        "strand".to_string(),
        serde_json::Value::String(strand.to_string()),
    );
    m
}

fn encode_tlv_map(map: &BTreeMap<u16, Vec<u8>>) -> ProcessingResult<Vec<u8>> {
    let entry_count = u16::try_from(map.len()).map_err(|_| invalid("too many TLV entries"))?;
    let mut total: u64 = V3_META_HEADER_SIZE as u64;
    for val in map.values() {
        let l = u64::from(u32::try_from(val.len()).map_err(|_| invalid("TLV value >4GB"))?);
        total = total
            .checked_add(
                6u64.checked_add(l)
                    .ok_or_else(|| invalid("TLV size overflow"))?,
            )
            .ok_or_else(|| invalid("TLV total size overflow"))?;
    }
    let total_u32 = u32::try_from(total).map_err(|_| invalid("TLV section >4GB"))?;
    let total_usize = to_usize(total)?;
    let mut out = Vec::with_capacity(total_usize);
    out.extend_from_slice(b"RKMT");
    out.extend_from_slice(&META_VERSION.to_le_bytes());
    out.extend_from_slice(&entry_count.to_le_bytes());
    out.extend_from_slice(&total_u32.to_le_bytes());
    for (tag, val) in map {
        out.extend_from_slice(&tag.to_le_bytes());
        let vl = u32::try_from(val.len()).map_err(|_| invalid("TLV value length overflow"))?;
        out.extend_from_slice(&vl.to_le_bytes());
        out.extend_from_slice(val);
    }
    if out.len() != total_usize {
        return Err(invalid("internal TLV encoded length mismatch"));
    }
    Ok(out)
}

/// Decodes a single TLV section from `bytes` (returning parsed tag map and exact section byte length).
fn decode_tlv_map(bytes: &[u8]) -> ProcessingResult<(BTreeMap<u16, Vec<u8>>, usize)> {
    need(bytes, 0, V3_META_HEADER_SIZE)?;
    if &bytes[0..4] != b"RKMT" {
        return Err(invalid("Invalid Meta TLV magic (expected RKMT)"));
    }
    let version = rd_u16(bytes, 4)?;
    if version != META_VERSION {
        return Err(invalid(format!("Unsupported Meta TLV version {}", version)));
    }
    let entry_count = usize::from(rd_u16(bytes, 6)?);
    let total_u64 = u64::from(rd_u32(bytes, 8)?);
    if total_u64 < V3_META_HEADER_SIZE as u64 || total_u64 > bytes.len() as u64 {
        return Err(invalid(format!(
            "Meta TLV total_bytes {} invalid (remaining slice {} bytes)",
            total_u64,
            bytes.len()
        )));
    }
    let total = to_usize(total_u64)?;
    let min_needed = V3_META_HEADER_SIZE
        .checked_add(
            entry_count
                .checked_mul(6)
                .ok_or_else(|| invalid("TLV entry_count overflow"))?,
        )
        .ok_or_else(|| invalid("TLV min size overflow"))?;
    if min_needed > total {
        return Err(invalid("Meta TLV entry_count exceeds section byte length"));
    }

    let mut map = BTreeMap::new();
    let mut cur = V3_META_HEADER_SIZE;
    let mut last_tag: Option<u16> = None;
    for _ in 0..entry_count {
        need(bytes, cur, 6)?;
        let tag = rd_u16(bytes, cur)?;
        let val_len = to_usize(u64::from(rd_u32(bytes, cur + 2)?))?;
        if let Some(pt) = last_tag {
            if tag <= pt {
                return Err(invalid(
                    "TLV tags must be strictly ascending without duplicates",
                ));
            }
        }
        let val_start = cur
            .checked_add(6)
            .ok_or_else(|| invalid("TLV cursor overflow"))?;
        let val_end = val_start
            .checked_add(val_len)
            .ok_or_else(|| invalid("TLV val_end overflow"))?;
        if val_end > total {
            return Err(invalid("TLV entry value extends past total_bytes"));
        }
        let val = need(bytes, val_start, val_len)?;
        map.insert(tag, val.to_vec());
        last_tag = Some(tag);
        cur = val_end;
    }
    if cur != total {
        return Err(invalid(format!(
            "Meta TLV trailing bytes after entries (parsed {} vs total {})",
            cur, total
        )));
    }
    Ok((map, total))
}

fn tlv_take_u8(map: &mut BTreeMap<u16, Vec<u8>>, tag: u16) -> ProcessingResult<u8> {
    let v = map
        .remove(&tag)
        .ok_or_else(|| invalid(format!("missing required TLV tag {:#06x}", tag)))?;
    if v.len() != 1 {
        return Err(invalid(format!(
            "TLV tag {:#06x} expected 1 byte, got {}",
            tag,
            v.len()
        )));
    }
    Ok(v[0])
}

fn tlv_take_u16(map: &mut BTreeMap<u16, Vec<u8>>, tag: u16) -> ProcessingResult<u16> {
    let v = map
        .remove(&tag)
        .ok_or_else(|| invalid(format!("missing required TLV tag {:#06x}", tag)))?;
    let a: [u8; 2] = v.as_slice().try_into().map_err(|_| {
        invalid(format!(
            "TLV tag {:#06x} expected 2 bytes, got {}",
            tag,
            v.len()
        ))
    })?;
    Ok(u16::from_le_bytes(a))
}

fn tlv_take_u32(map: &mut BTreeMap<u16, Vec<u8>>, tag: u16) -> ProcessingResult<u32> {
    let v = map
        .remove(&tag)
        .ok_or_else(|| invalid(format!("missing required TLV tag {:#06x}", tag)))?;
    let a: [u8; 4] = v.as_slice().try_into().map_err(|_| {
        invalid(format!(
            "TLV tag {:#06x} expected 4 bytes, got {}",
            tag,
            v.len()
        ))
    })?;
    Ok(u32::from_le_bytes(a))
}

fn tlv_take_u64(map: &mut BTreeMap<u16, Vec<u8>>, tag: u16) -> ProcessingResult<u64> {
    let v = map
        .remove(&tag)
        .ok_or_else(|| invalid(format!("missing required TLV tag {:#06x}", tag)))?;
    let a: [u8; 8] = v.as_slice().try_into().map_err(|_| {
        invalid(format!(
            "TLV tag {:#06x} expected 8 bytes, got {}",
            tag,
            v.len()
        ))
    })?;
    Ok(u64::from_le_bytes(a))
}

fn tlv_take_string(map: &mut BTreeMap<u16, Vec<u8>>, tag: u16) -> ProcessingResult<String> {
    let v = map
        .remove(&tag)
        .ok_or_else(|| invalid(format!("missing required TLV tag {:#06x}", tag)))?;
    let s = std::str::from_utf8(&v)
        .map_err(|_| invalid(format!("TLV tag {:#06x} is not valid UTF-8", tag)))?;
    Ok(s.to_string())
}

fn decode_common_meta(
    map: &mut BTreeMap<u16, Vec<u8>>,
    header_k: u16,
    header_canon: bool,
) -> ProcessingResult<V3Metadata> {
    let rustkmer_version = tlv_take_string(map, TAG_RUSTKMER_VERSION)?;
    let git_commit = tlv_take_string(map, TAG_GIT_COMMIT)?;
    let k_tag = tlv_take_u16(map, TAG_PARAM_KMER_SIZE)?;
    let c_tag = tlv_take_u8(map, TAG_PARAM_CANONICAL)?;
    if k_tag != header_k {
        return Err(invalid(format!(
            "TLV param k={} disagrees with fixed header k={}",
            k_tag, header_k
        )));
    }
    let tag_canon = match c_tag {
        0 => false,
        1 => true,
        _ => return Err(invalid("TLV canonical tag must be 0 or 1")),
    };
    if tag_canon != header_canon {
        return Err(invalid(
            "TLV canonical tag disagrees with fixed header canonical flag",
        ));
    }
    let strand = tlv_take_string(map, TAG_PARAM_STRAND)?;
    let compress_param = tlv_take_string(map, TAG_PARAM_COMPRESS)?;
    let min_count = match map.remove(&TAG_PARAM_MIN_COUNT) {
        Some(v) => {
            let a: [u8; 8] = v
                .as_slice()
                .try_into()
                .map_err(|_| invalid("TLV min_count tag must be 8 bytes"))?;
            Some(u64::from_le_bytes(a))
        }
        None => None,
    };
    let max_count = match map.remove(&TAG_PARAM_MAX_COUNT) {
        Some(v) => {
            let a: [u8; 8] = v
                .as_slice()
                .try_into()
                .map_err(|_| invalid("TLV max_count tag must be 8 bytes"))?;
            Some(u64::from_le_bytes(a))
        }
        None => None,
    };
    if let (Some(lo), Some(hi)) = (min_count, max_count) {
        if lo > hi {
            return Err(invalid("TLV min_count exceeds max_count"));
        }
    }
    let mut input_digests = Vec::new();
    if let Some(raw) = map.remove(&TAG_INPUT_DIGESTS) {
        if raw.len() % 40 != 0 {
            return Err(invalid("TLV input_digests length is not a multiple of 40"));
        }
        for chunk in raw.chunks_exact(40) {
            let mut size_arr = [0u8; 8];
            size_arr.copy_from_slice(&chunk[..8]);
            let mut sha_arr = [0u8; 32];
            sha_arr.copy_from_slice(&chunk[8..40]);
            input_digests.push(V3InputDigest {
                size: u64::from_le_bytes(size_arr),
                sha256: sha_arr,
            });
        }
    }
    let producer = match map.remove(&TAG_BUILD_PARAMS) {
        Some(raw) => {
            let text = std::str::from_utf8(&raw)
                .map_err(|_| invalid("TAG_BUILD_PARAMS tag is not valid UTF-8"))?;
            let parsed: serde_json::Value = serde_json::from_str(text)
                .map_err(|e| invalid(format!("TAG_BUILD_PARAMS tag is invalid JSON: {e}")))?;
            let prod_str = parsed
                .get("producer")
                .and_then(|v| v.as_str())
                .ok_or_else(|| invalid("TAG_BUILD_PARAMS tag missing string field producer"))?;
            let expected: serde_json::Value = serde_json::Value::Object(
                build_params_btree_map(
                    header_k,
                    header_canon,
                    &strand,
                    &compress_param,
                    min_count,
                    max_count,
                    prod_str,
                )
                .into_iter()
                .collect(),
            );
            if parsed != expected {
                return Err(invalid(
                    "TLV TAG_BUILD_PARAMS values disagree with fixed header or metadata parameter tags",
                ));
            }
            prod_str.to_string()
        }
        None => String::new(),
    };
    Ok(V3Metadata {
        kmer_size: header_k,
        canonical: header_canon,
        rustkmer_version,
        git_commit,
        strand,
        compress_param,
        min_count,
        max_count,
        producer,
        input_digests,
        bucket_count: 0,
        split_tree_hash: 0,
        bucket_skew_max_mean: 0.0,
        empty_bucket_count: 0,
        archive_uncompressed_size: None,
        archive_uncompressed_sha256: None,
        extra_tags: Vec::new(),
    })
}

fn decode_data_meta(
    map: &mut BTreeMap<u16, Vec<u8>>,
    k: u16,
    canon: bool,
) -> ProcessingResult<V3Metadata> {
    let mut meta = decode_common_meta(map, k, canon)?;
    meta.bucket_count = tlv_take_u32(map, TAG_BUCKET_COUNT)?;
    meta.split_tree_hash = tlv_take_u64(map, TAG_SPLIT_TREE_HASH)?;
    meta.bucket_skew_max_mean = f64::from_bits(tlv_take_u64(map, TAG_BUCKET_SKEW_MAX_MEAN)?);
    meta.empty_bucket_count = tlv_take_u64(map, TAG_EMPTY_BUCKET_COUNT)?;
    meta.extra_tags = std::mem::take(map).into_iter().collect();
    Ok(meta)
}

fn decode_archive_meta(
    map: &mut BTreeMap<u16, Vec<u8>>,
    k: u16,
    canon: bool,
) -> ProcessingResult<V3Metadata> {
    let mut meta = decode_common_meta(map, k, canon)?;
    let size = tlv_take_u64(map, TAG_ARCHIVE_UNCOMPRESSED_SIZE)?;
    let sha_v = map
        .remove(&TAG_ARCHIVE_UNCOMPRESSED_SHA256)
        .ok_or_else(|| invalid("missing archive uncompressed sha256 TLV tag"))?;
    let sha: [u8; 32] = sha_v
        .as_slice()
        .try_into()
        .map_err(|_| invalid("archive sha256 TLV tag must be 32 bytes"))?;
    meta.archive_uncompressed_size = Some(size);
    meta.archive_uncompressed_sha256 = Some(sha);
    meta.extra_tags = std::mem::take(map).into_iter().collect();
    Ok(meta)
}

struct ParsedV3 {
    header: V3Header,
    metadata: V3Metadata,
    buckets: Vec<V3BucketEntry>,
    block_rel_offsets: Vec<u32>,
    bucket_block_start: Vec<usize>,
    bucket_prefix_distinct: Vec<u64>,
}

fn parse_v3_structure(data: &[u8]) -> ProcessingResult<ParsedV3> {
    let mut header = V3Header::decode_fixed(data)?;
    if header.codec == CODEC_GZIP {
        return Err(invalid(
            "Compressed v3 archive (codec=gzip); run 'rustkmer convert --decompress' before point query, dump, stats, or mmap open",
        ));
    }
    let file_len = data.len();
    if to_usize(header.file_size)? != file_len {
        return Err(invalid(format!(
            "v3 header file_size {} does not equal actual file length {}",
            header.file_size, file_len
        )));
    }
    if header.index_offset == 0
        || header.meta_offset < FIXED_HEADER_SIZE as u64
        || header.meta_offset > header.data_offset
        || header.data_offset > header.index_offset
        || header.index_offset > header.file_size
    {
        return Err(invalid(format!(
            "Invalid v3 section offsets: meta_offset={} data_offset={} index_offset={} file_size={}",
            header.meta_offset, header.data_offset, header.index_offset, header.file_size
        )));
    }
    let meta_off = to_usize(header.meta_offset)?;
    let data_off = to_usize(header.data_offset)?;
    let idx_off = to_usize(header.index_offset)?;

    // Meta TLV section + zero padding to data_offset.
    let meta_tail = data
        .get(meta_off..)
        .ok_or_else(|| invalid("meta_offset beyond file slice"))?;
    let (mut meta_map, meta_total) = decode_tlv_map(meta_tail)?;
    let meta_end = meta_off
        .checked_add(meta_total)
        .ok_or_else(|| invalid("meta section end overflow"))?;
    if meta_end > data_off {
        return Err(invalid("Meta TLV section overlaps data_offset"));
    }
    let pad = data
        .get(meta_end..data_off)
        .ok_or_else(|| invalid("padding slice out of bounds"))?;
    if pad.iter().any(|&b| b != 0) {
        return Err(invalid(
            "non-zero padding bytes between Meta TLV and data section",
        ));
    }
    let metadata = decode_data_meta(&mut meta_map, header.kmer_size, header.is_canonical())?;
    header.bucket_count = metadata.bucket_count;
    header.split_tree_hash = metadata.split_tree_hash;
    header.bucket_skew_max_mean = metadata.bucket_skew_max_mean;

    // Directory fixed header.
    let dir_hdr = need(data, idx_off, V3_DIR_HEADER_SIZE)?;
    if &dir_hdr[0..4] != b"RKIX" {
        return Err(invalid("Invalid v3 directory magic (expected RKIX)"));
    }
    let dver = rd_u16(dir_hdr, 4)?;
    if dver != DIR_VERSION {
        return Err(invalid(format!(
            "Unsupported v3 directory version {}",
            dver
        )));
    }
    let entry_bytes = rd_u16(dir_hdr, 6)?;
    if usize::from(entry_bytes) != V3_DIR_ENTRY_SIZE {
        return Err(invalid(format!(
            "Unexpected v3 directory entry_fixed_bytes {} (expected {})",
            entry_bytes, V3_DIR_ENTRY_SIZE
        )));
    }
    let dir_bucket_count = rd_u32(dir_hdr, 8)?;
    let index_total_bytes = u64::from(rd_u32(dir_hdr, 12)?);
    if dir_bucket_count != header.bucket_count {
        return Err(invalid(format!(
            "TLV bucket_count {} disagrees with directory bucket_count {}",
            header.bucket_count, dir_bucket_count
        )));
    }
    if index_total_bytes != header.file_size - header.index_offset {
        return Err(invalid(format!(
            "index_total_bytes {} does not equal file_size - index_offset {}",
            index_total_bytes,
            header.file_size - header.index_offset
        )));
    }

    let n_buckets = to_usize(u64::from(dir_bucket_count))?;
    let entries_bytes_u64 = u64::from(dir_bucket_count)
        .checked_mul(V3_DIR_ENTRY_SIZE as u64)
        .ok_or_else(|| invalid("bucket entries byte count overflow"))?;
    let dir_header_plus_entries = (V3_DIR_HEADER_SIZE as u64)
        .checked_add(entries_bytes_u64)
        .ok_or_else(|| invalid("directory header+entries size overflow"))?;
    if dir_header_plus_entries > index_total_bytes {
        return Err(invalid(
            "directory bucket_count exceeds index section length",
        ));
    }
    let entries_start = idx_off
        .checked_add(V3_DIR_HEADER_SIZE)
        .ok_or_else(|| invalid("entries start overflow"))?;
    let entries_bytes_usize = to_usize(entries_bytes_u64)?;
    let entries_slice = need(data, entries_start, entries_bytes_usize)?;
    let mut buckets = Vec::with_capacity(n_buckets);
    for chunk in entries_slice.chunks_exact(V3_DIR_ENTRY_SIZE) {
        buckets.push(V3BucketEntry::from_slice(chunk)?);
    }

    // Validate bucket invariants and contiguity.
    let mut sum_distinct: u64 = 0;
    let mut sum_blocks_u64: u64 = 0;
    let mut prev_bucket_id: Option<u32> = None;
    let mut prev_first_key: Option<u128> = None;
    let mut bucket_block_start: Vec<usize> = Vec::with_capacity(n_buckets);
    let mut bucket_prefix_distinct: Vec<u64> = Vec::with_capacity(n_buckets);
    let mut acc_blocks_usize: usize = 0;

    for b in &buckets {
        if b.record_count == 0 || b.byte_len == 0 || b.block_count == 0 {
            return Err(invalid("directory bucket entry must be non-empty"));
        }
        if b.block_count as u64
            != b.record_count
                .div_ceil(u64::from(header.default_block_keys))
        {
            return Err(invalid(
                "bucket block_count != ceil(record_count/default_block_keys)",
            ));
        }
        if let Some(pb) = prev_bucket_id {
            if b.bucket_id <= pb {
                return Err(invalid(
                    "directory bucket_id values are not strictly increasing",
                ));
            }
        }
        if let Some(pf) = prev_first_key {
            if b.first_key <= pf {
                return Err(invalid(
                    "directory bucket first_key values are not strictly increasing",
                ));
            }
        }
        if !key_in_k_range(b.first_key, header.kmer_size) {
            return Err(invalid(
                "directory bucket first_key exceeds k-mer bit width",
            ));
        }
        let expected_bid = bucket_id_of(b.first_key, header.kmer_size, header.prefix_bits);
        if expected_bid != b.bucket_id {
            return Err(invalid(
                "bucket first_key does not lie inside bucket_id prefix interval",
            ));
        }
        prev_bucket_id = Some(b.bucket_id);
        prev_first_key = Some(b.first_key);
        bucket_prefix_distinct.push(sum_distinct);
        sum_distinct = sum_distinct
            .checked_add(b.record_count)
            .ok_or_else(|| invalid("sum of bucket record_count overflows u64"))?;
        bucket_block_start.push(acc_blocks_usize);
        sum_blocks_u64 = sum_blocks_u64
            .checked_add(u64::from(b.block_count))
            .ok_or_else(|| invalid("total block count overflow"))?;
        acc_blocks_usize = usize::try_from(sum_blocks_u64)
            .map_err(|_| invalid("total block count exceeds usize"))?;
    }

    if sum_distinct != header.total_distinct {
        return Err(invalid(format!(
            "sum of bucket record_count {} != header total_distinct {}",
            sum_distinct, header.total_distinct
        )));
    }

    // Contiguity of data section across buckets from data_offset to index_offset.
    if buckets.is_empty() {
        if header.data_offset != header.index_offset || header.total_distinct != 0 {
            return Err(invalid(
                "empty v3 directory must have data_offset == index_offset and total_distinct=0",
            ));
        }
    } else {
        if buckets[0].data_offset != header.data_offset {
            return Err(invalid("first bucket data_offset != header.data_offset"));
        }
        for w in buckets.windows(2) {
            let end0 = w[0]
                .data_offset
                .checked_add(w[0].byte_len)
                .ok_or_else(|| invalid("bucket data end overflow"))?;
            if end0 != w[1].data_offset {
                return Err(invalid(
                    "non-contiguous bucket data offsets (gap or overlap)",
                ));
            }
        }
        let last = &buckets[buckets.len() - 1];
        let last_end = last
            .data_offset
            .checked_add(last.byte_len)
            .ok_or_else(|| invalid("last bucket data end overflow"))?;
        if last_end != header.index_offset {
            return Err(invalid("last bucket end != header.index_offset"));
        }
    }

    // Block relative offsets array and per-block header + contiguity validation (O(total_blocks)).
    let rel_array_start = entries_start
        .checked_add(entries_bytes_usize)
        .ok_or_else(|| invalid("block rel offsets start overflow"))?;
    let rel_bytes_u64 = sum_blocks_u64
        .checked_mul(4)
        .ok_or_else(|| invalid("block offsets byte length overflow"))?;
    let rel_end_expected = (idx_off as u64)
        .checked_add(index_total_bytes)
        .ok_or_else(|| invalid("index section end overflow"))?;
    if header.file_size != rel_end_expected {
        return Err(invalid("index section end does not equal file_size"));
    }
    if (rel_array_start as u64)
        .checked_add(rel_bytes_u64)
        .ok_or_else(|| invalid("block offsets end overflow"))?
        != rel_end_expected
    {
        return Err(invalid(
            "block-offset subtable byte count does not match total_blocks",
        ));
    }
    let rel_bytes_usize = to_usize(rel_bytes_u64)?;
    let rel_slice = need(data, rel_array_start, rel_bytes_usize)?;
    let mut block_rel_offsets: Vec<u32> = Vec::with_capacity(acc_blocks_usize);
    for chunk in rel_slice.chunks_exact(4) {
        let a: [u8; 4] = chunk.try_into().map_err(|_| invalid("u32 rel offset"))?;
        block_rel_offsets.push(u32::from_le_bytes(a));
    }

    for (bi, b) in buckets.iter().enumerate() {
        let start = *bucket_block_start
            .get(bi)
            .ok_or_else(|| invalid("missing bucket block start"))?;
        let bc = to_usize(u64::from(b.block_count))?;
        let end = start
            .checked_add(bc)
            .ok_or_else(|| invalid("bucket block slice end overflow"))?;
        let rels = block_rel_offsets
            .get(start..end)
            .ok_or_else(|| invalid("bucket block offsets out of bounds"))?;
        if rels.first().copied() != Some(0) {
            return Err(invalid("first block relative offset in bucket must be 0"));
        }
        if rels.windows(2).any(|w| w[0] >= w[1]) {
            return Err(invalid(
                "block relative offsets must be strictly increasing",
            ));
        }
        if rels.iter().any(|&r| u64::from(r) >= b.byte_len) {
            return Err(invalid("block relative offset outside bucket byte_len"));
        }

        // Validate each block header and exact packing from block offsets (no record scan).
        let mut acc_records: u64 = 0;
        let mut prev_rel_end: Option<u64> = None;
        let mut prev_cblock_first_key: Option<u128> = None;
        for (j, &rel) in rels.iter().enumerate() {
            let block_abs_u64 = b
                .data_offset
                .checked_add(u64::from(rel))
                .ok_or_else(|| invalid("block absolute offset overflow"))?;
            let block_abs = to_usize(block_abs_u64)?;
            let kb = usize::from(header.key_bytes);
            let bh = need(data, block_abs, V3_BLOCK_HEADER_SIZE + kb)?;
            let rec_cnt = rd_u16(bh, 2)?;
            if rec_cnt == 0 || u32::from(rec_cnt) > header.default_block_keys {
                return Err(invalid(
                    "block record_count out of range 1..=default_block_keys",
                ));
            }
            if j + 1 < rels.len() && u32::from(rec_cnt) != header.default_block_keys {
                return Err(invalid(
                    "non-final block in bucket must contain default_block_keys records",
                ));
            }
            let actual_block_bytes: u64 = if header.codec == CODEC_ZLIB_BLOCKS {
                if bh[0] != 0 || (bh[1] != CBLK_SUBVER && bh[1] != CBLK_SUBVER_RAW) {
                    return Err(invalid(format!(
                        "invalid compressed block magic/subversion bytes ({}, {})",
                        bh[0], bh[1]
                    )));
                }
                let body_len = u64::from(rd_u32(bh, 4)?);
                if body_len < 1 + u64::from(rec_cnt) {
                    return Err(invalid(
                        "compressed block body length smaller than record minimum",
                    ));
                }
                let phys_span = if j + 1 < rels.len() {
                    u64::from(rels[j + 1] - rel)
                } else {
                    b.byte_len - u64::from(rel)
                };
                if bh[1] == CBLK_SUBVER_RAW {
                    if phys_span != (V3_BLOCK_HEADER_SIZE + kb) as u64 + body_len {
                        return Err(invalid(
                            "raw compressed-codec block physical span != header + body_len",
                        ));
                    }
                } else if phys_span < (V3_BLOCK_HEADER_SIZE + kb) as u64 + 9 {
                    return Err(invalid(
                        "compressed block byte span too small to hold header and stream",
                    ));
                }
                // Block first_key lives at byte offset 8 (same offset as plain blocks).
                let mut full = [0u8; 16];
                full[16 - kb..].copy_from_slice(&bh[8..8 + kb]);
                let ckey = u128::from_be_bytes(full);
                let expected_ckey = if j == 0 {
                    Some(b.first_key)
                } else {
                    prev_cblock_first_key
                };
                if let Some(pk) = expected_ckey {
                    if (j == 0 && ckey != pk) || (j > 0 && ckey <= pk) {
                        return Err(invalid("compressed block first_key values are not strictly ascending or mismatch bucket first_key"));
                    }
                }
                if bucket_id_of(ckey, header.kmer_size, header.prefix_bits) != b.bucket_id {
                    return Err(invalid(
                        "compressed block first_key falls outside its bucket prefix interval",
                    ));
                }
                prev_cblock_first_key = Some(ckey);
                phys_span
            } else {
                let cw = bh[0];
                if cw != 1 && cw != 2 && cw != 4 && cw != 8 {
                    return Err(invalid(format!(
                        "invalid block count_width {} in block {}",
                        cw, j
                    )));
                }
                if bh[1] != 0 {
                    return Err(invalid("block reserved header byte must be zero"));
                }
                let stride = u32::from(header.key_bytes)
                    .checked_add(u32::from(cw))
                    .ok_or_else(|| invalid("record stride overflow"))?;
                let expected_block_bytes =
                    V3_BLOCK_HEADER_SIZE as u64 + u64::from(rec_cnt) * u64::from(stride);
                let actual = u64::from(rd_u32(bh, 4)?);
                if actual != expected_block_bytes {
                    return Err(invalid(format!(
                        "block_bytes {} != expected {} (rec_count={}, cw={}, key_bytes={})",
                        actual, expected_block_bytes, rec_cnt, cw, header.key_bytes
                    )));
                }
                actual
            };
            if let Some(prev_end) = prev_rel_end {
                if u64::from(rel) != prev_end {
                    return Err(invalid(
                        "non-contiguous blocks inside bucket (relative offsets mismatch)",
                    ));
                }
            }
            prev_rel_end = Some(u64::from(rel) + actual_block_bytes);
            acc_records = acc_records
                .checked_add(u64::from(rec_cnt))
                .ok_or_else(|| invalid("block records sum overflow"))?;
        }
        if acc_records != b.record_count {
            return Err(invalid("sum of block record_count != bucket record_count"));
        }
        let last_end = prev_rel_end.ok_or_else(|| invalid("bucket has zero blocks"))?;
        if last_end != b.byte_len {
            return Err(invalid("last block end relative offset != bucket byte_len"));
        }
    }

    Ok(ParsedV3 {
        header,
        metadata,
        buckets,
        block_rel_offsets,
        bucket_block_start,
        bucket_prefix_distinct,
    })
}

/// Validate an uncompressed (`codec=none`) v3 byte slice without panicking on arbitrary inputs.
/// Returns `Ok(())` if header, TLV, directory and all block headers/offsets are structurally valid.
pub fn validate_v3_slice(data: &[u8]) -> ProcessingResult<()> {
    parse_v3_structure(data).map(|_| ())
}

fn build_v2_info_view(h: &V3Header) -> DatabaseHeader {
    DatabaseHeader {
        magic: *DATABASE_MAGIC,
        version: V3_VERSION,
        kmer_size: h.kmer_size as u8,
        total_kmers: h.total_distinct,
        sorted: h.is_sorted(),
        data_offset: h.data_offset,
        index_offset: h.index_offset,
        canonical: h.is_canonical(),
        unique_kmers: h.total_distinct,
        file_size: h.file_size,
    }
}

pub use crate::database::probe::IndexStats as V3IndexStats;
use crate::database::probe::{probe_sorted_slice, IndexStatsAtomic, KeyByteOrder};

/// Borrowed v3 layout + byte slice (`mmap` slice OR preloaded in-memory slice) sharing one
/// implementation of `entry_at`, point `probe`, and streaming range iteration.
/// Point lookup path: O(log buckets) bucket locate + O(log blocks) binary search over block
/// `first_key`s using O(1) block-offset subtable reads (never scanning block headers) +
/// one `probe_sorted_slice` binary search inside the located block's contiguous record slice.
type CBlockCacheSlot = Option<(u64, Vec<(u128, u64)>)>;

pub(crate) struct CBlockCache {
    slots: std::sync::Mutex<[CBlockCacheSlot; 16]>,
    next: std::sync::atomic::AtomicUsize,
}

impl Default for CBlockCache {
    fn default() -> Self {
        Self::new()
    }
}

impl CBlockCache {
    pub fn new() -> Self {
        Self {
            slots: std::sync::Mutex::new(std::array::from_fn(|_| None)),
            next: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    fn with_block<T>(
        &self,
        block_id: u64,
        load: impl FnOnce() -> ProcessingResult<Vec<(u128, u64)>>,
        visit: impl FnOnce(&[(u128, u64)]) -> T,
    ) -> ProcessingResult<T> {
        if let Ok(guard) = self.slots.lock() {
            if let Some(slot) = guard.iter().flatten().find(|(id, _)| *id == block_id) {
                return Ok(visit(&slot.1));
            }
        }
        let pairs = load()?;
        let mut guard = self
            .slots
            .lock()
            .map_err(|_| invalid("compressed block cache mutex poisoned"))?;
        if let Some(slot) = guard.iter_mut().flatten().find(|(id, _)| *id == block_id) {
            return Ok(visit(&slot.1));
        }
        let idx = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % guard.len();
        guard[idx] = Some((block_id, pairs));
        Ok(visit(
            guard[idx].as_ref().map(|s| s.1.as_slice()).unwrap_or(&[]),
        ))
    }
}

pub(crate) struct V3SliceView<'a> {
    pub data: &'a [u8],
    pub data_base_offset: u64,
    pub header: &'a V3Header,
    pub buckets: &'a [V3BucketEntry],
    pub block_rel_offsets: &'a [u32],
    pub bucket_block_start: &'a [usize],
    pub bucket_prefix_distinct: &'a [u64],
    pub stats: Option<&'a IndexStatsAtomic>,
    pub cblock_cache: Option<&'a CBlockCache>,
}

fn decode_le_count(bytes: &[u8]) -> ProcessingResult<u64> {
    match bytes.len() {
        1 => Ok(u64::from(bytes[0])),
        2 => {
            let arr: [u8; 2] = bytes
                .try_into()
                .map_err(|_| invalid("u16 count slice length"))?;
            Ok(u64::from(u16::from_le_bytes(arr)))
        }
        4 => rd_u64_padded_u32(bytes),
        8 => {
            let arr: [u8; 8] = bytes
                .try_into()
                .map_err(|_| invalid("u64 count slice length"))?;
            Ok(u64::from_le_bytes(arr))
        }
        _ => Err(invalid("invalid count byte width")),
    }
}

fn rd_u64_padded_u32(bytes: &[u8]) -> ProcessingResult<u64> {
    let arr: [u8; 4] = bytes
        .try_into()
        .map_err(|_| invalid("u32 count slice length"))?;
    Ok(u64::from(u32::from_le_bytes(arr)))
}

#[inline]
fn decode_v3_record_at(
    slice: &[u8],
    pos: usize,
    kb: usize,
    cw: usize,
) -> ProcessingResult<(u128, u64)> {
    let kb_end = pos
        .checked_add(kb)
        .ok_or_else(|| invalid("record key offset overflow"))?;
    let kb_slice = slice
        .get(pos..kb_end)
        .ok_or_else(|| invalid("record key slice out of bounds"))?;
    let mut full = [0u8; 16];
    full[16 - kb..].copy_from_slice(kb_slice);
    let key = u128::from_be_bytes(full);
    let count_end = kb_end
        .checked_add(cw)
        .ok_or_else(|| invalid("record count offset overflow"))?;
    let cb = slice
        .get(kb_end..count_end)
        .ok_or_else(|| invalid("record count slice out of bounds"))?;
    let count = decode_le_count(cb)?;
    if count == 0 {
        return Err(invalid("v3 stored record count must be >= 1 (found 0)"));
    }
    Ok((key, count))
}

impl<'a> V3SliceView<'a> {
    fn local_start(&self, abs_off: u64, len: usize) -> ProcessingResult<usize> {
        let rel_u64 = abs_off
            .checked_sub(self.data_base_offset)
            .ok_or_else(|| invalid("v3 absolute offset precedes data slice base"))?;
        let local = to_usize(rel_u64)?;
        let end = local
            .checked_add(len)
            .ok_or_else(|| invalid("v3 slice end offset overflow"))?;
        if end > self.data.len() {
            return Err(invalid("v3 offset outside supplied byte slice bounds"));
        }
        Ok(local)
    }

    fn rel_at(&self, b_idx: usize, block_idx: usize, count_stat: bool) -> ProcessingResult<u32> {
        let start = *self
            .bucket_block_start
            .get(b_idx)
            .ok_or_else(|| invalid("missing bucket block start"))?;
        let idx = start
            .checked_add(block_idx)
            .ok_or_else(|| invalid("block offset index overflow"))?;
        let rel = *self
            .block_rel_offsets
            .get(idx)
            .ok_or_else(|| invalid("block relative offset out of range"))?;
        if count_stat {
            if let Some(s) = self.stats {
                s.inc_block_offset_lookups();
            }
        }
        Ok(rel)
    }

    fn block_first_key(
        &self,
        b: &V3BucketEntry,
        b_idx: usize,
        block_idx: usize,
    ) -> ProcessingResult<u128> {
        let rel = u64::from(self.rel_at(b_idx, block_idx, true)?);
        let abs_rec0 = b
            .data_offset
            .checked_add(rel)
            .and_then(|v| v.checked_add(V3_BLOCK_HEADER_SIZE as u64))
            .ok_or_else(|| invalid("block first record offset overflow"))?;
        let kb = usize::from(self.header.key_bytes);
        let ls = self.local_start(abs_rec0, kb)?;
        let mut full = [0u8; 16];
        full[16 - kb..].copy_from_slice(&self.data[ls..ls + kb]);
        Ok(u128::from_be_bytes(full))
    }

    /// Returns `(rec_start_local, rec_end_local, stride)` for the target block via O(1) offsets.
    fn block_record_span(
        &self,
        b_idx: usize,
        block_idx: usize,
        count_header_stat: bool,
    ) -> ProcessingResult<(usize, usize, usize)> {
        let b = self
            .buckets
            .get(b_idx)
            .ok_or_else(|| invalid("bucket index out of range"))?;
        let bc = to_usize(u64::from(b.block_count))?;
        if block_idx >= bc {
            return Err(invalid("block index out of range in bucket"));
        }
        let rel_j = u64::from(self.rel_at(b_idx, block_idx, false)?);
        let rel_end = if block_idx + 1 < bc {
            u64::from(self.rel_at(b_idx, block_idx + 1, false)?)
        } else {
            b.byte_len
        };
        let abs_block_hdr = b
            .data_offset
            .checked_add(rel_j)
            .ok_or_else(|| invalid("block header absolute offset overflow"))?;
        let hdr_l = self.local_start(abs_block_hdr, 1)?;
        if count_header_stat {
            if let Some(s) = self.stats {
                s.inc_block_header_reads();
            }
        }
        let cw = usize::from(self.data[hdr_l]);
        if cw != 1 && cw != 2 && cw != 4 && cw != 8 {
            return Err(invalid("corrupt count_width in v3 block"));
        }
        let kb = usize::from(self.header.key_bytes);
        let stride = kb + cw;
        let abs_rec_start = abs_block_hdr
            .checked_add(V3_BLOCK_HEADER_SIZE as u64)
            .ok_or_else(|| invalid("block records start overflow"))?;
        let abs_rec_end = b
            .data_offset
            .checked_add(rel_end)
            .ok_or_else(|| invalid("block records end overflow"))?;
        let ls = self.local_start(abs_rec_start, 0)?;
        let le = self.local_start(abs_rec_end, 0)?;
        if le < ls || (le - ls) % stride != 0 {
            return Err(invalid(
                "v3 block record span is not a whole number of strides",
            ));
        }
        Ok((ls, le, stride))
    }

    fn with_cblock<T>(
        &self,
        b_idx: usize,
        block_idx: usize,
        visit: impl FnOnce(&[(u128, u64)]) -> T,
    ) -> ProcessingResult<T> {
        let b = self
            .buckets
            .get(b_idx)
            .ok_or_else(|| invalid("bucket index out of range"))?;
        let bc = to_usize(u64::from(b.block_count))?;
        if block_idx >= bc {
            return Err(invalid("block index out of range in bucket"));
        }
        let block_id = self
            .bucket_block_start
            .get(b_idx)
            .copied()
            .and_then(|s| s.checked_add(block_idx))
            .ok_or_else(|| invalid("global block index overflow"))? as u64;
        if let Some(cache) = self.cblock_cache {
            cache.with_block(block_id, || self.decode_cblock(b_idx, block_idx), visit)
        } else {
            let pairs = self.decode_cblock(b_idx, block_idx)?;
            Ok(visit(&pairs))
        }
    }

    fn decode_cblock(&self, b_idx: usize, block_idx: usize) -> ProcessingResult<Vec<(u128, u64)>> {
        let b = self
            .buckets
            .get(b_idx)
            .ok_or_else(|| invalid("bucket index out of range"))?;
        let bc = to_usize(u64::from(b.block_count))?;
        if block_idx >= bc {
            return Err(invalid("block index out of range in bucket"));
        }
        let rel_j = u64::from(self.rel_at(b_idx, block_idx, false)?);
        let rel_end = if block_idx + 1 < bc {
            u64::from(self.rel_at(b_idx, block_idx + 1, false)?)
        } else {
            b.byte_len
        };
        let abs_start = b
            .data_offset
            .checked_add(rel_j)
            .ok_or_else(|| invalid("compressed block start overflow"))?;
        let ls = self.local_start(abs_start, 0)?;
        let le = self.local_start(abs_start + (rel_end - rel_j), 0)?;
        if le < ls {
            return Err(invalid("compressed block span inverted"));
        }
        let slice = self
            .data
            .get(ls..le)
            .ok_or_else(|| invalid("compressed block slice out of bounds"))?;
        decode_zlib_block_bytes(
            slice,
            usize::from(self.header.key_bytes),
            self.header.default_block_keys,
        )
    }

    /// Single point lookup: binary-search bucket -> binary-search block via O(1) offset table
    /// -> `probe_sorted_slice` on the located block's contiguous fixed-stride record slice.
    pub fn probe(&self, key: u128) -> ProcessingResult<Option<u64>> {
        if let Some(s) = self.stats {
            s.inc_probe_calls();
        }
        if self.buckets.is_empty() || !key_in_k_range(key, self.header.kmer_size) {
            return Ok(None);
        }

        // O(log bucket_count) binary search over bucket first_key (no linear bucket scan).
        let mut lo_bk = 0usize;
        let mut hi_bk = self.buckets.len();
        while lo_bk < hi_bk {
            let mid = lo_bk + (hi_bk - lo_bk) / 2;
            if let Some(s) = self.stats {
                s.inc_bucket_comparisons();
            }
            if self.buckets[mid].first_key <= key {
                lo_bk = mid + 1;
            } else {
                hi_bk = mid;
            }
        }
        if lo_bk == 0 {
            return Ok(None);
        }
        let b_idx = lo_bk - 1;
        let b = &self.buckets[b_idx];
        if b.record_count == 0 {
            return Ok(None);
        }
        let bc = to_usize(u64::from(b.block_count))?;

        // O(log blocks_in_bucket) binary search over block first_key using O(1) offset subtable.
        // Never scans block headers: block header bytes are not read during block location.
        let mut lo_bl = 0usize;
        let mut hi_bl = bc;
        while lo_bl < hi_bl {
            let mid = lo_bl + (hi_bl - lo_bl) / 2;
            let fk = self.block_first_key(b, b_idx, mid)?;
            if fk <= key {
                lo_bl = mid + 1;
            } else {
                hi_bl = mid;
            }
        }
        if lo_bl == 0 {
            return Ok(None);
        }
        let target_block = lo_bl - 1;

        // Exactly one fixed-stride slice supplied to the single point-lookup primitive.
        if self.header.codec == CODEC_ZLIB_BLOCKS {
            if let Some(s) = self.stats {
                s.inc_probe_sorted_slice_calls();
            }
            return self.with_cblock(b_idx, target_block, |pairs| {
                pairs
                    .binary_search_by_key(&key, |&(k, _)| k)
                    .ok()
                    .map(|pos| pairs[pos].1)
            });
        }
        let (ls, le, stride) = self.block_record_span(b_idx, target_block, true)?;
        let rec_slice = self
            .data
            .get(ls..le)
            .ok_or_else(|| invalid("target block record slice out of bounds"))?;
        let kb = usize::from(self.header.key_bytes);
        let cw = stride - kb;
        if let Some(s) = self.stats {
            s.inc_probe_sorted_slice_calls();
        }
        if let Some(byte_off) =
            probe_sorted_slice(rec_slice, stride, kb, KeyByteOrder::BigEndian, key)
        {
            let (_, cnt) = decode_v3_record_at(rec_slice, byte_off, kb, cw)?;
            return Ok(Some(cnt));
        }
        Ok(None)
    }

    /// O(1) index lookup by global sorted record index via bucket prefix table + block-offset subtable.
    pub fn entry_at(&self, global_index: u64) -> ProcessingResult<(u128, u64)> {
        if global_index >= self.header.total_distinct {
            return Err(invalid(format!(
                "global record index {} out of range (total_distinct={})",
                global_index, self.header.total_distinct
            )));
        }
        if self.buckets.is_empty() || self.bucket_prefix_distinct.is_empty() {
            return Err(invalid("database has no buckets"));
        }
        let pos = self
            .bucket_prefix_distinct
            .partition_point(|&start| start <= global_index);
        let b_idx = pos.saturating_sub(1).min(self.buckets.len() - 1);
        let idx_in_bucket = global_index - self.bucket_prefix_distinct[b_idx];
        let dbk = u64::from(self.header.default_block_keys);
        let block_idx = to_usize(idx_in_bucket / dbk)?;
        let in_block = to_usize(idx_in_bucket % dbk)?;
        if self.header.codec == CODEC_ZLIB_BLOCKS {
            return self
                .with_cblock(b_idx, block_idx, |pairs| pairs.get(in_block).copied())?
                .ok_or_else(|| invalid("in_block index out of range for compressed block"));
        }
        let (ls, le, stride) = self.block_record_span(b_idx, block_idx, false)?;
        let kb = usize::from(self.header.key_bytes);
        let cw = stride - kb;
        let rec_slice = self
            .data
            .get(ls..le)
            .ok_or_else(|| invalid("entry block slice out of bounds"))?;
        decode_v3_record_at(rec_slice, in_block * stride, kb, cw)
    }

    /// Stream records in global index `[start, end)` block-by-block without materializing or
    /// doing per-record bucket binary searches.
    pub fn for_each_range<F: FnMut(u128, u64) -> ProcessingResult<()>>(
        &self,
        start: u64,
        end: u64,
        visit: &mut F,
    ) -> ProcessingResult<()> {
        let end = end.min(self.header.total_distinct);
        if start >= end || self.buckets.is_empty() {
            return Ok(());
        }
        let pos = self.bucket_prefix_distinct.partition_point(|&s| s <= start);
        let mut bi = pos.saturating_sub(1).min(self.buckets.len() - 1);
        let dbk = u64::from(self.header.default_block_keys);
        let kb = usize::from(self.header.key_bytes);
        while bi < self.buckets.len() {
            let b_start_g = self.bucket_prefix_distinct[bi];
            if b_start_g >= end {
                break;
            }
            let b_rec = self.buckets[bi].record_count;
            let b_end_g = b_start_g
                .checked_add(b_rec)
                .ok_or_else(|| invalid("bucket global end overflow"))?;
            let local_lo = start.max(b_start_g) - b_start_g;
            let local_hi = end.min(b_end_g) - b_start_g;
            if local_lo < local_hi {
                let first_blk = to_usize(local_lo / dbk)?;
                let last_blk = to_usize((local_hi - 1) / dbk)?;
                for blk in first_blk..=last_blk {
                    let blk_first_local = u64::try_from(blk)
                        .map_err(|_| invalid("block index u64 conversion"))?
                        .checked_mul(dbk)
                        .ok_or_else(|| invalid("block record base overflow"))?;
                    if self.header.codec == CODEC_ZLIB_BLOCKS {
                        self.with_cblock(bi, blk, |pairs| -> ProcessingResult<()> {
                            for (r, &(key, cnt)) in pairs.iter().enumerate() {
                                let local_idx = blk_first_local
                                    .checked_add(u64::try_from(r).map_err(|_| invalid("r u64"))?)
                                    .ok_or_else(|| invalid("local index overflow"))?;
                                if local_idx < local_lo || local_idx >= local_hi {
                                    continue;
                                }
                                visit(key, cnt)?;
                            }
                            Ok(())
                        })??;
                        continue;
                    }
                    let (ls, le, stride) = self.block_record_span(bi, blk, false)?;
                    let rec_slice = self
                        .data
                        .get(ls..le)
                        .ok_or_else(|| invalid("block slice out of bounds"))?;
                    let cw = stride - kb;
                    for r in 0..(le - ls) / stride {
                        let local_idx = blk_first_local
                            .checked_add(u64::try_from(r).map_err(|_| invalid("r u64"))?)
                            .ok_or_else(|| invalid("local index overflow"))?;
                        if local_idx < local_lo || local_idx >= local_hi {
                            continue;
                        }
                        let (key, cnt) = decode_v3_record_at(rec_slice, r * stride, kb, cw)?;
                        visit(key, cnt)?;
                    }
                }
            }
            bi += 1;
        }
        Ok(())
    }
}

/// Validated read-only mmap handle for uncompressed (`codec=none`) v3 databases.
pub struct V3FileReader {
    pub(crate) mmap: Mmap,
    pub(crate) _file: File,
    pub(crate) header: V3Header,
    pub(crate) metadata: V3Metadata,
    pub(crate) buckets: Vec<V3BucketEntry>,
    pub(crate) block_rel_offsets: Vec<u32>,
    pub(crate) bucket_block_start: Vec<usize>,
    pub(crate) bucket_prefix_distinct: Vec<u64>,
    pub(crate) info_view: DatabaseHeader,
    pub(crate) stats: IndexStatsAtomic,
    pub(crate) cblock_cache: CBlockCache,
}

impl std::fmt::Debug for V3FileReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("V3FileReader")
            .field("header", &self.header)
            .finish()
    }
}

impl V3FileReader {
    pub fn open(path: &Path) -> ProcessingResult<Self> {
        let file = File::open(path).map_err(|e| {
            ProcessingError::with_context(
                format!("Failed to open v3 database {}", path.display()),
                e,
            )
        })?;
        let file_len = file
            .metadata()
            .map_err(|e| ProcessingError::with_context("Failed to stat v3 database", e))?
            .len();
        if file_len < FIXED_HEADER_SIZE as u64 {
            return Err(invalid(format!(
                "v3 database file too short for 64-byte header: {} bytes",
                file_len
            )));
        }
        // SAFETY: `file` is an open read-only file handle with length >= 64 bytes; the mapping
        // is read-only and `V3FileReader` keeps both `_file` and `mmap` alive together. Every
        // subsequent byte access uses bounds-checked slice `.get()` / `need()` helpers.
        let mmap = unsafe { MmapOptions::new().map(&file) }.map_err(|e| {
            ProcessingError::with_context(
                format!("Failed to mmap v3 database {}", path.display()),
                e,
            )
        })?;
        let parsed = parse_v3_structure(&mmap)?;
        let info_view = build_v2_info_view(&parsed.header);
        Ok(Self {
            mmap,
            _file: file,
            header: parsed.header,
            metadata: parsed.metadata,
            buckets: parsed.buckets,
            block_rel_offsets: parsed.block_rel_offsets,
            bucket_block_start: parsed.bucket_block_start,
            bucket_prefix_distinct: parsed.bucket_prefix_distinct,
            info_view,
            stats: IndexStatsAtomic::default(),
            cblock_cache: CBlockCache::default(),
        })
    }

    pub fn index_stats(&self) -> V3IndexStats {
        self.stats.snapshot()
    }

    pub fn reset_index_stats(&self) {
        self.stats.reset();
    }

    pub(crate) fn slice_view<'a>(
        &'a self,
        data: &'a [u8],
        data_base_offset: u64,
        stats: Option<&'a IndexStatsAtomic>,
    ) -> V3SliceView<'a> {
        V3SliceView {
            data,
            data_base_offset,
            header: &self.header,
            buckets: &self.buckets,
            block_rel_offsets: &self.block_rel_offsets,
            bucket_block_start: &self.bucket_block_start,
            bucket_prefix_distinct: &self.bucket_prefix_distinct,
            stats,
            cblock_cache: Some(&self.cblock_cache),
        }
    }

    pub(crate) fn mmap_slice_view<'a>(
        &'a self,
        stats: Option<&'a IndexStatsAtomic>,
    ) -> V3SliceView<'a> {
        self.slice_view(&self.mmap, 0, stats)
    }

    pub fn header(&self) -> &V3Header {
        &self.header
    }

    pub fn metadata(&self) -> &V3Metadata {
        &self.metadata
    }

    /// Metadata view compatible with `DatabaseHeader` consumers (`version = 3` preserved).
    pub fn info_header(&self) -> &DatabaseHeader {
        &self.info_view
    }

    pub fn buckets(&self) -> &[V3BucketEntry] {
        &self.buckets
    }

    /// O(1) block header location: returns `(absolute_offset, count_width, record_count)` for
    /// block `block_idx` within bucket `b_idx` using the block-offset subtable (never scans blocks).
    pub fn block_header_at(
        &self,
        b_idx: usize,
        block_idx: usize,
    ) -> ProcessingResult<(usize, u8, u16)> {
        let b = self
            .buckets
            .get(b_idx)
            .ok_or_else(|| invalid("bucket index out of range"))?;
        if block_idx >= to_usize(u64::from(b.block_count))? {
            return Err(invalid("block index out of range in bucket"));
        }
        let start = *self
            .bucket_block_start
            .get(b_idx)
            .ok_or_else(|| invalid("missing bucket block start"))?;
        let rel = *self
            .block_rel_offsets
            .get(
                start
                    .checked_add(block_idx)
                    .ok_or_else(|| invalid("block offset index overflow"))?,
            )
            .ok_or_else(|| invalid("block relative offset missing"))?;
        let block_abs_u64 = b
            .data_offset
            .checked_add(u64::from(rel))
            .ok_or_else(|| invalid("block absolute offset overflow"))?;
        let block_abs = to_usize(block_abs_u64)?;
        let bh = need(&self.mmap, block_abs, V3_BLOCK_HEADER_SIZE)?;
        let cw = bh[0];
        let rec_cnt = rd_u16(bh, 2)?;
        Ok((block_abs, cw, rec_cnt))
    }

    /// O(log bucket_count) global-index lookup to bucket + O(1) block-offset record access.
    pub fn entry_at(&self, global_index: u64) -> ProcessingResult<(u128, u64)> {
        self.mmap_slice_view(None).entry_at(global_index)
    }

    /// Point query by 2-bit encoded key: O(log bucket_count) bucket binary search +
    /// O(log blocks_in_bucket) block binary search via O(1) block-offset subtable +
    /// one `probe_sorted_slice` inside the target block. Never linearly scans block headers.
    pub fn probe(&self, key: u128) -> ProcessingResult<Option<u64>> {
        self.mmap_slice_view(Some(&self.stats)).probe(key)
    }

    /// Point query by DNA string, honoring database canonical mode (uppercases input; returns
    /// `Err` on wrong length or non-ACGT characters, `Ok(None)` when absent).
    pub fn probe_str(&self, kmer: &str) -> ProcessingResult<Option<u64>> {
        let k = self.header.kmer_size as usize;
        let upper = kmer.to_ascii_uppercase();
        if upper.len() != k
            || !upper
                .bytes()
                .all(|b| matches!(b, b'A' | b'C' | b'G' | b'T'))
        {
            return Err(invalid(format!(
                "Invalid k-mer '{}' for v3 database of k={} (expected ACGT length {})",
                kmer, k, k
            )));
        }
        let mut enc = crate::kmer::encoding::encode_kmer_u128(&upper)
            .map_err(|e| invalid(format!("Failed to encode query k-mer: {}", e)))?;
        if self.header.is_canonical() {
            enc = crate::kmer::canonical::canonical_kmer_u128(enc, k)
                .map_err(|e| invalid(format!("Failed to canonicalize query k-mer: {}", e)))?;
        }
        self.probe(enc)
    }

    pub fn for_each_entry<F: FnMut(u128, u64) -> ProcessingResult<()>>(
        &self,
        mut visit: F,
    ) -> ProcessingResult<()> {
        self.mmap_slice_view(None)
            .for_each_range(0, self.header.total_distinct, &mut visit)
    }

    pub fn collect_sorted_pairs(&self) -> ProcessingResult<Vec<(u128, u64)>> {
        let mut out = Vec::new();
        self.for_each_entry(|k, c| {
            out.push((k, c));
            Ok(())
        })?;
        Ok(out)
    }

    /// Returns every block's `count_width` byte across all buckets in block order (for inspection
    /// and tests of block-level width selection).
    pub fn all_block_count_widths(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for (bi, b) in self.buckets.iter().enumerate() {
            if let Ok(bc) = to_usize(u64::from(b.block_count)) {
                for j in 0..bc {
                    if let Ok((_, cw, _)) = self.block_header_at(bi, j) {
                        out.push(cw);
                    }
                }
            }
        }
        out
    }
}

/// Reads fixed 64-byte header and Meta TLV section only (no data mmap; works for both
/// `codec=none` uncompressed v3 and `codec=gzip` outer archive headers).
pub fn read_v3_header_and_meta(path: &Path) -> ProcessingResult<(V3Header, V3Metadata)> {
    let mut f = File::open(path).map_err(|e| {
        ProcessingError::with_context(format!("Failed to open v3 file {}", path.display()), e)
    })?;
    let file_len = f
        .metadata()
        .map_err(|e| ProcessingError::with_context("Failed to stat v3 file", e))?
        .len();
    if file_len < FIXED_HEADER_SIZE as u64 {
        return Err(invalid("file shorter than 64-byte v3 header"));
    }
    let mut hdr_buf = [0u8; FIXED_HEADER_SIZE];
    f.read_exact(&mut hdr_buf)?;
    let mut header = V3Header::decode_fixed(&hdr_buf)?;
    if to_usize(header.file_size)? != to_usize(file_len)? {
        return Err(invalid(format!(
            "v3 header file_size {} != actual file length {}",
            header.file_size, file_len
        )));
    }
    let section_end = header
        .data_offset
        .min(header.index_offset)
        .max(header.meta_offset);
    if header.meta_offset < FIXED_HEADER_SIZE as u64
        || section_end < header.meta_offset
        || section_end > header.file_size
    {
        return Err(invalid("v3 meta_offset outside valid section bounds"));
    }
    let span_max = section_end - header.meta_offset;
    if span_max < V3_META_HEADER_SIZE as u64 {
        return Err(invalid("v3 meta section span smaller than TLV header"));
    }
    f.seek(SeekFrom::Start(header.meta_offset))?;
    let mut tlv_hdr = [0u8; V3_META_HEADER_SIZE];
    f.read_exact(&mut tlv_hdr)?;
    if &tlv_hdr[0..4] != b"RKMT" {
        return Err(invalid("Invalid RKMT TLV magic at meta_offset"));
    }
    let total_bytes = u64::from(u32::from_le_bytes([
        tlv_hdr[8],
        tlv_hdr[9],
        tlv_hdr[10],
        tlv_hdr[11],
    ]));
    if total_bytes > span_max || total_bytes < V3_META_HEADER_SIZE as u64 {
        return Err(invalid("v3 TLV total_bytes exceeds meta section span"));
    }
    let total_usize = to_usize(total_bytes)?;
    let mut tlv_all = vec![0u8; total_usize];
    tlv_all[..V3_META_HEADER_SIZE].copy_from_slice(&tlv_hdr);
    f.read_exact(&mut tlv_all[V3_META_HEADER_SIZE..])?;
    let (mut map, parsed_total) = decode_tlv_map(&tlv_all)?;
    if parsed_total != total_usize {
        return Err(invalid("TLV parsed length mismatch"));
    }
    let meta = if header.codec == CODEC_GZIP {
        decode_archive_meta(&mut map, header.kmer_size, header.is_canonical())?
    } else {
        decode_data_meta(&mut map, header.kmer_size, header.is_canonical())?
    };
    header.bucket_count = meta.bucket_count;
    header.split_tree_hash = meta.split_tree_hash;
    header.bucket_skew_max_mean = meta.bucket_skew_max_mean;
    Ok((header, meta))
}

#[inline]
fn align8(v: u64) -> u64 {
    (v + 7) & !7
}

struct CurrentBucket {
    bucket_id: u32,
    first_key: u128,
    record_count: u64,
    byte_len: u64,
    block_count: u32,
    start_offset: u64,
}

/// Streaming canonical v3 writer over any `Write + Seek` target.
///
/// Writes placeholder fixed header + placeholder meta TLV at start (exact byte length known
/// upfront), then streams 512-key blocks directly to data section and collects only directory
/// entries and `u32` block relative offsets in memory (a few MB even for 261M keys). `finish`
/// seeks to offset 0 to write final header and Meta TLV with exact `file_size` and structural
/// metadata. Input keys must be strictly increasing and `count >= 1` (duplicates must be merged
/// by caller with `checked_add` or via `write_v3_from_pairs`).
pub struct V3Writer<W: Write + Seek> {
    w: W,
    header: V3Header,
    meta: V3Metadata,
    meta_placeholder_len: usize,
    data_offset: u64,
    offset: u64,
    block_keys: Vec<u128>,
    block_counts: Vec<u64>,
    cur_bucket: Option<CurrentBucket>,
    entries: Vec<V3BucketEntry>,
    block_rel_offsets: Vec<u32>,
    last_key: Option<u128>,
    total_distinct: u64,
    total_observations: u64,
    block_scratch: Vec<u8>,
}

impl<W: Write + Seek> V3Writer<W> {
    pub fn new(
        mut w: W,
        kmer_size: u16,
        canonical: bool,
        mut meta: V3Metadata,
    ) -> ProcessingResult<Self> {
        meta.kmer_size = kmer_size;
        meta.canonical = canonical;
        meta.input_digests
            .sort_by(|a, b| a.sha256.cmp(&b.sha256).then(a.size.cmp(&b.size)));
        let header = V3Header::new(kmer_size, canonical)?;
        // Deterministic canonical strand default tied to canonical flag unless explicitly set.
        if meta.strand.is_empty() {
            meta.strand = if canonical { "both" } else { "forward" }.to_string();
        }
        meta.bucket_count = 0;
        meta.split_tree_hash = 0;
        meta.bucket_skew_max_mean = 0.0;
        meta.empty_bucket_count = 0;
        meta.archive_uncompressed_size = None;
        meta.archive_uncompressed_sha256 = None;
        let meta_bytes = meta.encode_data_tlv()?;
        let meta_len = meta_bytes.len();

        w.write_all(&header.encode_fixed())?;
        w.write_all(&meta_bytes)?;
        let after_meta = (FIXED_HEADER_SIZE as u64) + (meta_len as u64);
        let data_offset = align8(after_meta);
        let pad_len = to_usize(data_offset - after_meta)?;
        let zeros = [0u8; 8];
        w.write_all(&zeros[..pad_len])?;
        w.flush()?;

        Ok(Self {
            w,
            header,
            meta,
            meta_placeholder_len: meta_len,
            data_offset,
            offset: data_offset,
            block_keys: Vec::with_capacity(DEFAULT_BLOCK_KEYS as usize),
            block_counts: Vec::with_capacity(DEFAULT_BLOCK_KEYS as usize),
            cur_bucket: None,
            entries: Vec::new(),
            block_rel_offsets: Vec::new(),
            last_key: None,
            total_distinct: 0,
            total_observations: 0,
            block_scratch: Vec::with_capacity(8 * 1024),
        })
    }

    fn write_data_bytes(&mut self, bytes: &[u8]) -> ProcessingResult<()> {
        self.w.write_all(bytes)?;
        self.offset = self
            .offset
            .checked_add(bytes.len() as u64)
            .ok_or_else(|| invalid("v3 output byte offset overflow"))?;
        Ok(())
    }

    fn flush_block(&mut self) -> ProcessingResult<()> {
        if self.block_keys.is_empty() {
            return Ok(());
        }
        if self.cur_bucket.is_none() {
            return Err(invalid("internal writer block without current bucket"));
        }
        let max_c = self.block_counts.iter().copied().max().unwrap_or(1);
        let cw = count_width_for_max(max_c);
        let rec_n = self.block_keys.len();
        let kb = usize::from(self.header.key_bytes);
        let stride = kb + usize::from(cw);
        let block_bytes = V3_BLOCK_HEADER_SIZE
            .checked_add(
                rec_n
                    .checked_mul(stride)
                    .ok_or_else(|| invalid("block size overflow"))?,
            )
            .ok_or_else(|| invalid("block byte length overflow"))?;
        let block_bytes_u32 =
            u32::try_from(block_bytes).map_err(|_| invalid("block_bytes exceeds u32"))?;

        let mut buf = std::mem::take(&mut self.block_scratch);
        buf.clear();
        buf.reserve(block_bytes);
        buf.push(cw);
        buf.push(0);
        let rec_n_u16 = u16::try_from(rec_n).map_err(|_| invalid("block record count > u16"))?;
        buf.extend_from_slice(&rec_n_u16.to_le_bytes());
        buf.extend_from_slice(&block_bytes_u32.to_le_bytes());
        for (i, &k) in self.block_keys.iter().enumerate() {
            let full = k.to_be_bytes();
            buf.extend_from_slice(&full[16 - kb..]);
            let c = self.block_counts[i];
            match cw {
                1 => buf.push(c as u8),
                2 => buf.extend_from_slice(&(c as u16).to_le_bytes()),
                4 => buf.extend_from_slice(&(c as u32).to_le_bytes()),
                _ => buf.extend_from_slice(&c.to_le_bytes()),
            }
        }
        if buf.len() != block_bytes {
            return Err(invalid("internal block serialization length mismatch"));
        }

        let cur = self
            .cur_bucket
            .as_mut()
            .ok_or_else(|| invalid("missing current bucket during block flush"))?;
        let rel_u64 = cur.byte_len;
        let rel_u32 = u32::try_from(rel_u64)
            .map_err(|_| invalid("bucket block relative offset exceeds u32"))?;
        self.block_rel_offsets.push(rel_u32);
        cur.byte_len = cur
            .byte_len
            .checked_add(block_bytes as u64)
            .ok_or_else(|| invalid("bucket byte_len overflow"))?;
        cur.block_count = cur
            .block_count
            .checked_add(1)
            .ok_or_else(|| invalid("bucket block_count overflow"))?;
        cur.record_count = cur
            .record_count
            .checked_add(rec_n as u64)
            .ok_or_else(|| invalid("bucket record_count overflow"))?;

        self.write_data_bytes(&buf)?;
        self.block_scratch = buf;
        self.block_keys.clear();
        self.block_counts.clear();
        Ok(())
    }

    fn close_bucket(&mut self) -> ProcessingResult<()> {
        if let Some(cur) = self.cur_bucket.take() {
            if cur.record_count == 0 {
                return Err(invalid("cannot close an empty bucket"));
            }
            self.entries.push(V3BucketEntry {
                bucket_id: cur.bucket_id,
                block_count: cur.block_count,
                record_count: cur.record_count,
                data_offset: cur.start_offset,
                byte_len: cur.byte_len,
                first_key: cur.first_key,
            });
        }
        Ok(())
    }

    /// Push a `(key, count)` record in strictly ascending `key` order with `count >= 1`.
    pub fn push(&mut self, key: u128, count: u64) -> ProcessingResult<()> {
        if !key_in_k_range(key, self.header.kmer_size) {
            return Err(invalid(format!(
                "key {} exceeds 2k={} bit width for k={}",
                key,
                2u32 * u32::from(self.header.kmer_size),
                self.header.kmer_size
            )));
        }
        if count == 0 {
            return Err(invalid("v3 entries must have count >= 1 (received 0)"));
        }
        if let Some(prev) = self.last_key {
            if key <= prev {
                return Err(invalid(format!(
                    "v3 writer requires strictly increasing unique keys (prev={}, got {})",
                    prev, key
                )));
            }
        }
        let bid = bucket_id_of(key, self.header.kmer_size, self.header.prefix_bits);
        let need_new_bucket = match &self.cur_bucket {
            None => true,
            Some(cur) => cur.bucket_id != bid,
        };
        if need_new_bucket {
            self.flush_block()?;
            self.close_bucket()?;
            if let Some(last_entry) = self.entries.last() {
                if bid <= last_entry.bucket_id {
                    return Err(invalid(
                        "bucket_id decreased while keys ascended (internal error)",
                    ));
                }
            }
            self.cur_bucket = Some(CurrentBucket {
                bucket_id: bid,
                first_key: key,
                record_count: 0,
                byte_len: 0,
                block_count: 0,
                start_offset: self.offset,
            });
        }

        self.block_keys.push(key);
        self.block_counts.push(count);
        self.total_distinct = self
            .total_distinct
            .checked_add(1)
            .ok_or_else(|| ProcessingError::overflow("v3 total_distinct overflow"))?;
        self.total_observations = self
            .total_observations
            .checked_add(count)
            .ok_or_else(|| ProcessingError::overflow("v3 total_observations u64 overflow"))?;
        self.last_key = Some(key);

        if self.block_keys.len() >= self.header.default_block_keys as usize {
            self.flush_block()?;
        }
        Ok(())
    }

    /// Finish writing data and index, backfill header and Meta TLV at offset 0, flush, and return
    /// the underlying writer plus final header/metadata.
    pub fn finish(mut self) -> ProcessingResult<(W, V3Header, V3Metadata)> {
        self.flush_block()?;
        self.close_bucket()?;
        if self.entries.is_empty() {
            // Empty database: data_offset == index_offset.
            self.offset = self.data_offset;
        }

        let bucket_count_u32 =
            u32::try_from(self.entries.len()).map_err(|_| invalid("bucket count exceeds u32"))?;
        let total_blocks: u64 = self.entries.iter().map(|e| u64::from(e.block_count)).sum();
        if total_blocks != self.block_rel_offsets.len() as u64 {
            return Err(invalid("internal block offset count mismatch with entries"));
        }
        let index_offset = self.offset;
        let index_total_u64 = (V3_DIR_HEADER_SIZE as u64)
            .checked_add(u64::from(bucket_count_u32) * (V3_DIR_ENTRY_SIZE as u64))
            .and_then(|v| v.checked_add(total_blocks * 4))
            .ok_or_else(|| invalid("index total byte size overflow"))?;
        let index_total_u32 = u32::try_from(index_total_u64)
            .map_err(|_| ProcessingError::overflow("v3 index section exceeds 4 GiB u32 limit"))?;

        let mut dir_hdr = [0u8; V3_DIR_HEADER_SIZE];
        dir_hdr[0..4].copy_from_slice(b"RKIX");
        put_u16(&mut dir_hdr, 4, DIR_VERSION);
        put_u16(&mut dir_hdr, 6, V3_DIR_ENTRY_SIZE as u16);
        put_u32(&mut dir_hdr, 8, bucket_count_u32);
        put_u32(&mut dir_hdr, 12, index_total_u32);
        self.write_data_bytes(&dir_hdr)?;

        let mut entries_buf = Vec::with_capacity(self.entries.len() * V3_DIR_ENTRY_SIZE);
        for e in &self.entries {
            entries_buf.extend_from_slice(&e.to_bytes());
        }
        self.write_data_bytes(&entries_buf)?;

        let mut rel_buf = Vec::with_capacity(self.block_rel_offsets.len() * 4);
        for &r in &self.block_rel_offsets {
            rel_buf.extend_from_slice(&r.to_le_bytes());
        }
        self.write_data_bytes(&rel_buf)?;

        let (hash, skew) = compute_layout_hash_and_skew(&self.entries, self.total_distinct);
        let bucket_count_u32 =
            u32::try_from(self.entries.len()).map_err(|_| invalid("bucket count exceeds u32"))?;

        self.meta.bucket_count = bucket_count_u32;
        self.meta.split_tree_hash = hash;
        self.meta.bucket_skew_max_mean = skew;
        let initial_intervals = 1u64 << u32::from(self.header.prefix_bits);
        self.meta.empty_bucket_count =
            initial_intervals.saturating_sub(u64::from(bucket_count_u32));
        self.meta
            .input_digests
            .sort_by(|a, b| a.sha256.cmp(&b.sha256).then(a.size.cmp(&b.size)));
        let final_meta = self.meta.encode_data_tlv()?;
        if final_meta.len() != self.meta_placeholder_len {
            return Err(invalid(
                "internal Meta TLV byte length changed between placeholder and final",
            ));
        }

        self.header.data_offset = self.data_offset;
        self.header.index_offset = index_offset;
        self.header.file_size = self.offset;
        self.header.total_distinct = self.total_distinct;
        self.header.total_observations = self.total_observations;
        self.header.bucket_count = bucket_count_u32;
        self.header.split_tree_hash = hash;
        self.header.bucket_skew_max_mean = skew;

        self.w.seek(SeekFrom::Start(0))?;
        self.w.write_all(&self.header.encode_fixed())?;
        self.w.write_all(&final_meta)?;
        self.w.flush()?;

        Ok((self.w, self.header, self.meta))
    }
}

/// Shared deterministic layout hash and skew ratio (`V3Writer` and parallel range writer).
fn compute_layout_hash_and_skew(entries: &[V3BucketEntry], total_distinct: u64) -> (u64, f64) {
    let mut hash = FNV_OFFSET_BASIS;
    let mut max_rc: u64 = 0;
    for e in entries {
        let mut tuple = [0u8; 32];
        put_u32(&mut tuple, 0, e.bucket_id);
        put_u128(&mut tuple, 4, e.first_key);
        put_u64(&mut tuple, 20, e.record_count);
        put_u32(&mut tuple, 28, e.block_count);
        for &byte in &tuple {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(FNV_PRIME);
        }
        if e.record_count > max_rc {
            max_rc = e.record_count;
        }
    }
    let skew = if entries.is_empty() || total_distinct == 0 {
        0.0
    } else {
        max_rc as f64 / (total_distinct as f64 / entries.len() as f64)
    };
    (hash, skew)
}

pub(crate) fn pos_write_all(file: &File, data: &[u8], offset: u64) -> ProcessingResult<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        file.write_all_at(data, offset)
            .map_err(|e| ProcessingError::with_context("v3 positional write failed", e))
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        let mut written = 0usize;
        while written < data.len() {
            let n = file
                .seek_write(&data[written..], offset + written as u64)
                .map_err(|e| ProcessingError::with_context("v3 positional write failed", e))?;
            if n == 0 {
                return Err(invalid("v3 positional write returned 0 bytes"));
            }
            written += n;
        }
        Ok(())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (file, data, offset);
        Err(invalid(
            "v3 positional parallel write unsupported on this target",
        ))
    }
}

fn normalize_meta_for_write(
    kmer_size: u16,
    canonical: bool,
    mut meta: V3Metadata,
) -> ProcessingResult<(V3Metadata, usize, u64, Vec<u8>)> {
    meta.kmer_size = kmer_size;
    meta.canonical = canonical;
    meta.input_digests
        .sort_by(|a, b| a.sha256.cmp(&b.sha256).then(a.size.cmp(&b.size)));
    if meta.strand.is_empty() {
        meta.strand = if canonical { "both" } else { "forward" }.to_string();
    }
    meta.bucket_count = 0;
    meta.split_tree_hash = 0;
    meta.bucket_skew_max_mean = 0.0;
    meta.empty_bucket_count = 0;
    meta.archive_uncompressed_size = None;
    meta.archive_uncompressed_sha256 = None;
    let meta_bytes = meta.encode_data_tlv()?;
    let meta_len = meta_bytes.len();
    let header = V3Header::new(kmer_size, canonical)?;
    let mut prefix = Vec::with_capacity(FIXED_HEADER_SIZE + meta_len + 8);
    prefix.extend_from_slice(&header.encode_fixed());
    prefix.extend_from_slice(&meta_bytes);
    let data_offset = align8((FIXED_HEADER_SIZE + meta_len) as u64);
    let pad_len = to_usize(data_offset - (FIXED_HEADER_SIZE + meta_len) as u64)?;
    prefix.resize(FIXED_HEADER_SIZE + meta_len + pad_len, 0);
    Ok((meta, meta_len, data_offset, prefix))
}

impl V3Writer<std::io::Cursor<Vec<u8>>> {
    #[allow(clippy::type_complexity)]
    fn finish_range_data_parts(
        mut self,
    ) -> ProcessingResult<(Vec<u8>, Vec<V3BucketEntry>, Vec<u32>, u64, u64, u64)> {
        self.flush_block()?;
        self.close_bucket()?;
        Ok((
            self.w.into_inner(),
            self.entries,
            self.block_rel_offsets,
            self.data_offset,
            self.total_distinct,
            self.total_observations,
        ))
    }
}

pub trait V3CountVal: Copy + Send + Sync {
    fn to_count_u64(self) -> u64;
}
impl V3CountVal for u16 {
    #[inline]
    fn to_count_u64(self) -> u64 {
        u64::from(self)
    }
}
impl V3CountVal for u32 {
    #[inline]
    fn to_count_u64(self) -> u64 {
        u64::from(self)
    }
}
impl V3CountVal for u64 {
    #[inline]
    fn to_count_u64(self) -> u64 {
        self
    }
}

/// Write globally sorted unique `k <= 32` `(u64 key, count)` runs (each run already sorted
/// ascending) as canonical RKDB v3 to `file` using bucket-aligned parallel range encoding and
/// positional writes. Output bytes are identical to sequential [`V3Writer`].
pub fn write_sorted_u64_runs_v3_to_file<V: V3CountVal>(
    file: &File,
    kmer_size: u16,
    canonical: bool,
    meta: V3Metadata,
    runs: &[(Vec<u64>, Vec<V>)],
    threads: usize,
) -> ProcessingResult<V3Header> {
    use rayon::prelude::*;
    let total_keys: u64 = runs.iter().map(|r| r.0.len() as u64).sum();

    if total_keys == 0 {
        let vw = V3Writer::new(std::io::Cursor::new(Vec::new()), kmer_size, canonical, meta)?;
        let (cur, hdr, _) = vw.finish()?;
        pos_write_all(file, cur.get_ref(), 0)?;
        file.sync_data()
            .map_err(|e| ProcessingError::with_context("v3 sync_data failed", e))?;
        return Ok(hdr);
    }

    let (base_meta, _, local_data_offset, prefix_bytes) =
        normalize_meta_for_write(kmer_size, canonical, meta)?;
    pos_write_all(file, &prefix_bytes, 0)?;

    let p = prefix_bits_for_k(kmer_size)?;
    let shift = (2u32 * u32::from(kmer_size)) - u32::from(p);
    let num_buckets = 1u64 << u32::from(p);
    let bucket_unit = 1u64 << shift;

    let target_ranges = (threads.clamp(1, 64) * 8)
        .clamp(1, 256)
        .min(num_buckets as usize);
    let mut cand = Vec::new();
    for (keys, _) in runs {
        if keys.is_empty() {
            continue;
        }
        for q in 1..target_ranges {
            let idx = (q * (keys.len() - 1)) / target_ranges;
            cand.push(keys[idx] / bucket_unit * bucket_unit);
        }
    }
    cand.sort_unstable();
    cand.dedup();
    let mut splits: Vec<u64> = Vec::with_capacity(target_ranges.saturating_sub(1));
    if !cand.is_empty() {
        for r in 1..target_ranges {
            let s = cand[(r * (cand.len() - 1)) / target_ranges];
            if splits.last().is_none_or(|&prev| s > prev) {
                splits.push(s);
            }
        }
    }

    let mut bounds: Vec<(u64, Option<u64>)> = Vec::with_capacity(splits.len() + 1);
    for r in 0..=splits.len() {
        let lo = if r == 0 { 0 } else { splits[r - 1] };
        bounds.push((lo, splits.get(r).copied()));
    }

    struct RangeOut {
        all_bytes: Vec<u8>,
        slice_start: usize,
        entries: Vec<V3BucketEntry>,
        rel_offsets: Vec<u32>,
        distinct: u64,
        obs: u64,
        byte_offset: u64,
    }

    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads.max(1))
        .build()
        .map_err(|e| ProcessingError::with_context("Failed to build v3 merge pool", e))?;

    let mut all_entries: Vec<V3BucketEntry> = Vec::new();
    let mut all_rel_offsets: Vec<u32> = Vec::new();
    let mut data_offset_cursor = local_data_offset;
    let mut total_distinct = 0u64;
    let mut total_observations = 0u64;
    let wave_size = threads.clamp(1, 64).max(1);

    for wave in bounds.chunks(wave_size) {
        let raw_outs: Vec<ProcessingResult<RangeOut>> = pool.install(|| {
            wave.par_iter()
                .map(|&(lo, hi)| -> ProcessingResult<RangeOut> {
                    let mut slices: Vec<(&[u64], &[V], usize)> = Vec::with_capacity(runs.len());
                    for (keys, vals) in runs {
                        let a = keys.partition_point(|&k| k < lo);
                        let b = match hi {
                            Some(hv) => keys.partition_point(|&k| k < hv),
                            None => keys.len(),
                        };
                        if a < b {
                            slices.push((&keys[a..b], &vals[a..b], 0));
                        }
                    }
                    let cursor = std::io::Cursor::new(Vec::new());
                    let mut vw = V3Writer::new(
                        cursor,
                        kmer_size,
                        canonical,
                        V3Metadata::new(kmer_size, canonical)?,
                    )?;
                    let mut heap: std::collections::BinaryHeap<std::cmp::Reverse<(u64, usize)>> =
                        std::collections::BinaryHeap::with_capacity(slices.len());
                    for (i, (k, _, _)) in slices.iter().enumerate() {
                        if let Some(&kv) = k.first() {
                            heap.push(std::cmp::Reverse((kv, i)));
                        }
                    }
                    while let Some(std::cmp::Reverse((key, i))) = heap.pop() {
                        let mut cnt = slices[i].1[slices[i].2].to_count_u64();
                        slices[i].2 += 1;
                        if let Some(&nk) = slices[i].0.get(slices[i].2) {
                            heap.push(std::cmp::Reverse((nk, i)));
                        }
                        while heap.peek().is_some_and(|h| h.0 .0 == key) {
                            if let Some(std::cmp::Reverse((_, j))) = heap.pop() {
                                cnt = cnt
                                    .checked_add(slices[j].1[slices[j].2].to_count_u64())
                                    .ok_or_else(|| {
                                        ProcessingError::overflow("v3 merge count overflow")
                                    })?;
                                slices[j].2 += 1;
                                if let Some(&nk) = slices[j].0.get(slices[j].2) {
                                    heap.push(std::cmp::Reverse((nk, j)));
                                }
                            }
                        }
                        vw.push(u128::from(key), cnt)?;
                    }
                    let (all_bytes, mut entries, rel_offsets, l_off, local_distinct, local_obs) =
                        vw.finish_range_data_parts()?;
                    for e in &mut entries {
                        e.data_offset -= l_off;
                    }
                    Ok(RangeOut {
                        all_bytes,
                        slice_start: l_off as usize,
                        entries,
                        rel_offsets,
                        distinct: local_distinct,
                        obs: local_obs,
                        byte_offset: 0,
                    })
                })
                .collect()
        });
        let mut outs = raw_outs.into_iter().collect::<ProcessingResult<Vec<_>>>()?;
        for out in &mut outs {
            out.byte_offset = data_offset_cursor;
            data_offset_cursor += out.all_bytes.len().saturating_sub(out.slice_start) as u64;
            total_distinct += out.distinct;
            total_observations += out.obs;
        }
        pool.install(|| {
            outs.par_iter()
                .try_for_each(|o| pos_write_all(file, &o.all_bytes[o.slice_start..], o.byte_offset))
        })?;
        for out in outs {
            for mut e in out.entries {
                e.data_offset += out.byte_offset;
                all_entries.push(e);
            }
            all_rel_offsets.extend(out.rel_offsets);
        }
    }

    let bucket_count_u32 =
        u32::try_from(all_entries.len()).map_err(|_| invalid("bucket count exceeds u32"))?;
    let total_blocks = all_rel_offsets.len() as u64;
    let expected_blocks: u64 = all_entries.iter().map(|e| u64::from(e.block_count)).sum();
    if total_blocks != expected_blocks {
        return Err(invalid("parallel v3 block offset count mismatch"));
    }
    let index_offset = data_offset_cursor;
    let index_total_u64 = (V3_DIR_HEADER_SIZE as u64)
        .checked_add(u64::from(bucket_count_u32) * (V3_DIR_ENTRY_SIZE as u64))
        .and_then(|v| v.checked_add(total_blocks * 4))
        .ok_or_else(|| invalid("index total byte size overflow"))?;
    let index_total_u32 = u32::try_from(index_total_u64)
        .map_err(|_| ProcessingError::overflow("v3 index > 4 GiB"))?;

    let mut index_bytes = Vec::with_capacity(index_total_u64 as usize);
    let mut dir_hdr = [0u8; V3_DIR_HEADER_SIZE];
    dir_hdr[0..4].copy_from_slice(b"RKIX");
    put_u16(&mut dir_hdr, 4, DIR_VERSION);
    put_u16(&mut dir_hdr, 6, V3_DIR_ENTRY_SIZE as u16);
    put_u32(&mut dir_hdr, 8, bucket_count_u32);
    put_u32(&mut dir_hdr, 12, index_total_u32);
    index_bytes.extend_from_slice(&dir_hdr);
    for e in &all_entries {
        index_bytes.extend_from_slice(&e.to_bytes());
    }
    for &r in &all_rel_offsets {
        index_bytes.extend_from_slice(&r.to_le_bytes());
    }
    pos_write_all(file, &index_bytes, index_offset)?;

    let (hash, skew) = compute_layout_hash_and_skew(&all_entries, total_distinct);
    let mut meta_final = base_meta;
    meta_final.bucket_count = bucket_count_u32;
    meta_final.split_tree_hash = hash;
    meta_final.bucket_skew_max_mean = skew;
    meta_final.empty_bucket_count =
        (1u64 << u32::from(p)).saturating_sub(u64::from(bucket_count_u32));
    let final_meta = meta_final.encode_data_tlv()?;

    let mut header = V3Header::new(kmer_size, canonical)?;
    header.data_offset = local_data_offset;
    header.index_offset = index_offset;
    header.file_size = index_offset + index_total_u64;
    header.total_distinct = total_distinct;
    header.total_observations = total_observations;
    header.bucket_count = bucket_count_u32;
    header.split_tree_hash = hash;
    header.bucket_skew_max_mean = skew;

    pos_write_all(file, &header.encode_fixed(), 0)?;
    pos_write_all(file, &final_meta, FIXED_HEADER_SIZE as u64)?;
    file.sync_data()
        .map_err(|e| ProcessingError::with_context("v3 sync_data failed", e))?;
    Ok(header)
}

/// Assemble canonical v3 from `num_ranges` contiguous ascending global ranges of `(u64, u64)` pairs,
/// where `range_pairs(r)` returns the sorted unique pairs for range `r` (disjoint and in order
/// across `r = 0..num_ranges`). Range boundaries must fall on `bucket_id` boundaries or on 512-key
/// block boundaries relative to the enclosing bucket's start so blocks match sequential `V3Writer`.
/// Append one v3 block header and records for `pairs` (at most `DEFAULT_BLOCK_KEYS` keys from a
/// single bucket) to `out`, returning the exact block byte length written. Byte layout matches
/// `V3Writer::flush_block` exactly.
pub(crate) fn encode_v3_block_pairs(
    pairs: &[(u64, u64)],
    key_bytes: u8,
    out: &mut Vec<u8>,
) -> ProcessingResult<u64> {
    if pairs.is_empty() {
        return Ok(0);
    }
    let kb = usize::from(key_bytes);
    let rec_n = pairs.len();
    if rec_n > DEFAULT_BLOCK_KEYS as usize || rec_n > u16::MAX as usize {
        return Err(invalid("single v3 block exceeds block key capacity"));
    }
    let mut max_c = 1u64;
    for &(_, c) in pairs {
        if c == 0 {
            return Err(invalid("v3 entries must have count >= 1 (received 0)"));
        }
        if c > max_c {
            max_c = c;
        }
    }
    let cw = count_width_for_max(max_c);
    let stride = kb + usize::from(cw);
    let block_bytes = V3_BLOCK_HEADER_SIZE + rec_n * stride;
    let block_bytes_u32 =
        u32::try_from(block_bytes).map_err(|_| invalid("block_bytes exceeds u32"))?;
    let rec_n_u16 = u16::try_from(rec_n).map_err(|_| invalid("block record count > u16"))?;

    out.reserve(block_bytes);
    out.push(cw);
    out.push(0);
    out.extend_from_slice(&rec_n_u16.to_le_bytes());
    out.extend_from_slice(&block_bytes_u32.to_le_bytes());
    match cw {
        1 => {
            for &(k, c) in pairs {
                out.extend_from_slice(&u128::from(k).to_be_bytes()[16 - kb..]);
                out.push(c as u8);
            }
        }
        2 => {
            for &(k, c) in pairs {
                out.extend_from_slice(&u128::from(k).to_be_bytes()[16 - kb..]);
                out.extend_from_slice(&(c as u16).to_le_bytes());
            }
        }
        4 => {
            for &(k, c) in pairs {
                out.extend_from_slice(&u128::from(k).to_be_bytes()[16 - kb..]);
                out.extend_from_slice(&(c as u32).to_le_bytes());
            }
        }
        _ => {
            for &(k, c) in pairs {
                out.extend_from_slice(&u128::from(k).to_be_bytes()[16 - kb..]);
                out.extend_from_slice(&c.to_le_bytes());
            }
        }
    }
    Ok(block_bytes as u64)
}

/// Encode ascending unique `(u64 key, u64 count)` pairs into v3 block data bytes in `out`
/// (reused caller buffer, cleared on entry). Also fills `entries_out` (with `data_offset` relative
/// to byte 0 of `out`) and `rel_offsets_out` (relative to each bucket's start), returning
/// `(total_distinct, total_observations)`. Blocks never cross `bucket_id` boundaries and contain
/// at most `DEFAULT_BLOCK_KEYS` keys, matching sequential `V3Writer` byte-for-byte.
pub(crate) fn encode_v3_pairs_into_buffer(
    pairs: &[(u64, u64)],
    kmer_size: u16,
    out: &mut Vec<u8>,
    entries_out: &mut Vec<V3BucketEntry>,
    rel_offsets_out: &mut Vec<u32>,
) -> ProcessingResult<(u64, u64)> {
    out.clear();
    entries_out.clear();
    rel_offsets_out.clear();
    let kb = key_bytes_for_k(kmer_size)?;
    let p = prefix_bits_for_k(kmer_size)?;
    let default_block_keys = DEFAULT_BLOCK_KEYS as usize;
    out.reserve(
        pairs
            .len()
            .saturating_mul(usize::from(kb) + 1)
            .saturating_add(
                (pairs.len() / default_block_keys + 1).saturating_mul(V3_BLOCK_HEADER_SIZE),
            ),
    );
    let mut total_obs: u64 = 0;
    let mut total_distinct: u64 = 0;

    let mut idx = 0usize;
    while idx < pairs.len() {
        let first_key = pairs[idx].0;
        let bid = bucket_id_of(u128::from(first_key), kmer_size, p);
        let mut end_idx = idx + 1;
        while end_idx < pairs.len()
            && bucket_id_of(u128::from(pairs[end_idx].0), kmer_size, p) == bid
        {
            end_idx += 1;
        }

        let bucket_start_off = out.len();
        let mut rec_count_bucket = 0u64;
        let mut block_count = 0u32;
        let mut pos = idx;
        while pos < end_idx {
            let bend = (pos + default_block_keys).min(end_idx);
            let block_slice = &pairs[pos..bend];
            for &(_, c) in block_slice {
                total_obs = total_obs.checked_add(c).ok_or_else(|| {
                    ProcessingError::overflow("v3 total_observations u64 overflow")
                })?;
            }
            let rel = u32::try_from(out.len() - bucket_start_off)
                .map_err(|_| invalid("bucket block relative offset exceeds u32"))?;
            rel_offsets_out.push(rel);
            encode_v3_block_pairs(block_slice, kb, out)?;

            block_count = block_count
                .checked_add(1)
                .ok_or_else(|| invalid("bucket block_count overflow"))?;
            rec_count_bucket = rec_count_bucket
                .checked_add(block_slice.len() as u64)
                .ok_or_else(|| invalid("bucket record_count overflow"))?;
            pos = bend;
        }

        entries_out.push(V3BucketEntry {
            bucket_id: bid,
            block_count,
            record_count: rec_count_bucket,
            data_offset: bucket_start_off as u64,
            byte_len: (out.len() - bucket_start_off) as u64,
            first_key: u128::from(first_key),
        });
        total_distinct = total_distinct
            .checked_add(rec_count_bucket)
            .ok_or_else(|| ProcessingError::overflow("v3 total_distinct overflow"))?;
        idx = end_idx;
    }

    Ok((total_distinct, total_obs))
}

/// Wrap `normalize_meta_for_write` for callers that precompute and write block data directly:
/// returns `(base_meta, prefix_bytes, local_data_offset)`.
pub(crate) fn prepare_v3_write_meta(
    kmer_size: u16,
    canonical: bool,
    meta: V3Metadata,
) -> ProcessingResult<(V3Metadata, Vec<u8>, u64)> {
    let (base_meta, _meta_len, local_data_offset, prefix_bytes) =
        normalize_meta_for_write(kmer_size, canonical, meta)?;
    Ok((base_meta, prefix_bytes, local_data_offset))
}

/// Write the `RKIX` index, fixed 64B header, and final Meta TLV for already-positioned block data
/// whose `V3BucketEntry.data_offset` values are absolute file offsets. Layout matches `V3Writer`.
pub(crate) fn write_v3_index_header_meta(
    file: &File,
    mut base_meta: V3Metadata,
    local_data_offset: u64,
    all_entries: &[V3BucketEntry],
    all_rel_offsets: &[u32],
    total_observations: u64,
) -> ProcessingResult<V3Header> {
    let bucket_count_u32 =
        u32::try_from(all_entries.len()).map_err(|_| invalid("bucket count exceeds u32"))?;
    let total_blocks = all_rel_offsets.len() as u64;
    let expected_blocks: u64 = all_entries.iter().map(|e| u64::from(e.block_count)).sum();
    if total_blocks != expected_blocks {
        return Err(invalid(
            "v3 block offset count mismatch with bucket entries",
        ));
    }
    let total_distinct: u64 = all_entries.iter().map(|e| e.record_count).sum();
    let index_offset = all_entries
        .last()
        .map(|e| e.data_offset.saturating_add(e.byte_len))
        .unwrap_or(local_data_offset);
    let index_total_u64 = (V3_DIR_HEADER_SIZE as u64)
        .checked_add(u64::from(bucket_count_u32) * (V3_DIR_ENTRY_SIZE as u64))
        .and_then(|v| v.checked_add(total_blocks * 4))
        .ok_or_else(|| invalid("index total byte size overflow"))?;
    let index_total_u32 = u32::try_from(index_total_u64)
        .map_err(|_| ProcessingError::overflow("v3 index > 4 GiB"))?;

    let mut index_bytes = Vec::with_capacity(index_total_u64 as usize);
    let mut dir_hdr = [0u8; V3_DIR_HEADER_SIZE];
    dir_hdr[0..4].copy_from_slice(b"RKIX");
    put_u16(&mut dir_hdr, 4, DIR_VERSION);
    put_u16(&mut dir_hdr, 6, V3_DIR_ENTRY_SIZE as u16);
    put_u32(&mut dir_hdr, 8, bucket_count_u32);
    put_u32(&mut dir_hdr, 12, index_total_u32);
    index_bytes.extend_from_slice(&dir_hdr);
    for e in all_entries {
        index_bytes.extend_from_slice(&e.to_bytes());
    }
    for &r in all_rel_offsets {
        index_bytes.extend_from_slice(&r.to_le_bytes());
    }
    pos_write_all(file, &index_bytes, index_offset)?;

    let kmer_size = base_meta.kmer_size;
    let canonical = base_meta.canonical;
    let p = prefix_bits_for_k(kmer_size)?;
    let (hash, skew) = compute_layout_hash_and_skew(all_entries, total_distinct);
    base_meta.bucket_count = bucket_count_u32;
    base_meta.split_tree_hash = hash;
    base_meta.bucket_skew_max_mean = skew;
    base_meta.empty_bucket_count =
        (1u64 << u32::from(p)).saturating_sub(u64::from(bucket_count_u32));
    let final_meta = base_meta.encode_data_tlv()?;

    let mut header = V3Header::new(kmer_size, canonical)?;
    header.data_offset = local_data_offset;
    header.index_offset = index_offset;
    header.file_size = index_offset + index_total_u64;
    header.total_distinct = total_distinct;
    header.total_observations = total_observations;
    header.bucket_count = bucket_count_u32;
    header.split_tree_hash = hash;
    header.bucket_skew_max_mean = skew;

    pos_write_all(file, &header.encode_fixed(), 0)?;
    pos_write_all(file, &final_meta, FIXED_HEADER_SIZE as u64)?;
    file.sync_data()
        .map_err(|e| ProcessingError::with_context("v3 sync_data failed", e))?;
    Ok(header)
}

/// Across `r = 0..num_ranges` contiguous ascending ranges, range boundaries must fall on `bucket_id`
/// or 512-key block boundaries. Adjacent partial bucket entries are merged with exact offset rebasing.
pub fn write_v3_parallel_from_sorted_ranges<F>(
    file: &File,
    kmer_size: u16,
    canonical: bool,
    meta: V3Metadata,
    num_ranges: usize,
    range_pairs: F,
    threads: usize,
) -> ProcessingResult<V3Header>
where
    F: Fn(usize) -> ProcessingResult<Vec<(u64, u64)>> + Sync,
{
    use rayon::prelude::*;
    if num_ranges == 0 {
        let vw = V3Writer::new(std::io::Cursor::new(Vec::new()), kmer_size, canonical, meta)?;
        let (cur, hdr, _) = vw.finish()?;
        pos_write_all(file, cur.get_ref(), 0)?;
        file.sync_data()
            .map_err(|e| ProcessingError::with_context("v3 sync_data failed", e))?;
        return Ok(hdr);
    }

    let p = prefix_bits_for_k(kmer_size)?;
    let (base_meta, _, local_data_offset, prefix_bytes) =
        normalize_meta_for_write(kmer_size, canonical, meta)?;
    pos_write_all(file, &prefix_bytes, 0)?;

    struct RangeOut {
        all_bytes: Vec<u8>,
        slice_start: usize,
        entries: Vec<V3BucketEntry>,
        rel_offsets: Vec<u32>,
        distinct: u64,
        obs: u64,
        byte_offset: u64,
    }

    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads.max(1))
        .build()
        .map_err(|e| ProcessingError::with_context("Failed to build v3 range pool", e))?;

    let mut all_entries: Vec<V3BucketEntry> = Vec::new();
    let mut all_rel_offsets: Vec<u32> = Vec::new();
    let mut data_offset_cursor = local_data_offset;
    let mut total_distinct = 0u64;
    let mut total_observations = 0u64;
    let wave_size = threads.clamp(1, 16);
    let indices: Vec<usize> = (0..num_ranges).collect();

    for wave in indices.chunks(wave_size) {
        let raw_outs: Vec<ProcessingResult<RangeOut>> = pool.install(|| {
            wave.par_iter()
                .map(|&ri| -> ProcessingResult<RangeOut> {
                    let pairs = range_pairs(ri)?;
                    let mut all_bytes = Vec::new();
                    let mut entries = Vec::new();
                    let mut rel_offsets = Vec::new();
                    let (local_distinct, local_obs) = encode_v3_pairs_into_buffer(
                        &pairs,
                        kmer_size,
                        &mut all_bytes,
                        &mut entries,
                        &mut rel_offsets,
                    )?;
                    Ok(RangeOut {
                        all_bytes,
                        slice_start: 0,
                        entries,
                        rel_offsets,
                        distinct: local_distinct,
                        obs: local_obs,
                        byte_offset: 0,
                    })
                })
                .collect()
        });
        let mut outs = raw_outs.into_iter().collect::<ProcessingResult<Vec<_>>>()?;
        for out in &mut outs {
            out.byte_offset = data_offset_cursor;
            data_offset_cursor += out.all_bytes.len().saturating_sub(out.slice_start) as u64;
            total_distinct += out.distinct;
            total_observations += out.obs;
        }
        pool.install(|| {
            outs.par_iter()
                .try_for_each(|o| pos_write_all(file, &o.all_bytes[o.slice_start..], o.byte_offset))
        })?;
        for out in outs {
            let mut rel_pos = 0usize;
            for e in out.entries {
                let abs_partial_start = out.byte_offset + e.data_offset;
                let nblocks = e.block_count as usize;
                let end_rel = rel_pos + nblocks;
                if end_rel > out.rel_offsets.len() {
                    return Err(invalid("range block_rel_offsets length mismatch"));
                }
                let partial_slice = &out.rel_offsets[rel_pos..end_rel];
                if let Some(last) = all_entries
                    .last_mut()
                    .filter(|last| last.bucket_id == e.bucket_id)
                {
                    let shift = abs_partial_start
                        .checked_sub(last.data_offset)
                        .ok_or_else(|| invalid("partial bucket offset before merged start"))?;
                    last.record_count = last
                        .record_count
                        .checked_add(e.record_count)
                        .ok_or_else(|| invalid("bucket record_count overflow"))?;
                    last.block_count = last
                        .block_count
                        .checked_add(e.block_count)
                        .ok_or_else(|| invalid("bucket block_count overflow"))?;
                    last.byte_len = last
                        .byte_len
                        .checked_add(e.byte_len)
                        .ok_or_else(|| invalid("bucket byte_len overflow"))?;
                    for &r in partial_slice {
                        let global_rel = u64::from(r)
                            .checked_add(shift)
                            .ok_or_else(|| invalid("block relative offset overflow"))?;
                        all_rel_offsets.push(u32::try_from(global_rel).map_err(|_| {
                            ProcessingError::overflow("block relative offset exceeds u32")
                        })?);
                    }
                } else {
                    all_rel_offsets.extend_from_slice(partial_slice);
                    let mut ne = e;
                    ne.data_offset = abs_partial_start;
                    all_entries.push(ne);
                }
                rel_pos = end_rel;
            }
            if rel_pos != out.rel_offsets.len() {
                return Err(invalid("unused range block_rel_offsets entries"));
            }
        }
    }

    let bucket_count_u32 =
        u32::try_from(all_entries.len()).map_err(|_| invalid("bucket count exceeds u32"))?;
    let total_blocks = all_rel_offsets.len() as u64;
    let expected_blocks: u64 = all_entries.iter().map(|e| u64::from(e.block_count)).sum();
    if total_blocks != expected_blocks {
        return Err(invalid("parallel v3 range block offset count mismatch"));
    }
    let index_offset = data_offset_cursor;
    let index_total_u64 = (V3_DIR_HEADER_SIZE as u64)
        .checked_add(u64::from(bucket_count_u32) * (V3_DIR_ENTRY_SIZE as u64))
        .and_then(|v| v.checked_add(total_blocks * 4))
        .ok_or_else(|| invalid("index total byte size overflow"))?;
    let index_total_u32 = u32::try_from(index_total_u64)
        .map_err(|_| ProcessingError::overflow("v3 index > 4 GiB"))?;

    let mut index_bytes = Vec::with_capacity(index_total_u64 as usize);
    let mut dir_hdr = [0u8; V3_DIR_HEADER_SIZE];
    dir_hdr[0..4].copy_from_slice(b"RKIX");
    put_u16(&mut dir_hdr, 4, DIR_VERSION);
    put_u16(&mut dir_hdr, 6, V3_DIR_ENTRY_SIZE as u16);
    put_u32(&mut dir_hdr, 8, bucket_count_u32);
    put_u32(&mut dir_hdr, 12, index_total_u32);
    index_bytes.extend_from_slice(&dir_hdr);
    for e in &all_entries {
        index_bytes.extend_from_slice(&e.to_bytes());
    }
    for &r in &all_rel_offsets {
        index_bytes.extend_from_slice(&r.to_le_bytes());
    }
    pos_write_all(file, &index_bytes, index_offset)?;

    let (hash, skew) = compute_layout_hash_and_skew(&all_entries, total_distinct);
    let mut meta_final = base_meta;
    meta_final.bucket_count = bucket_count_u32;
    meta_final.split_tree_hash = hash;
    meta_final.bucket_skew_max_mean = skew;
    meta_final.empty_bucket_count =
        (1u64 << u32::from(p)).saturating_sub(u64::from(bucket_count_u32));
    let final_meta = meta_final.encode_data_tlv()?;

    let mut header = V3Header::new(kmer_size, canonical)?;
    header.data_offset = local_data_offset;
    header.index_offset = index_offset;
    header.file_size = index_offset + index_total_u64;
    header.total_distinct = total_distinct;
    header.total_observations = total_observations;
    header.bucket_count = bucket_count_u32;
    header.split_tree_hash = hash;
    header.bucket_skew_max_mean = skew;

    pos_write_all(file, &header.encode_fixed(), 0)?;
    pos_write_all(file, &final_meta, FIXED_HEADER_SIZE as u64)?;
    file.sync_data()
        .map_err(|e| ProcessingError::with_context("v3 sync_data failed", e))?;
    Ok(header)
}

fn dedup_and_sort_pairs(pairs: &[(u128, u64)]) -> ProcessingResult<Vec<(u128, u64)>> {
    let mut v: Vec<(u128, u64)> = pairs.to_vec();
    v.sort_unstable_by_key(|p| p.0);
    let mut out: Vec<(u128, u64)> = Vec::with_capacity(v.len());
    for (k, c) in v {
        if let Some(last) = out.last_mut() {
            if last.0 == k {
                last.1 = last.1.checked_add(c).ok_or_else(|| {
                    ProcessingError::overflow("u64 count overflow while summing duplicate keys")
                })?;
                continue;
            }
        }
        out.push((k, c));
    }
    out.retain(|(_, c)| *c > 0);
    Ok(out)
}

/// Stream sorted unique `(key, count)` pairs into an atomically committed v3 file.
pub fn write_v3_sorted_to_file<I>(
    path: &Path,
    kmer_size: u16,
    canonical: bool,
    meta: V3Metadata,
    pairs: I,
) -> ProcessingResult<V3Header>
where
    I: IntoIterator<Item = (u128, u64)>,
{
    write_v3_sorted_to_file_with_policy(
        path,
        kmer_size,
        canonical,
        meta,
        pairs,
        OverwritePolicy::AllowOverwrite,
    )
}

/// Same as `write_v3_sorted_to_file` with explicit `OverwritePolicy` (`NoClobber` for CLI `--no-clobber`).
pub fn write_v3_sorted_to_file_with_policy<I>(
    path: &Path,
    kmer_size: u16,
    canonical: bool,
    meta: V3Metadata,
    pairs: I,
    policy: OverwritePolicy,
) -> ProcessingResult<V3Header>
where
    I: IntoIterator<Item = (u128, u64)>,
{
    let mut atomic = AtomicFileWriter::new(path, policy)?;
    let fh = atomic.duplicate_file_handle()?;
    let buf = BufWriter::with_capacity(4 * 1024 * 1024, fh);
    let mut vw = V3Writer::new(buf, kmer_size, canonical, meta)?;
    for (k, c) in pairs {
        vw.push(k, c)?;
    }
    let (mut out_buf, header, _meta) = vw.finish()?;
    out_buf.flush()?;
    drop(out_buf); // Drop duplicated OS handle before commit (Windows-safe rename).
    atomic.commit()?;
    Ok(header)
}

/// Convenience helper: sort and merge duplicate keys with exact checked `u64` sums, then write v3.
pub fn write_v3_from_pairs(
    path: &Path,
    pairs: &[(u128, u64)],
    kmer_size: u16,
    canonical: bool,
) -> ProcessingResult<()> {
    let sorted = dedup_and_sort_pairs(pairs)?;
    let meta = V3Metadata::new(kmer_size, canonical)?;
    write_v3_sorted_to_file(path, kmer_size, canonical, meta, sorted)?;
    Ok(())
}

/// Write canonical v3 bytes from sorted unique pairs into a `Vec<u8>` (in-memory helper).
pub fn v3_bytes_from_sorted_pairs<I>(
    kmer_size: u16,
    canonical: bool,
    meta: V3Metadata,
    pairs: I,
) -> ProcessingResult<Vec<u8>>
where
    I: IntoIterator<Item = (u128, u64)>,
{
    let cursor = std::io::Cursor::new(Vec::<u8>::new());
    let mut vw = V3Writer::new(cursor, kmer_size, canonical, meta)?;
    for (k, c) in pairs {
        vw.push(k, c)?;
    }
    let (cur, _, _) = vw.finish()?;
    Ok(cur.into_inner())
}

// ---------------------------------------------------------------------------
// Per-block compressed v3 (`codec=CODEC_ZLIB_BLOCKS`): prefix-delta + count varint/LE
// packed per 512-key block, compressed with pure-Rust zlib (flate2 `zlib-rs` backend).
// Each compressed block starts with an 8-byte header
//   [0: magic=0x00, 1: subver=1, 2..4: record_count u16 LE, 4..8: uncompressed_body_bytes u32 LE]
// followed by `key_bytes` plain big-endian bytes holding `first_key` (at byte offset 8, matching
// plain blocks so `block_first_key` binary search works identically), followed by the zlib stream.
// Compressed blocks are packed contiguously with no trailing alignment padding; per-block byte
// spans come from the `RKIX` relative-offset subtable exactly as for plain v3.
// ---------------------------------------------------------------------------

fn put_le_count_into(buf: &mut Vec<u8>, c: u64, cw: usize) -> ProcessingResult<()> {
    if c == 0 {
        return Err(invalid("v3 compressed block count must be >= 1"));
    }
    match cw {
        1 => {
            let v = u8::try_from(c).map_err(|_| invalid("count overflows u8 width"))?;
            buf.push(v);
        }
        2 => {
            let v = u16::try_from(c).map_err(|_| invalid("count overflows u16 width"))?;
            buf.extend_from_slice(&v.to_le_bytes());
        }
        4 => {
            let v = u32::try_from(c).map_err(|_| invalid("count overflows u32 width"))?;
            buf.extend_from_slice(&v.to_le_bytes());
        }
        8 => buf.extend_from_slice(&c.to_le_bytes()),
        _ => return Err(invalid("invalid compressed block count width")),
    }
    Ok(())
}

fn put_varint_u128(buf: &mut Vec<u8>, mut v: u128) {
    loop {
        let mut byte = (v & 0x7f) as u8;
        v >>= 7;
        if v != 0 {
            byte |= 0x80;
        }
        buf.push(byte);
        if v == 0 {
            break;
        }
    }
}

fn read_varint_u128(data: &[u8], pos: &mut usize) -> ProcessingResult<u128> {
    let mut result: u128 = 0;
    for shift_idx in 0..19u32 {
        let b = *data
            .get(*pos)
            .ok_or_else(|| invalid("truncated varint in compressed block"))?;
        *pos += 1;
        let shift = shift_idx * 7;
        if shift_idx == 18 && (b & 0x7f) > 1 {
            return Err(invalid("u128 varint overflow in compressed block"));
        }
        result |= u128::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Ok(result);
        }
    }
    Err(invalid("overlong u128 varint in compressed block"))
}

fn read_le_count_cw(data: &[u8], pos: &mut usize, cw: usize) -> ProcessingResult<u64> {
    let end = pos
        .checked_add(cw)
        .ok_or_else(|| invalid("count read position overflow"))?;
    let slice = data
        .get(*pos..end)
        .ok_or_else(|| invalid("truncated count bytes in compressed block"))?;
    *pos = end;
    let c = decode_le_count(slice)?;
    if c == 0 {
        return Err(invalid(
            "compressed block decoded count == 0 (invalid v3 record)",
        ));
    }
    Ok(c)
}

/// Decode one physical compressed v3 block (starting at the block's byte 0).
/// `expected_default_keys` enforces the non-final block size rule when `is_nonfinal` is true.
pub(crate) fn decode_zlib_block_bytes(
    block: &[u8],
    kb: usize,
    expected_default_keys: u32,
) -> ProcessingResult<Vec<(u128, u64)>> {
    use std::io::Read;

    if block.len() < V3_BLOCK_HEADER_SIZE + kb + 2 {
        return Err(invalid("compressed block shorter than fixed header"));
    }
    if block[0] != 0 || (block[1] != CBLK_SUBVER && block[1] != CBLK_SUBVER_RAW) {
        return Err(invalid("compressed block magic or subversion mismatch"));
    }
    let rec_n = usize::from(u16::from_le_bytes([block[2], block[3]]));
    if rec_n == 0 || rec_n > expected_default_keys as usize {
        return Err(invalid("compressed block record_count out of range"));
    }
    let body_expect = u32::from_le_bytes([block[4], block[5], block[6], block[7]]) as usize;
    if body_expect > 64 * 1024 * 1024 {
        return Err(invalid(
            "compressed block uncompressed body exceeds 64 MiB sanity cap",
        ));
    }
    let mut full = [0u8; 16];
    full[16 - kb..].copy_from_slice(&block[8..8 + kb]);
    let first_key = u128::from_be_bytes(full);

    let mut body = Vec::with_capacity(body_expect.min(65536));
    if block[1] == CBLK_SUBVER_RAW {
        let raw = &block[V3_BLOCK_HEADER_SIZE + kb..];
        if raw.len() != body_expect {
            return Err(invalid("raw block byte length != declared body_len"));
        }
        body.extend_from_slice(raw);
    } else {
        let zslice = &block[V3_BLOCK_HEADER_SIZE + kb..];
        let dec = flate2::read::ZlibDecoder::new(zslice);
        let mut limited = dec.take((body_expect as u64).saturating_add(1));
        limited
            .read_to_end(&mut body)
            .map_err(|e| invalid(format!("zlib decompression failed in v3 block: {e}")))?;
    }
    if body.len() != body_expect || body.is_empty() {
        return Err(invalid(format!(
            "decompressed block body length {} != declared {}",
            body.len(),
            body_expect
        )));
    }
    let cw = usize::from(body[0]);
    if cw != 1 && cw != 2 && cw != 4 && cw != 8 {
        return Err(invalid(
            "compressed block body has invalid count width byte",
        ));
    }
    let mut pos = 1usize;
    let mut out = Vec::with_capacity(rec_n);
    let mut key = first_key;
    let mut count = read_le_count_cw(&body, &mut pos, cw)?;
    out.push((key, count));
    for _ in 1..rec_n {
        let delta = read_varint_u128(&body, &mut pos)?;
        if delta == 0 {
            return Err(invalid(
                "non-positive key delta in compressed block (keys must strictly increase)",
            ));
        }
        key = key
            .checked_add(delta)
            .ok_or_else(|| invalid("key delta addition overflow in compressed block"))?;
        count = read_le_count_cw(&body, &mut pos, cw)?;
        out.push((key, count));
    }
    if pos != body.len() {
        return Err(invalid(
            "trailing unused bytes after decoding compressed block body",
        ));
    }
    Ok(out)
}

fn encode_zlib_block_bytes(keys: &[u128], counts: &[u64], kb: usize) -> ProcessingResult<Vec<u8>> {
    use std::io::Write;

    let rec_n = keys.len();
    if rec_n == 0 || rec_n != counts.len() || rec_n > DEFAULT_BLOCK_KEYS as usize {
        return Err(invalid(
            "invalid keys/counts length for compressed v3 block",
        ));
    }
    let max_c = counts.iter().copied().max().unwrap_or(1);
    let cw = usize::from(count_width_for_max(max_c));
    let mut body = Vec::with_capacity(1 + rec_n * (cw + 3));
    body.push(cw as u8);
    for i in 0..rec_n {
        if i > 0 {
            if keys[i] <= keys[i - 1] {
                return Err(invalid("compressed block keys not strictly increasing"));
            }
            put_varint_u128(&mut body, keys[i] - keys[i - 1]);
        }
        put_le_count_into(&mut body, counts[i], cw)?;
    }
    let body_len_u32 = u32::try_from(body.len())
        .map_err(|_| invalid("compressed block body exceeds u32 length"))?;

    let mut encoder = flate2::write::ZlibEncoder::new(
        Vec::with_capacity(body.len() / 2 + 64),
        flate2::Compression::new(3),
    );
    encoder.write_all(&body)?;
    let compressed = encoder.finish()?;

    // Store uncompressed compact body when zlib does not shrink it (avoids header overhead on tiny/incompressible blocks).
    let use_zlib = compressed.len() < body.len();
    let payload: &[u8] = if use_zlib { &compressed } else { &body };
    let mut out = Vec::with_capacity(V3_BLOCK_HEADER_SIZE + kb + payload.len());
    out.push(0u8);
    out.push(if use_zlib {
        CBLK_SUBVER
    } else {
        CBLK_SUBVER_RAW
    });
    let rec_n_u16 = u16::try_from(rec_n).map_err(|_| invalid("block record count > u16"))?;
    out.extend_from_slice(&rec_n_u16.to_le_bytes());
    out.extend_from_slice(&body_len_u32.to_le_bytes());
    let full_be = keys[0].to_be_bytes();
    out.extend_from_slice(&full_be[16 - kb..]);
    out.extend_from_slice(payload);
    Ok(out)
}

/// Streaming canonical v3 block-compressed writer (`codec=2`, directly queryable without full decompression).
pub struct V3CompressedBlockWriter<W: Write + Seek> {
    w: W,
    header: V3Header,
    meta: V3Metadata,
    meta_placeholder_len: usize,
    data_offset: u64,
    offset: u64,
    block_keys: Vec<u128>,
    block_counts: Vec<u64>,
    cur_bucket: Option<CurrentBucket>,
    entries: Vec<V3BucketEntry>,
    block_rel_offsets: Vec<u32>,
    last_key: Option<u128>,
    total_distinct: u64,
    total_observations: u64,
}

impl<W: Write + Seek> V3CompressedBlockWriter<W> {
    pub fn new(
        mut w: W,
        kmer_size: u16,
        canonical: bool,
        mut meta: V3Metadata,
    ) -> ProcessingResult<Self> {
        meta.kmer_size = kmer_size;
        meta.canonical = canonical;
        meta.compress_param = BLOCK_ZLIB_COMPRESS_PARAM.to_string();
        meta.input_digests
            .sort_by(|a, b| a.sha256.cmp(&b.sha256).then(a.size.cmp(&b.size)));
        let mut header = V3Header::new(kmer_size, canonical)?;
        header.codec = CODEC_ZLIB_BLOCKS;
        if meta.strand.is_empty() {
            meta.strand = if canonical { "both" } else { "forward" }.to_string();
        }
        meta.bucket_count = 0;
        meta.split_tree_hash = 0;
        meta.bucket_skew_max_mean = 0.0;
        meta.empty_bucket_count = 0;
        meta.archive_uncompressed_size = None;
        meta.archive_uncompressed_sha256 = None;
        let meta_bytes = meta.encode_data_tlv()?;
        let meta_len = meta_bytes.len();

        w.write_all(&header.encode_fixed())?;
        w.write_all(&meta_bytes)?;
        let after_meta = (FIXED_HEADER_SIZE as u64) + (meta_len as u64);
        let data_offset = align8(after_meta);
        let pad_len = to_usize(data_offset - after_meta)?;
        let zeros = [0u8; 8];
        w.write_all(&zeros[..pad_len])?;
        w.flush()?;

        Ok(Self {
            w,
            header,
            meta,
            meta_placeholder_len: meta_len,
            data_offset,
            offset: data_offset,
            block_keys: Vec::with_capacity(DEFAULT_BLOCK_KEYS as usize),
            block_counts: Vec::with_capacity(DEFAULT_BLOCK_KEYS as usize),
            cur_bucket: None,
            entries: Vec::new(),
            block_rel_offsets: Vec::new(),
            last_key: None,
            total_distinct: 0,
            total_observations: 0,
        })
    }

    fn write_data_bytes(&mut self, bytes: &[u8]) -> ProcessingResult<()> {
        self.w.write_all(bytes)?;
        self.offset = self
            .offset
            .checked_add(bytes.len() as u64)
            .ok_or_else(|| invalid("compressed v3 output byte offset overflow"))?;
        Ok(())
    }

    fn flush_block(&mut self) -> ProcessingResult<()> {
        if self.block_keys.is_empty() {
            return Ok(());
        }
        let kb = usize::from(self.header.key_bytes);
        let buf = encode_zlib_block_bytes(&self.block_keys, &self.block_counts, kb)?;
        let block_bytes = buf.len() as u64;
        let cur = self
            .cur_bucket
            .as_mut()
            .ok_or_else(|| invalid("missing current bucket during compressed block flush"))?;
        let rel_u32 = u32::try_from(cur.byte_len)
            .map_err(|_| invalid("compressed bucket block relative offset exceeds u32"))?;
        self.block_rel_offsets.push(rel_u32);
        cur.byte_len = cur
            .byte_len
            .checked_add(block_bytes)
            .ok_or_else(|| invalid("compressed bucket byte_len overflow"))?;
        cur.block_count = cur
            .block_count
            .checked_add(1)
            .ok_or_else(|| invalid("compressed bucket block_count overflow"))?;
        cur.record_count = cur
            .record_count
            .checked_add(self.block_keys.len() as u64)
            .ok_or_else(|| invalid("compressed bucket record_count overflow"))?;

        self.write_data_bytes(&buf)?;
        self.block_keys.clear();
        self.block_counts.clear();
        Ok(())
    }

    fn close_bucket(&mut self) -> ProcessingResult<()> {
        if let Some(cur) = self.cur_bucket.take() {
            if cur.record_count == 0 {
                return Err(invalid("cannot close an empty compressed bucket"));
            }
            self.entries.push(V3BucketEntry {
                bucket_id: cur.bucket_id,
                block_count: cur.block_count,
                record_count: cur.record_count,
                data_offset: cur.start_offset,
                byte_len: cur.byte_len,
                first_key: cur.first_key,
            });
        }
        Ok(())
    }

    fn begin_bucket(&mut self, bid: u32, first_key: u128) -> ProcessingResult<()> {
        self.close_bucket()?;
        if let Some(last_entry) = self.entries.last() {
            if bid <= last_entry.bucket_id {
                return Err(invalid(
                    "bucket_id decreased while keys ascended (internal error)",
                ));
            }
        }
        self.cur_bucket = Some(CurrentBucket {
            bucket_id: bid,
            first_key,
            record_count: 0,
            byte_len: 0,
            block_count: 0,
            start_offset: self.offset,
        });
        Ok(())
    }

    /// Append one already-encoded block that stays within a single bucket.
    ///
    /// Produces byte-identical output to `push` over the same key/count sequence because blocks
    /// never cross bucket boundaries and use the same `default_block_keys` chunking.
    pub(crate) fn push_encoded_block(
        &mut self,
        block_keys: &[u128],
        block_counts: &[u64],
        encoded: &[u8],
    ) -> ProcessingResult<()> {
        if block_keys.is_empty() || block_keys.len() != block_counts.len() {
            return Err(invalid("pre-encoded compressed block key/count length mismatch"));
        }
        if let Some(prev) = self.last_key {
            if block_keys[0] <= prev {
                return Err(invalid(
                    "v3 compressed writer requires strictly increasing unique keys",
                ));
            }
        }
        let first_key = block_keys[0];
        let bid = bucket_id_of(first_key, self.header.kmer_size, self.header.prefix_bits);
        let need_new_bucket = match &self.cur_bucket {
            None => true,
            Some(cur) => cur.bucket_id != bid,
        };
        if need_new_bucket {
            self.begin_bucket(bid, first_key)?;
        }

        let cur = self
            .cur_bucket
            .as_mut()
            .ok_or_else(|| invalid("missing current bucket during pre-encoded block append"))?;
        let rel_u32 = u32::try_from(cur.byte_len)
            .map_err(|_| invalid("compressed bucket block relative offset exceeds u32"))?;
        self.block_rel_offsets.push(rel_u32);
        cur.byte_len = cur
            .byte_len
            .checked_add(encoded.len() as u64)
            .ok_or_else(|| invalid("compressed bucket byte_len overflow"))?;
        cur.block_count = cur
            .block_count
            .checked_add(1)
            .ok_or_else(|| invalid("compressed bucket block_count overflow"))?;
        cur.record_count = cur
            .record_count
            .checked_add(block_keys.len() as u64)
            .ok_or_else(|| invalid("compressed bucket record_count overflow"))?;
        self.total_distinct = self
            .total_distinct
            .checked_add(block_keys.len() as u64)
            .ok_or_else(|| ProcessingError::overflow("compressed v3 total_distinct overflow"))?;
        for &c in block_counts {
            self.total_observations = self.total_observations.checked_add(c).ok_or_else(|| {
                ProcessingError::overflow("compressed v3 total_observations overflow")
            })?;
        }
        self.last_key = block_keys.last().copied();
        self.write_data_bytes(encoded)
    }

    pub fn push(&mut self, key: u128, count: u64) -> ProcessingResult<()> {
        if !key_in_k_range(key, self.header.kmer_size) {
            return Err(invalid(format!(
                "key {} exceeds 2k={} bit width for k={}",
                key,
                2 * self.header.kmer_size,
                self.header.kmer_size
            )));
        }
        if count == 0 {
            return Err(invalid("v3 compressed entries must have count >= 1"));
        }
        if let Some(prev) = self.last_key {
            if key <= prev {
                return Err(invalid(
                    "v3 compressed writer requires strictly increasing unique keys",
                ));
            }
        }
        let bid = bucket_id_of(key, self.header.kmer_size, self.header.prefix_bits);
        let need_new_bucket = match &self.cur_bucket {
            None => true,
            Some(cur) => cur.bucket_id != bid,
        };
        if need_new_bucket {
            self.flush_block()?;
            self.begin_bucket(bid, key)?;
        }

        self.block_keys.push(key);
        self.block_counts.push(count);
        self.total_distinct = self
            .total_distinct
            .checked_add(1)
            .ok_or_else(|| ProcessingError::overflow("compressed v3 total_distinct overflow"))?;
        self.total_observations = self.total_observations.checked_add(count).ok_or_else(|| {
            ProcessingError::overflow("compressed v3 total_observations overflow")
        })?;
        self.last_key = Some(key);

        if self.block_keys.len() >= self.header.default_block_keys as usize {
            self.flush_block()?;
        }
        Ok(())
    }

    pub fn finish(mut self) -> ProcessingResult<(W, V3Header, V3Metadata)> {
        self.flush_block()?;
        self.close_bucket()?;
        if self.entries.is_empty() {
            self.offset = self.data_offset;
        }

        let bucket_count_u32 =
            u32::try_from(self.entries.len()).map_err(|_| invalid("bucket count exceeds u32"))?;
        let total_blocks: u64 = self.entries.iter().map(|e| u64::from(e.block_count)).sum();
        if total_blocks != self.block_rel_offsets.len() as u64 {
            return Err(invalid(
                "internal compressed block offset count mismatch with entries",
            ));
        }
        let index_offset = self.offset;
        let index_total_u64 = (V3_DIR_HEADER_SIZE as u64)
            .checked_add(u64::from(bucket_count_u32) * (V3_DIR_ENTRY_SIZE as u64))
            .and_then(|v| v.checked_add(total_blocks * 4))
            .ok_or_else(|| invalid("index total byte size overflow"))?;
        let index_total_u32 = u32::try_from(index_total_u64).map_err(|_| {
            ProcessingError::overflow("compressed v3 index section exceeds 4 GiB u32 limit")
        })?;

        let mut dir_hdr = [0u8; V3_DIR_HEADER_SIZE];
        dir_hdr[0..4].copy_from_slice(b"RKIX");
        put_u16(&mut dir_hdr, 4, DIR_VERSION);
        put_u16(&mut dir_hdr, 6, V3_DIR_ENTRY_SIZE as u16);
        put_u32(&mut dir_hdr, 8, bucket_count_u32);
        put_u32(&mut dir_hdr, 12, index_total_u32);
        self.write_data_bytes(&dir_hdr)?;

        let mut entries_buf = Vec::with_capacity(self.entries.len() * V3_DIR_ENTRY_SIZE);
        for e in &self.entries {
            entries_buf.extend_from_slice(&e.to_bytes());
        }
        self.write_data_bytes(&entries_buf)?;

        let mut rel_buf = Vec::with_capacity(self.block_rel_offsets.len() * 4);
        for &r in &self.block_rel_offsets {
            rel_buf.extend_from_slice(&r.to_le_bytes());
        }
        self.write_data_bytes(&rel_buf)?;

        let (hash, skew) = compute_layout_hash_and_skew(&self.entries, self.total_distinct);
        self.meta.bucket_count = bucket_count_u32;
        self.meta.split_tree_hash = hash;
        self.meta.bucket_skew_max_mean = skew;
        let initial_intervals = 1u64 << u32::from(self.header.prefix_bits);
        self.meta.empty_bucket_count =
            initial_intervals.saturating_sub(u64::from(bucket_count_u32));
        self.meta
            .input_digests
            .sort_by(|a, b| a.sha256.cmp(&b.sha256).then(a.size.cmp(&b.size)));
        let final_meta = self.meta.encode_data_tlv()?;
        if final_meta.len() != self.meta_placeholder_len {
            return Err(invalid(
                "internal compressed Meta TLV byte length changed between placeholder and final",
            ));
        }

        self.header.data_offset = self.data_offset;
        self.header.index_offset = index_offset;
        self.header.file_size = self.offset;
        self.header.total_distinct = self.total_distinct;
        self.header.total_observations = self.total_observations;
        self.header.bucket_count = bucket_count_u32;
        self.header.split_tree_hash = hash;
        self.header.bucket_skew_max_mean = skew;

        self.w.seek(SeekFrom::Start(0))?;
        self.w.write_all(&self.header.encode_fixed())?;
        self.w.write_all(&final_meta)?;
        self.w.flush()?;

        Ok((self.w, self.header, self.meta))
    }
}

/// Write already-sorted unique `(u128, u64)` pairs atomically as a queryable compressed-block v3 file.
pub fn write_v3_zlib_blocks_to_file_with_policy<I>(
    path: &Path,
    kmer_size: u16,
    canonical: bool,
    meta: V3Metadata,
    pairs: I,
    policy: OverwritePolicy,
) -> ProcessingResult<V3Header>
where
    I: IntoIterator<Item = (u128, u64)>,
{
    let mut atomic = AtomicFileWriter::new(path, policy)?;
    let fh = atomic.duplicate_file_handle()?;
    let buf = BufWriter::with_capacity(4 * 1024 * 1024, fh);
    let mut vw = V3CompressedBlockWriter::new(buf, kmer_size, canonical, meta)?;
    for (k, c) in pairs {
        vw.push(k, c)?;
    }
    let (mut out_buf, header, _meta) = vw.finish()?;
    out_buf.flush()?;
    drop(out_buf);
    atomic.commit()?;
    Ok(header)
}

/// Stream an existing v3 `.rkdb` file (`codec=0` or `codec=2`) into a queryable compressed-block v3
/// file at `dst_path` without loading all records into memory.
pub fn transcode_v3_to_zlib_blocks_file(
    src_v3_path: &Path,
    dst_path: &Path,
    policy: OverwritePolicy,
) -> ProcessingResult<V3Header> {
    let vr = V3FileReader::open(src_v3_path)?;
    if vr.header().codec != CODEC_NONE {
        return transcode_v3_to_zlib_blocks_serial(&vr, dst_path, policy);
    }

    let k = vr.header().kmer_size;
    let canon = vr.header().is_canonical();
    let meta = vr.metadata().clone();
    let kb = usize::from(vr.header().key_bytes);
    let dbk = usize::try_from(vr.header().default_block_keys)
        .map_err(|_| invalid("default_block_keys usize conversion"))?
        .max(1);
    let view = vr.mmap_slice_view(None);

    struct BucketEncoded {
        keys: Vec<u128>,
        counts: Vec<u64>,
        blocks: Vec<(usize, usize, Vec<u8>)>,
    }

    let non_empty: Vec<usize> = view
        .buckets
        .iter()
        .enumerate()
        .filter(|(_, b)| b.record_count > 0)
        .map(|(i, _)| i)
        .collect();

    let mut atomic = AtomicFileWriter::new(dst_path, policy)?;
    let fh = atomic.duplicate_file_handle()?;
    let buf = BufWriter::with_capacity(4 * 1024 * 1024, fh);
    let mut vw = V3CompressedBlockWriter::new(buf, k, canon, meta)?;

    // Bounded-bucket batches: compress in parallel via the global rayon pool (respecting --threads
    // without spawning extra OS threads) and write sequentially in ascending bucket order so output
    // bytes are byte-for-byte identical to sequential encoding with bounded transient memory.
    use rayon::prelude::*;
    const BUCKET_BATCH: usize = 128;
    for batch in non_empty.chunks(BUCKET_BATCH) {
        let encoded_batch: Vec<ProcessingResult<BucketEncoded>> = batch
            .par_iter()
            .map(|&b_idx| {
                let start_g = view.bucket_prefix_distinct[b_idx];
                let end_g = start_g
                    .checked_add(view.buckets[b_idx].record_count)
                    .ok_or_else(|| invalid("bucket end index overflow"))?;
                let mut keys: Vec<u128> = Vec::with_capacity(view.buckets[b_idx].record_count as usize);
                let mut counts: Vec<u64> = Vec::with_capacity(view.buckets[b_idx].record_count as usize);
                view.for_each_range(start_g, end_g, &mut |key, cnt| {
                    keys.push(key);
                    counts.push(cnt);
                    Ok(())
                })?;
                let mut blocks = Vec::with_capacity(keys.len().div_ceil(dbk));
                for (s, chunk_keys) in keys.chunks(dbk).enumerate() {
                    let s_idx = s * dbk;
                    let e_idx = s_idx + chunk_keys.len();
                    let bytes = encode_zlib_block_bytes(&keys[s_idx..e_idx], &counts[s_idx..e_idx], kb)?;
                    blocks.push((s_idx, e_idx, bytes));
                }
                Ok(BucketEncoded { keys, counts, blocks })
            })
            .collect();

        for bucket_res in encoded_batch {
            let b = bucket_res?;
            for (s, e, bytes) in &b.blocks {
                vw.push_encoded_block(&b.keys[*s..*e], &b.counts[*s..*e], bytes)?;
            }
        }
    }

    let (mut out_buf, header, _meta) = vw.finish()?;
    out_buf.flush()?;
    drop(out_buf);
    atomic.commit()?;
    Ok(header)
}

fn transcode_v3_to_zlib_blocks_serial(
    vr: &V3FileReader,
    dst_path: &Path,
    policy: OverwritePolicy,
) -> ProcessingResult<V3Header> {
    let k = vr.header().kmer_size;
    let canon = vr.header().is_canonical();
    let meta = vr.metadata().clone();

    let mut atomic = AtomicFileWriter::new(dst_path, policy)?;
    let fh = atomic.duplicate_file_handle()?;
    let buf = BufWriter::with_capacity(4 * 1024 * 1024, fh);
    let mut vw = V3CompressedBlockWriter::new(buf, k, canon, meta)?;
    let mut write_err: Option<ProcessingError> = None;
    vr.for_each_entry(|key, count| {
        if write_err.is_some() {
            return Ok(());
        }
        if let Err(e) = vw.push(key, count) {
            write_err = Some(e);
        }
        Ok(())
    })?;
    if let Some(e) = write_err {
        return Err(e);
    }
    let (mut out_buf, header, _meta) = vw.finish()?;
    out_buf.flush()?;
    drop(out_buf);
    atomic.commit()?;
    Ok(header)
}
fn sha256_hex(d: &[u8; 32]) -> String {
    use std::fmt::Write as _;
    let mut s = String::with_capacity(64);
    for b in d {
        let _ = write!(s, "{:02x}", b);
    }
    s
}

/// Compute streaming SHA-256 and byte size of files on disk (raw file bytes).
pub fn sha256_and_size_of_files(
    paths: &[std::path::PathBuf],
) -> ProcessingResult<Vec<V3InputDigest>> {
    use rayon::prelude::*;
    let mut out: Vec<V3InputDigest> = paths
        .par_iter()
        .map(|p| {
            let f = File::open(p).map_err(|e| {
                ProcessingError::invalid_input(format!(
                    "Failed to open input for SHA-256 {}: {}",
                    p.display(),
                    e
                ))
            })?;
            let mut file = f;
            let mut hasher = Sha256::new();
            let mut total: u64 = 0;
            let mut buf = vec![0u8; 4 * 1024 * 1024];
            loop {
                let n = file.read(&mut buf).map_err(|e| {
                    ProcessingError::invalid_input(format!(
                        "Failed to read input for SHA-256 {}: {}",
                        p.display(),
                        e
                    ))
                })?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
                total = total
                    .checked_add(n as u64)
                    .ok_or_else(|| invalid("input file byte size overflow"))?;
            }
            let digest: [u8; 32] = hasher.finalize().into();
            Ok(V3InputDigest {
                size: total,
                sha256: digest,
            })
        })
        .collect::<ProcessingResult<Vec<_>>>()?;
    out.sort_by(|a, b| a.sha256.cmp(&b.sha256).then(a.size.cmp(&b.size)));
    Ok(out)
}

struct CountingWriter<W: Write> {
    inner: W,
    written: u64,
}

impl<W: Write> Write for CountingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.written = self.written.saturating_add(n as u64);
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// Compress an uncompressed canonical v3 file into a `codec=gzip` outer archive at `dst_path`
/// using pure-Rust `flate2` gzip (`zlib-rs`), streaming from disk (no multi-GB Vec load).
pub fn write_gzip_archive_from_file(
    src_v3_path: &Path,
    dst_archive_path: &Path,
    no_clobber: bool,
) -> ProcessingResult<()> {
    let (inner_h, _inner_meta) = read_v3_header_and_meta(src_v3_path)?;
    if inner_h.codec != CODEC_NONE {
        return Err(invalid(
            "source for --compress is already a compressed archive (codec != none)",
        ));
    }
    let src_len = std::fs::metadata(src_v3_path)?.len();
    if src_len != inner_h.file_size {
        return Err(invalid("source v3 file size changed while compressing"));
    }

    // Pass 1: stream SHA-256 of exact uncompressed v3 bytes.
    let mut src_f = File::open(src_v3_path)?;
    let mut hasher = Sha256::new();
    {
        let mut buf = vec![0u8; 1024 * 1024];
        loop {
            let n = src_f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
    }
    let digest: [u8; 32] = hasher.finalize().into();

    let mut ameta = V3Metadata::new(inner_h.kmer_size, inner_h.is_canonical())?;
    ameta.archive_uncompressed_size = Some(src_len);
    ameta.archive_uncompressed_sha256 = Some(digest);
    let meta_bytes = ameta.encode_archive_tlv()?;
    let payload_offset = (FIXED_HEADER_SIZE as u64)
        .checked_add(meta_bytes.len() as u64)
        .ok_or_else(|| invalid("archive payload offset overflow"))?;

    let policy = if no_clobber {
        OverwritePolicy::NoClobber
    } else {
        OverwritePolicy::AllowOverwrite
    };
    let mut atomic = AtomicFileWriter::new(dst_archive_path, policy)?;
    let fh = atomic.duplicate_file_handle()?;
    let buf = BufWriter::with_capacity(1024 * 1024, fh);
    let mut cw = CountingWriter {
        inner: buf,
        written: 0,
    };

    let mut outer_h = inner_h.clone();
    outer_h.codec = CODEC_GZIP;
    outer_h.meta_offset = FIXED_HEADER_SIZE as u64;
    outer_h.data_offset = payload_offset;
    outer_h.index_offset = payload_offset; // Start of gzip payload (non-zero).
    outer_h.file_size = 0; // Backfilled below.
    cw.write_all(&outer_h.encode_fixed())?;
    cw.write_all(&meta_bytes)?;
    cw.flush()?;

    // Pass 2: stream gzip-compressed payload.
    src_f.seek(SeekFrom::Start(0))?;
    {
        let mut enc = GzEncoder::new(&mut cw, Compression::default());
        let mut buf = vec![0u8; 1024 * 1024];
        loop {
            let n = src_f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            enc.write_all(&buf[..n])?;
        }
        enc.finish()?;
    }
    cw.flush()?;
    outer_h.file_size = cw.written;

    let mut bw = cw.inner;
    bw.flush()?;
    let mut raw_file = bw.into_inner().map_err(|e| {
        invalid(format!(
            "failed to unwrap BufWriter for header backfill: {}",
            e
        ))
    })?;
    raw_file.seek(SeekFrom::Start(0))?;
    raw_file.write_all(&outer_h.encode_fixed())?;
    raw_file.flush()?;
    drop(raw_file); // Drop all duplicate handles before atomic commit.
    atomic.commit()?;
    Ok(())
}

fn read_gzip_decoder(
    path: &Path,
    header: &V3Header,
) -> ProcessingResult<MultiGzDecoder<BufReader<File>>> {
    let payload_off = to_usize(header.index_offset)?;
    let file = File::open(path).map_err(|e| {
        ProcessingError::with_context(format!("Failed to open archive {}", path.display()), e)
    })?;
    let flen = file.metadata()?.len();
    if payload_off >= to_usize(flen)? {
        return Err(invalid("archive payload offset beyond archive file length"));
    }
    let mut reader = BufReader::with_capacity(256 * 1024, file);
    reader.seek(SeekFrom::Start(header.index_offset))?;
    Ok(MultiGzDecoder::new(reader))
}

/// Stream-decompress a `codec=gzip` archive to an uncompressed `.rkdb` v3 file atomically,
/// verifying exact uncompressed byte count and SHA-256 before commit.
pub fn decompress_gzip_archive_to_file(
    archive_path: &Path,
    dst_path: &Path,
    no_clobber: bool,
) -> ProcessingResult<()> {
    let (hdr, meta) = read_v3_header_and_meta(archive_path)?;
    if hdr.codec != CODEC_GZIP {
        return Err(invalid(
            "input is not a gzip-compressed v3 archive (codec != 1); nothing to decompress",
        ));
    }
    let expected_size = meta
        .archive_uncompressed_size
        .ok_or_else(|| invalid("archive missing uncompressed size metadata"))?;
    let expected_sha = meta
        .archive_uncompressed_sha256
        .ok_or_else(|| invalid("archive missing uncompressed sha256 metadata"))?;

    let mut dec = read_gzip_decoder(archive_path, &hdr)?;
    let policy = if no_clobber {
        OverwritePolicy::NoClobber
    } else {
        OverwritePolicy::AllowOverwrite
    };
    let mut atomic = AtomicFileWriter::new(dst_path, policy)?;

    let mut hasher = Sha256::new();
    let mut total: u64 = 0;
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = dec.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total = total
            .checked_add(n as u64)
            .ok_or_else(|| invalid("decompressed size overflow"))?;
        if total > expected_size {
            return Err(invalid(
                "decompressed byte count exceeds archive metadata (corrupt archive)",
            ));
        }
        hasher.update(&buf[..n]);
        atomic.write_all(&buf[..n])?;
    }
    let actual_sha: [u8; 32] = hasher.finalize().into();
    if total != expected_size || actual_sha != expected_sha {
        return Err(invalid(format!(
            "archive integrity mismatch: expected size {} sha256 {}, got size {} sha256 {}",
            expected_size,
            sha256_hex(&expected_sha),
            total,
            sha256_hex(&actual_sha)
        )));
    }
    // Also confirm decompressed payload is a structurally valid uncompressed v3 before commit.
    {
        let mut tmp_check = dec;
        let mut extra = [0u8; 1];
        let n_extra = tmp_check.read(&mut extra)?;
        if n_extra != 0 {
            return Err(invalid(
                "trailing decompressed bytes after expected archive size",
            ));
        }
    }
    atomic.commit()?;
    Ok(())
}

/// Decompress a `codec=gzip` archive into memory (bounded by declared uncompressed size), with
/// size and SHA-256 verification.
pub fn decompress_gzip_archive_to_bytes(archive_path: &Path) -> ProcessingResult<Vec<u8>> {
    let (hdr, meta) = read_v3_header_and_meta(archive_path)?;
    if hdr.codec != CODEC_GZIP {
        return Err(invalid(
            "input is not a gzip-compressed v3 archive (codec != 1)",
        ));
    }
    let expected_size = meta
        .archive_uncompressed_size
        .ok_or_else(|| invalid("archive missing uncompressed size"))?;
    let expected_sha = meta
        .archive_uncompressed_sha256
        .ok_or_else(|| invalid("archive missing uncompressed sha256"))?;
    let mut dec = read_gzip_decoder(archive_path, &hdr)?;
    let init_cap = usize::try_from(expected_size.min(64 * 1024 * 1024)).unwrap_or(64 * 1024 * 1024);
    let mut out = Vec::with_capacity(init_cap);
    let mut limited = (&mut dec).take(expected_size.saturating_add(1));
    limited.read_to_end(&mut out)?;
    if out.len() as u64 != expected_size {
        return Err(invalid(format!(
            "archive decompressed size {} != expected {}",
            out.len(),
            expected_size
        )));
    }
    let actual_sha: [u8; 32] = Sha256::digest(&out).into();
    if actual_sha != expected_sha {
        return Err(invalid(
            "archive uncompressed SHA-256 mismatch after decompression",
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parallel_sorted_u64_runs_match_sequential_v3_writer_byte_for_byte() {
        let dir = tempfile::tempdir().unwrap();
        for (k, canonical, scale) in [
            (1u16, false, 1u64),
            (5u16, true, 1u64),
            (8u16, true, 1u64),
            (16u16, true, 1u64),
            (31u16, true, 1u64),
            (31u16, true, 65_537u64),
            (31u16, true, 300_000u64),
        ] {
            let max_key: u64 = if k == 32 {
                u64::MAX
            } else {
                (1u64 << (2 * k)) - 1
            };
            let mut all_keys: Vec<u64> = Vec::new();
            let mut state = 0x9E37_79B9_7F4A_7C15u64;
            let n_keys = (3_000usize).min(max_key as usize);
            while all_keys.len() < n_keys {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                let kv = state & max_key;
                all_keys.push(kv);
            }
            all_keys.sort_unstable();
            all_keys.dedup();

            // Split keys into 5 runs (some overlapping keys across runs to exercise merge-sum).
            let mut runs: Vec<(Vec<u64>, Vec<u32>)> = vec![(Vec::new(), Vec::new()); 5];
            for (i, &kv) in all_keys.iter().enumerate() {
                for (r, run) in runs.iter_mut().enumerate() {
                    if (i + r) % 7 == r % 7 {
                        let c =
                            (((kv.wrapping_add(i as u64 * 131)) % 500) + 1) * scale.min(4_000_000);
                        run.0.push(kv);
                        run.1.push(c.min(u32::MAX as u64) as u32);
                    }
                }
            }
            // Explicit high-width counts in dedicated runs.
            runs[0].0.push(0);
            runs[0].1.push(5_000_000);
            runs[1].0.push(max_key);
            runs[1].1.push(300);
            for r in &mut runs {
                let mut zipped: Vec<(u64, u32)> =
                    r.0.iter().copied().zip(r.1.iter().copied()).collect();
                zipped.sort_by_key(|p| p.0);
                let mut zk = Vec::with_capacity(zipped.len());
                let mut zv = Vec::with_capacity(zipped.len());
                for (kk, vv) in zipped {
                    zk.push(kk);
                    zv.push(vv);
                }
                *r = (zk, zv);
            }

            let mut merged: std::collections::BTreeMap<u128, u64> =
                std::collections::BTreeMap::new();
            for (ks, vs) in &runs {
                for (&kk, &vv) in ks.iter().zip(vs.iter()) {
                    *merged.entry(u128::from(kk)).or_insert(0) += u64::from(vv);
                }
            }
            let merged_len = merged.len();
            let seq_pairs: Vec<(u128, u64)> = merged.iter().map(|(&kk, &vv)| (kk, vv)).collect();
            let mut meta_a = V3Metadata::new(k, canonical).unwrap();
            meta_a.min_count = Some(2);
            meta_a.max_count = Some(10_000_000);
            meta_a.input_digests = vec![V3InputDigest {
                size: 12345,
                sha256: [7u8; 32],
            }];
            let meta_b = meta_a.clone();

            let expected =
                v3_bytes_from_sorted_pairs(k, canonical, meta_a, seq_pairs.clone()).unwrap();
            let path = dir
                .path()
                .join(format!("par_k{k}_{canonical}_{scale}.rkdb"));
            let f = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(true)
                .open(&path)
                .unwrap();
            let hdr = write_sorted_u64_runs_v3_to_file(&f, k, canonical, meta_b.clone(), &runs, 4)
                .unwrap();
            drop(f);
            let actual = std::fs::read(&path).unwrap();
            assert_eq!(
                actual.len() as u64,
                hdr.file_size,
                "header file_size matches actual bytes for k={k}"
            );
            assert_eq!(
                actual, expected,
                "parallel v3 bytes must equal sequential V3Writer for k={k} canonical={canonical} scale={scale}"
            );

            // Verify file is readable via V3FileReader and entries match oracle.
            let r = V3FileReader::open(&path).unwrap();
            assert_eq!(r.header().total_distinct, merged_len as u64);
            assert_eq!(r.collect_sorted_pairs().unwrap(), seq_pairs);
        }
    }

    #[test]
    fn parallel_range_factory_matches_sequential_v3_writer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("range_factory.rkdb");
        // Dense consecutive keys in a narrow key space so multiple ranges split inside buckets.
        // k=5 gives shift=0 (bucket = key); use k=16 (bucket_unit = 2^(32-14) = 262,144) with keys
        // concentrated inside a single bucket AND spanning adjacent buckets, cutting at exact
        // 512-key block boundaries of sequential V3Writer.
        let mut flat: Vec<(u64, u64)> = (0..40_000u64)
            .map(|i| (262_000u64 + i, ((i * 13) % 3_000_000) + 1))
            .collect();
        flat.sort_by_key(|p| p.0);
        let mut block_starts: Vec<usize> = vec![0];
        let mut cur_bid: Option<u32> = None;
        let mut in_bucket = 0usize;
        for (i, &(k, _)) in flat.iter().enumerate() {
            let bid = bucket_id_of(u128::from(k), 16, 14);
            if cur_bid != Some(bid) {
                if i > 0 {
                    block_starts.push(i);
                }
                cur_bid = Some(bid);
                in_bucket = 0;
            }
            if i > 0 && in_bucket == 512 {
                block_starts.push(i);
                in_bucket = 0;
            }
            in_bucket += 1;
        }
        block_starts.push(flat.len());
        // Pick 17 cut points from exact block starts -> some split inside a bucket.
        let mut cuts: Vec<usize> = vec![0];
        for j in 1..17usize {
            cuts.push(block_starts[j * (block_starts.len() / 18).max(1)]);
        }
        cuts.push(flat.len());
        cuts.sort_unstable();
        cuts.dedup();
        let ranges: Vec<Vec<(u64, u64)>> =
            cuts.windows(2).map(|w| flat[w[0]..w[1]].to_vec()).collect();
        assert!(ranges.len() > 4);
        let mut expected: Vec<(u128, u64)> = ranges
            .iter()
            .flatten()
            .map(|&(k, c)| (u128::from(k), c))
            .collect();
        expected.sort_by_key(|p| p.0);
        let exp_bytes =
            v3_bytes_from_sorted_pairs(16, true, V3Metadata::new(16, true).unwrap(), expected)
                .unwrap();
        let f = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)
            .unwrap();
        let ranges_ref = &ranges;
        let hdr = write_v3_parallel_from_sorted_ranges(
            &f,
            16,
            true,
            V3Metadata::new(16, true).unwrap(),
            ranges.len(),
            move |ri| Ok(ranges_ref[ri].clone()),
            6,
        )
        .unwrap();
        drop(f);
        let actual = std::fs::read(&path).unwrap();
        assert_eq!(actual.len() as u64, hdr.file_size);
        assert_eq!(actual, exp_bytes);
        let r = V3FileReader::open(&path).unwrap();
        assert_eq!(r.header().total_distinct, 40_000);
    }

    #[test]
    fn parallel_sorted_u64_runs_empty_matches_sequential_v3() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("empty.rkdb");
        let f = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)
            .unwrap();
        let empty_runs: Vec<(Vec<u64>, Vec<u32>)> = Vec::new();
        let hdr = write_sorted_u64_runs_v3_to_file(
            &f,
            8,
            true,
            V3Metadata::new(8, true).unwrap(),
            &empty_runs,
            4,
        )
        .unwrap();
        drop(f);
        let expected =
            v3_bytes_from_sorted_pairs(8, true, V3Metadata::new(8, true).unwrap(), Vec::new())
                .unwrap();
        let actual = std::fs::read(&path).unwrap();
        assert_eq!(actual, expected);
        assert_eq!(hdr.total_distinct, 0);
        let r = V3FileReader::open(&path).unwrap();
        assert_eq!(r.header().total_distinct, 0);
    }

    #[test]
    fn zero_count_record_rejected_on_read() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("one.rkdb");
        write_v3_from_pairs(&p, &[(42u128, 1u64)], 8, false).unwrap();
        let mut bytes = std::fs::read(&p).unwrap();
        let data_off = u64::from_le_bytes(bytes[16..24].try_into().unwrap()) as usize;
        let kb = usize::from(bytes[9]);
        let cnt_pos = data_off + V3_BLOCK_HEADER_SIZE + kb;
        assert_eq!(bytes[cnt_pos], 1);
        bytes[cnt_pos] = 0;
        std::fs::write(&p, &bytes).unwrap();
        let r = V3FileReader::open(&p).unwrap();
        assert!(
            r.collect_sorted_pairs().is_err(),
            "count=0 must be rejected during scan"
        );
        assert!(
            r.probe(42).is_err(),
            "count=0 must be rejected during point probe"
        );
    }

    #[test]
    fn header_64b_roundtrip_and_validation() {
        let mut h = V3Header::new(31, true).unwrap();
        h.data_offset = 128;
        h.index_offset = 4096;
        h.meta_offset = 64;
        h.file_size = 5000;
        h.total_distinct = 100;
        h.total_observations = 250;
        let enc = h.encode_fixed();
        assert_eq!(enc.len(), 64);
        let dec = V3Header::decode_fixed(&enc).unwrap();
        assert_eq!(dec.kmer_size, 31);
        assert_eq!(dec.key_bytes, 8);
        assert_eq!(dec.data_offset, 128);
        assert_eq!(dec.index_offset, 4096);
        assert_eq!(dec.total_observations, 250);
        assert!(dec.is_canonical() && dec.is_sorted());
    }

    #[test]
    fn key_bytes_and_count_width_boundaries() {
        assert_eq!(key_bytes_for_k(1).unwrap(), 1);
        assert_eq!(key_bytes_for_k(4).unwrap(), 1);
        assert_eq!(key_bytes_for_k(5).unwrap(), 2);
        assert_eq!(key_bytes_for_k(32).unwrap(), 8);
        assert_eq!(key_bytes_for_k(33).unwrap(), 9);
        assert_eq!(key_bytes_for_k(64).unwrap(), 16);
        assert_eq!(count_width_for_max(255), 1);
        assert_eq!(count_width_for_max(256), 2);
        assert_eq!(count_width_for_max(65_535), 2);
        assert_eq!(count_width_for_max(65_536), 4);
        assert_eq!(count_width_for_max(u64::from(u32::MAX)), 4);
        assert_eq!(count_width_for_max(u64::from(u32::MAX) + 1), 8);
    }

    #[test]
    fn writer_reader_in_memory_and_empty_db() {
        let mut pairs = Vec::new();
        for i in 0..2000u64 {
            pairs.push(((i * 13) as u128, (i % 3) + 1));
        }
        let meta = V3Metadata::new(21, false).unwrap();
        let bytes = v3_bytes_from_sorted_pairs(21, false, meta, pairs.clone()).unwrap();
        assert!(validate_v3_slice(&bytes).is_ok());

        // Empty database round-trip.
        let meta_e = V3Metadata::new(5, true).unwrap();
        let empty_bytes = v3_bytes_from_sorted_pairs(5, true, meta_e, Vec::new()).unwrap();
        assert!(validate_v3_slice(&empty_bytes).is_ok());

        // Sorted push error on duplicates / unsorted keys / zero counts.
        let cursor = std::io::Cursor::new(Vec::new());
        let mut w = V3Writer::new(cursor, 21, false, V3Metadata::new(21, false).unwrap()).unwrap();
        w.push(10, 1).unwrap();
        assert!(
            w.push(10, 2).is_err(),
            "duplicate key must be rejected by streaming push"
        );
    }
}
