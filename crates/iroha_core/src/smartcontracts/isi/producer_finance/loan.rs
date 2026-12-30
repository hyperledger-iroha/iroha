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
    paid: bool,
    cancelled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::smartcontracts::isi::producer_finance::Loan")]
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
    buyer_paid: bool,
    milestones: BTreeMap<Id, Milestone>,
    pub(super) outstanding: u64,
    pub(super) undrawn: u64,
    pub(super) protection: u64,
    pub(super) lost: u64,
    pub(super) recovered: u64,
    loss: Option<Id>,
    workout: Option<Id>,
}

impl Loan {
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
        if height >= c.quote_until || c.order == m.facility {
            return Err(R::InvalidTerms);
        }
        let milestones = c
            .schedule
            .iter()
            .map(|v| (v.id, Milestone::default()))
            .collect();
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
            buyer_paid: false,
            milestones,
            outstanding: 0,
            undrawn: 0,
            protection: 0,
            lost: 0,
            recovered: 0,
            loss: None,
            workout: None,
        })
    }

    fn provider(&self) -> Result<&AccountId> {
        self.selected.as_ref().ok_or(R::Pending)
    }

    fn quote(&self) -> Result<&QuoteV1> {
        self.quotes.get(self.provider()?).ok_or(R::Evidence)
    }

    // Funding and reservation share an inclusive deadline. Once it passes,
    // an unreserved order can only unwind, even if its quote is still firm.
    fn reserve_until(&self, m: &MandateV1) -> Result<u64> {
        let first = self.c.schedule.first().ok_or(R::Evidence)?;
        let until = first.earliest.min(self.c.title_until).min(m.review);
        if self.stage == StageV1::Selected {
            let quote = self.quote().map_err(|_| R::Evidence)?;
            return Ok(until.min(quote.valid_until));
        }
        Ok(until)
    }

    pub(super) fn selection(&self) -> Result<Id> {
        digest(&(
            digest(&self.c)?,
            self.provider()?.clone(),
            digest(self.quote()?)?,
        ))
    }

    pub(super) fn validate(&self, m: &MandateV1) -> Result<()> {
        self.c.validate(m)?;
        if self.milestones.len() != self.c.schedule.len()
            || self.quotes.len() + self.refusals.len() > self.c.providers.len()
            || self.approvals.len() > 5
            || self.recovered > self.lost
            || match self.loss {
                None => self.stage == StageV1::Impaired || self.lost != 0,
                Some(id) => {
                    id == [0; 32]
                        || self.workout.is_none()
                        || self.protection != 0
                        || self.outstanding != 0
                        || self.stage
                            != if self.recovered == self.lost {
                                StageV1::Closed
                            } else {
                                StageV1::Impaired
                            }
                }
            }
        {
            return Err(R::Evidence);
        }
        let mut paid = 0;
        let mut pending = 0;
        for claim in &self.c.schedule {
            let row = self.milestones.get(&claim.id).ok_or(R::Evidence)?;
            if row.paid {
                if row.cancelled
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
            }
        }
        if self.outstanding > paid
            || (matches!(self.stage, StageV1::Reserved | StageV1::Working)
                && self.undrawn != pending)
            || self.protection > self.c.principal
            || (matches!(
                self.stage,
                StageV1::Current | StageV1::Workout | StageV1::Impaired | StageV1::Closed
            ) && self.undrawn != 0)
        {
            return Err(R::Evidence);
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
        a: &AccountId,
        op: &OperationV1,
        height: u64,
        cash: &mut Vec<Cash>,
    ) -> Result<()> {
        use ActionV1::*;
        use StageV1::*;
        let stage = self.stage;
        let funding = m.funding;
        let current = book.terms == *m && book.admits(height);
        if op.business != self.c.order || op.mandate != self.c.mandate || op.prior != self.revision
        {
            return Err(R::Stale);
        }
        if matches!(
            op.action,
            Quote(_) | Choose(_) | Approve { .. } | Subscribe | Reserve
        ) && !current
        {
            return Err(R::Closed);
        }
        // Reservation fixes the terms. Review and amendments close admission under
        // the old mandate, but the parties may still fund and start reserved work.
        if matches!(op.action, Deposit | Start)
            && (book.withdrawn(m) || book.action == EconomicActionV1::Suspend || height > m.expires)
        {
            return Err(R::Closed);
        }
        match &op.action {
            Quote(q) if stage == Quoting => {
                self.accept_quote(a, height)?;
                if q.application != digest(&self.c)?
                    || q.rights != self.c.rights
                    || q.group == [0; 32]
                    || self.c.groups.contains(&q.group)
                    || self.quotes.values().any(|v| v.group == q.group)
                {
                    return Err(R::Conflict);
                }
                if q.evidence == [0; 32] || q.fx == Some([0; 32]) || q.dealer < self.c.dealer {
                    return Err(R::Evidence);
                }
                if q.fee > m.limits.fee
                    || q.valid_until < self.c.quote_until
                    || q.protection > self.c.principal
                {
                    return Err(R::InvalidTerms);
                }
                self.quotes.insert(a.clone(), *q);
            }
            Refuse(reason) if stage == Quoting => {
                self.accept_quote(a, height)?;
                if *reason == [0; 32] {
                    return Err(R::Evidence);
                }
                self.refusals.insert(a.clone(), *reason);
            }
            Decline if stage == Quoting || (stage == Selected && !self.subscribed) => {
                require(a, &self.c.producer)?;
                self.stage = Closed;
            }
            Choose(provider) if stage == Quoting => {
                require(a, &self.c.producer)?;
                if height <= self.c.quote_until || self.quotes.len() + self.refusals.len() < 2 {
                    return Err(R::Pending);
                }
                let quote = self.quotes.get(provider).ok_or(R::Evidence)?;
                if height > quote.valid_until || height > self.reserve_until(m)? {
                    return Err(R::Expired);
                }
                self.selected = Some(provider.clone());
                self.stage = Selected;
            }
            Approve {
                selection,
                evidence,
            } if stage == Selected => {
                if !self.approvers(m).contains(&a) {
                    return Err(R::Unauthorized);
                }
                if *selection != self.selection()? || *evidence == [0; 32] {
                    return Err(R::Evidence);
                }
                if self.approvals.contains_key(a) {
                    return Err(R::Duplicate);
                }
                self.approvals.insert(a.clone(), *evidence);
            }
            Subscribe if stage == Selected => {
                require(a, self.selected.as_ref().ok_or(R::Evidence)?)?;
                if self.subscribed {
                    return Err(R::Duplicate);
                }
                if height > self.reserve_until(m)? {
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
                let pool = if funding == FundingV1::Subscribed {
                    self.c.principal
                } else {
                    0
                };
                let lock = add(pool, stake)?;
                if lock != 0 {
                    cash.push(Cash::Lock(lock));
                }
                self.subscribed = true;
                self.protection = stake;
            }
            Reserve if stage == Selected => {
                require(a, &m.manager)?;
                if !self.subscribed {
                    return Err(R::Pending);
                }
                if height > self.reserve_until(m)? {
                    return Err(R::Expired);
                }
                book.reserve(m, &self.c, self.protection, height)?;
                self.undrawn = self.c.principal;
                self.stage = Reserved;
            }
            Deposit if stage == Reserved => {
                if height > self.c.schedule.first().ok_or(R::Evidence)?.deadline {
                    return Err(R::Expired);
                }
                let (done, amount) = if *a == self.c.producer {
                    (&mut self.owner_paid, self.c.own)
                } else if *a == self.c.buyer {
                    (&mut self.buyer_paid, self.c.deposits)
                } else {
                    return Err(R::Unauthorized);
                };
                if *done || amount == 0 {
                    return Err(R::Duplicate);
                }
                *done = true;
                cash.push(Cash::Lock(amount));
            }
            Start if stage == Reserved => {
                require(a, &m.manager)?;
                if height > self.c.schedule.first().ok_or(R::Evidence)?.deadline {
                    return Err(R::Expired);
                }
                if (!self.owner_paid && self.c.own > 0) || (!self.buyer_paid && self.c.deposits > 0)
                {
                    return Err(R::Pending);
                }
                let advance = add(self.c.own, self.c.deposits)?;
                if advance != 0 {
                    cash.push(Cash::Pay(self.c.supplier.clone(), advance));
                }
                self.stage = Working;
            }
            Inspect(proof) | Resolve(proof) if stage == Working => {
                let resolve = matches!(op.action, Resolve(_));
                require(
                    a,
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
                    row.resolution = Some(*proof);
                } else {
                    if row.inspection.is_some() {
                        return Err(R::Duplicate);
                    }
                    row.inspection = Some(*proof);
                }
            }
            Dispute { claim, objection } if stage == Working => {
                if ![
                    &self.c.producer,
                    &self.c.supplier,
                    &self.c.buyer,
                    self.provider()?,
                ]
                .contains(&a)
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
            } if stage == Working => {
                require(a, &m.custodian)?;
                let row = self.milestones.get_mut(claim).ok_or(R::Evidence)?;
                if *evidence == [0; 32] {
                    return Err(R::Evidence);
                }
                if row.paid
                    || row.cancelled
                    || !matches!(row.settlement, None | Some((FinalityV1::Pending, _)))
                {
                    return Err(R::Closed);
                }
                if *status == FinalityV1::Expired {
                    let milestone = self
                        .c
                        .schedule
                        .iter()
                        .find(|c| c.id == *claim)
                        .ok_or(R::Evidence)?;
                    if height <= milestone.deadline {
                        return Err(R::Pending);
                    }
                }
                row.settlement = Some((*status, *evidence));
            }
            Release(id) if stage == Working => {
                require(a, &m.manager)?;
                if book.withdrawn(m)
                    || book.action == EconomicActionV1::Suspend
                    || height > m.expires
                {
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
                let n = claim.amount;
                self.outstanding = add(self.outstanding, n)?;
                self.undrawn = sub(self.undrawn, n)?;
                let b = &mut book.totals;
                b.outstanding = add(b.outstanding, n)?;
                b.undrawn = sub(b.undrawn, n)?;
                b.released = add(b.released, n)?;
                if funding == FundingV1::Productive {
                    b.reserved_issue = sub(b.reserved_issue, n)?;
                    b.issued = add(b.issued, n)?;
                    cash.push(Cash::Issue(self.c.supplier.clone(), n));
                } else {
                    cash.push(Cash::Pay(self.c.supplier.clone(), n));
                }
                if self.undrawn == 0 {
                    self.stage = Current;
                }
            }
            Expire if matches!(stage, Quoting | Selected | Reserved | Working) => {
                self.expire(book, m, height, cash)?;
            }
            Repay(n) if matches!(stage, Current | StageV1::Workout | Working) => {
                if ![&self.c.producer, &self.c.buyer].contains(&a) {
                    return Err(R::Unauthorized);
                }
                if *n == 0 || *n > self.outstanding {
                    return Err(R::Limit);
                }
                book.discharge(
                    self.c.cluster,
                    add(self.outstanding, self.undrawn)?,
                    *n,
                    self.protection,
                )?;
                self.outstanding = sub(self.outstanding, *n)?;
                book.totals.outstanding = sub(book.totals.outstanding, *n)?;
                cash.push(Cash::Lock(*n));
                self.collect(book, m, *n, cash)?;
            }
            PayFee if stage == Current && self.outstanding == 0 => {
                require(a, &self.c.producer)?;
                let fee = self.quote()?.fee;
                if fee == 0 {
                    return Err(R::Closed);
                }
                cash.push(Cash::Lock(fee));
                cash.push(Cash::Pay(self.provider()?.clone(), fee));
                book.totals.fees = add(book.totals.fees, fee)?;
                self.stage = Closed;
            }
            ActionV1::Workout(evidence) if stage == Current && self.outstanding > 0 => {
                require(a, &m.manager)?;
                if height <= self.c.due {
                    return Err(R::Pending);
                }
                if *evidence == [0; 32] {
                    return Err(R::Evidence);
                }
                self.workout = Some(*evidence);
                self.stage = StageV1::Workout;
            }
            WriteOff(r) if stage == StageV1::Workout => {
                require(a, &m.auditor)?;
                if r.valuation == [0; 32]
                    || r.outstanding != self.outstanding
                    || r.protected != self.outstanding.min(self.protection)
                {
                    return Err(R::Evidence);
                }
                book.discharge(
                    self.c.cluster,
                    self.outstanding,
                    self.outstanding,
                    self.protection,
                )?;
                self.lost = sub(self.outstanding, r.protected)?;
                self.collect(book, m, r.protected, cash)?;
                self.protection = sub(self.protection, r.protected)?;
                book.totals.realized = add(book.totals.realized, self.lost)?;
                book.totals.outstanding = sub(book.totals.outstanding, self.outstanding)?;
                self.outstanding = 0;
                self.loss = Some(op.operation);
                self.stage = Impaired;
            }
            Recover { loss, amount } if stage == Impaired => {
                if Some(*loss) != self.loss
                    || *amount == 0
                    || *amount > sub(self.lost, self.recovered)?
                {
                    return Err(R::Limit);
                }
                self.recovered = add(self.recovered, *amount)?;
                book.totals.recovered = add(book.totals.recovered, *amount)?;
                cash.push(Cash::Lock(*amount));
                self.collect(book, m, *amount, cash)?;
            }
            _ => return Err(R::Closed),
        }
        if self.outstanding == 0
            && self.undrawn == 0
            && matches!(self.stage, Current | StageV1::Workout | Impaired)
        {
            if self.protection > 0 {
                cash.push(Cash::Pay(self.provider()?.clone(), self.protection));
                self.protection = 0;
            }
            if self.stage == Impaired {
                // Release the pledged title only once the shortfall is fully
                // covered. Preserve the write-off and its cash recovery history.
                // A recovery cannot earn the fee for full performance.
                if self.recovered == self.lost {
                    self.stage = Closed;
                }
            } else {
                self.stage =
                    if self.quote()?.fee == 0 || self.milestones.values().any(|v| v.cancelled) {
                        Closed
                    } else {
                        Current
                    };
            }
        }
        self.validate(m)?;
        book.validate()
    }

    fn collect(&self, book: &mut Book, m: &MandateV1, n: u64, cash: &mut Vec<Cash>) -> Result<()> {
        if n == 0 {
            return Ok(());
        }
        if m.funding == FundingV1::Productive {
            cash.push(Cash::Retire(n));
            book.totals.retired = add(book.totals.retired, n)?;
        } else {
            cash.push(Cash::Pay(self.provider()?.clone(), n));
            book.totals.returned = add(book.totals.returned, n)?;
        }
        Ok(())
    }

    fn expire(
        &mut self,
        book: &mut Book,
        m: &MandateV1,
        h: u64,
        cash: &mut Vec<Cash>,
    ) -> Result<()> {
        use StageV1::*;
        let revoked = book.withdrawn(m);
        if matches!(self.stage, Quoting | Selected) {
            let until = self.reserve_until(m)?;
            if !revoked && book.terms == *m && h <= until {
                return Err(R::Pending);
            }
            if self.subscribed {
                let unused = if m.funding == FundingV1::Subscribed {
                    self.c.principal
                } else {
                    0
                };
                let refund = add(unused, self.protection)?;
                if refund != 0 {
                    cash.push(Cash::Pay(self.provider()?.clone(), refund));
                }
                self.protection = 0;
            }
            self.stage = Closed;
            return Ok(());
        }
        // Once Start has expired, no milestone can draw on an unstarted order.
        // Working orders still expire one entitlement at a time.
        let start_lapsed =
            self.stage == Reserved && h > self.c.schedule.first().ok_or(R::Evidence)?.deadline;
        let mut unused = 0;
        for c in &self.c.schedule {
            let row = self.milestones.get_mut(&c.id).ok_or(R::Evidence)?;
            if row.paid || row.cancelled || (!revoked && !start_lapsed && h <= c.deadline) {
                continue;
            }
            if row.objection.is_some() && row.resolution.is_none()
                || matches!(row.settlement, Some((FinalityV1::Pending, _)))
            {
                continue;
            }
            row.cancelled = true;
            unused = add(unused, c.amount)?;
            if m.funding == FundingV1::Productive {
                book.forget_slot(c)?;
            }
        }
        if unused == 0 {
            return Err(R::Pending);
        }
        book.discharge(
            self.c.cluster,
            add(self.outstanding, self.undrawn)?,
            unused,
            self.protection,
        )?;
        self.undrawn = sub(self.undrawn, unused)?;
        book.totals.undrawn = sub(book.totals.undrawn, unused)?;
        if m.funding == FundingV1::Productive {
            book.totals.reserved_issue = sub(book.totals.reserved_issue, unused)?;
        } else {
            cash.push(Cash::Pay(self.provider()?.clone(), unused));
        }
        if self.undrawn == 0 {
            if self.stage == Reserved {
                if self.owner_paid {
                    cash.push(Cash::Pay(self.c.producer.clone(), self.c.own));
                }
                if self.buyer_paid {
                    cash.push(Cash::Pay(self.c.buyer.clone(), self.c.deposits));
                }
            }
            self.stage = Current;
        }
        Ok(())
    }
}
