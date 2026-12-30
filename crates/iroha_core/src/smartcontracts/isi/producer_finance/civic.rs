//! Civic obligations live with the facility, including after admission closes.
//! The caller commits the returned state, receipt and cash leg in one transaction.
use iroha_data_model::{
    account::AccountId,
    governance::economics::{
        RefusalV1 as R,
        civic::{
            CivicActionV1 as Action, CivicReceiptV1, MAX_CIVIC_COMMAND_BYTES, PetitionStepV1,
            ServiceActionV1,
        },
        frame,
    },
};

use super::{Attempt, book::Book, records::input};
use crate::{governance::economic_participation::CivicStateV1, state::StateTransaction};

/// Only a new grant can create the installation. A zero balance does not
/// imply an empty history of disclosures, decisions or withdrawn subscriptions.
pub(super) fn initial(book: &Book) -> Attempt<Option<CivicStateV1>> {
    let stored = book
        .terms
        .civic_policy
        .as_deref()
        .map(input)
        .transpose()?
        .map(CivicStateV1::new)
        .transpose()?;
    check(book, stored.as_ref())?;
    Ok(stored)
}

/// Retain the exact policy and its segregated funds across changes of manager.
pub(super) fn check(book: &Book, stored: Option<&CivicStateV1>) -> Result<(), R> {
    match (&book.terms.civic_policy, stored) {
        (None, None) if book.civic_balance == 0 => Ok(()),
        (Some(bytes), Some(civic)) => {
            if civic.policy().escrow != book.terms.custody() || &frame(civic.policy())? != bytes {
                return Err(R::Conflict);
            }
            civic.validate()?;
            if civic.escrow_balance()? != book.civic_balance {
                return Err(R::Evidence);
            }
            Ok(())
        }
        _ => Err(R::Evidence),
    }
}

/// Keep independent remedies, release of holds and completion of funded
/// proceedings available under their original terms. A first-instance hearing
/// would reserve new funds. After closure only independent review can compel it.
fn requires_admission(action: &Action) -> bool {
    use {PetitionStepV1 as Petition, ServiceActionV1 as Service};
    match action {
        Action::Accredit(_)
        | Action::Confirm(_)
        | Action::FundInvestigations(_)
        | Action::Subscribe(_)
        | Action::ApplyForBacking => true,
        Action::Petition(command) => match &command.step {
            Petition::File(_) | Petition::Support | Petition::Defer(_) | Petition::Hear => true,
            Petition::Refuse(_)
            | Petition::Appeal(_)
            | Petition::OrderHearing(_)
            | Petition::Publish(_)
            | Petition::AttestAvailable(_)
            | Petition::Close(_) => false,
        },
        Action::Service(step) => match step {
            Service::Fund | Service::Enroll => true,
            // Invitations and their compensation draw only on the prepaid
            // schedule, including any advance owed before declaring availability.
            Service::ReceiveAdvance
            | Service::Available
            | Service::Decline
            | Service::Seal
            | Service::Attend(_)
            | Service::Leave(_)
            | Service::Complete(_)
            | Service::Reimburse
            | Service::Refund
            | Service::Purge => false,
        },
        Action::RecordDraw
        | Action::SubstitutePersonalBond
        | Action::ReturnSubscription
        | Action::ReleasePersonalBond
        | Action::CancelReview(_) => false,
    }
}

/// Execute a bounded command against the persisted installation and verified
/// block history. No balance is published before all checks have passed.
pub(super) fn apply(
    state: &StateTransaction<'_, '_>,
    book: &mut Book,
    signer: &AccountId,
    height: u64,
    bytes: &[u8],
    previous: Option<CivicStateV1>,
) -> Attempt<(CivicStateV1, CivicReceiptV1)> {
    if height != state.block_height() {
        return Err(R::Stale.into());
    }
    // Keep the narrower civic envelope. The common reader preserves a
    // caller's local resource refusal as a retryable execution attempt.
    if bytes.len() > MAX_CIVIC_COMMAND_BYTES {
        return Err(R::Limit.into());
    }
    let action: Action = input(bytes)?;
    if height < book.terms.starts || (!book.admits(height) && requires_admission(&action)) {
        return Err(R::Closed.into());
    }
    check(book, previous.as_ref())?;
    let mut civic = previous.ok_or(R::Closed)?;
    let receipt = civic.apply(signer, state, action)?;
    civic.validate()?;
    let balance = civic.escrow_balance()?;
    // Gross custody already contains the opening civic escrow. Preview the
    // replacement before exposing it to the caller's cash reconciliation.
    book.totals
        .custody
        .checked_sub(book.civic_balance)
        .ok_or(R::Evidence)?
        .checked_add(balance)
        .ok_or(R::Overflow)?;
    book.civic_balance = balance;
    Ok((civic, receipt))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        execution_attempt::{ExecutionAttemptError, expect_completed_rejection},
        kura::Kura,
        query::store::LiveQueryStore,
        state::{State, World},
    };
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::{
        block::BlockHeader,
        governance::economics::{
            authority::EconomicActionV1,
            civic::{
                AccreditationV1, CivicPolicyV1, CivicTransferV1, OfficerV1, PetitionCommandV1,
                PetitionStepV1 as Petition, ServiceActionV1 as Service,
            },
            sample_mandate,
        },
    };
    use iroha_primitives::nonzero;

    fn officer(n: u8) -> OfficerV1 {
        let pair = KeyPair::try_from_seed(vec![n; 32], Algorithm::Ed25519).unwrap();
        OfficerV1 {
            account: AccountId::new(pair.public_key().clone()),
            group: [n; 32],
        }
    }

    fn installation() -> (Book, CivicStateV1) {
        let mut terms = sample_mandate();
        terms.starts = 1;
        terms.review = 1;
        terms.expires = 1;
        let mut reviewers = vec![officer(24), officer(25)];
        reviewers.sort_by(|a, b| a.account.cmp(&b.account));
        let policy = CivicPolicyV1 {
            escrow: terms.custody(),
            registrar: officer(21),
            auditor: officer(22),
            agenda: officer(23),
            reviewers,
            review_quorum: 2,
            threshold: 2,
            filing_interval: 2,
            decision_blocks: 4,
            max_deferrals: 1,
            appeal_blocks: 3,
            investigation_cost: 5,
            procedure: [27; 32],
            experiment: None,
        };
        terms.civic_policy = Some(frame(&policy).unwrap());
        let book = Book::new(&terms).unwrap();
        let stored = initial(&book).unwrap().unwrap();
        (book, stored)
    }

    #[test]
    fn policy_and_history_cannot_disappear_or_change_at_zero_balance() {
        let (mut book, civic) = installation();
        assert_eq!(check(&book, None), Err(R::Evidence));
        let mut other = civic.policy().clone();
        other.threshold += 1;
        assert_eq!(
            check(&book, Some(&CivicStateV1::new(other).unwrap())),
            Err(R::Conflict)
        );
        book.civic_balance = 1;
        assert_eq!(check(&book, Some(&civic)), Err(R::Evidence));
        book.terms.civic_policy = None;
        assert_eq!(
            initial(&book).map_err(expect_completed_rejection),
            Err(R::Evidence)
        );
        book.civic_balance = 0;
        assert_eq!(initial(&book).map_err(expect_completed_rejection), Ok(None));
        assert_eq!(check(&book, Some(&civic)), Err(R::Evidence));
    }

    #[test]
    fn frozen_commitments_survive_but_new_risk_stops() {
        let petition = |step| {
            Action::Petition(PetitionCommandV1 {
                case: [1; 32],
                step,
            })
        };
        for action in [
            Action::Subscribe(1),
            Action::ApplyForBacking,
            Action::FundInvestigations(1),
            Action::Service(Service::Fund),
            Action::Service(Service::Enroll),
            petition(Petition::Support),
            petition(Petition::Defer([1; 32])),
            petition(Petition::Hear),
        ] {
            assert!(requires_admission(&action));
        }
        for action in [
            Action::SubstitutePersonalBond,
            Action::RecordDraw,
            Action::ReturnSubscription,
            Action::ReleasePersonalBond,
            Action::Service(Service::Reimburse),
            Action::Service(Service::Refund),
            Action::Service(Service::Leave(false)),
            Action::Service(Service::Purge),
            petition(Petition::Refuse([1; 32])),
            petition(Petition::Appeal([1; 32])),
            petition(Petition::OrderHearing([1; 32])),
            petition(Petition::Close([1; 32])),
        ] {
            assert!(!requires_admission(&action));
        }
    }

    #[test]
    fn civic_escrow_is_separate_and_requires_a_bounded_authorized_transaction() {
        let state = State::new(
            World::default(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, 0, 0));
        let tx = block.transaction();
        let (mut book, civic) = installation();
        let registrar = civic.policy().registrar.account.clone();
        let auditor = civic.policy().auditor.account.clone();
        let holder = officer(30);
        let payer = holder.account.clone();
        let row = AccreditationV1 {
            holder,
            subject: [31; 32],
            evidence: [32; 32],
            service_eligible: false,
            completed_services: 0,
            delegate: None,
            valid_through: 5,
        };
        let register = frame(&Action::Accredit(row.clone())).unwrap();
        let confirm = frame(&Action::Confirm(row)).unwrap();
        let cash = frame(&Action::FundInvestigations(12)).unwrap();
        let narrow = norito::DecodeLimits::new(usize::MAX, 0, usize::MAX, usize::MAX, 128);
        assert!(matches!(
            norito::core::with_decode_limits_scope(narrow, || initial(&book)),
            Err(ExecutionAttemptError::Deferred(_))
        ));
        assert!(matches!(
            norito::core::with_decode_limits_scope(narrow, || {
                apply(
                    &tx,
                    &mut book,
                    &registrar,
                    1,
                    &register,
                    Some(civic.clone()),
                )
            }),
            Err(ExecutionAttemptError::Deferred(_))
        ));
        assert_eq!(book.civic_balance, 0);
        let mut malformed = register.clone();
        malformed.push(0);
        assert_eq!(
            apply(
                &tx,
                &mut book,
                &registrar,
                1,
                &malformed,
                Some(civic.clone())
            )
            .map_err(expect_completed_rejection),
            Err(R::InvalidTerms)
        );
        assert_eq!(
            apply(&tx, &mut book, &registrar, 1, &register, None)
                .map_err(expect_completed_rejection),
            Err(R::Evidence)
        );
        assert_eq!(
            apply(
                &tx,
                &mut book,
                &registrar,
                2,
                &register,
                Some(civic.clone())
            )
            .map_err(expect_completed_rejection),
            Err(R::Stale)
        );
        assert_eq!(
            apply(
                &tx,
                &mut book,
                &registrar,
                1,
                &vec![0; MAX_CIVIC_COMMAND_BYTES + 1],
                Some(civic.clone())
            )
            .map_err(expect_completed_rejection),
            Err(R::Limit)
        );
        assert_eq!(
            apply(&tx, &mut book, &payer, 1, &register, Some(civic.clone()))
                .map_err(expect_completed_rejection),
            Err(R::Unauthorized)
        );
        let (pending, _) = apply(&tx, &mut book, &registrar, 1, &register, Some(civic)).unwrap();
        let (approved, _) =
            apply(&tx, &mut book, &auditor, 1, &confirm, Some(pending.clone())).unwrap();
        book.totals.custody = u64::MAX;
        assert_eq!(
            apply(&tx, &mut book, &payer, 1, &cash, Some(approved.clone()))
                .map_err(expect_completed_rejection),
            Err(R::Overflow)
        );
        assert_eq!(book.civic_balance, 0);
        book.totals.custody = 20;
        let prior = book.totals;
        let (funded, receipt) = apply(&tx, &mut book, &payer, 1, &cash, Some(approved)).unwrap();
        assert_eq!(
            receipt.transfer,
            Some(CivicTransferV1 {
                from: payer.clone(),
                to: book.terms.custody(),
                amount: 12
            })
        );
        assert_eq!(book.totals, prior);
        assert_eq!(book.civic_balance, 12);
        check(&book, Some(&funded)).unwrap();
        // Replacing the opening 12 by 13 adds only one to gross custody.
        book.totals.custody = u64::MAX - 1;
        let one = frame(&Action::FundInvestigations(1)).unwrap();
        let (settled, _) = apply(&tx, &mut book, &payer, 1, &one, Some(funded)).unwrap();
        assert_eq!(book.civic_balance, 13);
        check(&book, Some(&settled)).unwrap();

        // A separate unconfirmed disclosure can always be withdrawn.
        let (mut inactive, _) = installation();
        let cancel = frame(&Action::CancelReview(payer.clone())).unwrap();
        for status in [EconomicActionV1::Suspend, EconomicActionV1::Terminate] {
            inactive.action = status;
            assert_eq!(
                apply(
                    &tx,
                    &mut inactive,
                    &auditor,
                    1,
                    &confirm,
                    Some(pending.clone())
                )
                .map_err(expect_completed_rejection),
                Err(R::Closed)
            );
            let (_, receipt) = apply(
                &tx,
                &mut inactive,
                &payer,
                1,
                &cancel,
                Some(pending.clone()),
            )
            .unwrap();
            assert!(receipt.transfer.is_none());
        }
        drop(tx);
        drop(block);
        inactive.action = EconomicActionV1::Grant;
        let mut later = state.block(BlockHeader::new(nonzero!(2_u64), None, None, 1, 0));
        let tx = later.transaction();
        assert_eq!(
            apply(
                &tx,
                &mut inactive,
                &auditor,
                2,
                &confirm,
                Some(pending.clone())
            )
            .map_err(expect_completed_rejection),
            Err(R::Closed)
        );
        let (_, receipt) = apply(&tx, &mut inactive, &payer, 2, &cancel, Some(pending)).unwrap();
        assert_eq!(receipt.height, 2);
        assert!(receipt.transfer.is_none());
    }
}
