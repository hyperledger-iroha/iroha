//! Differential tests for the staged qp-plonky2 striped FRI oracle.

use plonky2::{
    field::{goldilocks_field::GoldilocksField as F, polynomial::PolynomialCoeffs, types::Field},
    fri::oracle::{PolynomialBatch, SALT_SIZE},
    hash::{merkle_proofs::verify_merkle_proof_to_cap, merkle_tree::MerkleTree},
    plonk::config::{GenericConfig, PoseidonGoldilocksConfig as C},
    util::timing::TimingTree,
};

type Batch = PolynomialBatch<F, C, 2>;
type H = <C as GenericConfig<2>>::Hasher;

const RATE_BITS: usize = 3;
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

fn dense(polys: &[PolynomialCoeffs<F>], blinded: bool, cap_height: usize) -> Batch {
    Batch::from_coeffs(
        polys.to_vec(),
        RATE_BITS,
        blinded,
        cap_height,
        &mut TimingTree::default(),
        None,
    )
}

fn check_stripes(batch: &Batch, reference: &Batch, degree_log: usize) {
    let degree = 1 << degree_log;
    let lde_log = degree_log + RATE_BITS;
    let omega = F::primitive_root_of_unity(lde_log);
    for residue in 0..STRIPES {
        let columns = batch.stripe(residue);
        assert_eq!(columns.len(), reference.polynomials.len());
        for (column, values) in columns.iter().enumerate() {
            assert_eq!(values.len(), degree);
            for (j, &value) in values.iter().enumerate() {
                let i = residue + STRIPES * j;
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
    assert_eq!(batch.merkle_tree.digests, expected.digests);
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
fn striped_evaluations_and_openings_match_dense_commitments() {
    for (degree_log, cap_height) in [(4, 3), (4, 4), (5, 3), (5, 4)] {
        for width in [1, 17, 130] {
            let polys = polynomials(width, 1 << degree_log);
            let reference = dense(&polys, false, cap_height);
            let plain = Batch::from_stripes(polys.clone(), RATE_BITS, false, cap_height);
            check_stripes(&plain, &reference, degree_log);
            check_openings(&plain, &reference.merkle_tree);

            let blinded = Batch::from_stripes(polys, RATE_BITS, true, cap_height);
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

#[test]
fn dense_open_row_uses_the_original_committed_leaves() {
    let batch = dense(&polynomials(17, 16), true, 4);
    assert_eq!(batch.merkle_tree.leaves.len(), 16 * STRIPES);
    check_openings(&batch, &batch.merkle_tree);
}
