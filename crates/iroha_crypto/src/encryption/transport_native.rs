//! RFC 8439 transport keys backed by AWS-LC's hardware-dispatched implementation.

use std::sync::Arc;

use aead::{
    AeadCore, AeadInOut, Key, KeyInit, KeySizeUser, Nonce, Tag, TagPosition, inout::InOutBuf,
};
use aws_lc_rs::aead::{self as lc, Aad, LessSafeKey, UnboundKey};

use super::{ChaCha20Poly1305, Cipher, sealed};

/// ChaCha20-Poly1305 for authenticated P2P records. Session clones share the
/// initialized AWS-LC key. Its last owner releases the native AEAD context.
/// If native key setup fails, the session uses RustCrypto's zeroizing key.
#[derive(Clone)]
pub struct TransportChaCha20Poly1305(Backend);

#[derive(Clone)]
enum Backend {
    Native(Arc<LessSafeKey>),
    Portable(ChaCha20Poly1305),
}

impl KeySizeUser for TransportChaCha20Poly1305 {
    type KeySize = <ChaCha20Poly1305 as KeySizeUser>::KeySize;
}

impl KeyInit for TransportChaCha20Poly1305 {
    fn new(key: &Key<Self>) -> Self {
        Self(
            match UnboundKey::new(&lc::CHACHA20_POLY1305, key.as_slice()) {
                Ok(native) => Backend::Native(Arc::new(LessSafeKey::new(native))),
                Err(_) => Backend::Portable(ChaCha20Poly1305::new(key)),
            },
        )
    }
}

impl AeadCore for TransportChaCha20Poly1305 {
    type NonceSize = <ChaCha20Poly1305 as AeadCore>::NonceSize;
    type TagSize = <ChaCha20Poly1305 as AeadCore>::TagSize;
    const TAG_POSITION: TagPosition = ChaCha20Poly1305::TAG_POSITION;
}

impl sealed::Sealed for TransportChaCha20Poly1305 {}

impl Cipher for TransportChaCha20Poly1305 {
    #[inline(never)]
    fn seal_detached(
        &self,
        nonce: &Nonce<Self>,
        aad: &[u8],
        message: &mut [u8],
    ) -> aead::Result<Tag<Self>> {
        match &self.0 {
            Backend::Native(key) => {
                let nonce = lc::Nonce::assume_unique_for_key((*nonce).into());
                let tag = key
                    .seal_in_place_separate_tag(nonce, Aad::from(aad), message)
                    .map_err(|_| aead::Error)?;
                Tag::<Self>::try_from(tag.as_ref()).map_err(|_| aead::Error)
            }
            Backend::Portable(key) => key.seal_detached(nonce, aad, message),
        }
    }

    #[inline(never)]
    fn open_detached(
        &self,
        nonce: &Nonce<Self>,
        aad: &[u8],
        message: &mut [u8],
        tag: &Tag<Self>,
    ) -> aead::Result<()> {
        match &self.0 {
            Backend::Native(key) => {
                let nonce = lc::Nonce::assume_unique_for_key((*nonce).into());
                key.open_in_place_separate_tag(nonce, Aad::from(aad), tag.as_slice(), message)
                    .map(|_| ())
                    .map_err(|_| aead::Error)
            }
            Backend::Portable(key) => key.open_detached(nonce, aad, message, tag),
        }
    }
}

impl AeadInOut for TransportChaCha20Poly1305 {
    fn encrypt_inout_detached(
        &self,
        nonce: &Nonce<Self>,
        aad: &[u8],
        buffer: InOutBuf<'_, '_, u8>,
    ) -> aead::Result<Tag<Self>> {
        self.seal_detached(nonce, aad, buffer.into_out_with_copied_in())
    }

    fn decrypt_inout_detached(
        &self,
        nonce: &Nonce<Self>,
        aad: &[u8],
        buffer: InOutBuf<'_, '_, u8>,
        tag: &Tag<Self>,
    ) -> aead::Result<()> {
        self.open_detached(nonce, aad, buffer.into_out_with_copied_in(), tag)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_session_clones_share_and_release_the_key() {
        assert!(TransportChaCha20Poly1305::new_from_slice(&[0; 31]).is_err());
        let session = TransportChaCha20Poly1305::new_from_slice(&[0x26; 32]).unwrap();
        let Backend::Native(key) = &session.0 else {
            panic!("the native fixture must exercise AWS-LC");
        };
        let weak = Arc::downgrade(key);
        let clone = session.clone();
        drop(session);
        assert_eq!(weak.strong_count(), 1);
        drop(clone);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn native_and_portable_inout_support_disjoint_buffers() {
        let key = Key::<TransportChaCha20Poly1305>::from([0x72; 32]);
        let native = TransportChaCha20Poly1305::new(&key);
        let portable = TransportChaCha20Poly1305(Backend::Portable(ChaCha20Poly1305::new(&key)));
        let nonce = Nonce::<TransportChaCha20Poly1305>::from([0x63; 12]);
        let input = [0x94; 127];
        for (sender, receiver) in [(&native, &portable), (&portable, &native)] {
            let mut ciphertext = [0; 127];
            let tag = sender
                .encrypt_inout_detached(
                    &nonce,
                    b"aad",
                    InOutBuf::new(&input, &mut ciphertext).unwrap(),
                )
                .unwrap();
            let mut output = [0; 127];
            receiver
                .decrypt_inout_detached(
                    &nonce,
                    b"aad",
                    InOutBuf::new(&ciphertext, &mut output).unwrap(),
                    &tag,
                )
                .unwrap();
            assert_eq!(output, input);
        }
    }
}
