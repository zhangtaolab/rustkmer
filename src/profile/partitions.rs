//! Integer-partition combinatorics from GenomeScope 2.0 Supplementary Methods.
//!
//! Orientation is fixed throughout this module: `rho >= phi` means that `rho`
//! is coarser than `phi`, or equivalently that `phi` refines `rho` by splitting
//! blocks. Thus `[p]` is greatest and `[1; p]` is least.

use super::error::{ProfileError, Result};

pub type Partition = Vec<usize>;

/// Generate unordered integer partitions in deterministic non-increasing block
/// order. Recursion considers the next block from largest to smallest.
pub fn integer_partitions(ploidy: usize) -> Result<Vec<Partition>> {
    validate_ploidy(ploidy)?;
    let mut output = Vec::new();
    generate_partitions(ploidy, ploidy, &mut Vec::new(), &mut output);
    Ok(output)
}

fn generate_partitions(
    remaining: usize,
    maximum: usize,
    current: &mut Partition,
    output: &mut Vec<Partition>,
) {
    if remaining == 0 {
        output.push(current.clone());
        return;
    }
    for block in (1..=maximum.min(remaining)).rev() {
        current.push(block);
        generate_partitions(remaining - block, block, current, output);
        current.pop();
    }
}

/// Return true exactly when `finer <= coarser` in the supplement's notation.
/// Existence of a grouping of the fine blocks into the coarse block sizes is
/// decided by a small subset-assignment search (ploidy is at most six).
pub fn refines(finer: &[usize], coarser: &[usize]) -> bool {
    if finer.is_empty()
        || coarser.is_empty()
        || finer.iter().sum::<usize>() != coarser.iter().sum::<usize>()
        || finer.len() < coarser.len()
    {
        return false;
    }
    let mut capacities = coarser.to_vec();
    assign_blocks(finer, 0, &mut capacities)
}

fn assign_blocks(finer: &[usize], index: usize, capacities: &mut [usize]) -> bool {
    if index == finer.len() {
        return capacities.iter().all(|&remaining| remaining == 0);
    }
    let block = finer[index];
    let mut tried_capacities = Vec::new();
    for target in 0..capacities.len() {
        if capacities[target] < block || tried_capacities.contains(&capacities[target]) {
            continue;
        }
        tried_capacities.push(capacities[target]);
        capacities[target] -= block;
        if assign_blocks(finer, index + 1, capacities) {
            capacities[target] += block;
            return true;
        }
        capacities[target] += block;
    }
    false
}

/// Enumerate maximal chains from `[p]` to `[1; p]`. Each edge splits exactly
/// one block. Candidate block sizes and split sizes are visited in ascending
/// order, which gives stable reference-compatible shape-chain numbering.
pub fn shape_chains(ploidy: usize) -> Result<Vec<Vec<Partition>>> {
    validate_ploidy(ploidy)?;
    let mut chains = Vec::new();
    let mut chain = vec![vec![ploidy]];
    enumerate_chains(&mut chain, &mut chains);
    Ok(chains)
}

fn enumerate_chains(chain: &mut Vec<Partition>, output: &mut Vec<Vec<Partition>>) {
    let current = chain.last().expect("a chain always has a tip").clone();
    if current.iter().all(|&block| block == 1) {
        output.push(chain.clone());
        return;
    }

    let distinct_sizes: Vec<usize> = {
        let mut sizes = current.clone();
        sizes.sort_unstable();
        sizes.dedup();
        sizes.retain(|&block| block > 1);
        sizes
    };
    for size in distinct_sizes {
        let position = current
            .iter()
            .position(|&block| block == size)
            .expect("present");
        for left in 1..=(size / 2) {
            let right = size - left;
            let mut next = current.clone();
            next.remove(position);
            next.push(left);
            next.push(right);
            next.sort_unstable_by(|a, b| b.cmp(a));
            chain.push(next);
            enumerate_chains(chain, output);
            chain.pop();
        }
    }
}

/// A reference topology index mapped to a mathematically generated shape chain.
/// `shape_chain_index` is one-based and `None` only for the full model (0).
/// `equivalent_reference_index` preserves aliases while identifying the first
/// reference index with exactly the same chain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Topology {
    pub reference_index: usize,
    pub shape_chain_index: Option<usize>,
    pub chain: Vec<Partition>,
    pub equivalent_reference_index: Option<usize>,
}

/// Build topology 0 plus the explicit reference catalog. Reference counts for
/// p=1..6 are 1,1,1,2,5,16, while unique shape-chain counts are 1,1,1,2,4,11.
/// Same-shape aliases are p=5 reference 5 -> chain 4, and p=6 references
/// 5 -> 4, 10 -> 8, 12/13 -> 9, and 16 -> 11. Other positive indexes retain
/// the identically numbered shape chain.
pub fn topology_catalog(ploidy: usize) -> Result<Vec<Topology>> {
    let chains = shape_chains(ploidy)?;
    let reference_map: &[usize] = match ploidy {
        1..=3 => &[1],
        4 => &[1, 2],
        5 => &[1, 2, 3, 4, 4],
        6 => &[1, 2, 3, 4, 4, 5, 6, 7, 8, 8, 9, 9, 9, 10, 11, 11],
        _ => return Err(ProfileError::InvalidPloidy(ploidy)),
    };
    let mut catalog = Vec::with_capacity(reference_map.len() + 1);
    catalog.push(Topology {
        reference_index: 0,
        shape_chain_index: None,
        chain: Vec::new(),
        equivalent_reference_index: None,
    });
    for (offset, &shape_index) in reference_map.iter().enumerate() {
        let reference_index = offset + 1;
        let equivalent_reference_index = reference_map[..offset]
            .iter()
            .position(|&candidate| candidate == shape_index)
            .map(|index| index + 1);
        catalog.push(Topology {
            reference_index,
            shape_chain_index: Some(shape_index),
            chain: chains[shape_index - 1].clone(),
            equivalent_reference_index: Some(equivalent_reference_index.unwrap_or(reference_index)),
        });
    }
    Ok(catalog)
}

/// Stable machine-readable partition label, for example `[3,2,1]`.
pub fn partition_label(partition: &[usize]) -> String {
    let body = partition
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(",");
    format!("[{body}]")
}

pub fn rate_name(partition: &[usize]) -> String {
    format!("r_{}", partition_label(partition))
}

pub(crate) fn validate_ploidy(ploidy: usize) -> Result<()> {
    if (1..=6).contains(&ploidy) {
        Ok(())
    } else {
        Err(ProfileError::InvalidPloidy(ploidy))
    }
}

/// Compute exact k-mer partition probabilities by recursive subtraction from
/// coarsest to finest. If `t(phi) = sum_{rho >= phi} s(rho)`, then
/// `s(phi) = t(phi) - sum_{rho > phi} s(rho)` (Supplementary Eq. 1).
pub(crate) fn mobius_inversion(
    partitions: &[Partition],
    rates: &[f64],
    kmer_length: u32,
) -> Vec<f64> {
    let mut cumulative = vec![0.0; partitions.len()];
    for (phi_index, phi) in partitions.iter().enumerate() {
        let sum: f64 = partitions
            .iter()
            .zip(rates)
            .filter(|(rho, _)| refines(phi, rho))
            .map(|(_, rate)| *rate)
            .sum();
        cumulative[phi_index] = sum.powf(f64::from(kmer_length));
    }

    let mut order: Vec<usize> = (0..partitions.len()).collect();
    order.sort_by_key(|&index| partitions[index].len());
    let mut s = vec![0.0; partitions.len()];
    for index in order {
        let phi = &partitions[index];
        let mut value = cumulative[index];
        for (rho_index, rho) in partitions.iter().enumerate() {
            if rho.len() < phi.len() && refines(phi, rho) {
                value -= s[rho_index];
            }
        }
        // Cancellation at machine epsilon can create tiny negative zeros. Real
        // negative probabilities are left visible to the model validator.
        if value < 0.0 && value > -1e-12 {
            value = 0.0;
        }
        s[index] = value;
    }
    s
}
