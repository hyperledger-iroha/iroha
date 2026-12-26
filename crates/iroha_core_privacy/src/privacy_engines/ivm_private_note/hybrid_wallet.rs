//! Hybrid X25519 + ML-KEM-768 wallet encryption of atomic private settlement outputs (`IPH1`).
//!
//! Settlement outputs use this codec and nothing else; ordinary private-IVM notes keep the
//! X25519 `IPNE` codec of [`super::wallet`]. The ciphertext is
//! `IPH1 ‖ ML-KEM-768 ciphertext (1,088) ‖ XChaCha20 nonce (24) ‖ AEAD of the 180-byte note (196)`,
//! 1,312 bytes in all. The X25519 ephemeral public key stays in
//! [`PrivacyEncryptedOutputV1::ephemeral_public_key`].
//!
//! Both shared secrets feed the `iroha_crypto::hybrid` combiner, an HKDF-SHA3-256 over a
//! transcript of both recipient keys, the ephemeral key and the ML-KEM ciphertext. A
//! recording adversary therefore has to break both X25519 and ML-KEM-768 to read a note.
//! The note key is derived from that material and the associated data under its own domain.
//!
//! Encapsulation runs from a retained opening: the X25519 ephemeral secret and a 32-byte
//! ML-KEM seed. The opening travels only inside the restricted audit capsule, so an auditor
//! recomputes the exact ciphertext and authenticates it without the recipient's secret key.
//!
//! A recipient keeps a 64-byte view secret: the X25519 secret followed by the seed of its
//! ML-KEM-768 key pair.
use super::{
    relation::{
        PrivateNotePlaintextV1, PrivateNoteRelationProfileV1, derive_profiled_input_commitment_v1,
    },
    wallet::{IvmPrivateNoteWalletErrorV1, decode_note_material_v1, encode_note_material_v1},
};
use crate::privacy_engines::{
    prover_randomness::HealthCheckedCryptoRngV1, x25519_wallet::validate_x25519_public_key_v1,
};
use chacha20poly1305::{
    XChaCha20Poly1305,
    aead::{Aead as _, KeyInit as _, Payload},
};
use iroha_crypto::{
    HybridKemCiphertext, HybridPublicKey, HybridSecretKey, HybridSuite, hybrid_decapsulate,
    hybrid_encapsulate_from_opening,
};
use iroha_data_model::{
    nexus::{
        PRIVATE_SETTLEMENT_ML_KEM_768_PUBLIC_KEY_BYTES_V1, PrivateSettlementRecipientViewKeyV1,
    },
    privacy::{
        PRIVACY_IVM_PRIVATE_HYBRID_ENCRYPTED_OUTPUT_BYTES_V1,
        PRIVACY_IVM_PRIVATE_HYBRID_ENCRYPTED_OUTPUT_MAGIC_V1,
        PRIVACY_IVM_PRIVATE_HYBRID_ML_KEM_CIPHERTEXT_BYTES_V1,
        PRIVACY_IVM_PRIVATE_NOTE_PLAINTEXT_BYTES_V1, PrivacyCommitmentV1, PrivacyEncryptedOutputV1,
        PrivacyEncryptionKeyV1, PrivacyPoolIdV1, PrivacyProgramIdV1, PrivacyRecipientIdV1,
    },
};
use rand_core::{TryCryptoRng, TryRng as _};
use sha2::{Digest as _, Sha256};
use soranet_pq::{HedgedRngSeed, MlKemSuite, generate_mlkem_keypair_from_seed};
use zeroize::Zeroizing;

/// Width of a hybrid view secret: the X25519 secret, then the ML-KEM-768 key-pair seed.
pub const IVM_PRIVATE_HYBRID_VIEW_SECRET_BYTES_V1: usize = 64;

const SUITE: HybridSuite = HybridSuite::X25519MlKem768ChaCha20Poly1305;
const RECIPIENT_ID_DOMAIN_V1: &[u8] = b"iroha.privacy.ivm-private-note.hybrid-recipient-id.v1";
const VIEW_KEY_DOMAIN_V1: &[u8] = b"iroha.privacy.ivm-private-note.hybrid-view-key.v1";
const NOTE_AAD_DOMAIN_V1: &[u8] = b"iroha.privacy.ivm-private-note.hybrid-note-aad.v1";
const NOTE_KEY_DOMAIN_V1: &[u8] = b"iroha.privacy.ivm-private-note.hybrid-note-key.v1";
const NONCE_BYTES_V1: usize = 24;
const POLY1305_TAG_BYTES_V1: usize = 16;
const AEAD_BYTES_V1: usize = PRIVACY_IVM_PRIVATE_NOTE_PLAINTEXT_BYTES_V1 + POLY1305_TAG_BYTES_V1;
const KEM_START_V1: usize = 4;
const NONCE_START_V1: usize = KEM_START_V1 + PRIVACY_IVM_PRIVATE_HYBRID_ML_KEM_CIPHERTEXT_BYTES_V1;
const AEAD_START_V1: usize = NONCE_START_V1 + NONCE_BYTES_V1;
const _: () =
    assert!(AEAD_START_V1 + AEAD_BYTES_V1 == PRIVACY_IVM_PRIVATE_HYBRID_ENCRYPTED_OUTPUT_BYTES_V1);

fn hybrid_public_key_v1(
    key: &PrivateSettlementRecipientViewKeyV1,
) -> Result<HybridPublicKey, IvmPrivateNoteWalletErrorV1> {
    validate_x25519_public_key_v1(key.x25519)?;
    HybridPublicKey::from_bytes(key.x25519, key.ml_kem_768())
        .map_err(|_| IvmPrivateNoteWalletErrorV1::Key)
}

fn hybrid_secret_key_v1(
    view_secret: &[u8; IVM_PRIVATE_HYBRID_VIEW_SECRET_BYTES_V1],
) -> Result<HybridSecretKey, IvmPrivateNoteWalletErrorV1> {
    let mut seed = [0_u8; 32];
    seed.copy_from_slice(&view_secret[32..]);
    let pair = generate_mlkem_keypair_from_seed(
        MlKemSuite::MlKem768,
        HedgedRngSeed::from_entropy(seed),
        VIEW_KEY_DOMAIN_V1,
    )
    .map_err(|_| IvmPrivateNoteWalletErrorV1::Key)?;
    let secret = HybridSecretKey::from_bytes(&view_secret[..32], pair.secret_key())
        .map_err(|_| IvmPrivateNoteWalletErrorV1::Key)?;
    validate_x25519_public_key_v1(secret.public().x25519_bytes())?;
    Ok(secret)
}

/// Derive the recipient identity of a hybrid view key.
///
/// # Errors
/// Rejects a low-order or noncanonical X25519 half or an invalid ML-KEM-768 key.
pub fn derive_ivm_private_hybrid_recipient_id_v1(
    key: &PrivateSettlementRecipientViewKeyV1,
) -> Result<PrivacyRecipientIdV1, IvmPrivateNoteWalletErrorV1> {
    hybrid_public_key_v1(key)?;
    let mut hash = Sha256::new();
    hash.update(RECIPIENT_ID_DOMAIN_V1);
    hash.update(key.x25519);
    hash.update(key.ml_kem_768());
    Ok(PrivacyRecipientIdV1::new(hash.finalize().into()))
}

/// Derive the public hybrid view key of a 64-byte view secret.
///
/// # Errors
/// Rejects an inert X25519 half or ML-KEM seed, or a derived key that fails validation.
pub fn ivm_private_hybrid_recipient_public_key_v1(
    view_secret: &[u8; IVM_PRIVATE_HYBRID_VIEW_SECRET_BYTES_V1],
) -> Result<PrivateSettlementRecipientViewKeyV1, IvmPrivateNoteWalletErrorV1> {
    let secret = hybrid_secret_key_v1(view_secret)?;
    let public = secret.public();
    let ml_kem_768: [u8; PRIVATE_SETTLEMENT_ML_KEM_768_PUBLIC_KEY_BYTES_V1] = public
        .kyber_bytes()
        .try_into()
        .map_err(|_| IvmPrivateNoteWalletErrorV1::Key)?;
    Ok(PrivateSettlementRecipientViewKeyV1::new(
        public.x25519_bytes(),
        &ml_kem_768,
    ))
}

fn aad_v1(
    pool_id: PrivacyPoolIdV1,
    program_id: PrivacyProgramIdV1,
    recipient: PrivacyRecipientIdV1,
    ephemeral_public_key: PrivacyEncryptionKeyV1,
    commitment: PrivacyCommitmentV1,
) -> Vec<u8> {
    let mut aad = Vec::with_capacity(NOTE_AAD_DOMAIN_V1.len() + (5 * 32));
    aad.extend_from_slice(NOTE_AAD_DOMAIN_V1);
    aad.extend_from_slice(pool_id.as_bytes());
    aad.extend_from_slice(program_id.as_bytes());
    aad.extend_from_slice(recipient.as_bytes());
    aad.extend_from_slice(ephemeral_public_key.as_bytes());
    aad.extend_from_slice(commitment.as_bytes());
    aad
}

fn note_key_v1(combined: &[u8; 32], aad: &[u8]) -> Zeroizing<[u8; 32]> {
    let mut hash = Sha256::new();
    hash.update(NOTE_KEY_DOMAIN_V1);
    hash.update(combined);
    hash.update(aad);
    Zeroizing::new(hash.finalize().into())
}

/// The ML-KEM ciphertext, nonce and AEAD bytes of a shape-checked envelope.
struct ParsedV1<'a> {
    kem: &'a [u8],
    nonce: &'a [u8; NONCE_BYTES_V1],
    aead: &'a [u8],
}

fn parsed_ciphertext_v1(
    output: &PrivacyEncryptedOutputV1,
) -> Result<ParsedV1<'_>, IvmPrivateNoteWalletErrorV1> {
    let bytes = output.ciphertext.as_slice();
    if bytes.len() != PRIVACY_IVM_PRIVATE_HYBRID_ENCRYPTED_OUTPUT_BYTES_V1 {
        return Err(IvmPrivateNoteWalletErrorV1::Length {
            actual: bytes.len(),
            expected: PRIVACY_IVM_PRIVATE_HYBRID_ENCRYPTED_OUTPUT_BYTES_V1,
        });
    }
    if bytes[..KEM_START_V1] != PRIVACY_IVM_PRIVATE_HYBRID_ENCRYPTED_OUTPUT_MAGIC_V1 {
        return Err(IvmPrivateNoteWalletErrorV1::Magic);
    }
    let kem = &bytes[KEM_START_V1..NONCE_START_V1];
    let nonce: &[u8; NONCE_BYTES_V1] = bytes[NONCE_START_V1..AEAD_START_V1]
        .try_into()
        .map_err(|_| IvmPrivateNoteWalletErrorV1::Randomness)?;
    let aead = &bytes[AEAD_START_V1..];
    if nonce.iter().all(|byte| *byte == 0) || aead.iter().all(|byte| *byte == 0) {
        return Err(IvmPrivateNoteWalletErrorV1::Randomness);
    }
    HybridKemCiphertext::validate_parts(output.ephemeral_public_key.as_bytes(), kem)
        .map_err(|_| IvmPrivateNoteWalletErrorV1::Randomness)?;
    Ok(ParsedV1 { kem, nonce, aead })
}

/// Validate the exact public shape and bindings of one hybrid settlement ciphertext.
/// Authentication remains recipient- or auditor-local.
///
/// # Errors
/// Rejects malformed ciphertexts, invalid keys, or inconsistent public output bindings.
pub fn validate_ivm_private_hybrid_encrypted_output_v1(
    expected_commitment: PrivacyCommitmentV1,
    encrypted: &PrivacyEncryptedOutputV1,
) -> Result<(), IvmPrivateNoteWalletErrorV1> {
    if expected_commitment.is_zero()
        || encrypted.recipient.is_zero()
        || encrypted.ephemeral_public_key.is_zero()
        || encrypted.commitment != expected_commitment
    {
        return Err(IvmPrivateNoteWalletErrorV1::Binding);
    }
    validate_x25519_public_key_v1(encrypted.ephemeral_public_key.into_bytes())?;
    parsed_ciphertext_v1(encrypted).map(|_| ())
}

fn seal_v1(
    key: &[u8; 32],
    nonce: &[u8; NONCE_BYTES_V1],
    aad: &[u8],
    plaintext: &[u8],
) -> Result<Vec<u8>, IvmPrivateNoteWalletErrorV1> {
    let nonce: &chacha20poly1305::XNonce = nonce
        .as_slice()
        .try_into()
        .map_err(|_| IvmPrivateNoteWalletErrorV1::Note)?;
    XChaCha20Poly1305::new_from_slice(key)
        .map_err(|_| IvmPrivateNoteWalletErrorV1::Note)?
        .encrypt(
            nonce,
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| IvmPrivateNoteWalletErrorV1::Authentication)
}

fn open_v1(
    key: &[u8; 32],
    parsed: &ParsedV1<'_>,
    aad: &[u8],
) -> Result<Zeroizing<Vec<u8>>, IvmPrivateNoteWalletErrorV1> {
    let nonce: &chacha20poly1305::XNonce = parsed
        .nonce
        .as_slice()
        .try_into()
        .map_err(|_| IvmPrivateNoteWalletErrorV1::Note)?;
    XChaCha20Poly1305::new_from_slice(key)
        .map_err(|_| IvmPrivateNoteWalletErrorV1::Note)?
        .decrypt(
            nonce,
            Payload {
                msg: parsed.aead,
                aad,
            },
        )
        .map(Zeroizing::new)
        .map_err(|_| IvmPrivateNoteWalletErrorV1::Authentication)
}

/// Encrypt a pre-committed profiled settlement note from a capsule-retained opening.
///
/// The caller has already derived `commitment` under its governed note profile. The opening
/// (`ephemeral_secret`, `ml_kem_seed`) is retained only in restricted audit material; a fresh
/// authenticated nonce is drawn from `rng`.
///
/// # Errors
/// Rejects invalid keys or opening halves, unhealthy randomness, or AEAD failure.
pub fn encrypt_ivm_private_hybrid_note_with_opening_v1(
    rng: &mut impl TryCryptoRng,
    pool_id: PrivacyPoolIdV1,
    program_id: PrivacyProgramIdV1,
    note: &PrivateNotePlaintextV1,
    commitment: PrivacyCommitmentV1,
    recipient: &PrivateSettlementRecipientViewKeyV1,
    ephemeral_secret: &[u8; 32],
    ml_kem_seed: &[u8; 32],
) -> Result<PrivacyEncryptedOutputV1, IvmPrivateNoteWalletErrorV1> {
    if commitment.is_zero() {
        return Err(IvmPrivateNoteWalletErrorV1::Binding);
    }
    let recipient_id = derive_ivm_private_hybrid_recipient_id_v1(recipient)?;
    let public = hybrid_public_key_v1(recipient)?;
    let (kem, derived) =
        hybrid_encapsulate_from_opening(SUITE, &public, ephemeral_secret, ml_kem_seed)
            .map_err(|_| IvmPrivateNoteWalletErrorV1::Randomness)?;
    let mut nonce = Zeroizing::new([0_u8; NONCE_BYTES_V1]);
    HealthCheckedCryptoRngV1::new(rng)
        .map_err(|_| IvmPrivateNoteWalletErrorV1::RandomnessUnavailable)?
        .try_fill_bytes(nonce.as_mut())
        .map_err(|_| IvmPrivateNoteWalletErrorV1::RandomnessUnavailable)?;
    if nonce.iter().all(|byte| *byte == nonce[0]) {
        return Err(IvmPrivateNoteWalletErrorV1::RandomnessUnavailable);
    }
    let ephemeral_public_key = PrivacyEncryptionKeyV1::new(*kem.ephemeral_public());
    let aad = aad_v1(
        pool_id,
        program_id,
        recipient_id,
        ephemeral_public_key,
        commitment,
    );
    let key = note_key_v1(&Zeroizing::new(derived.encryption_key()), &aad);
    let plaintext = encode_note_material_v1(note, commitment);
    let sealed = seal_v1(&key, &nonce, &aad, plaintext.as_slice())?;
    if sealed.len() != AEAD_BYTES_V1 {
        return Err(IvmPrivateNoteWalletErrorV1::Note);
    }
    let mut ciphertext = Vec::with_capacity(PRIVACY_IVM_PRIVATE_HYBRID_ENCRYPTED_OUTPUT_BYTES_V1);
    ciphertext.extend_from_slice(&PRIVACY_IVM_PRIVATE_HYBRID_ENCRYPTED_OUTPUT_MAGIC_V1);
    ciphertext.extend_from_slice(kem.kyber_ciphertext());
    ciphertext.extend_from_slice(nonce.as_slice());
    ciphertext.extend_from_slice(&sealed);
    let encrypted = PrivacyEncryptedOutputV1 {
        recipient: recipient_id,
        ephemeral_public_key,
        commitment,
        ciphertext,
    };
    validate_ivm_private_hybrid_encrypted_output_v1(commitment, &encrypted)?;
    Ok(encrypted)
}

/// Authenticate a published hybrid ciphertext from its capsule-only opening.
///
/// This needs neither the recipient's view secret nor the note's spending secret. The caller
/// first derives `expected_commitment` under its governed profile; this function then recomputes
/// the encapsulation from the opening, requires the published ephemeral key and ML-KEM ciphertext
/// to equal it, and requires the envelope to decrypt to exactly `expected_note`.
///
/// # Errors
/// Rejects a malformed envelope, a recipient or opening mismatch, or a different note.
pub fn validate_ivm_private_hybrid_encryption_opening_v1(
    pool_id: PrivacyPoolIdV1,
    program_id: PrivacyProgramIdV1,
    expected_note: &PrivateNotePlaintextV1,
    expected_commitment: PrivacyCommitmentV1,
    encrypted: &PrivacyEncryptedOutputV1,
    recipient: &PrivateSettlementRecipientViewKeyV1,
    ephemeral_secret: &[u8; 32],
    ml_kem_seed: &[u8; 32],
) -> Result<(), IvmPrivateNoteWalletErrorV1> {
    validate_ivm_private_hybrid_encrypted_output_v1(expected_commitment, encrypted)?;
    if derive_ivm_private_hybrid_recipient_id_v1(recipient)? != encrypted.recipient {
        return Err(IvmPrivateNoteWalletErrorV1::Binding);
    }
    let parsed = parsed_ciphertext_v1(encrypted)?;
    let public = hybrid_public_key_v1(recipient)?;
    let (kem, derived) =
        hybrid_encapsulate_from_opening(SUITE, &public, ephemeral_secret, ml_kem_seed)
            .map_err(|_| IvmPrivateNoteWalletErrorV1::Binding)?;
    if kem.ephemeral_public() != encrypted.ephemeral_public_key.as_bytes()
        || kem.kyber_ciphertext() != parsed.kem
    {
        return Err(IvmPrivateNoteWalletErrorV1::Binding);
    }
    let aad = aad_v1(
        pool_id,
        program_id,
        encrypted.recipient,
        encrypted.ephemeral_public_key,
        expected_commitment,
    );
    let key = note_key_v1(&Zeroizing::new(derived.encryption_key()), &aad);
    let plaintext = open_v1(&key, &parsed, &aad)?;
    if &decode_note_material_v1(plaintext.as_slice(), expected_commitment)? != expected_note {
        return Err(IvmPrivateNoteWalletErrorV1::Note);
    }
    Ok(())
}

/// Decrypt and commitment-check one settlement output with the recipient's view secret.
/// A settlement cover has a real commitment but can never contribute input value.
///
/// # Errors
/// Rejects malformed envelopes, a different recipient, failed authentication, or a note that
/// does not open `expected_commitment` under `profile`.
pub(crate) fn decrypt_profiled_hybrid_note_v1(
    pool_id: PrivacyPoolIdV1,
    program_id: PrivacyProgramIdV1,
    expected_commitment: PrivacyCommitmentV1,
    encrypted: &PrivacyEncryptedOutputV1,
    view_secret: &[u8; IVM_PRIVATE_HYBRID_VIEW_SECRET_BYTES_V1],
    profile: PrivateNoteRelationProfileV1,
) -> Result<PrivateNotePlaintextV1, IvmPrivateNoteWalletErrorV1> {
    validate_ivm_private_hybrid_encrypted_output_v1(expected_commitment, encrypted)?;
    let secret = hybrid_secret_key_v1(view_secret)?;
    let recipient = ivm_private_hybrid_recipient_public_key_v1(view_secret)?;
    if derive_ivm_private_hybrid_recipient_id_v1(&recipient)? != encrypted.recipient {
        return Err(IvmPrivateNoteWalletErrorV1::Binding);
    }
    let parsed = parsed_ciphertext_v1(encrypted)?;
    let kem =
        HybridKemCiphertext::from_parts(encrypted.ephemeral_public_key.as_bytes(), parsed.kem)
            .map_err(|_| IvmPrivateNoteWalletErrorV1::Randomness)?;
    let derived = hybrid_decapsulate(SUITE, &kem, &secret)
        .map_err(|_| IvmPrivateNoteWalletErrorV1::Authentication)?;
    let aad = aad_v1(
        pool_id,
        program_id,
        encrypted.recipient,
        encrypted.ephemeral_public_key,
        expected_commitment,
    );
    let key = note_key_v1(&Zeroizing::new(derived.encryption_key()), &aad);
    let plaintext = open_v1(&key, &parsed, &aad)?;
    let note = decode_note_material_v1(plaintext.as_slice(), expected_commitment)?;
    if derive_profiled_input_commitment_v1(&note, profile)
        .map_err(|_| IvmPrivateNoteWalletErrorV1::Note)?
        != expected_commitment
    {
        return Err(IvmPrivateNoteWalletErrorV1::Note);
    }
    Ok(note)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::privacy_engines::ivm_private_note::relation::derive_note_commitment_v1;
    use rand::SeedableRng as _;
    use rand_chacha::ChaCha12Rng;

    fn view_secret(seed: u8) -> [u8; IVM_PRIVATE_HYBRID_VIEW_SECRET_BYTES_V1] {
        core::array::from_fn(|index| seed.wrapping_add(u8::try_from(index).unwrap()) | 1)
    }

    fn note() -> PrivateNotePlaintextV1 {
        PrivateNotePlaintextV1 {
            value: 42,
            spending_authority: [0x11; 32],
            rho: [0x22; 32],
            blinding: [0x33; 32],
            memo_digest: [0x44; 32],
        }
    }

    fn ids() -> (PrivacyPoolIdV1, PrivacyProgramIdV1) {
        (
            PrivacyPoolIdV1::new([0x51; 32]),
            PrivacyProgramIdV1::new([0x52; 32]),
        )
    }

    fn envelope(
        secret: &[u8; IVM_PRIVATE_HYBRID_VIEW_SECRET_BYTES_V1],
    ) -> (
        PrivateSettlementRecipientViewKeyV1,
        PrivacyCommitmentV1,
        PrivacyEncryptedOutputV1,
    ) {
        let (pool, program) = ids();
        let recipient = ivm_private_hybrid_recipient_public_key_v1(secret).expect("view key");
        let commitment = derive_note_commitment_v1(&note()).expect("commitment");
        let encrypted = encrypt_ivm_private_hybrid_note_with_opening_v1(
            &mut ChaCha12Rng::seed_from_u64(7),
            pool,
            program,
            &note(),
            commitment,
            &recipient,
            &[0x61; 32],
            &[0x62; 32],
        )
        .expect("hybrid envelope");
        (recipient, commitment, encrypted)
    }

    #[test]
    fn view_keys_and_recipient_ids_are_deterministic_and_distinct() {
        let first = ivm_private_hybrid_recipient_public_key_v1(&view_secret(1)).expect("key");
        assert_eq!(
            first,
            ivm_private_hybrid_recipient_public_key_v1(&view_secret(1)).expect("same key")
        );
        let other = ivm_private_hybrid_recipient_public_key_v1(&view_secret(2)).expect("key");
        assert_ne!(first.x25519, other.x25519);
        assert_ne!(first.ml_kem_768(), other.ml_kem_768());
        assert_ne!(
            derive_ivm_private_hybrid_recipient_id_v1(&first).expect("id"),
            derive_ivm_private_hybrid_recipient_id_v1(&other).expect("id")
        );
        let mixed = PrivateSettlementRecipientViewKeyV1::new(
            first.x25519,
            other.ml_kem_768().try_into().expect("fixed width"),
        );
        assert_ne!(
            derive_ivm_private_hybrid_recipient_id_v1(&mixed).expect("id"),
            derive_ivm_private_hybrid_recipient_id_v1(&first).expect("id"),
            "the ML-KEM half is part of the recipient identity"
        );
        let mut low_order = first;
        low_order.x25519 = [0; 32];
        assert_eq!(
            derive_ivm_private_hybrid_recipient_id_v1(&low_order),
            Err(IvmPrivateNoteWalletErrorV1::Key)
        );
    }

    #[test]
    fn envelopes_have_the_fixed_iph1_layout() {
        let (_, commitment, encrypted) = envelope(&view_secret(3));
        assert_eq!(encrypted.ciphertext.len(), 1_312);
        assert_eq!(&encrypted.ciphertext[..4], b"IPH1");
        validate_ivm_private_hybrid_encrypted_output_v1(commitment, &encrypted)
            .expect("public shape");
        let mut short = encrypted.clone();
        short.ciphertext.pop();
        assert!(matches!(
            validate_ivm_private_hybrid_encrypted_output_v1(commitment, &short),
            Err(IvmPrivateNoteWalletErrorV1::Length { .. })
        ));
        let mut ipne = encrypted.clone();
        ipne.ciphertext[..4].copy_from_slice(b"IPNE");
        assert_eq!(
            validate_ivm_private_hybrid_encrypted_output_v1(commitment, &ipne),
            Err(IvmPrivateNoteWalletErrorV1::Magic)
        );
        let mut zero_kem = encrypted;
        zero_kem.ciphertext[KEM_START_V1..NONCE_START_V1].fill(0);
        assert!(validate_ivm_private_hybrid_encrypted_output_v1(commitment, &zero_kem).is_err());
    }

    #[test]
    fn recipient_decrypts_and_auditor_authenticates_from_the_opening() {
        let (pool, program) = ids();
        let secret = view_secret(4);
        let (recipient, commitment, encrypted) = envelope(&secret);
        let opened = decrypt_profiled_hybrid_note_v1(
            pool,
            program,
            commitment,
            &encrypted,
            &secret,
            PrivateNoteRelationProfileV1::IVM_PRIVATE_NOTE,
        )
        .expect("recipient opens");
        assert!(opened == note());
        validate_ivm_private_hybrid_encryption_opening_v1(
            pool,
            program,
            &note(),
            commitment,
            &encrypted,
            &recipient,
            &[0x61; 32],
            &[0x62; 32],
        )
        .expect("auditor authenticates");

        for (ephemeral, seed) in [([0x63; 32], [0x62; 32]), ([0x61; 32], [0x64; 32])] {
            assert_eq!(
                validate_ivm_private_hybrid_encryption_opening_v1(
                    pool,
                    program,
                    &note(),
                    commitment,
                    &encrypted,
                    &recipient,
                    &ephemeral,
                    &seed,
                ),
                Err(IvmPrivateNoteWalletErrorV1::Binding)
            );
        }
        let mut other_note = note();
        other_note.value += 1;
        assert!(
            validate_ivm_private_hybrid_encryption_opening_v1(
                pool,
                program,
                &other_note,
                commitment,
                &encrypted,
                &recipient,
                &[0x61; 32],
                &[0x62; 32],
            )
            .is_err()
        );
        assert!(matches!(
            decrypt_profiled_hybrid_note_v1(
                pool,
                program,
                commitment,
                &encrypted,
                &view_secret(5),
                PrivateNoteRelationProfileV1::IVM_PRIVATE_NOTE,
            ),
            Err(IvmPrivateNoteWalletErrorV1::Binding)
        ));
    }

    #[test]
    fn an_authenticated_but_different_note_fails_recipient_and_auditor_checks() {
        // A malicious sender can authenticate any plaintext under the right commitment.
        // The commitment and exact-opening checks after AEAD must still refuse it.
        let (pool, program) = ids();
        let secret = view_secret(7);
        let recipient = ivm_private_hybrid_recipient_public_key_v1(&secret).expect("view key");
        let commitment = derive_note_commitment_v1(&note()).expect("commitment");
        let mut changed = note();
        changed.rho[0] ^= 1;
        let encrypted = encrypt_ivm_private_hybrid_note_with_opening_v1(
            &mut ChaCha12Rng::seed_from_u64(8),
            pool,
            program,
            &changed,
            commitment,
            &recipient,
            &[0x61; 32],
            &[0x62; 32],
        )
        .expect("sender can authenticate any plaintext");
        assert!(matches!(
            decrypt_profiled_hybrid_note_v1(
                pool,
                program,
                commitment,
                &encrypted,
                &secret,
                PrivateNoteRelationProfileV1::IVM_PRIVATE_NOTE,
            ),
            Err(IvmPrivateNoteWalletErrorV1::Note)
        ));
        assert_eq!(
            validate_ivm_private_hybrid_encryption_opening_v1(
                pool,
                program,
                &note(),
                commitment,
                &encrypted,
                &recipient,
                &[0x61; 32],
                &[0x62; 32],
            ),
            Err(IvmPrivateNoteWalletErrorV1::Note)
        );
    }

    #[test]
    fn tampering_with_any_ciphertext_part_fails_authentication() {
        let (pool, program) = ids();
        let secret = view_secret(6);
        let (_, commitment, encrypted) = envelope(&secret);
        for index in [KEM_START_V1 + 7, NONCE_START_V1 + 1, AEAD_START_V1 + 3] {
            let mut tampered = encrypted.clone();
            tampered.ciphertext[index] ^= 1;
            assert!(
                decrypt_profiled_hybrid_note_v1(
                    pool,
                    program,
                    commitment,
                    &tampered,
                    &secret,
                    PrivateNoteRelationProfileV1::IVM_PRIVATE_NOTE,
                )
                .is_err(),
                "byte {index}"
            );
        }
        assert!(
            decrypt_profiled_hybrid_note_v1(
                PrivacyPoolIdV1::new([0x71; 32]),
                program,
                commitment,
                &encrypted,
                &secret,
                PrivateNoteRelationProfileV1::IVM_PRIVATE_NOTE,
            )
            .is_err(),
            "the pool is authenticated"
        );
    }
}
