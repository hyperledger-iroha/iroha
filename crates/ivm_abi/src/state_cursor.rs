//! Exact pointer-boundary validation for opaque durable-map cursors.
use crate::error::{VmDeferral, VmTrap};
use iroha_data_model::smart_contract::state_cursor::StateCursorV1;

use crate::{
    VMError,
    pointer_abi::{self, PointerType},
};

/// Decode one canonical cursor frame, mapping only invalid bytes to `malformed`.
///
/// # Errors
/// Returns `malformed` for an invalid cursor. When this node's allocator or a decode budget
/// around the caller stopped the decode, returns the original refusal as a deferral.
pub fn decode_cursor_frame(frame: &[u8], malformed: VmTrap) -> Result<StateCursorV1, VMError> {
    norito::core::classify_decode_attempt(|| StateCursorV1::decode_frame(frame)).map_err(|error| {
        match error.into_local_refusal() {
            Ok(original) => VMError::Deferred(VmDeferral::DecodeDeferred(original)),
            Err(_) => VMError::Trap(malformed),
        }
    })
}

/// Validate an exact NoritoBytes envelope and its canonical, key-bound cursor frame.
///
/// # Errors
/// Returns an error for a malformed envelope, cursor, or mismatched complete key schema.
pub fn validate_cursor_envelope(
    key_schema_hash: [u8; 32],
    envelope: &[u8],
) -> Result<StateCursorV1, VMError> {
    let tlv = pointer_abi::validate_tlv_bytes(envelope)?;
    if tlv.type_id != PointerType::NoritoBytes {
        return Err(VMError::Trap(VmTrap::NoritoInvalid));
    }
    let cursor = decode_cursor_frame(tlv.payload, VmTrap::NoritoInvalid)?;
    if cursor.key_schema_hash != key_schema_hash {
        return Err(VMError::Trap(VmTrap::NoritoInvalid));
    }
    Ok(cursor)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn envelope(kind: PointerType, payload: &[u8]) -> Vec<u8> {
        let mut out = (kind as u16).to_be_bytes().to_vec();
        out.push(1);
        out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        out.extend_from_slice(payload);
        out.extend_from_slice(iroha_crypto::Hash::new(payload).as_ref());
        out
    }
    #[test]
    fn rejects_mismatched_kind_and_non_cursor_envelopes() {
        let cursor = StateCursorV1 {
            instance: "local::test".into(),
            map: "balances".parse().unwrap(),
            schema_hash: [0; 32],
            key_schema_hash: [1; 32],
            last_key: "balances/00".parse().unwrap(),
        };
        let payload = cursor.encode_frame().unwrap();
        let frame = envelope(PointerType::NoritoBytes, &payload);
        assert_eq!(validate_cursor_envelope([1; 32], &frame).unwrap(), cursor);
        assert!(validate_cursor_envelope([2; 32], &frame).is_err());
        let wrong = envelope(PointerType::Blob, &payload);
        assert!(validate_cursor_envelope([1; 32], &wrong).is_err());
        let exhausted =
            norito::core::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
        assert!(matches!(
            norito::core::with_decode_limits_scope(exhausted, || {
                validate_cursor_envelope([1; 32], &frame)
            }),
            Err(VMError::Deferred(VmDeferral::DecodeDeferred(_)))
        ));
        assert!(matches!(
            decode_cursor_frame(&payload[..8], VmTrap::DecodeError),
            Err(VMError::Trap(VmTrap::DecodeError))
        ));
    }
}
