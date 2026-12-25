# Pure-Rust compression test fixtures

Generated with Python stdlib `lzma`, `gzip`, `bz2` (independent C-reference encoders).
Contains `.xz` streams with CRC32/CRC64/SHA-256/None checks, a concatenated two-stream `.xz`, a concatenated two-member `.gz`, and a `.bz2`.
`expected_plaintext.sha256` is the SHA-256 of the exact expected decompressed byte stream.
