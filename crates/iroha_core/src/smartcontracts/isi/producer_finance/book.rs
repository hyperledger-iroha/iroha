//! Per-facility accounting. Every transition runs on an unpublished copy. The
//! transaction publishes the copy only after all authorization and cash legs succeed.
use super::*;
use guidance::{
    BrakeStateV1, DrawSlotV1, ObservationV1, project_schedule, quarter_close, reserve_room,
    uncovered,
};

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
    clusters: BTreeMap<Id, u64>,
    // Dated authority stays consumed on an actual release, even after repayment.
    scheduled: BTreeMap<u64, u64>,
    vintage: Option<ObservationV1>,
    brakes: BrakeStateV1,
    prior_brakes: BrakeStateV1,
    carry: u64,
    budget: u64,
}

impl Book {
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
            totals: TotalsV1::default(),
            live: 0,
            administrator: None,
            civic_balance: 0,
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
        auth.validate(m)?;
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
            Amend if m.manager != old.manager => return Err(R::Unauthorized),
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
        // Recoveries return principal without erasing the historical loss.
        // The same principal cannot both return to a subscriber and be burned.
        let productive = match self.terms.funding {
            FundingV1::Subscribed => false,
            FundingV1::Productive => true,
            _ => return Err(R::Unauthorized),
        };
        let collected = if productive { t.retired } else { t.returned };
        let uncollected = sub(t.realized, t.recovered)?;
        if (productive && t.returned != 0)
            || add(add(collected, t.outstanding)?, uncollected)? != t.released
        {
            return Err(R::Evidence);
        }
        if t.retired > t.issued
            || t.outstanding > t.released
            || t.at_risk > exposure
            || t.recovered > t.realized
            || t.custody < t.administration
            || t.reserved_issue != if productive { t.undrawn } else { 0 }
            || t.issued != if productive { t.released } else { 0 }
            || self.clusters.values().any(|&n| n == 0 || n > l.cluster)
            || self.clusters.values().copied().try_fold(0, add)? != exposure
            || self.scheduled.values().any(|&n| n > l.period_issue)
            || (self.administrator.is_some() && t.administration != l.administration)
            || (self.administrator.is_none() && t.administration != 0)
        {
            return Err(R::Limit);
        }
        Ok(())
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
                let draws = self.scheduled.remove(&x.quarter).unwrap_or_default();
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
        if q.budget != self.budget || q.state != self.brakes {
            return Err(R::Stale);
        }
        let mut slots = Vec::new();
        for claim in &c.schedule {
            let period = self.period(claim.earliest)?;
            let index = period.checked_sub(p).ok_or(R::Expired)?;
            let index = usize::try_from(index).map_err(|_| R::Capacity)?;
            if index >= 256 {
                return Err(R::Capacity);
            }
            while slots.len() <= index {
                let key = add(p, slots.len() as u64)?;
                slots.push(DrawSlotV1 {
                    due: self.scheduled.get(&key).copied().unwrap_or(0),
                    proposed: 0,
                    hard_cap: Some(self.terms.limits.period_issue),
                });
            }
            let slot = slots.get_mut(index).ok_or(R::Capacity)?;
            slot.proposed = add(slot.proposed, claim.amount)?;
        }
        let total = project_schedule(self.carry, q.budget, &slots)?;
        if total != c.principal {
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
        if protection > c.principal {
            return Err(R::InvalidTerms);
        }
        // Check every independent ceiling before consuming any dated room.
        let limits = self.terms.limits;
        let totals = self.totals;
        reserve_room(
            limits.outstanding,
            totals.outstanding,
            totals.undrawn,
            c.principal,
        )?;
        reserve_room(
            limits.lifetime,
            totals.released,
            totals.undrawn,
            c.principal,
        )?;
        let risk = uncovered(c.principal, protection);
        reserve_room(
            add(limits.loss, limits.replenishment)?,
            totals.realized,
            totals.at_risk,
            risk,
        )?;
        let cluster = self.clusters.get(&c.cluster).copied().unwrap_or_default();
        reserve_room(limits.cluster, cluster, 0, c.principal)?;
        if cluster == 0 && self.clusters.len() >= 1024 {
            return Err(R::Capacity);
        }
        if m.funding == FundingV1::Productive {
            reserve_room(
                limits.gross_issue,
                totals.issued,
                totals.reserved_issue,
                c.principal,
            )?;
            self.schedule(c, height)?;
            self.totals.reserved_issue = add(self.totals.reserved_issue, c.principal)?;
        } else if m.funding != FundingV1::Subscribed {
            return Err(R::Unauthorized);
        }
        let t = &mut self.totals;
        t.undrawn = add(t.undrawn, c.principal)?;
        t.at_risk = add(t.at_risk, risk)?;
        self.clusters.insert(c.cluster, add(cluster, c.principal)?);
        self.validate()
    }

    pub(super) fn forget_slot(&mut self, c: &ClaimV1) -> Result<()> {
        let p = self.period(c.earliest)?;
        if self.vintage.is_some_and(|v| v.quarter >= p) {
            // A closed period cannot restore authority to a later period.
            return Ok(());
        }
        let slot = self.scheduled.get_mut(&p).ok_or(R::Evidence)?;
        *slot = sub(*slot, c.amount)?;
        if *slot == 0 {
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
