//! In-memory control, exclusive to mobile.py --direct-study.
//!
//! The terminal PLONK proof replaces FRI. Its two *input* proofs still use
//! the pinned cyclic circuit. No direct frame leaves this module and no
//! feedback from this verifier can authorize a wallet transition.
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

#[cfg(test)]
mod cost;
mod paths;
mod plonk;
mod projection;
mod rows;

type Batch = PolynomialBatch<F, Config, 2>;
type Sponge = Challenger<F, H>;
const LOG_N: usize = 15;
const RATE: usize = 6;
const DEPTH: usize = LOG_N + RATE - 2;
const K: usize = 1 << (LOG_N - 2);
const QUERIES: usize = 64;
const WIDTHS: [usize; 3] = [53, 10, 16];
const COLUMNS: usize = WIDTHS[0] + WIDTHS[1] + WIDTHS[2];
const NEXT: usize = 2;
const TAG: &[u8; 8] = b"KPDIR001";
const HEADER: usize = TAG.len() + 4 * 32 + (COLUMNS + NEXT) * 16;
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

fn open(v: &Verifier, head: DirectHead<F, Config, 2>) -> Result<CompactProofV1> {
    let pad = projection::mask()?;
    let [w, p, q] = &head.batches;
    let roots = [w, p, q, &pad].map(|b| b.merkle_tree.cap.0[0]);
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
    let (mut sponge, z) = plonk::transcript(v, inputs, &roots, &claims)?;
    ensure!(z == head.zeta, "PLONK transcript fork");
    let weights = projection::Weights::draw(&mut sponge, z, &claims)?;
    let response = weights.response(&head.batches, &pad)?;
    let positions = rows::positions(&mut sponge, &response);
    let mut words: Vec<_> = response
        .iter()
        .flat_map(FieldExtension::<2>::to_basefield_array)
        .collect();
    rows::open(&head.batches, &pad, &positions, &mut words)?;
    let mut header = TAG.to_vec();
    for root in roots {
        header.extend(bytes(&root.elements));
    }
    for c in claims {
        header.extend(bytes(&FieldExtension::<2>::to_basefield_array(&c)));
    }
    ensure!(header.len() == HEADER);
    CompactProofV1::project(header, inputs, bytes(&words))
}

fn verify(v: &Verifier, wire: &CompactProofV1) -> Result<usize> {
    ensure!(
        wire.version == 1
            && wire.transcript.len() == HEADER + STATEMENT_BYTES
            && wire.transcript.starts_with(TAG)
            && wire.openings.len() <= LIMIT,
        "invalid terminal layout"
    );
    let inputs = wire.statement()?;
    let header = fields(&wire.transcript[TAG.len()..HEADER])?;
    let roots = std::array::from_fn(|i| Digest {
        elements: std::array::from_fn(|j| header[4 * i + j]),
    });
    let claims = extension(&header[16..])?;
    let (mut sponge, z) = plonk::transcript(v, &inputs, &roots, &claims)?;
    let weights = projection::Weights::draw(&mut sponge, z, &claims)?;
    let words = fields(&wire.openings)?;
    let (coeffs, rows) = words.split_at_checked(2 * K).context("short response")?;
    let response = extension(coeffs)?;
    let positions = rows::positions(&mut sponge, &response);
    rows::check(rows, &roots, &positions, &response, &weights)?;
    Ok(positions.len())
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
// one altered row per private phase and the mask must each be rejected.
fn reject_changes(v: &Verifier, wire: &mut CompactProofV1, distinct: usize) -> Result<usize> {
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
        136 + 16 * COLUMNS,
    ] {
        wire.transcript[at] ^= 1;
        ensure!(
            verify(v, wire).is_err(),
            "accepted modified terminal header"
        );
        wire.transcript[at] ^= 1;
        total += 1;
    }
    let r = 16 * K;
    let end = r + 8 * rows::ROW_WORDS * distinct;
    let paths = wire
        .openings
        .len()
        .checked_sub(end)
        .context("missing paths")?;
    ensure!(paths > 0 && paths.is_multiple_of(4 * 32));
    for at in [
        0,
        r - 1,
        r,
        r + 8 * WIDTHS[0],
        r + 8 * (WIDTHS[0] + 4),
        r + 8 * (WIDTHS[0] + 4 + WIDTHS[1]),
        r + 8 * (rows::ROW_WORDS - 6),
        r + 8 * (rows::ROW_WORDS - 1),
        end,
        end + paths / 4,
        end + paths / 2,
        end + 3 * paths / 4,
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
    wire.openings.truncate(end + paths - 8);
    ensure!(verify(v, wire).is_err(), "short frontier");
    Ok(total + 2)
}

impl Engine {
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
        )?;
        let plonk_us = start.elapsed().as_micros();
        ensure!(
            head.public_inputs == original.public_inputs
                && head.batches[0].merkle_tree.cap != original.proof.wires_cap,
            "different monetary statement or reused commitment"
        );
        let wire = open(self, head)?;
        let open_us = start.elapsed().as_micros() - plonk_us;
        let proof = norito::encode_canonical(&wire)?;
        let digest = Sha384::digest(parent);
        let prefix = request_prefix(&Statement::parse(&wire.statement()?)?, false)?;
        let sig = auth::sign_bound(&signer, domain, &[&digest, &proof, &prefix])?;
        let frame = context.pack(&proof, &sig)?;
        let send_us = start.elapsed().as_micros();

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
        let distinct = verify(self, &received)?;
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
        let rejected = reject_changes(self, &mut received, distinct)?;
        let row_bytes = distinct * rows::ROW_WORDS * 8;
        let response = K * 16;
        let paths = wire.openings.len() - response - row_bytes;
        let overhead = frame.len() - HEADER - wire.openings.len() - sig.len();
        println!(
            "direct role={domain:?} bytes={} header={HEADER} response={response} rows={row_bytes} paths={paths} signature={} overhead={overhead} distinct={distinct} plonk_us={plonk_us} open_us={open_us} send_us={send_us} verify_us={verify_us} rejected={rejected} auth_rejected=2 cyclic_rejected=1",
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
