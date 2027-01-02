//! Per-facility accounting. Every transition runs on an unpublished copy. The
//! transaction publishes the copy only after all authorization and cash legs succeed.
use super::*;
use guidance::{
    BrakeStateV1, DrawSlotV1, ObservationV1, ReserveStateV1, project_schedule, quarter_close,
    reserve_room, uncovered,
};

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::producer_finance::BookV1")]
pub(super) struct Book {
    pub(super) terms: MandateV1,
    pub(super) action: EconomicActionV1,
    pub(super) revision: u64,
    pub(super) entries: u64,
    // Termination closes prior draw authority permanently, including after transfer.
    pub(super) extinguished_through: u64,
    pub(super) totals: TotalsV1,
    // Capacity for contractual fees, including subscribed orders awaiting
    // reservation. This is neither fee income nor a claim on custody.
    pub(super) pending_fees: u64,
    pub(super) live: u64,
    pub(super) administrator: Option<AccountId>,
    // A funded owner agreed to the existing mandate. Replacement terms
    // cannot reuse its reserve to secure additional work without new assent.
    renewal_required: bool,
    pub(super) civic_balance: u64,
    // Restricted share of totals.reserved_payouts after docket closure.
    pub(super) civic_reserved: u64,
    pub(super) clusters: BTreeMap<Id, u64>,
    // A party cannot reset its concentration limit by changing the disclosed
    // group while any of its funded or undrawn principal is still live.
    pub(super) producers: BTreeMap<AccountId, (Id, u64)>,
    // Dated authority stays consumed on an actual release, even after repayment.
    scheduled: BTreeMap<u64, u64>,
    // Rebuilt from the certified batch by journal replay. The new mandate
    // cannot admit an order against any unused amount of a prior seal.
    clearing: Option<SealedClearing>,
    // Only actual mints enter carry. A reserved claim may expire or remain disputed.
    drawn: BTreeMap<u64, u64>,
    vintage: Option<ObservationV1>,
    // A path change revokes admission, including if a later amendment
    // restores the old policy. Retain the close for carry and version checks.
    vintage_superseded: bool,
    brakes: BrakeStateV1,
    prior_brakes: BrakeStateV1,
    // Revisions always recompute from the last independently closed quarter.
    // No count supplied by a publisher can advance the recovery clock.
    prior_reserves: Option<ReserveStateV1>,
    reserves: Option<ReserveStateV1>,
    carry: u64,
    budget: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
struct SealedClearing {
    batch: guidance::PaidBatchV1,
    fills: BTreeMap<Id, u64>,
}

impl Book {
    pub(super) fn seal_clearing(
        &mut self,
        signer: &AccountId,
        batch: &guidance::PaidBatchV1,
        height: u64,
    ) -> Result<()> {
        require(signer, &self.terms.auditor)?;
        if !self.admits(height) || !self.administration_ready() {
            return Err(R::Closed);
        }
        if self
            .clearing
            .as_ref()
            .is_some_and(|prior| prior.batch.mandate == batch.mandate)
        {
            return Err(R::Duplicate);
        }
        let fills = batch.clear(&self.terms, height)?;
        if self.terms.funding == FundingV1::Productive && fills.values().any(|&n| n != 0) {
            self.guidance_period(height)?;
        }
        self.clearing = Some(SealedClearing {
            batch: batch.clone(),
            fills,
        });
        Ok(())
    }

    /// Project the already validated fills at the seal transition. No producer,
    /// receipt, individual award or explanation enters the origination index.
    pub(super) fn clearing_outcomes(&self, height: u64) -> Result<reads::ClearingOutcomesV1> {
        let seal = self.clearing.as_ref().ok_or(R::Evidence)?;
        let positive = seal.fills.values().filter(|&&fill| fill > 0).count();
        Ok(reads::ClearingOutcomesV1 {
            sealed_at: height,
            expires_at: seal.batch.policy.expires_at,
            zero_fill: u64::try_from(seal.fills.len() - positive).map_err(|_| R::Overflow)?,
            positive: u64::try_from(positive).map_err(|_| R::Overflow)?,
        })
    }

    /// A positive award must still be fileable. Check only the bounded,
    /// already allocated batch. Excluded rows make no claim on a receipt.
    pub(super) fn check_seal_availability(
        &self,
        order_taken: impl Fn(Id) -> bool,
        title_taken: impl Fn(Id) -> bool,
    ) -> Result<()> {
        let seal = self.clearing.as_ref().ok_or(R::Evidence)?;
        for row in &seal.batch.applications {
            if *seal.fills.get(&row.order).ok_or(R::Evidence)? == 0 {
                continue;
            }
            if row.order == self.terms.facility || order_taken(row.order) {
                return Err(R::Duplicate);
            }
            if title_taken(row.receipt) {
                return Err(R::Conflict);
            }
        }
        Ok(())
    }

    // Capture the certified purpose at reservation. A later seal can replace
    // this book's batch while older orders are still being serviced.
    pub(super) fn requires_commissioning(&self, c: &CommitmentV1) -> Result<bool> {
        if self.terms.rules.priority == confirmed_order_priority() {
            return Ok(false);
        }
        let batch = &self.clearing.as_ref().ok_or(R::Pending)?.batch;
        if batch.mandate != c.mandate || c.mandate != self.terms.id()? {
            return Err(R::Stale);
        }
        let producer = digest(&c.producer)?;
        let row = batch
            .applications
            .iter()
            .find(|row| {
                let same_title = row.receipt == c.title;
                row.order == c.order && same_title && row.producer == producer
            })
            .ok_or(R::Evidence)?;
        Ok(row.priority == guidance::PriorityV1::Plant)
    }

    /// Only a verified reimbursement can pay a producer for an invoice already
    /// paid. Own and sponsored contributions were counted in the certificate.
    /// Never collect them again as up-front transfers or pay the supplier twice.
    pub(super) fn check_award(
        &self,
        c: &CommitmentV1,
        height: u64,
        locked: Option<u64>,
    ) -> Result<()> {
        // Apply, Subscribe and Reserve all pass here. A provider must not lock
        // cash against an order that already contradicts the live assignment.
        if self
            .producers
            .get(&c.producer)
            .is_some_and(|(group, _)| *group != c.cluster)
        {
            return Err(R::Limit);
        }
        if self.terms.rules.priority == confirmed_order_priority() {
            return Ok(());
        }
        let seal = self.clearing.as_ref().ok_or(R::Pending)?;
        let batch = &seal.batch;
        if batch.mandate != c.mandate || c.mandate != self.terms.id()? {
            return Err(R::Stale);
        }
        // The first possible selection is strictly after the quote cutoff.
        if height >= batch.policy.expires_at || add(c.quote_until, 1)? >= batch.policy.expires_at {
            return Err(R::Expired);
        }
        let application = batch
            .applications
            .iter()
            .find(|row| row.order == c.order)
            .ok_or(R::Unauthorized)?;
        if application.receipt != c.title
            || application.producer != digest(&c.producer)?
            || c.own != 0
            || !c.deposits.is_empty()
            || c.junior()? != 0
        {
            return Err(R::Evidence);
        }
        if application.priority == guidance::PriorityV1::Plant && !c.has_commissioning_window() {
            return Err(R::InvalidTerms);
        }
        let fill = seal.fills.get(&c.order).copied().ok_or(R::Evidence)?;
        let required =
            guidance::mul_ceil(c.principal, batch.policy.first_loss_bp, guidance::BASIS)?;
        if c.principal > fill || locked.is_some_and(|n| n < required) {
            return Err(R::Limit);
        }
        Ok(())
    }

    pub(super) fn new(m: &MandateV1) -> Result<Self> {
        m.validate()?;
        if !matches!(m.funding, FundingV1::Subscribed | FundingV1::Productive) {
            return Err(R::Unauthorized);
        }
        let off = BrakeStateV1 {
            inflation: false,
            loss: false,
        };
        Ok(Self {
            terms: m.clone(),
            action: EconomicActionV1::Grant,
            revision: 0,
            entries: 0,
            extinguished_through: 0,
            totals: TotalsV1::default(),
            pending_fees: 0,
            live: 0,
            administrator: None,
            renewal_required: false,
            civic_balance: 0,
            civic_reserved: 0,
            clusters: BTreeMap::new(),
            producers: BTreeMap::new(),
            scheduled: BTreeMap::new(),
            clearing: None,
            drawn: BTreeMap::new(),
            vintage: None,
            vintage_superseded: false,
            brakes: off,
            prior_brakes: off,
            prior_reserves: None,
            reserves: None,
            carry: 0,
            budget: 0,
        })
    }

    pub(super) fn successor(&mut self, auth: &AuthorizationV1, m: &MandateV1) -> Result<()> {
        use EconomicActionV1::*;
        let old = &self.terms;
        if m.predecessor != Some(old.id()?)
            || m.sequence != add(old.sequence, 1)?
            || m.root != old.root
            || m.facility != old.facility
        {
            return Err(R::Stale);
        }
        match auth.action {
            Grant => return Err(R::Duplicate),
            Transfer if self.action != Terminate || m.manager == old.manager => {
                return Err(R::Unauthorized);
            }
            Transfer => (),
            _ if self.action == Terminate => return Err(R::Closed),
            Resume if self.action != Suspend => return Err(R::Conflict),
            Suspend | Amend if self.action == Suspend => return Err(R::Conflict),
            _ => (),
        }
        let mut fixed = old.clone();
        fixed.sequence = m.sequence;
        fixed.predecessor = m.predecessor;
        // Calendars, currencies and accepted liabilities never reset at handoff.
        if (matches!(auth.action, Suspend | Resume | Terminate) && fixed != *m)
            || (auth.action != Transfer && m.manager != old.manager)
            || m.currency != old.currency
            || m.starts != old.starts
            || m.funding != old.funding
            || m.limits.period != old.limits.period
            || m.civic_policy != old.civic_policy
            || m.limits.administration != old.limits.administration
            || m.limits.replenishment < old.limits.replenishment
        {
            return Err(R::Conflict);
        }
        let mut next = self.clone();
        next.action = auth.action;
        next.terms = m.clone();
        if auth.action == Terminate {
            next.extinguished_through = m.sequence;
        }
        if matches!(auth.action, Amend | Transfer) {
            next.renewal_required = self.administrator.is_some();
            if old.path != m.path && self.vintage.is_some() {
                next.vintage_superseded = true;
            }
        }
        next.validate()?;
        *self = next;
        Ok(())
    }

    pub(super) fn validate(&self) -> Result<()> {
        self.terms.validate()?;
        let l = self.terms.limits;
        let t = self.totals;
        reserve_room(l.gross_issue, t.issued, t.reserved_issue, 0)?;
        reserve_room(l.outstanding, t.outstanding, t.undrawn, 0)?;
        reserve_room(l.lifetime, t.released, t.undrawn, 0)?;
        reserve_room(add(l.loss, l.replenishment)?, t.realized, t.at_risk, 0)?;
        let exposure = add(t.outstanding, t.undrawn)?;
        if self.producers.len() > 1024 {
            return Err(R::Capacity);
        }
        let mut by_cluster = BTreeMap::<Id, u64>::new();
        for &(group, amount) in self.producers.values() {
            if amount == 0 {
                return Err(R::Evidence);
            }
            let total = by_cluster.entry(group).or_default();
            *total = add(*total, amount)?;
        }
        if by_cluster != self.clusters {
            return Err(R::Evidence);
        }
        let productive = self.terms.funding == FundingV1::Productive;
        if t.retired > t.issued
            || t.outstanding > t.released
            || t.at_risk > exposure
            || t.recovered > t.realized
            || t.custody
                < add(
                    add(t.administration, self.civic_balance)?,
                    t.reserved_payouts,
                )?
            || self.civic_reserved > t.reserved_payouts
            || t.junior_recovered > t.junior_lost
            || t.junior_lost > t.junior_released
            || add(t.reserved_issue, t.junior_undrawn)? != if productive { t.undrawn } else { 0 }
            || add(t.issued, t.junior_released)? != if productive { t.released } else { 0 }
            || self.clusters.values().any(|&n| n == 0 || n > l.cluster)
            || self.clusters.values().copied().try_fold(0, add)? != exposure
            || self.scheduled.values().any(|&n| n > l.period_issue)
            || (self.administrator.is_some() && t.administration != l.administration)
            || (self.administrator.is_none() && (t.administration != 0 || self.renewal_required))
            || (self.administrator.is_some()
                && !self.renewal_required
                && !self.administration_ready())
        {
            return Err(R::Limit);
        }
        Ok(())
    }

    /// Fresh intake requires explicit funding of the current mandate. An
    /// outstanding reserve still covers existing obligations during renewal.
    pub(super) fn administration_ready(&self) -> bool {
        self.administrator.as_ref() == Some(&self.terms.manager) && !self.renewal_required
    }

    /// The signed manager locks the replacement before the old owner is
    /// refunded. A continuing owner can expressly recommit its own reserve.
    pub(super) fn fund_administration(&mut self, signer: &AccountId) -> Result<Vec<Cash>> {
        require(signer, &self.terms.manager)?;
        let n = self.terms.limits.administration;
        let cash = match &self.administrator {
            None => vec![Cash::Lock(n)],
            Some(_) if !self.renewal_required => return Err(R::Duplicate),
            Some(owner) if owner == signer => Vec::new(),
            Some(owner) => vec![Cash::Lock(n), Cash::Refund(owner.clone(), n)],
        };
        self.administrator = Some(signer.clone());
        self.totals.administration = n;
        self.renewal_required = false;
        Ok(cash)
    }

    /// A later mandate deadline cannot extend an unwilling owner's lock.
    /// Completion by another signer always returns cash to the funder.
    pub(super) fn close_administration(
        &mut self,
        signer: &AccountId,
        height: u64,
        service: bool,
    ) -> Result<Cash> {
        let exiting = self.renewal_required && self.administrator.as_ref() == Some(signer);
        if self.live != 0
            || self.civic_balance != 0
            || service
            || (height <= self.terms.expires
                && self.action != EconomicActionV1::Terminate
                && !exiting)
        {
            return Err(R::Pending);
        }
        let owner = self.administrator.take().ok_or(R::Closed)?;
        let refund = Cash::Refund(owner, self.totals.administration);
        self.totals.administration = 0;
        self.renewal_required = false;
        Ok(refund)
    }

    /// Keep an unavailable guidance vintage distinct from a measured zero budget.
    pub(super) fn exposure(&self) -> reads::ExposureV1 {
        reads::ExposureV1 {
            administration_ready: self.administration_ready(),
            live_orders: self.live,
            guidance: self.vintage.filter(|_| !self.vintage_superseded).map(|x| {
                reads::GuidanceV1 {
                    quarter: x.quarter,
                    version: x.version,
                    expires_at: x.expires_at,
                    disputed: x.disputed,
                    reserves: self.reserves.map(|s| reads::ReserveReadV1 {
                        assessment: s.result,
                        queued: x.capital.queued,
                        protection: x.capital.protection,
                        import_gap: x.capital.import_gap,
                    }),
                    carry: self.carry,
                    budget: self.budget,
                }
            }),
        }
    }

    pub(super) fn admits(&self, height: u64) -> bool {
        !matches!(
            self.action,
            EconomicActionV1::Terminate | EconomicActionV1::Suspend
        ) && height >= self.terms.starts
            && height <= self.terms.review
    }

    /// The original order's deadline still applies after an amendment. Extinction
    /// invalidates older drawing powers permanently, including after a transfer.
    pub(super) fn can_release(&self, m: &MandateV1, height: u64) -> bool {
        !matches!(
            self.action,
            EconomicActionV1::Suspend | EconomicActionV1::Terminate
        ) && m.sequence > self.extinguished_through
            && height <= m.expires
    }

    fn period(&self, height: u64) -> Result<u64> {
        let delta = height.checked_sub(self.terms.starts).ok_or(R::Pending)?;
        add(
            delta
                .checked_div(self.terms.limits.period)
                .ok_or(R::InvalidTerms)?,
            1,
        )
    }

    pub(super) fn observe(&mut self, x: ObservationV1, height: u64) -> Result<()> {
        let mut next = self.clone();
        next.apply_close(x, height)?;
        *self = next;
        Ok(())
    }

    fn apply_close(&mut self, x: ObservationV1, height: u64) -> Result<()> {
        let policy = self.terms.path.ok_or(R::Unauthorized)?;
        let period = self.period(height)?;
        if x.quarter.checked_add(1) != Some(period)
            || x.version == 0
            || x.evidence == [0; 32]
            || x.publisher != policy.publisher
            || x.units != policy.units
            || x.available_at > height
            || height >= x.expires_at
        {
            return Err(R::Evidence);
        }
        if let Some(last) = self.vintage {
            if (x.quarter, x.version) <= (last.quarter, last.version) {
                return Err(R::Stale);
            }
            if x.quarter != last.quarter {
                // Charge each intervening actual draw. A missed close has
                // no new guidance budget. Iteration is bounded by the scheduling horizon.
                let first = add(last.quarter, 1)?;
                let draws = self.drawn.remove(&first).unwrap_or_default();
                self.carry = quarter_close(self.carry, draws, self.budget)?.carry;
                let mut skipped = 0u64;
                for (_, n) in self.drawn.range(..=x.quarter) {
                    skipped = add(skipped, *n)?;
                }
                self.carry = add(self.carry, skipped)?;
                self.drawn.retain(|p, _| *p > x.quarter);
                self.scheduled.retain(|p, _| *p > x.quarter);
                self.prior_brakes = self.brakes;
                self.prior_reserves = self.reserves.or(self.prior_reserves);
            }
        }
        // A disputed critical vintage deliberately closes admission. Do not
        // reject the notice and leave a previous, undisputed price in effect.
        self.vintage = Some(x);
        self.vintage_superseded = false;
        // Figures that cannot be assessed close admission in the same way. The
        // publisher can correct them with a later version.
        let assessed = if x.disputed || x.depth < policy.minimum_depth {
            None
        } else {
            policy
                .quota(
                    period,
                    height,
                    self.prior_brakes,
                    self.prior_reserves.as_ref(),
                    Some(&x),
                )
                .ok()
        };
        if let Some(q) = assessed {
            self.reserves = Some(q.reserves);
            self.brakes = q.state;
            self.budget = q.budget;
        } else {
            self.budget = 0;
            self.reserves = None;
            self.brakes = self.prior_brakes;
        }
        Ok(())
    }

    /// Revalidate the current productive close before making a new commitment.
    /// Only reservation consumes dated capacity. Servicing an accepted draw
    /// continues under its original terms, even if the close is disputed.
    pub(super) fn guidance_period(&self, height: u64) -> Result<u64> {
        if self.vintage_superseded {
            return Err(R::Stale);
        }
        let p = self.period(height)?;
        let policy = self.terms.path.ok_or(R::Unauthorized)?;
        let q = policy.quota(
            p,
            height,
            self.prior_brakes,
            self.prior_reserves.as_ref(),
            self.vintage.as_ref(),
        )?;
        if (q.budget, q.state, Some(q.reserves)) != (self.budget, self.brakes, self.reserves) {
            return Err(R::Stale);
        }
        if q.budget == 0 {
            return Err(R::Limit);
        }
        Ok(p)
    }

    fn schedule(&mut self, c: &CommitmentV1, height: u64) -> Result<()> {
        let p = self.guidance_period(height)?;
        let mut slots = Vec::new();
        for claim in &c.schedule {
            let period = self.period(claim.earliest)?;
            let index = period.checked_sub(p).ok_or(R::Expired)?;
            if index >= 256 {
                return Err(R::Capacity);
            }
            while slots.len() <= index as usize {
                let key = add(p, slots.len() as u64)?;
                slots.push(DrawSlotV1 {
                    due: self.scheduled.get(&key).copied().unwrap_or(0),
                    proposed: 0,
                    hard_cap: Some(self.terms.limits.period_issue),
                });
            }
            let slot = &mut slots[index as usize];
            slot.proposed = add(slot.proposed, sub(claim.amount, claim.junior)?)?;
        }
        let total = project_schedule(self.carry, self.budget, &slots)?;
        if total != sub(c.principal, c.junior()?)? {
            return Err(R::InvalidTerms);
        }
        for (i, slot) in slots.into_iter().enumerate() {
            if slot.proposed != 0 {
                self.scheduled
                    .insert(add(p, i as u64)?, add(slot.due, slot.proposed)?);
            }
        }
        Ok(())
    }

    pub(super) fn reserve(
        &mut self,
        m: &MandateV1,
        c: &CommitmentV1,
        protection: u64,
        height: u64,
    ) -> Result<()> {
        c.validate(m)?;
        if !self.admits(height) || m != &self.terms {
            return Err(R::Closed);
        }
        self.check_award(c, height, Some(protection))?;
        let junior = c.junior()?;
        let senior = sub(c.principal, junior)?;
        if protection > senior {
            return Err(R::InvalidTerms);
        }
        // Stage all counters together. Even callers performing more than one
        // allocation in the same batch must see no change after refusal.
        let mut next = self.clone();
        if m.funding == FundingV1::Productive {
            next.schedule(c, height)?;
            next.totals.junior_undrawn = add(next.totals.junior_undrawn, junior)?;
            next.totals.reserved_issue = add(next.totals.reserved_issue, senior)?;
        } else if m.funding != FundingV1::Subscribed {
            return Err(R::Unauthorized);
        }
        let t = &mut next.totals;
        t.undrawn = add(t.undrawn, c.principal)?;
        t.at_risk = add(t.at_risk, uncovered(senior, protection))?;
        let (_, principal) = next
            .producers
            .entry(c.producer.clone())
            .or_insert((c.cluster, 0));
        *principal = add(*principal, c.principal)?;
        let current = next.clusters.entry(c.cluster).or_default();
        *current = add(*current, c.principal)?;
        if next.clusters.len() > 1024 {
            return Err(R::Capacity);
        }
        next.validate()?;
        *self = next;
        Ok(())
    }

    pub(super) fn draw(&mut self, claim: &ClaimV1, height: u64) -> Result<()> {
        let period = self.period(height)?;
        if period != self.period(claim.earliest)?
            || !(claim.earliest..=claim.deadline).contains(&height)
        {
            return Err(R::Expired);
        }
        let issue = sub(claim.amount, claim.junior)?;
        if issue != 0 {
            let drawn = add(self.drawn.get(&period).copied().unwrap_or(0), issue)?;
            if drawn > self.scheduled.get(&period).copied().unwrap_or(0) {
                return Err(R::Evidence);
            }
            self.drawn.insert(period, drawn);
        }
        Ok(())
    }

    pub(super) fn forget_slot(&mut self, c: &ClaimV1) -> Result<()> {
        let amount = sub(c.amount, c.junior)?;
        if amount == 0 {
            return Ok(());
        }
        let p = self.period(c.earliest)?;
        if self.vintage.is_some_and(|v| v.quarter >= p) {
            // A closed period cannot restore authority to a later period.
            return Ok(());
        }
        let slot = self.scheduled.get_mut(&p).ok_or(R::Evidence)?;
        *slot = sub(*slot, amount)?;
        if *slot == 0 {
            self.scheduled.remove(&p);
        }
        Ok(())
    }

    pub(super) fn discharge(
        &mut self,
        c: &CommitmentV1,
        before: u64,
        amount: u64,
        junior: u64,
        protection: u64,
    ) -> Result<()> {
        // Only public principal consumes public loss capacity. Control-group
        // exposure counts both sources until the borrower is discharged.
        let after = sub(before, sub(amount, junior)?)?;
        let released = sub(uncovered(before, protection), uncovered(after, protection))?;
        self.totals.at_risk = sub(self.totals.at_risk, released)?;
        let (group, principal) = self.producers.get_mut(&c.producer).ok_or(R::Evidence)?;
        if *group != c.cluster {
            return Err(R::Evidence);
        }
        *principal = sub(*principal, amount)?;
        if *principal == 0 {
            self.producers.remove(&c.producer);
        }
        let exposure = self.clusters.get_mut(&c.cluster).ok_or(R::Evidence)?;
        *exposure = sub(*exposure, amount)?;
        if *exposure == 0 {
            self.clusters.remove(&c.cluster);
        }
        Ok(())
    }
}
