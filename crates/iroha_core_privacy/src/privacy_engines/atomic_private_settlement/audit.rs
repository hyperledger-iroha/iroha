//! Auditor-only encryption for atomic private-settlement leg capsules.
//!
//! One canonical plaintext is padded and encrypted exactly once with a fresh
//! 256-bit data-encryption key (DEK). The DEK is then independently wrapped for
//! every auditor in the exact governed policy order. Capsule and wrap AAD bind
//! the complete public settlement context, while only auditor-held hybrid
//! secret keys can recover plaintext business data.

use chacha20poly1305::{
    XChaCha20Poly1305,
    aead::{Aead as _, KeyInit as _, Payload},
};
use iroha_crypto::HybridError;
use iroha_crypto::hybrid_encapsulate;
use iroha_crypto::{Hash, HybridKemCiphertext, HybridSecretKey, HybridSuite, hybrid_decapsulate};
use iroha_data_model::nexus::{
    ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1, PrivateSettlementWrappedDekV1,
};
use iroha_data_model::{
    account::AccountId,
    nexus::{
        PRIVATE_SETTLEMENT_WRAPPED_DEK_BYTES_V1, PrivateSettlementAuditAadV1,
        PrivateSettlementAuditCapsuleV1, PrivateSettlementAuditPolicyV1,
        PrivateSettlementCapsulePaddingV1, PrivateSettlementValidationError,
        private_settlement_audit_plaintext_commitment_v1 as data_model_plaintext_commitment_v1,
    },
};
use rand::rand_core::TryCryptoRng;
use thiserror::Error;
use zeroize::Zeroizing;

const AUDIT_CAPSULE_AAD_DOMAIN_V1: &[u8] = b"iroha:private-settlement:audit-capsule-aad:v1\0";
const AUDIT_DEK_WRAP_AAD_DOMAIN_V1: &[u8] = b"iroha:private-settlement:audit-dek-wrap-aad:v1\0";
const AUDIT_PLAINTEXT_MAGIC_V1: [u8; 4] = *b"APC1";
const AUDIT_PLAINTEXT_HEADER_BYTES_V1: usize = 8;
const AUDIT_DEK_BYTES_V1: usize = 32;
const AUDIT_AEAD_TAG_BYTES_V1: usize = 16;
const HYBRID_SUITE_V1: HybridSuite = HybridSuite::X25519MlKem768ChaCha20Poly1305;

/// Every capsule padding class, in ascending frame size.
///
/// [`private_settlement_capsule_padding_index_v1`] fails to compile when a class is added
/// without a place here; the constant assertion below fixes the order at compile time.
const CAPSULE_PADDING_CLASSES_V1: [PrivateSettlementCapsulePaddingV1; 4] = [
    PrivateSettlementCapsulePaddingV1::KiB4,
    PrivateSettlementCapsulePaddingV1::KiB16,
    PrivateSettlementCapsulePaddingV1::KiB64,
    PrivateSettlementCapsulePaddingV1::KiB256,
];

/// Position of `padding` in [`CAPSULE_PADDING_CLASSES_V1`]; exhaustive by construction.
const fn private_settlement_capsule_padding_index_v1(
    padding: PrivateSettlementCapsulePaddingV1,
) -> usize {
    match padding {
        PrivateSettlementCapsulePaddingV1::KiB4 => 0,
        PrivateSettlementCapsulePaddingV1::KiB16 => 1,
        PrivateSettlementCapsulePaddingV1::KiB64 => 2,
        PrivateSettlementCapsulePaddingV1::KiB256 => 3,
    }
}

// Each class is listed once, at its own position, in strictly ascending frame width, and
// every frame is wider than its header.
const _: () = {
    let mut index = 0;
    while index < CAPSULE_PADDING_CLASSES_V1.len() {
        let padding = CAPSULE_PADDING_CLASSES_V1[index];
        assert!(private_settlement_capsule_padding_index_v1(padding) == index);
        assert!(padding.plaintext_bytes() > AUDIT_PLAINTEXT_HEADER_BYTES_V1);
        if index > 0 {
            assert!(
                CAPSULE_PADDING_CLASSES_V1[index - 1].plaintext_bytes() < padding.plaintext_bytes()
            );
        }
        index += 1;
    }
};

/// Greatest canonical plaintext, in bytes, that one capsule frame of `padding` holds.
///
/// The frame is the `APC1` magic, a little-endian `u32` plaintext length, the canonical
/// plaintext and a zero tail, so the capacity is the class width minus the 8-byte header:
/// 4,088, 16,376, 65,528 and 262,136 bytes. The sealer, the opener and
/// [`smallest_capsule_padding_v1`] all use this one calculation.
#[must_use]
pub const fn private_settlement_capsule_plaintext_capacity_v1(
    padding: PrivateSettlementCapsulePaddingV1,
) -> usize {
    padding.plaintext_bytes() - AUDIT_PLAINTEXT_HEADER_BYTES_V1
}

/// Whether a canonical plaintext of `plaintext_bytes` fits one capsule frame of `padding`.
///
/// An empty plaintext fits no class: sealing refuses it and opening rejects a frame that
/// declares it.
#[must_use]
pub const fn private_settlement_capsule_plaintext_fits_v1(
    padding: PrivateSettlementCapsulePaddingV1,
    plaintext_bytes: usize,
) -> bool {
    plaintext_bytes != 0
        && plaintext_bytes <= private_settlement_capsule_plaintext_capacity_v1(padding)
}

/// Smallest padding class whose frame holds a canonical plaintext of `plaintext_bytes`.
///
/// This is an operator and governance diagnostic: it reports a mathematical fit only. It
/// does not consult the network's permitted-class mask or the complete-capsule byte ceiling,
/// which governance tools check separately, and settlement never chooses a class with it:
/// each leg seals in the class its governed audit policy fixes. `None` means no class holds
/// the plaintext (it is empty, or larger than the 256 KiB class holds).
#[must_use]
pub fn smallest_capsule_padding_v1(
    plaintext_bytes: usize,
) -> Option<PrivateSettlementCapsulePaddingV1> {
    CAPSULE_PADDING_CLASSES_V1
        .into_iter()
        .find(|padding| private_settlement_capsule_plaintext_fits_v1(*padding, plaintext_bytes))
}

/// Failure sealing or opening one auditor-only private-settlement capsule.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum PrivateSettlementAuditCryptoErrorV1 {
    /// The governed policy or public capsule wire is invalid.
    #[error("private-settlement audit policy or capsule is invalid: {0}")]
    InvalidWire(PrivateSettlementValidationError),
    /// Canonical Norito encoding failed or a platform length did not fit the wire.
    #[error("private-settlement audit canonical encoding failed")]
    CanonicalEncoding,
    /// The canonical plaintext is empty or does not fit the padding class its audit policy fixes.
    #[error("private-settlement audit plaintext does not fit its policy's padding class")]
    InvalidPlaintextSize,
    /// The supplied AAD commitment does not authenticate the canonical plaintext.
    #[error("private-settlement audit plaintext commitment mismatch")]
    PlaintextCommitmentMismatch,
    /// The injected or operating-system cryptographic RNG failed or returned inert material.
    #[error("private-settlement audit randomness is unavailable")]
    RandomnessUnavailable,
    /// Hybrid encapsulation, decapsulation, or authenticated encryption failed.
    #[error("private-settlement audit cryptographic operation failed")]
    CryptographicFailure,
    /// The selected auditor is not present in the governed policy.
    #[error("private-settlement audit recipient is not governed by this policy")]
    UnknownAuditor,
    /// The supplied hybrid secret key is not the selected auditor's governed key.
    #[error("private-settlement audit recipient key does not match the governed policy")]
    RecipientKeyMismatch,
    /// Authenticated plaintext did not contain the sole canonical padded frame.
    #[error("private-settlement audit plaintext frame is invalid")]
    InvalidPlaintextFrame,
}

impl From<PrivateSettlementValidationError> for PrivateSettlementAuditCryptoErrorV1 {
    fn from(error: PrivateSettlementValidationError) -> Self {
        Self::InvalidWire(error)
    }
}

/// Compute the commitment placed in [`PrivateSettlementAuditAadV1::plaintext_commitment`].
///
/// `canonical_plaintext` must be the exact canonical Norito bytes of the private
/// leg payload. The same bytes are returned by a successful capsule open.
///
/// # Errors
///
/// Returns [`PrivateSettlementAuditCryptoErrorV1::CanonicalEncoding`] only on
/// platforms whose slice length cannot be represented as `u64`.
pub fn private_settlement_audit_plaintext_commitment_v1(
    canonical_plaintext: &[u8],
) -> Result<Hash, PrivateSettlementAuditCryptoErrorV1> {
    data_model_plaintext_commitment_v1(canonical_plaintext)
        .map_err(|_| PrivateSettlementAuditCryptoErrorV1::CanonicalEncoding)
}

/// Seal one canonical private leg plaintext using injected cryptographic entropy.
///
/// The plaintext is encrypted once, in the padding class that the audit policy revision
/// fixes (`capsule_padding`); the caller does not choose a class. Each governed auditor
/// receives an independently authenticated hybrid-KEM wrapping of the same random DEK.
///
/// # Errors
///
/// Returns a typed failure for invalid policy/AAD, a plaintext that is empty or does not
/// fit the policy's class, a commitment mismatch, unavailable entropy, or a cryptographic
/// failure.
pub fn seal_private_settlement_audit_capsule_v1_with_rng<R: TryCryptoRng>(
    canonical_plaintext: &[u8],
    aad: PrivateSettlementAuditAadV1,
    policy: &PrivateSettlementAuditPolicyV1,
    rng: &mut R,
) -> Result<PrivateSettlementAuditCapsuleV1, PrivateSettlementAuditCryptoErrorV1> {
    policy.validate()?;
    validate_aad_against_policy(&aad, policy)?;
    let padding = policy.body.capsule_padding;
    if !private_settlement_capsule_plaintext_fits_v1(padding, canonical_plaintext.len()) {
        return Err(PrivateSettlementAuditCryptoErrorV1::InvalidPlaintextSize);
    }
    if private_settlement_audit_plaintext_commitment_v1(canonical_plaintext)?
        != aad.plaintext_commitment
    {
        return Err(PrivateSettlementAuditCryptoErrorV1::PlaintextCommitmentMismatch);
    }

    let capsule_aad = capsule_aad_bytes(&aad)?;
    // The inactive tail after the declared plaintext stays zero: the frame is
    // canonical, and opening rejects any nonzero inactive byte.
    let mut padded_plaintext = Zeroizing::new(vec![0_u8; padding.plaintext_bytes()]);
    padded_plaintext[..AUDIT_PLAINTEXT_MAGIC_V1.len()].copy_from_slice(&AUDIT_PLAINTEXT_MAGIC_V1);
    let plaintext_length = u32::try_from(canonical_plaintext.len())
        .map_err(|_| PrivateSettlementAuditCryptoErrorV1::CanonicalEncoding)?;
    padded_plaintext[4..AUDIT_PLAINTEXT_HEADER_BYTES_V1]
        .copy_from_slice(&plaintext_length.to_le_bytes());
    padded_plaintext[AUDIT_PLAINTEXT_HEADER_BYTES_V1
        ..AUDIT_PLAINTEXT_HEADER_BYTES_V1 + canonical_plaintext.len()]
        .copy_from_slice(canonical_plaintext);

    let mut dek = Zeroizing::new([0_u8; AUDIT_DEK_BYTES_V1]);
    fill_nonzero_random(rng, dek.as_mut())?;
    let mut nonce = [0_u8; 24];
    fill_nonzero_random(rng, &mut nonce)?;
    let ciphertext = aead_encrypt(&dek, &nonce, padded_plaintext.as_slice(), &capsule_aad)?;
    if ciphertext.len() != padding.ciphertext_bytes() {
        return Err(PrivateSettlementAuditCryptoErrorV1::CryptographicFailure);
    }

    let mut wrapped_deks = Vec::with_capacity(policy.body.auditors.len());
    for auditor in &policy.body.auditors {
        let recipient = auditor.encryption_key.to_hybrid()?;
        let (kem, derived) = hybrid_encapsulate(HYBRID_SUITE_V1, &recipient, rng)
            .map_err(|error| map_hybrid_seal_error(&error))?;
        let mut wrap_nonce = [0_u8; 24];
        fill_nonzero_random(rng, &mut wrap_nonce)?;
        let wrap_aad = dek_wrap_aad_bytes(&aad, auditor.auditor_id.clone(), &recipient, &kem)?;
        let wrap_key = Zeroizing::new(derived.encryption_key());
        let wrapped_dek = aead_encrypt(&wrap_key, &wrap_nonce, dek.as_slice(), &wrap_aad)?;
        if wrapped_dek.len() != PRIVATE_SETTLEMENT_WRAPPED_DEK_BYTES_V1 {
            return Err(PrivateSettlementAuditCryptoErrorV1::CryptographicFailure);
        }
        wrapped_deks.push(PrivateSettlementWrappedDekV1 {
            auditor_id: auditor.auditor_id.clone(),
            ephemeral_x25519: *kem.ephemeral_public(),
            ml_kem_ciphertext: kem.kyber_ciphertext().to_vec(),
            nonce: wrap_nonce,
            wrapped_dek,
        });
    }

    let capsule = PrivateSettlementAuditCapsuleV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        aad,
        padding,
        nonce,
        ciphertext,
        wrapped_deks,
    };
    capsule.validate_against(policy)?;
    Ok(capsule)
}

/// Open one auditor-only private-settlement capsule.
///
/// The returned buffer zeroizes its allocation on drop. It contains exactly the
/// canonical bytes supplied to the sealing function, without the private frame
/// header or zero padding.
///
/// # Errors
///
/// Returns a typed failure for invalid policy/wire, an unknown auditor, a key
/// mismatch, failed KEM/AEAD authentication, or a malformed plaintext frame.
pub fn open_private_settlement_audit_capsule_v1(
    capsule: &PrivateSettlementAuditCapsuleV1,
    policy: &PrivateSettlementAuditPolicyV1,
    auditor_id: &AccountId,
    recipient_secret: &HybridSecretKey,
) -> Result<Zeroizing<Vec<u8>>, PrivateSettlementAuditCryptoErrorV1> {
    let dek = unwrap_capsule_dek(capsule, policy, auditor_id, recipient_secret)?;
    let capsule_aad = capsule_aad_bytes(&capsule.aad)?;
    let padded_plaintext = Zeroizing::new(aead_decrypt(
        &dek,
        &capsule.nonce,
        capsule.ciphertext.as_slice(),
        &capsule_aad,
    )?);
    decode_padded_plaintext(&padded_plaintext, capsule)
}

/// Authenticate and unwrap the governed auditor's copy of the capsule DEK.
fn unwrap_capsule_dek(
    capsule: &PrivateSettlementAuditCapsuleV1,
    policy: &PrivateSettlementAuditPolicyV1,
    auditor_id: &AccountId,
    recipient_secret: &HybridSecretKey,
) -> Result<Zeroizing<[u8; AUDIT_DEK_BYTES_V1]>, PrivateSettlementAuditCryptoErrorV1> {
    policy.validate()?;
    capsule.validate_against(policy)?;
    let auditor_index = policy
        .body
        .auditors
        .binary_search_by(|auditor| auditor.auditor_id.cmp(auditor_id))
        .map_err(|_| PrivateSettlementAuditCryptoErrorV1::UnknownAuditor)?;
    let auditor = policy
        .body
        .auditors
        .get(auditor_index)
        .ok_or(PrivateSettlementAuditCryptoErrorV1::UnknownAuditor)?;
    let wrapped = capsule
        .wrapped_deks
        .get(auditor_index)
        .ok_or(PrivateSettlementAuditCryptoErrorV1::UnknownAuditor)?;
    let expected_recipient = auditor.encryption_key.to_hybrid()?;
    if !hybrid_public_keys_equal(recipient_secret.public(), &expected_recipient) {
        return Err(PrivateSettlementAuditCryptoErrorV1::RecipientKeyMismatch);
    }
    let kem = HybridKemCiphertext::from_parts(
        wrapped.ephemeral_x25519,
        wrapped.ml_kem_ciphertext.as_slice(),
    )
    .map_err(|_| PrivateSettlementAuditCryptoErrorV1::CryptographicFailure)?;
    let derived = hybrid_decapsulate(HYBRID_SUITE_V1, &kem, recipient_secret)
        .map_err(|_| PrivateSettlementAuditCryptoErrorV1::CryptographicFailure)?;
    let wrap_aad = dek_wrap_aad_bytes(
        &capsule.aad,
        auditor.auditor_id.clone(),
        &expected_recipient,
        &kem,
    )?;
    let wrap_key = Zeroizing::new(derived.encryption_key());
    let opened_dek = Zeroizing::new(aead_decrypt(
        &wrap_key,
        &wrapped.nonce,
        wrapped.wrapped_dek.as_slice(),
        &wrap_aad,
    )?);
    if opened_dek.len() != AUDIT_DEK_BYTES_V1 || opened_dek.iter().all(|byte| *byte == 0) {
        return Err(PrivateSettlementAuditCryptoErrorV1::CryptographicFailure);
    }
    let mut dek = Zeroizing::new([0_u8; AUDIT_DEK_BYTES_V1]);
    dek.copy_from_slice(opened_dek.as_slice());
    Ok(dek)
}

fn validate_aad_against_policy(
    aad: &PrivateSettlementAuditAadV1,
    policy: &PrivateSettlementAuditPolicyV1,
) -> Result<(), PrivateSettlementAuditCryptoErrorV1> {
    if aad.route.dataspace_id != policy.body.dataspace_id
        || aad.audit_policy_digest != policy.policy_digest
        || aad.audit_key_epoch != policy.body.key_epoch
        || aad.network_id.as_bytes().iter().all(|byte| *byte == 0)
        || aad.bundle_id.as_ref().iter().all(|byte| *byte == 0)
        || aad
            .route
            .lane_incarnation
            .as_ref()
            .iter()
            .all(|byte| *byte == 0)
        || aad.authority_digest.as_ref().iter().all(|byte| *byte == 0)
        || aad.authority_context_height == 0
        || aad
            .plaintext_commitment
            .as_ref()
            .iter()
            .all(|byte| *byte == 0)
    {
        return Err(PrivateSettlementValidationError::AuditCapsuleBindingMismatch.into());
    }
    Ok(())
}

fn fill_nonzero_random<R: TryCryptoRng + ?Sized>(
    rng: &mut R,
    destination: &mut [u8],
) -> Result<(), PrivateSettlementAuditCryptoErrorV1> {
    rng.try_fill_bytes(destination)
        .map_err(|_| PrivateSettlementAuditCryptoErrorV1::RandomnessUnavailable)?;
    if !destination.is_empty() && destination.iter().all(|byte| *byte == 0) {
        return Err(PrivateSettlementAuditCryptoErrorV1::RandomnessUnavailable);
    }
    Ok(())
}

fn capsule_aad_bytes(
    aad: &PrivateSettlementAuditAadV1,
) -> Result<Vec<u8>, PrivateSettlementAuditCryptoErrorV1> {
    let encoded = norito::encode_canonical(aad)
        .map_err(|_| PrivateSettlementAuditCryptoErrorV1::CanonicalEncoding)?;
    frame_public_aad(AUDIT_CAPSULE_AAD_DOMAIN_V1, &encoded)
}

fn dek_wrap_aad_bytes(
    capsule_aad: &PrivateSettlementAuditAadV1,
    auditor_id: AccountId,
    recipient: &iroha_crypto::HybridPublicKey,
    kem: &HybridKemCiphertext,
) -> Result<Vec<u8>, PrivateSettlementAuditCryptoErrorV1> {
    let encoded = norito::encode_canonical(&(
        *capsule_aad,
        auditor_id,
        capsule_aad.audit_key_epoch,
        recipient.x25519_bytes(),
        recipient.kyber_bytes().to_vec(),
        *kem.ephemeral_public(),
        kem.kyber_ciphertext().to_vec(),
    ))
    .map_err(|_| PrivateSettlementAuditCryptoErrorV1::CanonicalEncoding)?;
    frame_public_aad(AUDIT_DEK_WRAP_AAD_DOMAIN_V1, &encoded)
}

fn frame_public_aad(
    domain: &[u8],
    encoded: &[u8],
) -> Result<Vec<u8>, PrivateSettlementAuditCryptoErrorV1> {
    let encoded_len = u64::try_from(encoded.len())
        .map_err(|_| PrivateSettlementAuditCryptoErrorV1::CanonicalEncoding)?;
    let mut framed = Vec::with_capacity(domain.len() + 8 + encoded.len());
    framed.extend_from_slice(domain);
    framed.extend_from_slice(&encoded_len.to_le_bytes());
    framed.extend_from_slice(encoded);
    Ok(framed)
}

fn aead_encrypt(
    key: &[u8; AUDIT_DEK_BYTES_V1],
    nonce: &[u8; 24],
    plaintext: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>, PrivateSettlementAuditCryptoErrorV1> {
    let cipher = XChaCha20Poly1305::new_from_slice(key)
        .map_err(|_| PrivateSettlementAuditCryptoErrorV1::CryptographicFailure)?;
    let nonce: &chacha20poly1305::XNonce = nonce
        .as_slice()
        .try_into()
        .map_err(|_| PrivateSettlementAuditCryptoErrorV1::CryptographicFailure)?;
    cipher
        .encrypt(
            nonce,
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| PrivateSettlementAuditCryptoErrorV1::CryptographicFailure)
}

fn aead_decrypt(
    key: &[u8; AUDIT_DEK_BYTES_V1],
    nonce: &[u8; 24],
    ciphertext: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>, PrivateSettlementAuditCryptoErrorV1> {
    let cipher = XChaCha20Poly1305::new_from_slice(key)
        .map_err(|_| PrivateSettlementAuditCryptoErrorV1::CryptographicFailure)?;
    let nonce: &chacha20poly1305::XNonce = nonce
        .as_slice()
        .try_into()
        .map_err(|_| PrivateSettlementAuditCryptoErrorV1::CryptographicFailure)?;
    cipher
        .decrypt(
            nonce,
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        .map_err(|_| PrivateSettlementAuditCryptoErrorV1::CryptographicFailure)
}

fn map_hybrid_seal_error(error: &HybridError) -> PrivateSettlementAuditCryptoErrorV1 {
    match error {
        HybridError::RandomBytes { .. } => {
            PrivateSettlementAuditCryptoErrorV1::RandomnessUnavailable
        }
        _ => PrivateSettlementAuditCryptoErrorV1::CryptographicFailure,
    }
}

fn hybrid_public_keys_equal(
    left: &iroha_crypto::HybridPublicKey,
    right: &iroha_crypto::HybridPublicKey,
) -> bool {
    left.x25519_bytes() == right.x25519_bytes() && left.kyber_bytes() == right.kyber_bytes()
}

fn decode_padded_plaintext(
    padded_plaintext: &[u8],
    capsule: &PrivateSettlementAuditCapsuleV1,
) -> Result<Zeroizing<Vec<u8>>, PrivateSettlementAuditCryptoErrorV1> {
    if padded_plaintext.len() != capsule.padding.plaintext_bytes()
        || padded_plaintext.get(..4) != Some(AUDIT_PLAINTEXT_MAGIC_V1.as_slice())
    {
        return Err(PrivateSettlementAuditCryptoErrorV1::InvalidPlaintextFrame);
    }
    let length_bytes: [u8; 4] = padded_plaintext
        .get(4..AUDIT_PLAINTEXT_HEADER_BYTES_V1)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or(PrivateSettlementAuditCryptoErrorV1::InvalidPlaintextFrame)?;
    let plaintext_length = usize::try_from(u32::from_le_bytes(length_bytes))
        .map_err(|_| PrivateSettlementAuditCryptoErrorV1::InvalidPlaintextFrame)?;
    if !private_settlement_capsule_plaintext_fits_v1(capsule.padding, plaintext_length) {
        return Err(PrivateSettlementAuditCryptoErrorV1::InvalidPlaintextFrame);
    }
    let plaintext_end = AUDIT_PLAINTEXT_HEADER_BYTES_V1
        .checked_add(plaintext_length)
        .ok_or(PrivateSettlementAuditCryptoErrorV1::InvalidPlaintextFrame)?;
    let plaintext = padded_plaintext
        .get(AUDIT_PLAINTEXT_HEADER_BYTES_V1..plaintext_end)
        .ok_or(PrivateSettlementAuditCryptoErrorV1::InvalidPlaintextFrame)?;
    // Only the all-zero inactive tail is canonical, so no frame byte outside
    // the declared plaintext can carry data.
    if padded_plaintext
        .get(plaintext_end..)
        .is_none_or(|inactive| inactive.iter().any(|byte| *byte != 0))
    {
        return Err(PrivateSettlementAuditCryptoErrorV1::InvalidPlaintextFrame);
    }
    if private_settlement_audit_plaintext_commitment_v1(plaintext)?
        != capsule.aad.plaintext_commitment
    {
        return Err(PrivateSettlementAuditCryptoErrorV1::PlaintextCommitmentMismatch);
    }
    Ok(Zeroizing::new(plaintext.to_vec()))
}

const _: () = assert!(
    PRIVATE_SETTLEMENT_WRAPPED_DEK_BYTES_V1 == AUDIT_DEK_BYTES_V1 + AUDIT_AEAD_TAG_BYTES_V1
);

#[cfg(test)]
mod tests {
    use super::super::test_fixtures::{
        aps_sidecar_material_fixture_v1 as sidecar_fixture, authorize_output_view_keys,
        authorize_payer_inputs,
    };
    use super::*;
    use iroha_crypto::{
        Algorithm, HybridKeyPair, KeyPair, ML_DSA_65_PUBLIC_KEY_BYTES, ML_DSA_65_SIGNATURE_BYTES,
    };
    use iroha_data_model::nexus::private_settlement_capsule_canonical_upper_bound_v1;
    use iroha_data_model::nexus::{
        PrivateSettlementAuditPayerSignatureV1, PrivateSettlementAuditPolicyBodyV1,
        PrivateSettlementAuditorV1, PrivateSettlementHybridPublicKeyV1,
    };
    use rand::rand_core::{TryCryptoRng, TryRng};

    struct Fixture {
        policy: PrivateSettlementAuditPolicyV1,
        recipients: Vec<(AccountId, HybridKeyPair)>,
        aad: PrivateSettlementAuditAadV1,
        plaintext: Vec<u8>,
    }

    fn hash(seed: u8) -> Hash {
        Hash::new([seed])
    }

    /// The capsule fixture under a policy fixing the `KiB16` class.
    fn fixture() -> Fixture {
        fixture_with_padding(PrivateSettlementCapsulePaddingV1::KiB16)
    }

    /// The capsule fixture under a policy fixing `capsule_padding`; the AAD names that policy.
    fn fixture_with_padding(capsule_padding: PrivateSettlementCapsulePaddingV1) -> Fixture {
        let typed_plaintext = sidecar_fixture().plaintext;
        let mut rows = Vec::new();
        for index in 0_u8..2 {
            let signing = KeyPair::from_seed(vec![0x51 + index; 32], Algorithm::Ed25519);
            let auditor_id = AccountId::new(signing.public_key().clone());
            let mut key_rng = iroha_crypto::rng_from_seed_slice(&[0x71 + index]);
            let encryption = HybridKeyPair::generate(&mut key_rng).expect("hybrid auditor key");
            let auditor = PrivateSettlementAuditorV1 {
                auditor_id: auditor_id.clone(),
                signing_key: signing.public_key().clone(),
                encryption_key: PrivateSettlementHybridPublicKeyV1::from_hybrid(
                    encryption.public(),
                ),
            };
            rows.push((auditor, encryption));
        }
        rows.sort_by(|left, right| left.0.auditor_id.cmp(&right.0.auditor_id));
        let recipients = rows
            .iter()
            .map(|(auditor, key)| (auditor.auditor_id.clone(), key.clone()))
            .collect();
        let policy = PrivateSettlementAuditPolicyV1::new(PrivateSettlementAuditPolicyBodyV1 {
            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
            dataspace_id: typed_plaintext.route.dataspace_id,
            policy_id: hash(3),
            revision: 2,
            key_epoch: 9,
            activation_height: 10,
            retirement_height: Some(1_000),
            min_approvals: 1,
            capsule_padding,
            auditors: rows.into_iter().map(|(auditor, _)| auditor).collect(),
        })
        .expect("valid auditor policy");
        let plaintext = norito::encode_canonical(&typed_plaintext).expect("canonical private leg");
        let plaintext_commitment =
            private_settlement_audit_plaintext_commitment_v1(&plaintext).expect("commitment");
        let aad = PrivateSettlementAuditAadV1 {
            network_id: typed_plaintext.network_id,
            bundle_id: typed_plaintext.bundle_id,
            leg_ordinal: typed_plaintext.leg_ordinal,
            route: typed_plaintext.route,
            authority_digest: hash(0xA4),
            authority_context_height: 10,
            audit_policy_digest: policy.policy_digest,
            audit_key_epoch: policy.body.key_epoch,
            plaintext_commitment,
        };
        Fixture {
            policy,
            recipients,
            aad,
            plaintext,
        }
    }

    #[test]
    fn one_ciphertext_roundtrips_for_every_governed_auditor() {
        let fixture = fixture();
        let mut rng = iroha_crypto::rng_from_seed_slice(b"private settlement audit capsule");
        let capsule = seal_private_settlement_audit_capsule_v1_with_rng(
            &fixture.plaintext,
            fixture.aad,
            &fixture.policy,
            &mut rng,
        )
        .expect("capsule seals");
        assert_eq!(
            capsule.ciphertext.len(),
            PrivateSettlementCapsulePaddingV1::KiB16.ciphertext_bytes()
        );
        assert_eq!(capsule.wrapped_deks.len(), fixture.recipients.len());
        assert!(
            u64::try_from(
                norito::encode_canonical(&capsule)
                    .expect("capsule encodes")
                    .len()
            )
            .expect("capsule length fits u64")
                <= private_settlement_capsule_canonical_upper_bound_v1(
                    u64::try_from(PrivateSettlementCapsulePaddingV1::KiB16.plaintext_bytes())
                        .expect("padding fits u64"),
                    u64::try_from(fixture.recipients.len()).expect("auditor count fits u64"),
                )
        );
        capsule
            .validate_against(&fixture.policy)
            .expect("wire remains valid");
        for (auditor_id, recipient) in &fixture.recipients {
            let opened = open_private_settlement_audit_capsule_v1(
                &capsule,
                &fixture.policy,
                auditor_id,
                recipient.secret(),
            )
            .expect("governed auditor opens capsule");
            assert!(opened.as_slice() == fixture.plaintext.as_slice());
        }
    }

    #[test]
    fn wrong_recipient_key_is_rejected_before_decryption() {
        let fixture = fixture();
        let mut rng = iroha_crypto::rng_from_seed_slice(b"private settlement wrong key capsule");
        let capsule = seal_private_settlement_audit_capsule_v1_with_rng(
            &fixture.plaintext,
            fixture.aad,
            &fixture.policy,
            &mut rng,
        )
        .expect("capsule seals");
        let mut wrong_rng = iroha_crypto::rng_from_seed_slice(b"unrelated recipient key");
        let wrong = HybridKeyPair::generate(&mut wrong_rng).expect("wrong key");
        let error = open_private_settlement_audit_capsule_v1(
            &capsule,
            &fixture.policy,
            &fixture.recipients[0].0,
            wrong.secret(),
        )
        .expect_err("wrong key must fail");
        assert_eq!(
            error,
            PrivateSettlementAuditCryptoErrorV1::RecipientKeyMismatch
        );
    }

    #[test]
    fn aad_and_ciphertext_tampering_are_rejected() {
        let fixture = fixture();
        let mut rng = iroha_crypto::rng_from_seed_slice(b"private settlement tamper capsule");
        let capsule = seal_private_settlement_audit_capsule_v1_with_rng(
            &fixture.plaintext,
            fixture.aad,
            &fixture.policy,
            &mut rng,
        )
        .expect("capsule seals");
        let (auditor_id, recipient) = &fixture.recipients[0];

        let mut aad_tampered = capsule.clone();
        aad_tampered.aad.bundle_id = hash(0xA1);
        assert!(
            open_private_settlement_audit_capsule_v1(
                &aad_tampered,
                &fixture.policy,
                auditor_id,
                recipient.secret(),
            )
            .is_err()
        );

        let mut authority_tampered = capsule.clone();
        authority_tampered.aad.authority_digest = hash(0xA2);
        assert!(
            open_private_settlement_audit_capsule_v1(
                &authority_tampered,
                &fixture.policy,
                auditor_id,
                recipient.secret(),
            )
            .is_err()
        );

        let mut context_tampered = capsule.clone();
        context_tampered.aad.authority_context_height += 1;
        assert!(
            open_private_settlement_audit_capsule_v1(
                &context_tampered,
                &fixture.policy,
                auditor_id,
                recipient.secret(),
            )
            .is_err()
        );

        let mut ciphertext_tampered = capsule.clone();
        ciphertext_tampered.ciphertext[0] ^= 1;
        assert!(
            open_private_settlement_audit_capsule_v1(
                &ciphertext_tampered,
                &fixture.policy,
                auditor_id,
                recipient.secret(),
            )
            .is_err()
        );

        let mut wrap_tampered = capsule;
        wrap_tampered.wrapped_deks[0].wrapped_dek[0] ^= 1;
        assert!(
            open_private_settlement_audit_capsule_v1(
                &wrap_tampered,
                &fixture.policy,
                auditor_id,
                recipient.secret(),
            )
            .is_err()
        );
    }

    #[test]
    fn padding_classes_enforce_exact_plaintext_bounds() {
        for (index, padding) in [
            PrivateSettlementCapsulePaddingV1::KiB4,
            PrivateSettlementCapsulePaddingV1::KiB16,
            PrivateSettlementCapsulePaddingV1::KiB64,
            PrivateSettlementCapsulePaddingV1::KiB256,
        ]
        .into_iter()
        .enumerate()
        {
            let fixture = fixture_with_padding(padding);
            let maximum = private_settlement_capsule_plaintext_capacity_v1(padding);
            let mut rng = iroha_crypto::rng_from_seed_slice(&[
                0x91 + u8::try_from(index).expect("audit fixture index")
            ]);
            let typed_result = seal_private_settlement_audit_capsule_v1_with_rng(
                &fixture.plaintext,
                fixture.aad,
                &fixture.policy,
                &mut rng,
            );
            if fixture.plaintext.len() <= maximum {
                let capsule = typed_result.expect("fitting typed plaintext seals");
                assert_eq!(capsule.ciphertext.len(), padding.ciphertext_bytes());
            } else {
                assert_eq!(
                    typed_result.expect_err("undersized padding class must fail"),
                    PrivateSettlementAuditCryptoErrorV1::InvalidPlaintextSize
                );
            }

            let too_large = vec![0xA5; maximum + 1];
            let error = seal_private_settlement_audit_capsule_v1_with_rng(
                &too_large,
                fixture.aad,
                &fixture.policy,
                &mut rng,
            )
            .expect_err("oversized plaintext must fail");
            assert_eq!(
                error,
                PrivateSettlementAuditCryptoErrorV1::InvalidPlaintextSize
            );
            let display = error.to_string();
            assert!(!display.contains(&(maximum + 1).to_string()));
            assert!(!display.contains(&maximum.to_string()));
        }

        let fixture = fixture_with_padding(PrivateSettlementCapsulePaddingV1::KiB4);
        let mut rng = iroha_crypto::rng_from_seed_slice(b"empty private settlement capsule");
        let error = seal_private_settlement_audit_capsule_v1_with_rng(
            &[],
            fixture.aad,
            &fixture.policy,
            &mut rng,
        )
        .expect_err("empty plaintext must fail");
        assert_eq!(
            error,
            PrivateSettlementAuditCryptoErrorV1::InvalidPlaintextSize
        );
        assert_eq!(
            error.to_string(),
            "private-settlement audit plaintext does not fit its policy's padding class"
        );
    }

    #[test]
    fn capsule_padding_classes_are_listed_once_in_ascending_capacity() {
        use PrivateSettlementCapsulePaddingV1::{KiB4, KiB16, KiB64, KiB256};
        assert_eq!(CAPSULE_PADDING_CLASSES_V1, [KiB4, KiB16, KiB64, KiB256]);
        for (index, padding) in CAPSULE_PADDING_CLASSES_V1.into_iter().enumerate() {
            assert_eq!(private_settlement_capsule_padding_index_v1(padding), index);
        }
        assert_eq!(
            CAPSULE_PADDING_CLASSES_V1.map(private_settlement_capsule_plaintext_capacity_v1),
            [4_088, 16_376, 65_528, 262_136]
        );
    }

    /// The one frame-capacity calculation decides every boundary: an empty plaintext fits no
    /// class, each class holds exactly its capacity and refuses one byte more, and the
    /// diagnostic helper names the first class that holds a length. It reports no class above
    /// the 256 KiB capacity, and the integer maximum is a comparison, never an addition.
    #[test]
    fn capsule_frame_capacity_is_shared_by_the_sealer_opener_and_smallest_class_helper() {
        use PrivateSettlementCapsulePaddingV1::{KiB4, KiB16, KiB64, KiB256};
        for padding in CAPSULE_PADDING_CLASSES_V1 {
            let capacity = private_settlement_capsule_plaintext_capacity_v1(padding);
            assert_eq!(
                capacity,
                padding.plaintext_bytes() - AUDIT_PLAINTEXT_HEADER_BYTES_V1
            );
            assert!(!private_settlement_capsule_plaintext_fits_v1(padding, 0));
            assert!(private_settlement_capsule_plaintext_fits_v1(padding, 1));
            assert!(private_settlement_capsule_plaintext_fits_v1(
                padding, capacity
            ));
            assert!(!private_settlement_capsule_plaintext_fits_v1(
                padding,
                capacity + 1
            ));
            assert!(!private_settlement_capsule_plaintext_fits_v1(
                padding,
                usize::MAX
            ));
        }
        assert_eq!(smallest_capsule_padding_v1(0), None);
        let mut floor = 0;
        for padding in [KiB4, KiB16, KiB64, KiB256] {
            let capacity = private_settlement_capsule_plaintext_capacity_v1(padding);
            for length in [floor + 1, floor + 2, capacity - 1, capacity] {
                let smallest = smallest_capsule_padding_v1(length)
                    .unwrap_or_else(|| panic!("{length} bytes fit {padding:?}"));
                assert_eq!(smallest, padding, "{length} bytes");
                assert!(private_settlement_capsule_plaintext_fits_v1(
                    smallest, length
                ));
                // Smallest: the class below it, if any, does not hold the length.
                let index = private_settlement_capsule_padding_index_v1(smallest);
                if index > 0 {
                    assert!(!private_settlement_capsule_plaintext_fits_v1(
                        CAPSULE_PADDING_CLASSES_V1[index - 1],
                        length
                    ));
                }
            }
            floor = capacity;
        }
        assert_eq!(smallest_capsule_padding_v1(4_089), Some(KiB16));
        assert_eq!(smallest_capsule_padding_v1(16_377), Some(KiB64));
        assert_eq!(smallest_capsule_padding_v1(65_529), Some(KiB256));
        assert_eq!(smallest_capsule_padding_v1(262_136), Some(KiB256));
        assert_eq!(smallest_capsule_padding_v1(262_137), None);
        assert_eq!(smallest_capsule_padding_v1(usize::MAX), None);
    }

    /// Both frame paths use the shared boundary. Synthetic, malformed bytes of exactly the
    /// capacity pass the size gate of the sealer and the length gate of the opener and reach
    /// the canonical-plaintext check (`CanonicalEncoding`, because the commitment decodes the
    /// typed plaintext); one byte more is the specific size error of each path.
    #[test]
    fn sealer_and_opener_size_gates_accept_each_capacity_and_refuse_one_byte_more() {
        let fixture = fixture();
        let mut rng = iroha_crypto::rng_from_seed_slice(b"capsule capacity boundaries");
        let sealed = seal_private_settlement_audit_capsule_v1_with_rng(
            &fixture.plaintext,
            fixture.aad,
            &fixture.policy,
            &mut rng,
        )
        .expect("capsule seals");
        for padding in CAPSULE_PADDING_CLASSES_V1 {
            let capacity = private_settlement_capsule_plaintext_capacity_v1(padding);
            // Sealing in a class happens under a policy revision fixing that class.
            let fixture = fixture_with_padding(padding);

            // Sealer.
            let at_capacity = vec![0xA5_u8; capacity];
            assert_eq!(
                seal_private_settlement_audit_capsule_v1_with_rng(
                    &at_capacity,
                    fixture.aad,
                    &fixture.policy,
                    &mut rng,
                )
                .expect_err("malformed synthetic bytes are not a plaintext"),
                PrivateSettlementAuditCryptoErrorV1::CanonicalEncoding,
                "{padding:?}: capacity passes the size gate"
            );
            let over = vec![0xA5_u8; capacity + 1];
            assert_eq!(
                seal_private_settlement_audit_capsule_v1_with_rng(
                    &over,
                    fixture.aad,
                    &fixture.policy,
                    &mut rng,
                )
                .expect_err("one byte over capacity"),
                PrivateSettlementAuditCryptoErrorV1::InvalidPlaintextSize,
                "{padding:?}: capacity + 1"
            );

            // Opener: an authenticated frame of the class width declaring a length.
            let mut capsule = sealed.clone();
            capsule.padding = padding;
            let frame = |declared: usize| {
                let mut frame = vec![0_u8; padding.plaintext_bytes()];
                frame[..4].copy_from_slice(&AUDIT_PLAINTEXT_MAGIC_V1);
                frame[4..AUDIT_PLAINTEXT_HEADER_BYTES_V1].copy_from_slice(
                    &u32::try_from(declared)
                        .expect("declared length fits the header")
                        .to_le_bytes(),
                );
                let active = declared.min(capacity);
                frame[AUDIT_PLAINTEXT_HEADER_BYTES_V1..AUDIT_PLAINTEXT_HEADER_BYTES_V1 + active]
                    .fill(0xA5);
                frame
            };
            assert_eq!(
                decode_padded_plaintext(&frame(capacity), &capsule)
                    .expect_err("malformed synthetic bytes are not a plaintext"),
                PrivateSettlementAuditCryptoErrorV1::CanonicalEncoding,
                "{padding:?}: a frame declaring the capacity passes the length gate"
            );
            for declared in [0, capacity + 1] {
                assert_eq!(
                    decode_padded_plaintext(&frame(declared), &capsule)
                        .expect_err("declared length outside the class"),
                    PrivateSettlementAuditCryptoErrorV1::InvalidPlaintextFrame,
                    "{padding:?}: declared {declared}"
                );
            }
        }
    }

    /// Committed account identifiers have a fixed width. The four authorizations
    /// still carry their signing keys and signatures. An all-ML-DSA-65 leg fits
    /// the 64 and 256 KiB classes, and every governed auditor opens the same
    /// bytes. Smaller classes must refuse it with the typed size error.
    #[test]
    fn ml_dsa_accounts_require_at_least_the_64_kib_capsule_class() {
        use PrivateSettlementCapsulePaddingV1::{KiB4, KiB16, KiB64, KiB256};
        let classes = [KiB4, KiB16, KiB64, KiB256];
        let smallest_class = smallest_capsule_padding_v1;
        let base = fixture_with_padding(KiB64);
        let ed25519_bytes = base.plaintext.len();
        assert_eq!(smallest_class(ed25519_bytes), Some(KiB16));

        let material = sidecar_fixture();
        let nullifiers = material.sidecar.payload.statement.nullifiers.clone();
        let mut manifest = material.sidecar.manifest;
        let mut plaintext = material.plaintext;
        let ed25519_account_bytes = norito::encode_canonical(&plaintext.payer)
            .expect("Ed25519 account encodes")
            .len();
        let ed25519_signature_bytes =
            norito::encode_canonical(&plaintext.payer_authorization.signatures[0])
                .expect("Ed25519 signature entry encodes")
                .len();
        let [payer, recipient, sponsor] =
            [0x61_u8, 0x62, 0x63].map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::MlDsa));
        for key in [&payer, &recipient, &sponsor] {
            assert_eq!(
                key.public_key().to_bytes().1.len(),
                ML_DSA_65_PUBLIC_KEY_BYTES
            );
        }
        plaintext.payer = AccountId::new(payer.public_key().clone());
        plaintext.recipient = AccountId::new(recipient.public_key().clone());
        plaintext.sponsor = AccountId::new(sponsor.public_key().clone());
        // The sponsor is public: rebind the manifest so the leg stays a valid leg of its bundle.
        // `AtomicPrivateSettlementV1::new` sets the sponsor and its carried policy together
        // (`specs/account_id_commitment.md` section 6.2).
        manifest = iroha_data_model::nexus::AtomicPrivateSettlementV1::new(
            manifest.version,
            manifest.network_id,
            manifest.bundle_id,
            manifest.authority_context_height,
            manifest.expiry_height,
            plaintext.sponsor.clone(),
            None,
            manifest.public_fee_intent.clone(),
            manifest.fee_intent_digest,
            manifest.reimbursement_terms_commitment,
            manifest.reimbursement_leg_ordinal,
            manifest.legs.clone(),
        );
        manifest.reimbursement_terms_commitment = plaintext
            .reimbursement_terms_commitment()
            .expect("reimbursement terms commitment");
        manifest.bundle_id = manifest.computed_bundle_id().expect("bundle id");
        plaintext.bundle_id = manifest.bundle_id;
        authorize_output_view_keys(&mut plaintext, [&recipient, &payer, &sponsor]);
        authorize_payer_inputs(&mut plaintext, &nullifiers, &payer);
        plaintext
            .validate_against_manifest(&manifest)
            .expect("the ML-DSA leg is a valid leg of its bundle");
        let payer_authorization = &plaintext.payer_authorization;
        for entry in &payer_authorization.signatures {
            entry
                .signature
                .verify(&entry.signer, &payer_authorization.body)
                .expect("payer authorization verifies");
            assert_eq!(entry.signature.payload().len(), ML_DSA_65_SIGNATURE_BYTES);
        }
        for output in &plaintext.outputs {
            let authorization = &output.view_key_authorization;
            for entry in &authorization.signatures {
                entry
                    .signature
                    .verify(&entry.signer, &authorization.body)
                    .expect("view-key authorization verifies");
                assert_eq!(entry.signature.payload().len(), ML_DSA_65_SIGNATURE_BYTES);
            }
        }

        let canonical = norito::encode_canonical(&plaintext).expect("canonical ML-DSA leg");
        let aad = PrivateSettlementAuditAadV1 {
            bundle_id: manifest.bundle_id,
            plaintext_commitment: private_settlement_audit_plaintext_commitment_v1(&canonical)
                .expect("plaintext commitment"),
            ..base.aad
        };
        eprintln!(
            "canonical private leg: {ed25519_bytes} bytes with Ed25519 accounts, {} bytes with \
             ML-DSA-65 accounts; one account identifier {ed25519_account_bytes} -> {} bytes, one \
             signature entry {ed25519_signature_bytes} -> {} bytes; plaintext limits {:?} bytes \
             for KiB4, KiB16, KiB64, KiB256",
            canonical.len(),
            norito::encode_canonical(&plaintext.payer)
                .expect("ML-DSA account encodes")
                .len(),
            norito::encode_canonical(&plaintext.payer_authorization.signatures[0])
                .expect("ML-DSA signature entry encodes")
                .len(),
            classes.map(private_settlement_capsule_plaintext_capacity_v1)
        );
        assert_eq!(canonical.len(), 52_775);
        assert_eq!(smallest_class(canonical.len()), Some(KiB64));

        let mut rng = iroha_crypto::rng_from_seed_slice(b"ML-DSA private settlement capsule");
        for padding in [KiB4, KiB16] {
            // The AAD names the policy revision fixing this smaller class.
            let smaller = fixture_with_padding(padding);
            assert_eq!(smaller.policy.body.capsule_padding, padding);
            let error = seal_private_settlement_audit_capsule_v1_with_rng(
                &canonical,
                PrivateSettlementAuditAadV1 {
                    audit_policy_digest: smaller.policy.policy_digest,
                    ..aad
                },
                &smaller.policy,
                &mut rng,
            )
            .expect_err("a class below 64 KiB must refuse the ML-DSA leg");
            assert_eq!(
                error,
                PrivateSettlementAuditCryptoErrorV1::InvalidPlaintextSize
            );
            assert_eq!(
                error.to_string(),
                "private-settlement audit plaintext does not fit its policy's padding class"
            );
        }

        for padding in [KiB64, KiB256] {
            let accepted = fixture_with_padding(padding);
            let capsule = seal_private_settlement_audit_capsule_v1_with_rng(
                &canonical,
                PrivateSettlementAuditAadV1 {
                    audit_policy_digest: accepted.policy.policy_digest,
                    ..aad
                },
                &accepted.policy,
                &mut rng,
            )
            .expect("a fitting class seals the ML-DSA leg");
            assert_eq!(capsule.padding, padding);
            assert_eq!(capsule.ciphertext.len(), padding.ciphertext_bytes());
            capsule
                .validate_against(&accepted.policy)
                .expect("wire remains valid");
            for (auditor_id, recipient_key) in &accepted.recipients {
                let opened = open_private_settlement_audit_capsule_v1(
                    &capsule,
                    &accepted.policy,
                    auditor_id,
                    recipient_key.secret(),
                )
                .expect("governed auditor opens a fitting capsule");
                assert!(opened.as_slice() == canonical.as_slice());
            }
        }
    }

    /// The class a leg needs is set by the length of its canonical private plaintext, and that
    /// length depends on the payer, recipient and sponsor key algorithms. A leg of single-key
    /// accounts carries seven account identifiers (the payer three times, the recipient and the
    /// sponsor twice each) and four signature entries (the payer authorization and the
    /// recipient, payer-change and sponsor view-key authorizations). Account commitments
    /// have a fixed width. Only the signature entries carry algorithm-specific signer keys
    /// and signatures. Independently of the algorithms, each of the three outputs carries its
    /// 1,216-byte hybrid view key twice (in the output and in its authorization body) as raw
    /// bytes.
    ///
    /// Every length below is pinned: this test fails if the plaintext layout, the encoding, or a
    /// key or signature width changes. Under a policy revision fixing a class below the smallest
    /// that fits, sealing refuses the leg with the typed size error; under one fixing that class
    /// or a larger one, the leg is a complete valid fixture leg of its bundle, its capsule is
    /// valid against the policy, and the governed auditor opens the same bytes. The capsule
    /// of the canonical Ed25519 leg under one Ed25519 auditor occupies 18,004 bytes in `KiB16`.
    /// Also pin the largest class even when no single-key roster needs it.
    #[test]
    fn capsule_class_of_a_leg_is_pinned_by_payer_recipient_and_sponsor_algorithms() {
        use super::super::test_fixtures::{
            ApsSettlementAccountsV1, aps_sidecar_material_fixture_with_accounts_v1,
        };
        use Algorithm::{Ed25519, MlDsa, MlDsa87};
        use PrivateSettlementCapsulePaddingV1::{KiB4, KiB16, KiB64, KiB256};
        let classes = [KiB4, KiB16, KiB64, KiB256];
        assert_eq!(
            classes.map(private_settlement_capsule_plaintext_capacity_v1),
            [4_088, 16_376, 65_528, 262_136]
        );

        // The canonical fixture leg, exactly as every Ed25519 test seals it.
        let canonical_fixture = sidecar_fixture();
        assert_eq!(canonical_fixture.sidecar.policy.body.auditors.len(), 1);
        assert_eq!(
            norito::encode_canonical(&canonical_fixture.plaintext)
                .expect("canonical Ed25519 leg")
                .len(),
            11_450
        );
        let canonical_capsule = &canonical_fixture.sidecar.payload.audit_capsule;
        assert_eq!(canonical_capsule.padding, KiB16);
        assert_eq!(
            norito::encode_canonical(canonical_capsule)
                .expect("canonical capsule")
                .len(),
            18_004
        );

        // One account identifier and one signature entry, by algorithm.
        let mut widths = Vec::new();
        for algorithm in [Ed25519, MlDsa, MlDsa87] {
            let key = KeyPair::from_seed(vec![0x38; 32], algorithm);
            let body = canonical_fixture.plaintext.payer_authorization.body.clone();
            let entry = PrivateSettlementAuditPayerSignatureV1::new(
                key.public_key().clone(),
                iroha_crypto::SignatureOf::try_new(key.private_key(), &body)
                    .expect("signature entry signs"),
            );
            widths.push((
                algorithm,
                key.public_key().to_bytes().1.len(),
                entry.signature.payload().len(),
                norito::encode_canonical(&AccountId::new(key.public_key().clone()))
                    .expect("account identifier encodes")
                    .len(),
                norito::encode_canonical(&entry)
                    .expect("signature entry encodes")
                    .len(),
            ));
        }
        eprintln!(
            "(algorithm, raw key bytes, raw signature bytes, account identifier bytes, \
             signature entry bytes): {widths:?}"
        );
        assert_eq!(
            widths,
            [
                (Ed25519, 32, 64, 98, 253),
                (
                    MlDsa,
                    ML_DSA_65_PUBLIC_KEY_BYTES,
                    ML_DSA_65_SIGNATURE_BYTES,
                    98,
                    10_584
                ),
                (
                    MlDsa87,
                    iroha_crypto::ML_DSA_87_PUBLIC_KEY_BYTES,
                    iroha_crypto::ML_DSA_87_SIGNATURE_BYTES,
                    98,
                    14_500
                ),
            ]
        );

        // ([payer, recipient, sponsor], plaintext bytes, smallest class, capsule bytes in it).
        let mut rows = Vec::new();
        for roster in [
            [Ed25519, Ed25519, Ed25519],
            [MlDsa, MlDsa, MlDsa],
            [MlDsa87, MlDsa87, MlDsa87],
            [MlDsa, Ed25519, Ed25519],
            [Ed25519, MlDsa, Ed25519],
            [Ed25519, Ed25519, MlDsa],
        ] {
            let material = aps_sidecar_material_fixture_with_accounts_v1(
                1,
                0,
                ApsSettlementAccountsV1::with_algorithms(roster),
                KiB256,
            );
            let canonical =
                norito::encode_canonical(&material.plaintext).expect("canonical roster leg");
            let mut rng = iroha_crypto::rng_from_seed_slice(b"roster capsule classes");
            let mut smallest = None;
            for padding in classes {
                if canonical.len() > private_settlement_capsule_plaintext_capacity_v1(padding) {
                    // A policy revision fixing a class that is too small: sealing refuses the leg.
                    let mut body = material.sidecar.policy.body.clone();
                    body.capsule_padding = padding;
                    let policy = PrivateSettlementAuditPolicyV1::new(body)
                        .expect("a policy revision of the smaller class");
                    let aad = PrivateSettlementAuditAadV1 {
                        audit_policy_digest: policy.policy_digest,
                        ..material.sidecar.payload.audit_capsule.aad
                    };
                    assert_eq!(
                        seal_private_settlement_audit_capsule_v1_with_rng(
                            &canonical, aad, &policy, &mut rng,
                        )
                        .expect_err("a class that is too small refuses the leg"),
                        PrivateSettlementAuditCryptoErrorV1::InvalidPlaintextSize,
                        "{roster:?} in {padding:?}"
                    );
                    continue;
                }
                // A class that fits: the complete fixture leg under a policy revision fixing
                // that class. The class changes the policy digest that the plaintext references,
                // not the plaintext's length.
                let leg = aps_sidecar_material_fixture_with_accounts_v1(
                    1,
                    0,
                    ApsSettlementAccountsV1::with_algorithms(roster),
                    padding,
                );
                let leg_plaintext =
                    norito::encode_canonical(&leg.plaintext).expect("canonical roster leg");
                assert_eq!(
                    leg_plaintext.len(),
                    canonical.len(),
                    "{roster:?} in {padding:?}"
                );
                let policy = &leg.sidecar.policy;
                assert_eq!(policy.body.capsule_padding, padding);
                let capsule = &leg.sidecar.payload.audit_capsule;
                assert_eq!(
                    capsule.aad.plaintext_commitment,
                    private_settlement_audit_plaintext_commitment_v1(&leg_plaintext)
                        .expect("plaintext commitment")
                );
                assert_eq!(capsule.padding, padding);
                assert_eq!(capsule.ciphertext.len(), padding.ciphertext_bytes());
                capsule.validate_against(policy).expect("wire is valid");
                let opened = open_private_settlement_audit_capsule_v1(
                    capsule,
                    policy,
                    &leg.auditor,
                    leg.hybrid.secret(),
                )
                .expect("the governed auditor opens the capsule");
                assert!(opened.as_slice() == leg_plaintext.as_slice());
                let capsule_bytes = norito::encode_canonical(capsule)
                    .expect("capsule encodes")
                    .len();
                let expected = match padding {
                    KiB4 => panic!("no fixture roster fits in 4 KiB"),
                    KiB16 => 18_004,
                    KiB64 => 67_156,
                    KiB256 => 263_764,
                };
                assert_eq!(capsule_bytes, expected, "{roster:?} in {padding:?}");
                smallest.get_or_insert((padding, capsule_bytes));
            }
            let (class, capsule_bytes) = smallest.expect("the 256 KiB class seals every roster");
            rows.push((roster, canonical.len(), class, capsule_bytes));
        }
        eprintln!(
            "([payer, recipient, sponsor], plaintext bytes, smallest class, capsule bytes): \
             {rows:#?}"
        );
        assert_eq!(
            rows,
            [
                ([Ed25519, Ed25519, Ed25519], 11_450, KiB16, 18_004),
                ([MlDsa, MlDsa, MlDsa], 52_775, KiB64, 67_156),
                ([MlDsa87, MlDsa87, MlDsa87], 68_442, KiB256, 263_764),
                ([MlDsa, Ed25519, Ed25519], 32_113, KiB64, 67_156),
                ([Ed25519, MlDsa, Ed25519], 21_782, KiB64, 67_156),
                ([Ed25519, Ed25519, MlDsa], 21_782, KiB64, 67_156),
            ]
        );
    }

    /// Decrypt the authenticated padded frame as one governed auditor.
    fn decrypt_padded_frame(
        capsule: &PrivateSettlementAuditCapsuleV1,
        fixture: &Fixture,
    ) -> (Zeroizing<[u8; AUDIT_DEK_BYTES_V1]>, Vec<u8>) {
        let (auditor_id, recipient) = &fixture.recipients[0];
        let dek = unwrap_capsule_dek(capsule, &fixture.policy, auditor_id, recipient.secret())
            .expect("governed auditor unwraps the DEK");
        let aad = capsule_aad_bytes(&capsule.aad).expect("capsule AAD");
        let frame = aead_decrypt(&dek, &capsule.nonce, &capsule.ciphertext, &aad)
            .expect("authenticated padded frame");
        (dek, frame)
    }

    /// Test-only sealer: re-encrypt an edited frame under the capsule's own
    /// valid DEK, nonce and AAD, so every wrapped DEK still authenticates.
    fn reseal_padded_frame(
        capsule: &PrivateSettlementAuditCapsuleV1,
        dek: &[u8; AUDIT_DEK_BYTES_V1],
        frame: &[u8],
    ) -> PrivateSettlementAuditCapsuleV1 {
        let aad = capsule_aad_bytes(&capsule.aad).expect("capsule AAD");
        let mut resealed = capsule.clone();
        resealed.ciphertext =
            aead_encrypt(dek, &capsule.nonce, frame, &aad).expect("test-only reseal");
        resealed
    }

    #[test]
    fn sealed_frame_has_canonical_zero_inactive_tail_and_fixed_class_length() {
        assert_eq!(
            [
                PrivateSettlementCapsulePaddingV1::KiB4.ciphertext_bytes(),
                PrivateSettlementCapsulePaddingV1::KiB16.ciphertext_bytes(),
                PrivateSettlementCapsulePaddingV1::KiB64.ciphertext_bytes(),
                PrivateSettlementCapsulePaddingV1::KiB256.ciphertext_bytes(),
            ],
            [4_112, 16_400, 65_552, 262_160]
        );
        let mut sealed_classes = 0_usize;
        for padding in [
            PrivateSettlementCapsulePaddingV1::KiB4,
            PrivateSettlementCapsulePaddingV1::KiB16,
            PrivateSettlementCapsulePaddingV1::KiB64,
            PrivateSettlementCapsulePaddingV1::KiB256,
        ] {
            let fixture = fixture_with_padding(padding);
            if fixture.plaintext.len() > private_settlement_capsule_plaintext_capacity_v1(padding) {
                continue;
            }
            let mut rng = iroha_crypto::rng_from_seed_slice(b"canonical capsule padding");
            let capsule = seal_private_settlement_audit_capsule_v1_with_rng(
                &fixture.plaintext,
                fixture.aad,
                &fixture.policy,
                &mut rng,
            )
            .expect("capsule seals");
            // The sealer takes no class: it seals in the class the policy revision fixes.
            assert_eq!(capsule.padding, padding);
            assert_eq!(capsule.ciphertext.len(), padding.ciphertext_bytes());
            let (_dek, frame) = decrypt_padded_frame(&capsule, &fixture);
            assert_eq!(frame.len(), padding.plaintext_bytes());
            assert_eq!(&frame[..4], AUDIT_PLAINTEXT_MAGIC_V1.as_slice());
            let active_end = AUDIT_PLAINTEXT_HEADER_BYTES_V1 + fixture.plaintext.len();
            assert_eq!(
                &frame[AUDIT_PLAINTEXT_HEADER_BYTES_V1..active_end],
                fixture.plaintext.as_slice()
            );
            assert!(
                frame[active_end..].iter().all(|byte| *byte == 0),
                "every inactive frame byte must be canonical zero"
            );
            sealed_classes += 1;
        }
        assert!(sealed_classes >= 3, "fixture must exercise several classes");
    }

    #[test]
    fn nonzero_inactive_padding_byte_is_rejected_under_a_valid_key() {
        let fixture = fixture();
        let mut rng = iroha_crypto::rng_from_seed_slice(b"covert capsule padding");
        let capsule = seal_private_settlement_audit_capsule_v1_with_rng(
            &fixture.plaintext,
            fixture.aad,
            &fixture.policy,
            &mut rng,
        )
        .expect("capsule seals");
        let (dek, frame) = decrypt_padded_frame(&capsule, &fixture);
        let (auditor_id, recipient) = &fixture.recipients[0];

        // Control: the test-only sealer itself produces an openable capsule.
        let mut canonical = frame.clone();
        let active_end = AUDIT_PLAINTEXT_HEADER_BYTES_V1 + fixture.plaintext.len();
        canonical[active_end..].fill(0);
        let control = reseal_padded_frame(&capsule, &dek, &canonical);
        let opened = open_private_settlement_audit_capsule_v1(
            &control,
            &fixture.policy,
            auditor_id,
            recipient.secret(),
        )
        .expect("canonical frame opens");
        assert!(opened.as_slice() == fixture.plaintext.as_slice());

        for position in [active_end, active_end + 1_000, canonical.len() - 1] {
            let mut covert = canonical.clone();
            covert[position] = 1;
            let tampered = reseal_padded_frame(&capsule, &dek, &covert);
            assert_eq!(
                tampered.ciphertext.len(),
                PrivateSettlementCapsulePaddingV1::KiB16.ciphertext_bytes()
            );
            for (auditor_id, recipient) in &fixture.recipients {
                assert_eq!(
                    open_private_settlement_audit_capsule_v1(
                        &tampered,
                        &fixture.policy,
                        auditor_id,
                        recipient.secret(),
                    )
                    .expect_err("nonzero inactive byte must be rejected"),
                    PrivateSettlementAuditCryptoErrorV1::InvalidPlaintextFrame
                );
            }
        }
    }

    /// Every padding class goes through the same authenticated-frame decoder,
    /// so a class exempted from the zero-tail rule fails here. The typed
    /// fixture plaintext does not fit every class. Such a class carries opaque
    /// bytes instead: the commitment step decodes the typed plaintext, so a
    /// canonical opaque frame passes every frame check and fails only there
    /// (`CanonicalEncoding`), while a nonzero tail fails earlier with
    /// `InvalidPlaintextFrame`. Typed classes also show that the tail check
    /// precedes a wrong commitment.
    #[test]
    fn frame_decoder_rejects_a_nonzero_inactive_byte_in_every_padding_class() {
        let fixture = fixture();
        let mut rng = iroha_crypto::rng_from_seed_slice(b"frame decoder classes");
        let sealed = seal_private_settlement_audit_capsule_v1_with_rng(
            &fixture.plaintext,
            fixture.aad,
            &fixture.policy,
            &mut rng,
        )
        .expect("capsule seals");
        let opaque = vec![0xA5_u8; 64];
        let mut typed_classes = 0_usize;
        for padding in [
            PrivateSettlementCapsulePaddingV1::KiB4,
            PrivateSettlementCapsulePaddingV1::KiB16,
            PrivateSettlementCapsulePaddingV1::KiB64,
            PrivateSettlementCapsulePaddingV1::KiB256,
        ] {
            let typed = fixture.plaintext.len()
                <= private_settlement_capsule_plaintext_capacity_v1(padding);
            let plaintext = if typed {
                typed_classes += 1;
                fixture.plaintext.as_slice()
            } else {
                opaque.as_slice()
            };
            let mut capsule = sealed.clone();
            capsule.padding = padding;
            let mut frame = vec![0_u8; padding.plaintext_bytes()];
            frame[..4].copy_from_slice(&AUDIT_PLAINTEXT_MAGIC_V1);
            frame[4..AUDIT_PLAINTEXT_HEADER_BYTES_V1].copy_from_slice(
                &u32::try_from(plaintext.len())
                    .expect("plaintext length")
                    .to_le_bytes(),
            );
            let active_end = AUDIT_PLAINTEXT_HEADER_BYTES_V1 + plaintext.len();
            frame[AUDIT_PLAINTEXT_HEADER_BYTES_V1..active_end].copy_from_slice(plaintext);

            let mut wrong_commitment = capsule.clone();
            wrong_commitment.aad.plaintext_commitment = hash(0xEE);
            if typed {
                capsule.aad.plaintext_commitment =
                    private_settlement_audit_plaintext_commitment_v1(plaintext)
                        .expect("commitment");
                assert_eq!(
                    decode_padded_plaintext(&frame, &capsule)
                        .expect("canonical class-sized frame decodes")
                        .as_slice(),
                    plaintext,
                    "{padding:?} control"
                );
                assert_eq!(
                    decode_padded_plaintext(&frame, &wrong_commitment)
                        .expect_err("wrong commitment must fail"),
                    PrivateSettlementAuditCryptoErrorV1::PlaintextCommitmentMismatch,
                    "{padding:?} commitment control"
                );
            } else {
                // The canonical opaque frame clears every frame check and
                // fails only at the typed commitment step.
                assert_eq!(
                    decode_padded_plaintext(&frame, &wrong_commitment)
                        .expect_err("opaque plaintext has no typed commitment"),
                    PrivateSettlementAuditCryptoErrorV1::CanonicalEncoding,
                    "{padding:?} opaque control"
                );
            }

            let middle = active_end + (frame.len() - active_end) / 2;
            for position in [active_end, middle, frame.len() - 1] {
                let mut covert = frame.clone();
                covert[position] = 1;
                for candidate in [&capsule, &wrong_commitment] {
                    // The tail is rejected before the commitment is computed
                    // or compared.
                    assert_eq!(
                        decode_padded_plaintext(&covert, candidate)
                            .expect_err("nonzero inactive byte must fail"),
                        PrivateSettlementAuditCryptoErrorV1::InvalidPlaintextFrame,
                        "{padding:?} byte {position}"
                    );
                }
            }
        }
        assert!(typed_classes >= 3, "most classes carry the typed plaintext");
    }

    #[derive(Debug)]
    struct InjectedRngError;

    impl std::error::Error for InjectedRngError {}
    impl core::fmt::Display for InjectedRngError {
        fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            formatter.write_str("injected private-settlement audit RNG failure")
        }
    }

    struct FailingRng;

    impl TryRng for FailingRng {
        type Error = InjectedRngError;

        fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
            Err(InjectedRngError)
        }

        fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
            Err(InjectedRngError)
        }

        fn try_fill_bytes(&mut self, _destination: &mut [u8]) -> Result<(), Self::Error> {
            Err(InjectedRngError)
        }
    }

    impl TryCryptoRng for FailingRng {}

    #[test]
    fn rng_failure_is_reported_without_a_partial_capsule() {
        let fixture = fixture();
        let error = seal_private_settlement_audit_capsule_v1_with_rng(
            &fixture.plaintext,
            fixture.aad,
            &fixture.policy,
            &mut FailingRng,
        )
        .expect_err("RNG failure must be reported");
        assert_eq!(
            error,
            PrivateSettlementAuditCryptoErrorV1::RandomnessUnavailable
        );
    }
}
