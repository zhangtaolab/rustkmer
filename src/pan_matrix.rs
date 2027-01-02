//! Pure-Rust pairwise k-mer matrix computation and hierarchical clustering.

use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::io::{self, Write};

use rayon::prelude::*;
use serde_json::{json, Value};

/// Supported matrix entry metrics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatrixMetric {
    Shared,
    Jaccard,
    WeightedJaccard,
    Containment,
}

impl MatrixMetric {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "shared" => Some(Self::Shared),
            "jaccard" => Some(Self::Jaccard),
            "weighted-jaccard" => Some(Self::WeightedJaccard),
            "containment" => Some(Self::Containment),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Shared => "shared",
            Self::Jaccard => "jaccard",
            Self::WeightedJaccard => "weighted-jaccard",
            Self::Containment => "containment",
        }
    }

    pub fn is_weighted(self) -> bool {
        matches!(self, Self::WeightedJaccard)
    }
}

/// Supported agglomerative linkage methods.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkageMethod {
    Average,
    Complete,
    Single,
}

impl LinkageMethod {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "average" => Some(Self::Average),
            "complete" => Some(Self::Complete),
            "single" => Some(Self::Single),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Average => "average",
            Self::Complete => "complete",
            Self::Single => "single",
        }
    }
}

/// Sorted, deduplicated retained keys (or `(key, count)` weights) for one database.
#[derive(Debug, Clone)]
pub enum KeyCollection {
    U64(Vec<u64>),
    U128(Vec<u128>),
    WeightedU64(Vec<(u64, u128)>),
    WeightedU128(Vec<(u128, u128)>),
}

/// Two-pointer merge statistics between two sorted collections.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PairStats {
    pub intersection: u128,
    pub sum_min: u128,
    pub sum_max: u128,
}

impl KeyCollection {
    /// Build a sorted collection from raw `(key, count)` items.
    ///
    /// Items are filtered by `count >= min_count`, optionally canonicalized with
    /// `revcomp` (`min(kmer, revcomp(kmer))`) when `canonical` is true, and then
    /// merged into unique keys (summing counts in `u128` when `weighted`).
    pub fn from_pairs<I, F>(
        items: I,
        k: u16,
        min_count: u64,
        canonical: bool,
        weighted: bool,
        revcomp: F,
    ) -> Self
    where
        I: IntoIterator<Item = (u128, u64)>,
        F: Fn(u128) -> u128,
    {
        let key_of = |key: u128| -> u128 {
            if canonical {
                key.min(revcomp(key))
            } else {
                key
            }
        };
        if weighted {
            if k <= 32 {
                let mut raw: Vec<(u64, u128)> = items
                    .into_iter()
                    .filter(|(_, c)| *c >= min_count)
                    .map(|(kmer, c)| (key_of(kmer) as u64, u128::from(c)))
                    .collect();
                raw.sort_unstable_by_key(|p| p.0);
                Self::WeightedU64(merge_weighted_u64(raw))
            } else {
                let mut raw: Vec<(u128, u128)> = items
                    .into_iter()
                    .filter(|(_, c)| *c >= min_count)
                    .map(|(kmer, c)| (key_of(kmer), u128::from(c)))
                    .collect();
                raw.sort_unstable_by_key(|p| p.0);
                Self::WeightedU128(merge_weighted_u128(raw))
            }
        } else if k <= 32 {
            let mut keys: Vec<u64> = items
                .into_iter()
                .filter(|(_, c)| *c >= min_count)
                .map(|(kmer, _)| key_of(kmer) as u64)
                .collect();
            keys.sort_unstable();
            keys.dedup();
            Self::U64(keys)
        } else {
            let mut keys: Vec<u128> = items
                .into_iter()
                .filter(|(_, c)| *c >= min_count)
                .map(|(kmer, _)| key_of(kmer))
                .collect();
            keys.sort_unstable();
            keys.dedup();
            Self::U128(keys)
        }
    }

    /// Retained distinct key count `n_i`.
    pub fn len(&self) -> usize {
        match self {
            Self::U64(v) => v.len(),
            Self::U128(v) => v.len(),
            Self::WeightedU64(v) => v.len(),
            Self::WeightedU128(v) => v.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Distinct retained keys as `u128` in sorted order, independent of the
    /// underlying representation (weighted variants drop their counts). Used by
    /// `collect` to build the incremental union without re-streaming databases.
    pub fn to_keys_u128(&self) -> Vec<u128> {
        match self {
            Self::U64(v) => v.iter().map(|&k| u128::from(k)).collect(),
            Self::U128(v) => v.clone(),
            Self::WeightedU64(v) => v.iter().map(|&(k, _)| u128::from(k)).collect(),
            Self::WeightedU128(v) => v.iter().map(|&(k, _)| k).collect(),
        }
    }

    /// Intersection size and weighted min/max sums over sorted keys.
    pub fn pair_stats(&self, other: &Self) -> PairStats {
        match (self, other) {
            (Self::U64(a), Self::U64(b)) => unweighted_stats(a, b),
            (Self::U128(a), Self::U128(b)) => unweighted_stats(a, b),
            (Self::WeightedU64(a), Self::WeightedU64(b)) => weighted_stats(a, b),
            (Self::WeightedU128(a), Self::WeightedU128(b)) => weighted_stats(a, b),
            // Collections in one matrix always share representation and weighting.
            _ => PairStats::default(),
        }
    }
}

fn merge_weighted_u64(raw: Vec<(u64, u128)>) -> Vec<(u64, u128)> {
    let mut out: Vec<(u64, u128)> = Vec::with_capacity(raw.len());
    for (k, c) in raw {
        if let Some(last) = out.last_mut() {
            if last.0 == k {
                last.1 = last.1.saturating_add(c);
                continue;
            }
        }
        out.push((k, c));
    }
    out
}

fn merge_weighted_u128(raw: Vec<(u128, u128)>) -> Vec<(u128, u128)> {
    let mut out: Vec<(u128, u128)> = Vec::with_capacity(raw.len());
    for (k, c) in raw {
        if let Some(last) = out.last_mut() {
            if last.0 == k {
                last.1 = last.1.saturating_add(c);
                continue;
            }
        }
        out.push((k, c));
    }
    out
}

fn unweighted_stats<K: Copy + Ord>(a: &[K], b: &[K]) -> PairStats {
    let (mut i, mut j) = (0usize, 0usize);
    let mut inter = 0u128;
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            Ordering::Less => i += 1,
            Ordering::Greater => j += 1,
            Ordering::Equal => {
                inter += 1;
                i += 1;
                j += 1;
            }
        }
    }
    PairStats {
        intersection: inter,
        sum_min: 0,
        sum_max: 0,
    }
}

fn weighted_stats<K: Copy + Ord>(a: &[(K, u128)], b: &[(K, u128)]) -> PairStats {
    let (mut i, mut j) = (0usize, 0usize);
    let mut stats = PairStats::default();
    while i < a.len() && j < b.len() {
        match a[i].0.cmp(&b[j].0) {
            Ordering::Less => {
                stats.sum_max = stats.sum_max.saturating_add(a[i].1);
                i += 1;
            }
            Ordering::Greater => {
                stats.sum_max = stats.sum_max.saturating_add(b[j].1);
                j += 1;
            }
            Ordering::Equal => {
                stats.intersection += 1;
                stats.sum_min = stats.sum_min.saturating_add(a[i].1.min(b[j].1));
                stats.sum_max = stats.sum_max.saturating_add(a[i].1.max(b[j].1));
                i += 1;
                j += 1;
            }
        }
    }
    for item in &a[i..] {
        stats.sum_max = stats.sum_max.saturating_add(item.1);
    }
    for item in &b[j..] {
        stats.sum_max = stats.sum_max.saturating_add(item.1);
    }
    stats
}

/// Numeric matrix cells: integers for `shared`, floats for similarity metrics.
#[derive(Debug, Clone, PartialEq)]
pub enum MatrixValues {
    Counts(Vec<Vec<u64>>),
    Floats(Vec<Vec<f64>>),
}

/// Pairwise matrix plus the symmetric distance matrix used for clustering.
#[derive(Debug, Clone)]
pub struct ComputedMatrix {
    pub values: MatrixValues,
    pub distances: Vec<Vec<f64>>,
    pub distance_label: &'static str,
}

fn union_count(ni: usize, nj: usize, inter: u128) -> u128 {
    (ni as u128)
        .saturating_add(nj as u128)
        .saturating_sub(inter)
}

fn jaccard_from_stats(ni: usize, nj: usize, inter: u128) -> f64 {
    let union = union_count(ni, nj, inter);
    if union == 0 {
        0.0
    } else {
        inter as f64 / union as f64
    }
}

/// Compute the symmetric pairwise matrix and clustering distance matrix in parallel.
pub fn compute_matrix(collections: &[KeyCollection], metric: MatrixMetric) -> ComputedMatrix {
    let n = collections.len();
    let index_pairs: Vec<(usize, usize)> = (0..n)
        .flat_map(|i| ((i + 1)..n).map(move |j| (i, j)))
        .collect();

    let pair_results: Vec<((usize, usize), PairStats)> = index_pairs
        .par_iter()
        .map(|&(i, j)| ((i, j), collections[i].pair_stats(&collections[j])))
        .collect();

    let mut counts = if metric == MatrixMetric::Shared {
        Some(vec![vec![0u64; n]; n])
    } else {
        None
    };
    let mut floats = if metric == MatrixMetric::Shared {
        None
    } else {
        Some(vec![vec![0.0f64; n]; n])
    };
    let mut distances = vec![vec![0.0f64; n]; n];

    let ni_vec: Vec<usize> = collections.iter().map(KeyCollection::len).collect();
    for (i, &ni) in ni_vec.iter().enumerate() {
        if let Some(c) = counts.as_mut() {
            c[i][i] = ni as u64;
        } else if let Some(f) = floats.as_mut() {
            f[i][i] = 1.0;
        }
    }

    for ((i, j), st) in pair_results {
        let inter_u64 = u64::try_from(st.intersection).unwrap_or(u64::MAX);
        if let Some(c) = counts.as_mut() {
            c[i][j] = inter_u64;
            c[j][i] = inter_u64;
        }

        match metric {
            MatrixMetric::Shared => {
                let jac = jaccard_from_stats(ni_vec[i], ni_vec[j], st.intersection);
                distances[i][j] = jac;
                distances[j][i] = jac;
            }
            MatrixMetric::Jaccard => {
                let union = union_count(ni_vec[i], ni_vec[j], st.intersection);
                let v = if union == 0 {
                    0.0
                } else {
                    st.intersection as f64 / union as f64
                };
                if let Some(f) = floats.as_mut() {
                    f[i][j] = v;
                    f[j][i] = v;
                }
                distances[i][j] = v;
                distances[j][i] = v;
            }
            MatrixMetric::WeightedJaccard => {
                let v = if st.sum_max == 0 {
                    0.0
                } else {
                    st.sum_min as f64 / st.sum_max as f64
                };
                if let Some(f) = floats.as_mut() {
                    f[i][j] = v;
                    f[j][i] = v;
                }
                distances[i][j] = v;
                distances[j][i] = v;
            }
            MatrixMetric::Containment => {
                // Row i contained in column j: inter / n_row.
                let v_ij = if ni_vec[i] == 0 {
                    0.0
                } else {
                    st.intersection as f64 / ni_vec[i] as f64
                };
                let v_ji = if ni_vec[j] == 0 {
                    0.0
                } else {
                    st.intersection as f64 / ni_vec[j] as f64
                };
                if let Some(f) = floats.as_mut() {
                    f[i][j] = v_ij;
                    f[j][i] = v_ji;
                }
                let sym_sim = 0.5 * (v_ij + v_ji);
                distances[i][j] = sym_sim;
                distances[j][i] = sym_sim;
            }
        }
    }

    for d_row in distances.iter_mut() {
        for v in d_row.iter_mut() {
            *v = (1.0 - *v).clamp(0.0, 1.0);
        }
    }

    let distance_label = match metric {
        MatrixMetric::Shared | MatrixMetric::Jaccard => "1 - jaccard",
        MatrixMetric::WeightedJaccard => "1 - weighted-jaccard",
        MatrixMetric::Containment => "1 - mean(containment_ij, containment_ji)",
    };

    let values = match (counts, floats) {
        (Some(c), None) => MatrixValues::Counts(c),
        (None, Some(f)) => MatrixValues::Floats(f),
        _ => MatrixValues::Floats(Vec::new()),
    };

    ComputedMatrix {
        values,
        distances,
        distance_label,
    }
}

/// One agglomerative merge step in scipy-compatible linkage node numbering.
#[derive(Debug, Clone, PartialEq)]
pub struct MergeStep {
    pub step: usize,
    pub left: usize,
    pub right: usize,
    pub height: f64,
    pub size: usize,
}

/// Result of hierarchical clustering.
#[derive(Debug, Clone, PartialEq)]
pub struct ClusteringResult {
    pub linkage: LinkageMethod,
    pub distance_label: String,
    pub newick: String,
    pub merges: Vec<MergeStep>,
}

/// Sanitize a label for Newick (no whitespace or `()`, `,`, `;`, `:`).
pub fn sanitize_newick_label(label: &str) -> String {
    let mut out: String = label
        .chars()
        .map(|c| {
            if c.is_whitespace() || matches!(c, '(' | ')' | ',' | ';' | ':') {
                '_'
            } else {
                c
            }
        })
        .collect();
    if out.is_empty() {
        out.push_str("sample");
    }
    out
}

/// Deterministic agglomerative clustering using Lance-Williams recurrences.
///
/// Leaves are nodes `0..n-1`; the k-th merge creates node `n + k`.
/// Distances are expected symmetric with zero diagonal; branch lengths are
/// `max(0, parent_height - child_height)`.
pub fn cluster_hierarchical(
    labels: &[String],
    dist: &[Vec<f64>],
    linkage: LinkageMethod,
    distance_label: &str,
) -> ClusteringResult {
    let n = labels.len();
    if n == 0 {
        return ClusteringResult {
            linkage,
            distance_label: distance_label.to_string(),
            newick: ";".to_string(),
            merges: Vec::new(),
        };
    }
    if n == 1 {
        return ClusteringResult {
            linkage,
            distance_label: distance_label.to_string(),
            newick: format!("{};", sanitize_newick_label(&labels[0])),
            merges: Vec::new(),
        };
    }

    let cap = 2 * n;
    let mut dmat = vec![vec![0.0f64; cap]; cap];
    for (i, row) in dmat.iter_mut().enumerate().take(n) {
        for (j, cell) in row.iter_mut().enumerate().take(n) {
            let d = dist.get(i).and_then(|r| r.get(j)).copied().unwrap_or(1.0);
            *cell = if i == j { 0.0 } else { d.max(0.0) };
        }
    }

    let mut sizes = vec![1usize; cap];
    let mut heights = vec![0.0f64; cap];
    let mut children: Vec<Option<(usize, usize)>> = vec![None; cap];
    let mut repr: Vec<String> = Vec::with_capacity(cap);
    for label in labels {
        repr.push(sanitize_newick_label(label));
    }

    let mut active: BTreeSet<usize> = (0..n).collect();
    let mut merges = Vec::with_capacity(n - 1);

    for step in 0..(n - 1) {
        let mut best_pair: Option<(usize, usize)> = None;
        let mut best_d = f64::INFINITY;
        for &a in &active {
            for &b in &active {
                if a >= b {
                    continue;
                }
                let d = dmat[a][b];
                if best_pair.is_none() || d < best_d {
                    best_d = d;
                    best_pair = Some((a, b));
                }
            }
        }
        let (a, b) = best_pair.unwrap_or((0, 1));
        let height = best_d.max(0.0);
        let new_id = n + step;
        let size = sizes[a] + sizes[b];

        // Lance-Williams update against every other active cluster.
        for &c in &active {
            if c == a || c == b {
                continue;
            }
            let dac = dmat[a][c];
            let dbc = dmat[b][c];
            let nd = match linkage {
                LinkageMethod::Single => dac.min(dbc),
                LinkageMethod::Complete => dac.max(dbc),
                LinkageMethod::Average => {
                    (sizes[a] as f64 * dac + sizes[b] as f64 * dbc) / size as f64
                }
            };
            dmat[new_id][c] = nd;
            dmat[c][new_id] = nd;
        }
        dmat[new_id][new_id] = 0.0;

        active.remove(&a);
        active.remove(&b);
        active.insert(new_id);
        sizes[new_id] = size;
        heights[new_id] = height;
        children[new_id] = Some((a, b));
        merges.push(MergeStep {
            step,
            left: a,
            right: b,
            height,
            size,
        });

        let left_len = (height - heights[a]).max(0.0);
        let right_len = (height - heights[b]).max(0.0);
        repr.push(format!(
            "({}:{:.6},{}:{:.6})",
            repr[a], left_len, repr[b], right_len
        ));
    }

    let root = 2 * n - 2;
    debug_assert!(children[root].is_some());
    ClusteringResult {
        linkage,
        distance_label: distance_label.to_string(),
        newick: format!("{};", repr[root]),
        merges,
    }
}

/// Write the matrix in TSV format (`shared` integers, other metrics 6 decimals).
pub fn write_matrix_tsv<W: Write>(
    mut writer: W,
    labels: &[String],
    values: &MatrixValues,
    no_header: bool,
) -> io::Result<()> {
    if !no_header {
        write!(writer, "sample")?;
        for label in labels {
            write!(writer, "\t{label}")?;
        }
        writeln!(writer)?;
    }
    match values {
        MatrixValues::Counts(rows) => {
            for (i, row) in rows.iter().enumerate() {
                if !no_header {
                    write!(writer, "{}", labels[i])?;
                    for v in row {
                        write!(writer, "\t{v}")?;
                    }
                } else {
                    for (j, v) in row.iter().enumerate() {
                        if j > 0 {
                            write!(writer, "\t")?;
                        }
                        write!(writer, "{v}")?;
                    }
                }
                writeln!(writer)?;
            }
        }
        MatrixValues::Floats(rows) => {
            for (i, row) in rows.iter().enumerate() {
                if !no_header {
                    write!(writer, "{}", labels[i])?;
                    for v in row {
                        write!(writer, "\t{v:.6}")?;
                    }
                } else {
                    for (j, v) in row.iter().enumerate() {
                        if j > 0 {
                            write!(writer, "\t")?;
                        }
                        write!(writer, "{v:.6}")?;
                    }
                }
                writeln!(writer)?;
            }
        }
    }
    Ok(())
}

/// Build the JSON object representation of the matrix (and optional clustering).
pub fn matrix_to_json(
    metric: MatrixMetric,
    min_count: u64,
    canonical: bool,
    labels: &[String],
    values: &MatrixValues,
    clustering: Option<&ClusteringResult>,
) -> Value {
    let matrix = match values {
        MatrixValues::Counts(rows) => json!(rows),
        MatrixValues::Floats(rows) => json!(rows),
    };
    let mut root = json!({
        "metric": metric.as_str(),
        "min_count": min_count,
        "canonical": canonical,
        "labels": labels,
        "matrix": matrix,
    });
    if let Some(c) = clustering {
        let merges: Vec<Value> = c
            .merges
            .iter()
            .map(|m| {
                json!({
                    "step": m.step,
                    "left": m.left,
                    "right": m.right,
                    "height": m.height,
                    "size": m.size,
                })
            })
            .collect();
        root["clustering"] = json!({
            "linkage": c.linkage.as_str(),
            "distance": c.distance_label,
            "newick": c.newick,
            "merges": merges,
        });
    }
    root
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hand-computed 3-leaf distance matrix:
    /// d(A,B)=2, d(A,C)=4, d(B,C)=6.
    /// - single: merges (0,1) at height 2; then d((0,1),2)=min(4,6)=4 -> merge (3,2) height 4.
    /// - complete: merges (0,1) at height 2; then d((0,1),2)=max(4,6)=6 -> merge (3,2) height 6.
    /// - average: merges (0,1) at height 2; then d((0,1),2)=(4+6)/2=5 -> merge (3,2) height 5.
    fn hand_case() -> (Vec<String>, Vec<Vec<f64>>) {
        let labels = vec!["A".to_string(), "B".to_string(), "C".to_string()];
        let dist = vec![
            vec![0.0, 2.0, 4.0],
            vec![2.0, 0.0, 6.0],
            vec![4.0, 6.0, 0.0],
        ];
        (labels, dist)
    }

    #[test]
    fn linkage_merge_orders_and_heights_match_hand_computation() {
        let (labels, dist) = hand_case();

        let single = cluster_hierarchical(&labels, &dist, LinkageMethod::Single, "test");
        assert_eq!(single.merges.len(), 2);
        assert_eq!(
            single.merges[0],
            MergeStep {
                step: 0,
                left: 0,
                right: 1,
                height: 2.0,
                size: 2
            }
        );
        assert_eq!(
            single.merges[1],
            MergeStep {
                step: 1,
                left: 2,
                right: 3,
                height: 4.0,
                size: 3
            }
        );
        assert_eq!(
            single.newick,
            "(C:4.000000,(A:2.000000,B:2.000000):2.000000);"
        );

        let complete = cluster_hierarchical(&labels, &dist, LinkageMethod::Complete, "test");
        assert_eq!(complete.merges[0].height, 2.0);
        assert_eq!(complete.merges[1].left, 2);
        assert_eq!(complete.merges[1].right, 3);
        assert_eq!(complete.merges[1].height, 6.0);
        assert_eq!(
            complete.newick,
            "(C:6.000000,(A:2.000000,B:2.000000):4.000000);"
        );

        let average = cluster_hierarchical(&labels, &dist, LinkageMethod::Average, "test");
        assert_eq!(average.merges[0].height, 2.0);
        assert_eq!(average.merges[1].left, 2);
        assert_eq!(average.merges[1].right, 3);
        assert_eq!(average.merges[1].height, 5.0);
        assert_eq!(
            average.newick,
            "(C:5.000000,(A:2.000000,B:2.000000):3.000000);"
        );
    }

    #[test]
    fn average_linkage_uses_cluster_size_weights_and_tie_breaking() {
        // Weighted average vs unweighted: 4 leaves where cluster (0,1) of size 2 merges with 2.
        let labels: Vec<String> = ["a b", "(c)", "d,e", "f"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let dist = vec![
            vec![0.0, 1.0, 2.0, 9.0],
            vec![1.0, 0.0, 4.0, 9.0],
            vec![2.0, 4.0, 0.0, 9.0],
            vec![9.0, 9.0, 9.0, 0.0],
        ];
        let res = cluster_hierarchical(&labels, &dist, LinkageMethod::Average, "d");
        // Merge 0: (0,1) at 1 creating node 4. Then d(4, 2) = (1*2 + 1*4)/2 = 3.0 vs d(4, 3) = 9 -> merge (2, 4).
        assert_eq!(res.merges[1].left, 2);
        assert_eq!(res.merges[1].right, 4);
        assert!((res.merges[1].height - 3.0).abs() < 1e-12);
        assert_eq!(res.merges[2].size, 4);
        assert!(res.newick.ends_with(';'));
        assert!(!res.newick.contains(' '));
        // Check parens balance.
        let mut depth = 0i32;
        for ch in res.newick.chars() {
            if ch == '(' {
                depth += 1;
            } else if ch == ')' {
                depth -= 1;
                assert!(depth >= 0);
            }
        }
        assert_eq!(depth, 0);

        // Tie-breaking: equidistant pair picks smaller node ids (0,1) then (2,3).
        let eq_labels = vec!["L0".into(), "L1".into(), "L2".into(), "L3".into()];
        let eq_dist = vec![
            vec![0.0, 1.0, 1.0, 1.0],
            vec![1.0, 0.0, 1.0, 1.0],
            vec![1.0, 1.0, 0.0, 1.0],
            vec![1.0, 1.0, 1.0, 0.0],
        ];
        let eq = cluster_hierarchical(&eq_labels, &eq_dist, LinkageMethod::Single, "d");
        assert_eq!((eq.merges[0].left, eq.merges[0].right), (0, 1));
        assert_eq!((eq.merges[1].left, eq.merges[1].right), (2, 3));
    }

    #[test]
    fn key_collection_merges_canonical_duplicates_and_counts() {
        use crate::kmer::encoding::reverse_complement_u128;
        let rc = |x: u128| reverse_complement_u128(x, 3);
        // AAA = 0 (revcomp TTT = 63), CGT = 27 (canonical key ACG = 6), CCC = 21 (canonical 21).
        let items = vec![
            (0u128, 2u64),
            (63u128, 4u64),
            (27u128, 1u64),
            (21u128, 3u64),
        ];

        // Filter min_count=2 before canonicalization: drops (27,1); (0,2) and (63,4) merge to key 0.
        let unweighted = KeyCollection::from_pairs(items.clone(), 3, 2, true, false, rc);
        assert_eq!(unweighted.len(), 2); // canonical keys 0 (AAA/TTT) and 21 (CCC)
        let weighted = KeyCollection::from_pairs(items.clone(), 3, 2, true, true, rc);
        assert_eq!(weighted.len(), 2);

        // Weighted merge sum across two collections sharing canonical key 0.
        let other = KeyCollection::from_pairs(
            vec![(0u128, 5u64), (63u128, 1u64), (27u128, 3u64)],
            3,
            1,
            true,
            true,
            rc,
        );
        // other canonical weights: key 0 -> 5+1=6, key 6 (from raw 27) -> 3.
        // self canonical weights: key 0 -> 2+4=6, key 21 -> 3.
        // shared key 0: sum_min += min(6,6)=6, sum_max += max(6,6)=6; key 21 and 27 disjoint: sum_max += 3+3.
        let st = weighted.pair_stats(&other);
        assert_eq!(st.intersection, 1);
        assert_eq!(st.sum_min, 6);
        assert_eq!(st.sum_max, 12);
    }
}
