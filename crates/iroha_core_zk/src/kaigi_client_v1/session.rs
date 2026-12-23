//! Media key identities and usage vouchers of typed Kaigi calls for the SDK boundaries.
//!
//! `iroha_data_model::kaigi::session` owns every hash and signature. These functions bound
//! their inputs, clear secrets and report the stable client codes.

use super::KaigiClientErrorV1;
use iroha_crypto::{Algorithm, Hash, KeyPair, PrivateKey, PublicKey};
use iroha_data_model::kaigi::session::{
    KaigiMediaKeyIdV1, KaigiUsageVoucherBodyV1, KaigiUsageVoucherV1,
};
use zeroize::Zeroizing;

/// Largest accepted canonical public-key multihash. An ML-DSA-87 key takes about 5 KiB.
pub const KAIGI_PUBLIC_KEY_MAX_BYTES_V1: usize = 8 * 1024;
/// Largest accepted frame of a usage voucher or of its body. A voucher takes 250 bytes.
pub const KAIGI_VOUCHER_MAX_BYTES_V1: usize = 1024;

const VOUCHER_KEY: &str = "voucher key must contain exactly 32 usable Ed25519 bytes";

fn voucher_key_pair(seed: &mut [u8]) -> Result<KeyPair, KaigiClientErrorV1> {
    let mut owned = Zeroizing::new([0; 32]);
    let exact = seed.len() == owned.len();
    if exact {
        owned.copy_from_slice(seed);
    }
    iroha_crypto::zeroize_value_for_confidential_discard(seed);
    exact
        .then(|| PrivateKey::from_bytes(Algorithm::Ed25519, owned.as_slice()).ok())
        .flatten()
        .and_then(|key| KeyPair::from_private_key(key).ok())
        .ok_or(KaigiClientErrorV1::Input(VOUCHER_KEY))
}

fn decode<T>(frame: &[u8]) -> Result<T, KaigiClientErrorV1>
where
    T: norito::NoritoSerialize + for<'de> norito::NoritoDeserialize<'de>,
{
    if frame.is_empty() || frame.len() > KAIGI_VOUCHER_MAX_BYTES_V1 {
        return Err(KaigiClientErrorV1::Input(
            "Kaigi usage voucher frame must contain 1..1024 bytes",
        ));
    }
    norito::decode_canonical(frame).map_err(KaigiClientErrorV1::Voucher)
}

/// Identify a media key by the hash of its complete public key.
///
/// `public_key` is the canonical multihash text of a key of any signature algorithm.
///
/// # Errors
/// Refuses text that is not one canonical public key.
pub fn kaigi_media_key_id_bytes_v1(
    public_key: &[u8],
) -> Result<[u8; Hash::LENGTH], KaigiClientErrorV1> {
    let key: PublicKey = (public_key.len() <= KAIGI_PUBLIC_KEY_MAX_BYTES_V1)
        .then(|| std::str::from_utf8(public_key).ok()?.parse().ok())
        .flatten()
        .ok_or(KaigiClientErrorV1::Input(
            "public key must be one canonical multihash",
        ))?;
    Ok(Hash::from(KaigiMediaKeyIdV1::new(&key)).into())
}

/// Return the public half of an Ed25519 voucher key. The seed is always cleared.
///
/// # Errors
/// Refuses a seed that is not one usable 32-byte Ed25519 private key.
pub fn kaigi_voucher_key_bytes_v1(seed: &mut [u8]) -> Result<[u8; 32], KaigiClientErrorV1> {
    let pair = voucher_key_pair(seed)?;
    let (_, public) = pair.public_key().to_bytes();
    public
        .try_into()
        .map_err(|_| KaigiClientErrorV1::Input(VOUCHER_KEY))
}

/// Return the digest that a voucher signs.
///
/// # Errors
/// Refuses anything but one canonical voucher body frame.
pub fn kaigi_voucher_digest_bytes_v1(
    body: &[u8],
) -> Result<[u8; Hash::LENGTH], KaigiClientErrorV1> {
    let body: KaigiUsageVoucherBodyV1 = decode(body)?;
    Ok(body.signing_digest()?.into())
}

/// Sign a voucher body and return the canonical voucher frame. The seed is always cleared.
///
/// # Errors
/// Refuses anything but one canonical voucher body frame and one usable seed.
pub fn sign_kaigi_voucher_bytes_v1(
    body: &[u8],
    seed: &mut [u8],
) -> Result<Vec<u8>, KaigiClientErrorV1> {
    let pair = voucher_key_pair(seed)?;
    let body: KaigiUsageVoucherBodyV1 = decode(body)?;
    let voucher = body.sign(pair.private_key())?;
    norito::encode_canonical(&voucher).map_err(KaigiClientErrorV1::Encoding)
}

/// Verify a voucher frame under the voucher key that the deposit names.
///
/// # Errors
/// Refuses anything but one canonical voucher frame whose signature the key made.
pub fn verify_kaigi_voucher_bytes_v1(
    voucher: &[u8],
    voucher_key: &[u8],
) -> Result<(), KaigiClientErrorV1> {
    let voucher_key: &[u8; 32] = voucher_key
        .try_into()
        .map_err(|_| KaigiClientErrorV1::Input(VOUCHER_KEY))?;
    let voucher: KaigiUsageVoucherV1 = decode(voucher)?;
    Ok(voucher.verify(voucher_key)?)
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
