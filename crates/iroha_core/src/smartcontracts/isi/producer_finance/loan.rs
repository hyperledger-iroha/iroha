//! Order state machine. Each update is prepared against the authenticated previous
//! revision. A cash instruction can only be constructed by this module and its parent.
use super::*;

#[derive(Clone, Debug, Default, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::smartcontracts::isi::producer_finance::Milestone")]
struct Milestone {
    inspection: Option<ReleaseV1>,
    objection: Option<Id>,
    resolution: Option<ReleaseV1>,
    settlement: Option<(FinalityV1, Id)>,
    // At most one pending receipt may precede the terminal reconciliation.
    superseded_pending: Option<Id>,
    outside: Option<guidance::SettlementV1>,
    // Only an authenticated consent can bind a counterparty to an order.
    foreign_signer: Option<AccountId>,
    paid: bool,
    cancelled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::producer_finance::LoanV1")]
pub(super) struct Loan {
    pub(super) c: CommitmentV1,
    pub(super) revision: u64,
    pub(super) stage: StageV1,
    quotes: BTreeMap<AccountId, QuoteV1>,
    refusals: BTreeMap<AccountId, Id>,
    selected: Option<AccountId>,
    approvals: BTreeMap<AccountId, Id>,
    subscribed: bool,
    owner_paid: bool,
    depositors: std::collections::BTreeSet<AccountId>,
    upfront_released: bool,
    milestones: BTreeMap<Id, Milestone>,
    pub(super) outstanding: u64,
    pub(super) junior_open: u64,
    pub(super) junior_undrawn: u64,
    pub(super) junior_lost: u64,
    pub(super) junior_recovered: u64,
    pub(super) undrawn: u64,
    pub(super) protection: u64,
    pub(super) lost: u64,
    pub(super) recovered: u64,
    pub(super) fees_paid: u64,
    fee_waived: u64,
    loss: Option<Id>,
    workout: Option<Id>,
    valuation: Option<Id>,
    // The first committed step releasing a positive fee reservation on a
    // missed long-stop. A later replay never infers it from the tip clock.
    pub(super) fee_lapsed_at: Option<u64>,
    // Fixed at reservation from the origin's certified batch. The journal
    // authenticates both the classification and the subsequent certificate.
    plant: bool,
    commissioning: Option<Id>,
}

impl Loan {
    /// A provider invitation or proposed customer cannot block somebody else's
    /// account. Hold the producer and actual signers. Once a quote wins, release
    /// the unsuccessful bidders. The original officers still service old loans.
    pub(super) fn parties(&self, original: &MandateV1) -> std::collections::BTreeSet<AccountId> {
        let mut accounts = std::collections::BTreeSet::new();
        if self.stage != StageV1::Closed {
            accounts.insert(self.c.producer.clone());
            if let Some(selected) = &self.selected {
                accounts.insert(selected.clone());
            } else {
                accounts.extend(self.quotes.keys().cloned());
            }
            accounts.extend(self.approvals.keys().cloned());
            accounts.extend(self.depositors.iter().cloned());
            for row in self.milestones.values() {
                if !row.paid
                    && !row.cancelled
                    && row.outside.as_ref().is_some_and(|s| !s.cancelled())
                {
                    accounts.extend(row.foreign_signer.iter().cloned());
                }
            }
            if self.subscribed {
                accounts.extend(original.roles().into_iter().cloned());
            }
        }
        accounts
    }

    // Height determines arrears even if no keeper has opened a workout.
    // Never mutate a loan or create an empty block just to advance its clock.
    pub(super) fn status(&self, facility: Id, height: u64) -> Result<reads::OrderStatusV1> {
        let mut status = reads::OrderStatusV1 {
            facility,
            mandate: self.c.mandate,
            order: self.c.order,
            revision: self.revision,
            stage: self.stage,
            due: self.c.due,
            arrears: if height > self.c.due {
                self.outstanding
            } else {
                0
            },
            outstanding: self.outstanding,
            undrawn: self.undrawn,
            lost: self.lost,
            recovered: self.recovered,
            fees_paid: self.fees_paid,
            fee_waived: self.fee_waived,
            protection: self.protection,
            junior_open: self.junior_open,
            junior_undrawn: self.junior_undrawn,
            junior_lost: self.junior_lost,
            junior_recovered: self.junior_recovered,
            unresolved_external_claims: 0,
            pending_settlements: 0,
            covered_settlements: 0,
            expired_settlements: 0,
            compensated_settlements: 0,
            contested_claims: 0,
            external: [None; 16],
        };
        // At most sixteen milestones. A dispute can overlap any settlement
        // state. Terminal findings remain visible after the order closes.
        for (index, claim) in self.c.schedule.iter().enumerate() {
            let row = self.milestones.get(&claim.id).ok_or(R::Evidence)?;
            let contested = !row.cancelled && row.objection.is_some() && row.resolution.is_none();
            status.contested_claims += u64::from(contested);
            if let Some(outside) = &row.outside {
                use reads::ExternalDispositionV1;
                let view = outside.view()?;
                let disposition = if row.paid {
                    ExternalDispositionV1::Released
                } else if self.stage == StageV1::Closed || row.cancelled || view.cancelled {
                    ExternalDispositionV1::Cancelled
                } else {
                    status.unresolved_external_claims += 1;
                    ExternalDispositionV1::Open
                };
                *status.external.get_mut(index).ok_or(R::Capacity)? =
                    Some(reads::ExternalClaimV1 {
                        deadline: claim.deadline,
                        residual_risk: outside.terms().residual_risk,
                        local_consent: view.local,
                        common_consent: view.common,
                        foreign_consent: view.foreign,
                        backed: view.finalized && !view.cancelled,
                        finality: row.settlement.map(|s| s.0),
                        contested,
                        disposition,
                    });
            }
            match row.settlement {
                Some((FinalityV1::Pending, _)) => status.pending_settlements += 1,
                Some((FinalityV1::Covered, _)) => status.covered_settlements += 1,
                Some((FinalityV1::Expired, _)) => status.expired_settlements += 1,
                Some((FinalityV1::Compensated, _)) => status.compensated_settlements += 1,
                None => {}
            }
        }
        Ok(status)
    }

    // Only a committed transition can finish an application. Silence is
    // never counted as a refusal or as evidence of repayment quality.
    pub(super) fn record_outcome(
        &self,
        action: &ActionV1,
        counts: &mut reads::ApplicationOutcomesV1,
    ) -> Result<()> {
        if matches!(action, ActionV1::Apply(_)) {
            counts.filed = add(counts.filed, 1)?;
            counts.live = add(counts.live, 1)?;
        }
        if self.stage != StageV1::Closed {
            if matches!(action, ActionV1::WriteOff(_)) {
                counts.impaired = add(counts.impaired, 1)?;
            }
            return Ok(());
        }
        counts.live = sub(counts.live, 1)?;
        let counter = if self.refusals.len() == self.c.providers.len() {
            &mut counts.refused
        } else if matches!(action, ActionV1::Decline) {
            if self.quotes.is_empty() {
                &mut counts.withdrawn
            } else {
                &mut counts.declined
            }
        } else if self.loss.is_some() {
            if matches!(action, ActionV1::Recover { .. }) {
                counts.impaired = sub(counts.impaired, 1)?;
                &mut counts.recovered
            } else {
                &mut counts.covered
            }
        } else if self.milestones.values().any(|row| row.paid) {
            &mut counts.repaid
        } else if self.upfront_released {
            &mut counts.upfront_only
        } else {
            &mut counts.lapsed
        };
        *counter = add(*counter, 1)?;
        Ok(())
    }

    pub(super) fn retained(&self) -> bool {
        self.subscribed && (self.stage != StageV1::Closed || self.has_paid())
    }
    pub(super) fn custody(&self, m: &MandateV1) -> Result<u64> {
        use StageV1::*;
        let mut n = self.protection;
        if m.funding == FundingV1::Subscribed {
            n = add(
                n,
                if self.stage == Selected && self.subscribed {
                    self.c.principal
                } else {
                    self.undrawn
                },
            )?;
        }
        if m.funding == FundingV1::Productive {
            let held = if self.stage == Selected && self.subscribed {
                self.c.junior()?
            } else {
                self.junior_undrawn
            };
            n = add(n, held)?;
        }
        if self.stage == Reserved {
            if self.owner_paid {
                n = add(n, self.c.own)?;
            }
            for (payer, amount) in &self.c.deposits {
                if self.depositors.contains(payer) {
                    n = add(n, *amount)?;
                }
            }
        }
        Ok(n)
    }
    pub(super) fn junior_released(&self) -> Result<u64> {
        self.c
            .schedule
            .iter()
            .filter(|c| self.milestones.get(&c.id).is_some_and(|r| r.paid))
            .map(|c| c.junior)
            .try_fold(0, add)
    }

    pub(super) fn senior_exposure(&self) -> Result<u64> {
        add(
            sub(self.outstanding, self.junior_open)?,
            sub(self.undrawn, self.junior_undrawn)?,
        )
    }

    pub(super) fn released(&self) -> Result<u64> {
        self.c
            .schedule
            .iter()
            .filter(|c| self.milestones.get(&c.id).is_some_and(|r| r.paid))
            .map(|c| c.amount)
            .try_fold(0, add)
    }
    pub(super) fn has_paid(&self) -> bool {
        self.upfront_released || self.milestones.values().any(|m| m.paid)
    }

    /// External receipts stay consumed even after the custodian certifies a refund.
    pub(super) fn outside_titles(&self) -> impl Iterator<Item = Id> + '_ {
        self.milestones
            .values()
            .filter_map(|row| row.outside.as_ref())
            .flat_map(|s| s.active_titles())
    }
    pub(super) fn open(
        c: CommitmentV1,
        m: &MandateV1,
        signer: &AccountId,
        height: u64,
    ) -> Result<Self> {
        require(signer, &c.producer)?;
        c.validate(m)?;
        if !matches!(m.funding, FundingV1::Subscribed | FundingV1::Productive) {
            return Err(R::Unauthorized);
        }
        if !(m.starts..=m.review).contains(&height) {
            return Err(R::Closed);
        }
        if height >= c.quote_until || c.order == m.facility {
            return Err(R::InvalidTerms);
        }
        let milestones = c
            .schedule
            .iter()
            .map(|v| {
                Ok((
                    v.id,
                    Milestone {
                        outside: v.settlement.map(guidance::SettlementV1::new).transpose()?,
                        ..Milestone::default()
                    },
                ))
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            c,
            revision: 0,
            stage: StageV1::Quoting,
            quotes: BTreeMap::new(),
            refusals: BTreeMap::new(),
            selected: None,
            approvals: BTreeMap::new(),
            subscribed: false,
            owner_paid: false,
            depositors: std::collections::BTreeSet::new(),
            upfront_released: false,
            milestones,
            outstanding: 0,
            junior_open: 0,
            junior_undrawn: 0,
            junior_lost: 0,
            junior_recovered: 0,
            undrawn: 0,
            protection: 0,
            lost: 0,
            recovered: 0,
            fees_paid: 0,
            fee_waived: 0,
            loss: None,
            workout: None,
            valuation: None,
            fee_lapsed_at: None,
            plant: false,
            commissioning: None,
        })
    }

    fn provider(&self) -> Result<&AccountId> {
        self.selected.as_ref().ok_or(R::Pending)
    }

    fn quote(&self) -> Result<&QuoteV1> {
        self.quotes.get(self.provider()?).ok_or(R::Evidence)
    }

    // The selected fee can still be earned until the first cancellation,
    // missed commissioning, write-off or discharge. Amendments cannot reprice the original quote.
    pub(super) fn pending_fee(&self) -> Result<u64> {
        if !self.subscribed
            || self.fee_lapsed_at.is_some()
            || matches!(self.stage, StageV1::Closed | StageV1::Impaired)
            || self.milestones.values().any(|row| row.cancelled)
        {
            return Ok(0);
        }
        Ok(self.quote()?.fee)
    }

    // Reservation must precede or coincide with the first possible draw. A
    // longer title or quotation cannot keep a missed draw window open.
    fn reservation_deadline(&self) -> Result<u64> {
        let first = self.c.schedule.first().ok_or(R::Evidence)?.earliest;
        let deadline = first.min(self.c.title_until);
        Ok(if self.selected.is_some() {
            deadline.min(self.quote()?.valid_until)
        } else {
            deadline
        })
    }

    // The first release window to close ends the chance to start. A later one
    // cannot carry the producer's own funds and customer deposits to the supplier
    // after part of the finance has already expired.
    fn start_deadline(&self) -> Result<u64> {
        self.c
            .schedule
            .iter()
            .map(|c| c.deadline)
            .min()
            .ok_or(R::Evidence)
    }

    // Start requires the exact original mandate. Every successor, including
    // Resume, advances the sequence. A temporary refusal alone does not lapse it.
    fn start_lapsed(&self, book: &Book, m: &MandateV1, h: u64) -> Result<bool> {
        Ok(book.terms != *m || h > m.review || h > self.start_deadline()?)
    }

    fn require_payer(&self, signer: &AccountId) -> Result<()> {
        if ![&self.c.producer, &self.c.buyer].contains(&signer) {
            return Err(R::Unauthorized);
        }
        Ok(())
    }

    pub(super) fn selection(&self) -> Result<Id> {
        digest(&(
            digest(&self.c)?,
            self.provider()?.clone(),
            digest(self.quote()?)?,
        ))
    }

    fn fresh_certificate(&self, evidence: Id) -> bool {
        evidence != [0; 32]
            && evidence != self.c.title
            && !self
                .quotes
                .values()
                .any(|q| q.evidence == evidence || q.fx == Some(evidence))
            && !self.refusals.values().any(|v| *v == evidence)
            && !self.approvals.values().any(|v| *v == evidence)
            && !self.milestones.values().any(|row| {
                row.inspection
                    .iter()
                    .chain(&row.resolution)
                    .any(|proof| proof.inspection == evidence)
                    || row.objection == Some(evidence)
                    || row.superseded_pending == Some(evidence)
                    || row
                        .outside
                        .as_ref()
                        .is_some_and(|s| s.contains_evidence(evidence))
                    || row.settlement.is_some_and(|(_, proof)| proof == evidence)
            })
    }

    // Releasing the last draw and cancelling the last unused draw have
    // the same effect on service. A wholly unused order closes normally.
    fn draws_resolved(&mut self) {
        if self.undrawn == 0 {
            self.stage = if self.plant && self.outstanding != 0 {
                StageV1::Commissioning
            } else {
                StageV1::Current
            };
        }
    }

    // The authenticated cut or execution height bounds retained evidence.
    // Reaching maturity alone does not mutate an idle order.
    pub(super) fn validate_at(&self, m: &MandateV1, height: u64) -> Result<()> {
        if self.fee_lapsed_at.is_some_and(|at| at > height)
            || (self.workout.is_some() && height <= self.c.due)
        {
            return Err(R::Evidence);
        }
        self.validate(m)
    }

    pub(super) fn validate(&self, m: &MandateV1) -> Result<()> {
        self.c.validate(m)?;
        if !matches!(m.funding, FundingV1::Subscribed | FundingV1::Productive) {
            return Err(R::Unauthorized);
        }
        let waiting = self.plant && self.commissioning.is_none();
        if self.stage == StageV1::Facility
            || (self.plant
                && (m.rules.priority == confirmed_order_priority()
                    || !self.subscribed
                    || !self.c.has_commissioning_window()
                    || matches!(self.stage, StageV1::Quoting | StageV1::Selected)))
            || self.commissioning.is_some_and(|evidence| {
                !self.plant
                    || !self.fresh_certificate(evidence)
                    || !self.has_paid()
                    || !matches!(
                        self.stage,
                        StageV1::Current | StageV1::Workout | StageV1::Impaired | StageV1::Closed
                    )
            })
            || (self.stage == StageV1::Commissioning && (!waiting || self.outstanding == 0))
            || (self.stage == StageV1::Workout && self.workout.is_none())
            || (waiting
                && (self.stage == StageV1::Current || self.fees_paid != 0 || self.fee_waived != 0))
            || self
                .fee_lapsed_at
                .is_some_and(|h| !waiting || h <= self.c.due)
            || (self.fee_lapsed_at.is_some() && self.quote()?.fee == 0)
            // Every workout is after maturity. Cancellation can have
            // discharged the fee already, before the long-stop expired.
            || (waiting
                && self.workout.is_some()
                && self.fee_lapsed_at.is_none()
                && !self.milestones.values().any(|row| row.cancelled)
                && self.quote()?.fee > 0)
            || self
                .workout
                .is_some_and(|w| w == [0; 32] || self.commissioning == Some(w))
            || self.valuation.is_some() != self.loss.is_some()
            || self.valuation.is_some_and(|v| {
                v == [0; 32] || self.commissioning == Some(v) || self.workout == Some(v)
            })
            || (self.stage == StageV1::Quoting && self.selected.is_some())
            || (!matches!(self.stage, StageV1::Quoting | StageV1::Closed)
                && self.selected.is_none())
            || (!self.subscribed
                && (self.protection != 0
                    || !matches!(
                        self.stage,
                        StageV1::Quoting | StageV1::Selected | StageV1::Closed
                    )))
            || self.milestones.len() != self.c.schedule.len()
            || self.quotes.len() + self.refusals.len() > self.c.providers.len()
            || self.approvals.len() > 5
            || self
                .depositors
                .iter()
                .any(|a| !self.c.deposits.iter().any(|(payer, _)| a == payer))
            || (self.upfront_released
                && (self.depositors.len() != self.c.deposits.len()
                    || (self.c.own > 0 && !self.owner_paid)))
            || self.recovered > self.lost
            || self.junior_recovered > self.junior_lost
            || (self.stage == StageV1::Impaired)
                != (self.lost > self.recovered || self.junior_lost > self.junior_recovered)
            || (self.loss.is_none() && (self.lost != 0 || self.junior_lost != 0))
            || (self.loss.is_some()
                && (self.workout.is_none()
                    || !matches!(self.stage, StageV1::Impaired | StageV1::Closed)))
            || (self.fees_paid != 0 && self.fee_waived != 0)
            || ((self.fees_paid != 0 || self.fee_waived != 0)
                && (self.stage != StageV1::Closed
                    || self.fees_paid.max(self.fee_waived) != self.quote()?.fee
                    || self.loss.is_some()
                    || self.milestones.values().any(|v| !v.paid)))
            || (matches!(self.stage, StageV1::Closed | StageV1::Impaired)
                && (self.outstanding != 0 || self.protection != 0))
            || self
                .selected
                .as_ref()
                .is_some_and(|p| !self.quotes.contains_key(p))
            || (self.subscribed
                && !self
                    .approvers(m)
                    .iter()
                    .all(|a| self.approvals.contains_key(*a)))
            || self
                .quotes
                .keys()
                .any(|p| !self.c.providers.contains(p) || self.refusals.contains_key(p))
            || self
                .approvals
                .iter()
                .any(|(a, id)| !self.approvers(m).contains(&a) || *id == [0; 32])
            || self
                .refusals
                .iter()
                .any(|(p, id)| !self.c.providers.contains(p) || *id == [0; 32])
        {
            return Err(R::Evidence);
        }
        if !self.quotes.is_empty() {
            let application = digest(&self.c)?;
            for (provider, quote) in &self.quotes {
                self.validate_quote(provider, quote, m, application)?;
            }
        }
        let mut paid = 0;
        let mut pending = 0;
        let mut junior_pending = 0;
        for claim in &self.c.schedule {
            let row = self.milestones.get(&claim.id).ok_or(R::Evidence)?;
            let foreign = if let Some(outside) = &row.outside {
                if outside.view()?.foreign == Some(true) {
                    outside.terms().foreign
                } else {
                    None
                }
            } else {
                None
            };
            if row.foreign_signer.as_ref().map(digest).transpose()? != foreign
                || row.resolution.is_some() && row.objection.is_none()
                || row.objection == Some([0; 32])
                || row.superseded_pending.is_some_and(|prior| {
                    prior == [0; 32]
                        || row.settlement.is_none_or(|(state, proof)| {
                            state == FinalityV1::Pending || prior == proof
                        })
                })
                || row
                    .settlement
                    .is_some_and(|(_, evidence)| evidence == [0; 32])
                || row.inspection.iter().chain(&row.resolution).any(|proof| {
                    (proof.claim, proof.condition) != (claim.id, claim.condition)
                        || proof.inspection == [0; 32]
                })
                || (row.paid && row.objection.is_some() && row.resolution.is_none())
                || (row.cancelled && matches!(row.settlement, Some((FinalityV1::Pending, _))))
                || row.outside.as_ref().map(|s| s.terms()) != claim.settlement.as_ref()
                || (row.paid && row.outside.as_ref().is_some_and(|s| !s.backed()))
                || (row.cancelled
                    && row
                        .outside
                        .as_ref()
                        .is_some_and(|s| !s.is_empty() && !s.cancelled() && !s.consents_only()))
            {
                return Err(R::Evidence);
            }
            if row.paid {
                if row.cancelled
                    || row.inspection.is_none()
                    || !row
                        .resolution
                        .as_ref()
                        .or(row.inspection.as_ref())
                        .is_some_and(|x| x.accepted)
                    || !matches!(row.settlement, Some((FinalityV1::Covered, _)))
                {
                    return Err(R::Evidence);
                }
                paid = add(paid, claim.amount)?;
            } else if !row.cancelled {
                pending = add(pending, claim.amount)?;
                junior_pending = add(junior_pending, claim.junior)?;
            }
        }
        let junior_paid = self.junior_released()?;
        if add(self.junior_open, self.junior_lost)? > junior_paid
            || (matches!(
                self.stage,
                StageV1::Quoting | StageV1::Selected | StageV1::Reserved
            ) && paid != 0)
            || (self.subscribed
                && !matches!(
                    self.stage,
                    StageV1::Current | StageV1::Closed | StageV1::Impaired
                )
                && self.protection != self.quote()?.protection)
            || add(sub(self.outstanding, self.junior_open)?, self.lost)? > sub(paid, junior_paid)?
            || self.junior_undrawn > self.undrawn
            || (matches!(self.stage, StageV1::Reserved | StageV1::Working)
                && (self.undrawn != pending || junior_pending != self.junior_undrawn))
            || self.protection > sub(self.c.principal, self.c.junior()?)?
            || (matches!(
                self.stage,
                StageV1::Current
                    | StageV1::Commissioning
                    | StageV1::Workout
                    | StageV1::Impaired
                    | StageV1::Closed
            ) && self.undrawn != 0)
        {
            return Err(R::Evidence);
        }
        Ok(())
    }

    fn validate_quote(
        &self,
        a: &AccountId,
        q: &QuoteV1,
        m: &MandateV1,
        application: Id,
    ) -> Result<()> {
        if q.application != application
            || q.rights != self.c.rights
            || q.group == [0; 32]
            || self.c.groups.contains(&q.group)
            || self
                .quotes
                .iter()
                .any(|(actor, v)| actor != a && v.group == q.group)
        {
            return Err(R::Conflict);
        }
        if q.evidence == [0; 32] || q.fx == Some([0; 32]) || q.dealer < self.c.dealer {
            return Err(R::Evidence);
        }
        if q.fee > m.limits.fee
            || q.valid_until <= self.c.quote_until
            || q.protection > sub(self.c.principal, self.c.junior()?)?
        {
            return Err(R::InvalidTerms);
        }
        Ok(())
    }

    fn accept_quote(&self, a: &AccountId, height: u64) -> Result<()> {
        if !self.c.providers.contains(a) {
            return Err(R::Unauthorized);
        }
        if height > self.c.quote_until {
            return Err(R::Expired);
        }
        if self.quotes.contains_key(a) || self.refusals.contains_key(a) {
            return Err(R::Duplicate);
        }
        Ok(())
    }

    // The order has one signed assent from each affected party. Merely naming
    // a provider or referencing a bank's data space cannot generate this set.
    fn approvers<'a>(&'a self, m: &'a MandateV1) -> [&'a AccountId; 5] {
        [
            &self.c.buyer,
            &self.c.supplier,
            &self.c.inspector,
            &m.auditor,
            &m.custodian,
        ]
    }

    pub(super) fn step(
        &mut self,
        book: &mut Book,
        m: &MandateV1,
        signer: &AccountId,
        op: &OperationV1,
        height: u64,
        cash: &mut Vec<Cash>,
    ) -> Result<()> {
        use ActionV1::*;
        use StageV1::*;
        let initial_stage = self.stage;
        let funding = m.funding;
        let current = book.terms == *m && book.admits(height);
        if op.business != self.c.order || op.mandate != self.c.mandate || op.prior != self.revision
        {
            return Err(R::Stale);
        }
        if matches!(
            op.action,
            Quote(_) | Choose(_) | Approve { .. } | Subscribe | Reserve | Deposit | Start
        ) && !current
        {
            return Err(R::Closed);
        }
        let previous_fee = self.pending_fee()?;
        let lapse_fee =
            previous_fee != 0 && self.plant && self.commissioning.is_none() && height > self.c.due;
        match &op.action {
            Quote(q) if initial_stage == Quoting => {
                self.accept_quote(signer, height)?;
                self.validate_quote(signer, q, m, digest(&self.c)?)?;
                self.quotes.insert(signer.clone(), *q);
            }
            Refuse(reason) if initial_stage == Quoting => {
                self.accept_quote(signer, height)?;
                if *reason == [0; 32] {
                    return Err(R::Evidence);
                }
                self.refusals.insert(signer.clone(), *reason);
            }
            Decline
                if initial_stage == Quoting || (initial_stage == Selected && !self.subscribed) =>
            {
                require(signer, &self.c.producer)?;
                self.stage = Closed;
            }
            Choose(provider) if initial_stage == Quoting => {
                require(signer, &self.c.producer)?;
                if height <= self.c.quote_until
                    || self.quotes.len() + self.refusals.len() < 2
                    || (!self.quotes.contains_key(&self.c.service_provider)
                        && !self.refusals.contains_key(&self.c.service_provider))
                {
                    return Err(R::Pending);
                }
                let quote = self.quotes.get(provider).ok_or(R::Evidence)?;
                if height > quote.valid_until || height > self.reservation_deadline()? {
                    return Err(R::Expired);
                }
                book.check_award(&self.c, height, None)?;
                self.selected = Some(provider.clone());
                self.stage = Selected;
            }
            Approve {
                selection,
                evidence,
            } if initial_stage == Selected => {
                if !self.approvers(m).contains(&signer) {
                    return Err(R::Unauthorized);
                }
                if height > self.reservation_deadline()? {
                    return Err(R::Expired);
                }
                book.check_award(&self.c, height, None)?;
                if *selection != self.selection()? || *evidence == [0; 32] {
                    return Err(R::Evidence);
                }
                if self.approvals.contains_key(signer) {
                    return Err(R::Duplicate);
                }
                self.approvals.insert(signer.clone(), *evidence);
            }
            Subscribe if initial_stage == Selected => {
                require(signer, self.provider()?)?;
                if self.subscribed {
                    return Err(R::Duplicate);
                }
                if height > self.reservation_deadline()? {
                    return Err(R::Expired);
                }
                if !self
                    .approvers(m)
                    .into_iter()
                    .all(|role| self.approvals.contains_key(role))
                {
                    return Err(R::Pending);
                }
                let stake = self.quote()?.protection;
                book.check_award(&self.c, height, Some(stake))?;
                if funding == FundingV1::Productive {
                    book.guidance_period(height)?;
                }
                let pool = if funding == FundingV1::Subscribed {
                    self.c.principal
                } else {
                    self.c.junior()?
                };
                let deposit = add(pool, stake)?;
                if deposit > 0 {
                    cash.push(Cash::Lock(deposit));
                }
                self.subscribed = true;
                self.protection = stake;
            }
            Reserve if initial_stage == Selected => {
                require(signer, &m.manager)?;
                if !self.subscribed {
                    return Err(R::Pending);
                }
                if height > self.reservation_deadline()? {
                    return Err(R::Expired);
                }
                book.reserve(m, &self.c, self.protection, height)?;
                self.plant = book.requires_commissioning(&self.c)?;
                self.undrawn = self.c.principal;
                self.junior_undrawn = self.c.junior()?;
                self.stage = Reserved;
            }
            Deposit if initial_stage == Reserved => {
                if height > self.start_deadline()? {
                    return Err(R::Expired);
                }
                let amount = if *signer == self.c.producer {
                    if self.owner_paid || self.c.own == 0 {
                        return Err(R::Duplicate);
                    }
                    self.owner_paid = true;
                    self.c.own
                } else {
                    let (_, amount) = self
                        .c
                        .deposits
                        .iter()
                        .find(|(payer, _)| payer == signer)
                        .ok_or(R::Unauthorized)?;
                    if !self.depositors.insert(signer.clone()) {
                        return Err(R::Duplicate);
                    }
                    *amount
                };
                cash.push(Cash::Lock(amount));
            }
            Start if initial_stage == Reserved => {
                require(signer, &m.manager)?;
                if height > self.start_deadline()? {
                    return Err(R::Expired);
                }
                if (!self.owner_paid && self.c.own > 0)
                    || self.depositors.len() != self.c.deposits.len()
                {
                    return Err(R::Pending);
                }
                let upfront = add(self.c.own, self.c.deposit_total()?)?;
                if upfront > 0 {
                    if self
                        .milestones
                        .values()
                        .any(|r| r.outside.as_ref().is_some_and(|s| !s.backed()))
                    {
                        return Err(R::Pending);
                    }
                    self.upfront_released = true;
                    cash.push(Cash::Pay(self.c.supplier.clone(), upfront));
                }
                self.stage = Working;
            }
            Settlement { claim, action } if matches!(initial_stage, Reserved | Working) => {
                let review = action.is_cancel() && signer == &m.appeal;
                let fresh = !review || self.fresh_certificate(action.evidence);
                // Close intake after start lapses. A pledge still requires a
                // signed cancellation even when consent alone could expire.
                if initial_stage == Reserved
                    && !action.is_cancel()
                    && self.start_lapsed(book, m, height)?
                {
                    return Err(R::Closed);
                }
                let row = self.milestones.get_mut(claim).ok_or(R::Evidence)?;
                if row.paid || row.cancelled {
                    return Err(R::Closed);
                }
                if !action.is_cancel()
                    && (!book.can_release(m, height)
                        || row.objection.is_some() && row.resolution.is_none()
                        || matches!(
                            row.settlement,
                            Some((FinalityV1::Compensated | FinalityV1::Expired, _))
                        ))
                {
                    return Err(R::Closed);
                }
                let settlement = row.outside.as_mut().ok_or(R::Evidence)?;
                if action.is_cancel() && settlement.cancelled() {
                    return Err(R::Closed);
                }
                if !fresh {
                    return Err(R::Evidence);
                }
                let actor = digest(signer)?;
                settlement.apply(guidance::SettlementEventV1 {
                    operation: op.operation,
                    actor,
                    height,
                    action: *action,
                })?;
                if matches!(action.change, guidance::SettlementChangeV1::Consent { .. })
                    && settlement.terms().foreign == Some(actor)
                {
                    row.foreign_signer = Some(signer.clone());
                }
            }
            Inspect(proof) | Resolve(proof) if initial_stage == Working => {
                let resolve = matches!(op.action, Resolve(_));
                require(
                    signer,
                    if resolve {
                        &m.appeal
                    } else {
                        &self.c.inspector
                    },
                )?;
                let claim = self
                    .c
                    .schedule
                    .iter()
                    .find(|c| c.id == proof.claim)
                    .ok_or(R::Evidence)?;
                if proof.inspection == [0; 32] || claim.condition != proof.condition {
                    return Err(R::Evidence);
                }
                if height < claim.earliest {
                    return Err(R::Pending);
                }
                let row = self.milestones.get_mut(&proof.claim).ok_or(R::Evidence)?;
                if row.paid || row.cancelled || row.resolution.is_some() {
                    return Err(R::Closed);
                }
                if resolve {
                    if row.objection.is_none() {
                        return Err(R::Pending);
                    }
                    if proof.accepted && row.inspection.is_none() {
                        return Err(R::Evidence);
                    }
                    row.resolution = Some(*proof);
                } else {
                    if row.inspection.is_some() {
                        return Err(R::Duplicate);
                    }
                    row.inspection = Some(*proof);
                }
            }
            Dispute { claim, objection } if initial_stage == Working => {
                let counterparty = self.milestones.get(claim).is_some_and(|row| {
                    row.foreign_signer.as_ref() == Some(signer)
                        && row.outside.as_ref().is_some_and(|s| !s.cancelled())
                });
                if ![
                    &self.c.producer,
                    &self.c.supplier,
                    &self.c.buyer,
                    self.provider()?,
                ]
                .contains(&signer)
                    && !counterparty
                {
                    return Err(R::Unauthorized);
                }
                let row = self.milestones.get_mut(claim).ok_or(R::Evidence)?;
                if row.paid || row.cancelled || row.objection.is_some() {
                    return Err(R::Closed);
                }
                if *objection == [0; 32] {
                    return Err(R::Evidence);
                }
                row.objection = Some(*objection);
            }
            Reconcile {
                claim,
                status,
                evidence,
            } if initial_stage == Working => {
                let terms = self
                    .c
                    .schedule
                    .iter()
                    .find(|item| item.id == *claim)
                    .ok_or(R::Evidence)?;
                // A cancellation and a compensation are independent findings,
                // even when the original reviewer signs both in the same block.
                let fresh = *status != FinalityV1::Compensated || self.fresh_certificate(*evidence);
                let row = self.milestones.get_mut(claim).ok_or(R::Evidence)?;
                let pending = matches!(row.settlement, Some((FinalityV1::Pending, _)));
                if *status == FinalityV1::Covered
                    && row.outside.as_ref().is_some_and(|s| !s.backed())
                {
                    return Err(R::Pending);
                }
                if *status == FinalityV1::Compensated {
                    require(signer, &m.appeal)?;
                    if !pending {
                        return Err(R::Pending);
                    }
                    if !fresh {
                        return Err(R::Evidence);
                    }
                } else {
                    require(signer, &m.custodian)?;
                }
                match status {
                    FinalityV1::Expired if height <= terms.deadline => return Err(R::Pending),
                    FinalityV1::Pending if pending => return Err(R::Duplicate),
                    FinalityV1::Pending
                        if height > terms.deadline || !book.can_release(m, height) =>
                    {
                        return Err(R::Expired);
                    }
                    FinalityV1::Covered if !pending && height > terms.deadline => {
                        return Err(R::Expired);
                    }
                    _ => (),
                }
                if row
                    .settlement
                    .is_some_and(|(_, original)| original == *evidence)
                {
                    return Err(R::Evidence);
                }
                if *evidence == [0; 32] {
                    return Err(R::Evidence);
                }
                if row.paid
                    || row.cancelled
                    || !matches!(row.settlement, None | Some((FinalityV1::Pending, _)))
                {
                    return Err(R::Closed);
                }
                row.superseded_pending = row.settlement.map(|(_, proof)| proof);
                row.settlement = Some((*status, *evidence));
            }
            Release(id) if initial_stage == Working => {
                require(signer, &m.manager)?;
                if !book.can_release(m, height) {
                    return Err(R::Closed);
                }
                let claim = self
                    .c
                    .schedule
                    .iter()
                    .find(|c| c.id == *id)
                    .ok_or(R::Evidence)?;
                if height < claim.earliest {
                    return Err(R::Pending);
                }
                if height > claim.deadline || height > self.c.title_until {
                    return Err(R::Expired);
                }
                let row = self.milestones.get_mut(id).ok_or(R::Evidence)?;
                if row.paid || row.cancelled {
                    return Err(R::Duplicate);
                }
                if row.objection.is_some() && row.resolution.is_none() {
                    return Err(R::Conflict);
                }
                if row.outside.as_ref().is_some_and(|s| !s.backed()) {
                    return Err(R::Pending);
                }
                if !row
                    .resolution
                    .as_ref()
                    .or(row.inspection.as_ref())
                    .is_some_and(|r| r.accepted)
                    || !matches!(row.settlement, Some((FinalityV1::Covered, _)))
                {
                    return Err(R::Evidence);
                }
                if funding == FundingV1::Productive {
                    book.draw(claim, height)?;
                }
                row.paid = true;
                let recipient = if m.rules.priority == confirmed_order_priority() {
                    &self.c.supplier
                } else {
                    &self.c.producer
                };
                let n = claim.amount;
                self.outstanding = add(self.outstanding, n)?;
                self.undrawn = sub(self.undrawn, n)?;
                let totals = &mut book.totals;
                totals.outstanding = add(totals.outstanding, n)?;
                totals.undrawn = sub(totals.undrawn, n)?;
                totals.released = add(totals.released, n)?;
                if funding == FundingV1::Productive {
                    let issue = sub(n, claim.junior)?;
                    totals.reserved_issue = sub(totals.reserved_issue, issue)?;
                    totals.issued = add(totals.issued, issue)?;
                    if claim.junior > 0 {
                        self.junior_undrawn = sub(self.junior_undrawn, claim.junior)?;
                        self.junior_open = add(self.junior_open, claim.junior)?;
                        totals.junior_undrawn = sub(totals.junior_undrawn, claim.junior)?;
                        totals.junior_released = add(totals.junior_released, claim.junior)?;
                        cash.push(Cash::Pay(self.c.supplier.clone(), claim.junior));
                    }
                    if issue > 0 {
                        cash.push(Cash::Issue(recipient.clone(), issue));
                    }
                } else {
                    cash.push(Cash::Pay(recipient.clone(), n));
                }
                self.draws_resolved();
            }
            Expire if matches!(initial_stage, Quoting | Selected | Reserved | Working) => {
                self.expire(book, m, height, lapse_fee, cash)?;
            }
            // Anyone can clear an impossible fee. This does not discharge
            // any principal, external claim, protection or unused draw.
            Expire if initial_stage == Commissioning && lapse_fee => {}
            Commission(evidence) if initial_stage == Commissioning => {
                if signer == &m.appeal {
                    if height <= self.c.review_at()? {
                        return Err(R::Pending);
                    }
                } else {
                    require(signer, &self.c.inspector)?;
                }
                if height > self.c.due {
                    return Err(R::Expired);
                }
                if !self.fresh_certificate(*evidence) {
                    return Err(R::Evidence);
                }
                self.commissioning = Some(*evidence);
                self.stage = Current;
            }
            Repay(n)
                if matches!(
                    initial_stage,
                    Current | StageV1::Workout | Working | Commissioning
                ) =>
            {
                self.require_payer(signer)?;
                // No ordinary service during construction. After the inclusive
                // long-stop a payer can cure arrears without waiting for either
                // the inspector or manager. A partial cure leaves the remainder
                // overdue and does not create write-off authority.
                // A pending external receipt can keep an undrawn claim open
                // after its last release height. That claim remains reserved.
                if self.plant && self.commissioning.is_none() && height <= self.c.due {
                    return Err(R::Pending);
                }
                if *n == 0 || *n > self.outstanding {
                    return Err(R::Limit);
                }
                let senior = sub(self.outstanding, self.junior_open)?;
                let junior = n.saturating_sub(senior);
                if junior > 0 && self.undrawn > self.junior_undrawn {
                    // Subordinated money cannot exit ahead of later senior draws.
                    return Err(R::Pending);
                }
                book.discharge(
                    &self.c,
                    self.senior_exposure()?,
                    *n,
                    junior,
                    self.protection,
                )?;
                self.junior_open = sub(self.junior_open, junior)?;
                self.outstanding = sub(self.outstanding, *n)?;
                book.totals.outstanding = sub(book.totals.outstanding, *n)?;
                cash.push(Cash::Lock(*n));
                self.collect(book, m, *n, junior, cash)?;
            }
            PayFee if initial_stage == Current && self.outstanding == 0 => {
                // Either principal payer may explicitly fund the final fee.
                // Lock always debits this operation's signer.
                self.require_payer(signer)?;
                let fee = self.quote()?.fee;
                if fee == 0 {
                    return Err(R::Closed);
                }
                cash.push(Cash::Lock(fee));
                cash.push(Cash::Pay(self.provider()?.clone(), fee));
                self.fees_paid = fee;
                book.totals.fees = add(book.totals.fees, fee)?;
                self.stage = Closed;
            }
            WaiveFee(amount) if initial_stage == Current && self.outstanding == 0 => {
                // Sunset cannot extinguish a creditor's claim. Only the
                // original payee can relinquish it, for the full quoted fee.
                require(signer, self.provider()?)?;
                if height <= m.expires && m.sequence > book.extinguished_through {
                    return Err(R::Pending);
                }
                if *amount == 0 || *amount != previous_fee {
                    return Err(R::InvalidTerms);
                }
                self.fee_waived = *amount;
                self.stage = Closed;
            }
            ActionV1::Workout(evidence)
                if matches!(initial_stage, Current | Commissioning) && self.outstanding > 0 =>
            {
                // After sunset the title custodian can record arrears if the old
                // operator disappears. Always use the original loan's officers.
                // The independent valuation and write-off still require its auditor.
                if signer != &m.manager {
                    require(signer, &m.custodian)?;
                    if height <= m.expires && m.sequence > book.extinguished_through {
                        return Err(R::Unauthorized);
                    }
                }
                if height <= self.c.due {
                    return Err(R::Pending);
                }
                if *evidence == [0; 32] || self.commissioning == Some(*evidence) {
                    return Err(R::Evidence);
                }
                self.workout = Some(*evidence);
                self.stage = StageV1::Workout;
            }
            WriteOff(r) if initial_stage == StageV1::Workout => {
                require(signer, &m.auditor)?;
                if r.valuation == [0; 32]
                    || self.commissioning == Some(r.valuation)
                    || self.workout == Some(r.valuation)
                    || r.outstanding != self.outstanding
                    || r.protected != self.senior_exposure()?.min(self.protection)
                {
                    return Err(R::Evidence);
                }
                let senior = self.senior_exposure()?;
                book.discharge(
                    &self.c,
                    senior,
                    self.outstanding,
                    self.junior_open,
                    self.protection,
                )?;
                self.lost = sub(senior, r.protected)?;
                self.junior_lost = self.junior_open;
                self.junior_open = 0;
                book.totals.junior_lost = add(book.totals.junior_lost, self.junior_lost)?;
                self.collect(book, m, r.protected, 0, cash)?;
                self.protection = sub(self.protection, r.protected)?;
                book.totals.realized = add(book.totals.realized, self.lost)?;
                book.totals.outstanding = sub(book.totals.outstanding, self.outstanding)?;
                self.outstanding = 0;
                self.loss = Some(op.operation);
                self.valuation = Some(r.valuation);
                self.stage = Impaired;
            }
            Recover { loss, amount } if initial_stage == Impaired => {
                if Some(*loss) != self.loss
                    || *amount == 0
                    || *amount
                        > add(
                            sub(self.lost, self.recovered)?,
                            sub(self.junior_lost, self.junior_recovered)?,
                        )?
                {
                    return Err(R::Limit);
                }
                let senior = (*amount).min(sub(self.lost, self.recovered)?);
                let junior = sub(*amount, senior)?;
                self.recovered = add(self.recovered, senior)?;
                self.junior_recovered = add(self.junior_recovered, junior)?;
                book.totals.recovered = add(book.totals.recovered, senior)?;
                book.totals.junior_recovered = add(book.totals.junior_recovered, junior)?;
                cash.push(Cash::Lock(*amount));
                self.collect(book, m, *amount, junior, cash)?;
            }
            _ => return Err(R::Closed),
        }
        if self.outstanding == 0
            && self.undrawn == 0
            && matches!(
                self.stage,
                Current | StageV1::Workout | Impaired | Commissioning
            )
        {
            if self.protection > 0 {
                cash.push(Cash::Refund(self.provider()?.clone(), self.protection));
                self.protection = 0;
            }
            if self.stage == Impaired {
                // The loss row remains permanent even when the last unit returns.
                // Never turn a recovery into fee income or fresh loss authority.
                if self.recovered == self.lost && self.junior_recovered == self.junior_lost {
                    self.stage = Closed;
                }
            } else {
                // A principal cure after the construction long-stop
                // cannot turn unfinished plant into fee-bearing service.
                self.stage = if (self.plant && self.commissioning.is_none())
                    || self.quote()?.fee == 0
                    || self.milestones.values().any(|v| v.cancelled)
                {
                    Closed
                } else {
                    Current
                };
            }
        }
        if lapse_fee {
            self.fee_lapsed_at = Some(height);
        }
        // Reserve room for the fee atomically with subscription. Payment
        // exchanges that reservation for realized fees in the same revision.
        let pending = add(sub(book.pending_fees, previous_fee)?, self.pending_fee()?)?;
        add(book.totals.fees, pending)?;
        book.pending_fees = pending;
        self.validate_at(m, height)?;
        book.validate()
    }

    fn collect(
        &self,
        book: &mut Book,
        m: &MandateV1,
        n: u64,
        junior: u64,
        cash: &mut Vec<Cash>,
    ) -> Result<()> {
        let returned = if m.funding == FundingV1::Productive {
            junior
        } else {
            n
        };
        let retire = sub(n, returned)?;
        if retire > 0 {
            cash.push(Cash::Retire(retire));
            book.totals.retired = add(book.totals.retired, retire)?;
        }
        if returned > 0 {
            cash.push(Cash::Pay(self.provider()?.clone(), returned));
            book.totals.returned = add(book.totals.returned, returned)?;
        }
        Ok(())
    }

    fn expire(
        &mut self,
        book: &mut Book,
        m: &MandateV1,
        h: u64,
        lapse_fee: bool,
        cash: &mut Vec<Cash>,
    ) -> Result<()> {
        use StageV1::*;
        let revoked =
            book.action == EconomicActionV1::Terminate || m.sequence <= book.extinguished_through;
        if matches!(self.stage, Quoting | Selected) {
            if !revoked && book.terms == *m && book.admits(h) && h <= self.reservation_deadline()? {
                // A paid-cost award can expire before the draw or quote.
                // A temporary capacity refusal cannot cancel a live offer.
                match book.check_award(&self.c, h, None) {
                    Err(R::Expired) => {}
                    Ok(()) => return Err(R::Pending),
                    Err(error) => return Err(error),
                }
            }
            if self.subscribed {
                let unused = if m.funding == FundingV1::Subscribed {
                    self.c.principal
                } else {
                    self.c.junior()?
                };
                let refund = add(unused, self.protection)?;
                if refund > 0 {
                    cash.push(Cash::Refund(self.provider()?.clone(), refund));
                }
                self.protection = 0;
            }
            self.stage = Closed;
            return Ok(());
        }
        // Once Start is impossible, return untouched funds together. An
        // unresolved external pledge still needs an authorized cancellation.
        let missed_start = self.stage == Reserved
            && self.start_lapsed(book, m, h)?
            && self.milestones.values().all(|row| {
                row.outside.as_ref().is_none_or(|s| {
                    s.is_empty() || s.cancelled() || (h > s.terms().deadline && s.consents_only())
                })
            });
        let mut unused = 0;
        let mut junior = 0;
        for c in &self.c.schedule {
            let row = self.milestones.get_mut(&c.id).ok_or(R::Evidence)?;
            if row.paid || row.cancelled || (!revoked && !missed_start && h <= c.deadline) {
                continue;
            }
            // The appeal reviewer keeps a disputed claim until its own deadline,
            // even after abolition. No release is possible later, so a reviewer
            // who never answers then leaves the refusal in place.
            if h <= c.deadline && row.objection.is_some() && row.resolution.is_none()
                || row.outside.as_ref().is_some_and(|s| {
                    !s.is_empty() && !s.cancelled() && (h <= c.deadline || !s.consents_only())
                })
                || matches!(row.settlement, Some((FinalityV1::Pending, _)))
            {
                continue;
            }
            row.cancelled = true;
            unused = add(unused, c.amount)?;
            junior = add(junior, c.junior)?;
            if m.funding == FundingV1::Productive {
                book.forget_slot(c)?;
            }
        }
        if unused == 0 {
            return if lapse_fee { Ok(()) } else { Err(R::Pending) };
        }
        book.discharge(
            &self.c,
            self.senior_exposure()?,
            unused,
            junior,
            self.protection,
        )?;
        self.undrawn = sub(self.undrawn, unused)?;
        book.totals.undrawn = sub(book.totals.undrawn, unused)?;
        if m.funding == FundingV1::Productive {
            book.totals.reserved_issue = sub(book.totals.reserved_issue, sub(unused, junior)?)?;
            self.junior_undrawn = sub(self.junior_undrawn, junior)?;
            book.totals.junior_undrawn = sub(book.totals.junior_undrawn, junior)?;
            if junior > 0 {
                cash.push(Cash::Refund(self.provider()?.clone(), junior));
            }
        } else {
            cash.push(Cash::Refund(self.provider()?.clone(), unused));
        }
        if self.undrawn == 0 {
            if self.stage == Reserved {
                if self.owner_paid {
                    cash.push(Cash::Refund(self.c.producer.clone(), self.c.own));
                }
                for (payer, amount) in &self.c.deposits {
                    if self.depositors.contains(payer) {
                        cash.push(Cash::Refund(payer.clone(), *amount));
                    }
                }
            }
            self.draws_resolved();
        }
        Ok(())
    }
}
