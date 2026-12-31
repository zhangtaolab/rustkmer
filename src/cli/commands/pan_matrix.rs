//! `pan-matrix` subcommand: pairwise shared k-mer / similarity matrix and
//! optional pure-Rust hierarchical clustering across multiple k-mer databases.

use clap::Args;

use crate::database::DbFormatArg;

#[derive(Args, Debug, Clone)]
pub struct PanMatrixArgs {
    /// K-mer database files (`.rkdb` v2/v3/compressed, `.jf`, `.kmc` auto-detected); needs >= 2 inputs (or --file-list)
    #[arg(short = 'i', long = "input", num_args = 1.., value_name = "DB", conflicts_with = "file_list")]
    pub input: Vec<String>,

    /// File listing database paths (one per line; '#' comments and blank lines ignored)
    #[arg(long = "file-list", value_name = "FILE")]
    pub file_list: Vec<String>,

    /// Output matrix file (default: stdout). Existing file returns exit code 3 unless --overwrite
    #[arg(short, long, value_name = "FILE")]
    pub output: Option<String>,

    /// Allow replacing an existing output file (and --tree-output file)
    #[arg(long = "overwrite")]
    pub overwrite: bool,

    /// Entry metric: shared (shared distinct k-mer count), jaccard, weighted-jaccard, or containment (|A∩B|/|A_row|)
    #[arg(long = "metric", default_value = "shared", value_parser = ["shared", "jaccard", "weighted-jaccard", "containment"])]
    pub metric: String,

    /// Only consider k-mers with count >= N in each database
    #[arg(long = "min-count", default_value = "1", value_name = "N")]
    pub min_count: u64,

    /// Normalize keys to canonical form (min(k, revcomp(k))) when reading databases
    #[arg(short = 'C', long)]
    pub canonical: bool,

    /// Comma-separated sample labels in input order (default: database file stem); must match input count and be unique
    #[arg(long = "labels", value_name = "L1,L2,...")]
    pub labels: Option<String>,

    /// Output format: tsv (labeled matrix unless --no-header) or json
    #[arg(short = 'f', long = "format", default_value = "tsv", value_parser = ["tsv", "json"])]
    pub format: String,

    /// TSV only: omit header row and row label column (bare N×N numeric matrix)
    #[arg(long = "no-header")]
    pub no_header: bool,

    /// Run hierarchical clustering on distance (1 - jaccard for metric=shared, else 1 - metric)
    #[arg(long = "cluster")]
    pub cluster: bool,

    /// Hierarchical clustering linkage method (used when --cluster or --tree-output is active)
    #[arg(long = "linkage", default_value = "average", value_parser = ["average", "complete", "single"])]
    pub linkage: String,

    /// Write Newick dendrogram to this file (enables clustering even without --cluster)
    #[arg(long = "tree-output", value_name = "FILE")]
    pub tree_output: Option<String>,

    /// Database container format for input databases (auto sniffs .rkdb, .jf, .kmc by magic/header)
    #[arg(long = "db-format", value_enum, default_value = "auto")]
    pub db_format: DbFormatArg,
}

pub fn execute_pan_matrix(args: &PanMatrixArgs) -> anyhow::Result<()> {
    let _ = args;
    anyhow::bail!("pan-matrix implementation pending");
}
