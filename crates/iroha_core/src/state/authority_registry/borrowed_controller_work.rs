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
    fn account_work_is_one_fixed_prepayment_for_every_class() {
        let protocol = AccountId::protocol(
            iroha_data_model::account::protocol_domains::ESCROW_CUSTODY,
            &[b"borrowed controller work"],
        );
        for account in [ALICE_ID.clone(), multisig(), protocol] {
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
