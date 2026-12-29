//! Native large k-mer (`k = 65..=256`) support.
//!
//! `k <= 64` k-mers fit in a right-aligned 2-bit `u128` and use the existing
//! `.rkdb` v2/v3 containers unchanged. `k > 64` runs on a separate clean path
//! backed by [`BigKmer`] (`[u64; 8]`, 512 bits for `k = 256`) and a self-contained
//! sorted binary container (`RKDBK1\0\0`) that is memory-mappable and binary
//! searchable over fixed-stride `(key, u64 count)` records.

pub mod count;
pub mod kmer;
pub mod store;

pub use count::{execute_largek_count, merge_largek_databases};
pub use kmer::{revcomp_bits, BigKNtCardSampler, BigKmer, BigKmerScanner};
pub use store::{
    write_largek_db, LargeKReader, LARGEK_FORMAT_VERSION, LARGEK_HEADER_LEN, LARGEK_MAGIC,
};
