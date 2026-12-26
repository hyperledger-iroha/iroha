//! ML-DSA-65 consensus signatures of the hybrid post-quantum Sumeragi suite.
//!
//! `specs/sumeragi_pq_finality.md` §4.2: the ML-DSA half of a consensus signature is FIPS 204
//! `ML-DSA.Sign` in the deterministic variant, with context [`CONTEXT`], over the exact
//! allowlisted preimage `P` ([`ConsensusContext::of_preimage`]) whose BLS half signs
//! `SHA-256(P)`. Deterministic signing lets a restarted node re-create a recorded signature
//! byte for byte. Account keys sign with the empty context and the hedged variant, so an
//! account signature never verifies here.
//!
//! No committee selects the hybrid suite yet; the node adapter is unit R4 of the design record.

use crate::{
    Algorithm, Error, ML_DSA_65_PUBLIC_KEY_BYTES, ML_DSA_65_SIGNATURE_BYTES, PrivateKey,
    PrivateKeyInner, PublicKey, bls::consensus::ConsensusContext,
    signature::mldsa::Parameters as MlDsaParameters,
};

/// FIPS 204 context string of every ML-DSA consensus signature.
pub const CONTEXT: &[u8] = b"sumeragi/consensus";
/// Length of an ML-DSA-65 consensus public key.
pub const PUBLIC_KEY_LEN: usize = ML_DSA_65_PUBLIC_KEY_BYTES;
/// Length of an ML-DSA-65 consensus signature.
pub const SIGNATURE_LEN: usize = ML_DSA_65_SIGNATURE_BYTES;

/// Sign an allowlisted consensus preimage with an ML-DSA-65 private key.
///
/// The signature is a function of the key and the preimage alone.
///
/// # Errors
/// [`Error::Signing`] if `preimage` matches no allowlist row, if `private_key` is not an
/// ML-DSA-65 key, or if the backend refuses the key.
pub fn sign(private_key: &PrivateKey, preimage: &[u8]) -> Result<[u8; SIGNATURE_LEN], Error> {
    use crate::secrecy::ExposeSecret as _;
    if ConsensusContext::of_preimage(preimage).is_none() {
        return Err(Error::Signing(
            "not an allowlisted consensus preimage".to_owned(),
        ));
    }
    let PrivateKeyInner::MlDsa(secret) = private_key.0.expose_secret() else {
        return Err(Error::Signing(
            "consensus ML-DSA signing requires an ML-DSA-65 private key".to_owned(),
        ));
    };
    if secret.parameters() != MlDsaParameters::Dsa65 {
        return Err(Error::Signing(
            "consensus ML-DSA signing requires an ML-DSA-65 private key".to_owned(),
        ));
    }
    let signature = soranet_pq::sign_mldsa_deterministic(
        soranet_pq::MlDsaSuite::MlDsa65,
        secret.as_secret(),
        CONTEXT,
        preimage,
    )
    .map_err(|err| Error::Signing(err.to_string()))?;
    signature
        .as_bytes()
        .try_into()
        .map_err(|_| Error::Signing("ML-DSA-65 signature length".to_owned()))
}

/// Verify an ML-DSA-65 consensus signature over an allowlisted preimage.
///
/// Returns `false` for a preimage that matches no allowlist row, a public key that is not
/// ML-DSA-65, a signature of another length, or a signature that does not verify under
/// [`CONTEXT`].
#[must_use]
pub fn verify(public_key: &PublicKey, preimage: &[u8], signature: &[u8]) -> bool {
    if ConsensusContext::of_preimage(preimage).is_none() || signature.len() != SIGNATURE_LEN {
        return false;
    }
    let Ok((Algorithm::MlDsa, payload)) = public_key.try_to_bytes() else {
        return false;
    };
    soranet_pq::verify_mldsa(
        soranet_pq::MlDsaSuite::MlDsa65,
        payload,
        CONTEXT,
        preimage,
        signature,
    )
    .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{KeyPair, Signature, bls::consensus};
    use ml_dsa::{ExpandedSigningKey, MlDsa65, Seed};

    const TAG_SIG: &[u8] = b"sumeragi/sig";
    const TAG_AVAILABILITY_SIGN: &[u8] = b"sumeragi/availability/sign";

    /// A preimage of `context`'s exact length and prefix, filled with `fill`.
    fn preimage(context: ConsensusContext, fill: u8) -> Vec<u8> {
        let (tag, kind): (&[u8], u8) = match context {
            ConsensusContext::Proposal => (TAG_SIG, 0x01),
            ConsensusContext::Prepare => (TAG_SIG, 0x02),
            ConsensusContext::Commit => (TAG_SIG, 0x03),
            ConsensusContext::TimeoutWithoutHighQc | ConsensusContext::TimeoutWithHighQc => {
                (TAG_SIG, 0x04)
            }
            ConsensusContext::Echo => (TAG_SIG, 0x05),
            ConsensusContext::AvailabilityManifest => (TAG_AVAILABILITY_SIGN, 0x00),
            ConsensusContext::AvailabilityRow => (TAG_AVAILABILITY_SIGN, 0x01),
        };
        let mut bytes = vec![fill; context.preimage_len()];
        bytes[..tag.len()].copy_from_slice(tag);
        bytes[tag.len()] = kind;
        match context {
            ConsensusContext::TimeoutWithoutHighQc => bytes[101] = 0x00,
            ConsensusContext::TimeoutWithHighQc => bytes[101] = 0x01,
            _ => {}
        }
        assert_eq!(ConsensusContext::of_preimage(&bytes), Some(context));
        bytes
    }

    /// An ML-DSA-65 key pair from a FIPS 204 seed, as Iroha keys.
    fn keypair(first: u8) -> ([u8; 32], PublicKey, PrivateKey) {
        let seed: [u8; 32] =
            core::array::from_fn(|i| first.wrapping_add(u8::try_from(i).expect("32 bytes")));
        let pair = soranet_pq::generate_mldsa_keypair_from_fips_seed(
            soranet_pq::MlDsaSuite::MlDsa65,
            &seed,
        )
        .expect("keypair");
        let public = PublicKey::from_bytes(Algorithm::MlDsa, pair.public_key()).expect("public");
        let private = PrivateKey::from_bytes(Algorithm::MlDsa, pair.secret_key()).expect("private");
        (seed, public, private)
    }

    #[test]
    fn every_allowlisted_context_signs_deterministically_and_verifies() {
        let (_, public, private) = keypair(1);
        for context in ConsensusContext::ALL {
            let bytes = preimage(context, 0x42);
            let first = sign(&private, &bytes).expect("sign");
            assert_eq!(
                first,
                sign(&private, &bytes).expect("sign again"),
                "{context:?}"
            );
            assert!(verify(&public, &bytes, &first), "{context:?}");
            let other = preimage(context, 0x43);
            assert!(
                !verify(&public, &other, &first),
                "{context:?} binds its preimage"
            );
        }
    }

    #[test]
    fn signatures_match_rustcrypto_deterministic_signing() {
        let (seed, public, private) = keypair(7);
        let reference = ExpandedSigningKey::<MlDsa65>::from_seed(&Seed::from(seed));
        assert_eq!(
            public.try_to_bytes().expect("payload").1,
            reference.verifying_key().encode().as_slice()
        );
        for context in [
            ConsensusContext::Commit,
            ConsensusContext::AvailabilityManifest,
        ] {
            let bytes = preimage(context, 0x11);
            let expected = reference
                .sign_deterministic(&bytes, CONTEXT)
                .expect("short context")
                .encode();
            assert_eq!(
                sign(&private, &bytes).expect("sign").as_slice(),
                expected.as_slice(),
                "{context:?}"
            );
        }
    }

    #[test]
    fn preimages_outside_the_allowlist_are_refused() {
        let (_, public, private) = keypair(2);
        let mut short = preimage(ConsensusContext::Prepare, 0x01);
        short.pop();
        for bytes in [b"hello".to_vec(), short] {
            assert!(sign(&private, &bytes).is_err());
            let raw = soranet_pq::sign_mldsa_deterministic(
                soranet_pq::MlDsaSuite::MlDsa65,
                private_secret(&private).as_slice(),
                CONTEXT,
                &bytes,
            )
            .expect("raw signature");
            assert!(!verify(&public, &bytes, raw.as_bytes()));
        }
    }

    #[test]
    fn signatures_under_other_contexts_do_not_verify() {
        let (_, public, private) = keypair(3);
        let bytes = preimage(ConsensusContext::Commit, 0x07);
        let empty_context = soranet_pq::sign_mldsa_deterministic(
            soranet_pq::MlDsaSuite::MlDsa65,
            private_secret(&private).as_slice(),
            b"",
            &bytes,
        )
        .expect("raw signature");
        assert!(!verify(&public, &bytes, empty_context.as_bytes()));
        let account = Signature::new(&private, &bytes);
        assert!(!verify(&public, &bytes, account.payload()));
    }

    #[test]
    fn other_keys_and_malformed_signatures_are_refused() {
        let (_, public, private) = keypair(4);
        let (_, other_public, _) = keypair(5);
        let bytes = preimage(ConsensusContext::Proposal, 0x09);
        let signature = sign(&private, &bytes).expect("sign");
        assert!(!verify(&other_public, &bytes, &signature));
        let mut tampered = signature;
        tampered[0] ^= 1;
        assert!(!verify(&public, &bytes, &tampered));
        assert!(!verify(&public, &bytes, &signature[..SIGNATURE_LEN - 1]));

        let ed25519 = KeyPair::from_seed(vec![1; 32], Algorithm::Ed25519);
        assert!(sign(ed25519.private_key(), &bytes).is_err());
        assert!(!verify(ed25519.public_key(), &bytes, &signature));
        let mldsa87 = KeyPair::from_seed(vec![2; 32], Algorithm::MlDsa87);
        assert!(sign(mldsa87.private_key(), &bytes).is_err());
        let bls = KeyPair::from_seed(vec![3; 32], Algorithm::BlsNormal);
        assert!(sign(bls.private_key(), &bytes).is_err());
        let digest = consensus::ConsensusDigest::from_preimage(&bytes).expect("allowlisted");
        let bls_signature = consensus::sign(bls.private_key(), &digest).expect("bls");
        assert!(!verify(bls.public_key(), &bytes, &bls_signature));
    }

    fn private_secret(private: &PrivateKey) -> Vec<u8> {
        private.try_to_bytes().expect("ML-DSA secret").1
    }
}
