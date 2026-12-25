//! ML-DSA-65 signatures of private-settlement committee members.
//!
//! A settlement committee signs in its lane's consensus suite (`specs/private_settlement.md`,
//! "Committee signature suites"). An ML-DSA-65 member signs FIPS 204 `ML-DSA.Sign` in the
//! deterministic variant, with context [`CONTEXT`], over a settlement preimage
//! `purpose ‖ u64_le(n) ‖ body`: one of the closed set of [`PURPOSES`], then the length of
//! the non-empty canonical body, then exactly that body ([`is_settlement_preimage`]).
//! Deterministic signing lets a restarted member re-create a recorded vote byte for byte.
//!
//! The context separates these signatures from consensus signatures (context
//! `"sumeragi/consensus"`, preimages under `"sumeragi/"`) and from account signatures (empty
//! context, hedged), so none of them verifies as another.

use crate::{
    Algorithm, Error, ML_DSA_65_SIGNATURE_BYTES, PrivateKey, PrivateKeyInner, PublicKey,
    signature::mldsa::Parameters as MlDsaParameters,
};

/// FIPS 204 context string of every private-settlement ML-DSA signature.
pub const CONTEXT: &[u8] = b"iroha/private-settlement";
/// Length of an ML-DSA-65 settlement signature.
pub const SIGNATURE_LEN: usize = ML_DSA_65_SIGNATURE_BYTES;
/// Purpose domains of every preimage a settlement committee member signs: the ordinary
/// availability share, participant phase vote and the two responder attestations, then the
/// priced phase vote and availability share. The data model defines each body's domain; its
/// tests pin that list to this one.
pub const PURPOSES: [&[u8]; 6] = [
    b"iroha:nexus:private-settlement:availability-signature:v1\0",
    b"iroha:nexus:private-settlement:participant-phase-signature:v1\0",
    b"iroha:nexus:private-settlement:auditor-view-attestation:v1\0",
    b"iroha:nexus:private-settlement:audit-approval-acknowledgement-attestation:v1\0",
    b"iroha:nexus:priced-private-settlement:phase-signature:v1\0",
    b"iroha:nexus:priced-private-settlement:availability-signature:v1\0",
];

/// Whether `preimage` is exactly `purpose ‖ u64_le(n) ‖ body` for a purpose in [`PURPOSES`]
/// and a non-empty body of exactly `n` bytes.
///
/// Each purpose ends in its only NUL byte, so no purpose is a prefix of another and a preimage
/// has at most one reading.
#[must_use]
pub fn is_settlement_preimage(preimage: &[u8]) -> bool {
    PURPOSES.iter().any(|purpose| {
        preimage
            .strip_prefix(*purpose)
            .and_then(<[u8]>::split_first_chunk::<8>)
            .is_some_and(|(length, body)| {
                !body.is_empty()
                    && u64::try_from(body.len()).is_ok_and(|n| n == u64::from_le_bytes(*length))
            })
    })
}

/// Sign a settlement preimage with an ML-DSA-65 private key.
///
/// The signature is a function of the key and the preimage alone.
///
/// # Errors
/// [`Error::Signing`] if `preimage` is not an exactly framed settlement preimage
/// ([`is_settlement_preimage`]), if `private_key` is not an ML-DSA-65 key, or if the backend
/// refuses the key.
pub fn sign(private_key: &PrivateKey, preimage: &[u8]) -> Result<[u8; SIGNATURE_LEN], Error> {
    use crate::secrecy::ExposeSecret as _;
    if !is_settlement_preimage(preimage) {
        return Err(Error::Signing(
            "not a private-settlement preimage".to_owned(),
        ));
    }
    let PrivateKeyInner::MlDsa(secret) = private_key.0.expose_secret() else {
        return Err(Error::Signing(
            "settlement ML-DSA signing requires an ML-DSA-65 private key".to_owned(),
        ));
    };
    if secret.parameters() != MlDsaParameters::Dsa65 {
        return Err(Error::Signing(
            "settlement ML-DSA signing requires an ML-DSA-65 private key".to_owned(),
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

/// Verify an ML-DSA-65 settlement signature.
///
/// Returns `false` for a preimage that is not an exactly framed settlement preimage, a public
/// key that is not ML-DSA-65, a signature of another length, or a signature that does not
/// verify under [`CONTEXT`].
#[must_use]
pub fn verify(public_key: &PublicKey, preimage: &[u8], signature: &[u8]) -> bool {
    if !is_settlement_preimage(preimage) || signature.len() != SIGNATURE_LEN {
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
    use crate::{KeyPair, Signature};

    fn keypair(seed: u8) -> KeyPair {
        KeyPair::from_seed(vec![seed; 32], Algorithm::MlDsa)
    }

    fn framed(purpose: &[u8], body: &[u8]) -> Vec<u8> {
        [purpose, &(body.len() as u64).to_le_bytes(), body].concat()
    }

    fn preimage(purpose: &[u8], fill: u8) -> Vec<u8> {
        framed(purpose, &[fill; 40])
    }

    #[test]
    fn settlement_preimages_sign_deterministically_and_verify() {
        let key = keypair(1);
        for purpose in PURPOSES {
            let bytes = preimage(purpose, 0x42);
            assert!(is_settlement_preimage(&bytes));
            let first = sign(key.private_key(), &bytes).expect("sign");
            assert_eq!(first, sign(key.private_key(), &bytes).expect("sign again"));
            assert!(verify(key.public_key(), &bytes, &first));
            assert!(!verify(key.public_key(), &preimage(purpose, 0x43), &first));
        }
    }

    #[test]
    fn purposes_are_distinct_and_none_is_a_prefix_of_another() {
        for (i, first) in PURPOSES.iter().enumerate() {
            assert_eq!(first.last(), Some(&0));
            for second in &PURPOSES[i + 1..] {
                assert!(!first.starts_with(second) && !second.starts_with(first));
            }
        }
    }

    #[test]
    fn preimages_outside_the_settlement_purposes_or_framing_are_refused() {
        let key = keypair(2);
        let secret = key.private_key().try_to_bytes().expect("secret").1;
        let purpose = PURPOSES[1];
        let body = [0x5A; 40];
        let mut longer = framed(purpose, &body);
        longer.push(0);
        let mut shorter = framed(purpose, &body);
        shorter.pop();
        let mut overstated = framed(purpose, &body);
        overstated[purpose.len()] += 1;
        for bytes in [
            // Other purposes: consensus, an auditor's approval, an unlisted settlement domain.
            b"sumeragi/sig\x03".to_vec(),
            framed(
                b"iroha:nexus:private-settlement:audit-approval-signature:v1\0",
                &body,
            ),
            framed(
                b"iroha:nexus:private-settlement:phase-signature:v2\0",
                &body,
            ),
            framed(b"iroha:nexus:private-settlement:", &body),
            [b"hello".as_slice(), &body].concat(),
            // Malformed framing under a listed purpose.
            purpose.to_vec(),
            [purpose, &[0; 7]].concat(),
            framed(purpose, &[]),
            longer,
            shorter,
            overstated,
            [purpose, &body].concat(),
        ] {
            assert!(!is_settlement_preimage(&bytes));
            assert!(sign(key.private_key(), &bytes).is_err());
            let raw = soranet_pq::sign_mldsa_deterministic(
                soranet_pq::MlDsaSuite::MlDsa65,
                &secret,
                CONTEXT,
                &bytes,
            )
            .expect("raw signature");
            assert!(!verify(key.public_key(), &bytes, raw.as_bytes()));
        }
    }

    #[test]
    fn signatures_under_other_contexts_do_not_verify() {
        let key = keypair(3);
        let secret = key.private_key().try_to_bytes().expect("secret").1;
        let bytes = preimage(PURPOSES[0], 0x07);
        for context in [&b""[..], b"sumeragi/consensus"] {
            let other = soranet_pq::sign_mldsa_deterministic(
                soranet_pq::MlDsaSuite::MlDsa65,
                &secret,
                context,
                &bytes,
            )
            .expect("raw signature");
            assert!(!verify(key.public_key(), &bytes, other.as_bytes()));
        }
        let account = Signature::new(key.private_key(), &bytes);
        assert!(!verify(key.public_key(), &bytes, account.payload()));
    }

    #[test]
    fn other_keys_and_malformed_signatures_are_refused() {
        let key = keypair(4);
        let bytes = preimage(PURPOSES[4], 0x09);
        let signature = sign(key.private_key(), &bytes).expect("sign");
        assert!(!verify(keypair(5).public_key(), &bytes, &signature));
        let mut tampered = signature;
        tampered[0] ^= 1;
        assert!(!verify(key.public_key(), &bytes, &tampered));
        assert!(!verify(
            key.public_key(),
            &bytes,
            &signature[..SIGNATURE_LEN - 1]
        ));
        for algorithm in [Algorithm::Ed25519, Algorithm::MlDsa87, Algorithm::BlsNormal] {
            let other = KeyPair::from_seed(vec![6; 32], algorithm);
            assert!(sign(other.private_key(), &bytes).is_err(), "{algorithm:?}");
            assert!(
                !verify(other.public_key(), &bytes, &signature),
                "{algorithm:?}"
            );
        }
    }
}
