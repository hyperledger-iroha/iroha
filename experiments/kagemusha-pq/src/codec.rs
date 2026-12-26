//! Strict decoding of the reconstructed qp-plonky2 1.6 proof before cyclic verification.
//!
//! All dimensions come from trusted local circuit data. The cyclic decoder
//! additionally checks its locally pinned inactive proof against that shape.
//! No proof-supplied count drives iteration, allocation or a field conversion.

use anyhow::{Context, Result, ensure};
use plonky2::{
    field::types::Field64,
    fri::oracle::SALT_SIZE,
    hash::hash_types::NUM_HASH_OUT_ELTS,
    plonk::{circuit_data::CommonCircuitData, proof::ProofWithPublicInputs},
    util::serialization::{Buffer, Read},
};

use crate::{F, suite::Config};

type P = ProofWithPublicInputs<F, Config, 2>;

/// A cursor over the original bytes. Only path depths and public input
/// counts are literal metadata. All remaining bytes encode Goldilocks words.
struct Cursor<'a>(&'a [u8]);

impl Cursor<'_> {
    fn fields(&mut self, count: usize) -> Result<()> {
        let n = count.checked_mul(8).context("proof word count overflow")?;
        let (words, rest) = self.0.split_at_checked(n).context("truncated proof")?;
        for word in words.as_chunks::<8>().0 {
            ensure!(
                u64::from_le_bytes(*word) < F::ORDER,
                "noncanonical proof field"
            );
        }
        self.0 = rest;
        Ok(())
    }

    fn path(&mut self, expected: usize) -> Result<()> {
        let (&depth, rest) = self.0.split_first().context("missing path length")?;
        ensure!(usize::from(depth) == expected, "wrong Merkle path length");
        self.0 = rest;
        self.fields(NUM_HASH_OUT_ELTS * expected)
    }
}

/// Mirror the pinned uncompressed serializer. A terminal circuit needs only
/// its local key. For the cyclic wallet also check every template dimension
/// against the same lengths used to parse the bytes.
fn preflight(bytes: &[u8], common: &CommonCircuitData<F, 2>, template: Option<&P>) -> Result<()> {
    common.check_valid().map_err(anyhow::Error::msg)?;
    let mut cursor = Cursor(bytes);
    let c = &common.config;
    let params = &common.fri_params;
    let arities = &params.reduction_arity_bits;
    let cap_height = c.fri_config.cap_height;
    let cap_len = 1usize << cap_height;
    let partials = c.num_challenges * common.num_partial_products;
    let lookups = c.num_challenges * common.num_lookup_polys;
    let quotients = c.num_challenges * common.quotient_degree_factor;
    let counts = [
        common.num_constants,
        c.num_routed_wires,
        c.num_wires,
        c.num_challenges,
        c.num_challenges,
        lookups,
        lookups,
        partials,
        quotients,
    ];
    let fri = template.map(|p| &p.proof.opening_proof);
    if let Some(p) = template {
        let proof = &p.proof;
        let fri = &proof.opening_proof;
        ensure!(
            fri.commit_phase_merkle_caps.len() == arities.len(),
            "wrong FRI cap count"
        );
        for cap in [
            &proof.wires_cap,
            &proof.plonk_zs_partial_products_cap,
            &proof.quotient_polys_cap,
        ] {
            ensure!(cap.0.len() == cap_len, "wrong PLONK cap size");
        }
        let openings = &proof.openings;
        for (values, expected) in [
            &openings.constants,
            &openings.plonk_sigmas,
            &openings.wires,
            &openings.plonk_zs,
            &openings.plonk_zs_next,
            &openings.lookup_zs,
            &openings.lookup_zs_next,
            &openings.partial_products,
            &openings.quotient_polys,
        ]
        .into_iter()
        .zip(counts)
        {
            ensure!(values.len() == expected, "wrong PLONK opening count");
        }
        for cap in &fri.commit_phase_merkle_caps {
            ensure!(cap.0.len() == cap_len, "wrong FRI cap size");
        }
        ensure!(
            fri.query_round_proofs.len() == c.fri_config.num_query_rounds,
            "wrong FRI query count"
        );
        ensure!(
            fri.final_poly.coeffs.len() == params.final_poly_len(),
            "wrong final polynomial size"
        );
        ensure!(
            p.public_inputs.len() == common.num_public_inputs,
            "wrong template input count"
        );
    }

    // PLONK caps, quadratic-extension openings, then the FRI caps.
    for _ in 0..3 {
        cursor.fields(NUM_HASH_OUT_ELTS * cap_len)?;
    }
    for count in counts {
        cursor.fields(2 * count)?;
    }
    for _ in arities {
        cursor.fields(NUM_HASH_OUT_ELTS * cap_len)?;
    }
    // Only the first oracle (constants and sigmas) is unsalted in ZK mode.
    let salt = if params.leaf_hiding { SALT_SIZE } else { 0 };
    let widths = [
        common.num_constants + c.num_routed_wires,
        c.num_wires + salt,
        c.num_challenges + partials + lookups + salt,
        quotients + salt,
    ];
    for i in 0..c.fri_config.num_query_rounds {
        let mut depth = params
            .lde_bits()
            .checked_sub(cap_height)
            .context("invalid FRI cap height")?;
        let round = fri.map(|proof| &proof.query_round_proofs[i]);
        if let Some(round) = round {
            let initial = &round.initial_trees_proof.evals_proofs;
            ensure!(initial.len() == widths.len(), "wrong FRI oracle count");
            for ((evals, path), width) in initial.iter().zip(widths) {
                ensure!(evals.len() == width, "wrong FRI leaf size");
                ensure!(path.siblings.len() == depth, "wrong Merkle path length");
            }
            ensure!(round.steps.len() == arities.len(), "wrong FRI step count");
        }
        for width in widths {
            cursor.fields(width)?;
            cursor.path(depth)?;
        }
        for (j, &bits) in arities.iter().enumerate() {
            depth = depth.checked_sub(bits).context("invalid FRI depth")?;
            let count = 1usize << bits;
            if let Some(round) = round {
                let step = &round.steps[j];
                ensure!(step.evals.len() == count, "wrong FRI arity");
                ensure!(
                    step.merkle_proof.siblings.len() == depth,
                    "wrong Merkle path length"
                );
            }
            cursor.fields(2 * count)?;
            cursor.path(depth)?;
        }
    }
    cursor.fields(2 * params.final_poly_len())?;
    cursor.fields(1)?; // Grinding witness.

    let n = common.num_public_inputs;
    cursor.0 = cursor
        .0
        .strip_prefix(&(n as u64).to_le_bytes())
        .context("wrong public input count")?;
    cursor.fields(n)?;
    ensure!(cursor.0.is_empty(), "trailing proof bytes");
    Ok(())
}

/// Decode a canonical proof. The caller still has to verify the cyclic proof
/// and bind its public inputs to the expected wallet statement.
pub(crate) fn decode(bytes: &[u8], common: &CommonCircuitData<F, 2>, template: &P) -> Result<P> {
    decode_checked(bytes, common, Some(template))
}

/// Decode a terminal proof under independently constructed circuit data.
/// The caller must verify it and check its expected public statement.
#[cfg(test)]
pub(crate) fn decode_from_common(bytes: &[u8], common: &CommonCircuitData<F, 2>) -> Result<P> {
    decode_checked(bytes, common, None)
}

fn decode_checked(
    bytes: &[u8],
    common: &CommonCircuitData<F, 2>,
    template: Option<&P>,
) -> Result<P> {
    preflight(bytes, common, template)?;
    // The backend's field and hash readers assume canonical input.
    let mut buffer = Buffer::new(bytes);
    let proof: P = buffer
        .read_proof_with_public_inputs(common)
        .map_err(anyhow::Error::msg)?;
    ensure!(
        buffer.unread_bytes().is_empty() && proof.to_bytes() == bytes,
        "noncanonical proof encoding"
    );
    Ok(proof)
}

#[cfg(test)]
mod tests {
    use plonky2::{
        field::types::Field,
        iop::witness::{PartialWitness, WitnessWrite},
        util::serialization::Write,
    };

    use super::*;
    use crate::{B, suite};

    #[test]
    fn real_proof_round_trip_and_malformed_encodings() -> Result<()> {
        let mut builder = B::new(suite::config());
        let target = builder.add_virtual_public_input();
        let circuit = builder.build::<Config>();
        let prove = |value| -> Result<P> {
            let mut witness = PartialWitness::new();
            witness.set_target(target, value)?;
            circuit.prove(witness)
        };
        let template = prove(F::ONE)?;
        let proof = prove(F::NEG_ONE)?;
        let bytes = proof.to_bytes();
        let parse = |input: &[u8]| {
            let cyclic = decode(input, &circuit.common, &template);
            let terminal = decode_from_common(input, &circuit.common);
            assert_eq!(cyclic.as_ref().ok(), terminal.as_ref().ok());
            cyclic
        };
        let decoded = parse(&bytes)?;
        assert_eq!(decoded, proof);
        circuit.verify(decoded)?;

        // Locate the first path using the pinned serializer, independently
        // of the decoder's width calculations.
        let p = &proof.proof;
        let mut prefix = Vec::new();
        prefix.write_merkle_cap(&p.wires_cap).unwrap();
        prefix
            .write_merkle_cap(&p.plonk_zs_partial_products_cap)
            .unwrap();
        prefix.write_merkle_cap(&p.quotient_polys_cap).unwrap();
        let opening = prefix.len();
        prefix.write_opening_set(&p.openings).unwrap();
        for cap in &p.opening_proof.commit_phase_merkle_caps {
            prefix.write_merkle_cap(cap).unwrap();
        }
        let initial = &p.opening_proof.query_round_proofs[0].initial_trees_proof;
        prefix.write_field_vec(&initial.evals_proofs[0].0).unwrap();
        let path = prefix.len();
        assert!(bytes.starts_with(&prefix));
        assert_eq!(
            usize::from(bytes[path]),
            initial.evals_proofs[0].1.siblings.len()
        );

        let mut bad = bytes.clone();
        // A canonical statement edit is structurally valid. It must still
        // fail the cryptographic check at the layer above this decoder.
        bad[bytes.len() - 8..].fill(0);
        assert!(circuit.verify(parse(&bad)?).is_err());
        bad.copy_from_slice(&bytes);
        let mut wrong_shape = template.clone();
        wrong_shape.proof.opening_proof.query_round_proofs[0]
            .initial_trees_proof
            .evals_proofs[0]
            .1
            .siblings
            .pop();
        assert!(decode(&bytes, &circuit.common, &wrong_shape).is_err());
        for offset in [
            0,
            opening,
            opening + 8,
            path - 8,
            path + 1,
            bytes.len() - 24,
            bytes.len() - 8,
        ] {
            bad[offset..offset + 8].copy_from_slice(&F::ORDER.to_le_bytes());
            assert!(parse(&bad).is_err());
            bad.copy_from_slice(&bytes);
        }
        bad[path] ^= 1;
        assert!(parse(&bad).is_err());
        bad.copy_from_slice(&bytes);
        bad[bytes.len() - 16..bytes.len() - 8].copy_from_slice(&u64::MAX.to_le_bytes());
        assert!(parse(&bad).is_err());
        assert!(parse(&[]).is_err());
        assert!(parse(&bytes[..path]).is_err());
        assert!(parse(&bytes[..bytes.len() - 1]).is_err());
        let mut extra = bytes;
        extra.push(0);
        assert!(parse(&extra).is_err());
        Ok(())
    }
}
