//! Constant-time byte comparison and HMAC-SHA256, shared by every crate that compares or
//! authenticates secret-derived bytes.

use hkdf::hmac::{Hmac, KeyInit as _, Mac as _};
use sha2::Sha256;
use subtle::ConstantTimeEq as _;

/// Compare two byte strings without an early exit on the first difference.
///
/// The running time depends on the lengths only. Strings of different lengths are unequal; a
/// length is not treated as secret.
#[must_use]
pub fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    bool::from(left.ct_eq(right))
}

/// HMAC-SHA256 (RFC 2104) under `key` of the concatenation of `parts`.
#[must_use]
pub fn hmac_sha256(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts a key of any length");
    for part in parts {
        mac.update(part);
    }
    mac.finalize().into_bytes().into()
}

#[cfg(test)]
mod tests {
    use super::{constant_time_eq, hmac_sha256};

    #[test]
    fn constant_time_eq_matches_slice_equality() {
        assert!(constant_time_eq(&[], &[]));
        assert!(constant_time_eq(&[0xA5; 32], &[0xA5; 32]));
        assert!(!constant_time_eq(&[0xA5; 32], &[0xA5; 31]));
        assert!(!constant_time_eq(&[], &[0]));
        for index in 0..32 {
            let mut other = [0xA5_u8; 32];
            other[index] ^= 1;
            assert!(!constant_time_eq(&[0xA5; 32], &other));
        }
    }

    /// RFC 4231 test cases 1 to 4 and 6 (a key longer than one SHA-256 block).
    #[test]
    fn hmac_sha256_matches_rfc_4231() {
        let long_key = [0xAA_u8; 131];
        let counting_key: Vec<u8> = (1..=25).collect();
        let cases: [(&[u8], &[u8], &str); 5] = [
            (
                &[0x0B; 20],
                b"Hi There",
                "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7",
            ),
            (
                b"Jefe",
                b"what do ya want for nothing?",
                "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843",
            ),
            (
                &[0xAA; 20],
                &[0xDD; 50],
                "773ea91e36800e46854db8ebd09181a72959098b3ef8c122d9635514ced565fe",
            ),
            (
                &counting_key,
                &[0xCD; 50],
                "82558a389a443c0ea4cc819899f2083a85f0faa3e578f8077a2e3ff46729665b",
            ),
            (
                &long_key,
                b"Test Using Larger Than Block-Size Key - Hash Key First",
                "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54",
            ),
        ];
        for (key, data, expected) in cases {
            assert_eq!(hex::encode(hmac_sha256(key, &[data])), expected);
        }
    }

    #[test]
    fn hmac_sha256_authenticates_the_concatenation_of_its_parts() {
        let key = [0x42_u8; 32];
        let whole = hmac_sha256(&key, &[b"connect:v1|session|frame"]);
        assert_eq!(
            hmac_sha256(&key, &[b"connect:v1|", b"session", b"", b"|frame"]),
            whole
        );
        assert_ne!(hmac_sha256(&key, &[b"connect:v1|session|fram"]), whole);
        assert_ne!(
            hmac_sha256(&[0x43; 32], &[b"connect:v1|session|frame"]),
            whole
        );
    }
}
