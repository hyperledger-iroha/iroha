//! Public-key multihash text written from, and read into, an algorithm and its
//! payload bytes, without checking or decoding the key.
//!
//! [`PublicKey`](crate::PublicKey)'s `Display` and JSON forms spell a key as canonical multihash
//! text: the multicodec and the payload length as lowercase hexadecimal
//! varints, then the payload in uppercase hexadecimal. Account authority
//! witnesses (`specs/account_id_commitment.md` sections 5.2 and 11 item 10)
//! carry keys as algorithm-tagged bytes and use that spelling in JSON, but
//! their decoder must not decode the key; these are the two halves of the
//! spelling for such callers.

use core::fmt;

use crate::{Algorithm, error::ParseError, multihash};

/// The canonical multihash text of a key of `algorithm` with `payload`, as
/// [`PublicKey`](crate::PublicKey)'s `Display` and JSON forms write it.
///
/// The payload is written as given: nothing checks that it is a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PublicKeyText<'a> {
    algorithm: Algorithm,
    payload: &'a [u8],
}

impl<'a> PublicKeyText<'a> {
    /// The text of `payload` as a key of `algorithm`.
    #[must_use]
    pub const fn new(algorithm: Algorithm, payload: &'a [u8]) -> Self {
        Self { algorithm, payload }
    }
}

impl fmt::Display for PublicKeyText<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        crate::fmt_lower_varint_hex(multihash::public_key_digest_function(self.algorithm), f)?;
        crate::fmt_lower_varint_hex(self.payload.len() as u64, f)?;
        multihash::fmt_upper_hex(self.payload, f)
    }
}

/// Split canonical multihash public-key text into its algorithm and payload,
/// without decoding the key.
///
/// This accepts exactly the text [`PublicKey`](crate::PublicKey)'s JSON decoder accepts before
/// it decodes the key: bare multihash hexadecimal with lowercase varints and an
/// uppercase payload, a published public-key multicodec, a payload length that
/// matches the text and is at most [`crate::MAX_PUBLIC_KEY_PAYLOAD_BYTES`]. A
/// payload that passes may still fail [`crate::validate_public_key_structure`]
/// or [`PublicKey::from_bytes`](crate::PublicKey::from_bytes).
///
/// # Errors
///
/// [`ParseError::Invalid`] for any other text.
pub fn public_key_text_parts(text: &str) -> Result<(Algorithm, Vec<u8>), ParseError> {
    let invalid = || ParseError::Invalid("invalid public key".to_owned());
    let decoded = multihash::decode_public_key_str_borrowed(text).ok_or_else(invalid)?;
    let payload = decoded
        .payload_hex
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| multihash::decode_public_key_payload_byte(pair))
        .collect::<Option<Vec<u8>>>()
        .ok_or_else(invalid)?;
    Ok((decoded.algorithm, payload))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{KeyPair, PublicKey};

    /// RFC 8032 section 7.1 TEST 1 public key.
    const RFC8032_TEST1: &str = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";

    #[test]
    fn text_is_the_public_key_spelling() {
        let payload = hex::decode(RFC8032_TEST1).unwrap();
        let key = PublicKey::from_bytes(Algorithm::Ed25519, &payload).unwrap();
        let text = PublicKeyText::new(Algorithm::Ed25519, &payload).to_string();
        assert_eq!(text, key.to_string());
        assert_eq!(
            text,
            format!("ed0120{}", RFC8032_TEST1.to_ascii_uppercase())
        );
        assert_eq!(
            public_key_text_parts(&text),
            Ok((Algorithm::Ed25519, payload))
        );
        let secp = KeyPair::from_seed(vec![7; 32], Algorithm::Secp256k1);
        let (algorithm, payload) = secp.public_key().to_bytes();
        assert_eq!(
            PublicKeyText::new(algorithm, payload).to_string(),
            secp.public_key().to_string()
        );
        assert_eq!(
            public_key_text_parts(&secp.public_key().to_string()),
            Ok((algorithm, payload.to_vec()))
        );
    }

    #[test]
    fn parts_decode_no_key() {
        // 31 bytes is no Ed25519 key, but the text is canonical.
        let short = [0x11_u8; 31];
        let text = PublicKeyText::new(Algorithm::Ed25519, &short).to_string();
        assert_eq!(text, format!("ed011f{}", "11".repeat(31)));
        assert!(text.parse::<PublicKey>().is_err());
        assert_eq!(
            public_key_text_parts(&text),
            Ok((Algorithm::Ed25519, short.to_vec()))
        );
    }

    #[test]
    fn non_canonical_text_is_refused() {
        let upper = format!("ed0120{}", RFC8032_TEST1.to_ascii_uppercase());
        for text in [
            // Lowercase payload.
            format!("ed0120{RFC8032_TEST1}"),
            // Uppercase varint.
            format!("ED0120{}", RFC8032_TEST1.to_ascii_uppercase()),
            format!("0x{upper}"),
            format!("ed25519:{upper}"),
            // Length that disagrees with the payload.
            format!("ed0121{}", RFC8032_TEST1.to_ascii_uppercase()),
            // A multicodec that is no public key.
            format!("ff0120{}", RFC8032_TEST1.to_ascii_uppercase()),
            String::new(),
            format!("{upper}0"),
        ] {
            assert_eq!(
                public_key_text_parts(&text),
                Err(ParseError::Invalid("invalid public key".to_owned())),
                "{text}"
            );
        }
    }
}
