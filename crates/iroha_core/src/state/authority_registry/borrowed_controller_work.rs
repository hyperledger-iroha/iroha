//! Exact borrowed account geometry shared by original structural relations.
//!
//! This prepays source inspection, never an account validity predicate or a
//! physical allocation. It grants no account, execution, publication or
//! finality authority.

use iroha_data_model::account::{AccountId, commitment::ACCOUNT_ID_LEN};

/// Fund an account's complete geometry before a caller compares it.
///
/// An account ID is the fixed 50-byte commitment of every class, so each
/// account is one prepayment of the same size: comparing it reads no key or
/// member list. The callback retains its own typed refusal; nothing is
/// allocated.
pub(in crate::state) fn prepay_account_id<E>(
    _account: &AccountId,
    mut prepay: impl FnMut(usize) -> Result<(), E>,
) -> Result<(), E> {
    prepay(ACCOUNT_ID_LEN)
}

/// A well-formed single-key commitment with an unassigned curve byte.
/// Ownership checks can compare the ID without admitting a signing algorithm.
#[cfg(test)]
pub(in crate::state) fn unassigned_curve_account() -> AccountId {
    use iroha_data_model::account::{AccountAlgorithmError, AccountIdBytes};

    let mut bytes = iroha_test_samples::ALICE_ID.id_bytes().to_array();
    bytes[1] = 0xff;
    let account = AccountId::from_id_bytes(AccountIdBytes::parse(&bytes).unwrap());
    assert_eq!(
        account.single_key_algorithm(),
        Err(AccountAlgorithmError::UnassignedCurve(0xff))
    );
    account
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_allocations::allocations_during;
    use iroha_data_model::account::{MultisigMember, MultisigPolicy};
    use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_KEYPAIR};

    fn multisig() -> AccountId {
        AccountId::new_multisig(
            MultisigPolicy::new(
                2,
                vec![
                    MultisigMember::new(ALICE_KEYPAIR.public_key().clone(), 1).unwrap(),
                    MultisigMember::new(BOB_KEYPAIR.public_key().clone(), 2).unwrap(),
                ],
            )
            .unwrap(),
        )
    }

    #[test]
    fn unassigned_curve_fixture_changes_only_the_clear_curve_byte() {
        let account = unassigned_curve_account();
        assert_eq!(
            account.class(),
            iroha_data_model::account::AccountClass::SingleKey
        );
        assert_eq!(account.curve_id(), Some(0xff));
        assert_ne!(account, *ALICE_ID);
        let mut bytes = account.id_bytes().to_array();
        bytes[1] = ALICE_ID.curve_id().unwrap();
        assert_eq!(bytes, ALICE_ID.id_bytes().to_array());
    }

    #[test]
    fn account_work_is_one_fixed_prepayment_for_every_class() {
        let protocol = AccountId::protocol(
            iroha_data_model::account::protocol_domains::ESCROW_CUSTODY,
            &[b"borrowed controller work"],
        );
        for account in [
            ALICE_ID.clone(),
            multisig(),
            protocol,
            unassigned_curve_account(),
        ] {
            let mut total = 0;
            let mut calls = 0;
            assert_eq!(
                allocations_during(|| {
                    prepay_account_id(&account, |amount| {
                        calls += 1;
                        total += amount;
                        Ok::<_, core::convert::Infallible>(())
                    })
                    .unwrap();
                }),
                0
            );
            assert_eq!((calls, total), (1, ACCOUNT_ID_LEN));
        }
    }

    #[test]
    fn account_work_returns_the_callbacks_typed_refusal() {
        #[derive(Debug, PartialEq, Eq)]
        struct Refused(usize);
        let mut calls = 0;
        assert_eq!(
            prepay_account_id(&multisig(), |amount| {
                calls += 1;
                Err(Refused(amount))
            }),
            Err(Refused(ACCOUNT_ID_LEN))
        );
        assert_eq!(calls, 1);
    }
}
