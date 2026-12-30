//! Order state machine. Each update is prepared against the authenticated previous
//! revision. A cash instruction can only be constructed by this module and its parent.
use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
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
        if height < m.starts || height > m.review {
            return Err(R::Closed);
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

    pub(super) fn selection(&self) -> Result<Id> {
        digest(&(
            digest(&self.c)?,
            self.provider()?.clone(),
            digest(self.quote()?)?,
        ))
    }

    pub(super) fn validate(&self, m: &MandateV1) -> Result<()> {
        self.c.validate(m)?;
        if !matches!(m.funding, FundingV1::Subscribed | FundingV1::Productive) {
            return Err(R::Unauthorized);
        }
        if self.stage == StageV1::Facility
            || self
                .selected
                .as_ref()
                .is_some_and(|a| !self.quotes.contains_key(a))
            || (self.stage == StageV1::Quoting && self.selected.is_some())
            || (!matches!(self.stage, StageV1::Quoting | StageV1::Closed)
                && self.selected.is_none())
            || (!matches!(
                self.stage,
                StageV1::Quoting | StageV1::Selected | StageV1::Closed
            ) && !self.subscribed)
            || (!self.subscribed && self.protection != 0)
            || (self.subscribed
                && !self
                    .approvers(m)
                    .into_iter()
                    .all(|a| self.approvals.contains_key(a)))
            || self
                .approvals
                .iter()
                .any(|(a, id)| !self.approvers(m).contains(&a) || *id == [0; 32])
            || self
                .refusals
                .iter()
                .any(|(a, id)| !self.c.providers.contains(a) || *id == [0; 32])
        {
            return Err(R::Evidence);
        }
        for (actor, quote) in &self.quotes {
            if !self.c.providers.contains(actor) || self.refusals.contains_key(actor) {
                return Err(R::Evidence);
            }
            self.validate_quote(actor, quote, m)?;
        }
        if self.milestones.len() != self.c.schedule.len()
            || self.quotes.len() + self.refusals.len() > self.c.providers.len()
            || self.approvals.len() > 5
            || self.recovered > self.lost
            || (self.loss.is_some() != (self.stage == StageV1::Impaired))
        {
            return Err(R::Evidence);
        }
        let mut paid = 0;
        let mut pending = 0;
        for claim in &self.c.schedule {
            let row = self.milestones.get(&claim.id).ok_or(R::Evidence)?;
            if row.resolution.is_some() && row.objection.is_none()
                || row.objection == Some([0; 32])
                || row
                    .settlement
                    .is_some_and(|(_, evidence)| evidence == [0; 32])
                || row.inspection.iter().chain(&row.resolution).any(|proof| {
                    proof.claim != claim.id
                        || proof.condition != claim.condition
                        || proof.inspection == [0; 32]
                })
                || ((row.paid || row.cancelled)
                    && row.objection.is_some()
                    && row.resolution.is_none())
                || (row.cancelled && matches!(row.settlement, Some((FinalityV1::Pending, _))))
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
            }
        }
        if (matches!(self.stage, StageV1::Closed | StageV1::Impaired)
            && (self.outstanding != 0 || self.protection != 0))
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
            || self.lost > paid
            || self.outstanding > paid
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

    fn validate_quote(&self, a: &AccountId, q: &QuoteV1, m: &MandateV1) -> Result<()> {
        if q.application != digest(&self.c)?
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
            || q.valid_until < self.c.quote_until
            || q.protection > self.c.principal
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
        a: &AccountId,
        op: &OperationV1,
        h: u64,
        cash: &mut Vec<Cash>,
    ) -> Result<()> {
        use ActionV1::*;
        use StageV1::*;
        self.validate(m)?;
        if book.terms.root != m.root
            || book.terms.facility != m.facility
            || book.terms.currency != m.currency
            || book.terms.funding != m.funding
            || op.facility != m.facility
            || op.operation == [0; 32]
        {
            return Err(R::Stale);
        }
        let t = self.stage;
        let funding = m.funding;
        let current = book.terms == *m && book.admits(h);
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
        // Reservation freezes the accepted terms. A review or prospective
        // amendment cannot reopen the credit decision for that same order.
        if matches!(op.action, Deposit | Start)
            && matches!(
                book.action,
                EconomicActionV1::Suspend | EconomicActionV1::Terminate
            )
        {
            return Err(R::Closed);
        }
        match &op.action {
            Quote(q) if t == Quoting => {
                self.accept_quote(a, h)?;
                self.validate_quote(a, q, m)?;
                self.quotes.insert(a.clone(), *q);
            }
            Refuse(reason) if t == Quoting => {
                self.accept_quote(a, h)?;
                if *reason == [0; 32] {
                    return Err(R::Evidence);
                }
                self.refusals.insert(a.clone(), *reason);
            }
            Decline if t == Quoting || (t == Selected && !self.subscribed) => {
                require(a, &self.c.producer)?;
                self.stage = Closed;
            }
            Choose(provider) if t == Quoting => {
                require(a, &self.c.producer)?;
                if h <= self.c.quote_until || self.quotes.len() + self.refusals.len() < 2 {
                    return Err(R::Pending);
                }
                let quote = self.quotes.get(provider).ok_or(R::Evidence)?;
                if h > quote.valid_until || h > self.c.title_until {
                    return Err(R::Expired);
                }
                self.selected = Some(provider.clone());
                self.stage = Selected;
            }
            Approve {
                selection,
                evidence,
            } if t == Selected => {
                if h > self.quote()?.valid_until || h > self.c.title_until {
                    return Err(R::Expired);
                }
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
            Subscribe if t == Selected => {
                require(a, self.provider()?)?;
                if self.subscribed {
                    return Err(R::Duplicate);
                }
                if h > self.quote()?.valid_until || h > self.c.title_until {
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
                let amount = add(pool, stake)?;
                if amount != 0 {
                    cash.push(Cash::Lock(amount));
                }
                self.subscribed = true;
                self.protection = stake;
            }
            Reserve if t == Selected => {
                require(a, &m.manager)?;
                if !self.subscribed {
                    return Err(R::Pending);
                }
                if h > self.quote()?.valid_until
                    || h > self.c.title_until
                    || h > self.c.schedule.first().ok_or(R::Evidence)?.earliest
                {
                    return Err(R::Expired);
                }
                book.reserve(m, &self.c, self.protection, h)?;
                self.undrawn = self.c.principal;
                self.stage = Reserved;
            }
            Deposit if t == Reserved => {
                if h > self.c.schedule.first().ok_or(R::Evidence)?.deadline {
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
            Start if t == Reserved => {
                require(a, &m.manager)?;
                if h > self.c.schedule.first().ok_or(R::Evidence)?.deadline {
                    return Err(R::Expired);
                }
                if (!self.owner_paid && self.c.own > 0) || (!self.buyer_paid && self.c.deposits > 0)
                {
                    return Err(R::Pending);
                }
                let contributions = add(self.c.own, self.c.deposits)?;
                if contributions != 0 {
                    cash.push(Cash::Pay(self.c.supplier.clone(), contributions));
                }
                self.stage = Working;
            }
            Inspect(proof) | Resolve(proof) if t == Working => {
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
                if h < claim.earliest {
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
            Dispute { claim, objection } if t == Working => {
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
            } if t == Working => {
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
                if row.settlement == Some((*status, *evidence)) {
                    return Err(R::Duplicate);
                }
                row.settlement = Some((*status, *evidence));
            }
            Release(id) if t == Working => {
                require(a, &m.manager)?;
                if matches!(
                    book.action,
                    EconomicActionV1::Suspend | EconomicActionV1::Terminate
                ) || h > m.expires
                {
                    return Err(R::Closed);
                }
                let claim = self
                    .c
                    .schedule
                    .iter()
                    .find(|c| c.id == *id)
                    .ok_or(R::Evidence)?;
                if h < claim.earliest {
                    return Err(R::Pending);
                }
                if h > claim.deadline || h > self.c.title_until {
                    return Err(R::Expired);
                }
                let row = self.milestones.get_mut(id).ok_or(R::Evidence)?;
                if row.paid || row.cancelled {
                    return Err(R::Duplicate);
                }
                if row.objection.is_some() && row.resolution.is_none() {
                    return Err(R::Conflict);
                }
                if row.inspection.is_none()
                    || !row
                        .resolution
                        .as_ref()
                        .or(row.inspection.as_ref())
                        .is_some_and(|r| r.accepted)
                    || !matches!(row.settlement, Some((FinalityV1::Covered, _)))
                {
                    return Err(R::Evidence);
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
            Expire if matches!(t, Quoting | Selected | Reserved | Working) => {
                self.expire(book, m, h, cash)?;
            }
            Repay(n) if matches!(t, Current | StageV1::Workout | Working) => {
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
            PayFee if t == Current && self.outstanding == 0 => {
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
            ActionV1::Workout(evidence) if t == Current && self.outstanding > 0 => {
                require(a, &m.manager)?;
                if h <= self.c.due {
                    return Err(R::Pending);
                }
                if *evidence == [0; 32] {
                    return Err(R::Evidence);
                }
                self.workout = Some(*evidence);
                self.stage = StageV1::Workout;
            }
            WriteOff(r) if t == StageV1::Workout => {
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
            Recover { loss, amount } if t == Impaired => {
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
            if self.stage != Impaired {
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
        let revoked = book.action == EconomicActionV1::Terminate;
        if matches!(self.stage, Quoting | Selected) {
            if !revoked
                && h <= self.c.title_until
                && book.terms == *m
                && self.quote().map_or(true, |q| h <= q.valid_until)
            {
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
        // Once the start deadline passes a reserved order cannot enter
        // Working. Return all untouched contributions and reservations.
        let missed_start =
            self.stage == Reserved && h > self.c.schedule.first().ok_or(R::Evidence)?.deadline;
        let mut unused = 0;
        for c in &self.c.schedule {
            let row = self.milestones.get_mut(&c.id).ok_or(R::Evidence)?;
            if row.paid || row.cancelled || (!revoked && !missed_start && h <= c.deadline) {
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

#[cfg(test)]
#[path = "loan_tests.rs"]
mod loan_tests;
