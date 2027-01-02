//! Reconstruct custody, claims, spending and obligation indexes independently
//! from the authorized terms and orders. No repair or reclassification on read.

use super::*;
use iroha_data_model::NetworkId;
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Reconciliation {
    live: u64,
    owed: u64,
    outstanding: u64,
    undrawn: u64,
    at_risk: u64,
    lost: u64,
    recovered: u64,
    fees: u64,
    pending_fees: u64,
    junior_open: u64,
    junior_undrawn: u64,
    junior_released: u64,
    junior_lost: u64,
    junior_recovered: u64,
    released: u64,
    clusters: BTreeMap<Id, u64>,
    producers: BTreeMap<AccountId, (Id, u64)>,
}

impl Reconciliation {
    pub(super) fn include(&mut self, loan: &Loan, m: &MandateV1) -> Result<()> {
        if loan.stage != StageV1::Closed {
            self.live = add(self.live, 1)?;
        }
        self.owed = add(self.owed, loan.custody(m)?)?;
        self.outstanding = add(self.outstanding, loan.outstanding)?;
        self.undrawn = add(self.undrawn, loan.undrawn)?;
        let remaining = add(loan.outstanding, loan.undrawn)?;
        self.at_risk = add(
            self.at_risk,
            guidance::uncovered(loan.senior_exposure()?, loan.protection),
        )?;
        self.lost = add(self.lost, loan.lost)?;
        self.recovered = add(self.recovered, loan.recovered)?;
        self.fees = add(self.fees, loan.fees_paid)?;
        self.pending_fees = add(self.pending_fees, loan.pending_fee()?)?;
        self.junior_open = add(self.junior_open, loan.junior_open)?;
        self.junior_undrawn = add(self.junior_undrawn, loan.junior_undrawn)?;
        self.junior_released = add(self.junior_released, loan.junior_released()?)?;
        self.junior_lost = add(self.junior_lost, loan.junior_lost)?;
        self.junior_recovered = add(self.junior_recovered, loan.junior_recovered)?;
        self.released = add(self.released, loan.released()?)?;
        if remaining != 0 {
            let (group, principal) = self
                .producers
                .entry(loan.c.producer.clone())
                .or_insert((loan.c.cluster, 0));
            if *group != loan.c.cluster {
                return Err(R::Evidence);
            }
            *principal = add(*principal, remaining)?;
            let sum = self.clusters.entry(loan.c.cluster).or_default();
            *sum = add(*sum, remaining)?;
        }
        Ok(())
    }

    pub(super) fn check(&self, b: &Book) -> Result<()> {
        if self.producers != b.producers
            || self.clusters != b.clusters
            || self.pending_fees != b.pending_fees
        {
            return Err(R::Evidence);
        }
        self.check_amounts(b.totals, b.live, b.civic_balance, b.terms.funding)
    }

    // Rebuild stocks from the individual claims, independently of the
    // movement deltas used to maintain the origination index.
    pub(super) fn check_amounts(
        &self,
        t: TotalsV1,
        live: u64,
        civic: u64,
        funding: FundingV1,
    ) -> Result<()> {
        add(self.fees, self.pending_fees)?;
        let held = add(
            add(add(self.owed, civic)?, t.administration)?,
            t.reserved_payouts,
        )?;
        let senior_paid = sub(self.released, self.junior_released)?;
        let senior_open = sub(self.outstanding, self.junior_open)?;
        let collected = add(
            sub(sub(senior_paid, senior_open)?, self.lost)?,
            self.recovered,
        )?;
        let junior_returned = add(
            sub(
                sub(self.junior_released, self.junior_open)?,
                self.junior_lost,
            )?,
            self.junior_recovered,
        )?;
        let productive = funding == FundingV1::Productive;
        if held != t.custody
            || self.outstanding != t.outstanding
            || self.undrawn != t.undrawn
            || self.at_risk != t.at_risk
            || self.live != live
            || self.lost != t.realized
            || self.recovered != t.recovered
            || self.fees != t.fees
            || self.released != t.released
            || self.junior_undrawn != t.junior_undrawn
            || self.junior_released != t.junior_released
            || self.junior_lost != t.junior_lost
            || self.junior_recovered != t.junior_recovered
            || t.retired != if productive { collected } else { 0 }
            || t.returned
                != if productive {
                    junior_returned
                } else {
                    collected
                }
        {
            return Err(R::Evidence);
        }
        Ok(())
    }
}

pub(super) fn indexed<T: norito::NoritoSerialize>(
    world: &impl WorldReadOnly,
    name: String,
    expected: &T,
    seen: &mut BTreeSet<String>,
) -> Result<()> {
    if world.economic_records().get(&name) != Some(&encode(expected)?) || !seen.insert(name) {
        return Err(R::Evidence);
    }
    Ok(())
}

// Read entries by the facility's own consecutive ordinal, independently
// of the key order, block cadence, overlapping orders and repeated heights.
fn replay(
    world: &impl WorldReadOnly,
    network: &iroha_data_model::NetworkId,
    book: &Book,
    chain: &[(MandateV1, AuthorizationV1)],
    seen: &mut BTreeSet<String>,
    references: &mut References,
) -> Result<u64> {
    let mut events = 0;
    let mut changes = chain.iter().rev().peekable();
    let (first, grant) = changes.next().ok_or(R::Evidence)?;
    let mut state = journal::Replay::new(first, grant.activated_at)?;
    for position in 1..=book.entries {
        let name = entry_key(first.facility, position);
        let entry: Entry = decode(world.economic_records().get(&name).ok_or(R::Evidence)?)?;
        if !seen.insert(name) {
            return Err(R::Duplicate);
        }
        let op = &entry.request;
        let outcome = receipt(world, op.operation)?.ok_or(R::Evidence)?;
        if !seen.insert(key("receipt", op.operation)) {
            return Err(R::Duplicate);
        }
        while changes
            .peek()
            .is_some_and(|(_, auth)| auth.activated_at <= outcome.height)
        {
            let (next, auth) = changes.next().ok_or(R::Stale)?;
            state.advance(next, auth)?;
        }
        let m = mandate(world, op.mandate)?.ok_or(R::Evidence)?;
        state.verify(world, network, &m, &entry, &outcome)?;
        if journal::touches_availability(&op.action) {
            events = add(events, 1)?;
        }
        if matches!(op.action, ActionV1::SealClearing(_)) {
            indexed(world, clearing_key(&m), &op.operation, seen)?;
        }
        if let ActionV1::Observe(x) = &op.action {
            indexed(world, key("vintage", op.operation), x, seen)?;
        }
    }
    for (next, auth) in changes {
        state.advance(next, auth)?;
    }
    if state.book != *book {
        return Err(R::Evidence);
    }
    let mut total = 0;
    let mut private = 0;
    for (owner, row) in state.payouts {
        let amount = row.total()?;
        if amount == 0 || owner.class() == AccountClass::Protocol {
            return Err(R::Evidence);
        }
        let id = payout::payout_id(first.facility, &owner)?;
        indexed(world, key("payout", id), &row, seen)?;
        references.payout(&owner)?;
        total = add(total, amount)?;
        private = add(private, row.civic)?;
    }
    if total != book.totals.reserved_payouts || private != book.civic_reserved {
        return Err(R::Evidence);
    }
    if let Some(civic) = state.civic {
        indexed(world, key("civic", first.facility), &civic, seen)?;
    }
    let mut balances = BTreeMap::<Id, Reconciliation>::new();
    for (id, order) in state.loans {
        indexed(world, key("order", id), &order, seen)?;
        let m = mandate(world, order.c.mandate)?.ok_or(R::Evidence)?;
        balances
            .entry(order.c.mandate)
            .or_default()
            .include(&order, &m)?;
    }
    for (id, row) in state.origins {
        indexed(world, key("origin", id), &row, seen)?;
        balances.remove(&id).unwrap_or_default().check_amounts(
            row.totals,
            row.outcomes.live,
            0,
            row.funding,
        )?;
    }
    if !balances.is_empty() {
        return Err(R::Evidence);
    }
    Ok(events)
}

// Verify a complete merge of the already checked journals. Every pointer
// must select a distinct, relevant entry in its original facility order.
// Matching the independently counted cardinality therefore proves coverage.
// The cursor from the cut never controls the amount of work performed here.
pub(super) fn check_availability(
    world: &impl WorldReadOnly,
    grants: &BTreeMap<Id, u64>,
    expected: u64,
    seen: &mut BTreeSet<String>,
) -> Result<()> {
    use ActionV1::*;
    let records = world.economic_records();
    if expected > 0 {
        indexed(
            world,
            journal::AVAILABILITY_COUNT.to_owned(),
            &expected,
            seen,
        )?;
    }
    let mut positions = BTreeMap::<Id, u64>::new();
    let mut orders = BTreeSet::<Id>::new();
    let mut titles = BTreeMap::<Id, Id>::new();
    let mut height = 0;
    for n in 1..=expected {
        let slot = journal::availability_key(n);
        let (facility, local): (Id, u64) = decode(records.get(&slot).ok_or(R::Evidence)?)?;
        let last = positions.entry(facility).or_default();
        let name = entry_key(facility, local);
        if local <= *last || !seen.contains(&name) || !seen.insert(slot) {
            return Err(R::Evidence);
        }
        *last = local;
        let entry: Entry = decode(records.get(&name).ok_or(R::Evidence)?)?;
        let op = entry.request;
        let r = receipt(world, op.operation)?.ok_or(R::Evidence)?;
        if r.height < height
            || op.facility != facility
            || !journal::touches_availability(&op.action)
        {
            return Err(R::Evidence);
        }
        height = r.height;
        match op.action {
            Apply(_) => {
                // An order is never removed. Even a subsequent grant must
                // have refused an already filed order as its facility ID.
                if grants.contains_key(&op.business) || !orders.insert(op.business) {
                    return Err(R::Duplicate);
                }
            }
            SealClearing(batch) => {
                let m = mandate(world, op.mandate)?.ok_or(R::Evidence)?;
                let fills = batch.clear(&m, height)?;
                for row in &batch.applications {
                    if *fills.get(&row.order).ok_or(R::Evidence)? == 0 {
                        continue;
                    }
                    // Authority changes take effect before transactions at
                    // their activation height. A later grant is immaterial.
                    if orders.contains(&row.order)
                        || grants.get(&row.order).is_some_and(|&at| at <= height)
                    {
                        return Err(R::Duplicate);
                    }
                    if titles.contains_key(&row.receipt) {
                        return Err(R::Conflict);
                    }
                }
            }
            Subscribe => {
                // Only the immutable commitment comes from the restored loan.
                // Its final retention flag cannot answer a historical query.
                let loan: Loan = read(world, "order", op.business)?.ok_or(R::Evidence)?;
                for title in encumbered_titles(&loan.c) {
                    if titles.insert(title, op.business).is_some() {
                        return Err(R::Conflict);
                    }
                }
            }
            Settlement { action, .. } => {
                // Pledged external receipts stay consumed after cancellation.
                let id = action.title().ok_or(R::Evidence)?;
                if titles.insert(id, op.business).is_some() {
                    return Err(R::Conflict);
                }
            }
            Expire if r.stage == StageV1::Closed => {
                // Closed is terminal. Only an unused subscription can
                // release its own titles, never another order's claim.
                let loan: Loan = read(world, "order", op.business)?.ok_or(R::Evidence)?;
                if !loan.has_paid() {
                    for id in encumbered_titles(&loan.c) {
                        if titles.get(&id) == Some(&op.business) {
                            titles.remove(&id);
                        }
                    }
                }
            }
            Expire => {}
            _ => return Err(R::Evidence),
        }
    }
    Ok(())
}

// A valid historical authorization says nothing about the current denomination.
// Check even an empty vault while an adjudication or payment remains open.
// Fully discharged history survives retirement of the original asset.
fn validate_live_currency(world: &impl WorldReadOnly, m: &MandateV1) -> Result<()> {
    let definition = world
        .asset_definition(&m.currency.asset)
        .map_err(|_| R::Currency)?;
    if definition.spec().scale() != Some(m.currency.scale)
        || definition.balance_scope_policy() != AssetBalancePolicy::Global
    {
        return Err(R::Currency);
    }
    if m.funding == FundingV1::Productive {
        crate::state::validate_network_xor_asset(world, &m.currency.asset).map_err(|error| {
            match error {
                crate::execution_attempt::ExecutionAttemptError::Rejected(_) => R::Currency,
                crate::execution_attempt::ExecutionAttemptError::Deferred(_) => R::Pending,
            }
        })?;
    }
    Ok(())
}

// The receipt supplies replay's clock. Check it against the authenticated cut
// before using it to decide whether the corresponding operation was timely.
fn receipt_at(bytes: &[u8], height: u64) -> Result<FacilityReceiptV1> {
    let receipt: FacilityReceiptV1 = decode(bytes)?;
    if !(1..=height).contains(&receipt.height) {
        return Err(R::Evidence);
    }
    Ok(receipt)
}

fn reconcile_cut(
    world: &impl WorldReadOnly,
    network: &NetworkId,
    height: u64,
    tip_ms: Option<u64>,
) -> Result<()> {
    let records = world.economic_records();
    if records.is_empty() {
        return Ok(());
    }
    if !storage_installed(world.runtime_selection()) || !ballots_bind() {
        return Err(R::Unauthorized);
    }
    let mut seen = BTreeSet::new();
    office::restore_acceptances(world, height, tip_ms, &mut seen)?;
    office::restore_nominees(world, &mut seen)?;
    let mut counters = BTreeMap::<String, u64>::new();
    let mut references = References::default();
    let mut balances = BTreeMap::<Id, Reconciliation>::new();
    let mut revisions = BTreeMap::<Id, u64>::new();
    let mut history = BTreeMap::<Id, BTreeSet<u64>>::new();
    let mut grants = BTreeMap::<Id, u64>::new();
    let mut events = 0;
    for (k, v) in records.iter() {
        if k.starts_with("order/") {
            let loan: Loan = decode(v)?;
            let c = &loan.c;
            let m: MandateV1 = read(world, "terms", c.mandate)?.ok_or(R::Evidence)?;
            loan.validate_at(&m, height)?;
            references.order(&loan, &m)?;
            if k != &key("order", c.order) || loan.revision == 0 {
                return Err(R::Evidence);
            }
            balances.entry(m.facility).or_default().include(&loan, &m)?;
            if revisions.insert(c.order, loan.revision).is_some() {
                return Err(R::Duplicate);
            }
            for title in loan.outside_titles() {
                indexed(world, key("title", title), &c.order, &mut seen)?;
            }
            if loan.retained() {
                for name in encumbrances(c) {
                    indexed(world, name, &c.order, &mut seen)?;
                }
            }
            if loan.stage != StageV1::Closed {
                indexed(world, due_key(c), &c.order, &mut seen)?;
            }
        } else if k.starts_with("receipt/") {
            let r = receipt_at(v, height)?;
            let m: MandateV1 = read(world, "terms", r.mandate)?.ok_or(R::Evidence)?;
            if k != &key("receipt", r.operation)
                || r.request == [0; 32]
                || m.facility != r.facility
                || r.revision == 0
                || !history.entry(r.business).or_default().insert(r.revision)
            {
                return Err(R::Evidence);
            }
            if let Some(bytes) = r.civic {
                let _: CivicReceiptV1 = read_frame(&bytes)?;
            }
        }
    }
    for (k, v) in records.iter().filter(|(k, _)| k.starts_with("book/")) {
        let b: Book = decode(v)?;
        b.validate()?;
        let m = &b.terms;
        if k != &key("book", m.facility) || &m.root != network.as_bytes() {
            return Err(R::Evidence);
        }
        if b.revision > 0 && revisions.insert(m.facility, b.revision).is_some() {
            return Err(R::Duplicate);
        }
        let mut chain = Vec::new();
        let mut cursor = m.clone();
        loop {
            let id = cursor.id()?;
            let auth = authorization(world, id)?.ok_or(R::Evidence)?;
            if !(1..=height).contains(&auth.activated_at) {
                return Err(R::Evidence);
            }
            crate::governance::economic_authority::check_authorization(world, &auth, &cursor)?;
            if cursor == *m && auth.action != b.action {
                return Err(R::Evidence);
            }
            indexed(world, key("terms", id), &cursor, &mut seen)?;
            indexed(world, key("authorization", id), &auth, &mut seen)?;
            chain.push((cursor.clone(), auth));
            let Some(previous) = cursor.predecessor else {
                break;
            };
            let prior: MandateV1 = read(world, "terms", previous)?.ok_or(R::Evidence)?;
            if prior.id()? != previous
                || prior.facility != m.facility
                || prior.root != m.root
                || prior.currency != m.currency
                || add(prior.sequence, 1)? != cursor.sequence
            {
                return Err(R::Evidence);
            }
            cursor = prior;
        }
        indexed(
            world,
            key("custody", digest(&m.custody())?),
            &m.facility,
            &mut seen,
        )?;
        let mut service = false;
        if let Some(bytes) = &m.civic_policy {
            let civic: CivicStateV1 = read(world, "civic", m.facility)?.ok_or(R::Evidence)?;
            civic.validate()?;
            if frame(civic.policy())? != *bytes || civic.escrow_balance()? != b.civic_balance {
                return Err(R::Evidence);
            }
            service = references.civic(&civic)?;
            if service {
                if b.administrator.is_none() {
                    return Err(R::Evidence);
                }
                indexed(world, key("service", m.facility), &m.facility, &mut seen)?;
            }
        } else if b.civic_balance != 0 {
            return Err(R::Evidence);
        }
        let (_, grant) = chain.last().ok_or(R::Evidence)?;
        grants.insert(m.facility, grant.activated_at);
        events = add(
            events,
            replay(world, network, &b, &chain, &mut seen, &mut references)?,
        )?;
        balances.remove(&m.facility).unwrap_or_default().check(&b)?;
        references.book(&b, service)?;
        if is_live(&b) || service {
            validate_live_currency(world, m)?;
            if !installed(world.runtime_selection()) || !has_completion(world) {
                return Err(R::Closed);
            }
            for name in ["live".to_owned(), key("asset", digest(&m.currency.asset)?)] {
                let count = counters.entry(name).or_default();
                *count = add(*count, 1)?;
            }
            let asset = AssetId::new(m.currency.asset.clone(), m.custody());
            let balance = world
                .assets()
                .get(&asset)
                .map_or_else(Quantity::zero, |value| value.as_ref().clone());
            if balance < quantity(b.totals.custody, m.currency.scale)? {
                return Err(R::Limit);
            }
        }
        seen.insert(k.clone());
    }
    check_availability(world, &grants, events, &mut seen)?;
    references.rebuild(world, &mut counters)?;
    for (name, count) in counters {
        indexed(world, name, &count, &mut seen)?;
    }
    for (business, revision) in revisions {
        let rows = history.remove(&business).ok_or(R::Evidence)?;
        if rows.len() as u64 != revision || rows.last() != Some(&revision) {
            return Err(R::Evidence);
        }
    }
    if !balances.is_empty() || !history.is_empty() || records.iter().any(|(k, _)| !seen.contains(k))
    {
        return Err(R::Evidence);
    }
    Ok(())
}

pub(crate) fn validate_restore(
    world: &impl WorldReadOnly,
    network: &NetworkId,
    height: u64,
    tip_ms: Option<u64>,
) -> core::result::Result<(), String> {
    reconcile_cut(world, network, height, tip_ms)
        .map_err(|reason| format!("economic State reconciliation failed ({reason:?})"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::World;
    use iroha_data_model::{Registrable, account::Account, asset::AssetDefinition};
    use iroha_primitives::numeric::NumericSpec;
    use iroha_test_samples::ALICE_ID;

    #[test]
    fn i18_restore_rejects_a_receipt_beyond_the_committed_height() {
        let m = sample_mandate();
        let mut receipt = FacilityReceiptV1 {
            request: [1; 32],
            facility: m.facility,
            mandate: m.id().unwrap(),
            business: [2; 32],
            operation: [3; 32],
            height: 50,
            revision: 1,
            stage: StageV1::Current,
            totals: TotalsV1::default(),
            civic: None,
        };
        let frame = encode(&receipt).unwrap();
        assert_eq!(receipt_at(&frame, 49), Err(R::Evidence));
        assert_eq!(receipt_at(&frame, 50), Ok(receipt.clone()));
        assert_eq!(receipt_at(&frame, 51), Ok(receipt.clone()));
        for invalid in [0, 51] {
            receipt.height = invalid;
            assert_eq!(receipt_at(&encode(&receipt).unwrap(), 50), Err(R::Evidence));
        }
    }

    #[test]
    fn live_custody_rechecks_registry_scale_and_network_identity_even_at_zero() {
        let mut world = World::with([], [Account::new(ALICE_ID.clone()).build(&ALICE_ID)], []);
        let mut m = sample_mandate();
        assert_eq!(validate_live_currency(&world.view(), &m), Err(R::Currency));
        let id = m.currency.asset.clone();
        world.asset_definitions.insert(
            id.clone(),
            AssetDefinition::new(
                id,
                "Shell",
                NumericSpec::fractional(9),
                AssetBalancePolicy::Global,
                None,
            )
            .build(&ALICE_ID),
        );
        assert_eq!(validate_live_currency(&world.view(), &m), Err(R::Currency));
        m.currency.scale = 9;
        assert_eq!(validate_live_currency(&world.view(), &m), Ok(()));
        // Matching precision and scope alone do not turn a funded unit into XOR.
        m.funding = FundingV1::Productive;
        assert_eq!(validate_live_currency(&world.view(), &m), Err(R::Currency));
    }
}
