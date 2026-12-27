//! Pinned public setup for phone proving and verification. No wallet inputs.
//!
//! Only the exact bytes of a locally generated, independently approved setup
//! reach the backend parameter readers. The SHA-384 pin covers common data,
//! gate definitions as serialized by this backend, both keys and the empty
//! proof. Payment data never supply parameters or expected hashes.

use super::*;
use anyhow::{Context, anyhow};
use norito::{DecodeLimits, NoritoDeserialize, NoritoSchema, NoritoSerialize};
use sha2::{Digest as _, Sha384};

use crate::suite::WalletGates;

/// Maximum size of the only supported parameter envelope, including header.
pub const MAX_SETUP: usize = 512 * 1024;

#[derive(NoritoSchema, NoritoSerialize, NoritoDeserialize)]
#[norito_schema(name = "iroha::kagemusha_pq::PublicSetupV1")]
struct PublicSetupV1 {
    version: u8,
    active: Vec<u8>,
    inactive: Vec<u8>,
    empty_proof: Vec<u8>,
}

// qp-plonky2 1.6.0 commits the flattened cap, padded domain hash and
// trace degree bits in that order. Check the serialized digest against its
// own fields too. This supplements the independent approval of the setup.
pub(super) fn check_role(key: &Key, role: u8, common: &Common) -> Result<()> {
    use crate::suite::H;
    use plonky2::plonk::config::Hasher;

    let cap = &key.constants_sigmas_cap;
    ensure!(
        cap.len() == 1 << common.config.fri_config.cap_height,
        "wrong installed cap height"
    );
    let mut input = cap.flatten();
    input.extend(H::hash_pad(&circuit_domain(role)).elements);
    input.push(F::from_canonical_usize(common.degree_bits()));
    ensure!(
        H::hash_no_pad(&input) == key.circuit_digest,
        "installed cap or role mismatch"
    );
    Ok(())
}

impl Verifier {
    /// Export public data only. Supply an independently pinned SHA-384 of the
    /// resulting bytes and the approved circuit digest to the receiving device.
    pub fn public_setup(&self) -> Result<Vec<u8>> {
        let setup = PublicSetupV1 {
            version: 1,
            active: self
                .data
                .to_bytes(&WalletGates)
                .map_err(|_| anyhow!("cannot encode circuit data"))?,
            inactive: self
                .base_key
                .to_bytes()
                .map_err(|_| anyhow!("cannot encode inactive key"))?,
            empty_proof: self.base.to_bytes(),
        };
        let bytes = norito::encode_canonical(&setup)?;
        ensure!(bytes.len() <= MAX_SETUP, "oversized public setup");
        Ok(bytes)
    }

    /// Open a previously authenticated local installation for verification
    /// without building the public columns yet. First use rebuilds them
    /// unless a prover already shares them. Obtain both pins from a trusted
    /// build. Never accept either pin from a wallet exchange or setup file.
    pub fn from_approved(
        bytes: &[u8],
        expected_sha384: [u8; 48],
        expected_circuit: [u8; 32],
    ) -> Result<Self> {
        ensure!(
            (1..=MAX_SETUP).contains(&bytes.len()),
            "invalid public setup length"
        );
        ensure!(
            Sha384::digest(bytes).as_slice() == expected_sha384,
            "unapproved setup digest"
        );
        let budget = DecodeLimits::new(MAX_SETUP, MAX_SETUP, MAX_SETUP, 4 * MAX_SETUP, 8);
        let setup: PublicSetupV1 = norito::decode_canonical_with_limits(bytes, budget)?;
        ensure!(setup.version == 1, "wrong public setup version");
        let data = VerificationData::from_bytes(setup.active, &WalletGates)
            .map_err(|_| anyhow!("invalid verifier parameters"))?;
        let common = &data.common;
        ensure!(
            common.config == config()
                && common.degree() == 32768
                && common.num_public_inputs
                    == WIDTH + 4 + 4 * (1 << common.config.fri_config.cap_height),
            "wrong circuit geometry"
        );
        ensure!(
            crate::digest_bytes(data.verifier_only.circuit_digest) == expected_circuit,
            "wrong installed circuit"
        );
        let base_key =
            Key::from_bytes(setup.inactive).map_err(|_| anyhow!("invalid inactive key"))?;
        ensure!(
            base_key != data.verifier_only,
            "inactive key equals the recursive key"
        );
        check_role(&data.verifier_only, 1, common)?;
        check_role(&base_key, 0, common)?;
        let length = setup.empty_proof.len();
        let base =
            Proof::from_bytes(setup.empty_proof, common).context("invalid inactive proof")?;
        ensure!(
            base.public_inputs.len() == common.num_public_inputs
                && base.public_inputs.iter().all(|v| *v == F::ZERO),
            "inactive inputs are not zero"
        );
        let verifier = Self {
            data,
            base_key,
            fixed: OnceLock::new(),
            base,
            length,
        };
        ensure!(
            verifier.public_setup()? == bytes,
            "noncanonical public setup"
        );
        let inactive = VerificationData {
            verifier_only: verifier.base_key.clone(),
            common: verifier.data.common.clone(),
        };
        inactive
            .verify(verifier.base.clone())
            .context("invalid inactive proof")?;
        Ok(verifier)
    }
}

impl Engine {
    /// Build the local step circuit once. The supplied setup avoids sizing
    /// passes and empty proof generation. Return no prover unless all rebuilt
    /// parameters, including the entire cap, match the approved verifier.
    pub fn from_verifier(mut verifier: Verifier) -> Result<Self> {
        let (builder, targets) = build_step(&verifier.data.common, Some(&verifier.base_key));
        let data = builder.build::<Config>();
        ensure!(
            data.common == verifier.data.common
                && data.verifier_only == verifier.data.verifier_only,
            "local prover differs from approved setup"
        );
        let data = Arc::new(data);
        verifier.fixed = OnceLock::from(Ok(fixed::Source::Shared(data.clone())));
        Ok(Self {
            data,
            targets,
            verifier,
        })
    }
}
