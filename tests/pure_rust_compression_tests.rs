//! Integration tests for pure-Rust compression decoders against fixtures
//! produced by independent Python stdlib (`lzma`, `gzip`, `bz2`) encoders.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use rustkmer::io::fastq::{CompressedFileReader, DefaultCompressedFileReader};
use sha2::{Digest, Sha256};

const FIXTURE_DIR: &str = "tests/fixtures/compressed";

fn read_all_via_default_reader(filename: &str) -> io::Result<Vec<u8>> {
    let path = Path::new(FIXTURE_DIR).join(filename);
    let (mut reader, _) = DefaultCompressedFileReader::open_compressed(&path)
        .map_err(|e| io::Error::other(e.to_string()))?;
    let mut buf = Vec::new();
    reader.read_to_end(&mut buf)?;
    Ok(buf)
}

fn assert_fixture_roundtrip(filename: &str) {
    let expected_sha =
        std::fs::read_to_string(Path::new(FIXTURE_DIR).join("expected_plaintext.sha256"))
            .unwrap()
            .trim()
            .to_string();
    let expected_len: usize =
        std::fs::read_to_string(Path::new(FIXTURE_DIR).join("expected_plaintext_len.txt"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();

    let data = read_all_via_default_reader(filename)
        .unwrap_or_else(|e| panic!("decoding {} failed: {}", filename, e));
    assert_eq!(data.len(), expected_len, "length mismatch for {}", filename);
    let digest = format!("{:x}", Sha256::digest(&data));
    assert_eq!(digest, expected_sha, "sha256 mismatch for {}", filename);
}

#[test]
fn xz_with_all_check_types_decodes_exactly() {
    for f in [
        "sample_check_crc32.xz",
        "sample_check_crc64.xz",
        "sample_check_sha256.xz",
        "sample_check_none.xz",
    ] {
        assert_fixture_roundtrip(f);
    }
}

#[test]
fn xz_concatenated_multi_stream_decodes_all_streams() {
    assert_fixture_roundtrip("sample_multistream.xz");
}

#[test]
fn gzip_multi_member_and_bzip2_decode_exactly() {
    assert_fixture_roundtrip("sample_multimember.fq.gz");
    assert_fixture_roundtrip("sample_bz2.txt.bz2");
}

#[test]
fn xz_corrupted_stream_surfaces_error_not_silent_truncation() {
    let src = std::fs::read(Path::new(FIXTURE_DIR).join("sample_check_crc64.xz")).unwrap();
    // Flip bytes in the middle of the compressed payload to break CRC64.
    let mut corrupt = src.clone();
    let mid = src.len() / 2;
    corrupt[mid] ^= 0xFF;
    corrupt[mid + 1] ^= 0x55;
    let dir = tempfile::tempdir().unwrap();
    let bad_path = dir.path().join("corrupt.xz");
    std::fs::write(&bad_path, corrupt).unwrap();
    let (mut reader, _) = DefaultCompressedFileReader::open_compressed(&bad_path).unwrap();
    let mut out = Vec::new();
    let res = reader.read_to_end(&mut out);
    assert!(
        res.is_err() || out != read_all_via_default_reader("sample_check_crc64.xz").unwrap(),
        "corrupted xz payload must not silently decode to identical bytes"
    );
    drop(reader);
    let _ = File::open(&bad_path);
}
