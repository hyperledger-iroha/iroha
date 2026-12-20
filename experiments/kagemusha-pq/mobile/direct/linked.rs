//! Opening and complete single-parent circuit tests. The payment test
//! constrains the monetary PLONK prefix and opens public columns against
//! the pinned root. Both tests use an independent FRI outer proof.

use super::*;
use crate::{B, suite::config};
use plonky2::{
    field::{polynomial::PolynomialCoeffs, types::Sample},
    fri::oracle::SALT_SIZE,
    hash::{hash_types::HashOutTarget, merkle_proofs::MerkleProofTarget},
    iop::{
        challenger::RecursiveChallenger, ext_target::ExtensionTarget, target::Target,
        witness::WitnessWrite,
    },
    util::reducing::ReducingFactorTarget,
};

type Ext = ExtensionTarget<2>;

struct Row {
    words: Vec<Target>,
    path: MerkleProofTarget,
}

struct Opening {
    correction: Vec<Ext>,
    disclosure: Vec<Ext>,
    rows: Vec<Vec<Row>>,
}

fn dot(b: &mut B, weights: &[Ext], values: &[Ext]) -> Ext {
    assert_eq!(weights.len(), values.len());
    let mut sum = b.zero_extension();
    for (&w, &v) in weights.iter().zip(values) {
        sum = b.mul_add_extension(w, v, sum);
    }
    sum
}

fn reduce(b: &mut B, coeffs: &[Ext], x: Ext) -> Ext {
    ReducingFactorTarget::new(x).reduce(coeffs, b)
}

// Keep the uncompressed full rows as private inputs. These include P_0
// restored by the receiver. Repeated draws are constrained independently.
fn verify_opening(
    b: &mut B,
    sponge: &mut RecursiveChallenger<F, H, 2>,
    z: Ext,
    claims: &[Ext],
    roots: [HashOutTarget; 4],
    public: Option<(HashOutTarget, &[Ext])>,
) -> Opening {
    assert_eq!(claims.len(), COLUMNS + NEXT);
    let inverse = b.inverse(z.0[1]);
    let check = b.mul(inverse, z.0[1]);
    b.assert_one(check);
    let gz = b.mul_const_extension(F::primitive_root_of_unity(LOG_N), z);
    let weights = sponge.get_n_extension_challenges(b, COLUMNS + NEXT);
    let mut local = dot(b, &weights[..COLUMNS], &claims[..COLUMNS]);
    let fixed_weights = if let Some((_, fixed)) = public {
        let w = sponge.get_n_extension_challenges(b, fixed.len());
        let y = dot(b, &w, fixed);
        local = b.add_extension(local, y);
        w
    } else {
        Vec::new()
    };
    let shifted = dot(b, &weights[COLUMNS..], &claims[COLUMNS..]);

    let correction = b.add_virtual_extension_targets(CORRECTION);
    sponge.observe_extension_elements(&correction);
    sponge.observe_hash(&roots[3]);
    let rho = sponge.get_n_extension_challenges(b, R + 1);
    let disclosure = b.add_virtual_extension_targets(K);
    sponge.observe_extension_elements(&disclosure);
    let mut rows = Vec::with_capacity(QUERIES);
    let step = F::coset_shift().exp_u64((R - 1) as u64).inverse();
    let omega = F::primitive_root_of_unity(DEPTH);
    let widths = [WIDTHS[0], WIDTHS[1], WIDTHS[2] + 2, 2 * R];
    for query in sponge.get_n_challenges(b, QUERIES) {
        let bits = b.split_le(query, 64);
        // Canonical Goldilocks representatives, including the high boundary.
        let low = b.le_sum(bits[..32].iter());
        let high = b.le_sum(bits[32..].iter());
        let max = b.constant(F::from_canonical_u32(u32::MAX));
        let boundary = b.is_equal(high, max);
        let zero = b.zero();
        b.conditional_assert_eq(boundary.target, low, zero);
        let index = &bits[..DEPTH];
        let x0 = b.exp_from_bits_const_base(omega, index.iter().rev());
        let x = b.mul_const(F::coset_shift(), x0);
        let x_n = b.exp_power_of_2(x, LOG_N);
        let x_r = b.exp_power_of_2(x, R.ilog2() as usize);
        let point = b.mul_const(step, x_r);
        let x = b.convert_to_ext(x);
        let point = b.convert_to_ext(point);
        let mut row: Vec<Row> = (0..4)
            .map(|j| {
                let path_bits = if j == 3 {
                    &index[R.ilog2() as usize..]
                } else {
                    index
                };
                let words = b.add_virtual_targets(widths[j] + SALT_SIZE);
                let path = MerkleProofTarget {
                    siblings: b.add_virtual_hashes(path_bits.len()),
                };
                b.verify_merkle_proof::<H>(words.clone(), path_bits, roots[j], &path);
                Row { words, path }
            })
            .collect();
        let mut values = Vec::with_capacity(COLUMNS);
        for (tree, width) in row.iter().zip(WIDTHS) {
            values.extend(tree.words[..width].iter().map(|&t| b.convert_to_ext(t)));
        }
        let mask = ExtensionTarget([row[2].words[WIDTHS[2]], row[2].words[WIDTHS[2] + 1]]);
        let components: Vec<_> = row[3].words[..2 * R]
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(ExtensionTarget)
            .collect();
        let t = reduce(b, &components, x);
        let h = reduce(b, &correction, x);
        let d = reduce(b, &disclosure, point);
        let projection = dot(b, &rho[..R], &components);
        let last = b.mul_extension(point, components[R - 1]);
        let expected = b.mul_add_extension(rho[R], last, projection);
        b.connect_extension(d, expected);

        let mut w0 = dot(b, &weights[..COLUMNS], &values);
        if let Some((root, fixed)) = public {
            let words = b.add_virtual_targets(fixed.len());
            let path = MerkleProofTarget {
                siblings: b.add_virtual_hashes(index.len()),
            };
            b.verify_merkle_proof::<H>(words.clone(), index, root, &path);
            let fixed_row: Vec<_> = words.iter().map(|&x| b.convert_to_ext(x)).collect();
            let fx = dot(b, &fixed_weights, &fixed_row);
            w0 = b.add_extension(w0, fx);
            row.push(Row { words, path });
        }
        let w1 = dot(b, &weights[COLUMNS..], &values[WIDTHS[0]..WIDTHS[0] + NEXT]);
        let a = b.sub_extension(w0, local);
        let c = b.sub_extension(w1, shifted);
        let u = b.sub_extension(x, z);
        let v = b.sub_extension(x, gz);
        let uv = b.mul_extension(u, v);
        let delta = b.sub_extension(t, mask);
        let left = b.mul_extension(uv, delta);
        let va = b.mul_extension(v, a);
        let rhs = b.mul_add_extension(u, c, va);
        let lhs = b.scalar_mul_add_extension(x_n, h, left);
        b.connect_extension(lhs, rhs);
        rows.push(row);
    }
    Opening {
        correction,
        disclosure,
        rows,
    }
}

// The standalone component test isolates the private trees and omits PLONK.
fn circuit() -> (B, [HashOutTarget; 4], Vec<Ext>, Opening) {
    let mut b = B::new(config());
    let roots: [HashOutTarget; 4] = std::array::from_fn(|_| b.add_virtual_hash());
    let claims = b.add_virtual_extension_targets(COLUMNS + NEXT);
    let mut challenger = RecursiveChallenger::<F, H, 2>::new(&mut b);
    let domain = b.constant(F::from_canonical_u32(0x42415431));
    challenger.observe_element(domain);
    for &root in &roots[..3] {
        b.register_public_inputs(&root.elements);
        challenger.observe_hash(&root);
    }
    let z = challenger.get_extension_challenge(&mut b);
    for claim in &claims {
        b.register_public_inputs(&claim.0);
    }
    challenger.observe_extension_elements(&claims);
    let start = b.num_gates();
    let opening = verify_opening(&mut b, &mut challenger, z, &claims, roots, None);
    let count = b.num_gates() - start;
    println!(
        "linked_opening one_parent={count} both_parents={} budget={N}",
        2 * count
    );
    assert!(2 * count > N);
    (b, roots, claims, opening)
}

#[test]
fn linked_parent_opening_circuit_size() {
    let (_, _, _, opening) = circuit();
    assert_eq!(opening.rows.len(), QUERIES);
    assert_eq!(opening.correction.len(), CORRECTION);
    assert_eq!(opening.disclosure.len(), K);
}

// Use all three full commitments, independent polynomials and masks,
// and 64 draws. This is a PCS correctness test, not a payment benchmark.
#[test]
#[ignore = "full-domain commitments and a separate proof of the opening"]
fn prove_and_verify_batched_opening_in_circuit() -> Result<()> {
    let mut trees = Vec::new();
    let mut sponge = Sponge::new();
    sponge.observe_element(F::from_canonical_u32(0x42415431));
    for (phase, width) in WIDTHS.into_iter().enumerate() {
        let polys: Vec<_> = (0..width)
            .map(|_| PolynomialCoeffs::new(F::rand_vec(N)))
            .collect();
        let batch = source::commit(phase, &polys)?;
        sponge.observe_hash::<H>(batch.merkle_tree.cap.0[0]);
        trees.push(batch);
    }
    let batches: [Batch; 3] = trees
        .try_into()
        .map_err(|_| anyhow::anyhow!("phase count"))?;
    let z = sponge.get_extension_challenge::<2>();
    let gz = z * E::primitive_root_of_unity(LOG_N);
    let eval = |p: &PolynomialCoeffs<F>, a: E| {
        p.coeffs[..N]
            .iter()
            .rev()
            .fold(E::ZERO, |acc, &c| acc * a + E::from(c))
    };
    let mut claims = Vec::new();
    for (batch, width) in batches.iter().zip(WIDTHS) {
        claims.extend(batch.polynomials[..width].iter().map(|p| eval(p, z)));
    }
    claims.extend(batches[1].polynomials[..NEXT].iter().map(|p| eval(p, gz)));
    for claim in &claims {
        sponge.observe_elements(&FieldExtension::<2>::to_basefield_array(claim));
    }
    let weights = projection::Weights::draw(&mut sponge, z, &claims)?;
    let (t, h) = weights.response(&batches)?;
    let components = chunks::commit(&t)?;
    let rho = combine(&mut sponge, &h, components.merkle_tree.cap.0[0])?;
    let d = chunks::reveal(&components, &rho)?;
    for y in &d {
        sponge.observe_elements(&FieldExtension::<2>::to_basefield_array(y));
    }
    let (b, roots, ys, opening) = circuit();
    let mut pw = PartialWitness::new();
    pw.set_extension_targets(&ys, &claims)?;
    pw.set_extension_targets(&opening.correction, &h)?;
    pw.set_extension_targets(&opening.disclosure, &d)?;
    for (tree, root) in batches.iter().chain([&components]).zip(roots) {
        pw.set_hash_target(root, tree.merkle_tree.cap.0[0])?;
    }
    for (query, row) in sponge
        .get_n_challenges(QUERIES)
        .into_iter()
        .zip(&opening.rows)
    {
        let i = (query.to_canonical_u64() as usize) & ((1 << DEPTH) - 1);
        for (j, (tree, target)) in batches.iter().chain([&components]).zip(row).enumerate() {
            let index = if j == 3 { i >> R.ilog2() } else { i };
            let (words, path) = tree.open_row(index);
            assert_eq!(words.len(), target.words.len());
            pw.set_target_arr(&target.words, &words)?;
            assert_eq!(path.siblings.len(), target.path.siblings.len());
            for (&hash, sibling) in target.path.siblings.iter().zip(path.siblings) {
                pw.set_hash_target(hash, sibling)?;
            }
        }
    }
    drop((batches, components, opening));
    let data = b.build::<Config>();
    let mut proof = data.prove(pw)?;
    data.verify(proof.clone())?;
    for i in [0, 4, 8, 12, 12 + 2 * COLUMNS, 12 + 2 * (COLUMNS + NEXT) - 1] {
        proof.public_inputs[i] += F::ONE;
        assert!(data.verify(proof.clone()).is_err());
        proof.public_inputs[i] -= F::ONE;
    }
    println!(
        "linked_verified rows={} claims={} queries={QUERIES} altered_inputs_rejected=6",
        data.common.degree(),
        claims.len()
    );
    Ok(())
}

/// Prover-side inputs retained for one test only. All five rows at a draw
/// are witnessed from the original commitments. No row, mask or component
/// commitment is a public input of the outer proof.
pub(super) struct Parent<'a> {
    pub inputs: &'a [F],
    pub claims: &'a [E],
    pub fixed: &'a [E],
    pub correction: &'a [E],
    pub disclosure: &'a [E],
    pub draws: &'a [usize],
    pub batches: &'a [Batch; 3],
    pub components: &'a Batch,
}

impl Parent<'_> {
    pub(super) fn prove(self, v: &Verifier) -> Result<()> {
        let public = v.public_oracle()?;
        ensure!(self.draws.len() == QUERIES && self.fixed.len() == public.polynomials.len());
        let mut b = B::new(config());
        b.set_domain_separator(
            b"KP/BATCH/PARENT/1"
                .iter()
                .copied()
                .map(F::from_canonical_u8)
                .collect(),
        );
        let inputs = b.add_virtual_public_input_arr::<WIDTH>();
        let roots = std::array::from_fn(|_| b.add_virtual_hash());
        let claims = b.add_virtual_extension_targets(COLUMNS + NEXT);
        let fixed = b.add_virtual_extension_targets(self.fixed.len());
        let (mut sponge, z) = prefix::constrain(&mut b, v, &inputs, &roots, &claims, &fixed);
        let prefix = b.num_gates();
        let cap = b.constant_hash(v.data.verifier_only.constants_sigmas_cap.0[0]);
        let opening = verify_opening(&mut b, &mut sponge, z, &claims, roots, Some((cap, &fixed)));
        let count = b.num_gates();
        println!(
            "parent_circuit prefix={prefix} opening={} one_parent={count} twice={} budget={N} fixed={} queries={QUERIES}",
            count - prefix,
            count * 2,
            fixed.len()
        );
        let mut pw = PartialWitness::new();
        pw.set_target_arr(&inputs, self.inputs)?;
        pw.set_extension_targets(&claims, self.claims)?;
        pw.set_extension_targets(&fixed, self.fixed)?;
        pw.set_extension_targets(&opening.correction, self.correction)?;
        pw.set_extension_targets(&opening.disclosure, self.disclosure)?;
        for (tree, root) in self.batches.iter().chain([self.components]).zip(roots) {
            pw.set_hash_target(root, tree.merkle_tree.cap.0[0])?;
        }
        for (&index, row) in self.draws.iter().zip(&opening.rows) {
            ensure!(row.len() == 5);
            for (j, (tree, target)) in self
                .batches
                .iter()
                .chain([self.components, public])
                .zip(row)
                .enumerate()
            {
                let address = if j == 3 { index / R } else { index };
                let (values, proof) = tree.open_row(address);
                ensure!(
                    values.len() == target.words.len()
                        && proof.siblings.len() == target.path.siblings.len()
                );
                pw.set_target_arr(&target.words, &values)?;
                for (&digest, sibling) in target.path.siblings.iter().zip(proof.siblings) {
                    pw.set_hash_target(digest, sibling)?;
                }
            }
        }
        drop(opening);
        let data = b.build::<Config>();
        println!("parent_padded rows={}", data.common.degree());
        let mut proof = data.prove(pw)?;
        ensure!(proof.public_inputs == self.inputs);
        data.verify(proof.clone())?;
        // Cover roster root, slot, sequence, operation, head and end of
        // the public history. The independent outer verifier sees only
        // the statement and its pinned circuit.
        for i in [0, 4, 5, 6, 7, WIDTH - 1] {
            proof.public_inputs[i] += F::ONE;
            ensure!(
                data.verify(proof.clone()).is_err(),
                "accepted changed parent statement"
            );
            proof.public_inputs[i] -= F::ONE;
        }
        println!(
            "parent_verified public_inputs={WIDTH} altered_inputs_rejected=6 outer_bytes={}",
            proof.to_bytes().len()
        );
        Ok(())
    }
}
