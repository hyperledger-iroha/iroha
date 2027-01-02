//! Ordered, signer-bound monetary journal. The index is per facility, across
//! orders and mandate versions. Only the filtered receipt reaches Torii.
use super::*;
use crate::governance::economic_participation::CivicObservationV1;
use iroha_data_model::{NetworkId, nexus::FeeSponsorProgramRevisionKey};

/// Private external observations for one admitted civic command. No caller
/// can place a fee program or a pulse observation in the civic request.
#[derive(Clone, Debug, Default, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::producer_finance::CivicInputsV1")]
pub(super) struct CivicInputs {
    pub(super) pulse: CivicObservationV1,
    pub(super) filing_sponsor: Option<FeeSponsorProgramRevisionKey>,
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::producer_finance::EntryV1")]
pub(super) struct Entry {
    pub(super) active: Id,
    pub(super) signer: AccountId,
    pub(super) request: OperationV1,
    pub(super) cash: Vec<Cash>,
    pub(super) observation: Option<CivicInputs>,
}

pub(super) fn entry_key(facility: Id, position: u64) -> String {
    format!("entry/{}/{position:020}", hex::encode(facility))
}

// The private merge index names an already signed request by its
// (facility, entry) coordinates. A block height or transaction index
// cannot distinguish several instructions in the same transaction.
pub(super) const AVAILABILITY_COUNT: &str = "availability";

pub(super) fn availability_key(position: u64) -> String {
    format!("availability/{position:020}")
}

pub(super) fn touches_availability(action: &ActionV1) -> bool {
    use ActionV1::*;
    match action {
        Apply(_) | SealClearing(_) | Subscribe | Expire => true,
        Settlement { action, .. } => action.title().is_some(),
        _ => false,
    }
}

// Prepare both writes in the same transaction as the title changes and
// facility journal. A refusal rolls back the ordinal along with the cash.
// The shared cursor orders concurrent changes without scanning other books.
pub(super) fn stage_availability(
    world: &WorldTransaction<'_, '_>,
    op: &OperationV1,
    position: u64,
    writes: &mut Vec<(String, Vec<u8>)>,
) -> Result<()> {
    if !touches_availability(&op.action) {
        return Ok(());
    }
    let cursor = AVAILABILITY_COUNT.to_owned();
    let current = world
        .economic_records()
        .get(&cursor)
        .map(|raw| request_frame::<u64>(world, raw, ROW_LIMIT))
        .transpose()?
        .unwrap_or(0);
    let next = add(current, 1)?;
    let name = availability_key(next);
    if world.economic_records.get(&name).is_some() {
        return Err(R::Duplicate);
    }
    writes.push((name, encode_transaction(world, &(op.facility, position))?));
    writes.push((cursor, encode_transaction(world, &next)?));
    Ok(())
}

pub(super) struct Applied {
    pub(super) receipt: FacilityReceiptV1,
    pub(super) cash: Vec<Cash>,
    pub(super) order: Option<Loan>,
}

#[derive(Default)]
pub(super) struct CivicStep {
    pub(super) had_service: bool,
    // Derived from the pre-step docket in both execution and replay. Never
    // supplied by a signer, persisted in a receipt, or accepted from a journal.
    pub(super) hearing_funding: bool,
    pub(super) outcome: Option<CivicReceiptV1>,
}

// Work on an unpublished book. On restore the same ordered requests must
// reproduce every beneficiary, denomination, reserve, charge and terminal stage.
#[cfg(test)]
pub(super) fn apply_entry(
    b: &mut Book,
    m: &MandateV1,
    signer: &AccountId,
    op: &OperationV1,
    previous: Option<Loan>,
    height: u64,
    step: CivicStep,
) -> Result<Applied> {
    apply_with_payouts(b, m, signer, op, previous, (height, step), |book, legs| {
        payout::Changes::default().settle(
            book,
            op,
            signer,
            legs,
            |_| Ok(payout::Payout::default()),
            |_, _, _| Ok(false),
        )
    })
}

pub(super) fn apply_with_payouts(
    b: &mut Book,
    m: &MandateV1,
    signer: &AccountId,
    op: &OperationV1,
    previous: Option<Loan>,
    (height, step): (u64, CivicStep),
    settle: impl FnOnce(&mut Book, &mut [Cash]) -> Result<()>,
) -> Result<Applied> {
    use ActionV1::*;
    if op.facility != b.terms.facility
        || op.facility != m.facility
        || op.mandate != m.id()?
        || op.operation == [0; 32]
        || op.business == [0; 32]
        || matches!(op.action, Civic(_)) != step.outcome.is_some()
    {
        return Err(R::Evidence);
    }
    let mut order = None;
    let mut cash = Vec::new();
    let mut civic = None;
    let stage;
    let revision = add(op.prior, 1)?;
    if op.business == op.facility {
        if op.prior != b.revision || &b.terms != m {
            return Err(R::Stale);
        }
        let servicing = step.had_service
            && step.hearing_funding
            && matches!(&op.action, Civic(bytes) if matches!(
                CivicActionV1::from_frame(bytes), Ok(CivicActionV1::FundInvestigations(_))));
        if !completion(&op.action)
            && !servicing
            && (!b.admits(height)
                || (!matches!(op.action, FundAdministration) && !b.administration_ready()))
        {
            return Err(R::Closed);
        }
        match &op.action {
            ClaimReserved(amount) => cash.push(Cash::Pay(signer.clone(), *amount)),
            FundAdministration => cash = b.fund_administration(signer)?,
            CloseAdministration => {
                cash.push(b.close_administration(signer, height, step.had_service)?)
            }
            SealClearing(batch) => b.seal_clearing(signer, batch, height)?,
            Observe(x) => {
                require(signer, &m.publisher)?;
                b.observe(*x, height)?;
            }
            Civic(bytes) => {
                if b.administrator.is_none() {
                    return Err(R::Closed);
                }
                let outcome = step.outcome.ok_or(R::Evidence)?;
                if outcome.height != height || m.civic_policy.is_none() {
                    return Err(R::Evidence);
                }
                if let Some(t) = &outcome.transfer {
                    if t.from == *signer && t.to == m.custody() {
                        b.civic_balance = add(b.civic_balance, t.amount)?;
                        cash.push(Cash::Lock(t.amount));
                    } else if t.from == m.custody() && t.to != m.custody() {
                        b.civic_balance = sub(b.civic_balance, t.amount)?;
                        // Only capital returning to the payer recorded by the
                        // reducer is a refund. Earned pay (including an attested
                        // hearing closed by Lapse) retains normal receiver checks.
                        let purpose = CivicActionV1::from_frame(bytes)?;
                        let movement = match purpose {
                            CivicActionV1::ReturnInvestigationFunds
                            | CivicActionV1::ReturnSubscription(_)
                            | CivicActionV1::ReleasePersonalBond(_)
                            | CivicActionV1::Service(ServiceActionV1::Refund) => {
                                Cash::Refund(t.to.clone(), t.amount)
                            }
                            CivicActionV1::Service(ServiceActionV1::ReceiveAdvance) => {
                                Cash::Advance(t.to.clone(), t.amount)
                            }
                            CivicActionV1::Petition(_)
                            | CivicActionV1::Service(ServiceActionV1::Reimburse) => {
                                Cash::Pay(t.to.clone(), t.amount)
                            }
                            _ => return Err(R::Evidence),
                        };
                        cash.push(movement);
                    } else {
                        return Err(R::Unauthorized);
                    }
                }
                civic = Some(frame(&outcome)?);
            }
            _ => return Err(R::InvalidTerms),
        }
        stage = StageV1::Facility;
        b.revision = revision;
    } else {
        let mut loan = if let Apply(c) = &op.action {
            if previous.is_some() {
                return Err(R::Duplicate);
            }
            if op.prior != 0
                || op.business != c.order
                || !b.admits(height)
                || &b.terms != m
                || !b.administration_ready()
                || !matches!(m.funding, FundingV1::Subscribed | FundingV1::Productive)
            {
                return Err(R::Closed);
            }
            b.check_award(c, height, None)?;
            b.live = add(b.live, 1)?;
            Loan::open(c.clone(), m, signer, height)?
        } else {
            let mut loan = previous.ok_or(R::Pending)?;
            loan.validate_at(m, height)?;
            let prior_stage = loan.stage;
            loan.step(b, m, signer, op, height, &mut cash)?;
            if loan.stage == StageV1::Closed && prior_stage != loan.stage {
                b.live = sub(b.live, 1)?;
            }
            loan
        };
        loan.revision = revision;
        stage = loan.stage;
        order = Some(loan);
    }
    settle(b, &mut cash)?;
    account_cash(b, &cash)?;
    b.validate()?;
    let receipt = FacilityReceiptV1 {
        request: digest(op)?,
        facility: op.facility,
        mandate: op.mandate,
        business: op.business,
        operation: op.operation,
        height,
        revision,
        stage,
        // Bind the balance at this exact revision. The current civic escrow
        // may have changed by the time a financial receipt is read.
        totals: if civic.is_some() {
            b.totals
        } else {
            financial_totals(b)?
        },
        civic,
    };
    b.entries = add(b.entries, 1)?;
    Ok(Applied {
        receipt,
        cash,
        order,
    })
}

/// Reconstruct every approved movement without trusting the recorded balances.
/// Civic entitlements replay under the original procedure and observations.
/// A cash receipt cannot substitute for the signer's authority or hearing record.
pub(super) struct Replay {
    pub(super) book: Book,
    pub(super) loans: BTreeMap<Id, Loan>,
    pub(super) payouts: BTreeMap<AccountId, payout::Payout>,
    pub(super) origins: BTreeMap<Id, reads::MandateSummaryV1>,
    pub(super) civic: Option<CivicStateV1>,
    // A terminal title lookup would see subscriptions made *after* a
    // successful seal. Rebuild the facility's index at each entry instead.
    titles: std::collections::BTreeSet<Id>,
    // One Replay spans all terms of one facility. Changing the mandate
    // digest cannot renew a policy consumed by a previous auditor.
    sealed_priorities: std::collections::BTreeSet<Id>,
    height: u64,
}

impl Replay {
    pub(super) fn new(first: &MandateV1, at: u64) -> Result<Self> {
        if first.sequence != 1 || at == 0 {
            return Err(R::Stale);
        }
        Ok(Self {
            book: Book::new(first)?,
            loans: BTreeMap::new(),
            payouts: BTreeMap::new(),
            origins: BTreeMap::from([(first.id()?, reads::MandateSummaryV1::new(first)?)]),
            civic: first
                .civic_policy
                .as_deref()
                .map(|bytes| CivicStateV1::new(read_frame(bytes)?))
                .transpose()?,
            titles: Default::default(),
            sealed_priorities: Default::default(),
            height: at,
        })
    }

    pub(super) fn advance(&mut self, m: &MandateV1, auth: &AuthorizationV1) -> Result<()> {
        if auth.activated_at < self.height {
            return Err(R::Stale);
        }
        auth.validate(m)?;
        let origin = reads::MandateSummaryV1::new(m)?;
        self.book.successor(auth, m)?;
        self.origins.insert(origin.mandate, origin);
        self.height = auth.activated_at;
        Ok(())
    }

    pub(super) fn verify(
        &mut self,
        world: &impl WorldReadOnly,
        network: &NetworkId,
        m: &MandateV1,
        entry: &Entry,
        receipt: &FacilityReceiptV1,
    ) -> Result<()> {
        let op = &entry.request;
        if self.book.terms.id()? != entry.active
            || receipt.height < self.height
            || receipt.request != digest(op)?
            || m.sequence > self.book.terms.sequence
        {
            return Err(R::Stale);
        }
        let had_service = self
            .civic
            .as_ref()
            .is_some_and(CivicStateV1::outstanding_obligations);
        let mut next_civic = None;
        let mut hearing_funding = false;
        let outcome = match (&op.action, &entry.observation) {
            (ActionV1::Civic(bytes), Some(observation)) => {
                let mut row = self.civic.clone().ok_or(R::Evidence)?;
                row.replay_pulse(world, network, receipt.height, &observation.pulse)?;
                let action = CivicActionV1::from_frame(bytes)?;
                hearing_funding =
                    had_service && row.funds_pending_hearings(&action, Some(receipt.height));
                // Closure can clear enrollment, vaults and the active pointer.
                // Immutable revisions are retained. Never rerun fee admission
                // against today's balance or eligibility.
                if let Some(key) = &observation.filing_sponsor
                    && !world
                        .fee_sponsor_program_revisions()
                        .get(key)
                        .is_some_and(|r| {
                            r.program_id == key.program_id && r.revision == key.revision
                        })
                {
                    return Err(R::Evidence);
                }
                let outcome = row.apply_with_filing_sponsor(
                    &entry.signer,
                    receipt.height,
                    action,
                    observation.filing_sponsor.as_ref(),
                )?;
                next_civic = Some(row);
                Some(outcome)
            }
            (ActionV1::Civic(_), None) | (_, Some(_)) => return Err(R::Evidence),
            (_, None) => None,
        };
        let mut next = self.book.clone();
        let mut payouts = payout::Changes::default();
        let applied = apply_with_payouts(
            &mut next,
            m,
            &entry.signer,
            op,
            self.loans.get(&op.business).cloned(),
            (
                receipt.height,
                CivicStep {
                    had_service,
                    hearing_funding,
                    outcome,
                },
            ),
            |book, legs| {
                payouts.settle(
                    book,
                    op,
                    &entry.signer,
                    legs,
                    |owner| Ok(self.payouts.get(owner).copied().unwrap_or_default()),
                    // The cut authenticates which original legs were withheld.
                    // Never compare a historical decision to today's controls.
                    // Recreate payee, amount and eligibility before comparing
                    // the resulting ordered legs and receipt in full below.
                    |prior, _, _| {
                        Ok(matches!(
                            entry.cash.get(prior.len()),
                            Some(Cash::Reserved(..))
                        ))
                    },
                )
            },
        )?;
        if applied.receipt != *receipt || applied.cash != entry.cash {
            return Err(R::Evidence);
        }
        if matches!(op.action, ActionV1::SealClearing(_)) {
            if self.sealed_priorities.contains(&m.rules.priority) {
                return Err(R::Duplicate);
            }
            // Check local availability here. Restore also replays the
            // authenticated merge index against all other facilities.
            next.check_seal_availability(
                |id| self.loans.contains_key(&id),
                |id| self.titles.contains(&id),
            )?;
            let previous = self.origins.get(&op.mandate).ok_or(R::Evidence)?;
            let clearing = next.clearing_outcomes(receipt.height)?;
            let row = origin::seal(previous.clone(), m, op.mandate, clearing)?;
            self.sealed_priorities.insert(m.rules.priority);
            self.origins.insert(op.mandate, row);
        }
        if let Some(row) = next_civic {
            if row.escrow_balance()? != next.civic_balance {
                return Err(R::Evidence);
            }
            self.civic = Some(row);
        }
        if let Some(order) = applied.order {
            let previous = self.origins.get(&op.mandate).ok_or(R::Evidence)?;
            let row = origin::post(previous, m, op, &order, self.book.totals, next.totals)?;
            match &op.action {
                ActionV1::Subscribe => {
                    if encumbered_titles(&order.c).any(|id| self.titles.contains(&id)) {
                        return Err(R::Conflict);
                    }
                    self.titles.extend(encumbered_titles(&order.c));
                }
                ActionV1::Settlement { action, .. } => {
                    if let Some(id) = action.title()
                        && !self.titles.insert(id)
                    {
                        return Err(R::Conflict);
                    }
                }
                ActionV1::Expire
                    if !order.retained()
                        && self.loans.get(&op.business).is_some_and(Loan::retained) =>
                {
                    for id in encumbered_titles(&order.c) {
                        self.titles.remove(&id);
                    }
                }
                _ => {}
            }
            self.origins.insert(op.mandate, row);
            self.loans.insert(op.business, order);
        }
        payouts.commit(&mut self.payouts);
        self.book = next;
        self.height = receipt.height;
        Ok(())
    }
}
