//! Hash table and counting functionality
//!
//! Provides concurrent hash table implementation for efficient k-mer counting
//! with support for overflow storage and memory optimization.

pub mod compact;
pub mod compact_counter;
pub mod filtering;
pub mod local;
pub mod matrix;
pub mod overflow;
pub(crate) mod sha256_fast;
pub mod soa_table;
pub mod table;

pub use filtering::{CountFilter, CountFilterConfig, FilteringResult};
pub use local::LocalKmerCounts;
pub use table::KmerCounter;
