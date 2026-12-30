//! Ordered, signer-bound monetary journal. The index is per facility, across
//! orders and mandate versions. Only the filtered receipt reaches Torii.
use super::*;
use crate::governance::economic_participation::CivicObservationV1;
use iroha_data_model::NetworkId;

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::producer_finance::EntryV1")]
pub(super) struct Entry {
    pub(super) active: Id,
    pub(super) signer: AccountId,
    pub(super) request: OperationV1,
    pub(super) cash: Vec<Cash>,
    // Exact pulse and bond inputs, never a caller-provided verdict.
    pub(super) observation: Option<CivicObservationV1>,
}

pub(super) fn entry_key(facility: Id, position: u64) -> String {
    format!("entry/{}/{position:020}", hex::encode(facility))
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
pub(super) fn apply_entry(
    b: &mut Book,
    m: &MandateV1,
    a: &AccountId,
    op: &OperationV1,
    previous: Option<Loan>,
    height: u64,
    step: CivicStep,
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
            FundAdministration => cash = b.fund_administration(a)?,
            CloseAdministration => {
                cash.push(b.close_administration(a, height, step.had_service)?)
            }
            SealClearing(batch) => b.seal_clearing(a, batch, height)?,
            Observe(x) => {
                require(a, &m.publisher)?;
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
                    if t.from == *a && t.to == m.custody() {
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
                            _ => Cash::Pay(t.to.clone(), t.amount),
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
            Loan::open(c.clone(), m, a, height)?
        } else {
            let mut loan = previous.ok_or(R::Pending)?;
            loan.validate(m)?;
            let prior_stage = loan.stage;
            loan.step(b, m, a, op, height, &mut cash)?;
            if loan.stage == StageV1::Closed && prior_stage != loan.stage {
                b.live = sub(b.live, 1)?;
            }
            loan
        };
        loan.revision = revision;
        stage = loan.stage;
        order = Some(loan);
    }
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
    pub(super) origins: BTreeMap<Id, reads::MandateSummaryV1>,
    pub(super) civic: Option<CivicStateV1>,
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
            origins: BTreeMap::from([(first.id()?, reads::MandateSummaryV1::new(first)?)]),
            civic: first
                .civic_policy
                .as_deref()
                .map(|bytes| CivicStateV1::new(read_frame(bytes)?))
                .transpose()?,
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
                row.replay_pulse(world, network, receipt.height, observation)?;
                let action = CivicActionV1::from_frame(bytes)?;
                hearing_funding =
                    had_service && row.funds_pending_hearings(&action, Some(receipt.height));
                let outcome = row.apply(&entry.signer, receipt.height, action)?;
                next_civic = Some(row);
                Some(outcome)
            }
            (ActionV1::Civic(_), None) | (_, Some(_)) => return Err(R::Evidence),
            (_, None) => None,
        };
        let mut next = self.book.clone();
        let applied = apply_entry(
            &mut next,
            m,
            &entry.signer,
            op,
            self.loans.get(&op.business).cloned(),
            receipt.height,
            CivicStep {
                had_service,
                hearing_funding,
                outcome,
            },
        )?;
        if applied.receipt != *receipt || applied.cash != entry.cash {
            return Err(R::Evidence);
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
            self.origins.insert(op.mandate, row);
            self.loans.insert(op.business, order);
        }
        self.book = next;
        self.height = receipt.height;
        Ok(())
    }
}
