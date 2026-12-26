//! Differential tests for the staged qp-plonky2 striped FRI oracle.

use plonky2::{
    field::{goldilocks_field::GoldilocksField as F, polynomial::PolynomialCoeffs, types::Field},
    fri::oracle::{PolynomialBatch, SALT_SIZE},
    hash::{merkle_proofs::verify_merkle_proof_to_cap, merkle_tree::MerkleTree},
    plonk::config::{GenericConfig, PoseidonGoldilocksConfig as C},
    util::timing::TimingTree,
};

#[path = "../src/multiproof/leaf.rs"]
mod leaf;

type Batch = PolynomialBatch<F, C, 2>;
type H = <C as GenericConfig<2>>::Hasher;

const RATE_BITS: usize = 4;
const STRIPES: usize = 1 << RATE_BITS;

fn polynomials(width: usize, degree: usize) -> Vec<PolynomialCoeffs<F>> {
    // Every coefficient is nonzero and position-dependent, including the
    // highest degree in every column. Exercise values near the modulus too.
    (0..width)
        .map(|column| {
            let coeffs = (0..degree)
                .map(|row| {
                    let i = (1 + column * degree + row) as u64;
                    let value = F::from_canonical_u64((i << 32) + i * i * i);
                    if (column + row) % 2 == 0 {
                        value
                    } else {
                        -value
                    }
                })
                .collect();
            PolynomialCoeffs::new(coeffs)
        })
        .collect()
}

fn dense(
    rate_bits: usize,
    polys: &[PolynomialCoeffs<F>],
    blinded: bool,
    cap_height: usize,
) -> Batch {
    Batch::from_coeffs(
        polys.to_vec(),
        rate_bits,
        blinded,
        cap_height,
        &mut TimingTree::default(),
        None,
    )
}

fn check_stripes(batch: &Batch, reference: &Batch, degree_log: usize) {
    let degree = 1 << degree_log;
    assert_eq!(batch.rate_bits, reference.rate_bits);
    let lde_log = degree_log + batch.rate_bits;
    let stripes = 1 << batch.rate_bits;
    let omega = F::primitive_root_of_unity(lde_log);
    for residue in 0..stripes {
        let columns = batch.stripe(residue);
        assert_eq!(columns.len(), reference.polynomials.len());
        for (column, values) in columns.iter().enumerate() {
            assert_eq!(values.len(), degree);
            for (j, &value) in values.iter().enumerate() {
                let i = residue + stripes * j;
                let leaf = i.reverse_bits() >> (usize::BITS as usize - lde_log);
                let x = F::coset_shift() * omega.exp_u64(i as u64);
                let expected = reference.polynomials[column].eval(x);
                assert_eq!(
                    value, expected,
                    "residue {residue}, column {column}, row {j}"
                );
                assert_eq!(value, reference.merkle_tree.get(leaf)[column]);
            }
        }
    }
}

fn check_openings(batch: &Batch, expected: &MerkleTree<F, H>) {
    assert_eq!(batch.merkle_tree.cap, expected.cap);
    let span = expected.leaves.len() / expected.cap.len();
    if batch.merkle_tree.leaves.is_empty() && batch.degree_log >= 2 && span >= 8 {
        // In-order sibling pairs. Each group of g leaves retains the
        // sibling pair at g-1 and then every g-th pair in the cap entry.
        let group = if batch.blinding && batch.degree_log >= 6 && span >= 128 {
            64
        } else {
            4
        };
        let retained: Vec<_> = expected
            .digests
            .chunks_exact(2 * (span - 1))
            .flat_map(|sub| sub.as_chunks::<2>().0.iter().skip(group - 1).step_by(group))
            .flatten()
            .copied()
            .collect();
        assert_eq!(batch.merkle_tree.digests, retained);
    } else {
        assert_eq!(batch.merkle_tree.digests, expected.digests);
    }
    for i in 0..expected.leaves.len() {
        let (row, path) = batch.open_row(i);
        assert_eq!(row.as_slice(), expected.get(i), "leaf {i}");
        assert_eq!(path, expected.prove(i), "path {i}");
        verify_merkle_proof_to_cap::<F, H>(row, i, &expected.cap, &path).unwrap();
    }
    // Changing the last element also exercises salt binding for blinded leaves.
    let (mut changed, path) = batch.open_row(0);
    *changed.last_mut().unwrap() += F::ONE;
    assert!(verify_merkle_proof_to_cap::<F, H>(changed, 0, &expected.cap, &path).is_err());
}

#[test]
fn private_groups_rebuild_six_levels_and_leave_public_cache_unchanged() {
    // Exercise a single group per stripe, the exact cap-span cutover and
    // its smaller neighbour, and several salt runs. An odd column count
    // with monomials either side of a residue boundary checks indexing.
    for (degree, rate, cap, group) in [
        (32, 2, 0, 4),
        (64, 1, 0, 64),
        (64, 1, 1, 4),
        (128, 1, 1, 64),
        (512, 1, 1, 64),
    ] {
        let mut polys = polynomials(5, degree);
        for (p, exponent) in polys
            .iter_mut()
            .zip([0, 63 % degree, 64 % degree, degree - 1])
        {
            p.coeffs.fill(F::ZERO);
            p.coeffs[exponent] = -F::ONE;
        }
        let count = degree << rate;
        let plain = Batch::from_stripes(polys.clone(), rate, false, cap);
        let blinded = Batch::from_stripes(polys.clone(), rate, true, cap);
        let mut expected = dense(rate, &polys, false, cap).merkle_tree;
        assert_eq!(
            plain.merkle_tree.digests.len(),
            2 * (count / 4 - (1 << cap))
        );
        assert_eq!(
            blinded.merkle_tree.digests.len(),
            2 * (count / group - (1 << cap))
        );
        check_openings(&plain, &expected);
        for (i, values) in expected.leaves.iter_mut().enumerate() {
            let (opened, _) = blinded.open_row(i);
            values.extend_from_slice(&opened[polys.len()..]);
        }
        let expected = MerkleTree::<F, H>::new(expected.leaves, cap);
        check_openings(&blinded, &expected);
        if group == 64 {
            let (row, proof) = blinded.open_row(count - 1);
            for level in 0..6 {
                let mut wrong = proof.clone();
                wrong.siblings[level].elements[0] += F::ONE;
                assert!(
                    verify_merkle_proof_to_cap::<F, H>(
                        row.clone(),
                        count - 1,
                        &expected.cap,
                        &wrong,
                    )
                    .is_err()
                );
            }
        }
    }
}

#[test]
fn striped_evaluations_and_openings_match_dense_commitments() {
    for rate_bits in [3, RATE_BITS, 5, 6] {
        for (degree_log, cap_height) in [
            (4, 0),
            (4, 1),
            (4, 3),
            (4, rate_bits),
            (4, rate_bits + 1),
            (5, rate_bits),
            (5, rate_bits + 1),
        ] {
            for width in [1, 17, 48, 53, 130] {
                let polys = polynomials(width, 1 << degree_log);
                let reference = dense(rate_bits, &polys, false, cap_height);
                let plain = Batch::from_stripes(polys.clone(), rate_bits, false, cap_height);
                check_stripes(&plain, &reference, degree_log);
                check_openings(&plain, &reference.merkle_tree);

                let blinded = Batch::from_stripes(polys, rate_bits, true, cap_height);
                check_stripes(&blinded, &reference, degree_log);
                // Independent blindings differ. Keep the dense polynomial values
                // and append only the four salts from each committed leaf.
                assert_eq!(SALT_SIZE, 4);
                let mut leaves = reference.merkle_tree.leaves;
                for (i, leaf) in leaves.iter_mut().enumerate() {
                    let (opened, _) = blinded.open_row(i);
                    assert_eq!(opened.len(), width + SALT_SIZE);
                    leaf.extend_from_slice(&opened[width..]);
                }
                check_openings(&blinded, &MerkleTree::<F, H>::new(leaves, cap_height));
            }
        }
    }
}

#[test]
fn fused_cosets_match_shifted_fft_and_dense_paths_at_trace_length() {
    // Exercise the real transform length with a smaller expansion. Compare
    // every row to the independent scale-then-FFT construction, including
    // a highest-degree monomial that distinguishes all evaluation points.
    let degree = 1 << 15;
    let rate = 1;
    let mut polys = polynomials(2, degree);
    polys[1].coeffs.fill(F::ZERO);
    polys[1].coeffs[degree - 1] = -F::ONE;
    let reference = dense(rate, &polys, false, 1);
    let striped = Batch::from_stripes(polys.clone(), rate, false, 1);
    assert_eq!(striped.merkle_tree.cap, reference.merkle_tree.cap);
    let omega = F::primitive_root_of_unity(15 + rate);
    for residue in 0..1 << rate {
        let shift = F::coset_shift() * omega.exp_u64(residue as u64);
        for (values, poly) in striped.stripe(residue).iter().zip(&polys) {
            assert_eq!(*values, poly.coset_fft(shift).values);
        }
    }
    let tree = &reference.merkle_tree;
    for i in [
        0,
        1,
        3,
        4,
        255,
        256,
        degree - 1,
        degree,
        degree + 1,
        2 * degree - 1,
    ] {
        let (row, path) = striped.open_row(i);
        assert_eq!(row, tree.get(i));
        assert_eq!(path, tree.prove(i));
        verify_merkle_proof_to_cap::<F, H>(row, i, &tree.cap, &path).unwrap();
    }
}

#[test]
fn streamed_hashes_and_fused_openings_match_dense_at_subtree_boundaries() {
    // Degree two exercises the partial Horner lanes. A height equal to the
    // expanded log degree puts every hash directly into the cap. The larger
    // cases cover the parallel subtree split and multiple roots per stripe.
    let rate = 2;
    for (degree_log, cap) in [
        (1, 0),
        (1, 2),
        (1, 3),
        (2, 1),
        (2, 2),
        (8, 1),
        (8, 2),
        (8, 3),
        (8, 10),
    ] {
        let polys = polynomials(9, 1 << degree_log);
        let reference = dense(rate, &polys, false, cap);
        let plain = Batch::from_stripes(polys.clone(), rate, false, cap);
        assert!(plain.merkle_tree.leaves.is_empty());
        check_openings(&plain, &reference.merkle_tree);

        let blinded = Batch::from_stripes(polys, rate, true, cap);
        assert!(blinded.merkle_tree.leaves.is_empty());
        let mut leaves = reference.merkle_tree.leaves;
        for (i, leaf) in leaves.iter_mut().enumerate() {
            let (opened, _) = blinded.open_row(i);
            let width = leaf.len();
            assert_eq!(opened.len(), width + SALT_SIZE);
            assert_eq!(&opened[..width], leaf.as_slice());
            leaf.extend_from_slice(&opened[width..]);
        }
        check_openings(&blinded, &MerkleTree::<F, H>::new(leaves, cap));
    }
}

#[test]
fn dense_open_row_uses_the_original_committed_leaves() {
    let batch = dense(RATE_BITS, &polynomials(17, 16), true, RATE_BITS);
    assert_eq!(batch.merkle_tree.leaves.len(), 16 * STRIPES);
    check_openings(&batch, &batch.merkle_tree);
}

#[test]
fn no_dense_leaves_and_no_incomplete_prover_serialization() {
    use plonky2::util::serialization::Write;
    let polys = polynomials(17, 32);
    let a = Batch::from_stripes(polys.clone(), RATE_BITS, true, RATE_BITS);
    let b = Batch::from_stripes(polys.clone(), RATE_BITS, true, RATE_BITS);
    assert!(a.merkle_tree.leaves.is_empty());
    assert_ne!(a.merkle_tree.cap, b.merkle_tree.cap);
    let (first, _) = a.open_row(31);
    let (second, _) = b.open_row(31);
    assert_eq!(&first[..17], &second[..17]);
    assert_ne!(&first[17..], &second[17..]);
    let mut encoded = Vec::<u8>::new();
    assert!(encoded.write_polynomial_batch(&a).is_err());
    assert!(encoded.is_empty());
    encoded
        .write_polynomial_batch(&dense(RATE_BITS, &polys, true, RATE_BITS))
        .unwrap();
    assert!(!encoded.is_empty());
}

#[test]
fn independently_seeded_streams_reopen_across_salt_and_stripe_boundaries() {
    let degree = 512;
    let rate = 2;
    let width = 5;
    let polys = polynomials(width, degree);
    let blinded = Batch::from_stripes(polys.clone(), rate, true, 1);
    let other = Batch::from_stripes(polys.clone(), rate, true, 1);
    let mut leaves = dense(rate, &polys, false, 1).merkle_tree.leaves;
    let mut unique = std::collections::HashSet::new();
    for i in (0..leaves.len()).rev() {
        let (row, _) = blinded.open_row(i);
        assert_eq!(&row[..width], leaves[i]);
        let salts = &row[width..];
        assert_eq!(salts.len(), SALT_SIZE);
        assert!(unique.insert(salts.to_vec()));
        assert_ne!(salts, &other.open_row(i).0[width..]);
        leaves[i].extend_from_slice(salts);
    }
    // Replay in a different order, regenerating each omitted sibling as well.
    check_openings(&blinded, &MerkleTree::<F, H>::new(leaves, 1));
}

#[test]
fn private_proof_salts_reconstruct_at_the_transcript_indices() -> anyhow::Result<()> {
    use plonky2::{
        gates::noop::NoopGate,
        iop::witness::PartialWitness,
        plonk::{circuit_builder::CircuitBuilder, circuit_data::CircuitConfig},
    };

    // Prove through the actual PLONK call sites. Derive the expected salts
    // with the wallet implementation, independently of stripe construction.
    let mut config = CircuitConfig::standard_recursion_zk_config();
    config.fri_config.cap_height = 0;
    let mut builder = CircuitBuilder::<F, 2>::new(config);
    let one = builder.one();
    builder.register_public_input(one);
    for _ in 0..32 {
        builder.add_gate(NoopGate, vec![]);
    }
    let circuit = builder.build::<C>();
    let mut previous = std::collections::HashSet::new();
    for _ in 0..2 {
        let proof = circuit.prove(PartialWitness::new())?;
        let challenges = proof.get_challenges(
            proof.get_public_inputs_hash(),
            &circuit.verifier_only.circuit_digest,
            &circuit.common,
        )?;
        let indices = challenges.fri_challenges.fri_query_indices;
        let rounds = &proof.proof.opening_proof.query_round_proofs;
        assert!(!rounds.is_empty());
        assert_eq!(rounds.len(), indices.len());
        let mut seen = std::collections::HashMap::new();
        for (round, index) in rounds.iter().zip(indices) {
            let rows = &round.initial_trees_proof.evals_proofs;
            assert_eq!(rows.len(), 4);
            let salt = |phase: usize| *rows[phase].0.last_chunk::<SALT_SIZE>().unwrap();
            let seed = salt(1);
            assert!(!previous.contains(&seed));
            if let Some(prior) = seen.insert(index, seed) {
                assert_eq!(seed, prior);
            }
            assert_eq!(salt(2), leaf::derive(seed, index, 2).unwrap());
            assert_eq!(salt(3), leaf::derive(seed, index, 3).unwrap());
            assert_ne!(salt(2), salt(3));
            assert_ne!(salt(2), seed);
            assert_ne!(salt(3), seed);
        }
        previous.extend(seen.into_values());
        // The verifier must still authenticate every expanded salt.
        for phase in 1..=3 {
            let mut bad = proof.clone();
            let round = &mut bad.proof.opening_proof.query_round_proofs[0];
            let row = &mut round.initial_trees_proof.evals_proofs[phase].0;
            *row.last_mut().unwrap() += F::ONE;
            assert!(circuit.verify(bad).is_err());
        }
        circuit.verify(proof)?;
    }
    Ok(())
}

#[test]
fn split_extension_lde_matches_full_coset_fft() {
    use plonky2::field::extension::{Extendable, FieldExtension};
    type E = <F as Extendable<2>>::Extension;
    for (degree, rate) in [(2, 0), (8, 2), (512, 6), (1, 4), (128, 3)] {
        let mut p = PolynomialCoeffs::new(
            (0..degree)
                .map(|i| {
                    E::from_basefield_array([
                        F::from_canonical_usize(3 * i + 1),
                        -F::from_canonical_usize(i * i + 5),
                    ])
                })
                .collect(),
        )
        .padded(degree << rate);
        let compare = |poly: &PolynomialCoeffs<E>| {
            let full = poly.coset_fft(F::coset_shift().into());
            assert_eq!(Batch::fri_lde(poly, rate).values, full.values);
        };
        compare(&p);
        if rate > 0 {
            *p.coeffs.last_mut().unwrap() = E::ONE;
            compare(&p);
        }
    }
}

#[test]
fn mobile_reduction_matches_integer_modulus_for_all_carry_cases() {
    use plonky2::{
        field::types::{Field64, PrimeField64},
        gates::poseidon2::check_mobile_reduction,
    };

    let check = |value: u128| {
        let expected = (value % u128::from(F::ORDER)) as u64;
        assert_eq!(
            check_mobile_reduction(value).to_canonical_u64(),
            expected,
            "incorrect reduction of {value:#034x}"
        );
    };
    // Exercise both sides of every carry and borrow boundary, including
    // cancellation in the same fold. Random products rarely hit a borrow.
    for a in [0, 1, 2, u32::MAX - 1, u32::MAX] {
        for b in [0, 1, 2, u32::MAX - 1, u32::MAX] {
            let hi = u128::from(a) | (u128::from(b) << 32);
            let carry = (u64::from(a) << 32).wrapping_neg();
            let borrow = carry.wrapping_add(u64::from(a) + u64::from(b));
            for pivot in [0, F::ORDER, carry, borrow] {
                for lo in [pivot.wrapping_sub(1), pivot, pivot.wrapping_add(1)] {
                    check((hi << 64) | u128::from(lo));
                }
            }
        }
    }
    let mut value = 0x525d_19bc_deaf_76a2_fedc_adec_a12d_4205_u128;
    for _ in 0..4096 {
        value ^= value << 13;
        value ^= value >> 7;
        value ^= value << 17;
        check(value);
    }
}

#[test]
fn mobile_poseidon2_matches_pinned_core_on_all_lanes() {
    use plonky2::{
        field::types::{Field64, PrimeField64},
        hash::poseidon2::{P2Permuter, reference_permutation},
    };

    let check = |raw: [u64; 12]| {
        let state = raw.map(F::from_noncanonical_u64);
        let expected = reference_permutation(state);
        let actual = F::permute(state);
        // Field equality would hide differences between two representatives.
        assert_eq!(
            actual.map(|x| x.to_noncanonical_u64()),
            expected.map(|x| x.to_noncanonical_u64()),
        );
    };
    for edge in [
        0,
        1,
        1 << 32,
        F::ORDER - 1,
        F::ORDER,
        F::ORDER + 1,
        u64::MAX,
    ] {
        check([edge; 12]);
        for i in 0..12 {
            let mut state = [0; 12];
            state[i] = edge;
            check(state);
        }
    }
    // Exercise every mix of zero and maximal noncanonical words in the
    // first MDS. This covers the largest high limb in its 96-bit reduction
    // and changes which lanes carry when the initial constants are added.
    for mask in 0..(1_u16 << 12) {
        check(core::array::from_fn(|i| {
            if mask & (1 << i) == 0 { 0 } else { u64::MAX }
        }));
    }
    // Deterministically exercise mixed carries throughout all 30 rounds.
    let mut word = 0x4321_fedc_ba98_7654_u64;
    for _ in 0..1024 {
        check(core::array::from_fn(|_| {
            word ^= word << 13;
            word ^= word >> 7;
            word ^= word << 17;
            word
        }));
    }
}

#[test]
fn poseidon2_mobile_leaf_and_parent_match_original_overwrite_sponge() {
    use plonky2::hash::{
        hashing::{compress, hash_leaf},
        poseidon2::{Poseidon2Permutation, reference_permutation},
    };

    type P = Poseidon2Permutation<F>;
    // Include full and partial rate blocks and the three salted row widths.
    for width in [1, 7, 8, 9, 14, 16, 20, 32, 57] {
        let leaves = core::array::from_fn::<_, 2, _>(|index| {
            let inputs: Vec<_> = (0..width)
                .map(|i| -F::from_canonical_usize(i + index * width + 1))
                .collect();
            let mut state = [F::ZERO; 12];
            state[8] = F::from_canonical_usize(width + 1);
            for chunk in inputs.chunks(8) {
                state[..chunk.len()].copy_from_slice(chunk);
                state = reference_permutation(state);
            }
            let leaf = hash_leaf::<F, P>(&inputs);
            assert_eq!(&leaf.elements, &state[..4]);
            leaf
        });
        let mut parent = [F::ZERO; 12];
        parent[..4].copy_from_slice(&leaves[0].elements);
        parent[4..8].copy_from_slice(&leaves[1].elements);
        let root = compress::<F, P>(leaves[0], leaves[1]);
        assert_eq!(&root.elements, &reference_permutation(parent)[..4]);
    }
}

#[test]
fn prover_rebuilds_columns_before_reusing_the_public_tree() -> anyhow::Result<()> {
    use plonky2::{
        gates::noop::NoopGate,
        iop::witness::PartialWitness,
        plonk::{circuit_builder::CircuitBuilder, circuit_data::CircuitConfig},
    };

    let builder = |x| {
        let mut config = CircuitConfig::standard_recursion_config();
        config.fri_config.cap_height = 0;
        let mut builder = CircuitBuilder::<F, 2>::new(config);
        let target = builder.constant(x);
        builder.register_public_input(target);
        for _ in 0..32 {
            builder.add_gate(NoopGate, vec![]);
        }
        builder
    };
    let original = builder(F::TWO).build::<C>();
    let public = &original.prover_only.constants_sigmas_commitment;
    let load = || {
        // As decoded from the pinned Norito file, without an active salt source.
        let mut cached = Batch::default();
        cached.degree_log = public.degree_log;
        cached.rate_bits = public.rate_bits;
        cached.polynomials.clone_from(&public.polynomials);
        cached.merkle_tree.cap.clone_from(&public.merkle_tree.cap);
        cached
            .merkle_tree
            .digests
            .clone_from(&public.merkle_tree.digests);
        cached
    };
    let restored = builder(F::TWO).build_with_public_columns(load())?;
    assert_eq!(restored.verifier_only, original.verifier_only);
    assert_eq!(restored.common, original.common);
    let oracle = restored.prover_only.constants_sigmas_commitment;
    assert_eq!(&oracle, public);
    for i in 0..1 << (public.degree_log + public.rate_bits) {
        assert_eq!(oracle.open_row(i), public.open_row(i));
    }
    let local = builder(F::TWO).build_with_public_columns(oracle)?;
    let proof = local.prove(PartialWitness::new())?;
    original.verify(proof)?;
    assert!(builder(F::ONE).build_with_public_columns(load()).is_err());
    for k in 0..8 {
        let mut cached = load();
        match k {
            0 => cached.blinding = true,
            1 => cached.rate_bits += 1,
            2 => cached.degree_log -= 1,
            3 => cached.merkle_tree.leaves.push(vec![F::ONE]),
            4 => cached.merkle_tree.cap.0.clear(),
            5 => cached.merkle_tree.digests.clear(),
            6 => cached.polynomials[0].coeffs[0] += F::ONE,
            _ => {
                *cached
                    .polynomials
                    .last_mut()
                    .unwrap()
                    .coeffs
                    .last_mut()
                    .unwrap() += F::ONE
            }
        }
        assert!(builder(F::TWO).build_with_public_columns(cached).is_err());
    }
    Ok(())
}
