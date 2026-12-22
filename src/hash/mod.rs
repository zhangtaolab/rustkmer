//! Hash table and counting functionality
//!
//! Provides concurrent hash table implementation for efficient k-mer counting
//! with support for overflow storage and memory optimization.

pub mod compact;
pub mod filtering;
pub mod matrix;
pub mod overflow;
pub mod table;

pub use compact::{AddOutcome, CompactError, CompactTable, CountOutcome};
pub use filtering::{CountFilter, CountFilterConfig, FilteringResult};
pub use table::KmerCounter;
