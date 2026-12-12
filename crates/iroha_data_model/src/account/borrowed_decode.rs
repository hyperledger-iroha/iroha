//! Allocation-free canonical account validation.
//!
//! The original enclosing decoder owns framing, layout and cumulative controls.
//! An account payload is the `Vec<u8>` payload of the 50 ID bytes
//! (`specs/account_id_commitment.md` section 2.3): the counted bytes are
//! borrowed in place and parsed; nothing is allocated.

use norito::core::{self as ncore, Error};

use super::AccountIdBytes;

/// Check the exact native account payload without creating an owned account.
/// Native field/sequence/depth gates and the caller's original counter scope remain active.
pub(crate) fn validate(bytes: &[u8]) -> Result<(), Error> {
    ncore::with_decode_depth_scope(|| {
        ncore::with_payload_ctx(bytes, || {
            let (id, used) = <&[u8] as ncore::DecodeFromSlice>::decode_from_slice(bytes)?;
            if used != bytes.len() {
                return Err(Error::LengthMismatch);
            }
            AccountIdBytes::parse(id).map_err(|error| Error::InvalidValue {
                context: error.code(),
            })?;
            ncore::note_payload_access(bytes, used);
            Ok(())
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::AccountId;
    use iroha_crypto::{Algorithm, KeyPair};

    #[test]
    fn validates_exactly_one_id_payload() {
        let account = AccountId::new(
            KeyPair::from_seed(vec![7; 32], Algorithm::Ed25519)
                .public_key()
                .clone(),
        );
        let bytes = norito::codec::Encode::encode(&account);
        assert_eq!(bytes.len(), 58);
        assert!(validate(&bytes).is_ok());
        for cut in 0..bytes.len() {
            assert!(validate(&bytes[..cut]).is_err(), "{cut}");
        }
        let mut suffix = bytes.clone();
        suffix.push(0);
        assert!(validate(&suffix).is_err());
        // A retired single-key controller (tag 0) is not an ID payload.
        let mut retired = bytes;
        retired[8] = 0x02;
        assert!(matches!(
            validate(&retired),
            Err(Error::InvalidValue {
                context: "ERR_INVALID_NORM_VERSION"
            })
        ));
    }
}
