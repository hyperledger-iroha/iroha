//! Memory-bounded PLONK commitments for the pinned mobile prover.
//!
//! For n coefficients and expansion R, evaluation at i = r + R j is an
//! n-point FFT with shift g * omega^r. Bit reversal puts these n rows
//! together at block reverse(r). Each block is a union of whole cap
//! subtrees, so the digest and cap arrays concatenate in block order.
//! The prover keeps coefficients, authentication nodes and original salts.
//! Quotient evaluation regenerates one block at a time and FRI opens only
//! the challenged rows. No witness material is spilled to disk.

use crate::{
    field::{
        extension::Extendable, fft::fft_root_table, polynomial::PolynomialCoeffs, types::Field,
    },
    fri::oracle::{PolynomialBatch, SALT_SIZE},
    hash::{
        hash_types::RichField,
        merkle_proofs::MerkleProof,
        merkle_tree::{MerkleTree, merkle_tree_prove},
    },
    plonk::config::GenericConfig,
    util::{log2_strict, reverse_bits},
};
use plonky2_maybe_rayon::*;

impl<F: RichField + Extendable<D>, C: GenericConfig<D, F = F>, const D: usize>
    PolynomialBatch<F, C, D>
{
    /// Commit to the same coset and tree as from_coeffs, retaining no LDE table.
    /// The pinned mobile profile uses rate_bits = 3 and cap_height = 4.
    pub fn from_stripes(
        polynomials: Vec<PolynomialCoeffs<F>>,
        rate_bits: usize,
        blinding: bool,
        cap_height: usize,
    ) -> Self {
        let degree = polynomials[0].len();
        let degree_log = log2_strict(degree);
        assert!(polynomials.iter().all(|p| p.len() == degree));
        assert!(degree_log + rate_bits <= F::TWO_ADICITY);
        assert!(rate_bits <= cap_height && cap_height <= degree_log + rate_bits);
        let count = degree << rate_bits;
        let cap_len = 1usize << cap_height;
        let salt_width = if blinding { SALT_SIZE } else { 0 };
        // Sample once per commitment. Retain these words in leaf order
        // until the Fiat-Shamir queries are known.
        let salts = if blinding {
            F::rand_vec(count * salt_width)
        } else {
            Vec::new()
        };
        let mut batch = Self {
            polynomials,
            degree_log,
            rate_bits,
            blinding,
            compact_salts: Some(salts),
            merkle_tree: MerkleTree::default(),
        };
        batch
            .merkle_tree
            .digests
            .reserve_exact(2 * (count - cap_len));
        batch.merkle_tree.cap.0.reserve_exact(cap_len);
        for block in 0..(1usize << rate_bits) {
            let columns = batch.stripe(reverse_bits(block, rate_bits));
            let salts = batch.compact_salts.as_ref().unwrap();
            let leaves = (0..degree)
                .into_par_iter()
                .map(|j| {
                    let row = reverse_bits(j, degree_log);
                    let start = (block * degree + j) * salt_width;
                    let mut leaf = Vec::with_capacity(columns.len() + salt_width);
                    leaf.extend(columns.iter().map(|c| c[row]));
                    leaf.extend_from_slice(&salts[start..start + salt_width]);
                    leaf
                })
                .collect();
            drop(columns);
            let tree = MerkleTree::<F, C::Hasher>::new(leaves, cap_height - rate_bits);
            batch.merkle_tree.digests.extend(tree.digests);
            batch.merkle_tree.cap.0.extend(tree.cap.0);
        }
        assert_eq!(batch.merkle_tree.digests.len(), 2 * (count - cap_len));
        assert_eq!(batch.merkle_tree.cap.len(), cap_len);
        batch
    }

    /// Natural-order columns at indices residue + R * j, excluding leaf salts.
    pub fn stripe(&self, residue: usize) -> Vec<Vec<F>> {
        assert!(residue < 1usize << self.rate_bits);
        let omega = F::primitive_root_of_unity(self.degree_log + self.rate_bits);
        let shift = F::coset_shift() * omega.exp_u64(residue as u64);
        let degree = 1usize << self.degree_log;
        let powers: Vec<_> = shift.powers().take(degree).collect();
        let roots = fft_root_table::<F>(degree);
        self.polynomials
            .par_iter()
            .map(|poly| {
                let coeffs = poly
                    .coeffs
                    .iter()
                    .zip(&powers)
                    .map(|(&a, &x)| a * x)
                    .collect();
                PolynomialCoeffs::new(coeffs)
                    .fft_with_options(None, Some(&roots))
                    .values
            })
            .collect()
    }

    /// Return the authenticated row at a bit-reversed Merkle index. Sampled
    /// points are evaluated directly, so opening needs no full-domain FFT.
    pub fn open_row(&self, leaf: usize) -> (Vec<F>, MerkleProof<F, C::Hasher>) {
        let tree = &self.merkle_tree;
        let Some(salts) = &self.compact_salts else {
            return (tree.get(leaf).to_vec(), tree.prove(leaf));
        };
        let bits = self.degree_log + self.rate_bits;
        let count = 1usize << bits;
        assert!(leaf < count);
        let x = F::coset_shift()
            * F::primitive_root_of_unity(bits).exp_u64(reverse_bits(leaf, bits) as u64);
        let mut row: Vec<_> = self.polynomials.iter().map(|p| p.eval(x)).collect();
        if self.blinding {
            row.extend_from_slice(&salts[leaf * SALT_SIZE..(leaf + 1) * SALT_SIZE]);
        }
        let siblings = merkle_tree_prove::<F, C::Hasher>(
            leaf,
            count,
            log2_strict(tree.cap.len()),
            &tree.digests,
        );
        (row, MerkleProof { siblings })
    }
}
