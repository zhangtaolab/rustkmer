//! CLI argument definitions for rustkmer
//!
//! Provides command-line argument parsing using clap.

use clap::{ArgGroup, Args as ClapArgs, Parser, Subcommand};

#[derive(Parser)]
#[command(name = "rustkmer")]
#[command(about = "A fast k-mer counting tool for genomic data")]
#[command(version = env!("CARGO_PKG_VERSION"))]
pub struct Args {
    #[command(subcommand)]
    pub command: Commands,
}

fn parse_profile_kmer_length(value: &str) -> Result<u32, String> {
    let parsed = value
        .parse::<u32>()
        .map_err(|_| "k-mer length must be an integer in 1..=64".to_owned())?;
    if (1..=64).contains(&parsed) {
        Ok(parsed)
    } else {
        Err("k-mer length must be in 1..=64".to_owned())
    }
}

fn parse_profile_ploidy(value: &str) -> Result<usize, String> {
    let parsed = value
        .parse::<usize>()
        .map_err(|_| "ploidy must be an integer in 1..=6".to_owned())?;
    if (1..=6).contains(&parsed) {
        Ok(parsed)
    } else {
        Err("ploidy must be in 1..=6".to_owned())
    }
}

#[derive(ClapArgs, Debug, Clone)]
#[command(group(
    ArgGroup::new("hist-source")
        .required(true)
        .multiple(false)
        .args(["database", "input", "file_list"])
))]
pub struct HistogramArgs {
    /// Existing RKDB database (mutually exclusive with -i/--input)
    #[arg(long)]
    pub database: Option<std::path::PathBuf>,

    /// Input sequence files (FASTA/FASTQ, plain/.gz/.bz2/.xz) for direct streaming histogram; requires -k and is mutually exclusive with --database
    #[arg(short = 'i', long = "input", value_name = "FILE", num_args = 1..)]
    pub input: Vec<std::path::PathBuf>,

    /// K-mer size in 1..=256 (required when using -i direct sequence input)
    #[arg(
        short = 'k',
        long = "kmer-length",
        required_unless_present = "database",
        value_parser = crate::cli::common_args::parse_k_1_256
    )]
    pub kmer_length: Option<usize>,

    /// Use canonical k-mers (forward/reverse complement minimum) in -i streaming mode
    #[arg(short = 'C', long = "canonical")]
    pub canonical: bool,

    /// Output two-column `coverage<TAB>frequency` histogram file (existing files are rejected with exit code 3)
    #[arg(short = 'o', long)]
    pub output: std::path::PathBuf,

    /// Database container format for --database (auto sniffs .rkdb v2/v3, .jf, .kmc, .kff by magic/header)
    #[arg(long = "db-format", value_enum, default_value = "auto")]
    pub db_format: crate::database::DbFormatArg,

    /// Read sequence input paths from a list file (one per line; mutually exclusive with --database)
    #[arg(long = "file-list", value_name = "FILE")]
    pub file_list: Vec<std::path::PathBuf>,

    /// Stream sequence input (-i/--input or --file-list) with fixed-memory ntCard sampling to estimate the histogram (no full in-memory k-mer table; compatible with `profile -i`)
    #[arg(long = "approximate")]
    pub approximate: bool,

    /// Sampling bits s for --approximate: subsample k-mers whose hash top s bits are zero (sampling rate 2^-s, default 10 = 1/1024; range 1..=40)
    #[arg(long = "sample-bits", value_parser = clap::value_parser!(u32).range(1..=40))]
    pub sample_bits: Option<u32>,

    /// Resolution bits r for --approximate: multiplicity table uses 2^r buckets (fixed 8*2^r bytes memory, default 24 = 128 MiB; range 12..=28)
    #[arg(long = "resolution-bits", value_parser = clap::value_parser!(u32).range(12..=28))]
    pub resolution_bits: Option<u32>,

    /// Maximum coverage bin emitted in --approximate mode (default 2000; trailing all-zero bins beyond the last nonzero bin are omitted)
    #[arg(long = "max-coverage", value_name = "N")]
    pub max_coverage: Option<u64>,

    /// Worker threads for --approximate parallel sampling (default follows count thread resolution: -t > RUSTKMER_THREADS > RAYON_NUM_THREADS > CPU count; output is identical for any thread count)
    #[arg(short = 't', long = "threads", value_parser = clap::value_parser!(u32).range(1..=1024))]
    pub threads: Option<u32>,
}

#[derive(ClapArgs, Debug, Clone)]
pub struct FastqStatsArgs {
    /// Sequence files to audit in reporting order (FASTA/FASTQ; compression sniffed by magic, format by content; supports .zst, @list, comma lists, stdin -)
    #[arg(short = 'i', long, num_args = 1..)]
    pub input: Vec<std::path::PathBuf>,

    /// Read additional input paths from a list file (one per line; '#' comments and blank lines ignored; relative paths resolve relative to list directory)
    #[arg(long = "file-list", value_name = "FILE")]
    pub file_list: Vec<std::path::PathBuf>,

    /// K-mer length used to count total and valid windows
    #[arg(short = 'k', long, value_parser = parse_profile_kmer_length)]
    pub kmer_length: u32,

    /// Output JSON report file (default refuses existing path with exit code 3; pass --overwrite to atomically replace)
    #[arg(
        short = 'o',
        long,
        help = "New JSON report path. Existing file is rejected with exit code 3 unless --overwrite is passed (atomic temp+rename write)."
    )]
    pub output: std::path::PathBuf,

    /// Atomically overwrite an existing JSON report file (default refuses with exit code 3)
    #[arg(long = "overwrite")]
    pub overwrite: bool,
}

#[derive(ClapArgs, Debug, Clone)]
pub struct LineageAuditArgs {
    /// Existing FASTQ audit JSON produced by fastq-stats
    #[arg(long)]
    pub fastq_stats: std::path::PathBuf,

    /// Existing RKDB database
    #[arg(long)]
    pub database: std::path::PathBuf,

    /// Existing two-column k-mer histogram
    #[arg(long)]
    pub histogram: std::path::PathBuf,

    /// New JSON report file (existing paths are never overwritten)
    #[arg(short = 'o', long)]
    pub output: std::path::PathBuf,

    /// Optional independent check of the FASTQ read count
    #[arg(long)]
    pub expected_reads: Option<u64>,

    /// Optional independent check of the FASTQ base count
    #[arg(long)]
    pub expected_bases: Option<u64>,

    /// Allow a database built with a minimum-count filter (-L): skip strict raw FASTQ window==DB observation equality when DB min count > 1 and compare sampled keys above T=max(2,m_db)
    #[arg(long = "allow-min-count-filter")]
    pub allow_min_count_filter: bool,

    /// Atomically overwrite an existing lineage-audit report file (default refuses with exit code 3 and preserves existing file)
    #[arg(long = "overwrite")]
    pub overwrite: bool,
}

#[derive(ClapArgs, Debug, Clone)]
pub struct ProfileArgs {
    /// Input two-column k-mer histogram (format per --hist-format; '#' comments, blank lines and header rows tolerated)
    #[arg(short = 'i', long)]
    pub input: std::path::PathBuf,

    /// Output directory (new or existing empty directory reusable; non-empty existing returns exit code 3 unless --overwrite)
    #[arg(
        short = 'o',
        long,
        help = "Output report directory. Existing empty directory is reused; non-empty directory returns exit code 3 unless --overwrite is given (applies to both success and low-confidence reports)."
    )]
    pub output_dir: std::path::PathBuf,

    /// K-mer length used for the histogram
    #[arg(short = 'k', long, value_parser = parse_profile_kmer_length)]
    pub kmer_length: u32,

    /// Ploidy supported by the mixture model
    #[arg(short = 'p', long, value_parser = parse_profile_ploidy)]
    pub ploidy: usize,

    /// Topology: 0 = full model, >0 = explicit topology, -1 = all explicit topologies
    #[arg(short = 't', long, default_value_t = 0, allow_hyphen_values = true)]
    pub topology: i32,

    /// Initial haploid effective k-mer coverage lambda0 (positive finite value; NOT the homozygous peak mean depth — for diploid, monoploid effective coverage is half the homozygous peak)
    #[arg(
        long,
        help = "Initial haploid effective k-mer coverage lambda0 (positive finite). Physical meaning: monoploid effective k-mer coverage initial guess, NOT the homozygous (1x homozygous peak) mean depth. Omit for automatic multi-peak multi-start search."
    )]
    pub lambda: Option<f64>,

    /// Initial negative-binomial overdispersion/bias (positive finite value)
    #[arg(long)]
    pub bias: Option<f64>,

    /// Initial repetitiveness in [0,1]
    #[arg(long)]
    pub repetitiveness: Option<f64>,

    /// Exponent for fitting x^exp * frequency
    #[arg(long, default_value_t = 1.0)]
    pub transform_exp: f64,

    /// Exclude higher-coverage rows from fitting (the diagnostic table retains all rows)
    #[arg(long)]
    pub max_kmercov: Option<u64>,

    /// Number of low-coverage trimming/refitting rounds
    #[arg(long, default_value_t = 4)]
    pub rounds: usize,

    /// Rows by which to shift the fitting start in each round
    #[arg(long, default_value_t = 5)]
    pub start_shift: usize,

    /// Number of parallel worker threads for candidate fits (0 = auto CPU count; each candidate fit itself is single-threaded and deterministic so --threads does not change results)
    #[arg(
        long = "threads",
        default_value = "0",
        help = "Number of parallel worker threads for multi-start candidate fits (0 = all CPU cores, default). Selection is deterministic: --threads 1 and --threads 20 produce bit-identical results."
    )]
    pub threads: usize,

    /// Input histogram column format: rk-jf = coverage<TAB>frequency (default), meryl = frequency<TAB>count reversed column order
    #[arg(long = "hist-format", value_enum, default_value_t = crate::profile::histogram::HistFormat::RkJf, help = "Input histogram column order: rk-jf (coverage<TAB>frequency, default) or meryl (frequency<TAB>count reversed order). Reversed columns fed as rk-jf are rejected with exit code 4.")]
    pub hist_format: crate::profile::histogram::HistFormat,

    /// Write the same complete atomic report when grade is low/degenerate and exit with code 8 instead of 6 (does not change grade or files; no legacy alias)
    #[arg(
        long = "write-low-confidence",
        help = "On low/degenerate reliability grade, still write the full atomic report and exit with code 8 instead of 6 (grade and report files unchanged)."
    )]
    pub write_low_confidence: bool,

    /// Treat strong biological prior violations (extreme repetitiveness, extreme het, near-zero unique length) as grade-rejecting rather than advisory high->medium downgrade
    #[arg(long = "strict-bio")]
    pub strict_bio: bool,

    /// Allow atomic replacement of an existing non-empty output directory (default rejects non-empty dirs with exit code 3)
    #[arg(long = "overwrite")]
    pub overwrite: bool,
}

/// Input `.smu` format convention and column layout.
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SmuInputFormat {
    /// Auto: headerless three-column `covB covA freq` (`smu3`) plus official `.smu` files carrying a recognized column header
    #[default]
    #[value(name = "auto")]
    Auto,
    /// Strict headerless three columns: `covB covA freq` (`covB` = minor coverage <= `covA` major coverage, `freq` = pair count)
    #[value(name = "smu3")]
    Smu3,
    /// Official Smudgeplot `.smu`: three columns `covB covA freq` with optional `covB covA freq` header line and `#` comments, OR two columns `cov1 cov2` (one raw coverage pair per line; normalized minor<=major and aggregated)
    #[value(name = "official")]
    Official,
}

#[derive(ClapArgs, Debug, Clone)]
#[command(group(
    ArgGroup::new("smudge-input")
        .required(true)
        .multiple(false)
        .args(["database", "smu"])
))]
pub struct SmudgeplotArgs {
    /// Existing RKDB database used to extract Hamming-1 k-mer pairs
    #[arg(long)]
    pub database: Option<std::path::PathBuf>,

    /// Existing SMU table; column order depends on --input-format (smu3: headerless `covB covA freq`; official: `covB covA freq` with optional header or two-column `cov1 cov2` raw pairs). Column order is minor coverage first, then major coverage, then frequency.
    #[arg(
        long,
        help = "Existing SMU table. Default auto/smu3 columns: covB(=minor) covA(=major) freq (headerless). --input-format official also accepts optional header 'covB covA freq' and two-column raw pairs 'cov1 cov2'."
    )]
    pub smu: Option<std::path::PathBuf>,

    /// SMU input column format: auto, smu3 (headerless covB covA freq) or official (covB covA freq with optional header, or two-column cov1 cov2 raw pairs)
    #[arg(long = "input-format", value_enum, default_value_t = SmuInputFormat::Auto, help = "SMU column format and order: auto | smu3 (headerless covB covA freq, minor then major then freq) | official (covB covA freq with optional header, or 2-col cov1 cov2 pairs). Only applies to --smu.")]
    pub input_format: SmuInputFormat,

    /// Output directory (new or existing empty directory is reusable; non-empty existing directory returns exit code 3 unless --overwrite)
    #[arg(
        short = 'o',
        long,
        help = "Output report directory. Existing empty directory is reused; non-empty directory is rejected with exit code 3 unless --overwrite is given."
    )]
    pub output_dir: std::path::PathBuf,

    /// Minimum canonical k-mer count L; required with --database
    #[arg(short = 'L', long = "lower-count", requires = "database")]
    pub lower_count: Option<u64>,

    /// Automatically estimate the lower-count threshold L from the database's k-mer frequency spectrum (official cutoff heuristic: first local minimum * 1.25, min 10); requires --database and conflicts with -L
    #[arg(
        long = "auto-lower-count",
        requires = "database",
        conflicts_with = "lower_count"
    )]
    pub auto_lower_count: bool,

    /// Maximum allowed sum of the two k-mer counts during pair extraction
    #[arg(long, default_value_t = 1000)]
    pub max_pair_coverage: u64,

    /// Count each physical canonical pair once instead of each oriented pair
    #[arg(long, requires = "database")]
    pub canonical_pairs: bool,

    /// Omit minor coverage 500 for legacy output compatibility (opt-in)
    #[arg(long, requires = "database")]
    pub legacy_exclude_minor_500: bool,

    /// Fixed monoploid coverage; skips the automatic grid unless combined with --refine-lambda
    #[arg(long)]
    pub lambda: Option<f64>,

    /// Refine a supplied --lambda in a small local three-stage neighborhood around the float value (no .trunc())
    #[arg(long = "refine-lambda", requires = "lambda")]
    pub refine_lambda: bool,

    /// Allow replacing an existing non-empty output directory atomically (default rejects non-empty dirs with exit code 3)
    #[arg(long = "overwrite")]
    pub overwrite: bool,

    /// Minimum coverage for the automatic coarse lambda grid
    #[arg(long, default_value_t = 6.0)]
    pub min_coverage: f64,

    /// Maximum coverage for the automatic coarse lambda grid
    #[arg(long, default_value_t = 100.0)]
    pub max_coverage: f64,

    /// Manhattan radius used by deterministic local aggregation
    #[arg(long, default_value_t = 2)]
    pub distance: u32,

    /// Minimum cell frequency eligible for a local peak
    #[arg(long, default_value_t = 1000)]
    pub noise_filter: u64,

    /// Disable masking of the lowest-minor-coverage error band
    #[arg(long)]
    pub no_mask_errors: bool,
}

/// Selectable k-mer counting backend.
///
/// `countengine` is the default and preserves the existing CountEngine path
/// byte-for-byte. `compact` selects the memory-optimal lock-free compact
/// table backend.
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum EngineArg {
    /// Existing CountEngine backend (default)
    #[default]
    Countengine,
    /// Compact lock-free table backend for k <= 32 when --size meets the lsize >= 2k-32 floor (prefix-bucketed writes; otherwise falls back to sharded DashMap with a stderr warning unless --strict-engine is set)
    Compact,
    /// Lex prefix-bucketed budget executor with exact u64 counts and recursive median split (S_max=32768)
    Bucket,
}

#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresetArg {
    /// Align count defaults with KMC (canonical=true, min-count=2; exact u64, no -cs255 saturation)
    Kmc,
    /// Align count defaults with native Jellyfish count (canonical=false unless -C passed, min-count=1)
    Jf,
}

#[derive(Subcommand)]
pub enum Commands {
    /// Convert an RKDB database to a full two-column k-mer histogram
    Histogram(HistogramArgs),

    /// Audit FASTQ reads and count total and valid k-mer windows
    FastqStats(FastqStatsArgs),

    /// Validate FASTQ, RKDB and histogram lineage consistency
    LineageAudit(LineageAuditArgs),

    /// Fit a polyploid k-mer histogram and generate reports and SVG plots
    Profile(ProfileArgs),

    /// Analyze k-mer coverage pairs from RKDB or a three-column SMU table
    Smudgeplot(SmudgeplotArgs),

    /// Estimate lower (L) or legacy upper (U) k-mer count cutoff from a two-column frequency histogram (official smudgeplot cutoff heuristic)
    #[command(name = "smudgeplot-cutoff")]
    SmudgeplotCutoff(crate::cli::commands::smudgeplot_cutoff::SmudgeplotCutoffArgs),

    /// Compute pairwise shared k-mer count or similarity matrix across multiple databases, with optional hierarchical clustering
    #[command(name = "pan-matrix", visible_alias = "shared-matrix")]
    PanMatrix(crate::cli::commands::pan_matrix::PanMatrixArgs),

    /// Compute the k-mer collection (openness) curve across databases
    Collect(crate::cli::commands::collect::CollectArgs),

    /// Compute bounded multi-set k-mer overlap cardinalities across databases
    Overlap(crate::cli::commands::overlap::OverlapArgs),

    /// Count k-mers in sequence files
    Count {
        /// K-mer size (supported range: 1..=256, i.e. 1-256 inclusive; k>64 writes native large-k RKDBK1 container)
        #[arg(short, long, value_parser = crate::cli::common_args::parse_k_1_256)]
        k: usize,

        /// Input sequence files (multiple files like paired-end R1/R2 .fq.gz accepted at once; FASTA/FASTQ plain or .gz/.bz2/.xz/.zst compressed and BAM/SAM auto-detected by magic bytes; each file's reads counted independently per window, never cross-file paired)
        #[arg(short = 'i', long, num_args = 1.., conflicts_with = "directory")]
        input: Vec<String>,

        /// Process all files in directory
        #[arg(long = "directory", short = 'd', conflicts_with = "input")]
        directory: Option<String>,

        /// Select specific files from directory (interactive)
        #[arg(short = 's', long, requires = "directory")]
        select: bool,

        /// Recursive directory search
        #[arg(long, default_value_t = true)]
        recursive: bool,

        /// Disable recursive directory search
        #[arg(long = "no-recursive", conflicts_with = "recursive")]
        no_recursive: bool,

        /// Output file ('-' writes binary/text to stdout; required)
        #[arg(short, long, required = true)]
        output: Option<String>,

        /// Use canonical k-mers (forward/reverse complement)
        #[arg(short = 'C', long)]
        canonical: bool,

        /// Hash table initial capacity hint. With --engine compact for k <= 32 the native compact core requires mapped slots lsize >= 2k-32 (default --size 1000000 supports compact core up to k=26); k > 32 or insufficient --size falls back to sharded DashMap with a stderr warning unless --strict-engine fails it
        #[arg(
            long,
            default_value = "1000000",
            help = "Hash table size (capacity hint). Compact core floor: lsize >= 2k-32 for k <= 32 (default supports compact up to k=26); smaller --size or k > 32 falls back to sharded DashMap with a stderr warning, or errors with --strict-engine."
        )]
        size: usize,

        /// Output format (binary or text)
        #[arg(long, default_value = "binary", value_parser = ["binary", "text"])]
        format: String,

        /// Quiet mode (suppress progress output)
        #[arg(short, long)]
        quiet: bool,

        /// Verbose mode
        #[arg(short, long)]
        verbose: bool,

        /// Show warnings for invalid k-mer characters (default: false)
        #[arg(
            long,
            help = "Display warnings when skipping k-mers with invalid characters"
        )]
        show_warnings: bool,

        /// Retained no-op alias: sorting is enabled by default (decision D-09).
        /// Has no effect; pass --no-sort to disable sorted output.
        #[arg(long, default_value = "true")]
        sort: bool,

        /// Disable sorting of output k-mers (creates unsorted database for faster counting)
        #[arg(long, conflicts_with = "sort")]
        no_sort: bool,

        /// Number of threads for parallel counting (default: all cores).
        ///
        /// Precedence (highest wins): `--threads` beats `RUSTKMER_THREADS`
        /// which beats `RAYON_NUM_THREADS` which beats all available CPU
        /// cores (`num_cpus`). Values < 1 are rejected at validation time.
        #[arg(short = 't', long)]
        threads: Option<usize>,

        /// Minimum k-mer count threshold
        #[arg(short = 'L', long = "min-count")]
        #[arg(alias = "lower-count")]
        #[arg(alias = "low-count")]
        #[arg(help = "Filter out k-mers with count below this threshold")]
        min_count: Option<u64>,

        /// Maximum k-mer count threshold
        #[arg(short = 'U', long = "max-count")]
        #[arg(alias = "upper-count")]
        #[arg(alias = "high-count")]
        #[arg(help = "Filter out k-mers with count above this threshold")]
        max_count: Option<u64>,

        /// Output RKDB binary format version: 3 (default, canonical sorted v3 with exact u64 counts) or 2 (legacy v2 with u32 counts). `count --engine compact` defaults to v2 only when --format-version is omitted; v3 always writes sorted binary output.
        #[arg(long = "format-version", value_parser = clap::value_parser!(u16).range(2..=3))]
        format_version: Option<u16>,

        /// Compatibility preset for count defaults (kmc: canonical + min-count 2; jf: native JF defaults); explicit flags win
        #[arg(long = "preset", value_enum, value_name = "PRESET")]
        preset: Option<PresetArg>,

        /// Write directly queryable per-block compressed RKDB v3 (codec=zlib-blocks; implies v3, cannot combine with --format-version 2 or --engine compact)
        #[arg(long = "compress-blocks")]
        compress_blocks: bool,

        /// Counting backend engine (default: countengine)
        #[arg(long = "engine", value_enum, default_value = "countengine")]
        engine: EngineArg,

        /// Strict memory budget for external bucket counting. Units: KiB/MiB/GiB and K/M/G use 1024 powers; KB/MB/GB use 1000 powers; bare number is bytes; integer N% (1..=100) is percent of min(available RAM, cgroup memory.max). Default budget when omitted on --engine bucket: min(available*0.5, cgroup_max*0.8).
        #[arg(long = "memory", value_name = "SIZE")]
        memory: Option<String>,

        /// Write full external budget/leaf statistics JSON report to this path
        #[arg(long = "memory-report", value_name = "PATH")]
        memory_report: Option<std::path::PathBuf>,

        /// Refuse engine fallback: with --engine compact, error (exit code 4) if compact core capacity floor is unmet instead of falling back to DashMap
        #[arg(long = "strict-engine")]
        strict_engine: bool,

        /// Read additional input sequence paths from a list file (one per line, `#` comments and blank lines ignored; relative paths resolve relative to the list file directory). -i also accepts `@list.txt`, comma-separated lists, and `-` for stdin (at most once).
        #[arg(long = "file-list", value_name = "FILE", conflicts_with = "directory")]
        file_list: Vec<String>,
    },

    /// Query k-mer counts from a database
    Query {
        /// Database file
        database: String,

        /// K-mers to query (multiple values supported)
        #[arg(num_args = 0..)]
        kmers: Vec<String>,

        /// Query k-mers from sequence file
        #[arg(short = 's', long, conflicts_with_all = ["kmers", "batch"])]
        sequence: Option<String>,

        /// Query k-mers from text file (one per line)
        #[arg(short = 'b', long, conflicts_with_all = ["kmers", "sequence"])]
        batch: Option<String>,

        /// Output file (stdout if not specified)
        #[arg(short, long)]
        output: Option<String>,

        /// Interactive mode (queries from stdin)
        #[arg(short, long)]
        interactive: bool,

        /// Force pre-loading of database file into memory (default: off; all modes use non-preloaded mmap/disk/index lookup unless -l/--load is given)
        #[arg(short, long)]
        load: bool,

        /// Disable pre-loading of database file into memory (now the default for all modes; -L short flag prints a deprecation warning, use --no-load)
        #[arg(short = 'L', long, conflicts_with = "load")]
        no_load: bool,

        /// Only output k-mers with count > 0
        #[arg(long = "only-present")]
        only_present: bool,

        /// Output format (tsv: key\\tcount; plain: count column; json: JSON array; csv: key,count CSV)
        #[arg(short = 'f', long = "format", default_value = "tsv", value_parser = ["tsv", "plain", "json", "csv"])]
        format: String,

        /// Policy for invalid tokens (length != k or non-ACGT/N): zero (emit 0), error (rc=4, empty stdout), skip
        #[arg(long = "invalid-key-policy", default_value = "zero", value_parser = ["zero", "error", "skip"])]
        invalid_key_policy: String,

        /// In -s sequence mode, output each distinct valid k-mer at most once
        #[arg(long = "unique-keys")]
        unique_keys: bool,

        /// Database container format (auto sniffs .rkdb v2/v3, .jf, .kmc by magic/header)
        #[arg(long = "db-format", value_enum, default_value = "auto")]
        db_format: crate::database::DbFormatArg,

        /// Per-read hit-rate mode over FASTA/FASTQ records: output read_id, total_valid_windows, matched_windows, matched_fraction, mean_count per record (requires -s or a single positional sequence file, or --file-list; supports tsv/json/csv)
        #[arg(long = "per-read")]
        per_read: bool,

        /// Minimum database count for a window to count as matched in --per-read mode (default 1 = present in DB)
        #[arg(long = "per-read-min-count", default_value = "1", value_name = "N")]
        per_read_min_count: u64,

        /// Read sequence input paths from a list file for --per-read (one per line; '#' comments and blank lines ignored; relative paths resolve relative to list file directory)
        #[arg(long = "file-list", value_name = "FILE")]
        file_list: Vec<String>,
    },

    /// Dump k-mer database to text format or k-mer FASTA (non-lossless sequence-level export)
    Dump {
        /// Database file
        database: String,

        /// Output file
        #[arg(short, long)]
        output: Option<String>,

        /// Database container format (auto sniffs .rkdb v2/v3, .jf, .kmc by magic/header)
        #[arg(long = "db-format", value_enum, default_value = "auto")]
        db_format: crate::database::DbFormatArg,

        /// Output format: text (`seq<TAB>count` with headers, inspectable) or fasta (Jellyfish-compatible `>count` then sequence per k-mer). FASTA export is for sequence alignment/inspection and is NOT lossless for count re-ingestion; use `convert` for lossless round-trips.
        #[arg(short = 'f', long = "format", default_value = "text", value_parser = ["text", "fasta"])]
        format: String,
    },

    /// Fuzzy query with wildcard support and mutation tolerance
    FuzzyQuery {
        /// Database file
        database: String,

        /// Query string (may contain 'N' wildcards)
        query: String,

        /// Maximum Hamming distance for mutations
        #[arg(short = 'm', long, default_value = "0")]
        mutations: usize,

        /// Maximum number of variants to generate
        #[arg(short = 'M', long, default_value = "10000")]
        max_variants: usize,

        /// Batch size for processing variants
        #[arg(short = 'b', long, default_value = "1000")]
        batch_size: usize,

        /// Output format
        #[arg(short = 'f', long, default_value = "table", value_parser = ["table", "json", "tsv", "csv"])]
        format: String,

        /// Output file
        #[arg(short, long)]
        output: Option<String>,

        /// Enable verbose output
        #[arg(short = 'v', long)]
        verbose: bool,

        /// Suppress non-error output
        #[arg(short = 'q', long)]
        quiet: bool,

        /// Show performance profiling
        #[arg(long)]
        profile: bool,

        /// Position-specific mutations (e.g., "3,4,5:2" or "3,4,5:2;6,7:1")
        #[arg(long = "position-mutations")]
        position_mutations: Option<String>,
    },

    /// Batch fuzzy queries from file
    FuzzyQueryBatch {
        /// Database file
        database: String,

        /// File containing queries (one per line)
        #[arg(short = 's', long)]
        sequence: String,

        /// Default maximum Hamming distance for mutations
        #[arg(long, default_value = "0")]
        default_mutations: usize,

        /// Default maximum number of variants to generate
        #[arg(long, default_value = "10000")]
        default_max_variants: usize,

        /// Batch size for processing queries
        #[arg(short = 'b', long, default_value = "100")]
        batch_size: usize,

        /// Output format
        #[arg(short = 'f', long, default_value = "table", value_parser = ["table", "json", "tsv", "csv"])]
        format: String,

        /// Output file
        #[arg(short, long)]
        output: Option<String>,

        /// Enable verbose output
        #[arg(short = 'v', long)]
        verbose: bool,

        /// Suppress non-error output
        #[arg(short = 'q', long)]
        quiet: bool,

        /// Show progress bar
        #[arg(long, default_value = "true")]
        progress: bool,

        /// Stop on first error (returns exit code 4 on first failed query)
        #[arg(long)]
        fail_fast: bool,

        /// Allow partial results without failing (exit code 0 and batch_metadata.status="partial")
        #[arg(long = "allow-partial")]
        allow_partial: bool,

        /// Include header row in CSV/TSV output
        #[arg(long)]
        include_headers: bool,
    },

    /// Merge multiple RKDB databases
    Merge(crate::cli::commands::merge::MergeArgs),

    /// Evaluate a set-algebra expression tree over RKDB databases (and inline count(...) leaves)
    Algebra(crate::cli::commands::algebra::AlgebraArgs),

    /// Filter or transform one RKDB database with unary threshold/arithmetic stages
    Filter(crate::cli::commands::filter::FilterArgs),

    /// Convert between RKDB v2 and v3, or compress/decompress v3 archives
    Convert(crate::cli::commands::convert::ConvertArgs),

    /// Show RKDB v2/v3 metadata and v3 provenance information
    Info(crate::cli::commands::info::InfoArgs),

    /// Calculate statistics for a k-mer database
    Stats {
        /// Database file
        database: String,

        /// Output format (text, json, csv, tsv)
        #[arg(short = 'f', long, default_value = "text", value_parser = ["text", "json", "csv", "tsv"])]
        format: String,

        /// Output file (stdout if not specified)
        #[arg(short, long)]
        output: Option<String>,

        /// Include detailed frequency distribution
        #[arg(long)]
        detailed: bool,

        /// Maximum bins for frequency distribution
        #[arg(long, default_value = "1000")]
        max_bins: usize,

        /// Use approximate median (faster, less memory)
        #[arg(long)]
        approximate: bool,

        /// Enable progress reporting for large databases
        #[arg(short, long)]
        progress: bool,

        /// Split output to separate files (basic stats and frequency distribution)
        #[arg(long)]
        split_output: bool,

        /// Output file for frequency distribution (required when --split-output is used)
        #[arg(long, required_if_eq("split_output", "true"))]
        freq_output: Option<String>,

        /// Database container format (auto sniffs .rkdb v2/v3, .jf, .kmc by magic/header)
        #[arg(long = "db-format", value_enum, default_value = "auto")]
        db_format: crate::database::DbFormatArg,
    },

    /// Efficient prefix-based k-mer query for sorted databases
    PrefixQuery {
        /// Database file
        database: String,

        /// Sequence pattern to match (prefix or hybrid format like ATAC{N5}ACAC)
        #[arg(short = 'p', long, default_value = "")]
        pattern: String,

        /// Explicit prefix sequence (alternative to pattern)
        #[arg(short = 'x', long, conflicts_with = "pattern")]
        prefix: Option<String>,

        /// Enable hybrid search mode for patterns with internal wildcards
        #[arg(long, requires = "pattern")]
        hybrid: bool,

        /// Output format (table, json, csv, tsv)
        #[arg(short = 'f', long, default_value = "table", value_parser = ["table", "json", "csv", "tsv"])]
        format: String,

        /// Output file (stdout if not specified)
        #[arg(short = 'o', long)]
        output: Option<String>,

        /// Enable verbose output
        #[arg(short = 'v', long)]
        verbose: bool,

        /// Suppress non-error output
        #[arg(short = 'q', long)]
        quiet: bool,

        /// Show performance profiling
        #[arg(long = "profile")]
        profile: bool,

        /// Minimum count threshold
        #[arg(short = 'L', long = "min-count")]
        min_count: Option<u64>,

        /// Maximum count threshold
        #[arg(short = 'U', long = "max-count")]
        max_count: Option<u64>,
    },
    /// Filter, trim, or hard-mask reads against a reference k-mer database (kmc_tools filter semantics)
    FilterReads(crate::cli::commands::filter_reads::FilterReadsArgs),
}

// Filtering helper functions for the Count command
impl Commands {
    /// Apply a compatibility `--preset` to `count` defaults; explicit flags win.
    ///
    /// No-op (no field writes, no stderr output) when `--preset` is absent so
    /// default invocations remain byte-identical in behavior and output.
    #[allow(clippy::print_stderr)]
    pub fn apply_preset(&mut self) {
        let Commands::Count {
            preset,
            canonical,
            min_count,
            ..
        } = self
        else {
            return;
        };
        match preset {
            None => {}
            Some(PresetArg::Kmc) => {
                if !*canonical {
                    *canonical = true;
                }
                if min_count.is_none() {
                    *min_count = Some(2);
                }
                eprintln!(
                    "Preset 'kmc': canonical=true, min-count=2 applied where not explicitly set; exact u64 counts kept (KMC default -cs 255 counter saturation is NOT applied because --max-count filters rather than saturates; pass --max-count 255 to filter). Output container and overwrite behavior unchanged."
                );
            }
            Some(PresetArg::Jf) => {
                if min_count.is_none() {
                    *min_count = Some(1);
                }
                eprintln!(
                    "Preset 'jf': native Jellyfish count defaults aligned (min-count=1, canonical={} unless -C is passed); hash capacity auto-selected (Jellyfish mandatory -s is optional in rustkmer). Output container and overwrite behavior unchanged.",
                    *canonical
                );
            }
        }
    }

    /// Create a count filter from the command parameters
    ///
    /// # Returns
    /// Option<CountFilter> for the filtering parameters
    pub fn create_count_filter(&self) -> Option<crate::hash::CountFilter> {
        match self {
            Commands::Count {
                min_count,
                max_count,
                ..
            } => {
                if min_count.is_some() || max_count.is_some() {
                    Some(crate::hash::CountFilter::new(*min_count, *max_count))
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    /// Validate filtering parameters for the Count command
    ///
    /// # Returns
    /// Result<(), Vec<String>> with validation errors if any
    pub fn validate_filtering(&self) -> Result<(), Vec<String>> {
        match self {
            Commands::Count {
                min_count,
                max_count,
                ..
            } => {
                let mut errors = Vec::new();

                if let Some(min) = min_count {
                    if *min == 0 {
                        // Allow min_count = 0, which includes all k-mers
                        // but warn that it includes all k-mers
                    }
                }

                if let Some(max) = max_count {
                    if *max == 0 {
                        errors.push("Maximum count must be positive".to_string());
                    }
                }

                if let (Some(min), Some(max)) = (min_count, max_count) {
                    if min > max {
                        errors.push("Minimum count cannot exceed maximum count".to_string());
                    }
                }

                if errors.is_empty() {
                    Ok(())
                } else {
                    Err(errors)
                }
            }
            _ => Ok(()),
        }
    }

    /// Check if filtering is enabled for this command
    ///
    /// # Returns
    /// true if filtering parameters are specified
    pub fn has_filtering(&self) -> bool {
        match self {
            Commands::Count {
                min_count,
                max_count,
                ..
            } => min_count.is_some() || max_count.is_some(),
            _ => false,
        }
    }

    /// Validate input parameters for the Count command
    ///
    /// # Returns
    /// Result<(), Vec<String>> with validation errors if any
    pub fn validate_input(&self) -> Result<(), Vec<String>> {
        match self {
            Commands::Count {
                input,
                file_list,
                directory,
                k,
                threads,
                ..
            } => {
                let mut errors = Vec::new();

                // Check if either input files, file-list, or directory is provided
                if input.is_empty() && directory.is_none() && file_list.is_empty() {
                    errors.push(
                        "Either input files (-i) or directory (-d) must be specified".to_string(),
                    );
                }

                // Validate k-mer size
                if *k == 0 || *k > 256 {
                    errors.push("K-mer size must be in 1..=256 (between 1 and 256)".to_string());
                }

                // Validate thread count (D-07: reject --threads < 1; mirrors
                // InvalidKmerSize collect-then-fail style)
                if threads.is_some_and(|t| t < 1) {
                    errors.push("--threads must be >= 1".to_string());
                }

                if errors.is_empty() {
                    Ok(())
                } else {
                    Err(errors)
                }
            }
            _ => Ok(()),
        }
    }

    /// Check if directory processing is enabled
    ///
    /// # Returns
    /// true if directory parameter is specified
    pub fn is_directory_mode(&self) -> bool {
        match self {
            Commands::Count { directory, .. } => directory.is_some(),
            _ => false,
        }
    }

    /// Get directory path if directory mode is enabled
    ///
    /// # Returns
    /// Option<&str> with the directory path
    pub fn get_directory(&self) -> Option<&str> {
        match self {
            Commands::Count { directory, .. } => directory.as_deref(),
            _ => None,
        }
    }

    /// Check if interactive file selection is enabled
    ///
    /// # Returns
    /// true if select parameter is specified
    pub fn is_select_mode(&self) -> bool {
        match self {
            Commands::Count { select, .. } => *select,
            _ => false,
        }
    }

    /// Check if recursive directory search is enabled
    ///
    /// # Returns
    /// true if recursive parameter is specified
    pub fn is_recursive(&self) -> bool {
        match self {
            Commands::Count { recursive, .. } => *recursive,
            _ => false,
        }
    }
}
