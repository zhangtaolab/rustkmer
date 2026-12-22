use rustkmer::profile::{
    integer_partitions, partition_label, rate_name, refines, repeat_multiplicities, shape_chains,
    topology_catalog, Model, ModelParameters, ModelSpec,
};

fn close(actual: f64, expected: f64, tolerance: f64) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "actual={actual:.16e}, expected={expected:.16e}, tolerance={tolerance:.2e}"
    );
}

fn pseudo_random(state: &mut u64) -> f64 {
    *state = state
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    ((*state >> 11) as f64) / ((1_u64 << 53) as f64)
}

#[test]
fn profile_partition_counts_order_and_labels() {
    let expected = [1, 2, 3, 5, 7, 11];
    for ploidy in 1..=6 {
        let partitions = integer_partitions(ploidy).unwrap();
        assert_eq!(partitions.len(), expected[ploidy - 1]);
        assert_eq!(partitions[0], vec![ploidy]);
        assert_eq!(partitions.last().unwrap(), &vec![1; ploidy]);
        for partition in &partitions {
            assert_eq!(partition.iter().sum::<usize>(), ploidy);
            assert!(partition.windows(2).all(|pair| pair[0] >= pair[1]));
        }
    }
    assert_eq!(partition_label(&[3, 2, 1]), "[3,2,1]");
    assert_eq!(rate_name(&[3, 2, 1]), "r_[3,2,1]");
}

#[test]
fn profile_refinement_matches_supplement_examples() {
    assert!(refines(&[2, 1, 1, 1], &[3, 1, 1]));
    assert!(refines(&[2, 2, 1], &[3, 2]));
    assert!(refines(&[1, 1, 1, 1], &[4]));
    assert!(refines(&[2, 2, 1, 1], &[4, 2]));
    assert!(!refines(&[2, 2, 2], &[3, 3]));
    assert!(!refines(&[4], &[2, 2]));
    assert!(!refines(&[2, 1], &[2, 2]));
}

#[test]
fn profile_shape_chain_and_reference_catalog_counts() {
    let shape_counts = [1, 1, 1, 2, 4, 11];
    let reference_counts = [1, 1, 1, 2, 5, 16];
    for ploidy in 1..=6 {
        let chains = shape_chains(ploidy).unwrap();
        assert_eq!(chains.len(), shape_counts[ploidy - 1], "p={ploidy}");
        for chain in &chains {
            assert_eq!(chain.first().unwrap(), &vec![ploidy]);
            assert_eq!(chain.last().unwrap(), &vec![1; ploidy]);
            assert_eq!(chain.len(), ploidy);
            for pair in chain.windows(2) {
                assert!(refines(&pair[1], &pair[0]));
                assert_eq!(pair[1].len(), pair[0].len() + 1);
            }
        }
        let catalog = topology_catalog(ploidy).unwrap();
        assert_eq!(catalog.len() - 1, reference_counts[ploidy - 1]);
        assert_eq!(catalog[0].reference_index, 0);
        assert_eq!(catalog[0].shape_chain_index, None);
    }

    let p5 = topology_catalog(5).unwrap();
    assert_eq!(p5[4].chain, p5[5].chain);
    assert_eq!(p5[5].shape_chain_index, Some(4));
    assert_eq!(p5[5].equivalent_reference_index, Some(4));

    let p6 = topology_catalog(6).unwrap();
    let shape_map = [1, 2, 3, 4, 4, 5, 6, 7, 8, 8, 9, 9, 9, 10, 11, 11];
    for (offset, expected) in shape_map.into_iter().enumerate() {
        assert_eq!(p6[offset + 1].shape_chain_index, Some(expected));
    }
    assert_eq!(p6[10].chain, p6[9].chain);
    assert_eq!(p6[12].chain, p6[11].chain);
    assert_eq!(p6[13].chain, p6[11].chain);
    assert_eq!(p6[16].chain, p6[15].chain);
    assert_eq!(p6[10].equivalent_reference_index, Some(9));
    assert_eq!(p6[16].equivalent_reference_index, Some(15));
}

#[test]
fn profile_topology_rate_counts_and_p4_chains() {
    let full_counts = [0, 1, 2, 4, 6, 10];
    let chain_counts = [0, 1, 2, 3, 4, 5];
    for ploidy in 1..=6 {
        let full = Model::new(ModelSpec {
            ploidy,
            kmer_length: 21,
            topology: 0,
        })
        .unwrap();
        assert_eq!(full.rate_partitions().len(), full_counts[ploidy - 1]);
        for topology in 1..topology_catalog(ploidy).unwrap().len() {
            let model = Model::new(ModelSpec {
                ploidy,
                kmer_length: 21,
                topology,
            })
            .unwrap();
            assert_eq!(model.rate_partitions().len(), chain_counts[ploidy - 1]);
        }
    }
    let first = Model::new(ModelSpec {
        ploidy: 4,
        kmer_length: 21,
        topology: 1,
    })
    .unwrap();
    assert_eq!(
        first.rate_partitions(),
        vec![&vec![3, 1], &vec![2, 1, 1], &vec![1, 1, 1, 1]]
    );
    let second = Model::new(ModelSpec {
        ploidy: 4,
        kmer_length: 21,
        topology: 2,
    })
    .unwrap();
    assert_eq!(
        second.rate_partitions(),
        vec![&vec![2, 2], &vec![2, 1, 1], &vec![1, 1, 1, 1]]
    );
}

fn independent_mobius(
    finer: usize,
    coarser: usize,
    partitions: &[Vec<usize>],
    memo: &mut [Option<i32>],
) -> i32 {
    if !refines(&partitions[finer], &partitions[coarser]) {
        return 0;
    }
    if let Some(value) = memo[finer * partitions.len() + coarser] {
        return value;
    }
    let value = if finer == coarser {
        1
    } else {
        -(0..partitions.len())
            .filter(|&middle| {
                middle != coarser
                    && refines(&partitions[finer], &partitions[middle])
                    && refines(&partitions[middle], &partitions[coarser])
            })
            .map(|middle| independent_mobius(finer, middle, partitions, memo))
            .sum::<i32>()
    };
    memo[finer * partitions.len() + coarser] = Some(value);
    value
}

#[test]
fn profile_mobius_inversion_matches_independent_coefficients() {
    let mut state = 0x51f2_3a94_b7c8_19d5;
    for ploidy in 1..=6 {
        for kmer_length in [1, 2, 4, 7] {
            let model = Model::new(ModelSpec {
                ploidy,
                kmer_length,
                topology: 0,
            })
            .unwrap();
            let count = model.rate_partitions().len();
            let mut rates: Vec<f64> = (0..count).map(|_| pseudo_random(&mut state)).collect();
            let scale = 0.73 / rates.iter().sum::<f64>().max(f64::MIN_POSITIVE);
            for rate in &mut rates {
                *rate *= scale;
            }
            let actual = model.coefficients(0.17, &rates).unwrap();
            let partitions = model.partitions();
            let nucleotide = &actual.nucleotide_rates;
            let t: Vec<f64> = partitions
                .iter()
                .map(|phi| {
                    partitions
                        .iter()
                        .zip(nucleotide)
                        .filter(|(rho, _)| refines(phi, rho))
                        .map(|(_, rate)| *rate)
                        .sum::<f64>()
                        .powf(f64::from(kmer_length))
                })
                .collect();
            let mut memo = vec![None; partitions.len() * partitions.len()];
            for (phi_index, phi) in partitions.iter().enumerate() {
                let expected: f64 = partitions
                    .iter()
                    .enumerate()
                    .filter(|(_, rho)| refines(phi, rho))
                    .map(|(rho_index, _)| {
                        f64::from(independent_mobius(
                            phi_index, rho_index, partitions, &mut memo,
                        )) * t[rho_index]
                    })
                    .sum();
                close(actual.kmer_rates[phi_index], expected, 2e-10);
            }
            close(actual.kmer_rates.iter().sum(), 1.0, 2e-10);
        }
    }
}

#[test]
fn profile_diploid_equations_match_published_formulas() {
    let model = Model::new(ModelSpec {
        ploidy: 2,
        kmer_length: 7,
        topology: 0,
    })
    .unwrap();
    let d: f64 = 0.2;
    let r_ab: f64 = 0.08;
    let r_aa = 1.0 - r_ab;
    let s_aa = r_aa.powi(7);
    let s_ab = 1.0 - s_aa;
    let coefficients = model.coefficients(d, &[r_ab]).unwrap();
    close(coefficients.kmer_rates[0], s_aa, 1e-14);
    close(coefficients.kmer_rates[1], s_ab, 1e-14);
    let expected = [
        0.0,
        (1.0 - d) * 2.0 * s_ab + d * (2.0 * s_aa * s_ab + 2.0 * s_ab * s_ab),
        (1.0 - d) * s_aa + d * s_ab * s_ab,
        d * 2.0 * s_aa * s_ab,
        d * s_aa * s_aa,
    ];
    for (peak, expected) in expected.iter().enumerate().skip(1) {
        close(coefficients.alpha[peak], *expected, 2e-14);
    }
}

#[test]
fn profile_repeat_merge_matches_supplement_example() {
    // AAABBC + AABBCC -> AAAAABBCCDDE = [5,2,2,2,1].
    let multiplicities = repeat_multiplicities(&[3, 2, 1], &[2, 2, 2]).unwrap();
    assert_eq!(multiplicities[1], 1);
    assert_eq!(multiplicities[2], 3);
    assert_eq!(multiplicities[5], 1);
    assert_eq!(multiplicities.iter().sum::<usize>(), 5);
    let merged: Vec<usize> = (1..multiplicities.len())
        .flat_map(|size| std::iter::repeat_n(size, multiplicities[size]))
        .collect();
    assert_eq!(merged, vec![1, 2, 2, 2, 5]);
}

#[test]
fn profile_p6_full_model_prediction_is_finite() {
    let model = Model::new(ModelSpec {
        ploidy: 6,
        kmer_length: 21,
        topology: 0,
    })
    .unwrap();
    let parameters = ModelParameters {
        lambda: 30.0,
        bias: 0.6,
        length: 1.0e7,
        repetitiveness: 0.15,
        heterozygosity: vec![
            0.02, 0.015, 0.01, 0.01, 0.02, 0.01, 0.005, 0.01, 0.005, 0.005,
        ],
    };
    let prediction = model.predict_frequency(90, &parameters).unwrap();
    assert!(prediction.is_finite() && prediction >= 0.0);
    assert_eq!(parameters.heterozygosity.len(), 10);
}

#[test]
fn profile_copy_number_weighted_invariants_all_topologies() {
    let mut state = 0x9e37_79b9_7f4a_7c15;
    for ploidy in 1..=6 {
        let topology_count = topology_catalog(ploidy).unwrap().len();
        for topology in 0..topology_count {
            for _ in 0..3 {
                let model = Model::new(ModelSpec {
                    ploidy,
                    kmer_length: 11,
                    topology,
                })
                .unwrap();
                let count = model.rate_partitions().len();
                let mut rates: Vec<f64> = (0..count).map(|_| pseudo_random(&mut state)).collect();
                let scale = 0.81 / rates.iter().sum::<f64>().max(f64::MIN_POSITIVE);
                for rate in &mut rates {
                    *rate *= scale;
                }
                let d = pseudo_random(&mut state);
                let coefficients = model.coefficients(d, &rates).unwrap();
                let weighted: f64 = (1..=2 * ploidy)
                    .map(|peak| peak as f64 * coefficients.alpha[peak])
                    .sum();
                let unique: f64 = (1..=ploidy)
                    .map(|peak| peak as f64 * coefficients.unique_alpha[peak])
                    .sum();
                close(weighted, ploidy as f64 * (1.0 + d), 2e-10);
                close(unique, ploidy as f64 * (1.0 - d), 2e-10);
                close(coefficients.kmer_rates.iter().sum(), 1.0, 2e-10);
                assert!(coefficients.alpha.iter().all(|value| value.is_finite()));
                if ploidy == 6 && topology == 16 {
                    assert_eq!(coefficients.alpha.len(), 13);
                }
            }
        }
    }
}
