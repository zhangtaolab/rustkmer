//! Generic polyploid mixture model generated from partition mathematics rather
//! than per-ploidy equation tables.

use serde::{Deserialize, Serialize};

use super::distribution::negative_binomial_pmf;
use super::error::{ProfileError, Result};
use super::partitions::{
    integer_partitions, mobius_inversion, rate_name, topology_catalog, validate_ploidy, Partition,
};

/// Fixed model structure. Topology 0 is the full rate simplex; positive values
/// are one-based reference-compatible topology indexes.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ModelSpec {
    pub ploidy: usize,
    pub kmer_length: u32,
    pub topology: usize,
}

/// Numeric GenomeScope parameters. `heterozygosity` follows the active
/// partition order exposed by [`Model::rate_partitions`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelParameters {
    pub lambda: f64,
    pub bias: f64,
    pub length: f64,
    pub repetitiveness: f64,
    pub heterozygosity: Vec<f64>,
}

/// A stable parameter name and value suitable for later reports and JSON.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NamedParameter {
    pub name: String,
    pub value: f64,
}

/// Peak-indexed coefficients. Index zero is always zero; peaks are `1..=2p`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProfileCoefficients {
    pub nucleotide_rates: Vec<f64>,
    pub kmer_rates: Vec<f64>,
    pub alpha: Vec<f64>,
    pub unique_alpha: Vec<f64>,
}

/// Cached combinatorial structure for one ploidy/k-mer/topology combination.
#[derive(Clone, Debug)]
pub struct Model {
    spec: ModelSpec,
    partitions: Vec<Partition>,
    active_partitions: Vec<usize>,
}

impl Model {
    pub fn new(spec: ModelSpec) -> Result<Self> {
        validate_ploidy(spec.ploidy)?;
        if spec.kmer_length == 0 {
            return Err(ProfileError::InvalidKmerLength(spec.kmer_length));
        }
        let catalog = topology_catalog(spec.ploidy)?;
        let topology = catalog
            .get(spec.topology)
            .ok_or(ProfileError::InvalidTopology {
                ploidy: spec.ploidy,
                topology: spec.topology,
            })?;
        let partitions = integer_partitions(spec.ploidy)?;
        let active_partitions = if spec.topology == 0 {
            (1..partitions.len()).collect()
        } else {
            topology
                .chain
                .iter()
                .skip(1)
                .map(|partition| {
                    partitions
                        .iter()
                        .position(|candidate| candidate == partition)
                        .expect("shape chains are made from the same partitions")
                })
                .collect()
        };
        Ok(Self {
            spec,
            partitions,
            active_partitions,
        })
    }

    pub fn spec(&self) -> ModelSpec {
        self.spec
    }

    pub fn partitions(&self) -> &[Partition] {
        &self.partitions
    }

    /// Active non-homozygous nucleotide partitions in deterministic order.
    pub fn rate_partitions(&self) -> Vec<&Partition> {
        self.active_partitions
            .iter()
            .map(|&index| &self.partitions[index])
            .collect()
    }

    pub fn named_parameters(&self, parameters: &ModelParameters) -> Vec<NamedParameter> {
        let mut named = vec![
            NamedParameter {
                name: "lambda".to_owned(),
                value: parameters.lambda,
            },
            NamedParameter {
                name: "bias".to_owned(),
                value: parameters.bias,
            },
            NamedParameter {
                name: "length".to_owned(),
                value: parameters.length,
            },
            NamedParameter {
                name: "repetitiveness".to_owned(),
                value: parameters.repetitiveness,
            },
        ];
        named.extend(
            self.rate_partitions()
                .into_iter()
                .zip(&parameters.heterozygosity)
                .map(|(partition, &value)| NamedParameter {
                    name: rate_name(partition),
                    value,
                }),
        );
        named
    }

    /// Compute Supplementary Eqs. (5)-(9). `M_i(phi)` counts blocks of size i.
    /// Repeat terms enumerate ordered pairs and merge the first (largest) block
    /// in each partition.
    pub fn coefficients(
        &self,
        repetitiveness: f64,
        heterozygosity: &[f64],
    ) -> Result<ProfileCoefficients> {
        if !repetitiveness.is_finite() || !(0.0..=1.0).contains(&repetitiveness) {
            return Err(ProfileError::InvalidParameter {
                name: "repetitiveness".to_owned(),
                reason: "must be finite and in [0,1]".to_owned(),
            });
        }
        if heterozygosity.len() != self.active_partitions.len() {
            return Err(ProfileError::InvalidParameter {
                name: "heterozygosity".to_owned(),
                reason: format!(
                    "expected {} rates, got {}",
                    self.active_partitions.len(),
                    heterozygosity.len()
                ),
            });
        }
        if heterozygosity
            .iter()
            .any(|rate| !rate.is_finite() || *rate < 0.0)
            || heterozygosity.iter().sum::<f64>() > 1.0 + 1e-12
        {
            return Err(ProfileError::InvalidRateSimplex);
        }
        let mut nucleotide_rates = vec![0.0; self.partitions.len()];
        for (&index, &rate) in self.active_partitions.iter().zip(heterozygosity) {
            nucleotide_rates[index] = rate;
        }
        nucleotide_rates[0] = (1.0 - heterozygosity.iter().sum::<f64>()).max(0.0);
        let kmer_rates =
            mobius_inversion(&self.partitions, &nucleotide_rates, self.spec.kmer_length);
        if kmer_rates
            .iter()
            .any(|rate| !rate.is_finite() || *rate < -1e-10)
        {
            return Err(ProfileError::InvalidRateSimplex);
        }

        let peak_count = 2 * self.spec.ploidy;
        let mut unique_base = vec![0.0; peak_count + 1];
        for (partition, &probability) in self.partitions.iter().zip(&kmer_rates) {
            for &block in partition {
                unique_base[block] += probability;
            }
        }
        let unique_alpha: Vec<f64> = unique_base
            .iter()
            .map(|weight| (1.0 - repetitiveness) * weight)
            .collect();
        let mut alpha = unique_alpha.clone();
        for (first_index, first) in self.partitions.iter().enumerate() {
            for (second_index, second) in self.partitions.iter().enumerate() {
                let probability =
                    repetitiveness * kmer_rates[first_index] * kmer_rates[second_index];
                if probability == 0.0 {
                    continue;
                }
                let multiplicities = repeat_multiplicities(first, second)?;
                for peak in 1..=peak_count {
                    alpha[peak] += probability * multiplicities[peak] as f64;
                }
            }
        }
        Ok(ProfileCoefficients {
            nucleotide_rates,
            kmer_rates,
            alpha,
            unique_alpha,
        })
    }

    pub fn evaluate(&self, parameters: &ModelParameters) -> Result<ProfileCoefficients> {
        validate_positive("lambda", parameters.lambda)?;
        validate_positive("bias", parameters.bias)?;
        validate_positive("length", parameters.length)?;
        self.coefficients(parameters.repetitiveness, &parameters.heterozygosity)
    }

    /// Predicted distinct-k-mer frequency at coverage `x`:
    /// `length * sum_j alpha_j NB(x; j lambda, j lambda/bias)`.
    pub fn predict_frequency(&self, x: u64, parameters: &ModelParameters) -> Result<f64> {
        let coefficients = self.evaluate(parameters)?;
        Ok(parameters.length
            * self.mixture_frequency(x, parameters.lambda, parameters.bias, &coefficients.alpha))
    }

    pub(crate) fn mixture_frequency(&self, x: u64, lambda: f64, bias: f64, alpha: &[f64]) -> f64 {
        let mut prediction = 0.0;
        for (peak, &weight) in alpha
            .iter()
            .enumerate()
            .take(2 * self.spec.ploidy + 1)
            .skip(1)
        {
            if weight <= 0.0 {
                continue;
            }
            let mean = peak as f64 * lambda;
            prediction += weight * negative_binomial_pmf(x, mean, bias);
        }
        prediction
    }
}

fn validate_positive(name: &str, value: f64) -> Result<()> {
    if value.is_finite() && value > 0.0 {
        Ok(())
    } else {
        Err(ProfileError::InvalidParameter {
            name: name.to_owned(),
            reason: "must be finite and positive".to_owned(),
        })
    }
}

fn validate_partition(partition: &[usize]) -> Result<usize> {
    if partition.is_empty()
        || partition.contains(&0)
        || partition.windows(2).any(|pair| pair[0] < pair[1])
    {
        return Err(ProfileError::InvalidParameter {
            name: "partition".to_owned(),
            reason: "blocks must be positive and non-increasing".to_owned(),
        });
    }
    Ok(partition.iter().sum())
}

/// Non-repetitive block multiplicities, indexed by copy number.
pub fn unique_multiplicities(partition: &[usize]) -> Result<Vec<usize>> {
    let ploidy = validate_partition(partition)?;
    let mut multiplicities = vec![0; ploidy + 1];
    for &block in partition {
        multiplicities[block] += 1;
    }
    Ok(multiplicities)
}

/// Merge the first largest block in each partition, retain every other block,
/// and return copy-number multiplicities indexed `0..=2p`.
pub fn repeat_multiplicities(first: &[usize], second: &[usize]) -> Result<Vec<usize>> {
    let first_ploidy = validate_partition(first)?;
    let second_ploidy = validate_partition(second)?;
    if first_ploidy != second_ploidy {
        return Err(ProfileError::InvalidParameter {
            name: "partition".to_owned(),
            reason: "repeat partitions must have equal total block size".to_owned(),
        });
    }
    let mut multiplicities = vec![0; 2 * first_ploidy + 1];
    multiplicities[first[0] + second[0]] += 1;
    for &block in first.iter().skip(1).chain(second.iter().skip(1)) {
        multiplicities[block] += 1;
    }
    Ok(multiplicities)
}
