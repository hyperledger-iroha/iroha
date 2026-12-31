//! Account obligations across amendments, paid service, old orders and transfers.
//! One point lookup per affected identity suffices even when a book has many orders.
//! The bounded due index covers attempts that have no enacted book yet.
use std::collections::BTreeSet;

use iroha_data_model::governance::{
    anonymous_ballot::ParliamentBallotParametersV1, types::ProposalKind,
};

use super::*;

fn account_key(account: &AccountId) -> Result<String> {
    digest(account).map(|id| key("party", id))
}

fn transaction_key(world: &WorldTransaction<'_, '_>, account: &AccountId) -> Result<String> {
    account_row(world, "party", account)
}

// Same canonical digest as at restore. A local allocation refusal must
// defer the enclosing execution, never decide a rekey or removal.
pub(super) fn account_row(
    world: &WorldTransaction<'_, '_>,
    family: &str,
    account: &AccountId,
) -> Result<String> {
    let bytes = enc_bounded(account, "economic account", MAX_OPERATION_BYTES)
        .map_err(|error| transaction_error(world, error, R::InvalidTerms))?;
    Ok(key(family, iroha_crypto::Hash::new(bytes).into()))
}

/// Whether deleting or replacing the ID of `account` would strand an economic duty or a
/// vote: [`retained_account`], or a signed acceptance of a motion that can still take effect.
pub(in crate::smartcontracts::isi) fn kept_account(
    state: &StateTransaction<'_, '_>,
    account: &AccountId,
) -> bool {
    retained_account(&state.world, account)
        || office::keeps_nominee(&state.world, account, state.block_unix_timestamp_ms())
}

/// An open attempt binds its occupied seats and everyone its motion excludes from the
/// voters: the proposer, incumbents and nominees. Each of them signed for that role, because
/// no motion opens without the signatures of the people it newly names. Under a new ID an
/// excluded person could vote on the motion.
pub(in crate::smartcontracts::isi) fn retained_account(
    world: &WorldTransaction<'_, '_>,
    account: &AccountId,
) -> bool {
    if !world.economic_records.is_empty()
        && transaction_key(world, account)
            .map_or(true, |k| world.economic_records.get(&k).is_some())
    {
        return true;
    }
    let due = &world.parliament_anonymous_due;
    due.len() > usize::from(ParliamentBallotParametersV1::MAX_NONTERMINAL_ATTEMPTS)
        || due.iter().any(|(id, _)| {
            world.parliament_anonymous_attempts.get(id).is_none_or(|a| {
                a.attempt().id != *id
                    || matches!(a.proposal(), ProposalKind::EconomicMandate(p)
                            if p.motion.recusals.binary_search(account).is_ok()
                                || a.retains_citizenship_bond(account))
            })
        })
}

/// Exactly the dependency projection of one row. Reference counts add across
/// owners, so settling one order cannot emancipate a party to a different one.
#[derive(Default)]
pub(super) struct References(BTreeMap<AccountId, u64>);

impl References {
    fn include(&mut self, accounts: BTreeSet<AccountId>) -> Result<()> {
        for account in accounts {
            let count = self.0.entry(account).or_default();
            *count = add(*count, 1)?;
        }
        Ok(())
    }

    pub(super) fn payout(&mut self, owner: &AccountId) -> Result<()> {
        self.include(BTreeSet::from([owner.clone()]))
    }

    pub(super) fn book(&mut self, book: &Book, service: bool) -> Result<()> {
        if !is_live(book) && !service {
            return Ok(());
        }
        let m = &book.terms;
        // Once all ordinary duties end, the credit needs only its original
        // owner (indexed separately), the vault and the asset definition.
        if !service && book.live == 0 && book.totals.custody == book.totals.reserved_payouts {
            return self.include(BTreeSet::from([m.custody()]));
        }
        let mut accounts: BTreeSet<_> = m.roles().into_iter().cloned().collect();
        accounts.insert(m.custody());
        // The administrator that funded the reserve keeps the refund, even
        // after a different manager takes over the facility.
        accounts.extend(book.administrator.iter().cloned());
        if let Some(bytes) = &m.civic_policy {
            let policy: CivicPolicyV1 = read_frame(bytes)?;
            accounts.extend([
                policy.registrar.account,
                policy.auditor.account,
                policy.agenda.account,
                policy.investigation_treasury.account,
            ]);
            accounts.extend(policy.reviewers.into_iter().map(|r| r.account));
        }
        self.include(accounts)
    }

    pub(super) fn order(&mut self, loan: &Loan, original: &MandateV1) -> Result<()> {
        self.include(loan.parties(original))
    }

    pub(super) fn civic(&mut self, row: &CivicStateV1) -> Result<bool> {
        let service = row.outstanding_obligations();
        if service {
            self.include(row.retained_accounts())?;
        }
        Ok(service)
    }

    // Protocol custody is created by the enclosing operation before the first
    // cash movement. All human roles must exist before any liability is opened.
    fn require_registered(world: &impl WorldReadOnly, account: &AccountId) -> Result<()> {
        if account.class() != iroha_data_model::account::AccountClass::Protocol
            && world.accounts().get(account).is_none()
        {
            return Err(R::Unauthorized);
        }
        Ok(())
    }

    /// Stage all reference deltas alongside cash and the journal, with checked
    /// subtraction first. Never publish, repair, or silently drop a missing count.
    pub(super) fn stage(
        self,
        world: &WorldTransaction<'_, '_>,
        mut after: Self,
        writes: &mut Vec<(String, Vec<u8>)>,
        removes: &mut Vec<String>,
    ) -> Result<()> {
        let mut before = self.0;
        for id in after.0.keys() {
            before.entry(id.clone()).or_default();
        }
        for (account, old) in before {
            let new = after.0.remove(&account).unwrap_or_default();
            if old == new {
                continue;
            }
            if new > old {
                Self::require_registered(world, &account)?;
            }
            let name = transaction_key(world, &account)?;
            let count = world
                .economic_records
                .get(&name)
                .map(|raw| request_frame::<u64>(world, raw, ROW_LIMIT))
                .transpose()?
                .unwrap_or(0);
            let remaining = add(sub(count, old)?, new)?;
            if remaining == 0 {
                removes.push(name);
            } else {
                writes.push((name, encode_transaction(world, &remaining)?));
            }
        }
        Ok(())
    }

    /// Reconstruct the index from authenticated books, loans, and civic rows
    /// at restore. The enclosing census checks for missing and extra keys.
    pub(super) fn rebuild(
        self,
        world: &impl WorldReadOnly,
        counters: &mut BTreeMap<String, u64>,
    ) -> Result<()> {
        for (account, count) in self.0 {
            Self::require_registered(world, &account)?;
            if counters.insert(account_key(&account)?, count).is_some() {
                return Err(R::Conflict);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        runtime::{activate_additions_for_testing, catalog::additions::PARLIAMENT_ANONYMOUS},
        state::{State, World},
    };
    use iroha_data_model::{
        Registrable, account::Account, block::BlockHeader, prelude::Unregister,
    };
    use iroha_test_samples::{ALICE_ID, BOB_ID};

    fn owner(count: u64) -> References {
        let mut refs = References::default();
        for _ in 0..count {
            refs.include(BTreeSet::from([ALICE_ID.clone()])).unwrap();
        }
        refs
    }

    #[test]
    fn independent_obligations_hold_until_last_discharge_and_fail_closed_on_corruption() {
        let world = World::with([], [Account::new(ALICE_ID.clone()).build(&ALICE_ID)], []);
        activate_additions_for_testing(&world, PARLIAMENT_ANONYMOUS.module).unwrap();
        activate_additions_for_testing(&world, PARLIAMENT_ECONOMICS.module).unwrap();
        let state = State::new_for_testing(
            world,
            crate::kura::Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
        );
        let mut block = state.block(BlockHeader::new(
            std::num::NonZeroU64::new(1).unwrap(),
            None,
            None,
            1000,
            0,
        ));
        let mut tx = block.transaction();
        let mut writes = Vec::new();
        let mut removes = Vec::new();
        let mut absent = References::default();
        absent.include(BTreeSet::from([BOB_ID.clone()])).unwrap();
        assert_eq!(
            owner(0).stage(&tx.world, absent, &mut writes, &mut removes),
            Err(R::Unauthorized)
        );
        assert_eq!(
            owner(1).stage(&tx.world, owner(0), &mut writes, &mut removes),
            Err(R::Limit)
        );
        assert!(tx.world.economic_records.is_empty());
        assert!(writes.is_empty() && removes.is_empty());
        let name = account_key(&ALICE_ID).unwrap();
        assert_eq!(transaction_key(&tx.world, &ALICE_ID).unwrap(), name);
        for (old, new) in [(0, 2), (1, 0), (1, 0)] {
            let mut writes = Vec::new();
            let mut removes = Vec::new();
            owner(old)
                .stage(&tx.world, owner(new), &mut writes, &mut removes)
                .unwrap();
            for (k, v) in writes {
                tx.world.economic_records.insert(k, v);
            }
            for k in removes {
                tx.world.economic_records.remove(k);
            }
            assert!(!retained_account(&tx.world, &BOB_ID));
            if let Some(raw) = tx.world.economic_records.get(&name) {
                let count = decode::<u64>(raw).unwrap();
                assert_eq!(count, if old == 0 { 2 } else { 1 });
                let mut rebuilt = BTreeMap::new();
                owner(count).rebuild(&*tx.world, &mut rebuilt).unwrap();
                assert_eq!(rebuilt.get(&name), Some(&count));
                assert!(retained_account(&tx.world, &ALICE_ID));
                let error = Unregister::account(ALICE_ID.clone())
                    .execute(&ALICE_ID, &mut tx)
                    .unwrap_err();
                assert!(error.to_string().contains("economic obligation"));
                assert!(tx.world.accounts().get(&ALICE_ID).is_some());
            }
        }
        assert!(!retained_account(&tx.world, &ALICE_ID));
        tx.world
            .economic_records
            .insert(name.clone(), encode(&u64::MAX).unwrap());
        assert_eq!(
            owner(0).stage(&tx.world, owner(1), &mut writes, &mut removes),
            Err(R::Overflow)
        );
        tx.world.economic_records.insert(name, vec![0xff]);
        assert!(retained_account(&tx.world, &ALICE_ID));
        assert!(
            owner(1)
                .stage(&tx.world, owner(0), &mut writes, &mut removes)
                .is_err()
        );
        assert!(writes.is_empty() && removes.is_empty());
    }

    #[test]
    fn discharge_releases_the_original_administrator_but_service_retains_the_officers() {
        let m = sample_mandate();
        let mut book = Book::new(&m).unwrap();
        let mut unstarted = References::default();
        unstarted.book(&book, false).unwrap();
        assert!(unstarted.0.is_empty());
        let mut pending = References::default();
        pending.book(&book, true).unwrap();
        for officer in m.roles() {
            assert_eq!(pending.0.get(officer), Some(&1));
        }
        assert!(pending.0.contains_key(&m.custody()));
        book.administrator = Some(ALICE_ID.clone());
        book.totals.administration = m.limits.administration;
        book.totals.custody = book.totals.administration;
        let mut funded = References::default();
        funded.book(&book, false).unwrap();
        assert!(funded.0.contains_key(&ALICE_ID));
        assert!(funded.0.contains_key(&m.manager));
    }
}
