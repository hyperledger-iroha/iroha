//! A completed obligation may leave an exact cash credit in custody. Credits
//! belong to one account in one facility and survive amendments and sunset.
//! Only the execution path observes receiving limits. Replay reconstructs each
//! credit from its original authorized leg, never from a user-supplied payee.

use super::*;
use crate::smartcontracts::isi::asset::isi::AssetTransferDirection;
use iroha_data_model::isi::error::{AssetTransferAdmissionError, MathError};

/// Segregate private payments even after the civic docket is purged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::producer_finance::PayoutV1")]
pub(super) struct Payout {
    pub(super) financial: u64,
    pub(super) civic: u64,
}

impl Payout {
    pub(super) fn total(self) -> Result<u64> {
        add(self.financial, self.civic)
    }
}

pub(super) fn payout_id(facility: Id, owner: &AccountId) -> Result<Id> {
    digest(&(facility, owner.clone()))
}

/// Return the original recipient's unpaid balance, including restricted
/// income. Only disclose this amount to the authenticated owner.
///
/// # Errors
/// Rejects malformed, empty or overflowing records.
pub fn claimable(world: &impl WorldReadOnly, facility: Id, owner: &AccountId) -> Result<u64> {
    match read::<Payout>(world, "payout", payout_id(facility, owner)?)? {
        Some(row) => match row.total()? {
            0 => Err(R::Evidence),
            n => Ok(n),
        },
        None => Ok(0),
    }
}

/// At most the recipients affected by one operation, even with many creditors.
#[derive(Default)]
pub(super) struct Changes(BTreeMap<AccountId, (Payout, Payout)>);

impl Changes {
    fn balance(
        &mut self,
        owner: &AccountId,
        read: &impl Fn(&AccountId) -> Result<Payout>,
    ) -> Result<&mut Payout> {
        use std::collections::btree_map::Entry;
        if owner.class() == AccountClass::Protocol {
            return Err(R::Unauthorized);
        }
        let pair = match self.0.entry(owner.clone()) {
            Entry::Vacant(slot) => {
                let prior = read(owner)?;
                slot.insert((prior, prior))
            }
            Entry::Occupied(slot) => slot.into_mut(),
        };
        Ok(&mut pair.1)
    }

    /// Replace only an eligible *whole* leg. A supplier must actually
    /// receive the agreed consideration before a start or release succeeds.
    pub(super) fn settle(
        &mut self,
        book: &mut Book,
        op: &OperationV1,
        signer: &AccountId,
        legs: &mut [Cash],
        read: impl Fn(&AccountId) -> Result<Payout>,
        blocked: impl Fn(&[Cash], &AccountId, u64) -> Result<bool>,
    ) -> Result<()> {
        use ActionV1::*;
        if let ClaimReserved(n) = op.action {
            if n == 0 || !matches!(legs, [Cash::Pay(to, amount)] if to == signer && *amount == n) {
                return Err(R::InvalidTerms);
            }
            let row = self.balance(signer, &read)?;
            // A signed request has no redirect or choice of funding source.
            let financial = n.min(row.financial);
            let private = n - financial;
            row.civic = sub(row.civic, private)?;
            row.financial -= financial;
            book.civic_reserved = sub(book.civic_reserved, private)?;
            book.totals.reserved_payouts = sub(book.totals.reserved_payouts, n)?;
            return Ok(());
        }
        let civic = matches!(op.action, Civic(_));
        // The reducer distinguishes advances from earned civic payments.
        // Do not decode a second request or infer its purpose from the payee.
        let income = civic || matches!(op.action, Repay(_) | PayFee | WriteOff(_) | Recover { .. });
        for index in 0..legs.len() {
            let (recipient, amount) = match &legs[index] {
                Cash::Refund(to, n) => (to, *n),
                Cash::Pay(to, n) if income => (to, *n),
                _ => continue,
            };
            if amount == 0 || !blocked(&legs[..index], recipient, amount)? {
                continue;
            }
            let row = self.balance(recipient, &read)?;
            if civic {
                row.civic = add(row.civic, amount)?;
                book.civic_reserved = add(book.civic_reserved, amount)?;
            } else {
                row.financial = add(row.financial, amount)?;
            }
            book.totals.reserved_payouts = add(book.totals.reserved_payouts, amount)?;
            legs[index] = Cash::Reserved(recipient.clone(), amount);
        }
        Ok(())
    }

    pub(super) fn stage(
        self,
        world: &WorldTransaction<'_, '_>,
        facility: Id,
        before: &mut References,
        after: &mut References,
        writes: &mut Vec<(String, Vec<u8>)>,
        removes: &mut Vec<String>,
    ) -> Result<()> {
        for (owner, (prior, next)) in self.0 {
            let name = key("payout", transaction_id(world, facility, &owner)?);
            if prior.total()? != 0 {
                before.payout(&owner)?;
            }
            if next.total()? == 0 {
                removes.push(name);
            } else {
                after.payout(&owner)?;
                writes.push((name, encode_transaction(world, &next)?));
            }
        }
        Ok(())
    }

    pub(super) fn commit(self, balances: &mut BTreeMap<AccountId, Payout>) {
        for (owner, (_, row)) in self.0 {
            if row == Payout::default() {
                balances.remove(&owner);
            } else {
                balances.insert(owner, row);
            }
        }
    }
}

fn transaction_id(world: &WorldTransaction<'_, '_>, facility: Id, owner: &AccountId) -> Result<Id> {
    let pair = (facility, owner.clone());
    let bytes = enc_bounded(&pair, "economic payout", MAX_OPERATION_BYTES)
        .map_err(|e| transaction_error(world, e, R::Evidence))?;
    Ok(iroha_crypto::Hash::new(bytes).into())
}

pub(super) fn balance(
    world: &WorldTransaction<'_, '_>,
    facility: Id,
    owner: &AccountId,
) -> Result<Payout> {
    let id = transaction_id(world, facility, owner)?;
    match read_transaction::<Payout>(world, "payout", id)? {
        Some(row) if row.total()? == 0 => Err(R::Evidence),
        Some(row) => Ok(row),
        None => Ok(Payout::default()),
    }
}

/// Check the exact post-credit balance, including prior successful legs to
/// this person. The enclosing transfer still enforces all normal controls.
/// A failed debit, a bad record or an execution deferral is never a credit.
pub(super) fn blocked(
    state: &StateTransaction<'_, '_>,
    m: &MandateV1,
    signer: &AccountId,
    prior: &[Cash],
    owner: &AccountId,
    amount: u64,
) -> Result<bool> {
    use crate::state::asset_uid::{self, MovementActivity};
    let world = &*state.world;
    let asset = |account: &AccountId| AssetId::new(m.currency.asset.clone(), account.clone());
    let id = asset(owner);
    let vault = asset(&m.custody());
    let credit = quantity(amount, m.currency.scale)?;
    let denied = crate::smartcontracts::isi::asset::isi::economic_payment_denied(
        state, &vault, &id, &credit,
    )
    .map_err(|_| R::Evidence)?;
    use crate::state::asset_uid_enrollment::{self as enrollment, BeneficialEnrollment};
    if enrollment::enrollment_with_owner(world, id.definition(), Some(world))
        .map_err(|_| R::Evidence)?
        .is_some()
    {
        // An invalid vault or a corrupt enrollment is an execution failure.
        // Only a valid observation of an ineligible recipient can defer income.
        enrollment::require_active_beneficial_with_owner(world, &vault, Some(world))
            .map_err(|_| R::Evidence)?;
        let status = enrollment::beneficial_with_owner(world, id.definition(), owner, Some(world))
            .map_err(|_| R::Evidence)?;
        if !matches!(
            status,
            Some(
                BeneficialEnrollment::Retail
                    | BeneficialEnrollment::Fi { enabled: true }
                    | BeneficialEnrollment::System { enabled: true }
            )
        ) {
            return Ok(true);
        }
    }
    if denied {
        return Ok(true);
    }
    let units = |n| quantity(n, m.currency.scale);
    let mut balance = world
        .assets
        .get(&id)
        .map_or_else(Quantity::zero, |v| v.as_ref().clone());
    // Every preceding transfer matters for an identity shared across wallets.
    // A withholding makes no transfer. Retirement can only debit the protocol
    // vault, outside the beneficiary's personal holdings.
    let mut transfers = Vec::with_capacity(prior.len() + 1);
    for leg in prior {
        match leg {
            Cash::Lock(n) => {
                let debit = units(*n)?;
                if owner == signer {
                    balance = balance.checked_sub(&debit).map_err(|_| R::Limit)?;
                }
                transfers.push((
                    asset(signer),
                    vault.clone(),
                    debit,
                    MovementActivity::Payment,
                ));
            }
            Cash::Pay(to, n) | Cash::Advance(to, n) | Cash::Refund(to, n) => {
                let paid = units(*n)?;
                if to == owner {
                    balance = balance.checked_add(&paid).map_err(|_| R::Overflow)?;
                }
                transfers.push((
                    vault.clone(),
                    asset(to),
                    paid,
                    MovementActivity::RetainedCustody,
                ));
            }
            Cash::Reserved(..) | Cash::Retire(_) => {}
            // A mint is never an input to an obligation payable from custody.
            Cash::Issue(..) => return Err(R::Evidence),
        }
    }
    let next = balance.checked_add(&credit).map_err(|_| R::Overflow)?;
    transfers.push((
        vault,
        id.clone(),
        credit.clone(),
        MovementActivity::RetainedCustody,
    ));
    let movements: Vec<_> = transfers
        .iter()
        .map(
            |(source, destination, amount, activity)| asset_uid::Movement {
                source,
                destination,
                amount,
                activity: *activity,
            },
        )
        .collect();
    match world
        .ensure_numeric_asset_transfer_availability(&id, &credit, AssetTransferDirection::Incoming)
        .and_then(|()| world.ensure_numeric_asset_holding_limit(&id, &next))
        .and_then(|()| {
            asset_uid::precheck_movements(state, &movements, state.block_unix_timestamp_ms())
        }) {
        // Projection cannot authorize a debit. Preserve the native error
        // (including a missing asset) when the debit itself cannot settle.
        Ok(()) | Err(Error::Math(MathError::NotEnoughQuantity)) => Ok(false),
        Err(Error::AssetTransferAdmission(
            AssetTransferAdmissionError::IncomingDisabled(_)
            | AssetTransferAdmissionError::HoldingLimitExceeded(_),
        )) => Ok(true),
        Err(_) => Err(R::Evidence),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::World;
    use iroha_data_model::NetworkId;

    fn request(m: &MandateV1, prior: u64, action: ActionV1) -> OperationV1 {
        OperationV1 {
            facility: m.facility,
            business: m.facility,
            mandate: m.id().unwrap(),
            operation: [u8::try_from(prior + 1).unwrap(); 32],
            prior,
            action,
        }
    }

    #[test]
    fn c2_an_advance_requires_a_successful_transfer_before_availability() {
        let m = sample_mandate();
        let mut b = Book::new(&m).unwrap();
        let member = m.manager.clone();
        let mut cash = [Cash::Advance(member.clone(), 23)];
        let mut changes = Changes::default();
        let advance = CivicActionV1::Service(ServiceActionV1::ReceiveAdvance);
        let op = request(&m, 0, ActionV1::Civic(frame(&advance).unwrap()));
        changes
            .settle(
                &mut b,
                &op,
                &member,
                &mut cash,
                |_| panic!("no claim can replace the advance"),
                |_, _, _| Ok(true),
            )
            .unwrap();
        assert!(changes.0.is_empty());
        assert_eq!(b.totals.reserved_payouts, 0);
        assert_eq!(cash, [Cash::Advance(member, 23)]);
    }

    #[test]
    fn i17_earmarked_payouts_are_separate_from_administration_and_private_escrow() {
        let m = sample_mandate();
        let mut b = Book::new(&m).unwrap();
        let owner = m.manager.clone();
        let mut credits = BTreeMap::new();
        let mut draft = Changes::default();
        let mut legs = [
            Cash::Refund(owner.clone(), 40),
            Cash::Refund(owner.clone(), 12),
        ];
        b.totals.custody = 52;
        draft
            .settle(
                &mut b,
                &request(&m, 0, ActionV1::Expire),
                &owner,
                &mut legs,
                |_| Ok(Payout::default()),
                |_, _, _| Ok(true),
            )
            .unwrap();
        assert_eq!(
            legs,
            [
                Cash::Reserved(owner.clone(), 40),
                Cash::Reserved(owner.clone(), 12)
            ]
        );
        account_cash(&mut b, &legs).unwrap();
        draft.commit(&mut credits);
        assert_eq!(credits[&owner].financial, 52);
        let mut draft = Changes::default();
        let mut civic = [Cash::Pay(owner.clone(), 23)];
        b.totals.custody = 75;
        draft
            .settle(
                &mut b,
                &request(
                    &m,
                    1,
                    ActionV1::Civic(
                        frame(&CivicActionV1::Service(ServiceActionV1::Reimburse)).unwrap(),
                    ),
                ),
                &owner,
                &mut civic,
                |a| Ok(credits[a]),
                |_, _, _| Ok(true),
            )
            .unwrap();
        account_cash(&mut b, &civic).unwrap();
        draft.commit(&mut credits);
        assert_eq!(credits[&owner].total(), Ok(75));
        assert_eq!(financial_totals(&b).unwrap().custody, 52);
        assert_eq!(financial_totals(&b).unwrap().reserved_payouts, 52);
        assert_eq!(b.totals.reserved_payouts, 75);
        let mut damaged = b.clone();
        damaged.totals.custody -= 1;
        assert!(damaged.validate().is_err());
        assert!(account_cash(&mut damaged, &[]).is_err());
        let mut wrong = b.clone();
        wrong.civic_reserved = 76;
        assert!(wrong.validate().is_err());
        let mut draft = Changes::default();
        let mut claim = [Cash::Pay(owner.clone(), 60)];
        draft
            .settle(
                &mut b,
                &request(&m, 2, ActionV1::ClaimReserved(60)),
                &owner,
                &mut claim,
                |a| Ok(credits[a]),
                |_, _, _| panic!("claim cannot be reserved again"),
            )
            .unwrap();
        account_cash(&mut b, &claim).unwrap();
        draft.commit(&mut credits);
        assert_eq!(
            credits[&owner],
            Payout {
                financial: 0,
                civic: 15
            }
        );
        assert_eq!(
            (
                b.totals.custody,
                b.civic_reserved,
                b.totals.reserved_payouts
            ),
            (15, 15, 15)
        );
        assert_eq!(financial_totals(&b).unwrap(), TotalsV1::default());
        assert!(is_live(&b));
        assert_eq!(
            Payout {
                financial: u64::MAX,
                civic: 1
            }
            .total(),
            Err(R::Overflow)
        );
    }

    #[test]
    fn i17_replay_derives_the_reserved_owner_and_rejects_modified_legs() {
        let world = World::default();
        let view = world.view();
        let m = sample_mandate();
        let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            iroha_crypto::Hash::prehashed(m.root),
        ));
        let mut replay = journal::Replay::new(&m, m.starts).unwrap();
        let mut b = Book::new(&m).unwrap();
        let mut credits = BTreeMap::new();
        for (i, action) in [
            ActionV1::FundAdministration,
            ActionV1::CloseAdministration,
            ActionV1::ClaimReserved(1),
            ActionV1::ClaimReserved(m.limits.administration - 1),
        ]
        .into_iter()
        .enumerate()
        {
            let op = request(&m, b.revision, action);
            let mut changes = Changes::default();
            let height = if i == 0 { m.starts } else { m.expires + 1 };
            let actual = journal::apply_with_payouts(
                &mut b,
                &m,
                &m.manager,
                &op,
                None,
                (height, journal::CivicStep::default()),
                |book, legs| {
                    changes.settle(
                        book,
                        &op,
                        &m.manager,
                        legs,
                        |owner| Ok(credits.get(owner).copied().unwrap_or_default()),
                        |_, _, _| Ok(true),
                    )
                },
            )
            .unwrap();
            changes.commit(&mut credits);
            let entry = Entry {
                active: m.id().unwrap(),
                signer: m.manager.clone(),
                request: op,
                cash: actual.cash,
                observation: None,
            };
            let mut forged = entry.clone();
            forged.cash = vec![Cash::Reserved(m.auditor.clone(), 1)];
            assert!(
                replay
                    .verify(&view, &network, &m, &forged, &actual.receipt)
                    .is_err()
            );
            if i == 1 {
                assert_eq!(
                    entry.cash,
                    vec![Cash::Reserved(m.manager.clone(), m.limits.administration)]
                );
                for alteration in [
                    Cash::Reserved(m.manager.clone(), m.limits.administration - 1),
                    Cash::Reserved(m.auditor.clone(), m.limits.administration),
                    Cash::Refund(m.manager.clone(), m.limits.administration),
                ] {
                    forged.cash = vec![alteration];
                    assert!(
                        replay
                            .verify(&view, &network, &m, &forged, &actual.receipt)
                            .is_err()
                    );
                }
            }
            replay
                .verify(&view, &network, &m, &entry, &actual.receipt)
                .unwrap();
            assert_eq!(replay.payouts, credits);
            assert_eq!(replay.book, b);
            assert!(
                replay
                    .verify(&view, &network, &m, &entry, &actual.receipt)
                    .is_err()
            );
        }
        assert!(credits.is_empty());
        assert!(!is_live(&b));
        assert_eq!(b.totals, TotalsV1::default());
    }
}
