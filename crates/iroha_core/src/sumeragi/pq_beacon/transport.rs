//! Confidential dealer-to-recipient rows for the native PQ beacon.
//!
//! The caller authenticates the dealer and recipient key, constructs the binding
//! from the exact slot, commitment and seats, and verifies the opened row against
//! that commitment. Anyone with the public key can seal a row.

use iroha_crypto::encryption::{ChaCha20Poly1305, SymmetricEncryptor};
use iroha_data_model::{sumeragi::epoch::MAX_VALIDATORS, sumeragi_finality::pq_beacon::RowV1};
use soranet_pq::{
    HkdfDomain, HkdfSuite, MlKemKeyPair, MlKemSuite, decapsulate_mlkem_into, derive_labeled_hkdf,
    encapsulate_mlkem_into, generate_mlkem_keypair_from_os, hedged_chacha20_rng_from_os,
};
use zeroize::Zeroizing;

const KEM: MlKemSuite = MlKemSuite::MlKem768;
const DOMAIN: HkdfDomain<'static> = HkdfDomain::new(
    "iroha/sumeragi/pq-beacon/v1",
    "row/ml-kem-768/chacha20-poly1305",
);
const MAX_COEFFICIENTS: usize = (MAX_VALIDATORS - 1) / 3 + 1;
const COEFFICIENT_BYTES: usize = 48;
const ROW_BYTES: usize = 2 + MAX_COEFFICIENTS * COEFFICIENT_BYTES;
const NONCE_BYTES: usize = 12;
const BODY_BYTES: usize = NONCE_BYTES + ROW_BYTES + 16;

/// Exact wire size of an ML-KEM-768 capsule followed by nonce, encrypted padded row and tag.
pub const ENVELOPE_BYTES: usize = KEM.ciphertext_len() + BODY_BYTES;

/// Local transport errors. Opening failures disclose no key, row or decryption diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TransportError {
    /// Fresh recipient key generation failed.
    #[error("PQ beacon recipient key generation failed")]
    KeyGeneration,
    /// The local row has an out-of-range seat or coefficient count.
    #[error("invalid PQ beacon row dimensions")]
    InvalidRow,
    /// The recipient key, fresh randomness or encryption operation was unavailable.
    #[error("PQ beacon row encryption failed")]
    Sealing,
    /// The envelope did not authenticate as a canonical row for this recipient and binding.
    #[error("PQ beacon row authentication failed")]
    Opening,
    /// The destination envelope or row could not reserve its exact backing.
    #[error("PQ beacon row allocation failed")]
    Allocation,
}

/// Generate an ML-KEM-768 public key and a zeroizing secret key from fresh OS entropy.
///
/// # Errors
/// Refuses unavailable randomness or failed key generation.
pub fn generate_keypair() -> Result<MlKemKeyPair, TransportError> {
    generate_mlkem_keypair_from_os(KEM).map_err(|_| TransportError::KeyGeneration)
}

fn valid_dimensions(seat: u8, count: usize) -> bool {
    // A row has f + 1 coefficients for exactly 3f + 1 zero-based seats.
    (2..=MAX_COEFFICIENTS).contains(&count) && usize::from(seat) <= 3 * (count - 1)
}

// The public binding is the salt. Scope the 256-bit AEAD key to both the
// protocol and the original, fixed-width capsule, including on implicit rejection.
fn cipher(
    shared: &[u8],
    binding: &[u8; 48],
    capsule: &[u8],
) -> Option<SymmetricEncryptor<ChaCha20Poly1305>> {
    let key = derive_labeled_hkdf(
        HkdfSuite::Sha3_512,
        Some(binding),
        shared,
        DOMAIN,
        capsule,
        32,
    )
    .ok()?;
    SymmetricEncryptor::new_with_key(key.as_slice()).ok()
}

/// Seal one row under the authenticated recipient key and exact public binding.
///
/// The plaintext contains a zero-based seat, coefficient count, coefficients in
/// order and zero padding through the largest committee. The capsule and nonce
/// are fresh on every call. Retransmission must reuse the original envelope.
///
/// # Errors
/// Rejects malformed row dimensions, invalid recipient keys and local failures.
pub fn seal(
    recipient_key: &[u8],
    binding: &[u8; 48],
    row: &RowV1,
) -> Result<Vec<u8>, TransportError> {
    if !valid_dimensions(row.seat, row.coefficients.len()) {
        return Err(TransportError::InvalidRow);
    }
    let count = u8::try_from(row.coefficients.len()).map_err(|_| TransportError::InvalidRow)?;
    let mut envelope = Zeroizing::new(Vec::new());
    envelope
        .try_reserve_exact(ENVELOPE_BYTES)
        .map_err(|_| TransportError::Allocation)?;
    envelope.resize(ENVELOPE_BYTES, 0);
    let (capsule, body) = envelope.split_at_mut(KEM.ciphertext_len());
    let mut shared = Zeroizing::new([0_u8; KEM.shared_secret_len()]);
    let mut rng = hedged_chacha20_rng_from_os(b"iroha/sumeragi/pq-beacon/v1/row/encapsulate")
        .map_err(|_| TransportError::Sealing)?;
    encapsulate_mlkem_into(KEM, recipient_key, &mut rng, &mut shared[..], capsule)
        .map_err(|_| TransportError::Sealing)?;
    let encryptor = cipher(&shared[..], binding, capsule).ok_or(TransportError::Sealing)?;
    let plaintext = &mut body[NONCE_BYTES..NONCE_BYTES + ROW_BYTES];
    plaintext[0] = row.seat;
    plaintext[1] = count;
    for (slot, coefficient) in plaintext[2..]
        .chunks_exact_mut(COEFFICIENT_BYTES)
        .zip(&row.coefficients)
    {
        slot.copy_from_slice(coefficient);
    }
    encryptor
        .encrypt_easy_in_place(binding, body)
        .map_err(|_| TransportError::Sealing)?;
    // Only ciphertext may leave the zeroizing owner.
    Ok(std::mem::take(&mut *envelope))
}

fn decode_row(plaintext: &[u8]) -> Result<RowV1, TransportError> {
    if plaintext.len() != ROW_BYTES {
        return Err(TransportError::Opening);
    }
    let seat = plaintext[0];
    let count = usize::from(plaintext[1]);
    if !valid_dimensions(seat, count) {
        return Err(TransportError::Opening);
    }
    let (values, padding) = plaintext[2..].split_at(count * COEFFICIENT_BYTES);
    if padding.iter().any(|&byte| byte != 0) {
        return Err(TransportError::Opening);
    }
    let mut row = RowV1 {
        seat,
        coefficients: Vec::new(),
    };
    row.coefficients
        .try_reserve_exact(count)
        .map_err(|_| TransportError::Allocation)?;
    row.coefficients.resize(count, [0; COEFFICIENT_BYTES]);
    for (destination, value) in row
        .coefficients
        .iter_mut()
        .zip(values.chunks_exact(COEFFICIENT_BYTES))
    {
        destination.copy_from_slice(value);
    }
    Ok(row)
}

/// Open an exact envelope and authenticate its public binding before parsing any row bytes.
///
/// # Errors
/// Rejects malformed keys, altered or misbound ciphertext, noncanonical row
/// dimensions or padding, and local allocation failure.
pub fn open(
    secret_key: &[u8],
    binding: &[u8; 48],
    envelope: &[u8],
) -> Result<RowV1, TransportError> {
    if envelope.len() != ENVELOPE_BYTES || secret_key.len() != KEM.secret_key_len() {
        return Err(TransportError::Opening);
    }
    let (capsule, sealed) = envelope.split_at(KEM.ciphertext_len());
    let mut shared = Zeroizing::new([0_u8; KEM.shared_secret_len()]);
    decapsulate_mlkem_into(KEM, secret_key, capsule, &mut shared[..])
        .map_err(|_| TransportError::Opening)?;
    let decryptor = cipher(&shared[..], binding, capsule).ok_or(TransportError::Opening)?;
    let mut body = Zeroizing::new([0_u8; BODY_BYTES]);
    body.copy_from_slice(sealed);
    let plaintext = decryptor
        .decrypt_easy_in_place(binding, &mut body[..])
        .map_err(|_| TransportError::Opening)?;
    decode_row(plaintext)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BINDING: [u8; 48] = [0xA5; 48];

    fn sample(seat: u8, count: usize) -> RowV1 {
        RowV1 {
            seat,
            coefficients: (0..count)
                .map(|index| [u8::try_from(index + 1).unwrap(); COEFFICIENT_BYTES])
                .collect(),
        }
    }

    #[test]
    fn pq_row_delivery_uses_fresh_fixed_size_envelopes_for_all_committee_sizes() {
        let keys = generate_keypair().unwrap();
        assert_eq!(keys.public_key().len(), 1_184);
        assert_eq!(keys.secret_key().len(), 2_400);
        KEM.validate_key_pair(keys.public_key(), keys.secret_key())
            .unwrap();
        assert_eq!(ENVELOPE_BYTES, 1_646);
        for count in 2..=11 {
            let seat = if count == 2 {
                0
            } else {
                u8::try_from(3 * (count - 1)).unwrap()
            };
            let row = sample(seat, count);
            let envelope = seal(keys.public_key(), &BINDING, &row).unwrap();
            assert_eq!(envelope.len(), ENVELOPE_BYTES);
            let opened = open(keys.secret_key(), &BINDING, &envelope).unwrap();
            assert_eq!(opened.seat, row.seat);
            assert!(opened.coefficients == row.coefficients);
            let second = seal(keys.public_key(), &BINDING, &row).unwrap();
            let (capsule, body) = envelope.split_at(KEM.ciphertext_len());
            let (next_capsule, next_body) = second.split_at(KEM.ciphertext_len());
            assert_ne!(capsule, next_capsule);
            assert_ne!(body[..NONCE_BYTES], next_body[..NONCE_BYTES]);
        }
    }

    #[test]
    fn pq_row_delivery_rejects_substitution_and_malformed_frames() {
        let keys = generate_keypair().unwrap();
        let other = generate_keypair().unwrap();
        let row = sample(3, 2);
        let envelope = seal(keys.public_key(), &BINDING, &row).unwrap();
        let rejects = |sk: &[u8], binding: &[u8; 48], bytes: &[u8]| {
            assert!(matches!(
                open(sk, binding, bytes),
                Err(TransportError::Opening)
            ));
        };
        rejects(other.secret_key(), &BINDING, &envelope);
        rejects(&keys.secret_key()[1..], &BINDING, &envelope);
        let mut changed = BINDING;
        changed[47] ^= 1;
        rejects(keys.secret_key(), &changed, &envelope);
        // Alter the capsule, nonce, ciphertext and tag independently.
        for index in [
            0,
            KEM.ciphertext_len(),
            KEM.ciphertext_len() + NONCE_BYTES,
            ENVELOPE_BYTES - 1,
        ] {
            let mut bytes = envelope.clone();
            bytes[index] ^= 1;
            rejects(keys.secret_key(), &BINDING, &bytes);
        }
        for len in [0, KEM.ciphertext_len(), ENVELOPE_BYTES - 1] {
            rejects(keys.secret_key(), &BINDING, &envelope[..len]);
        }
        let mut extended = envelope;
        extended.push(0);
        rejects(keys.secret_key(), &BINDING, &extended);
        assert!(seal(&keys.public_key()[1..], &BINDING, &row).is_err());
        assert!(seal(&[0; KEM.public_key_len()], &BINDING, &row).is_err());
    }

    #[test]
    fn pq_row_delivery_rejects_noncanonical_dimensions_and_padding() {
        let keys = generate_keypair().unwrap();
        let mut bytes = [0; ROW_BYTES];
        for (seat, count) in [(31, 11), (4, 2), (0, 0), (1, 1), (0, 12), (30, 255)] {
            let row = sample(seat, usize::from(count));
            assert!(matches!(
                seal(keys.public_key(), &BINDING, &row),
                Err(TransportError::InvalidRow)
            ));
            bytes[0] = seat;
            bytes[1] = count;
            assert!(matches!(decode_row(&bytes), Err(TransportError::Opening)));
        }
        bytes[0] = 0;
        bytes[1] = 2;
        bytes[ROW_BYTES - 1] = 1;
        assert!(matches!(decode_row(&bytes), Err(TransportError::Opening)));
        assert!(matches!(
            decode_row(&bytes[1..]),
            Err(TransportError::Opening)
        ));
    }
}
