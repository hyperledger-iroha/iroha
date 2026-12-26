//! Verify two independently packed Send proofs inside a genuine return Receive.
//! Only the pinned key and public polynomial commitment are circuit constants.
//! The Receive is terminal. It has a separate verifier and cannot replace a
//! cyclic wallet proof.
use super::*;
use crate::{
    B,
    authorization::Signature,
    codec,
    relation::{Inputs, Opening as Owner, RECEIVE, Step, WIDTH},
};
use plonky2::{
    fri::{
        proof::FriProofTarget,
        structure::{FriOpeningBatchTarget, FriOpeningsTarget},
        witness_util::set_fri_proof_target,
    },
    hash::{hash_types::HashOutTarget, merkle_proofs::MerkleProofTarget},
    iop::{
        challenger::RecursiveChallenger,
        ext_target::ExtensionTarget,
        target::{BoolTarget, Target},
        witness::WitnessWrite,
    },
    plonk::{vanishing_poly::eval_vanishing_poly_circuit, vars::EvaluationTargets},
};
type Ext = ExtensionTarget<2>;
type Hash = HashOutTarget;
type Transcript = RecursiveChallenger<F, H, 2>;
mod top;
use top::{Assignment, Top, Visits};
struct Parent {
    trees: [Top; 7],
    public: Vec<Target>,
    fields: Vec<Target>,
    tail: FriProofTarget<2>,
}
impl Parent {
    fn set(
        &self,
        pw: &mut PartialWitness<F>,
        public: &[F],
        p: &Packed,
        indices: &[usize],
    ) -> Result<()> {
        ensure!(indices.len() == QUERIES);
        let mut trees: [Assignment; 7] = std::array::from_fn(|_| Assignment::default());
        for ((&i, openings), round) in indices
            .iter()
            .zip(&p.queries)
            .zip(&p.tail.proof.query_round_proofs)
        {
            for (tree, path) in trees[..4].iter_mut().zip(openings) {
                tree.path(i, &path.row, &path.siblings)?;
            }
            let mut position = i;
            for (tree, step) in trees[4..].iter_mut().zip(&round.steps) {
                position >>= 4;
                let row = step.evals.iter().flat_map(|x| x.0).collect::<Vec<_>>();
                tree.path(position, &row, &step.merkle_proof.siblings)?;
            }
        }
        for (tree, target) in trees.iter().zip(&self.trees) {
            tree.set(pw, target)?;
        }
        pw.set_target_arr(&self.public, public)?;
        pw.set_target_arr(&self.fields, &p.fields()[..self.fields.len()])?;
        set_fri_proof_target(pw, &self.tail, &p.tail.proof)
    }
}
struct Reader(std::vec::IntoIter<Target>);
impl Reader {
    fn next(&mut self) -> Target {
        self.0.next().expect("static opening layout")
    }
    fn digest(&mut self) -> Hash {
        HashOutTarget {
            elements: std::array::from_fn(|_| self.next()),
        }
    }
    fn open(&mut self, b: &mut B, bits: &[BoolTarget], trees: &[Top; 7]) -> Vec<Target> {
        let mut values = Vec::with_capacity(GROUPS);
        for (j, tree) in trees[..4].iter().enumerate() {
            let n = WIDTHS[j] + if j == 0 { 0 } else { SALT };
            let leaf: Vec<_> = (0..n).map(|_| self.next()).collect();
            values.extend_from_slice(&leaf[..WIDTHS[j]]);
            let siblings = (0..BITS).map(|_| self.digest()).collect();
            tree.verify(b, leaf, bits, &MerkleProofTarget { siblings });
        }
        values
    }
}
fn eval(b: &mut B, values: &[Ext], x: Ext) -> Ext {
    plonky2::util::reducing::ReducingFactorTarget::new(x).reduce(values, b)
}

/// Goldilocks has modulus (2^32-1)*2^32+1. Enforce the unique integer
/// representative before reading the 23 low bits and testing distinct T.
fn index(b: &mut B, challenge: Target, previous: &mut Vec<Target>) -> Vec<BoolTarget> {
    let mut bits = b.split_le(challenge, 64);
    let lo = b.le_sum(bits[..32].iter());
    let hi = b.le_sum(bits[32..].iter());
    let max = b.constant(F::from_canonical_u32(u32::MAX));
    let carry = b.is_equal(hi, max);
    let zero = b.zero();
    b.conditional_assert_eq(carry.target, lo, zero);
    bits.truncate(BITS);
    let t = b.le_sum(bits[2..].iter());
    let product = previous.iter().fold(b.one(), |acc, &other| {
        let delta = b.sub(t, other);
        b.mul(acc, delta)
    });
    let _ = b.inverse(product);
    previous.push(t);
    bits
}

struct Reduction {
    points: [Ext; 2],
    weights: Vec<Ext>,
    residues: [[Ext; 4]; 2],
}
impl Reduction {
    fn bind(b: &mut B, c: &mut Transcript, common: &Common, z: Ext, y: &[Ext]) -> Self {
        let w = b.mul_const_extension(F::primitive_root_of_unity(15), z);
        let _ = b.inverse(z.0[0]);
        let neg = b.neg(z.0[1]);
        let delta = b.sub_extension(w, ExtensionTarget([z.0[0], neg]));
        let _ = b.inverse_extension(delta);
        c.observe_extension_elements(y);
        let claims = FriOpeningsTarget {
            batches: vec![
                FriOpeningBatchTarget {
                    values: y[..126].to_vec(),
                },
                FriOpeningBatchTarget {
                    values: y[126..128].to_vec(),
                },
            ],
        };
        // This also checks the non-base challenge and the joint sumcheck.
        let plan = tensor::circuit::bind(b, c, common, z, &claims);
        assert_eq!(plan.values().len(), 10);
        let weights = c.get_n_extension_challenges(b, GROUPS + 2);
        let [left, right] = [weights[40].0, weights[41].0];
        let cross = b.mul(left[1], right[0]);
        let det = b.mul_sub(left[0], right[1], cross);
        let _ = b.inverse(det);
        let _ = b.inverse(weights[43].0[1]);
        let product = weights
            .iter()
            .fold(b.one_extension(), |acc, &w| b.mul_extension(acc, w));
        let _ = b.inverse_extension(product);
        // R(X) is cubic. Combine the 42 residues just once per proof.
        let mut residues = [[b.zero_extension(); 4]; 2];
        for (j, &weight) in weights[..=GROUPS].iter().enumerate() {
            let next = j == GROUPS;
            let group = if next { Z } else { j };
            for (r, l) in residues[usize::from(next)].iter_mut().zip(lanes(group)) {
                if let Some(i) = slot(l, next) {
                    *r = b.mul_add_extension(weight, y[i], *r);
                }
            }
        }
        Self {
            points: [z, w],
            weights,
            residues,
        }
    }

    fn value(&self, b: &mut B, x: Target, row: &[Target]) -> Ext {
        let local = plonky2::plonk::dot::dot(b, row, &self.weights[..row.len()]);
        let shifted = b.scalar_mul_ext(row[Z], self.weights[GROUPS]);
        let x = b.convert_to_ext(x);
        let t = b.exp_power_of_2_extension(x, 2);
        let mut sum = b.zero_extension();
        for (i, word) in [local, shifted].into_iter().enumerate() {
            let residue = eval(b, &self.residues[i], x);
            let numerator = b.sub_extension(word, residue);
            let denominator = b.sub_extension(t, self.points[i]);
            let quotient = b.div_extension(numerator, denominator);
            sum = b.add_extension(sum, quotient);
        }
        let factor = b.add_extension(t, self.weights[43]);
        b.mul_extension(factor, sum)
    }
}

fn constrain(b: &mut B, v: &Verifier, fixed: Digest, public: Vec<Target>) -> Parent {
    let data = &v.data;
    let common = &data.common;
    let key = &data.verifier_only;
    let suffix = key
        .circuit_digest
        .elements
        .into_iter()
        .chain(key.constants_sigmas_cap.0.iter().flat_map(|h| h.elements))
        .collect::<Vec<_>>();
    assert_eq!(public.len(), WIDTH + suffix.len());
    for (&t, value) in public[WIDTH..].iter().zip(suffix) {
        let expected = b.constant(value);
        b.connect(t, expected);
    }
    let fields = b.add_virtual_targets(wire::WORDS - fri::WORDS);
    let mut read = Reader(fields.clone().into_iter());
    let [wire, products, quotient] = std::array::from_fn(|_| read.digest());
    let y: Vec<_> = (0..CLAIMS)
        .map(|_| ExtensionTarget([read.next(), read.next()]))
        .collect();
    let pi = b.hash_n_to_hash_no_pad::<H>(public.clone());
    // The ordered commitments and statement hashes are public so a separate
    // verifier can match the exact signed pair used in this comparison.
    for hash in [pi, wire, products, quotient] {
        b.register_public_inputs(&hash.elements);
    }
    let mut c = Transcript::new(b);
    let fixed = b.constant_hash(fixed);
    c.observe_elements(
        &b.constants(
            &DOMAIN
                .iter()
                .copied()
                .map(F::from_canonical_u8)
                .collect::<Vec<_>>(),
        ),
    );
    for h in [b.constant_hash(key.circuit_digest), fixed, pi, wire] {
        c.observe_hash(&h);
    }
    let betas = c.get_n_challenges(b, 2);
    let gammas = c.get_n_challenges(b, 2);
    c.observe_hash(&products);
    let alphas = c.get_n_challenges(b, 2);
    c.observe_hash(&quotient);
    let z = c.get_extension_challenge(b);
    let reduction = Reduction::bind(b, &mut c, common, z, &y);
    let vars = EvaluationTargets {
        local_constants: &y[..7],
        local_wires: &y[47..100],
        public_inputs_hash: &pi,
    };
    let zn = b.exp_power_of_2_extension(z, 15);
    let vanishing = eval_vanishing_poly_circuit(
        b,
        common,
        z,
        zn,
        vars,
        &y[100..102],
        &y[126..128],
        &[],
        &[],
        &y[102..110],
        &y[7..47],
        &betas,
        &gammas,
        &alphas,
        &[],
    );
    let one = b.one_extension();
    let zh = b.sub_extension(zn, one);
    assert_eq!(vanishing.len(), 2);
    for (&actual, parts) in vanishing.iter().zip(y[110..126].chunks_exact(8)) {
        let q = eval(b, parts, zn);
        let expected = b.mul_extension(q, zh);
        b.connect_extension(actual, expected);
    }
    let params = fri::params();
    let tail = b.add_virtual_fri_proof(&[], &params);
    let ch = c.fri_challenges(
        b,
        &tail.commit_phase_merkle_caps,
        &tail.final_poly,
        tail.pow_witness,
        &params.config,
    );
    b.fri_verify_proof_of_work(ch.fri_pow_response, &params.config);
    let [one, two, three] = std::array::from_fn(|i| tail.commit_phase_merkle_caps[i].0[0]);
    let trees = [fixed, wire, products, quotient, one, two, three].map(|root| Top::new(b, root));
    let mut visits = Visits::new(b);
    let mut seen = Vec::with_capacity(QUERIES);
    for (&query, round) in ch.fri_query_indices.iter().zip(&tail.query_round_proofs) {
        let canonical = index(b, query, &mut seen);
        let mut bits = canonical.as_slice();
        visits.add(b, bits);
        let row = read.open(b, bits, &trees);
        let root = F::primitive_root_of_unity(BITS);
        let power = b.exp_from_bits_const_base(root, bits.iter().rev());
        let mut x = b.mul_const(F::coset_shift(), power);
        let mut value = reduction.value(b, x, &row);
        for (j, step) in round.steps.iter().enumerate() {
            let (low, high) = bits.split_at(4);
            let slot = b.le_sum(low.iter());
            let selected = b.random_access_extension(slot, step.evals.clone());
            b.connect_extension(selected, value);
            value = b.compute_evaluation(x, low, 4, &step.evals, ch.fri_betas[j]);
            let leaf = step.evals.iter().flat_map(|e| e.0).collect();
            trees[j + 4].verify(b, leaf, high, &step.merkle_proof);
            bits = high;
            x = b.exp_power_of_2(x, 4);
        }
        let x = b.convert_to_ext(x);
        let last = eval(b, &tail.final_poly.0, x);
        b.connect_extension(value, last);
    }
    assert_eq!(seen.len(), QUERIES);
    assert_eq!(read.0.len(), 0);
    for tree in &trees {
        tree.finish(b, &visits);
    }
    Parent {
        trees,
        public,
        fields,
        tail,
    }
}

fn build(v: &Verifier, fixed: Digest) -> (B, Inputs, [Parent; 2]) {
    let mut b = super::super::builder(2);
    let [own, peer] =
        std::array::from_fn(|_| b.add_virtual_targets(v.data.common.num_public_inputs));
    for (slot, parent) in [&own, &peer].into_iter().enumerate() {
        let send = b.constant(F::from_canonical_u32(SEND));
        let index = b.constant(F::from_canonical_usize(slot));
        b.connect(parent[crate::relation::OP], send);
        b.connect(parent[crate::relation::SLOT], index);
    }
    let step = Inputs::new(&mut b);
    let (sender_active, receive) = step.constrain(&mut b, &own, &peer);
    b.assert_one(sender_active.target);
    b.assert_one(receive.target);
    let relation = b.num_gates();
    let own = constrain(&mut b, v, fixed, own);
    let first = b.num_gates();
    let peer = constrain(&mut b, v, fixed, peer);
    let count = b.num_gates();
    eprintln!(
        "packed_relation={relation} own_rows={} peer_rows={} total_unpadded={count}",
        first - relation,
        count - first
    );
    (b, step, [own, peer])
}

fn statement(received: &[F], pair: [(&[F], &Packed); 2]) -> Result<Vec<F>> {
    let s = Statement::parse(received)?;
    ensure!(s.op == RECEIVE && s.slot == 0);
    let mut out = received[..WIDTH].to_vec();
    for (i, (public, p)) in pair.into_iter().enumerate() {
        let s = Statement::parse(public)?;
        ensure!(s.op == SEND && s.slot as usize == i);
        out.extend(H::hash_no_pad(public).elements);
        for cap in p.caps {
            out.extend(cap.elements);
        }
    }
    Ok(out)
}

pub(super) fn prove(
    v: &Verifier,
    fixed: Digest,
    pair: [(&[F], &Packed); 2],
    received: &[F],
    owner: &Owner,
    step: &Step,
    signature: &Signature,
) -> Result<Vec<u8>> {
    let expected = statement(received, pair)?;
    let (builder, inputs, targets) = build(v, fixed);
    let mut pw = PartialWitness::new();
    inputs.set(&mut pw, owner, step, signature)?;
    for (target, (public, p)) in targets.iter().zip(pair) {
        let indices = super::verify(v, fixed, public, p)?;
        target.set(&mut pw, public, p, &indices)?;
    }
    let data = builder.build::<Config>();
    eprintln!(
        "packed_receive_rows={} packed_receive_key={:?}",
        data.common.degree(),
        data.verifier_only.circuit_digest.elements
    );
    let proof = data.prove(pw)?;
    ensure!(proof.public_inputs == expected);
    let bytes = proof.to_bytes();
    data.verify(codec::decode_from_common(&bytes, &data.common)?)?;
    eprintln!("packed_receive_raw_bytes={}", bytes.len());
    wire::wrap(&bytes)
}

pub(super) fn verify(
    v: &Verifier,
    fixed: Digest,
    pair: [(&[F], &Packed); 2],
    received: &[F],
    bytes: &[u8],
) -> Result<()> {
    let expected = statement(received, pair)?;
    let raw = wire::unwrap(bytes)?;
    let verifier = build(v, fixed).0.build_verifier::<Config>();
    let proof = codec::decode_from_common(&raw, &verifier.common)?;
    ensure!(
        proof.public_inputs == expected,
        "mismatched signed return or Send parents"
    );
    verifier.verify(proof)?;
    eprintln!(
        "verified_packed_receive_rows={} verified_receive_bytes={}",
        verifier.common.degree(),
        bytes.len()
    );
    Ok(())
}
