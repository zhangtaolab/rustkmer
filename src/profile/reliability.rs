//! Basin clustering, cross-round consistency selection and G1–G8 reliability
//! assessment for `profile` (Phase 18 §3.5-B).
//!
//! Pure deterministic functions over already-computed `CandidateAnalysis` values:
//! candidates themselves are evaluated in parallel by the caller, and every
//! reduction/tie-break here runs in fixed order with explicit tie tuples so
//! `--threads 1` and `--threads N` produce bit-identical results.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::analysis::{CandidateAnalysis, EstimateWithInterval, Interval};

/// Relative CI width upper bound for `high` grade (`15% * L`).
pub const CI_WIDTH_HIGH_MAX: f64 = 0.15;
/// Relative CI width upper bound for `medium` grade (`25% * L`).
pub const CI_WIDTH_MEDIUM_MAX: f64 = 0.25;
/// Cross-round CV upper bound within a basin for parameter consistency.
pub const CROSS_ROUND_CV_MAX: f64 = 0.05;
/// Maximum fraction of all k-mer observations attributed to sequencing errors.
/// Above 10% error-kmer mass, low-coverage error noise overlaps heterozygous
/// signal and model identifiability is degraded (grade=low guardrail).
pub const ERROR_KMER_FRACTION_MAX: f64 = 0.10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReliabilityGrade {
    High,
    Medium,
    Low,
    Degenerate,
}

impl ReliabilityGrade {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
            Self::Degenerate => "degenerate",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BasinSummary {
    pub basin_id: usize,
    pub representative_index: usize,
    pub members: Vec<usize>,
    pub start_count: usize,
    pub rounds_present: usize,
    pub mean_lambda: f64,
    pub mean_length: f64,
    pub mean_het: f64,
    pub lambda_cv: f64,
    pub length_cv: f64,
    pub converged_fraction: f64,
    pub converged: bool,
    pub best_post_error_rss: f64,
    pub reliable_stats: bool,
    pub pathological_bio: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReliabilityAssessment {
    pub grade: ReliabilityGrade,
    pub optimizer_converged: bool,
    pub ci_width_relative: Option<f64>,
    pub ci_width_high_max: f64,
    pub ci_width_medium_max: f64,
    pub jacobian_se_ok: bool,
    pub ci_intervals_present: bool,
    pub ci_width_medium_ok: bool,
    pub ci_width_high_ok: bool,
    pub cross_round_cv_ok: bool,
    pub error_kmer_fraction: f64,
    pub error_kmer_fraction_ok: bool,
    pub multi_start_disagreement: bool,
    pub start_failure_fraction: f64,
    pub basin_start_capture_fraction: f64,
    pub winner_distinct_starts: usize,
    pub total_distinct_start_seeds: usize,
    pub failed_starts: usize,
    pub total_starts: usize,
    pub bio_advisory: Vec<String>,
    pub reasons: Vec<String>,
    pub strict_bio: bool,
    pub basin_count: usize,
    pub basins: Vec<BasinSummary>,
}

#[inline]
fn rel_diff(a: f64, b: f64) -> f64 {
    let denom = a.abs().max(b.abs());
    if denom == 0.0 {
        0.0
    } else {
        (a - b).abs() / denom
    }
}

fn interval_finite(e: &EstimateWithInterval) -> bool {
    if !e.estimate.is_finite() || e.estimate <= 0.0 {
        return false;
    }
    matches!(
        e.interval,
        Some(Interval { min, max }) if min.is_finite() && max.is_finite() && max >= min
    )
}

fn has_rank_deficiency_warning(warnings: &[String]) -> bool {
    warnings.iter().any(|w| {
        let l = w.to_ascii_lowercase();
        l.contains("singular")
            || l.contains("rank-deficient")
            || l.contains("standard error unavailable")
    })
}

/// Statistical SE/Jacobian and CI availability check (G1/G2/G3).
pub fn candidate_reliable_stats(c: &CandidateAnalysis) -> bool {
    if !c.analysis.scores.all.is_some_and(|s| s.rss.is_finite()) {
        return false;
    }
    if has_rank_deficiency_warning(&c.analysis.warnings) {
        return false;
    }
    if c.analysis.standard_errors.is_empty()
        || !c
            .analysis
            .standard_errors
            .iter()
            .all(|se| se.is_some_and(|v| v.is_finite() && v > 0.0))
    {
        return false;
    }
    let e = &c.analysis.estimates;
    interval_finite(&e.haploid_length)
        && interval_finite(&e.lambda)
        && interval_finite(&e.total_heterozygosity)
}

/// Peak-collapse pathological basin for selection tiering (non-pathological
/// basin preference per §3.5-B.2): near-zero heterozygosity or extreme
/// repeat-only collapse (`unique_length / L < 0.1`, typically doubling L).
/// This affects basin ranking only; G4 grade remains advisory unless --strict-bio.
pub fn candidate_pathological_bio(c: &CandidateAnalysis) -> bool {
    let e = &c.analysis.estimates;
    let het = e.total_heterozygosity.estimate;
    let rep = e.repetitiveness.estimate;
    let unique_frac = if e.haploid_length.estimate.is_finite() && e.haploid_length.estimate > 0.0 {
        e.unique_length.estimate / e.haploid_length.estimate
    } else {
        1.0
    };
    (het < 0.001 && rep >= 0.3) || (rep >= 0.98 && het < 0.002) || unique_frac < 0.1
}

fn same_basin(c: &CandidateAnalysis, b: &CandidateAnalysis) -> bool {
    let el = &c.analysis.estimates;
    let bl = &b.analysis.estimates;
    rel_diff(el.lambda.estimate, bl.lambda.estimate) <= 0.06
        && (el.total_heterozygosity.estimate - bl.total_heterozygosity.estimate).abs() <= 0.002
        && (el.repetitiveness.estimate - bl.repetitiveness.estimate).abs() <= 0.06
}

fn member_tie_key(c: &CandidateAnalysis, start_lambda: f64) -> (usize, usize, u64) {
    (c.round, c.topology, start_lambda.to_bits())
}

fn cv(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mean = values.iter().sum::<f64>() / values.len() as f64;
    if mean.abs() < 1e-30 {
        return 0.0;
    }
    let var = values.iter().map(|v| (v - mean) * (v - mean)).sum::<f64>() / values.len() as f64;
    var.sqrt() / mean.abs()
}

fn same_basin_close(c: &CandidateAnalysis, rep: &CandidateAnalysis) -> bool {
    let e = &c.analysis.estimates;
    let r = &rep.analysis.estimates;
    rel_diff(e.haploid_length.estimate, r.haploid_length.estimate) <= 0.05
        && rel_diff(e.lambda.estimate, r.lambda.estimate) <= 0.05
        && (e.total_heterozygosity.estimate - r.total_heterozygosity.estimate).abs() <= 0.002
}

fn make_basin_summary(
    basin_id: usize,
    mut members: Vec<usize>,
    candidates: &[CandidateAnalysis],
    start_lambdas: &[f64],
) -> BasinSummary {
    members.sort_unstable();
    members.dedup();
    let rep_rank = |idx: usize| {
        let conv_rank = if candidates[idx].fit.converged {
            0u8
        } else {
            1u8
        };
        let rss = candidates[idx]
            .analysis
            .scores
            .all
            .map(|s| s.rss)
            .unwrap_or(f64::INFINITY);
        (conv_rank, rss)
    };
    let mut rep_idx = members[0];
    for &idx in &members[1..] {
        let (ca, ra) = rep_rank(idx);
        let (cb, rb) = rep_rank(rep_idx);
        let better = ca < cb
            || (ca == cb
                && (ra < rb
                    || (ra == rb
                        && member_tie_key(&candidates[idx], start_lambdas[idx])
                            < member_tie_key(&candidates[rep_idx], start_lambdas[rep_idx]))));
        if better {
            rep_idx = idx;
        }
    }

    let lambdas: Vec<f64> = members
        .iter()
        .map(|&i| candidates[i].analysis.estimates.lambda.estimate)
        .collect();
    let lengths: Vec<f64> = members
        .iter()
        .map(|&i| candidates[i].analysis.estimates.haploid_length.estimate)
        .collect();
    let start_set: BTreeSet<u64> = members
        .iter()
        .map(|&i| start_lambdas[i].to_bits())
        .collect();
    let mut rounds: Vec<usize> = members.iter().map(|&i| candidates[i].round).collect();
    rounds.sort_unstable();
    rounds.dedup();
    let converged_n = members
        .iter()
        .filter(|&&i| candidates[i].fit.converged)
        .count();
    let best_rss = members
        .iter()
        .filter_map(|&i| candidates[i].analysis.scores.all.map(|s| s.rss))
        .fold(f64::INFINITY, f64::min);

    let rep = &candidates[rep_idx];
    let stats_ok_members = members
        .iter()
        .filter(|&&i| candidate_reliable_stats(&candidates[i]))
        .count();
    let majority_members_stats_ok = stats_ok_members * 2 >= members.len();
    let member_count = members.len().max(1) as f64;
    BasinSummary {
        basin_id,
        representative_index: rep_idx,
        members,
        start_count: start_set.len(),
        rounds_present: rounds.len(),
        mean_lambda: lambdas.iter().sum::<f64>() / lambdas.len().max(1) as f64,
        mean_length: lengths.iter().sum::<f64>() / lengths.len().max(1) as f64,
        mean_het: rep.analysis.estimates.total_heterozygosity.estimate,
        lambda_cv: cv(&lambdas),
        length_cv: cv(&lengths),
        converged_fraction: converged_n as f64 / member_count,
        converged: candidates[rep_idx].fit.converged,
        best_post_error_rss: best_rss,
        reliable_stats: candidate_reliable_stats(rep) && majority_members_stats_ok,
        pathological_bio: candidate_pathological_bio(rep),
    }
}

/// Deterministic parameter-proximity basin clustering with fragment merging:
/// physical modes close in `(L, lambda, het)` are unified so one basin is never
/// split into competing sister fragments of itself.
pub fn cluster_basins(
    candidates: &[CandidateAnalysis],
    start_lambdas: &[f64],
) -> Vec<BasinSummary> {
    let mut groups: Vec<(usize, Vec<usize>)> = Vec::new();
    for (i, c) in candidates.iter().enumerate() {
        if !c.analysis.scores.all.is_some_and(|s| s.rss.is_finite()) {
            continue;
        }
        let mut placed = false;
        for (rep_idx, members) in &mut groups {
            if same_basin(c, &candidates[*rep_idx]) {
                members.push(i);
                placed = true;
                break;
            }
        }
        if !placed {
            groups.push((i, vec![i]));
        }
    }
    // Merge pass on close (L, lambda, het) proximity against any group member.
    let mut merged: Vec<Vec<usize>> = Vec::new();
    for (_, members) in groups {
        let mut target: Option<usize> = None;
        for (mi, ex_members) in merged.iter().enumerate() {
            if members.iter().any(|&m| {
                ex_members.iter().any(|&em| {
                    same_basin_close(&candidates[m], &candidates[em])
                        || same_basin(&candidates[m], &candidates[em])
                })
            }) {
                target = Some(mi);
                break;
            }
        }
        if let Some(mi) = target {
            merged[mi].extend(members);
        } else {
            merged.push(members);
        }
    }
    merged
        .into_iter()
        .enumerate()
        .map(|(bid, m)| make_basin_summary(bid, m, candidates, start_lambdas))
        .collect()
}

fn basin_tier(b: &BasinSummary) -> u8 {
    if b.reliable_stats && !b.pathological_bio {
        0
    } else if b.reliable_stats || !b.pathological_bio {
        1
    } else {
        2
    }
}

/// Deterministic basin comparator within a tier (§3.5-B.2):
/// prefer converged representatives over stalled/unconverged ones; then combine
/// `post_error_rss` with cross-round CV consistency (within 1% RSS prefer lower
/// cross-round CV and cross-start support); final tie by fixed
/// `(round_index, topology_index, start_lambda_bits)` tuple.
fn compare_basins(
    a: &BasinSummary,
    b: &BasinSummary,
    candidates: &[CandidateAnalysis],
    start_lambdas: &[f64],
) -> std::cmp::Ordering {
    let ra = a.best_post_error_rss;
    let rb = b.best_post_error_rss;
    let pdiff = rel_diff(ra, rb);
    let ord = b.converged.cmp(&a.converged).then_with(|| {
        if pdiff < 0.01 {
            let cva = a.lambda_cv + a.length_cv;
            let cvb = b.lambda_cv + b.length_cv;
            cva.partial_cmp(&cvb)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.rounds_present.cmp(&a.rounds_present))
                .then_with(|| b.start_count.cmp(&a.start_count))
                .then_with(|| ra.partial_cmp(&rb).unwrap_or(std::cmp::Ordering::Equal))
        } else {
            ra.partial_cmp(&rb).unwrap_or(std::cmp::Ordering::Equal)
        }
    });
    if ord != std::cmp::Ordering::Equal {
        return ord;
    }
    let ca = &candidates[a.representative_index];
    let cb = &candidates[b.representative_index];
    member_tie_key(ca, start_lambdas[a.representative_index])
        .cmp(&member_tie_key(cb, start_lambdas[b.representative_index]))
}

/// Select best basin/candidate index and compute G1–G8 reliability assessment.
/// Returns `(selected_index, reliability)`.
pub fn select_and_assess(
    candidates: &[CandidateAnalysis],
    start_lambdas: &[f64],
    failed_starts: usize,
    total_starts: usize,
    strict_bio: bool,
) -> Option<(usize, ReliabilityAssessment)> {
    if candidates.is_empty() || start_lambdas.len() != candidates.len() {
        return None;
    }
    let basins = cluster_basins(candidates, start_lambdas);
    if basins.is_empty() {
        return None;
    }
    let min_tier = basins.iter().map(basin_tier).min().unwrap_or(2);
    let mut winner_idx = 0usize;
    let mut found = false;
    for (bi, b) in basins.iter().enumerate() {
        if basin_tier(b) != min_tier {
            continue;
        }
        if !found || compare_basins(b, &basins[winner_idx], candidates, start_lambdas).is_lt() {
            winner_idx = bi;
            found = true;
        }
    }
    if !found {
        return None;
    }
    let best_basin = &basins[winner_idx];
    let selected_index = best_basin.representative_index;
    let selected = &candidates[selected_index];

    let jacobian_se_ok = !selected.analysis.standard_errors.is_empty()
        && selected
            .analysis
            .standard_errors
            .iter()
            .all(|se| se.is_some_and(|v| v.is_finite() && v > 0.0))
        && !has_rank_deficiency_warning(&selected.analysis.warnings);
    let ci_intervals_present = {
        let e = &selected.analysis.estimates;
        interval_finite(&e.haploid_length)
            && interval_finite(&e.lambda)
            && interval_finite(&e.total_heterozygosity)
    };
    let ci_width_relative = selected
        .analysis
        .estimates
        .haploid_length
        .interval
        .and_then(|iv| {
            let l = selected.analysis.estimates.haploid_length.estimate;
            if l.is_finite() && l > 0.0 && iv.max >= iv.min {
                Some((iv.max - iv.min) / l)
            } else {
                None
            }
        });
    let ci_width_high_ok = ci_width_relative.is_some_and(|w| w <= CI_WIDTH_HIGH_MAX);
    let ci_width_medium_ok = ci_width_relative.is_some_and(|w| w <= CI_WIDTH_MEDIUM_MAX);
    let cross_round_cv_ok = (best_basin.lambda_cv <= CROSS_ROUND_CV_MAX
        && best_basin.length_cv <= CROSS_ROUND_CV_MAX)
        || best_basin.rounds_present <= 1;
    let start_failure_fraction = if total_starts == 0 {
        0.0
    } else {
        failed_starts as f64 / total_starts as f64
    };
    let total_distinct_seeds = start_lambdas
        .iter()
        .map(|s| s.to_bits())
        .collect::<BTreeSet<u64>>()
        .len();
    let basin_start_capture_fraction = if total_distinct_seeds == 0 {
        0.0
    } else {
        best_basin.start_count as f64 / total_distinct_seeds as f64
    };

    // Cross-basin disagreement among comparably-supported reliable non-pathological
    // basins: two such basins disagreeing by a ~2x haploid-length folding factor
    // (within 5% of 2x, ratio >= 1.9, to avoid exact 2.0 floating jitter).
    let mut multi_start_disagreement = false;
    let healthy_max_starts = basins
        .iter()
        .filter(|b| b.reliable_stats && !b.pathological_bio)
        .map(|b| b.start_count)
        .max()
        .unwrap_or(0);
    let mut reliable_healthy_l: Vec<f64> = Vec::new();
    for b in &basins {
        if b.reliable_stats
            && !b.pathological_bio
            && b.start_count * 2 >= healthy_max_starts.max(1)
            && b.mean_length.is_finite()
            && b.mean_length > 0.0
        {
            reliable_healthy_l.push(b.mean_length);
        }
    }
    if let (Some(min_l), Some(max_l)) = (
        reliable_healthy_l.iter().copied().reduce(f64::min),
        reliable_healthy_l.iter().copied().reduce(f64::max),
    ) {
        if min_l > 0.0 && max_l / min_l >= 1.9 {
            multi_start_disagreement = true;
        }
    }

    // Note: non-reliable / unstable basins are already excluded by tiered selection;
    // multi_start_disagreement itself follows §3.5-B (disagreement between reliable
    // non-pathological basins), while weak convergence is guarded by
    // start_failure_fraction, reliable_stats and cross-round CV.

    // Biological advisory priors (G4: high -> medium unless --strict-bio strong violations).
    let mut bio_advisory = Vec::new();
    let e = &selected.analysis.estimates;
    let rep = e.repetitiveness.estimate;
    let het = e.total_heterozygosity.estimate;
    let l_est = e.haploid_length.estimate;
    let unique_frac = if l_est.is_finite() && l_est > 0.0 {
        e.unique_length.estimate / l_est
    } else {
        0.0
    };
    if rep >= 0.95 {
        bio_advisory.push("repetitiveness >= 0.95 advisory".to_string());
    }
    if het >= 0.2 {
        bio_advisory.push("heterozygosity >= 0.2 advisory (extreme without prior)".to_string());
    }
    if unique_frac < 0.1 {
        bio_advisory.push("genome unique length fraction < 0.1 advisory".to_string());
    }
    let strict_bio_violation = rep >= 0.95 || het >= 0.2 || unique_frac < 0.1;
    let error_kmer_fraction = if e.total_kmer_observations.is_finite()
        && e.total_kmer_observations > 0.0
        && e.error_kmers.is_finite()
    {
        (e.error_kmers / e.total_kmer_observations).max(0.0)
    } else {
        1.0
    };
    let error_kmer_fraction_ok = error_kmer_fraction <= ERROR_KMER_FRACTION_MAX;

    let mut reasons = Vec::new();
    let statistical_hard_fail = !jacobian_se_ok
        || !ci_intervals_present
        || !ci_width_medium_ok
        || !cross_round_cv_ok
        || !error_kmer_fraction_ok
        || multi_start_disagreement
        || start_failure_fraction > 0.40;
    let grade = if !l_est.is_finite() || l_est <= 0.0 {
        reasons.push("haploid length estimate non-positive or non-finite".to_string());
        ReliabilityGrade::Degenerate
    } else if statistical_hard_fail {
        if !jacobian_se_ok {
            reasons.push("Jacobian rank/standard errors unhealthy".to_string());
        }
        if !ci_intervals_present {
            reasons.push("CI intervals missing/null".to_string());
        }
        if !ci_width_medium_ok {
            reasons.push(format!(
                "CI width ratio {:?} exceeds medium bound {}",
                ci_width_relative, CI_WIDTH_MEDIUM_MAX
            ));
        }
        if !cross_round_cv_ok {
            reasons.push("cross-round parameter CV exceeds 5%".to_string());
        }
        if !error_kmer_fraction_ok {
            reasons.push(format!(
                "error_kmer_fraction {:.4} exceeds {:.2} identifiability bound (>10% of k-mer observations are sequencing errors)",
                error_kmer_fraction, ERROR_KMER_FRACTION_MAX
            ));
        }
        if multi_start_disagreement {
            reasons.push(
                "multi_start_disagreement: reliable non-pathological basins disagree in haploid length by >2x"
                    .to_string(),
            );
        }
        if start_failure_fraction > 0.40 {
            reasons.push(format!(
                "start_failure_fraction {:.3} exceeds 0.40",
                start_failure_fraction
            ));
        }
        ReliabilityGrade::Low
    } else if strict_bio && strict_bio_violation {
        reasons.push("strict_bio prior violation".to_string());
        ReliabilityGrade::Low
    } else if bio_advisory.is_empty() && ci_width_high_ok {
        ReliabilityGrade::High
    } else {
        for b in &bio_advisory {
            reasons.push(format!("bio advisory downgrade to medium: {b}"));
        }
        if !ci_width_high_ok {
            reasons.push("CI width exceeds 15% L high bound; capped at medium".to_string());
        }
        ReliabilityGrade::Medium
    };

    Some((
        selected_index,
        ReliabilityAssessment {
            grade,
            optimizer_converged: selected.fit.converged,
            ci_width_relative,
            ci_width_high_max: CI_WIDTH_HIGH_MAX,
            ci_width_medium_max: CI_WIDTH_MEDIUM_MAX,
            jacobian_se_ok,
            ci_intervals_present,
            ci_width_medium_ok,
            ci_width_high_ok,
            cross_round_cv_ok,
            error_kmer_fraction,
            error_kmer_fraction_ok,
            multi_start_disagreement,
            start_failure_fraction,
            basin_start_capture_fraction,
            winner_distinct_starts: best_basin.start_count,
            total_distinct_start_seeds: total_distinct_seeds,
            failed_starts,
            total_starts,
            bio_advisory,
            reasons,
            strict_bio,
            basin_count: basins.len(),
            basins,
        },
    ))
}
