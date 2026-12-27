//! Detached ML-DSA-65 co-signatures for an installed Spartan exchange.
//!
//! The caller supplies the current issuer key and policy from independently
//! authenticated governance state. A peer cannot select these trust roots.
//! The issuer authorizes each exact credential and device key. Every stage
//! commits to that same issuer and authenticated policy. The ordinary
//! credential, hardware signature, linked proof and accumulation checks remain
//! mandatory. A successful read-only verification never mutates custody.

use super::native::{
    AuthenticatedParameters, Engine, Error, MAX_EXCHANGE_REPORT_CREDIT_STATUS_BYTES,
    MAX_EXCHANGE_REPORT_PAYMENT_BYTES, MAX_EXCHANGE_REPORT_REQUEST_BYTES, NativeEngine,
    OpenRequestPeer, Result, VerifiedCreditStatus, VerifiedIncomingPayment,
};
use crate::kagemusha_wallet_enrollment_v1::SPARTAN_CREDENTIAL_BYTES_V1;
use iroha_crypto::{
    ML_DSA_65_PUBLIC_KEY_BYTES, ML_DSA_65_SIGNATURE_BYTES, MlDsaSuite,
    pqc_verify_batch_deterministic,
};
use sha2::{Digest, Sha384};

pub mod funding;

type CredentialBytes = [u8; SPARTAN_CREDENTIAL_BYTES_V1];
type PublicKeyBytes = [u8; ML_DSA_65_PUBLIC_KEY_BYTES];
type Commitment = [u8; 48];
const PREFIX: &[u8] = b"IROHA-KAGEMUSHA-SPARTAN-PQ-V1\0";
const ENROLLMENT_PREFIX: &[u8] = b"IROHA-KAGEMUSHA-SPARTAN-PQ-ENROLLMENT-V1\0";
const ABSENT: Commitment = [0; 48];

/// Protected record to consult before endorsing an output after a restart.
#[derive(Clone, Copy)]
pub enum PaymentOrigin {
    /// Payer's released Send operation ID.
    Send([u8; 32]),
    /// Receiver's persistent opening ID, before the payment-specific status lookup.
    Request([u8; 32]),
}

fn fixed_nonzero<'a, const N: usize>(value: &'a [u8], name: &'static str) -> Result<&'a [u8; N]> {
    let bytes: &[u8; N] = value.try_into().map_err(|_| Error::Malformed(name))?;
    if bytes.iter().all(|&v| v == 0) {
        return Err(Error::Malformed(name));
    }
    Ok(bytes)
}

// Use one immutable policy and one hash of the raw issuer key for both
// credential authorizations and all three exchange endorsements.
struct Issuer<'a> {
    policy: &'a [u8; 32],
    key: &'a PublicKeyBytes,
    key_hash: Commitment,
}

impl<'a> Issuer<'a> {
    fn new(policy_digest: &'a [u8], issuer_key: &'a [u8]) -> Result<Self> {
        let policy = fixed_nonzero(policy_digest, "Spartan PQ issuer policy")?;
        let key = fixed_nonzero(issuer_key, "Spartan PQ issuer key")?;
        Ok(Self {
            policy,
            key,
            key_hash: sha384(key),
        })
    }
}

/// Construct the issuer's 48-byte signing message for one exact enrollment.
/// Use pure ML-DSA-65 with empty context. Before signing, the issuer must
/// authenticate the credential, attestation, proof of possession and policy.
/// Computing the message alone provides no enrollment authority.
///
/// # Errors
/// Rejects malformed or missing inputs, unsigned credentials and attempts
/// to use the issuer's own key as a device key.
pub fn authorization_digest(
    parameter_id: &[u8],
    policy_digest: &[u8],
    issuer_key: &[u8],
    credential: &[u8],
    key: &[u8],
) -> Result<[u8; 48]> {
    let parameter_id = fixed_nonzero::<32>(parameter_id, "Spartan PQ parameter id")?;
    let issuer = Issuer::new(policy_digest, issuer_key)?;
    enrollment_digest(parameter_id, &issuer, credential, key)
}

fn enrollment_digest(
    parameter_id: &[u8; 32],
    issuer: &Issuer<'_>,
    credential: &[u8],
    key: &[u8],
) -> Result<Commitment> {
    let device = fixed_nonzero::<ML_DSA_65_PUBLIC_KEY_BYTES>(key, "Spartan PQ device key")?;
    if issuer.key == device {
        return Err(Error::AuthorityMismatch("Spartan PQ issuer and device"));
    }
    let original =
        fixed_nonzero::<SPARTAN_CREDENTIAL_BYTES_V1>(credential, "Spartan PQ credential")?;
    if original[..2] != 1_u16.to_le_bytes()
        || original[2..130]
            .chunks_exact(32)
            .any(|field| field == [0; 32])
        || original[532..] == [0; 64]
        || iroha_data_model::kagemusha::KagemushaDevicePublicKeyV1::try_from(&original[130..195])
            .is_err()
    {
        return Err(Error::Malformed(
            "Spartan PQ credential identity or signature",
        ));
    }
    Ok(Sha384::new()
        .chain_update(ENROLLMENT_PREFIX)
        .chain_update(parameter_id)
        .chain_update(issuer.policy)
        .chain_update(issuer.key_hash)
        .chain_update(sha384(original))
        .chain_update(sha384(device))
        .finalize()
        .into())
}

/// Two issuer-authorized wallets under one policy snapshot. Discard the
/// pair on any policy change, key rotation, credential renewal or revocation.
pub struct Pins<'a> {
    parameter_id: &'a [u8; 32],
    policy_digest: [u8; 32],
    issuer_hash: Commitment,
    receiver_credential: &'a CredentialBytes,
    receiver_key: &'a PublicKeyBytes,
    payer_credential: &'a CredentialBytes,
    payer_key: &'a PublicKeyBytes,
}

impl<'a> Pins<'a> {
    /// Verify both ML-DSA-65 issuer authorizations under the same parameter
    /// id, policy digest and issuer key. Obtain these roots independently of
    /// the exchange. The caller must establish freshness and revocation from
    /// current authenticated policy. The ordinary Spartan credential signatures
    /// and installed key tables are checked against the actual exchange later.
    ///
    /// # Errors
    /// Rejects invalid authorizations, malformed pins, different assets or
    /// schemes, repeated wallets or repeated payment or post-quantum keys.
    pub fn new(
        parameter_id: &'a [u8],
        policy_digest: &[u8],
        issuer_key: &[u8],
        receiver_credential: &'a [u8],
        receiver_key: &'a [u8],
        receiver_authorization: &[u8],
        payer_credential: &'a [u8],
        payer_key: &'a [u8],
        payer_authorization: &[u8],
    ) -> Result<Self> {
        let issuer = Issuer::new(policy_digest, issuer_key)?;
        let pins = Self::parse_pair(
            parameter_id,
            &issuer,
            receiver_credential,
            receiver_key,
            payer_credential,
            payer_key,
        )?;
        let receiver = enrollment_digest(
            pins.parameter_id,
            &issuer,
            receiver_credential,
            receiver_key,
        )?;
        let payer = enrollment_digest(pins.parameter_id, &issuer, payer_credential, payer_key)?;
        pqc_verify_batch_deterministic(
            MlDsaSuite::MlDsa65,
            &[&receiver, &payer],
            &[receiver_authorization, payer_authorization],
            &[issuer_key, issuer_key],
        )
        .map_err(|_| Error::AuthorityMismatch("Spartan PQ issuer authorization"))?;
        Ok(pins)
    }

    fn parse_pair(
        parameter_id: &'a [u8],
        issuer: &Issuer<'_>,
        receiver_credential: &'a [u8],
        receiver_key: &'a [u8],
        payer_credential: &'a [u8],
        payer_key: &'a [u8],
    ) -> Result<Self> {
        let pins = Self {
            parameter_id: fixed_nonzero(parameter_id, "Spartan PQ parameter id")?,
            policy_digest: *issuer.policy,
            issuer_hash: issuer.key_hash,
            receiver_credential: fixed_nonzero(
                receiver_credential,
                "Spartan PQ receiver credential",
            )?,
            receiver_key: fixed_nonzero(receiver_key, "Spartan PQ receiver key")?,
            payer_credential: fixed_nonzero(payer_credential, "Spartan PQ payer credential")?,
            payer_key: fixed_nonzero(payer_key, "Spartan PQ payer key")?,
        };
        if pins.receiver_key == pins.payer_key || pins.receiver_credential == pins.payer_credential
        {
            return Err(Error::AuthorityMismatch("Spartan PQ role separation"));
        }
        let receiver = NativeEngine::credential_original_fields(pins.receiver_credential)?;
        let payer = NativeEngine::credential_original_fields(pins.payer_credential)?;
        if receiver.scheme_id != payer.scheme_id
            || receiver.asset_digest != payer.asset_digest
            || receiver.wallet_id == payer.wallet_id
            || receiver.payment_key == payer.payment_key
        {
            return Err(Error::AuthorityMismatch("Spartan PQ enrollment pair"));
        }
        Ok(pins)
    }

    /// Exact 596-byte issuer-signed payer credential.
    #[must_use]
    pub fn payer_credential(&self) -> &[u8] {
        self.payer_credential
    }

    /// Exact 596-byte issuer-signed receiver credential.
    #[must_use]
    pub fn receiver_credential(&self) -> &[u8] {
        self.receiver_credential
    }
}

#[derive(Clone, Copy)]
enum Stage<'a> {
    Request,
    Payment(&'a [u8]),
    CreditStatus(&'a [u8], &'a [u8]),
}

fn sha384(bytes: &[u8]) -> Commitment {
    Sha384::digest(bytes).into()
}

/// After the 32-byte parameter id and 32-byte policy digest, all slots
/// are 48 bytes, beginning with the SHA-384 hash of the raw issuer key.
/// The receiver does not yet know who will pay an open Request.
fn transcript(pins: &Pins<'_>, request: &[u8], stage: Stage<'_>) -> Commitment {
    let (tag, payment, status) = match stage {
        Stage::Request => (1_u8, None, None),
        Stage::Payment(payment) => (2, Some(payment), None),
        Stage::CreditStatus(payment, status) => (3, Some(payment), Some(status)),
    };
    let (payer, key) = if payment.is_some() {
        (sha384(pins.payer_credential), sha384(pins.payer_key))
    } else {
        (ABSENT, ABSENT)
    };
    Sha384::new()
        .chain_update(PREFIX)
        .chain_update([tag])
        .chain_update(pins.parameter_id)
        .chain_update(pins.policy_digest)
        .chain_update(pins.issuer_hash)
        .chain_update(sha384(pins.receiver_credential))
        .chain_update(sha384(pins.receiver_key))
        .chain_update(payer)
        .chain_update(key)
        .chain_update(sha384(request))
        .chain_update(payment.map_or(ABSENT, sha384))
        .chain_update(status.map_or(ABSENT, sha384))
        .finalize()
        .into()
}

fn bounded(original: &[u8], maximum: usize) -> Result<()> {
    if original.is_empty() || original.len() > maximum {
        return Err(Error::ResourceLimit);
    }
    Ok(())
}

fn verify_detached(
    pins: &Pins<'_>,
    request: &[u8],
    stage: Stage<'_>,
    signature: &[u8],
) -> Result<()> {
    bounded(request, MAX_EXCHANGE_REPORT_REQUEST_BYTES)?;
    if let Stage::Payment(payment) | Stage::CreditStatus(payment, _) = stage {
        bounded(payment, MAX_EXCHANGE_REPORT_PAYMENT_BYTES)?;
    }
    if let Stage::CreditStatus(_, status) = stage {
        bounded(status, MAX_EXCHANGE_REPORT_CREDIT_STATUS_BYTES)?;
    }
    let key = match stage {
        Stage::Payment(_) => pins.payer_key,
        Stage::Request | Stage::CreditStatus(_, _) => pins.receiver_key,
    };
    let signature = fixed_nonzero::<ML_DSA_65_SIGNATURE_BYTES>(signature, "Spartan PQ signature")?;
    let message = transcript(pins, request, stage);
    pqc_verify_batch_deterministic(MlDsaSuite::MlDsa65, &[&message], &[signature], &[key])
        .map_err(|_| Error::AuthorityMismatch("Spartan PQ co-signature"))
}

fn authenticate_request<'a>(
    engine: &NativeEngine,
    parameters: &AuthenticatedParameters,
    pins: &Pins<'_>,
    request: &'a [u8],
    request_signature: &[u8],
) -> Result<OpenRequestPeer<'a>> {
    if pins.parameter_id != parameters.id() {
        return Err(Error::AuthorityMismatch("Spartan PQ installed parameters"));
    }
    verify_detached(pins, request, Stage::Request, request_signature)?;
    let quote = engine.authenticate_open_request_peer(request, parameters)?;
    if quote.receiver_credential != pins.receiver_credential() {
        return Err(Error::AuthorityMismatch("Spartan PQ receiver credential"));
    }
    Ok(quote)
}

/// Verify both signatures, the exact pinned receiver credential, issuer,
/// destination account and any fee schedule against the installed authority.
///
/// # Errors
/// Rejects a foreign parameter id, malformed originals, changed enrollment or
/// any failed signature or policy check.
pub fn verify_request<'a>(
    parameters: &AuthenticatedParameters,
    pins: &Pins<'_>,
    request: &'a [u8],
    request_signature: &[u8],
) -> Result<OpenRequestPeer<'a>> {
    authenticate_request(
        &NativeEngine::default(),
        parameters,
        pins,
        request,
        request_signature,
    )
}

// Same specialization as the native CreditStatus verifier's bind_request.
// Only the payer wallet/account (66..130) and the sequence (194..210) may
// change. The native Send proof authenticates that sequence. Preserve even
// the exact original P-256 signature on the receiver's quote.
fn bind_payment(
    pins: &Pins<'_>,
    quote: &[u8],
    completed: &[u8; 418],
    signature: &[u8; 64],
    payer: &super::native::Credential,
) -> Result<()> {
    let original = pins.payer_credential();
    if original[..payer.body.len()] != payer.body
        || original[payer.body.len()..] != payer.signature
        || completed[2..130] != payer.body[2..130]
    {
        return Err(Error::AuthorityMismatch("Spartan PQ payer credential"));
    }
    if quote.len() != completed.len() + signature.len()
        || quote[..66] != completed[..66]
        || quote[130..194] != completed[130..194]
        || quote[210..418] != completed[210..]
        || quote[418..] != signature[..]
    {
        return Err(Error::AuthorityMismatch("Spartan PQ Request and Payment"));
    }
    Ok(())
}

pub(super) fn verify_payment_with_engine(
    engine: &NativeEngine,
    parameters: &AuthenticatedParameters,
    pins: &Pins<'_>,
    request: &[u8],
    request_signature: &[u8],
    payment: &[u8],
    payment_signature: &[u8],
) -> Result<VerifiedIncomingPayment> {
    let quote = authenticate_request(engine, parameters, pins, request, request_signature)?;
    verify_detached(pins, request, Stage::Payment(payment), payment_signature)?;
    let verified = engine.verify_payment(payment, parameters)?;
    let completed = verified.request();
    bind_payment(
        pins,
        quote.request,
        &completed.body,
        &completed.signature,
        verified.payer(),
    )?;
    Ok(verified)
}

/// Verify the two detached co-signatures and all native Request and Payment
/// checks, including both accumulated claims. No credit status is needed.
/// The receiver still owns replay admission and durable credit selection.
///
/// # Errors
/// Rejects a malformed or unrelated peer original, missing co-signature,
/// credential substitution or failure of the native Spartan verifier.
pub fn verify_payment(
    parameters: &AuthenticatedParameters,
    pins: &Pins<'_>,
    request: &[u8],
    request_signature: &[u8],
    payment: &[u8],
    payment_signature: &[u8],
) -> Result<VerifiedIncomingPayment> {
    verify_payment_with_engine(
        &NativeEngine::default(),
        parameters,
        pins,
        request,
        request_signature,
        payment,
        payment_signature,
    )
}

/// Verify all three co-signatures and the complete Spartan Send and receiver
/// proofs under the same authenticated installation. A verified Burned result
/// is a distinct outcome and must never be treated as credited or refundable.
///
/// # Errors
/// Rejects any invalid Payment or Request, changed role, missing co-signature,
/// foreign credit or invalid receiver proof.
pub fn verify_exchange(
    parameters: &AuthenticatedParameters,
    pins: &Pins<'_>,
    request: &[u8],
    request_signature: &[u8],
    payment: &[u8],
    payment_signature: &[u8],
    status: &[u8],
    status_signature: &[u8],
) -> Result<VerifiedCreditStatus> {
    verify_detached(
        pins,
        request,
        Stage::CreditStatus(payment, status),
        status_signature,
    )?;
    let engine = NativeEngine::default();
    let verified = verify_payment_with_engine(
        &engine,
        parameters,
        pins,
        request,
        request_signature,
        payment,
        payment_signature,
    )?;
    engine.verify_credit_status_peer(status, request, &verified, parameters)
}

#[cfg(test)]
mod real_exchange;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kagemusha_spartan_native::native::Credential;
    use iroha_crypto::{Algorithm, KeyPair, Signature};
    use iroha_data_model::kagemusha::{
        KagemushaDevicePublicKeyV1, KagemushaWalletEvidenceKindV1, kagemusha_wallet_id_v1,
        kagemusha_wallet_provider_contract_v1,
    };

    const PARAMETER: [u8; 32] = [0x11; 32];
    const POLICY: [u8; 32] = [0x55; 32];
    const ISSUER_KEY: PublicKeyBytes = [0x77; ML_DSA_65_PUBLIC_KEY_BYTES];
    const RECEIVER_KEY: PublicKeyBytes = [0x33; ML_DSA_65_PUBLIC_KEY_BYTES];
    const PAYER_KEY: PublicKeyBytes = [0x55; ML_DSA_65_PUBLIC_KEY_BYTES];

    // Only for structural pin and specialization checks. A key-table commitment
    // and issuer authentication require the installed Spartan verifier.
    fn credential(seed: u8, asset: u8) -> CredentialBytes {
        let signing = p256::ecdsa::SigningKey::from_slice(&[seed; 32]).unwrap();
        let point = signing.verifying_key().to_sec1_point(false);
        let key = KagemushaDevicePublicKeyV1::from_sec1_bytes(point.as_bytes()).unwrap();
        let wallet = kagemusha_wallet_id_v1(&[1; 32], &[asset; 32], &key, &[seed; 32]);
        let kind = KagemushaWalletEvidenceKindV1::AndroidKeyMintTee;
        let mut out = [0; SPARTAN_CREDENTIAL_BYTES_V1];
        out[..2].copy_from_slice(&1_u16.to_le_bytes());
        out[2..34].fill(1);
        out[34..66].fill(asset);
        out[66..98].copy_from_slice(&wallet);
        out[98..130].fill(3);
        out[130..195].copy_from_slice(point.as_bytes());
        out[259..291].copy_from_slice(&kagemusha_wallet_provider_contract_v1());
        out[291] = kind.tag();
        out[292..324].fill(4);
        out[332..336].copy_from_slice(&kind.required_enrollment_facts().to_le_bytes());
        out.copy_within(292..348, 348);
        out[404..436].fill(5);
        out[448..480].fill(seed);
        out[500..532].fill(8);
        out[532..].fill(9);
        out
    }

    #[test]
    fn authorization_digest_matches_independent_hashlib_vector() {
        // Kotlin's public credential shape with fixed byte strings for both
        // keys. Only the digest is constructed, never an authorized pair.
        let mut original = [33; SPARTAN_CREDENTIAL_BYTES_V1];
        original[..2].copy_from_slice(&1_u16.to_le_bytes());
        original[2..34].fill(0x51);
        original[34..66].fill(0x52);
        original[66..98].fill(3);
        original[98..130].fill(4);
        original[130..195].copy_from_slice(
            &hex::decode(concat!(
                "046b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296",
                "4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5"
            ))
            .unwrap(),
        );
        let issuer = &ISSUER_KEY;
        let digest = |credential: &[u8]| {
            authorization_digest(&PARAMETER, &POLICY, issuer, credential, &RECEIVER_KEY)
        };
        assert_eq!(
            hex::encode(digest(&original).unwrap()),
            "c014fd328f3ee3926bc1897f01c1b4a44ef77b8939bf7e3b6db9aaa2700dbc4988fe9925c5047ca285b274256dc5f9eb"
        );
        assert!(digest(&original[1..]).is_err());
        for range in [0..2, 2..34, 34..66, 66..98, 98..130, 130..195, 532..596] {
            let mut altered = original;
            altered[range].fill(0);
            assert!(digest(&altered).is_err());
        }
        for bad in [&[0; 32][..], &[1; 31], &[1; 33]] {
            assert!(authorization_digest(bad, &POLICY, issuer, &original, &RECEIVER_KEY).is_err());
            assert!(
                authorization_digest(&PARAMETER, bad, issuer, &original, &RECEIVER_KEY).is_err()
            );
        }
        for bad in [
            &[0; ML_DSA_65_PUBLIC_KEY_BYTES][..],
            &issuer[1..],
            &[1; ML_DSA_65_PUBLIC_KEY_BYTES + 1],
        ] {
            assert!(
                authorization_digest(&PARAMETER, &POLICY, bad, &original, &RECEIVER_KEY).is_err()
            );
            assert!(authorization_digest(&PARAMETER, &POLICY, issuer, &original, bad).is_err());
        }
        assert!(authorization_digest(&PARAMETER, &POLICY, issuer, &original, issuer).is_err());
    }

    #[test]
    fn both_device_keys_require_the_current_issuer_and_exact_credential() {
        let issuer = KeyPair::try_from_seed(vec![18; 32], Algorithm::MlDsa).unwrap();
        let receiver = KeyPair::try_from_seed(vec![21; 32], Algorithm::MlDsa).unwrap();
        let payer = KeyPair::try_from_seed(vec![23; 32], Algorithm::MlDsa).unwrap();
        let issuer_key = issuer.public_key().to_bytes().1;
        let receiver_key = receiver.public_key().to_bytes().1;
        let payer_key = payer.public_key().to_bytes().1;
        let a = credential(7, 2);
        let b = credential(8, 2);
        let message = |original: &[u8], key: &[u8]| {
            authorization_digest(&PARAMETER, &POLICY, issuer_key, original, key).unwrap()
        };
        let receiver_digest = message(&a, receiver_key);
        let payer_digest = message(&b, payer_key);
        let auth_a = Signature::try_new(issuer.private_key(), &receiver_digest).unwrap();
        let auth_b = Signature::try_new(issuer.private_key(), &payer_digest).unwrap();
        let sa = auth_a.payload();
        let sb = auth_b.payload();
        let pins = Pins::new(
            &PARAMETER,
            &POLICY,
            issuer_key,
            &a,
            receiver_key,
            sa,
            &b,
            payer_key,
            sb,
        )
        .unwrap();
        assert_eq!(pins.receiver_credential(), a);
        assert_eq!(pins.payer_credential(), b);

        let sign = |key: &KeyPair, stage| {
            Signature::try_new(key.private_key(), &transcript(&pins, b"request", stage)).unwrap()
        };
        let pay = Stage::Payment(b"payment");
        let status = Stage::CreditStatus(b"payment", b"status");
        assert_reauthorization_rejects_prior_endorsements(
            &pins,
            &issuer,
            b"request",
            [
                (Stage::Request, sign(&receiver, Stage::Request).payload()),
                (pay, sign(&payer, pay).payload()),
                (status, sign(&receiver, status).payload()),
            ],
        );

        for (parameters, policy, authority) in [
            (&[0x12; 32], &POLICY, issuer_key),
            (&PARAMETER, &[0x56; 32], issuer_key),
            (&PARAMETER, &POLICY, &PAYER_KEY[..]),
            (&PARAMETER, &POLICY, receiver_key),
            (&PARAMETER, &POLICY, payer_key),
        ] {
            assert!(
                Pins::new(
                    parameters,
                    policy,
                    authority,
                    &a,
                    receiver_key,
                    sa,
                    &b,
                    payer_key,
                    sb
                )
                .is_err()
            );
        }
        let wrong_context =
            Signature::try_new_with_context(issuer.private_key(), b"wrong", &payer_digest).unwrap();
        let self_signed = Signature::try_new(receiver.private_key(), &receiver_digest).unwrap();
        let mut changed = sa.to_vec();
        changed[0] ^= 1;
        for (first, second) in [
            (sb, sa),
            (sa, sa),
            (sb, sb),
            (self_signed.payload(), sb),
            (sa, wrong_context.payload()),
            (&changed, sb),
            (&sa[1..], sb),
            (sa, &sb[1..]),
            (sa, &[0; ML_DSA_65_SIGNATURE_BYTES][..]),
        ] {
            assert!(
                Pins::new(
                    &PARAMETER,
                    &POLICY,
                    issuer_key,
                    &a,
                    receiver_key,
                    first,
                    &b,
                    payer_key,
                    second
                )
                .is_err()
            );
        }
        let mut renewed_a = a;
        renewed_a[595] ^= 1;
        let mut renewed_b = b;
        renewed_b[488] ^= 1;
        for (first, first_key, second, second_key) in [
            (&renewed_a, receiver_key, &b, payer_key),
            (&a, receiver_key, &renewed_b, payer_key),
            (&a, &RECEIVER_KEY[..], &b, payer_key),
            (&a, receiver_key, &b, &PAYER_KEY[..]),
        ] {
            assert!(
                Pins::new(
                    &PARAMETER, &POLICY, issuer_key, first, first_key, sa, second, second_key, sb
                )
                .is_err()
            );
        }
    }

    // Keep the same parameter, credential originals, device keys and messages.
    // Both replacement authorizations must verify before testing the old signatures.
    pub(super) fn assert_reauthorization_rejects_prior_endorsements(
        pins: &Pins<'_>,
        issuer: &KeyPair,
        request: &[u8],
        endorsements: [(Stage<'_>, &[u8]); 3],
    ) {
        for (stage, signature) in endorsements {
            verify_detached(pins, request, stage, signature).unwrap();
        }
        let mut changed = pins.policy_digest;
        changed[0] ^= 1;
        let rotated = KeyPair::try_from_seed(vec![91; 32], Algorithm::MlDsa).unwrap();
        for (authority, policy) in [(issuer, &changed), (&rotated, &pins.policy_digest)] {
            let key = authority.public_key().to_bytes().1;
            let authorize = |credential: &[u8], device: &[u8]| {
                let digest =
                    authorization_digest(pins.parameter_id, policy, key, credential, device)
                        .unwrap();
                Signature::try_new(authority.private_key(), &digest).unwrap()
            };
            let renewed = Pins::new(
                pins.parameter_id,
                policy,
                key,
                pins.receiver_credential,
                pins.receiver_key,
                authorize(pins.receiver_credential, pins.receiver_key).payload(),
                pins.payer_credential,
                pins.payer_key,
                authorize(pins.payer_credential, pins.payer_key).payload(),
            )
            .unwrap();
            for (stage, signature) in endorsements {
                assert!(matches!(
                    verify_detached(&renewed, request, stage, signature),
                    Err(Error::AuthorityMismatch("Spartan PQ co-signature"))
                ));
            }
        }
    }

    #[test]
    fn pin_shapes_and_separation() {
        let a = credential(7, 2);
        let b = credential(8, 2);
        let issuer = Issuer::new(&POLICY, &ISSUER_KEY).unwrap();
        let pins =
            Pins::parse_pair(&PARAMETER, &issuer, &a, &RECEIVER_KEY, &b, &PAYER_KEY).unwrap();
        assert_eq!(pins.receiver_credential(), a);
        assert_eq!(pins.payer_credential(), b);
        assert!(Pins::parse_pair(&[0; 32], &issuer, &a, &RECEIVER_KEY, &b, &PAYER_KEY).is_err());
        assert!(
            Pins::parse_pair(&PARAMETER, &issuer, &a[1..], &RECEIVER_KEY, &b, &PAYER_KEY).is_err()
        );
        assert!(
            Pins::parse_pair(&PARAMETER, &issuer, &a, &RECEIVER_KEY[1..], &b, &PAYER_KEY).is_err()
        );
        assert!(Pins::parse_pair(&PARAMETER, &issuer, &a, &RECEIVER_KEY, &a, &PAYER_KEY).is_err());
        assert!(
            Pins::parse_pair(&PARAMETER, &issuer, &a, &RECEIVER_KEY, &b, &RECEIVER_KEY).is_err()
        );
        assert!(
            Pins::parse_pair(
                &PARAMETER,
                &issuer,
                &a,
                &RECEIVER_KEY,
                &b,
                &[0; ML_DSA_65_PUBLIC_KEY_BYTES]
            )
            .is_err()
        );
        assert!(
            Pins::parse_pair(
                &PARAMETER,
                &issuer,
                &a,
                &RECEIVER_KEY,
                &credential(8, 4),
                &PAYER_KEY
            )
            .is_err()
        );
        let mut renewed = a;
        renewed[488] = 1;
        assert!(
            Pins::parse_pair(&PARAMETER, &issuer, &a, &RECEIVER_KEY, &renewed, &PAYER_KEY).is_err()
        );
    }

    #[test]
    fn completed_payment_preserves_the_exact_signed_quote_and_payer_original() {
        let a = credential(7, 2);
        let b = credential(8, 2);
        let issuer = Issuer::new(&POLICY, &ISSUER_KEY).unwrap();
        let pins =
            Pins::parse_pair(&PARAMETER, &issuer, &a, &RECEIVER_KEY, &b, &PAYER_KEY).unwrap();
        let mut payer = Credential {
            body: b[..532].try_into().unwrap(),
            signature: b[532..].try_into().unwrap(),
        };
        let mut open = [0; 482];
        open[..66].copy_from_slice(&a[..66]);
        open[130..194].copy_from_slice(&a[66..130]);
        open[210..].fill(10);
        let sig = open[418..].try_into().unwrap();
        let mut completed: [u8; 418] = open[..418].try_into().unwrap();
        completed[66..130].copy_from_slice(&b[66..130]);
        completed[194] = 42;
        bind_payment(&pins, &open, &completed, &sig, &payer).unwrap();
        for pos in [0, 65, 66, 129, 130, 193, 210, 417] {
            let mut changed = completed;
            changed[pos] ^= 1;
            assert!(bind_payment(&pins, &open, &changed, &sig, &payer).is_err());
        }
        open[418] ^= 1;
        assert!(bind_payment(&pins, &open, &completed, &sig, &payer).is_err());
        open[418] ^= 1;
        payer.signature[0] ^= 1;
        assert!(bind_payment(&pins, &open, &completed, &sig, &payer).is_err());
        payer.signature[0] ^= 1;
        payer.body[491] ^= 1;
        assert!(bind_payment(&pins, &open, &completed, &sig, &payer).is_err());
    }

    // Digest-only vectors. None of these dummy byte strings are passed to
    // an authority constructor or used as accepted Spartan originals.
    fn vector() -> Pins<'static> {
        Pins {
            parameter_id: &PARAMETER,
            policy_digest: POLICY,
            issuer_hash: sha384(&ISSUER_KEY),
            receiver_credential: &[0x22; SPARTAN_CREDENTIAL_BYTES_V1],
            receiver_key: &RECEIVER_KEY,
            payer_credential: &[0x44; SPARTAN_CREDENTIAL_BYTES_V1],
            payer_key: &PAYER_KEY,
        }
    }

    #[test]
    fn stage_digests_match_independent_hashlib_vectors() {
        for (stage, expected) in [
            (
                Stage::Request,
                "34ecb1e9fac4297db64f362aaf4fe9e7c83471249d7134338fe2a5413856041ebda32012a6560ab55b1e0a506b325142",
            ),
            (
                Stage::Payment(b"payment"),
                "04daf92020dd1a052c186f894ef1bb0d0d72f7231dadea04b0ccb65af5b5e23d680de4a37163cd5dfa63ab9f5c6b7d1e",
            ),
            (
                Stage::CreditStatus(b"payment", b"status"),
                "e641a714b78652b748e29f0d38ed467ce60d3f62e4a589b047268358d9fbf0c8e53f16467633ef2c55215bcc2371844c",
            ),
        ] {
            assert_eq!(
                hex::encode(transcript(&vector(), b"request", stage)),
                expected
            );
        }
    }

    #[test]
    fn detached_mldsa_requires_the_correct_role_stage_context_and_exact_originals() {
        let receiver = KeyPair::try_from_seed(vec![23; 32], Algorithm::MlDsa).unwrap();
        let payer = KeyPair::try_from_seed(vec![31; 32], Algorithm::MlDsa).unwrap();
        let pins = Pins {
            receiver_key: receiver.public_key().to_bytes().1.try_into().unwrap(),
            payer_key: payer.public_key().to_bytes().1.try_into().unwrap(),
            ..vector()
        };
        let request = b"request";
        let pay = Stage::Payment(b"payment");
        let status = Stage::CreditStatus(b"payment", b"status");
        for (stage, correct, wrong) in [
            (Stage::Request, &receiver, &payer),
            (pay, &payer, &receiver),
            (status, &receiver, &payer),
        ] {
            let msg = transcript(&pins, request, stage);
            let signed = Signature::try_new(correct.private_key(), &msg).unwrap();
            let sig = signed.payload();
            assert_eq!(sig.len(), ML_DSA_65_SIGNATURE_BYTES);
            verify_detached(&pins, request, stage, sig).unwrap();
            let incorrect = Signature::try_new(wrong.private_key(), &msg).unwrap();
            assert!(verify_detached(&pins, request, stage, incorrect.payload()).is_err());
            let context =
                Signature::try_new_with_context(correct.private_key(), b"wrong", &msg).unwrap();
            assert!(verify_detached(&pins, request, stage, context.payload()).is_err());
            assert!(verify_detached(&pins, b"changed", stage, sig).is_err());
            assert!(verify_detached(&pins, request, stage, &sig[1..]).is_err());
            let mut changed = sig.to_vec();
            changed[20] ^= 1;
            assert!(verify_detached(&pins, request, stage, &changed).is_err());
            let other = Pins {
                parameter_id: &[0x12; 32],
                ..pins
            };
            assert!(verify_detached(&other, request, stage, sig).is_err());
            let renewed = Pins {
                payer_credential: &[0x77; SPARTAN_CREDENTIAL_BYTES_V1],
                ..pins
            };
            assert_eq!(
                verify_detached(&renewed, request, stage, sig).is_ok(),
                matches!(stage, Stage::Request)
            );
            for foreign in [
                Stage::Payment(b"changed"),
                Stage::CreditStatus(b"changed", b"status"),
                Stage::CreditStatus(b"payment", b"changed"),
            ] {
                assert!(verify_detached(&pins, request, foreign, sig).is_err());
            }
            let foreign_stage = if matches!(stage, Stage::Request) {
                status
            } else {
                Stage::Request
            };
            assert!(verify_detached(&pins, request, foreign_stage, sig).is_err());
        }
    }

    #[test]
    fn malformed_signatures_and_oversized_originals_fail_before_verification() {
        let sig = &[1; ML_DSA_65_SIGNATURE_BYTES];
        assert!(matches!(
            verify_detached(&vector(), &[], Stage::Request, sig),
            Err(Error::ResourceLimit)
        ));
        assert!(matches!(
            verify_detached(
                &vector(),
                &vec![1; MAX_EXCHANGE_REPORT_REQUEST_BYTES + 1],
                Stage::Request,
                sig
            ),
            Err(Error::ResourceLimit)
        ));
        assert!(matches!(
            verify_detached(
                &vector(),
                b"r",
                Stage::Payment(&vec![1; MAX_EXCHANGE_REPORT_PAYMENT_BYTES + 1]),
                sig
            ),
            Err(Error::ResourceLimit)
        ));
        assert!(matches!(
            verify_detached(
                &vector(),
                b"r",
                Stage::CreditStatus(b"p", &vec![1; MAX_EXCHANGE_REPORT_CREDIT_STATUS_BYTES + 1]),
                sig
            ),
            Err(Error::ResourceLimit)
        ));
        for malformed in [
            &[0; ML_DSA_65_SIGNATURE_BYTES][..],
            &[1; ML_DSA_65_SIGNATURE_BYTES + 1],
            &[],
        ] {
            assert!(matches!(
                verify_detached(&vector(), b"r", Stage::Request, malformed),
                Err(Error::Malformed(_))
            ));
        }
    }
}
