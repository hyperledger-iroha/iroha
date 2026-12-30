//! Per-facility accounting. Every transition runs on an unpublished copy. The
//! transaction publishes the copy only after all authorization and cash legs succeed.
use super::*;
use guidance::{
    BrakeStateV1, DrawSlotV1, ObservationV1, project_schedule, quarter_close, reserve_room,
    uncovered,
};

// A release consumes its reservation without freeing dated capacity. At
// close only the amount actually issued counts against the guidance budget.
#[derive(Clone, Debug, Default, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::smartcontracts::isi::producer_finance::Draws")]
struct Draws {
    committed: u64,
    released: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::smartcontracts::isi::producer_finance::Book")]
pub(super) struct Book {
    pub(super) terms: MandateV1,
    pub(super) action: EconomicActionV1,
    pub(super) revision: u64,
    pub(super) totals: TotalsV1,
    pub(super) live: u64,
    pub(super) administrator: Option<AccountId>,
    pub(super) civic_balance: u64,
    // A transfer grants future power. It never revives a predecessor's
    // authority to release money from a terminated mandate.
    terminated_through: u64,
    clusters: BTreeMap<Id, u64>,
    // Dated authority stays consumed on an actual release, even after repayment.
    scheduled: BTreeMap<u64, Draws>,
    vintage: Option<ObservationV1>,
    brakes: BrakeStateV1,
    prior_brakes: BrakeStateV1,
    carry: u64,
    budget: u64,
}

impl Book {
    pub(super) fn new(m: &MandateV1) -> Result<Self> {
        m.validate()?;
        let off = BrakeStateV1 {
            inflation: false,
            loss: false,
        };
        Ok(Self {
            terms: m.clone(),
            action: EconomicActionV1::Grant,
            revision: 0,
            totals: TotalsV1::default(),
            live: 0,
            administrator: None,
            civic_balance: 0,
            terminated_through: 0,
            clusters: BTreeMap::new(),
            scheduled: BTreeMap::new(),
            vintage: None,
            brakes: off,
            prior_brakes: off,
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
            // Retained orders still require the original manager to authorize a release.
            // Only a transfer after termination can install a different manager.
            Amend if m.manager != old.manager => return Err(R::Unauthorized),
            _ => (),
        }
        let mut fixed = old.clone();
        fixed.sequence = m.sequence;
        fixed.predecessor = m.predecessor;
        // Calendars, currencies and accepted liabilities never reset at handoff.
        if (matches!(auth.action, Suspend | Resume | Terminate) && fixed != *m)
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
        if auth.action == Terminate {
            self.terminated_through = m.sequence;
        }
        self.action = auth.action;
        self.terms.clone_from(m);
        self.validate()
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
        let productive = self.terms.funding == FundingV1::Productive;
        if self.terminated_through > self.terms.sequence
            || (self.terminated_through == self.terms.sequence)
                != (self.action == EconomicActionV1::Terminate)
            || t.retired > t.issued
            || t.outstanding > t.released
            || t.at_risk > exposure
            || t.recovered > t.realized
            || t.custody < add(t.administration, self.civic_balance)?
            || t.reserved_issue != if productive { t.undrawn } else { 0 }
            || t.issued != if productive { t.released } else { 0 }
            || self.clusters.values().any(|&n| n == 0 || n > l.cluster)
            || self.clusters.values().copied().try_fold(0, add)? != exposure
            || self
                .scheduled
                .values()
                .any(|slot| !(slot.released..=l.period_issue).contains(&slot.committed))
            || (self.administrator.is_some() && t.administration != l.administration)
            || (self.administrator.is_none() && t.administration != 0)
        {
            return Err(R::Limit);
        }
        Ok(())
    }

    pub(super) fn withdrawn(&self, m: &MandateV1) -> bool {
        m.sequence <= self.terminated_through
    }

    pub(super) fn admits(&self, height: u64) -> bool {
        !matches!(
            self.action,
            EconomicActionV1::Terminate | EconomicActionV1::Suspend
        ) && height >= self.terms.starts
            && height <= self.terms.review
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
                if last.quarter.checked_add(1) != Some(x.quarter) {
                    return Err(R::Stale);
                }
                let draws = self
                    .scheduled
                    .remove(&x.quarter)
                    .map_or(0, |slot| slot.released);
                self.carry = quarter_close(self.carry, draws, self.budget)?.carry;
                self.prior_brakes = self.brakes;
            }
        }
        // A disputed critical vintage deliberately closes admission. Do not
        // reject the notice and leave a previous, undisputed price in effect.
        self.vintage = Some(x);
        if x.disputed || x.depth < policy.minimum_depth {
            self.budget = 0;
        } else {
            let q = policy.quota(period, height, self.prior_brakes, Some(&x))?;
            self.brakes = q.state;
            self.budget = q.budget;
        }
        Ok(())
    }

    fn schedule(&mut self, c: &CommitmentV1, height: u64) -> Result<()> {
        let p = self.period(height)?;
        let policy = self.terms.path.ok_or(R::Unauthorized)?;
        let q = policy.quota(p, height, self.prior_brakes, self.vintage.as_ref())?;
        if (q.budget, q.state) != (self.budget, self.brakes) {
            return Err(R::Stale);
        }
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
                    due: self.scheduled.get(&key).map_or(0, |slot| slot.committed),
                    proposed: 0,
                    hard_cap: Some(self.terms.limits.period_issue),
                });
            }
            let slot = &mut slots[index as usize];
            slot.proposed = add(slot.proposed, claim.amount)?;
        }
        let total = project_schedule(self.carry, q.budget, &slots)?;
        if total != c.principal {
            return Err(R::InvalidTerms);
        }
        for (i, slot) in slots.into_iter().enumerate() {
            if slot.proposed != 0 {
                self.scheduled
                    .entry(add(p, i as u64)?)
                    .or_default()
                    .committed = add(slot.due, slot.proposed)?;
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
        if protection > c.principal {
            return Err(R::InvalidTerms);
        }
        if m.funding == FundingV1::Productive {
            self.schedule(c, height)?;
            self.totals.reserved_issue = add(self.totals.reserved_issue, c.principal)?;
        } else if m.funding != FundingV1::Subscribed {
            return Err(R::Unauthorized);
        }
        let t = &mut self.totals;
        t.undrawn = add(t.undrawn, c.principal)?;
        t.at_risk = add(t.at_risk, uncovered(c.principal, protection))?;
        let current = self.clusters.entry(c.cluster).or_default();
        *current = add(*current, c.principal)?;
        if self.clusters.len() > 1024 {
            return Err(R::Capacity);
        }
        self.validate()
    }

    pub(super) fn draw(&mut self, claim: &ClaimV1, height: u64) -> Result<()> {
        // Commitment validation keeps each claim in a single period. A release
        // may precede that period's observation, so use the actual block height.
        let period = self.period(height)?;
        if period != self.period(claim.earliest)? {
            return Err(R::Evidence);
        }
        let slot = self.scheduled.get_mut(&period).ok_or(R::Evidence)?;
        let released = add(slot.released, claim.amount)?;
        if released > slot.committed {
            return Err(R::Evidence);
        }
        slot.released = released;
        Ok(())
    }

    pub(super) fn forget_slot(&mut self, c: &ClaimV1) -> Result<()> {
        let p = self.period(c.earliest)?;
        if self.vintage.is_some_and(|v| v.quarter >= p) {
            // A closed period cannot restore authority to a later period.
            return Ok(());
        }
        let slot = self.scheduled.get_mut(&p).ok_or(R::Evidence)?;
        let committed = sub(slot.committed, c.amount)?;
        if committed < slot.released {
            return Err(R::Evidence);
        }
        slot.committed = committed;
        if committed == 0 {
            self.scheduled.remove(&p);
        }
        Ok(())
    }

    pub(super) fn discharge(
        &mut self,
        group: Id,
        before: u64,
        amount: u64,
        protection: u64,
    ) -> Result<()> {
        let after = sub(before, amount)?;
        let released = sub(uncovered(before, protection), uncovered(after, protection))?;
        self.totals.at_risk = sub(self.totals.at_risk, released)?;
        let exposure = self.clusters.get_mut(&group).ok_or(R::Evidence)?;
        *exposure = sub(*exposure, amount)?;
        if *exposure == 0 {
            self.clusters.remove(&group);
        }
        Ok(())
    }
}
