//! Independent, degree-bounded commitments for the two Sends consumed by
//! the return Receive. Each proof uses a fresh blinded trace and authenticates
//! the PLONK quotient and the same ten tensor functionals as the fold profile.
//! TODO: replace the inner verifier only after closing the packed fixed point
//! and providing a full hiding and knowledge-soundness argument.
use super::{Common, Config, Engine, Verifier};
use crate::{
    F,
    relation::{SEND, Statement},
    suite::H,
};
use anyhow::{Context, Result, ensure};
use plonky2::{
    field::{
        extension::quadratic::QuadraticExtension,
        polynomial::{PolynomialCoeffs, PolynomialValues},
        types::{Field, Field64, PrimeField64},
    },
    fri::{
        oracle::PolynomialBatch,
        structure::{FriOpeningBatch, FriOpenings},
    },
    hash::{
        hash_types::HashOut,
        merkle_proofs::{MerkleProof, verify_merkle_proof},
    },
    iop::{
        challenger::Challenger,
        generator::generate_partial_witness,
        witness::{PartialWitness, Witness},
    },
    plonk::{
        config::Hasher,
        prover::{all_wires_permutation_partial_products, compute_quotient_polys},
        tensor,
        vanishing_poly::eval_vanishing_poly,
        vars::EvaluationVars,
    },
    util::reverse_bits,
};
use rayon::prelude::*;
use std::{sync::Mutex, time::Instant};
mod circuit;
mod fri;
#[cfg(test)]
mod mask_test;
mod table;
mod tree;
mod wire;

use table::{Panel, lanes, point, slot};
type Digest = HashOut<F>;
type E = QuadraticExtension<F>;
type Fs = Challenger<F, H>;
type Batch = PolynomialBatch<F, Config, 2>;
const N: usize = 32768;
const D: usize = 4 * N;
const BITS: usize = 23;
const SALT: usize = 4;
const CLAIMS: usize = 165;
const WIDTHS: [usize; 4] = [12, 18, 4, 8];
const OFFSETS: [usize; 4] = [0, 12, 30, 34];
const Z: usize = 30;
const GROUPS: usize = 42;
const QUERIES: usize = 22;
const DOMAIN: &[u8] = b"KP/RESIDUE4/MASK/1";
const _: () = assert!(tree::CHUNK == D);

struct Opening {
    row: Vec<F>,
    siblings: Vec<Digest>,
}
struct Packed {
    caps: [Digest; 3],
    claims: Vec<E>,
    queries: Vec<Vec<Opening>>,
    tail: fri::Tail,
}

fn start(common: &Common, key: Digest, fixed: Digest, public: &[F]) -> Result<(Fs, Digest)> {
    ensure!(
        common.num_public_inputs == public.len()
            && common.degree() == N
            && common.num_constants == 7
            && common.config.num_routed_wires == 40
            && common.config.num_wires == 53
            && common.config.num_challenges == 2
            && common.num_partial_products == 4
            && common.quotient_degree_factor == 8
            && common.num_lookup_polys == 0
            && common.luts.is_empty()
    );
    let mut c = Fs::new();
    let pi = H::hash_no_pad(public);
    c.observe_elements(
        &DOMAIN
            .iter()
            .map(|&v| F::from_canonical_u8(v))
            .collect::<Vec<_>>(),
    );
    for digest in [key, fixed, pi] {
        c.observe_hash::<H>(digest);
    }
    Ok((c, pi))
}

fn shifted(z: E) -> E {
    z * E::from(F::primitive_root_of_unity(15))
}

fn bind(c: &mut Fs, common: &Common, z: E, claims: &[E]) -> Result<Vec<E>> {
    ensure!(claims.len() == CLAIMS && z.0[1] != F::ZERO && z.0[0] != F::ZERO);
    // The real part check excludes opposite conjugates, including at gz.
    let w = shifted(z);
    ensure!(w != QuadraticExtension([z.0[0], -z.0[1]]));
    let raw: FriOpenings<F, 2> = FriOpenings {
        batches: vec![
            FriOpeningBatch {
                values: claims[..126].to_vec(),
            },
            FriOpeningBatch {
                values: claims[126..128].to_vec(),
            },
        ],
    };
    c.observe_extension_elements::<2>(claims);
    let plan = tensor::bind(c, common, z, &raw)?;
    ensure!(plan.values().len() == 10);
    // All local and shifted residues are committed before these independent
    // weights, including the two full mask groups. The last word guards degree.
    let weights = c.get_n_extension_challenges::<2>(GROUPS + 2);
    let [a, b] = [weights[40].0, weights[41].0];
    ensure!(
        weights.iter().all(|v| *v != E::ZERO)
            && a[0] * b[1] != a[1] * b[0]
            && weights[43].0[1] != F::ZERO
    );
    Ok(weights)
}

/// Reduce in T=X^4. Every lane has an exact quotient of length N-1.
/// Multiplication by T+rho embeds the reduced polynomial into degree <4N.
fn composition(tables: [&Panel; 4], z: E) -> (Vec<E>, Vec<Vec<E>>) {
    let mut claims = vec![E::ZERO; CLAIMS];
    let mut polys: Vec<_> = tables
        .into_iter()
        .flat_map(|t| t.polynomials.iter())
        .collect();
    polys.push(polys[Z]);
    let outputs: Vec<_> = polys
        .par_iter()
        .enumerate()
        .map(|(group, p)| {
            let at = if group == GROUPS { shifted(z) } else { z };
            let mut q = vec![E::ZERO; D - 4];
            let mut carry = [E::ZERO; 4];
            for (i, block) in p.chunks_exact(4).enumerate().rev() {
                for j in 0..4 {
                    carry[j] = carry[j] * at + E::from(block[j]);
                    if i != 0 {
                        q[4 * (i - 1) + j] = carry[j];
                    }
                }
            }
            (q, carry)
        })
        .collect();
    let mut qs = Vec::with_capacity(outputs.len());
    for (i, (q, values)) in outputs.into_iter().enumerate() {
        let next = i == GROUPS;
        for (l, y) in lanes(if next { Z } else { i }).into_iter().zip(values) {
            if let Some(s) = slot(l, next) {
                claims[s] = y;
            } else {
                assert_eq!(y, E::ZERO);
            }
        }
        qs.push(q);
    }
    (claims, qs)
}

fn reduce(qs: &[Vec<E>], weights: &[E]) -> Vec<E> {
    let mut out = vec![E::ZERO; D];
    out[..D - 4]
        .par_chunks_mut(2048)
        .enumerate()
        .for_each(|(block, part)| {
            let start = 2048 * block;
            for (q, &w) in qs.iter().zip(weights) {
                for (y, &x) in part.iter_mut().zip(&q[start..]) {
                    *y += w * x;
                }
            }
        });
    for i in (0..D).rev() {
        let prior = if i >= 4 { out[i - 4] } else { E::ZERO };
        out[i] = prior + weights[43] * out[i];
    }
    out
}

fn prove(engine: &Engine, fixed: &Panel, pw: PartialWitness<F>, expected: &[F]) -> Result<Packed> {
    let now = Instant::now();
    let data = &engine.data.prover_only;
    let common = &engine.data.common;
    let witness = generate_partial_witness(pw, data, common)?;
    ensure!(witness.get_targets(&data.public_inputs) == expected);
    let witness = witness.full_witness();
    let (mut c, pi) = start(common, data.circuit_digest, fixed.root(), expected)?;
    let wires = (0..53)
        .into_par_iter()
        .map(|j| PolynomialValues::new((0..N).map(|i| witness.get_wire(i, j)).collect()).ifft())
        .collect();
    // The stock PLONK quotient engine uses these striped coefficients.
    // Its uncompressed Merkle trees are local scratch and are never opened.
    let wire_batch = Batch::from_stripes(wires, 6, true, 0);
    let wire = Panel::commit(1, &wire_batch.polynomials)?;
    c.observe_hash::<H>(wire.root());
    let betas = c.get_n_challenges(2);
    let gammas = c.get_n_challenges(2);
    let mut parts = all_wires_permutation_partial_products(&witness, &betas, &gammas, data, common);
    drop(witness);
    let mut zs: Vec<_> = parts.iter_mut().map(|v| v.pop().unwrap()).collect();
    zs.extend(parts.into_iter().flatten());
    let product_batch =
        Batch::from_stripes(zs.into_par_iter().map(|p| p.ifft()).collect(), 6, true, 0);
    let product = Panel::commit(2, &product_batch.polynomials)?;
    c.observe_hash::<H>(product.root());
    let alphas = c.get_n_challenges(2);
    let quotient = compute_quotient_polys(
        common,
        data,
        &pi,
        &wire_batch,
        &product_batch,
        &betas,
        &gammas,
        &[],
        &alphas,
    )?;
    drop((wire_batch, product_batch));
    let mut chunks = vec![];
    for mut poly in quotient {
        poly.trim_to_len(common.quotient_degree())
            .map_err(|_| anyhow::anyhow!("quotient exceeded pinned degree"))?;
        chunks.extend(poly.chunks(N));
    }
    let quotient = Panel::commit(3, &chunks)?;
    drop(chunks);
    c.observe_hash::<H>(quotient.root());
    let z = c.get_extension_challenge::<2>();
    let panels = [fixed, &wire, &product, &quotient];
    let (claims, qs) = composition(panels, z);
    let weights = bind(&mut c, common, z, &claims)?;
    let coeffs = reduce(&qs, &weights);
    drop(qs);
    eprintln!("packed_phase_ms={}", now.elapsed().as_millis());
    let (tail, indices) = fri::prove(coeffs, &mut c)?;
    let queries: Result<Vec<_>> = indices
        .par_iter()
        .map(|&i| panels.iter().map(|p| p.open(i)).collect())
        .collect();
    let result = Packed {
        caps: [wire.root(), product.root(), quotient.root()],
        claims,
        queries: queries?,
        tail,
    };
    verify(&engine.verifier, fixed.root(), expected, &result)?;
    eprintln!("packed_verified_ms={}", now.elapsed().as_millis());
    Ok(result)
}

fn verify(v: &Verifier, fixed: Digest, public: &[F], p: &Packed) -> Result<Vec<usize>> {
    let common = &v.data.common;
    let (mut c, pi) = start(common, v.data.verifier_only.circuit_digest, fixed, public)?;
    let [wire, products, quotient] = p.caps;
    c.observe_hash::<H>(wire);
    let betas = c.get_n_challenges(2);
    let gammas = c.get_n_challenges(2);
    c.observe_hash::<H>(products);
    let alphas = c.get_n_challenges(2);
    c.observe_hash::<H>(quotient);
    let z = c.get_extension_challenge::<2>();
    let y = &p.claims;
    let weights = bind(&mut c, common, z, y)?;
    let vars = EvaluationVars {
        local_constants: &y[..7],
        local_wires: &y[47..100],
        public_inputs_hash: &pi,
    };
    let vanishing = eval_vanishing_poly(
        common,
        z,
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
    let zn = z.exp_power_of_2(15);
    ensure!(vanishing.len() == 2);
    for (value, parts) in vanishing.iter().zip(y[110..126].chunks_exact(8)) {
        let q = parts.iter().rev().fold(E::ZERO, |acc, &x| acc * zn + x);
        ensure!(*value == (zn - E::ONE) * q, "PLONK quotient");
    }
    let expected = fri::verify(&p.tail, &mut c)?;
    ensure!(p.queries.len() == QUERIES && expected.len() == QUERIES);
    let indices = expected.iter().map(|(i, _)| *i).collect();
    for ((i, value), query) in expected.into_iter().zip(&p.queries) {
        let mut payload = Vec::with_capacity(GROUPS);
        ensure!(query.len() == 4);
        for (j, (opening, root)) in query
            .iter()
            .zip([fixed, wire, products, quotient])
            .enumerate()
        {
            ensure!(
                opening.row.len() == WIDTHS[j] + if j == 0 { 0 } else { SALT }
                    && opening.siblings.len() == BITS
            );
            verify_merkle_proof::<F, H>(
                opening.row.clone(),
                i,
                root,
                &MerkleProof {
                    siblings: opening.siblings.clone(),
                },
            )?;
            payload.extend_from_slice(&opening.row[..WIDTHS[j]]);
        }
        let x = E::from(point(i));
        let t = x.exp_power_of_2(2);
        let mut sums = [E::ZERO; 2];
        for (j, &weight) in weights[..=GROUPS].iter().enumerate() {
            let next = j == GROUPS;
            let group = if next { Z } else { j };
            let r = lanes(group).into_iter().rev().fold(E::ZERO, |acc, l| {
                acc * x + slot(l, next).map_or(E::ZERO, |k| y[k])
            });
            sums[usize::from(next)] += weight * (E::from(payload[group]) - r);
        }
        ensure!(
            (t + weights[43]) * (sums[0] / (t - z) + sums[1] / (t - shifted(z))) == value,
            "packed quotient opening"
        );
    }
    Ok(indices)
}

use std::{fs::File, io::Write, path::Path};
#[derive(Default)]
struct Records {
    sends: Vec<(Vec<F>, Vec<u8>)>,
    checked: Vec<Vec<F>>,
    received: Option<Vec<F>>,
    paired: Option<Vec<u8>>,
    payments: Vec<Vec<u8>>,
    credit: Option<Vec<u8>>,
}
pub(super) struct Study {
    fixed: Panel,
    records: Mutex<Records>,
}
impl Study {
    pub(super) fn record(&self, public: &[F], received: bool) -> Result<()> {
        let mut state = self
            .records
            .lock()
            .map_err(|_| anyhow::anyhow!("record lock"))?;
        if received {
            ensure!(state.received.as_deref().is_none_or(|v| v == public));
            state.received = Some(public.to_vec());
        } else if !state.checked.iter().any(|x| x == public) {
            ensure!(state.checked.len() < 2);
            state.checked.push(public.to_vec());
        }
        Ok(())
    }
    pub(super) fn generate(
        &self,
        engine: &Engine,
        pw: PartialWitness<F>,
        public: &[F],
    ) -> Result<()> {
        let candidate = prove(engine, &self.fixed, pw, public)?;
        let bytes = candidate.encode()?;
        let decoded = Packed::decode(&bytes)?;
        verify(engine, self.fixed.root(), public, &decoded)?;
        let mut state = self
            .records
            .lock()
            .map_err(|_| anyhow::anyhow!("record lock"))?;
        ensure!(state.sends.len() < 2);
        state.sends.push((public.to_vec(), bytes));
        Ok(())
    }
    pub(super) fn bind_parents(
        &self,
        v: &Verifier,
        [own, peer]: [&[F]; 2],
        received: &[F],
        owner: &crate::relation::Opening,
        step: &crate::relation::Step,
        signature: &crate::authorization::Signature,
    ) -> Result<()> {
        let mut state = self
            .records
            .lock()
            .map_err(|_| anyhow::anyhow!("record lock"))?;
        if state.sends.len() == 2 {
            ensure!(state.paired.is_none() && state.sends[0].0 == own && state.sends[1].0 == peer);
            let p = Packed::decode(&state.sends[0].1)?;
            let q = Packed::decode(&state.sends[1].1)?;
            state.paired = Some(circuit::prove(
                v,
                self.fixed.root(),
                [(own, &p), (peer, &q)],
                received,
                owner,
                step,
                signature,
            )?);
        }
        Ok(())
    }
}

impl Verifier {
    /// Build the separate public packed fixed oracle from approved coefficients.
    pub fn prepare_residues(&self) -> Result<()> {
        if let Some(study) = self.packed.get() {
            *study
                .records
                .lock()
                .map_err(|_| anyhow::anyhow!("record lock"))? = Records::default();
            return Ok(());
        }
        let fixed = Panel::commit(0, &self.public_oracle()?.polynomials)?;
        eprintln!("packed_fixed={:?}", fixed.root().elements);
        self.packed
            .set(Study {
                fixed,
                records: Mutex::default(),
            })
            .map_err(|_| anyhow::anyhow!("duplicate preparation"))
    }
    // The two compared signatures cover the same authorized transition,
    // each with its own exact proof bytes. Never sign a second state.
    pub(crate) fn sign_residue_send(
        &self,
        public: &[F],
        seal: impl FnOnce(&[u8]) -> Result<Vec<u8>>,
    ) -> Result<()> {
        let Some(study) = self.packed.get() else {
            return Ok(());
        };
        let mut state = study
            .records
            .lock()
            .map_err(|_| anyhow::anyhow!("record lock"))?;
        let (expected, raw) = state
            .sends
            .get(state.payments.len())
            .context("missing packed Send")?;
        ensure!(public == expected);
        let proof = super::compact::enclose(public, raw)?;
        let frame = seal(&proof)?;
        println!(
            "packed_send_proof_bytes={} signed_packed_payment_bytes={}",
            proof.len(),
            frame.len()
        );
        state.payments.push(frame);
        Ok(())
    }
    pub(crate) fn sign_residue_return(
        &self,
        public: &[F],
        seal: impl FnOnce(&[u8], &[u8]) -> Result<Vec<u8>>,
    ) -> Result<()> {
        let Some(study) = self.packed.get() else {
            return Ok(());
        };
        let mut state = study
            .records
            .lock()
            .map_err(|_| anyhow::anyhow!("record lock"))?;
        // Only the return Receive has two Send parents in this workload.
        if state.payments.len() == 1 {
            return Ok(());
        }
        ensure!(state.payments.len() == 2 && state.credit.is_none());
        let raw = state.paired.as_deref().context("missing return")?;
        let proof = super::compact::enclose(public, raw)?;
        let frame = seal(&state.payments[1], &proof)?;
        println!(
            "packed_credit_proof_bytes={} signed_packed_credit_bytes={}",
            proof.len(),
            frame.len()
        );
        state.credit = Some(frame);
        Ok(())
    }
    /// Export the signed comparison records. Raw proofs are for the independent
    /// size reader only. Verification consumes the signed frames directly.
    pub fn write_residues(&self, dir: &Path) -> Result<()> {
        let study = self.packed.get().context("missing panel")?;
        let state = study
            .records
            .lock()
            .map_err(|_| anyhow::anyhow!("record lock"))?;
        ensure!(state.sends.len() == 2 && state.payments.len() == 2 && state.received.is_some());
        let write = |name: &str, bytes: &[u8]| -> Result<()> {
            let mut file = File::create_new(dir.join(name))?;
            file.write_all(bytes)?;
            file.sync_all()?;
            Ok(())
        };
        write(
            "packed-credit2.bin",
            state.credit.as_deref().context("missing signed return")?,
        )?;
        for (i, (public, bytes)) in state.sends.iter().enumerate() {
            ensure!(state.checked.get(i).is_some_and(|s| s == public));
            write(&format!("packed-payment{}.bin", i + 1), &state.payments[i])?;
            write(&format!("packed{}.norito", i + 1), bytes)?;
        }
        Ok(())
    }

    /// Verify the arguments extracted from three authenticated transfers.
    /// Reconstruct the cyclic key suffix exclusively from approved data.
    pub(crate) fn verify_residues(
        &self,
        payments: [&[u8]; 2],
        credit: &[u8],
    ) -> Result<[Statement; 3]> {
        let study = self.packed.get().context("missing panel")?;
        let vk = &self.data.verifier_only;
        let decode = |bytes: &[u8]| -> Result<(Vec<F>, Vec<u8>)> {
            let (mut public, raw) = super::compact::separate(bytes)?;
            public.extend(vk.circuit_digest.elements);
            public.extend(vk.constants_sigmas_cap.0.iter().flat_map(|h| h.elements));
            ensure!(public.len() == self.data.common.num_public_inputs);
            Ok((public, raw))
        };
        let parent = |bytes: &[u8]| -> Result<(Vec<F>, Packed)> {
            let (public, raw) = decode(bytes)?;
            let packed = Packed::decode(&raw)?;
            verify(self, study.fixed.root(), &public, &packed)?;
            Ok((public, packed))
        };
        let (own, first) = parent(payments[0])?;
        let (peer, second) = parent(payments[1])?;
        let (received, proof) = decode(credit)?;
        // Full replay also requires the packed statements to equal the
        // independently authenticated, settled control statements.
        {
            let state = study
                .records
                .lock()
                .map_err(|_| anyhow::anyhow!("record lock"))?;
            if !state.checked.is_empty() || state.received.is_some() {
                ensure!(
                    state.checked.len() == 2
                        && state.checked[0] == own
                        && state.checked[1] == peer
                        && state.received.as_ref() == Some(&received),
                    "control statement mismatch"
                );
            }
        }
        circuit::verify(
            self,
            study.fixed.root(),
            [(&own, &first), (&peer, &second)],
            &received,
            &proof,
        )?;
        Ok([
            Statement::parse(&own)?,
            Statement::parse(&peer)?,
            Statement::parse(&received)?,
        ])
    }
}
