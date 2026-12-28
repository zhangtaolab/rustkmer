//! Multi-frame pure-Rust Zstandard (`zstd`) streaming decoder backed by `ruzstd`.
//!
//! `ruzstd`'s `StreamingDecoder` decodes a single frame and treats skippable frames as
//! `SkipFrame` header errors. `ZstdMultiFrameReader` wraps a persistent `FrameDecoder`
//! directly so a single buffered reader stream can carry concatenated frames plus
//! skippable frames, while surfacing trailing garbage, truncation, and bad magic numbers
//! as `io::Error` instead of silently stopping after the first frame.

use std::io::{self, BufRead, Read};

use ruzstd::decoding::errors::{FrameDecoderError, ReadFrameHeaderError};
use ruzstd::decoding::{BlockDecodingStrategy, FrameDecoder};

/// Upper bound on zstd window size to reject malicious memory-bomb headers.
/// Standard zstd levels default to windows of 1-8 MiB; 64 MiB is ample for sequence data.
pub const MAX_ZSTD_WINDOW_SIZE: u64 = 64 * 1024 * 1024;

/// Streaming multi-frame zstd decoder reading from any `BufRead` source.
pub struct ZstdMultiFrameReader<R: BufRead> {
    inner: R,
    decoder: FrameDecoder,
    initialized: bool,
}

impl<R: BufRead> ZstdMultiFrameReader<R> {
    /// Wrap an already-buffered reader whose first bytes are expected to be a zstd stream.
    pub fn new(inner: R) -> Self {
        Self {
            inner,
            decoder: FrameDecoder::new(),
            initialized: false,
        }
    }

    fn skip_exact(&mut self, mut len: u64) -> io::Result<()> {
        let mut buf = [0u8; 8192];
        while len > 0 {
            let want = (len as usize).min(buf.len());
            let n = self.inner.read(&mut buf[..want])?;
            if n == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "truncated zstd skippable frame payload",
                ));
            }
            len -= n as u64;
        }
        Ok(())
    }
}

impl<R: BufRead> Read for ZstdMultiFrameReader<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        loop {
            if !self.initialized {
                if self.inner.fill_buf()?.is_empty() {
                    return Ok(0);
                }
                self.decoder.set_max_window_size(MAX_ZSTD_WINDOW_SIZE);
                match self.decoder.init(&mut self.inner) {
                    Ok(()) => {
                        self.initialized = true;
                    }
                    Err(FrameDecoderError::ReadFrameHeaderError(
                        ReadFrameHeaderError::SkipFrame { length, .. },
                    )) => {
                        self.skip_exact(u64::from(length))?;
                        continue;
                    }
                    Err(e) => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("zstd frame header error: {e}"),
                        ));
                    }
                }
            }

            if self.decoder.is_finished() && self.decoder.can_collect() == 0 {
                if self.inner.fill_buf()?.is_empty() {
                    return Ok(0);
                }
                self.initialized = false;
                continue;
            }

            let mut blocks_this_call = 0usize;
            while self.decoder.can_collect() == 0 && !self.decoder.is_finished() {
                self.decoder
                    .decode_blocks(&mut self.inner, BlockDecodingStrategy::UptoBlocks(1))
                    .map_err(|e| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("zstd block decode error: {e}"),
                        )
                    })?;
                blocks_this_call += 1;
                if blocks_this_call > 65_536 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "zstd decoder made no output progress (corrupt stream)",
                    ));
                }
            }

            let n = self.decoder.read(out)?;
            if n > 0 {
                return Ok(n);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn empty_zstd_stream_is_zero_records_not_panic() {
        let mut r = ZstdMultiFrameReader::new(Cursor::new(Vec::new()));
        let mut buf = [0u8; 16];
        assert_eq!(r.read(&mut buf).unwrap(), 0);
    }

    #[test]
    fn bad_magic_is_invalid_data_error() {
        let mut r = ZstdMultiFrameReader::new(Cursor::new(b"NOT_A_ZSTD_STREAM".to_vec()));
        let mut buf = [0u8; 16];
        let err = r.read(&mut buf).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn complete_skippable_frame_only_yields_eof() {
        // Skippable frame magic (0x184D2A50 LE) + u32 LE length + payload.
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&0x184D_2A50u32.to_le_bytes());
        bytes.extend_from_slice(&5u32.to_le_bytes());
        bytes.extend_from_slice(b"hello");
        let mut r = ZstdMultiFrameReader::new(Cursor::new(bytes));
        let mut out = Vec::new();
        r.read_to_end(&mut out).unwrap();
        assert!(out.is_empty());
    }

    #[test]
    fn truncated_skippable_frame_errors_cleanly() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&0x184D_2A51u32.to_le_bytes());
        bytes.extend_from_slice(&100u32.to_le_bytes());
        bytes.extend_from_slice(b"short");
        let mut r = ZstdMultiFrameReader::new(Cursor::new(bytes));
        let mut out = Vec::new();
        let err = r.read_to_end(&mut out).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
    }
}
