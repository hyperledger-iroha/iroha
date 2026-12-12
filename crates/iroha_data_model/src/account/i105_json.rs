//! Allocation-free canonical I105 JSON output for account identifiers.
//!
//! An ID is 50 bytes, so its literal is at most 66 symbols after the sentinel
//! (`specs/account_id_commitment.md` section 2.4). The digits are computed on
//! the stack and streamed; no scratch is allocated or charged.
use super::{AccountId, address::chain_discriminant};
use norito::json::{BoundedJsonError, JsonWriteSink};

/// Write one canonical `AccountId` JSON string without staging the literal.
pub(super) fn write_bounded(
    account: &AccountId,
    output: &mut dyn JsonWriteSink,
) -> Result<(), BoundedJsonError> {
    output.push('"')?;
    account
        .id_bytes()
        .visit_i105(chain_discriminant(), |piece| output.push_str(piece))?;
    output.push('"')
}

/// Visit canonical I105 text without staging the complete account literal.
pub(super) fn visit_key_text(
    account: &AccountId,
    visitor: impl FnMut(&str) -> Result<(), BoundedJsonError>,
) -> Result<(), BoundedJsonError> {
    account.id_bytes().visit_i105(chain_discriminant(), visitor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::{
        MultisigMember, MultisigPolicy, address::ChainDiscriminantGuard, protocol_domains,
    };
    use iroha_crypto::{Algorithm, KeyPair};

    fn keypair(seed: u8) -> KeyPair {
        KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
    }

    fn accounts() -> [AccountId; 3] {
        let members = (0..3)
            .map(|index| {
                MultisigMember::new(keypair(index + 2).public_key().clone(), 1)
                    .expect("valid multisig member")
            })
            .collect();
        [
            AccountId::new(keypair(1).public_key().clone()),
            AccountId::new_multisig(MultisigPolicy::new(2, members).expect("valid policy")),
            AccountId::protocol(protocol_domains::BOND_VAULT, &[b"field"]),
        ]
    }

    #[test]
    fn bounded_account_json_matches_ordinary_for_every_class() {
        for account in accounts() {
            for discriminant in [0x02f1, 0x0171, 0, 42] {
                let _guard = ChainDiscriminantGuard::enter(discriminant);
                let ordinary = norito::json::to_json(&account).expect("ordinary JSON");
                assert_eq!(
                    ordinary,
                    format!("\"{}\"", account.canonical_i105().unwrap())
                );
                let exact = norito::json::to_json_bounded(&account, ordinary.len())
                    .expect("exact bounded JSON serialization");
                assert_eq!(exact, ordinary);
                assert_eq!(
                    norito::json::to_json_bounded(&account, ordinary.len() - 1),
                    Err(BoundedJsonError::BodyTooLarge)
                );
            }
        }
    }

    #[test]
    fn checked_key_text_streams_without_any_allocation() {
        let _guard = ChainDiscriminantGuard::enter(0x02f1);
        let limits =
            norito::core::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
        for account in accounts() {
            let expected = account.canonical_i105().expect("canonical account literal");
            let ((result, emitted), usage) =
                norito::core::with_decode_limits_measured(limits, || {
                    let mut offset = 0;
                    let result = visit_key_text(&account, |chunk| {
                        let end = offset + chunk.len();
                        assert_eq!(expected.get(offset..end), Some(chunk));
                        offset = end;
                        Ok(())
                    });
                    (result, offset)
                });
            assert_eq!(result, Ok(()));
            assert_eq!(emitted, expected.len());
            assert_eq!(usage.total_allocated_bytes(), 0);
            assert_eq!(account.checked_json_key_scratch_bytes(), Ok(0));
        }
    }
}
