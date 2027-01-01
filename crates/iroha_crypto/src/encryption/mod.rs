//! A suite of Authenticated Encryption with Associated Data (AEAD) cryptographic ciphers.
//!
//! Each AEAD algorithm provides [`crate::encryption::SymmetricEncryptor::encrypt_easy`] and
//! [`crate::encryption::SymmetricEncryptor::decrypt_easy`] methods which hide the complexity
//! of generating a secure nonce of appropriate size with the ciphertext.
//! The [`crate::encryption::SymmetricEncryptor::encrypt_easy`] prepends the nonce to the front of the ciphertext and
//! [`crate::encryption::SymmetricEncryptor::decrypt_easy`] expects
//! the nonce to be prepended to the front of the ciphertext.
//!
//! More advanced users may use [`crate::encryption::SymmetricEncryptor::encrypt`] and
//! [`crate::encryption::SymmetricEncryptor::decrypt`] directly. These two methods require the
//! caller to supply a nonce with sufficient entropy and should never be reused when encrypting
//! with the same `key`.
//!
//! [`crate::encryption::SymmetricEncryptor`] accepts the algorithms that implement
//! [`crate::encryption::Cipher`]. [`crate::encryption::Aes256Gcm`] seals the records of the Iroha
//! p2p transport protocol. [`crate::encryption::ChaCha20Poly1305`] seals everything else.
//!
//! The portable [`crate::encryption::Cipher`] kernels are monomorphic functions of this
//! crate. With `p2p-accel`, `SymmetricEncryptor::new_for_transport` uses the TLS
//! provider's in-place implementation of the same algorithm. A transport key seals at most
//! [`crate::encryption::TRANSPORT_SEAL_LIMIT`] records. A consumer executes the code
//! this crate generates for the cipher whatever its own build profile is. A generic
//! [`aead::AeadInOut`] call is instead instantiated in the crate that makes it: a node built
//! without optimization then seals and opens every transport frame with an unoptimized
//! cipher, which costs seconds per maximum-size consensus payload.
use crate::SessionKey;
use aead::{AeadCore, AeadInOut, KeyInit, TagPosition};
#[cfg(feature = "p2p-accel")]
pub use aes_gcm::Aes256Gcm;
pub use chacha20poly1305::ChaCha20Poly1305;
use rand::rngs::SysError;
use rand::rngs::SysRng;
use rand_core::TryRng;
use std::{
    convert::TryFrom,
    mem,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    vec::Vec,
};

/// AES-256-GCM with the same 96-bit nonce and 128-bit tag as the RustCrypto
/// alias. Using the direct AES dependency avoids enabling its default hardware
/// dispatch in builds that did not request acceleration.
#[cfg(not(feature = "p2p-accel"))]
pub type Aes256Gcm = aes_gcm::AesGcm<aes::Aes256, aes::cipher::consts::U12>;

/// Records that one end of a transport session may seal under its key.
///
/// Both ends seal with random 96-bit nonces under one session key. A repeated nonce would
/// expose the AES-GCM authentication key, so NIST SP 800-38D section 8.3 allows at most
/// 2^32 such seals per key. Each end may use half of them.
pub const TRANSPORT_SEAL_LIMIT: u64 = 1 << 31;
/// An error that can occur during encryption or decryption
#[derive(thiserror::Error, Debug, Clone, Copy)]
pub enum Error {
    /// Failed to generate nonce for an encryption operation
    #[error("Failed to generate nonce for an encryption operation")]
    NonceGeneration(#[source] SysError),
    /// Generated nonce material must not be an inert all-zero placeholder
    #[error("Generated nonce material must not be an inert all-zero placeholder")]
    InertNonce,
    /// Failed to encrypt data
    #[error("Failed to encrypt data")]
    Encryption(aead::Error),
    /// Failed to decrypt data
    #[error("Failed to decrypt data")]
    Decryption(aead::Error),
    /// Not enough data to decrypt message
    #[error("Not enough data to decrypt message")]
    NotEnoughData,
    /// Provided key material has an invalid length
    #[error("Provided key material has an invalid length")]
    InvalidKeyLength,
    /// The transport key has sealed as many records as is safe with random nonces
    #[error("Transport key reached its limit of sealed records")]
    SealLimit,
}
fn random_nonce_from_rng<E, R>(rng: &mut R) -> Result<aead::Nonce<E>, Error>
where
    E: AeadCore,
    R: TryRng<Error = SysError>,
{
    let mut value = aead::Nonce::<E>::default();
    rng.try_fill_bytes(value.as_mut_slice())
        .map_err(Error::NonceGeneration)?;
    let value_bytes = value.as_slice();
    if !value_bytes.is_empty() && value_bytes.iter().all(|&byte| byte == 0) {
        return Err(Error::InertNonce);
    }
    Ok(value)
}
fn nonce_from_slice<E: AeadCore>(bytes: &[u8]) -> Result<aead::Nonce<E>, Error> {
    aead::Nonce::<E>::try_from(bytes).map_err(|_| Error::NotEnoughData)
}
mod sealed {
    /// Only this crate names the algorithms whose kernels it compiles.
    pub trait Sealed {
        /// Native implementation of exactly this cipher, including nonce and tag sizes.
        #[cfg(feature = "p2p-accel")]
        const TRANSPORT_ALGORITHM: &'static aws_lc_rs::aead::Algorithm;
    }
    impl Sealed for super::ChaCha20Poly1305 {
        #[cfg(feature = "p2p-accel")]
        const TRANSPORT_ALGORITHM: &'static aws_lc_rs::aead::Algorithm =
            &aws_lc_rs::aead::CHACHA20_POLY1305;
    }
    impl Sealed for super::Aes256Gcm {
        #[cfg(feature = "p2p-accel")]
        const TRANSPORT_ALGORITHM: &'static aws_lc_rs::aead::Algorithm =
            &aws_lc_rs::aead::AES_256_GCM;
    }
}
/// An AEAD algorithm whose detached seal and open kernels this crate compiles.
///
/// Both methods are implemented as monomorphic, never-inlined functions of this crate;
/// see the module documentation for why they are not left to generic instantiation.
pub trait Cipher: AeadInOut + KeyInit + sealed::Sealed {
    /// Encrypt `message` in place under `nonce`, authenticating it together with `aad`.
    ///
    /// # Errors
    /// The algorithm cannot seal a message of this length.
    fn seal_detached(
        &self,
        nonce: &aead::Nonce<Self>,
        aad: &[u8],
        message: &mut [u8],
    ) -> Result<aead::Tag<Self>, aead::Error>;
    /// Authenticate `message`, `aad` and `tag` under `nonce`, then decrypt `message` in place.
    ///
    /// # Errors
    /// Authentication failed; `message` may no longer hold the original ciphertext.
    fn open_detached(
        &self,
        nonce: &aead::Nonce<Self>,
        aad: &[u8],
        message: &mut [u8],
        tag: &aead::Tag<Self>,
    ) -> Result<(), aead::Error>;
}
/// Compile the never-inlined kernels of one algorithm in this crate.
macro_rules! cipher_kernels {
    ($cipher:ty) => {
        impl Cipher for $cipher {
            #[inline(never)]
            fn seal_detached(
                &self,
                nonce: &aead::Nonce<Self>,
                aad: &[u8],
                message: &mut [u8],
            ) -> Result<aead::Tag<Self>, aead::Error> {
                self.encrypt_inout_detached(nonce, aad, message.into())
            }
            #[inline(never)]
            fn open_detached(
                &self,
                nonce: &aead::Nonce<Self>,
                aad: &[u8],
                message: &mut [u8],
                tag: &aead::Tag<Self>,
            ) -> Result<(), aead::Error> {
                self.decrypt_inout_detached(nonce, aad, message.into(), tag)
            }
        }
    };
}
cipher_kernels!(ChaCha20Poly1305);
cipher_kernels!(Aes256Gcm);
/// The message and tag slots of `message || tag` or `tag || message` storage, by the
/// algorithm's tag position. `None` when the storage cannot hold a tag.
fn split_tag<E: AeadCore>(body: &mut [u8]) -> Option<(&mut [u8], &mut [u8])> {
    let tag_len = mem::size_of::<aead::Tag<E>>();
    let message_len = body.len().checked_sub(tag_len)?;
    Some(match E::TAG_POSITION {
        TagPosition::Prefix => {
            let (tag, message) = body.split_at_mut(tag_len);
            (message, tag)
        }
        TagPosition::Postfix => body.split_at_mut(message_len),
    })
}
// One key owner per encryptor. Cloning a transport handle shares its immutable
// native key context. Neither backend changes nonce generation or framing.
#[derive(Debug, Clone)]
enum Backend<E> {
    Portable(E),
    #[cfg(feature = "p2p-accel")]
    Transport(Arc<aws_lc_rs::aead::LessSafeKey>),
}

impl<E: Cipher> Backend<E> {
    fn seal_detached(
        &self,
        nonce: &aead::Nonce<E>,
        aad: &[u8],
        message: &mut [u8],
    ) -> Result<aead::Tag<E>, aead::Error> {
        match self {
            Self::Portable(cipher) => cipher.seal_detached(nonce, aad, message),
            #[cfg(feature = "p2p-accel")]
            Self::Transport(key) => {
                use aws_lc_rs::aead::{Aad, Nonce};
                let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| aead::Error)?;
                let tag = key
                    .seal_in_place_separate_tag(nonce, Aad::from(aad), message)
                    .map_err(|_| aead::Error)?;
                aead::Tag::<E>::try_from(tag.as_ref()).map_err(|_| aead::Error)
            }
        }
    }

    fn open_detached(
        &self,
        nonce: &aead::Nonce<E>,
        aad: &[u8],
        message: &mut [u8],
        tag: &aead::Tag<E>,
    ) -> Result<(), aead::Error> {
        match self {
            Self::Portable(cipher) => cipher.open_detached(nonce, aad, message, tag),
            #[cfg(feature = "p2p-accel")]
            Self::Transport(key) => {
                use aws_lc_rs::aead::{Aad, Nonce};
                use zeroize::Zeroize;
                let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| aead::Error)?;
                if key
                    .open_in_place_separate_tag(nonce, Aad::from(aad), tag, message)
                    .is_err()
                {
                    // The fused kernel may have overwritten the ciphertext before
                    // checking the tag. Never expose unauthenticated plaintext.
                    message.zeroize();
                    return Err(aead::Error);
                }
                Ok(())
            }
        }
    }
}

/// Helper wrapper around a [`Cipher`] that provides convenience helpers for nonce
/// management and envelope layout.
#[derive(Debug, Clone)]
pub struct SymmetricEncryptor<E>
where
    E: Cipher,
{
    encryptor: Backend<E>,
    /// Records sealed under a transport key by all handles to it. `None` has no limit.
    seals: Option<Arc<AtomicU64>>,
}
impl<E> SymmetricEncryptor<E>
where
    E: Cipher,
{
    /// Create a new [`SymmetricEncryptor`] using the provided `encryptor`
    pub fn new(encryptor: E) -> Self {
        Self {
            encryptor: Backend::Portable(encryptor),
            seals: None,
        }
    }

    /// Prepare a peer session key for repeated in-place record operations.
    ///
    /// With `p2p-accel` the TLS provider selects a native kernel for the host.
    /// The portable implementation uses the same key, nonce, AAD and tag layout.
    /// This handle and its clones together seal at most [`TRANSPORT_SEAL_LIMIT`] records with
    /// generated nonces. Afterwards they return [`Error::SealLimit`] but still open records.
    ///
    /// # Errors
    /// Returns [`Error::InvalidKeyLength`] for a wrong key size or
    /// [`Error::Encryption`] if the provider cannot initialize the key.
    pub fn new_for_transport(key: &[u8]) -> Result<Self, Error> {
        #[cfg(feature = "p2p-accel")]
        {
            use aws_lc_rs::aead::{LessSafeKey, UnboundKey};
            let algorithm = E::TRANSPORT_ALGORITHM;
            if key.len() != algorithm.key_len() {
                return Err(Error::InvalidKeyLength);
            }
            let key =
                UnboundKey::new(algorithm, key).map_err(|_| Error::Encryption(aead::Error))?;
            Ok(Self {
                encryptor: Backend::Transport(LessSafeKey::new(key).into()),
                seals: Some(Arc::default()),
            })
        }
        #[cfg(not(feature = "p2p-accel"))]
        Ok(Self {
            seals: Some(Arc::default()),
            ..Self::new_with_key(key)?
        })
    }
    /// Create a new [`SymmetricEncryptor`] from a [`SessionKey`]
    ///
    /// # Errors
    /// Returns [`Error::InvalidKeyLength`] when the session key payload does not match the
    /// expected size for the underlying algorithm.
    pub fn new_from_session_key(key: &SessionKey) -> Result<Self, Error> {
        let encryptor = E::new_from_slice(key.payload()).map_err(|_| Error::InvalidKeyLength)?;
        Ok(Self::new(encryptor))
    }
    /// Create a new [`SymmetricEncryptor`] from key bytes
    ///
    /// # Errors
    /// Returns [`Error::InvalidKeyLength`] when the provided key bytes do not have the correct
    /// length for the algorithm.
    pub fn new_with_key<A: AsRef<[u8]>>(key: A) -> Result<Self, Error> {
        let encryptor = E::new_from_slice(key.as_ref()).map_err(|_| Error::InvalidKeyLength)?;
        Ok(Self::new(encryptor))
    }
    /// Encrypt `plaintext` and integrity protect `aad`. The result is the ciphertext.
    /// This method handles safely generating a `nonce` and prepends it to the ciphertext.
    ///
    /// # Errors
    /// Returns [`Error::NonceGeneration`] if random nonce generation fails,
    /// [`Error::InertNonce`] if the RNG returns all-zero nonce material,
    /// [`Error::SealLimit`] if a transport key is exhausted, or
    /// [`Error::Encryption`] if the cipher rejects the payload.
    pub fn encrypt_easy<A: AsRef<[u8]>>(&self, aad: A, plaintext: A) -> Result<Vec<u8>, Error> {
        let mut envelope = Vec::new();
        self.encrypt_easy_into(aad, plaintext, &mut envelope)?;
        Ok(envelope)
    }
    /// Encrypt `plaintext` and integrity protect `aad` into the provided buffer.
    ///
    /// The output buffer is cleared and reused to store the full envelope:
    /// `nonce || ciphertext || tag`. This avoids per-message allocations in hot paths
    /// such as P2P transport.
    ///
    /// # Errors
    /// Returns [`Error::NonceGeneration`] if random nonce generation fails,
    /// [`Error::InertNonce`] if the RNG returns all-zero nonce material,
    /// [`Error::SealLimit`] if a transport key is exhausted, or
    /// [`Error::Encryption`] if the cipher rejects the payload.
    pub fn encrypt_easy_into<'a, A: AsRef<[u8]>>(
        &self,
        aad: A,
        plaintext: A,
        out: &'a mut Vec<u8>,
    ) -> Result<&'a [u8], Error> {
        let nonce = self.fresh_nonce(&mut SysRng)?;
        let plaintext = plaintext.as_ref();
        let nonce_len = mem::size_of::<aead::Nonce<E>>();
        let tag_len = mem::size_of::<aead::Tag<E>>();
        out.clear();
        out.resize(nonce_len + plaintext.len() + tag_len, 0);
        let (message, _) = split_tag::<E>(&mut out[nonce_len..]).ok_or(Error::NotEnoughData)?;
        message.copy_from_slice(plaintext);
        self.seal_envelope(&nonce, aad.as_ref(), out)?;
        Ok(out.as_slice())
    }
    /// Seal an initialized envelope in place without allocating backing storage.
    ///
    /// The caller places plaintext between the nonce and tag slots according to
    /// the algorithm's tag position. On success the same storage contains the
    /// canonical easy envelope. On failure it must be discarded; callers with
    /// secret plaintext must retain zeroizing custody of the entire buffer.
    ///
    /// # Errors
    /// Returns [`Error::NotEnoughData`] for missing nonce/tag slots,
    /// [`Error::NonceGeneration`] or [`Error::InertNonce`] for nonce failure,
    /// [`Error::SealLimit`] if a transport key is exhausted, or
    /// [`Error::Encryption`] if the cipher rejects the payload.
    pub fn encrypt_easy_in_place<A: AsRef<[u8]>>(
        &self,
        aad: A,
        data: &mut [u8],
    ) -> Result<(), Error> {
        self.encrypt_easy_in_place_from_rng(aad.as_ref(), data, &mut SysRng)
    }

    fn encrypt_easy_in_place_from_rng<R: TryRng<Error = SysError>>(
        &self,
        aad: &[u8],
        data: &mut [u8],
        rng: &mut R,
    ) -> Result<(), Error> {
        let nonce_len = mem::size_of::<aead::Nonce<E>>();
        let tag_len = mem::size_of::<aead::Tag<E>>();
        if data.len() < nonce_len + tag_len {
            return Err(Error::NotEnoughData);
        }
        let nonce = self.fresh_nonce(rng)?;
        self.seal_envelope(&nonce, aad, data)
    }

    /// Draw a random nonce, counting it against the limit of a transport key.
    fn fresh_nonce<R: TryRng<Error = SysError>>(
        &self,
        rng: &mut R,
    ) -> Result<aead::Nonce<E>, Error> {
        if let Some(seals) = &self.seals
            && seals.fetch_add(1, Ordering::Relaxed) >= TRANSPORT_SEAL_LIMIT
        {
            return Err(Error::SealLimit);
        }
        random_nonce_from_rng::<E, _>(rng)
    }

    /// Seal an envelope whose message slot is initialized, writing `nonce` and the tag
    /// into their slots. Nothing but the message slot is written if sealing fails.
    fn seal_envelope(
        &self,
        nonce: &aead::Nonce<E>,
        aad: &[u8],
        data: &mut [u8],
    ) -> Result<(), Error> {
        let (nonce_bytes, body) = data
            .split_at_mut_checked(mem::size_of::<aead::Nonce<E>>())
            .ok_or(Error::NotEnoughData)?;
        let (message, tag_bytes) = split_tag::<E>(body).ok_or(Error::NotEnoughData)?;
        let tag = self
            .encryptor
            .seal_detached(nonce, aad, message)
            .map_err(Error::Encryption)?;
        nonce_bytes.copy_from_slice(nonce.as_slice());
        tag_bytes.copy_from_slice(tag.as_slice());
        Ok(())
    }

    /// Encrypt `plaintext` and integrity protect `aad` using the provided `nonce`.
    ///
    /// # Errors
    /// Returns [`Error::NotEnoughData`] when the supplied nonce does not match the algorithm
    /// requirements or [`Error::Encryption`] when encryption fails.
    pub fn encrypt<A: AsRef<[u8]>>(
        &self,
        nonce: A,
        aad: A,
        plaintext: A,
    ) -> Result<Vec<u8>, Error> {
        let nonce = nonce_from_slice::<E>(nonce.as_ref())?;
        let plaintext = plaintext.as_ref();
        let mut body = vec![0; plaintext.len() + mem::size_of::<aead::Tag<E>>()];
        let (message, tag_bytes) = split_tag::<E>(&mut body).ok_or(Error::NotEnoughData)?;
        message.copy_from_slice(plaintext);
        let tag = self
            .encryptor
            .seal_detached(&nonce, aad.as_ref(), message)
            .map_err(Error::Encryption)?;
        tag_bytes.copy_from_slice(tag.as_slice());
        Ok(body)
    }
    /// Decrypt `ciphertext` using integrity protected `aad`. The result is the plaintext if successful
    /// or an error if the `ciphertext` cannot be decrypted due to tampering, an incorrect `aad` value,
    /// or incorrect key. `aad` must be the same value used in `encrypt_easy`.
    ///
    /// # Errors
    /// Returns [`Error::NotEnoughData`] when the ciphertext does not contain a nonce and tag or
    /// [`Error::Decryption`] when authentication fails.
    pub fn decrypt_easy<A: AsRef<[u8]>>(&self, aad: A, ciphertext: A) -> Result<Vec<u8>, Error> {
        let data = ciphertext.as_ref();
        let nonce_len = mem::size_of::<aead::Nonce<E>>();
        let tag_len = mem::size_of::<aead::Tag<E>>();
        if data.len() < nonce_len + tag_len {
            return Err(Error::NotEnoughData);
        }
        let (nonce_bytes, ciphertext_bytes) = data.split_at(nonce_len);
        let nonce = nonce_from_slice::<E>(nonce_bytes)?;
        self.decrypt_with_nonce(&nonce, aad.as_ref(), ciphertext_bytes)
    }
    /// Decrypt `ciphertext` using integrity protected `aad` into the provided buffer.
    ///
    /// The output buffer is cleared and reused to store the plaintext to avoid per-message
    /// allocations in hot paths such as P2P message decode.
    ///
    /// # Errors
    /// Returns [`Error::NotEnoughData`] when the ciphertext does not contain a nonce and tag or
    /// [`Error::Decryption`] when authentication fails.
    pub fn decrypt_easy_into<'a, A: AsRef<[u8]>>(
        &self,
        aad: A,
        ciphertext: A,
        out: &'a mut Vec<u8>,
    ) -> Result<&'a [u8], Error> {
        let data = ciphertext.as_ref();
        let nonce_len = mem::size_of::<aead::Nonce<E>>();
        let tag_len = mem::size_of::<aead::Tag<E>>();
        if data.len() < nonce_len + tag_len {
            return Err(Error::NotEnoughData);
        }
        let (nonce_bytes, ciphertext_bytes) = data.split_at(nonce_len);
        let nonce = nonce_from_slice::<E>(nonce_bytes)?;
        out.clear();
        out.extend_from_slice(ciphertext_bytes);
        self.open_body(&nonce, aad.as_ref(), out)?;
        Ok(out.as_slice())
    }
    /// Decrypt an easy-envelope directly inside its source allocation.
    ///
    /// The input remains laid out as `nonce || message || tag`, but the returned
    /// slice covers only the authenticated plaintext. This is useful for bounded transports that
    /// already own the source bytes and must not allocate an unaccounted second frame-sized buffer.
    ///
    /// # Errors
    /// Returns [`Error::NotEnoughData`] when the ciphertext does not contain a
    /// nonce and tag, or [`Error::Decryption`] when authentication fails.
    pub fn decrypt_easy_in_place<'a, A: AsRef<[u8]>>(
        &self,
        aad: A,
        data: &'a mut [u8],
    ) -> Result<&'a mut [u8], Error> {
        let nonce_len = mem::size_of::<aead::Nonce<E>>();
        let tag_len = mem::size_of::<aead::Tag<E>>();
        if data.len() < nonce_len + tag_len {
            return Err(Error::NotEnoughData);
        }
        let (nonce_bytes, envelope) = data.split_at_mut(nonce_len);
        let nonce = nonce_from_slice::<E>(nonce_bytes)?;
        let (message, tag_bytes) = split_tag::<E>(envelope).ok_or(Error::NotEnoughData)?;
        let tag = aead::Tag::<E>::try_from(&*tag_bytes).map_err(|_| Error::NotEnoughData)?;
        self.encryptor
            .open_detached(&nonce, aad.as_ref(), message, &tag)
            .map_err(Error::Decryption)?;
        Ok(message)
    }
    /// Decrypt `ciphertext` using integrity protected `aad` and the provided `nonce`.
    ///
    /// # Errors
    /// Returns [`Error::NotEnoughData`] when the nonce size is invalid or [`Error::Decryption`]
    /// when authentication fails.
    pub fn decrypt<A: AsRef<[u8]>>(
        &self,
        nonce: A,
        aad: A,
        ciphertext: A,
    ) -> Result<Vec<u8>, Error> {
        let nonce = nonce_from_slice::<E>(nonce.as_ref())?;
        self.decrypt_with_nonce(&nonce, aad.as_ref(), ciphertext.as_ref())
    }
    fn decrypt_with_nonce(
        &self,
        nonce: &aead::Nonce<E>,
        aad: &[u8],
        ciphertext: &[u8],
    ) -> Result<Vec<u8>, Error> {
        let mut body = ciphertext.to_vec();
        self.open_body(nonce, aad, &mut body)?;
        Ok(body)
    }

    /// Open `message || tag` or `tag || message` storage in place, leaving only the message.
    /// Storage too short to hold its tag fails authentication.
    fn open_body(
        &self,
        nonce: &aead::Nonce<E>,
        aad: &[u8],
        body: &mut Vec<u8>,
    ) -> Result<(), Error> {
        let (message, tag_bytes) = split_tag::<E>(body).ok_or(Error::Decryption(aead::Error))?;
        let tag =
            aead::Tag::<E>::try_from(&*tag_bytes).map_err(|_| Error::Decryption(aead::Error))?;
        self.encryptor
            .open_detached(nonce, aad, message, &tag)
            .map_err(Error::Decryption)?;
        let message_len = message.len();
        match E::TAG_POSITION {
            TagPosition::Prefix => {
                body.drain(..body.len() - message_len);
            }
            TagPosition::Postfix => body.truncate(message_len),
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    struct FixedTryRng {
        byte: u8,
    }
    impl TryRng for FixedTryRng {
        type Error = SysError;
        fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
            Ok(u32::from_le_bytes([self.byte; 4]))
        }
        fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
            Ok(u64::from_le_bytes([self.byte; 8]))
        }
        fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), Self::Error> {
            dest.fill(self.byte);
            Ok(())
        }
    }
    fn encryptor() -> SymmetricEncryptor<ChaCha20Poly1305> {
        SymmetricEncryptor::new_with_key((0u8..32).collect::<Vec<_>>()).expect("valid key length")
    }
    #[test]
    fn random_nonce_rejects_all_zero_material() {
        let mut rng = FixedTryRng { byte: 0 };
        assert!(matches!(
            random_nonce_from_rng::<ChaCha20Poly1305, _>(&mut rng),
            Err(Error::InertNonce)
        ));
    }
    #[test]
    fn random_nonce_accepts_nonzero_material() {
        let mut rng = FixedTryRng { byte: 0xA5 };
        let nonce = random_nonce_from_rng::<ChaCha20Poly1305, _>(&mut rng).expect("nonzero nonce");
        assert_eq!(nonce.as_slice(), &[0xA5; 12]);
    }
    #[test]
    fn encrypt_easy_roundtrip() {
        let encryptor = encryptor();
        let aad = b"Iroha2";
        let message = b"Hello and Goodbye!";
        let ciphertext = encryptor
            .encrypt_easy(aad.as_ref(), message.as_ref())
            .expect("encryption");
        let plaintext = encryptor
            .decrypt_easy(aad.as_ref(), ciphertext.as_slice())
            .expect("decryption");
        assert_eq!(plaintext.as_slice(), message);
    }
    #[test]
    fn encrypt_with_nonce_roundtrip() {
        let encryptor = encryptor();
        let nonce = random_nonce_from_rng::<ChaCha20Poly1305, _>(&mut SysRng).expect("nonce");
        let aad = b"encrypt test";
        let message = b"Hello and Goodbye!";
        let ciphertext = encryptor
            .encrypt(nonce.as_ref(), aad.as_ref(), message.as_ref())
            .expect("encrypt");
        let plaintext = encryptor
            .decrypt(nonce.as_ref(), aad.as_ref(), ciphertext.as_slice())
            .expect("decrypt");
        assert_eq!(plaintext.as_slice(), message);
    }
    #[test]
    fn encrypt_with_caller_supplied_all_zero_nonce_roundtrips() {
        let encryptor = encryptor();
        let nonce = [0u8; 12];
        let aad = b"explicit nonce compatibility";
        let message = b"manual nonce boundary";
        let ciphertext = encryptor
            .encrypt(nonce.as_ref(), aad.as_ref(), message.as_ref())
            .expect("encrypt with caller supplied nonce");
        let plaintext = encryptor
            .decrypt(nonce.as_ref(), aad.as_ref(), ciphertext.as_slice())
            .expect("decrypt with caller supplied nonce");
        assert_eq!(plaintext.as_slice(), message);
    }
    #[test]
    fn decrypt_should_fail_with_tampering() {
        let encryptor = encryptor();
        let aad = b"decrypt should fail";
        let message = b"Hello and Goodbye!";
        let mut ciphertext = encryptor
            .encrypt_easy(aad.as_ref(), message.as_ref())
            .expect("encrypt");
        // wrong AAD fails
        assert!(
            encryptor
                .decrypt_easy(b"different aad".as_ref(), ciphertext.as_slice())
                .is_err()
        );
        // tamper with ciphertext
        ciphertext[0] ^= 0x01;
        assert!(
            encryptor
                .decrypt_easy(aad.as_ref(), ciphertext.as_slice())
                .is_err()
        );
    }
    #[test]
    fn decrypts_empty_message() {
        let encryptor = encryptor();
        let aad = b"Iroha2";
        let ciphertext = encryptor
            .encrypt_easy(aad.as_ref(), b"".as_ref())
            .expect("encrypt");
        let plaintext = encryptor
            .decrypt_easy(aad.as_ref(), ciphertext.as_slice())
            .expect("decrypt");
        assert!(plaintext.is_empty());
    }
    #[test]
    fn decrypt_easy_into_roundtrip() {
        let encryptor = encryptor();
        let aad = b"Iroha2";
        let message = b"Decrypt into buffer!";
        let ciphertext = encryptor
            .encrypt_easy(aad.as_ref(), message.as_ref())
            .expect("encrypt");
        let mut out = Vec::new();
        let plaintext = encryptor
            .decrypt_easy_into(aad.as_ref(), ciphertext.as_slice(), &mut out)
            .expect("decrypt");
        assert_eq!(plaintext, message);
        // Reuse the buffer for a different message length.
        let message2 = b"Short";
        let ciphertext2 = encryptor
            .encrypt_easy(aad.as_ref(), message2.as_ref())
            .expect("encrypt");
        let plaintext2 = encryptor
            .decrypt_easy_into(aad.as_ref(), ciphertext2.as_slice(), &mut out)
            .expect("decrypt");
        assert_eq!(plaintext2, message2);
    }
    #[test]
    fn decrypt_easy_in_place_roundtrip_preserves_envelope_allocation() {
        let encryptor = encryptor();
        let aad = b"Iroha2";
        let message = b"Source-owned plaintext";
        let mut envelope = encryptor
            .encrypt_easy(aad.as_ref(), message.as_ref())
            .expect("encrypt");
        let original_allocation = envelope.as_ptr();
        let plaintext = encryptor
            .decrypt_easy_in_place(aad.as_ref(), envelope.as_mut_slice())
            .expect("decrypt in source allocation");
        assert_eq!(plaintext, message);
        assert_eq!(envelope.as_ptr(), original_allocation);
    }
    #[test]
    fn encrypt_easy_into_roundtrip() {
        let encryptor = encryptor();
        let aad = b"Iroha2";
        let message = b"Encrypt into buffer!";
        let mut out = Vec::new();
        let ciphertext = encryptor
            .encrypt_easy_into(aad.as_ref(), message.as_ref(), &mut out)
            .expect("encrypt");
        let plaintext = encryptor
            .decrypt_easy(aad.as_ref(), ciphertext)
            .expect("decrypt");
        assert_eq!(plaintext.as_slice(), message);
    }
}

#[cfg(test)]
mod error_tests;

#[cfg(test)]
mod initialized_tests;

#[cfg(test)]
mod kernel_tests;

#[cfg(test)]
mod transport_tests;
