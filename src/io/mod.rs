//! Input/output operations
//!
//! Provides file parsing, memory-mapped file operations, and file discovery for genomic data.

pub mod atomic;
pub mod bam;
pub mod discovery;
pub mod fasta;
pub mod fastq;
pub mod input_specs;
pub mod mmap;
pub mod sequence_stream;
pub mod system_info;
pub mod zstd;
