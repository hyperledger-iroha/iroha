//! In-memory control, exclusive to mobile.py --direct-study.
//!
//! The batched terminal proof uses no FRI rounds. Its two *input* proofs still use
//! the pinned cyclic circuit. Only tests export signed study records
//! for fresh-process checks. No verdict can authorize a wallet transition.
//! TODO: establish proximity, hiding and recursive verification before any
//! protocol use. The query count is a measurement parameter only.

use super::{CompactProofV1, Config, E, F, Proof, STATEMENT_BYTES, Transfer, Verifier, WIDTH};
use crate::{
    Engine, Key,
    approvals::{Approvals, request_prefix},
    auth,
    relation::{Digest, Statement},
    suite::H,
};
use anyhow::{Context, Result, ensure};
use norito::DecodeLimits;
use plonky2::{
    field::{
        extension::FieldExtension,
        types::{Field, Field64, PrimeField64},
    },
    fri::oracle::PolynomialBatch,
    iop::{challenger::Challenger, witness::PartialWitness},
    plonk::{
        config::Hasher,
        plonk_common::reduce_with_powers,
        prover::{DirectHead, direct_head},
    },
};
use sha2::{Digest as _, Sha384};
use std::time::Instant;

mod chunks;
#[cfg(test)]
mod cost;
#[cfg(test)]
mod coupling;
mod descent;
#[cfg(test)]
mod linked;
mod paths;
mod plonk;
#[cfg(test)]
mod prefix;
mod projection;
mod rows;
mod source;
#[cfg(test)]
mod tensor;

type Batch = PolynomialBatch<F, Config, 2>;
type Sponge = Challenger<F, H>;
const LOG_N: usize = 15;
const RATE: usize = 6;
const N: usize = 1 << LOG_N;
const DEPTH: usize = LOG_N + RATE;
const R: usize = 32;
const K: usize = N / R;
const QUERIES: usize = 64;
// Leave two conjugate pairs free after matching all sampled positions.
const TAIL: usize = QUERIES + 4;
const CORRECTION: usize = TAIL + 1;
const _: () = assert!(K == 1024 && DEPTH == 21 && N.is_multiple_of(R) && TAIL == 68);
const WIDTHS: [usize; 3] = [53, 10, 16];
const COLUMNS: usize = WIDTHS[0] + WIDTHS[1] + WIDTHS[2];
const NEXT: usize = 2;
const TAG: &[u8; 8] = b"KPBTQ001";
const QUOTIENT: usize = COLUMNS - WIDTHS[2];
const GROUP: usize = WIDTHS[2] / NEXT;
const HEADER: usize = TAG.len() + 4 * 32 + COLUMNS * 16;
const _: () = assert!(NEXT == 2 && GROUP == 8);

fn transmitted(i: usize) -> bool {
    i != QUOTIENT && i != QUOTIENT + GROUP
}

// Replace both placeholders using the PLONK identities before absorbing
// the full original claims or drawing any batching weights.
fn parse_claims(input: &[F]) -> Result<Vec<E>> {
    let wire = extension(input)?;
    ensure!(wire.len() == COLUMNS, "wrong terminal claim count");
    let mut claims = vec![E::ZERO; COLUMNS + NEXT];
    for (slot, value) in claims
        .iter_mut()
        .enumerate()
        .filter_map(|(i, x)| transmitted(i).then_some(x))
        .zip(wire)
    {
        *slot = value;
    }
    Ok(claims)
}
const LIMIT: usize = 1 << 20;

fn bytes(values: &[F]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|x| x.to_canonical_u64().to_le_bytes())
        .collect()
}

fn fields(data: &[u8]) -> Result<Vec<F>> {
    let (chunks, tail) = data.as_chunks::<8>();
    ensure!(tail.is_empty(), "partial field");
    chunks
        .iter()
        .map(|&chunk| {
            let w = u64::from_le_bytes(chunk);
            ensure!(w < F::ORDER, "noncanonical field");
            Ok(F::from_canonical_u64(w))
        })
        .collect()
}

fn extension(fields: &[F]) -> Result<Vec<E>> {
    let (pairs, tail) = fields.as_chunks::<2>();
    ensure!(tail.is_empty(), "partial extension");
    Ok(pairs.iter().copied().map(E::from_basefield_array).collect())
}

// Bind the fixed-length high correction and the low component commitment
// before drawing any weights for their projection.
fn combine(sponge: &mut Sponge, correction: &[E], root: Digest) -> Result<Vec<E>> {
    ensure!(correction.len() == CORRECTION, "invalid high correction");
    for value in correction {
        sponge.observe_elements(&FieldExtension::<2>::to_basefield_array(value));
    }
    sponge.observe_hash::<H>(root);
    Ok(chunks::draw(sponge))
}

fn open(v: &Verifier, head: DirectHead<F, Config, 2>) -> Result<CompactProofV1> {
    let roots = head.batches.each_ref().map(|b| b.merkle_tree.cap.0[0]);
    let o = head.openings;
    ensure!(
        o.wires.len() == WIDTHS[0]
            && o.plonk_zs.len() == NEXT
            && o.partial_products.len() == WIDTHS[1] - NEXT
            && o.quotient_polys.len() == WIDTHS[2]
            && o.plonk_zs_next.len() == NEXT
            && o.lookup_zs.is_empty()
            && o.lookup_zs_next.is_empty()
    );
    let claims = [
        o.wires,
        o.plonk_zs,
        o.partial_products,
        o.quotient_polys,
        o.plonk_zs_next,
    ]
    .concat();
    let inputs = &head.public_inputs[..WIDTH];
    let mut restored = claims.clone();
    let (mut sponge, z, fixed) = plonk::transcript(v, inputs, &roots, &mut restored)?;
    ensure!(
        z == head.zeta && restored == claims,
        "PLONK transcript fork"
    );
    #[cfg(test)]
    tensor::audit(v, &head.batches, inputs, &claims, &fixed, sponge.clone(), z)?;
    let weights = projection::Weights::draw(&mut sponge, z, &claims)?.with_public(
        &mut sponge,
        v.public_oracle()?,
        &fixed,
    )?;
    let (masked, correction) = weights.response(&head.batches)?;
    let components = chunks::commit(&masked)?;
    let commitment = components.merkle_tree.cap.0[0];
    let rho = combine(&mut sponge, &correction, commitment)?;
    let projection = chunks::reveal(&components, &rho)?;
    let draws = rows::draws(&mut sponge, &projection);
    let positions = draws.iter().copied().collect();
    let mut words: Vec<_> = correction
        .iter()
        .chain(&projection)
        .flat_map(FieldExtension::<2>::to_basefield_array)
        .collect();
    rows::open(&head.batches, &components, &positions, &rho, &mut words)?;
    let mut header = TAG.to_vec();
    for root in roots.into_iter().chain([commitment]) {
        header.extend(bytes(&root.elements));
    }
    for (i, c) in claims.iter().enumerate() {
        if transmitted(i) {
            header.extend(bytes(&FieldExtension::<2>::to_basefield_array(c)));
        }
    }
    ensure!(header.len() == HEADER);
    CompactProofV1::project(header, inputs, bytes(&words))
}

struct Verified {
    positions: std::collections::BTreeSet<usize>,
    component_words: usize,
    #[cfg(test)]
    parent: linked::Parent,
}

fn verify(v: &Verifier, wire: &CompactProofV1) -> Result<Verified> {
    ensure!(
        wire.version == 1
            && wire.transcript.len() == HEADER + STATEMENT_BYTES
            && wire.transcript.starts_with(TAG)
            && wire.openings.len() <= LIMIT,
        "invalid terminal layout"
    );
    let inputs = wire.statement()?;
    let header = fields(&wire.transcript[TAG.len()..HEADER])?;
    let roots: [Digest; 4] = std::array::from_fn(|i| Digest {
        elements: std::array::from_fn(|j| header[4 * i + j]),
    });
    let mut claims = parse_claims(&header[16..])?;
    let (mut sponge, z, fixed) =
        plonk::transcript(v, &inputs, roots.first_chunk::<3>().unwrap(), &mut claims)?;
    let weights = projection::Weights::draw(&mut sponge, z, &claims)?.with_public(
        &mut sponge,
        v.public_oracle()?,
        &fixed,
    )?;
    let words = fields(&wire.openings)?;
    let (high, words) = words
        .split_at_checked(2 * CORRECTION)
        .context("short correction")?;
    let correction = extension(high)?;
    let rho = combine(&mut sponge, &correction, roots[3])?;
    let (coeffs, rows) = words.split_at_checked(2 * K).context("short response")?;
    let response = extension(coeffs)?;
    let draws = rows::draws(&mut sponge, &response);
    let positions = draws.iter().copied().collect();
    let _trees = rows::check(
        rows,
        &roots,
        &positions,
        &response,
        &correction,
        &weights,
        &rho,
    )?;
    Ok(Verified {
        positions,
        component_words: rows::component_words(&rho),
        #[cfg(test)]
        parent: linked::Parent {
            inputs,
            roots,
            claims,
            fixed,
            correction,
            disclosure: response,
            draws,
            trees: _trees,
        },
    })
}

fn decode(proof: &[u8]) -> Result<CompactProofV1> {
    let n = proof.len();
    ensure!(n <= LIMIT);
    Ok(norito::decode_canonical_with_limits(
        proof,
        DecodeLimits::new(n, n, n, 4 * n + 4096, 8),
    )?)
}

// Exercise the inner verifier independently of the ML-DSA check. In particular,
// one altered row per private phase and all reconstructed fields must remain authenticated.
fn reject_changes(
    v: &Verifier,
    wire: &mut CompactProofV1,
    positions: &std::collections::BTreeSet<usize>,
    component_words: usize,
) -> Result<usize> {
    let mut total = 0;
    for at in [
        0,
        8,
        40,
        72,
        104,
        136,
        136 + 16 * WIDTHS[0],
        136 + 16 * (WIDTHS[0] + WIDTHS[1]),
        136 + 16 * (COLUMNS - NEXT),
    ] {
        wire.transcript[at] ^= 1;
        ensure!(
            verify(v, wire).is_err(),
            "accepted modified terminal header"
        );
        wire.transcript[at] ^= 1;
        total += 1;
    }
    let r = 16 * (CORRECTION + K);
    let components = r + 8 * rows::SOURCE_WORDS * positions.len();
    let end = components + 8 * component_words * rows::chunk_count(positions);
    // Count unshared siblings from the challenge set independently. Probe
    // each frontier at its actual offset, including the shallower last one.
    let mut layer = positions.clone();
    let mut branch = 0;
    for _ in 0..DEPTH {
        branch += 32 * layer.iter().filter(|&&i| !layer.contains(&(i ^ 1))).count();
        layer = layer.into_iter().map(|i| i >> 1).collect();
    }
    ensure!(branch > 0 && end + 3 * branch < wire.openings.len());
    for at in [
        0,
        CORRECTION * 16 - 1,
        CORRECTION * 16,
        r - 1,
        r,
        r + 8 * WIDTHS[0],
        r + 8 * (WIDTHS[0] + 4),
        r + 8 * (WIDTHS[0] + WIDTHS[1] + 8),
        r + 8 * (rows::SOURCE_WORDS - 5),
        r + 8 * (rows::SOURCE_WORDS - 1),
        components,
        components + 16 * (R - 2),
        components + 8 * (component_words - 4),
        end - 1,
        end,
        end + branch,
        end + 2 * branch,
        end + 3 * branch,
    ] {
        wire.openings[at] ^= 1;
        ensure!(
            verify(v, wire).is_err(),
            "accepted modified terminal opening"
        );
        wire.openings[at] ^= 1;
        total += 1;
    }
    wire.openings.extend([0; 8]);
    ensure!(verify(v, wire).is_err(), "trailing frontier");
    wire.openings.truncate(wire.openings.len() - 16);
    ensure!(verify(v, wire).is_err(), "short frontier");
    Ok(total + 2)
}

#[cfg(test)]
impl Verifier {
    pub(crate) fn test_batched_statement(&self, proof: &[u8]) -> Result<Statement> {
        let parent = verify(self, &decode(proof)?)?.parent;
        Statement::parse(&parent.inputs)
    }

    pub(crate) fn test_prove_batched_parent(&self, proof: &[u8]) -> Result<Statement> {
        let mut wire = decode(proof)?;
        let Verified {
            positions,
            component_words,
            parent,
        } = verify(self, &wire)?;
        let state = Statement::parse(&parent.inputs)?;
        let rejected = reject_changes(self, &mut wire, &positions, component_words)?;
        println!(
            "parent_source=wire compact_bytes={} distinct={} chunks={} rejected={rejected}",
            proof.len(),
            positions.len(),
            rows::chunk_count(&positions),
        );
        parent.prove(self)?;
        Ok(state)
    }
}

impl Engine {
    #[cfg(test)]
    pub(crate) fn test_batched_parent(
        &self,
        pw: PartialWitness<F>,
        expected: &Statement,
    ) -> Result<Vec<u8>> {
        let head = direct_head(
            &self.data.prover_only,
            &self.data.common,
            pw,
            &plonk::domain(),
            source::commit,
        )?;
        ensure!(&Statement::parse(&head.public_inputs)? == expected);
        let wire = open(self, head)?;
        ensure!(&Statement::parse(&wire.statement()?)? == expected);
        let proof = norito::encode_canonical(&wire)?;
        ensure!(&self.test_batched_statement(&proof)? == expected);
        Ok(proof)
    }

    pub(crate) fn measure_direct(
        &self,
        pw: PartialWitness<F>,
        original: &Proof,
        context: Transfer<'_>,
        parent: &[u8],
    ) -> Result<()> {
        // This key has no grant or funds. Never sign two frames with an
        // enrolled key, and never write the diagnostic bytes to an export.
        let signer = Key::generate()?;
        let public = signer.public_key();
        let domain = context.domain();
        let start = Instant::now();
        plonk::geometry(self)?;
        let head = direct_head(
            &self.data.prover_only,
            &self.data.common,
            pw,
            &plonk::domain(),
            source::commit,
        )?;
        let plonk_us = start.elapsed().as_micros();
        ensure!(
            head.public_inputs == original.public_inputs
                && head.batches[0].merkle_tree.cap != original.proof.wires_cap,
            "different monetary statement or reused commitment"
        );
        let probe = Instant::now();
        descent::measure(&head)?;
        let descent_us = probe.elapsed().as_micros();
        let wire = open(self, head)?;
        let open_us = start.elapsed().as_micros() - plonk_us - descent_us;
        let proof = norito::encode_canonical(&wire)?;
        let digest = Sha384::digest(parent);
        let prefix = request_prefix(&Statement::parse(&wire.statement()?)?, false)?;
        let sig = auth::sign_bound(&signer, domain, &[&digest, &proof, &prefix])?;
        let frame = context.pack(&proof, &sig)?;
        let send_us = start.elapsed().as_micros() - descent_us;
        println!("descent_us={descent_us}");

        let start = Instant::now();
        let (decoded, state, signature) = context.unpack(&frame, LIMIT)?;
        let fields = [
            Sha384::digest(parent).to_vec(),
            decoded,
            request_prefix(&state, false)?.to_vec(),
            signature,
        ];
        Approvals::authenticate(&public, domain, &fields)?;
        let mut received = decode(&fields[1])?;
        let Verified {
            positions,
            component_words,
            ..
        } = verify(self, &received)?;
        let distinct = positions.len();
        let chunks = rows::chunk_count(&positions);
        let verify_us = start.elapsed().as_micros();

        ensure!(fields[1] == proof && state == Statement::parse(&original.public_inputs)?);
        ensure!(
            self.read(&fields[1]).is_err(),
            "cyclic decoder accepted terminal proof"
        );
        let mut wrong = fields;
        wrong[0][0] ^= 1;
        ensure!(
            Approvals::authenticate(&public, domain, &wrong).is_err(),
            "wrong parent"
        );
        wrong[0][0] ^= 1;
        wrong[1][0] ^= 1;
        ensure!(
            Approvals::authenticate(&public, domain, &wrong).is_err(),
            "wrong signed proof"
        );
        let rejected = reject_changes(self, &mut received, &positions, component_words)?;
        let source_bytes = distinct * rows::SOURCE_WORDS * 8;
        let component_bytes = chunks * component_words * 8;
        let row_bytes = source_bytes + component_bytes;
        let response = K * 16;
        let correction = CORRECTION * 16;
        let paths = wire.openings.len() - response - correction - row_bytes;
        let overhead = frame.len() - HEADER - wire.openings.len() - sig.len();
        println!(
            "batched role={domain:?} bytes={} header={HEADER} correction={correction} response={response} rows={row_bytes} paths={paths} signature={} overhead={overhead} distinct={distinct} chunks={chunks} source_bytes={source_bytes} component_bytes={component_bytes} plonk_us={plonk_us} open_us={open_us} send_us={send_us} verify_us={verify_us} rejected={rejected} auth_rejected=2 cyclic_rejected=1",
            frame.len(),
            sig.len()
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binds_entire_correction_and_component_root_before_weights() -> Result<()> {
        let mut h = [E::ZERO; CORRECTION];
        let mut root = Digest::ZERO;
        let baseline = combine(&mut Sponge::new(), &h, root)?;
        assert!(combine(&mut Sponge::new(), &h[1..], root).is_err());
        for i in [0, CORRECTION / 2, CORRECTION - 1] {
            h[i] = E::ONE;
            assert_ne!(combine(&mut Sponge::new(), &h, root)?, baseline);
            h[i] = E::ZERO;
        }
        root.elements[0] = F::ONE;
        assert_ne!(combine(&mut Sponge::new(), &h, root)?, baseline);
        Ok(())
    }

    #[test]
    fn terminal_claims_skip_only_two_quotient_heads() -> Result<()> {
        let claims: Vec<_> = (1..=COLUMNS + NEXT).map(E::from_canonical_usize).collect();
        let mut wire = Vec::new();
        for (i, y) in claims.iter().enumerate() {
            if ![63, 71].contains(&i) {
                wire.extend(FieldExtension::<2>::to_basefield_array(y));
            }
        }
        let restored = parse_claims(&wire)?;
        for i in 0..claims.len() {
            assert_eq!(
                restored[i],
                if transmitted(i) { claims[i] } else { E::ZERO }
            );
        }
        assert!(parse_claims(&wire[2..]).is_err());
        wire.extend([F::ZERO; 2]);
        assert!(parse_claims(&wire).is_err());
        assert_eq!(HEADER, 1400);
        Ok(())
    }

    #[test]
    fn canonical_fields_and_paired_words() -> Result<()> {
        let input = [F::ZERO, F::ONE, F::NEG_ONE, F::TWO];
        assert_eq!(fields(&bytes(&input))?, input);
        assert_eq!(
            extension(&input)?[0],
            E::from_basefield_array([F::ZERO, F::ONE])
        );
        assert!(fields(&[0; 7]).is_err());
        assert!(fields(&F::ORDER.to_le_bytes()).is_err());
        assert!(extension(&input[..3]).is_err());
        assert!(decode(&[]).is_err());
        Ok(())
    }
}
