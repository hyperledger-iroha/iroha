//! Memory-bounded PLONK commitments for the pinned mobile prover.
//!
//! For n coefficients and expansion R, evaluation at i = r + R j is an
//! n-point FFT with shift g * omega^r. Bit reversal puts these n rows
//! together at block reverse(r). Accumulate group roots in that same order
//! before building the upper tree, so a cap subtree can span many stripes.
//! Retain the public cache's groups of four. Large private commitments use
//! groups of 64. Recover missing siblings from coefficients and replayable
//! leaf salts after sampling. No witness files.

use crate::{
    field::{
        extension::{Extendable, FieldExtension},
        fft::fft_root_table,
        polynomial::{PolynomialCoeffs, PolynomialValues},
        types::Field,
    },
    fri::oracle::{PolynomialBatch, SALT_SIZE},
    hash::{
        hash_types::RichField,
        merkle_proofs::MerkleProof,
        merkle_tree::{MerkleTree, merkle_tree_prove},
    },
    plonk::config::{GenericConfig, Hasher},
    util::{log2_strict, reverse_bits, reverse_index_bits_in_place},
};
use plonky2_maybe_rayon::*;
use rand::{
    SeedableRng,
    rngs::{ChaCha20Rng, SysRng},
};
use std::sync::Arc;

// The whole group must fit in a stripe and in one replayable salt run.
// Keep at least two group roots per cap entry for the upper Merkle proof.
const PRIVATE_GROUP: usize = 64;

fn group_size(blinded: bool, degree: usize, span: usize) -> usize {
    if blinded && degree >= PRIVATE_GROUP && span >= 2 * PRIVATE_GROUP {
        PRIVATE_GROUP
    } else if degree >= 4 && span >= 8 {
        4
    } else {
        1
    }
}

// Compress in leaf order. The opener visits the same level before each
// reduction to retain its sibling. No internal node survives commitment.
#[inline]
fn private_root<F: RichField, H: Hasher<F>>(
    mut hashes: [H::Hash; PRIVATE_GROUP],
    mut visit: impl FnMut(&[H::Hash]),
) -> H::Hash {
    let mut len = PRIVATE_GROUP;
    while len > 1 {
        visit(&hashes[..len]);
        len >>= 1;
        for i in 0..len {
            hashes[i] = H::two_to_one(hashes[2 * i], hashes[2 * i + 1]);
        }
    }
    hashes[0]
}

// A private batch at 2^21 leaves would otherwise keep 64 MiB of salts.
// Only the three private oracles of one proof share a replay source. It is
// independent of witness blinding, the next proof and diagnostic batches.
// Never serialize it or expose a stream key. ChaCha20Rng redacts Debug.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Salts {
    Public,
    Wire(Arc<ChaCha20Rng>),
    Products(Arc<ChaCha20Rng>),
    Quotient(Arc<ChaCha20Rng>),
}

impl Salts {
    fn fresh() -> anyhow::Result<Arc<ChaCha20Rng>> {
        ChaCha20Rng::try_from_rng(&mut SysRng)
            .map(Arc::new)
            .map_err(|_| anyhow::anyhow!("operating system entropy required for FRI blinding"))
    }

    // Every stream covers a power-of-two run of at most 256 consecutive
    // Merkle leaves. Replaying the field sampler from the stream boundary
    // also reproduces draws that needed rejection sampling. No assumption
    // about the number of random bytes consumed by a field element.
    fn fill<F: RichField>(&self, first: usize, rows: usize, out: &mut [F]) -> anyhow::Result<()> {
        let (key, phase) = match self {
            Self::Public => {
                assert!(out.is_empty());
                return Ok(());
            }
            Self::Wire(key) => (key, None),
            Self::Products(key) => (key, Some(2)),
            Self::Quotient(key) => (key, Some(3)),
        };
        assert_eq!(first % rows, 0);
        assert_eq!(out.len(), rows * SALT_SIZE);
        let mut rng = ChaCha20Rng::from_seed(key.get_seed());
        rng.set_stream((first / rows) as u64);
        for word in out.iter_mut() {
            *word = F::sample(&mut rng);
        }
        // The four wire salt words seed only this Merkle leaf. Both stripe
        // construction and open_row pass the absolute, bit-reversed tree
        // position. Sampling exhaustion must never fall back to raw salts.
        if let Some(phase) = phase {
            for (i, seed) in out.as_chunks_mut::<SALT_SIZE>().0.iter_mut().enumerate() {
                *seed = crate::fri::leaf::derive::<F>(*seed, first + i, phase)
                    .ok_or_else(|| anyhow::anyhow!("private leaf salt sampling exhausted"))?;
            }
        }
        Ok(())
    }
}

// Reproduce the backend's in-order sibling pairs from already hashed leaves.
// Each root belongs in its parent's slice, or in the cap for a full subtree.
fn subtree<F: RichField, H: Hasher<F>>(leaves: &[H::Hash], nodes: &mut [H::Hash]) -> H::Hash {
    debug_assert_eq!(nodes.len(), 2 * (leaves.len() - 1));
    if leaves.len() == 1 {
        return leaves[0];
    }
    let (left, right) = leaves.split_at(leaves.len() / 2);
    let (a, b) = nodes.split_at_mut(nodes.len() / 2);
    let (left_root, left_nodes) = a.split_last_mut().unwrap();
    let (right_root, right_nodes) = b.split_first_mut().unwrap();
    // Stop splitting work between workers at small subtrees.
    let (l, r) = if leaves.len() >= 128 {
        join(
            || subtree::<F, H>(left, left_nodes),
            || subtree::<F, H>(right, right_nodes),
        )
    } else {
        (
            subtree::<F, H>(left, left_nodes),
            subtree::<F, H>(right, right_nodes),
        )
    };
    *left_root = l;
    *right_root = r;
    H::two_to_one(l, r)
}

// Evaluate the four residue classes modulo 4 independently in x^4, then
// combine in x. Goldilocks can reduce each product and addend together.
#[inline]
fn residues<F: RichField>(coefficients: &[F], x: F) -> [F; 4] {
    let x2 = x * x;
    let x4 = x2 * x2;
    let (groups, tail) = coefficients.as_chunks::<4>();
    let mut lanes = [F::ZERO; 4];
    lanes[..tail.len()].copy_from_slice(tail);
    for group in groups.iter().rev() {
        for (lane, &c) in lanes.iter_mut().zip(group) {
            *lane = c.multiply_accumulate(*lane, x4);
        }
    }
    lanes
}

#[inline]
fn recombine<F: RichField>(lanes: [F; 4], x: F) -> F {
    lanes
        .into_iter()
        .rev()
        .fold(F::ZERO, |acc, c| c.multiply_accumulate(acc, x))
}

// Heap order, with index 0 unused. At a node with m coefficients the
// multiplier is x^(m/2) for the even half of its coset and its negative
// for the odd half. Both children's multipliers square to opposite values,
// so only the left child is used to recover the parent's multiplier.
fn coset_twiddles<F: RichField>(degree_log: usize, shift: F) -> Vec<F> {
    let n = 1usize << degree_log;
    let mut roots = vec![F::ZERO; n];
    if n > 1 {
        let omega = F::primitive_root_of_unity(degree_log);
        let mut x = shift;
        for root in &mut roots[n / 2..] {
            *root = x;
            x *= omega;
        }
        reverse_index_bits_in_place(&mut roots[n / 2..]);
        for parent in (1..n / 2).rev() {
            roots[parent] = roots[2 * parent].square();
        }
    }
    roots
}

// Evaluate a(x) + x^(m/2) b(x) on the two child cosets. Splitting the
// exponent by its least significant bit first produces Merkle order.
// The shift is already in the multipliers shared by every column.
fn coset_fft_in_leaf_order<F: RichField>(values: &mut [F], roots: &[F]) {
    debug_assert_eq!(values.len(), roots.len());
    let mut len = values.len();
    while len > 4 || len == 2 {
        let groups = values.len() / len;
        for (chunk, &root) in values.chunks_exact_mut(len).zip(&roots[groups..2 * groups]) {
            let (lo, hi) = chunk.split_at_mut(len / 2);
            for (a, b) in lo.iter_mut().zip(hi) {
                let t = *b * root;
                *b = *a - t;
                *a += t;
            }
        }
        len >>= 1;
    }
    // The two shortest stages account for most chunks. Keep a quartet
    // together and avoid the inner loops for these tiny butterflies.
    if len == 4 {
        let n = values.len();
        for (block, chunk) in values.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let [a, b, c, d] = *chunk;
            let t = roots[n / 4 + block];
            let (c, d) = (c * t, d * t);
            let u = (b + d) * roots[n / 2 + 2 * block];
            let v = (b - d) * roots[n / 2 + 2 * block + 1];
            *chunk = [a + c + u, a + c - u, a - c + v, a - c - v];
        }
    }
}

// Low leaf bits become high exponent bits under bit reversal. The group
// is therefore a complete coset x * <omega_64> in bit-reversed order.
// Evaluate p_j(x^64) for p(X) = sum_j X^j p_j(X^64) in one pass, then
// transform those 64 coefficients with the same shifted FFT as the prover.
fn private_rows<F: RichField>(polynomials: &[PolynomialCoeffs<F>], x: F, salts: &[F]) -> Vec<F> {
    let width = polynomials.len() + SALT_SIZE;
    let mut rows = vec![F::ZERO; PRIVATE_GROUP * width];
    let roots = coset_twiddles(log2_strict(PRIVATE_GROUP), x);
    let step = x.exp_u64(PRIVATE_GROUP as u64);
    for (column, p) in polynomials.iter().enumerate() {
        let (chunks, tail) = p.coeffs.as_chunks::<PRIVATE_GROUP>();
        assert!(tail.is_empty());
        let mut lanes = [F::ZERO; PRIVATE_GROUP];
        for chunk in chunks.iter().rev() {
            for (lane, &c) in lanes.iter_mut().zip(chunk) {
                *lane = c.multiply_accumulate(*lane, step);
            }
        }
        coset_fft_in_leaf_order(&mut lanes, &roots);
        for (row, value) in rows.chunks_exact_mut(width).zip(lanes) {
            row[column] = value;
        }
    }
    assert_eq!(salts.len(), PRIVATE_GROUP * SALT_SIZE);
    for (row, salt) in rows
        .chunks_exact_mut(width)
        .zip(salts.chunks_exact(SALT_SIZE))
    {
        row[polynomials.len()..].copy_from_slice(salt);
    }
    rows
}

impl<F: RichField + Extendable<D>, C: GenericConfig<D, F = F>, const D: usize>
    PolynomialBatch<F, C, D>
{
    /// Evaluate the first FRI codeword. The shift and all evaluation
    /// points belong to the base field. Scale both coordinates together,
    /// then use independent short base-field FFTs with a shared root table.
    pub fn fri_lde(
        poly: &PolynomialCoeffs<F::Extension>,
        rate_bits: usize,
    ) -> PolynomialValues<F::Extension> {
        let size = poly.len();
        let log = log2_strict(size);
        assert!(log <= F::TWO_ADICITY && rate_bits <= log);
        let stripes = 1 << rate_bits;
        let degree = size >> rate_bits;
        // This optimization only applies to zero padding. Do not change
        // the evaluation of any higher-degree or singleton input.
        if degree < 2 || poly.coeffs[degree..].iter().any(|x| !x.is_zero()) {
            return poly.coset_fft(F::coset_shift().into());
        }
        let omega = F::primitive_root_of_unity(log);
        let roots = fft_root_table::<F>(degree);
        let columns: Vec<[_; D]> = (0..stripes)
            .into_par_iter()
            .map(|r| {
                let shift = F::coset_shift() * omega.exp_u64(r as u64);
                let mut parts: [Vec<F>; D] = core::array::from_fn(|_| Vec::with_capacity(degree));
                for (coefficient, weight) in poly.coeffs[..degree].iter().zip(shift.powers()) {
                    for (part, x) in parts.iter_mut().zip(coefficient.to_basefield_array()) {
                        part.push(x * weight);
                    }
                }
                parts.map(|part| {
                    PolynomialCoeffs::new(part)
                        .fft_with_options(None, Some(&roots))
                        .values
                })
            })
            .collect();
        // Preserve natural order. The backend bit-reverses exactly once
        // before grouping the evaluations into FRI leaves.
        let values = (0..size)
            .into_par_iter()
            .map(|i| {
                let column = &columns[i % stripes];
                F::Extension::from_basefield_array(core::array::from_fn(|j| {
                    column[j][i >> rate_bits]
                }))
            })
            .collect();
        PolynomialValues::new(values)
    }

    /// Attach an authenticated, unsalted four-leaf cache to freshly computed
    /// public columns. The caller must have pinned the file and must compare
    /// the resulting circuit key. Never use this for witness commitments.
    pub(crate) fn restore_public(
        mut self,
        polynomials: &[PolynomialCoeffs<F>],
        degree_log: usize,
        rate_bits: usize,
        cap_height: usize,
    ) -> anyhow::Result<Self> {
        let size = 1usize << (degree_log + rate_bits);
        let cap = 1usize << cap_height;
        let tree = &self.merkle_tree;
        anyhow::ensure!(
            !self.blinding
                && matches!(self.compact_salts, None | Some(Salts::Public))
                && self.degree_log == degree_log
                && self.rate_bits == rate_bits
                && degree_log >= 2
                && size / cap >= 8
                && tree.leaves.is_empty()
                && tree.cap.len() == cap
                && tree.digests.len() == 2 * (size / 4 - cap)
                && self.polynomials == polynomials,
            "public cache differs from local circuit"
        );
        self.compact_salts = Some(Salts::Public);
        Ok(self)
    }

    /// Commit to the same coset and tree as from_coeffs, retaining no LDE table.
    /// A cap subtree may contain multiple stripes or be part of one.
    pub fn from_stripes(
        polynomials: Vec<PolynomialCoeffs<F>>,
        rate_bits: usize,
        blinding: bool,
        cap_height: usize,
    ) -> Self {
        // Standalone public and diagnostic commitments keep their original
        // behavior. A diagnostic blinding is independent of the proof.
        let salts = if blinding {
            Salts::Wire(Salts::fresh().expect("could not seed standalone FRI blinding"))
        } else {
            Salts::Public
        };
        Self::from_proof_stripes(polynomials, rate_bits, salts, cap_height)
            .expect("standalone commitments never use a derived phase")
    }

    /// Create all three sources exactly once per proof. A mixed private
    /// configuration must fail before building or publishing a commitment.
    pub(crate) fn proof_salts(blinded: [bool; 3]) -> anyhow::Result<[Salts; 3]> {
        match blinded {
            [false, false, false] => Ok([Salts::Public, Salts::Public, Salts::Public]),
            [true, true, true] => {
                let source = Salts::fresh()?;
                Ok([
                    Salts::Wire(Arc::clone(&source)),
                    Salts::Products(Arc::clone(&source)),
                    Salts::Quotient(source),
                ])
            }
            _ => anyhow::bail!("inconsistent private PLONK oracle blinding"),
        }
    }

    /// Consume the phase-specific replay source. All three private PLONK
    /// batches have the same degree, rate and Merkle indexing.
    pub(crate) fn from_proof_stripes(
        polynomials: Vec<PolynomialCoeffs<F>>,
        rate_bits: usize,
        salts: Salts,
        cap_height: usize,
    ) -> anyhow::Result<Self> {
        let blinding = !matches!(salts, Salts::Public);
        let degree = polynomials[0].len();
        let degree_log = log2_strict(degree);
        assert!(polynomials.iter().all(|p| p.len() == degree));
        assert!(degree_log + rate_bits <= F::TWO_ADICITY);
        assert!(cap_height <= degree_log + rate_bits);
        let count = degree << rate_bits;
        let cap_len = 1usize << cap_height;
        let salt_width = if blinding { SALT_SIZE } else { 0 };
        let stream_rows = degree.min(256);
        let mut stripe_salts = vec![F::ZERO; degree * salt_width];
        let mut batch = Self {
            polynomials,
            degree_log,
            rate_bits,
            blinding,
            compact_salts: Some(salts),
            merkle_tree: MerkleTree::default(),
        };
        let group_len = group_size(blinding, degree, count / cap_len);
        let groups = count / group_len;
        let mut roots = Vec::with_capacity(groups);
        for block in 0..(1usize << rate_bits) {
            let columns = batch.stripe_columns::<false>(reverse_bits(block, rate_bits));
            if blinding {
                let source = batch.compact_salts.as_ref().unwrap();
                stripe_salts
                    .par_chunks_exact_mut(stream_rows * SALT_SIZE)
                    .enumerate()
                    .try_for_each(|(i, salts)| {
                        source.fill(block * degree + i * stream_rows, stream_rows, salts)
                    })?;
            }
            // Both columns and salts are in leaf order. Hash each group
            // directly into its parent without retaining a stripe of hashes.
            let stripe_groups = degree / group_len;
            roots.par_extend((0..stripe_groups).into_par_iter().map_init(
                || Vec::with_capacity(columns.len() + salt_width),
                |leaf, group| {
                    let mut hash = |row: usize| {
                        let start = row * salt_width;
                        leaf.clear();
                        leaf.extend(columns.iter().map(|c| c[row]));
                        leaf.extend_from_slice(&stripe_salts[start..start + salt_width]);
                        C::Hasher::hash_leaf(leaf)
                    };
                    let row = group * group_len;
                    if group_len == PRIVATE_GROUP {
                        return private_root::<F, C::Hasher>(
                            core::array::from_fn(|i| hash(row + i)),
                            |_| {},
                        );
                    }
                    if group_len == 1 {
                        return hash(group);
                    }
                    let left = C::Hasher::two_to_one(hash(row), hash(row + 1));
                    let right = C::Hasher::two_to_one(hash(row + 2), hash(row + 3));
                    C::Hasher::two_to_one(left, right)
                },
            ));
        }
        assert_eq!(roots.len(), groups);
        let tree = &mut batch.merkle_tree;
        tree.digests.reserve_exact(2 * (groups - cap_len));
        tree.cap.0.reserve_exact(cap_len);
        for chunk in roots.chunks_exact(groups / cap_len) {
            let start = tree.digests.len();
            tree.digests.resize(start + 2 * (chunk.len() - 1), chunk[0]);
            tree.cap
                .0
                .push(subtree::<F, C::Hasher>(chunk, &mut tree.digests[start..]));
        }
        assert_eq!(tree.digests.len(), 2 * (groups - cap_len));
        assert_eq!(tree.cap.len(), cap_len);
        Ok(batch)
    }

    /// Natural-order columns at indices residue + R * j, excluding leaf salts.
    pub fn stripe(&self, residue: usize) -> Vec<Vec<F>> {
        self.stripe_columns::<true>(residue)
    }

    fn stripe_columns<const NATURAL: bool>(&self, residue: usize) -> Vec<Vec<F>> {
        assert!(residue < 1usize << self.rate_bits);
        let omega = F::primitive_root_of_unity(self.degree_log + self.rate_bits);
        let shift = F::coset_shift() * omega.exp_u64(residue as u64);
        let roots = coset_twiddles(self.degree_log, shift);
        self.polynomials
            .par_iter()
            .map(|poly| {
                let mut column = poly.coeffs.clone();
                coset_fft_in_leaf_order(&mut column, &roots);
                if NATURAL {
                    reverse_index_bits_in_place(&mut column);
                }
                column
            })
            .collect()
    }

    /// Return the authenticated row at a bit-reversed Merkle index. Sampled
    /// points are evaluated directly, so opening needs no full-domain FFT.
    pub fn open_row(&self, leaf: usize) -> (Vec<F>, MerkleProof<F, C::Hasher>) {
        let tree = &self.merkle_tree;
        let Some(source) = &self.compact_salts else {
            return (tree.get(leaf).to_vec(), tree.prove(leaf));
        };
        let bits = self.degree_log + self.rate_bits;
        let count = 1usize << bits;
        assert!(leaf < count);
        let cap_height = log2_strict(tree.cap.len());
        let group_len = group_size(self.blinding, 1 << self.degree_log, count / tree.cap.len());
        let start = leaf & !(group_len - 1);
        let x = F::coset_shift()
            * F::primitive_root_of_unity(bits).exp_u64(reverse_bits(start, bits) as u64);
        // The whole group belongs to one stream, even for a tiny stripe.
        let width = if self.blinding { SALT_SIZE } else { 0 };
        let stream_rows = (1usize << self.degree_log).min(256);
        let first = start & !(stream_rows - 1);
        let mut salts = vec![F::ZERO; stream_rows * width];
        // The immutable source replayed here already generated and checked
        // every leaf when constructing this commitment. No external seed or
        // nonce can reach this local prover path.
        source
            .fill(first, stream_rows, &mut salts)
            .expect("salt replay must match the successfully committed stripe");
        let salt = |i: usize| {
            let j = i - first;
            &salts[j * width..(j + 1) * width]
        };
        if group_len == PRIVATE_GROUP {
            let offset = (start - first) * SALT_SIZE;
            let rows = private_rows(
                &self.polynomials,
                x,
                &salts[offset..offset + PRIVATE_GROUP * SALT_SIZE],
            );
            let stride = self.polynomials.len() + SALT_SIZE;
            let row = |i: usize| &rows[i * stride..(i + 1) * stride];
            let mut siblings = Vec::with_capacity(bits - cap_height);
            let mut slot = leaf - start;
            private_root::<F, C::Hasher>(
                core::array::from_fn(|i| C::Hasher::hash_leaf(row(i))),
                |level| {
                    siblings.push(level[slot ^ 1]);
                    slot >>= 1;
                },
            );
            siblings.extend(merkle_tree_prove::<F, C::Hasher>(
                leaf / PRIVATE_GROUP,
                count / PRIVATE_GROUP,
                cap_height,
                &tree.digests,
            ));
            return (row(leaf - start).to_vec(), MerkleProof { siblings });
        }
        if group_len == 1 {
            let mut row = Vec::with_capacity(self.polynomials.len() + SALT_SIZE);
            row.extend(
                self.polynomials
                    .iter()
                    .map(|p| recombine(residues(&p.coeffs, x), x)),
            );
            row.extend_from_slice(salt(leaf));
            let siblings =
                merkle_tree_prove::<F, C::Hasher>(leaf, count, cap_height, &tree.digests);
            return (row, MerkleProof { siblings });
        }

        // Reversing the two low index bits gives exponents 0, 2, 1,
        // 3 modulo four. All four evaluations share the same x^4.
        let ix = x * F::primitive_root_of_unity(2);
        let points = [x, -x, ix, -ix];
        let mut rows: [_; 4] =
            core::array::from_fn(|_| Vec::with_capacity(self.polynomials.len() + SALT_SIZE));
        for p in &self.polynomials {
            let lanes = residues(&p.coeffs, x);
            for (row, z) in rows.iter_mut().zip(points) {
                row.push(recombine(lanes, z));
            }
        }
        for (i, row) in rows.iter_mut().enumerate() {
            row.extend_from_slice(salt(start + i));
        }
        let slot = leaf - start;
        let other = (slot & 2) ^ 2;
        let mut siblings = Vec::with_capacity(bits - cap_height);
        siblings.push(C::Hasher::hash_leaf(&rows[slot ^ 1]));
        siblings.push(C::Hasher::two_to_one(
            C::Hasher::hash_leaf(&rows[other]),
            C::Hasher::hash_leaf(&rows[other + 1]),
        ));
        siblings.extend(merkle_tree_prove::<F, C::Hasher>(
            leaf >> 2,
            count >> 2,
            cap_height,
            &tree.digests,
        ));
        (core::mem::take(&mut rows[slot]), MerkleProof { siblings })
    }
}
