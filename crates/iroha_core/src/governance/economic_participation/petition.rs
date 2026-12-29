//! Filing and review are separate from any motion executable by Parliament.

use super::*;
use PetitionPhaseV1 as Phase;
use PetitionStepV1 as Step;

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::governance::economic_participation::Case")]
pub(super) struct Case {
    filing: FilingV1,
    status: PetitionStatusV1,
    interests: BTreeSet<Id>,
    support: BTreeSet<Id>,
    endorsements: BTreeSet<AccountId>,
    docket: Vec<(AccountId, PublicationV1)>,
    available: bool,
}

fn clocks(status: &mut PetitionStatusV1, end: u64, window: u64) -> Result<()> {
    status.decision_by = end;
    status.appeal_from = end.checked_add(1).ok_or(Error::Overflow)?;
    status.appeal_until = end.checked_add(window).ok_or(Error::Overflow)?;
    Ok(())
}

impl CivicStateV1 {
    /// Public receipt for the latest step, including earliest lawful appeal.
    #[must_use]
    pub fn petition_status(&self, case: Id) -> Option<&PetitionStatusV1> {
        self.cases.get(&case).map(|row| &row.status)
    }

    /// Public evidence and alternative proposals, with publication signatures
    /// attributable through their parent operation. No local evidence is exposed.
    #[must_use]
    pub fn publications(&self, case: Id) -> Option<&[(AccountId, PublicationV1)]> {
        self.cases.get(&case).map(|row| row.docket.as_slice())
    }

    /// Read the original public filing, independent of the respondent's decision.
    #[must_use]
    pub fn filing(&self, case: Id) -> Option<&FilingV1> {
        self.cases.get(&case).map(|row| &row.filing)
    }

    pub(super) fn unreserved_investigation_cash(&self) -> Result<u64> {
        let cases = self
            .cases
            .values()
            .filter(|row| row.status.phase == Phase::Hearing)
            .count();
        let needed = self
            .policy
            .investigation_cost
            .checked_mul(u64::try_from(cases).map_err(|_| Error::Overflow)?)
            .ok_or(Error::Overflow)?;
        self.investigations
            .checked_sub(needed)
            .ok_or(Error::Capacity)
    }

    pub(super) fn petition(
        &mut self,
        signer: &AccountId,
        command: PetitionCommandV1,
    ) -> Result<(PetitionStatusV1, Option<CivicTransferV1>)> {
        let id = command.case;
        let mut row = if let Step::File(filing) = command.step {
            if self.cases.contains_key(&id) {
                return Err(Error::Duplicate);
            }
            if self.cases.len() >= MAX_PETITIONS {
                return Err(Error::Capacity);
            }
            let row = Case::file(self, signer, id, *filing)?;
            for account in [signer, &row.filing.principal] {
                if self.last_filing.get(account).is_some_and(|prior| {
                    self.height.saturating_sub(*prior) < self.policy.filing_interval
                }) {
                    return Err(Error::Limit);
                }
            }
            self.last_filing.insert(signer.clone(), self.height);
            self.last_filing
                .insert(row.filing.principal.clone(), self.height);
            row
        } else {
            let mut current = self.cases.remove(&id).ok_or(Error::Evidence)?;
            let effect = current.step(self, signer, command.step)?;
            let status = current.status.clone();
            self.cases.insert(id, current);
            return Ok((status, effect));
        };
        row.threshold(self)?;
        let status = row.status.clone();
        self.cases.insert(id, row);
        Ok((status, None))
    }
}

impl Case {
    fn file(state: &CivicStateV1, signer: &AccountId, case: Id, filing: FilingV1) -> Result<Self> {
        if digest(&filing)? != case {
            return Err(Error::Evidence);
        }
        evidence(filing.evidence)?;
        let principal = state.accredited(&filing.principal)?;
        if signer != &filing.principal && principal.delegate.as_ref() != Some(signer) {
            return Err(Error::Unauthorized);
        }
        let mut interests = BTreeSet::new();
        for account in [
            &filing.borrower,
            &filing.underwriter,
            &filing.custodian,
            &filing.attestor,
        ] {
            if !interests.insert(state.accredited(account)?.holder.group) {
                return Err(Error::Conflict);
            }
        }
        for account in [signer, &filing.principal, &filing.speaker] {
            let group = state.accredited(account)?.holder.group;
            if [&filing.underwriter, &filing.custodian, &filing.attestor]
                .iter()
                .any(|key| {
                    state
                        .accreditation
                        .get(*key)
                        .is_some_and(|role| role.holder.group == group)
                })
            {
                return Err(Error::Conflict);
            }
            interests.insert(group);
        }
        let mut status = PetitionStatusV1 {
            case,
            received: state.height,
            eligibility: principal.evidence,
            threshold: state.policy.threshold,
            support: 1,
            phase: Phase::Collecting,
            decision_by: 0,
            appeal_from: 0,
            appeal_until: 0,
            deferrals: Vec::new(),
            refusal: None,
            reason: None,
            appeal: None,
            order: None,
            record: case,
            unanswered: 0,
        };
        clocks(
            &mut status,
            state
                .height
                .checked_add(state.policy.decision_blocks)
                .ok_or(Error::Overflow)?,
            state.policy.appeal_blocks,
        )?;
        Ok(Self {
            filing,
            status,
            interests,
            support: BTreeSet::from([principal.subject]),
            endorsements: BTreeSet::new(),
            docket: Vec::new(),
            available: false,
        })
    }

    fn threshold(&mut self, state: &CivicStateV1) -> Result<()> {
        let count = u16::try_from(self.support.len()).map_err(|_| Error::Capacity)?;
        self.status.support = count;
        if count < self.status.threshold {
            return Ok(());
        }
        self.status.phase = Phase::DecisionDue;
        // A recused first instance has no veto over access to independent review.
        if self.conflicted(state, &state.policy.agenda) {
            self.refuse(state, Error::Conflict, state.policy.procedure)?;
        } else if state.unreserved_investigation_cash()? < state.policy.investigation_cost {
            self.refuse(state, Error::Capacity, state.policy.procedure)?;
        }
        Ok(())
    }

    fn conflicted(&self, state: &CivicStateV1, officer: &OfficerV1) -> bool {
        self.interests.contains(&officer.group)
            || state
                .investigation_sponsor
                .as_ref()
                .and_then(|key| state.accreditation.get(key))
                .is_some_and(|sponsor| sponsor.holder.group == officer.group)
    }

    fn refuse(&mut self, state: &CivicStateV1, code: Error, reason: Id) -> Result<()> {
        evidence(reason)?;
        self.status.phase = Phase::Refused;
        self.status.refusal = Some(code);
        self.status.reason = Some(reason);
        self.status.appeal_from = state.height;
        self.status.appeal_until = state
            .height
            .checked_add(state.policy.appeal_blocks - 1)
            .ok_or(Error::Overflow)?;
        Ok(())
    }

    fn step(
        &mut self,
        state: &mut CivicStateV1,
        signer: &AccountId,
        step: PetitionStepV1,
    ) -> Result<Option<CivicTransferV1>> {
        let p = &state.policy;
        let now = state.height;
        let phase = self.status.phase;
        if phase == Phase::Closed {
            return Err(Error::Closed);
        }
        if matches!(
            step,
            Step::Support | Step::Defer(_) | Step::Hear | Step::Refuse(_)
        ) && now > self.status.decision_by
        {
            return Err(Error::Expired);
        }
        match step {
            Step::File(_) => return Err(Error::Duplicate),
            Step::Support => {
                let row = state.accredited(signer)?;
                if self.support.contains(&row.subject) {
                    return Err(Error::Duplicate);
                }
                if phase != Phase::Collecting {
                    return Err(Error::Closed);
                }
                self.support.insert(row.subject);
                self.interests.insert(row.holder.group);
                self.threshold(state)?;
            }
            Step::Defer(_) | Step::Hear | Step::Refuse(_) => {
                require(signer, &p.agenda.account)?;
                if self.conflicted(state, &p.agenda) {
                    return Err(Error::Conflict);
                }
                if phase != Phase::DecisionDue {
                    return Err(Error::Pending);
                }
                if let Step::Defer(reason) = step {
                    evidence(reason)?;
                    if self.status.deferrals.len() >= usize::from(p.max_deferrals) {
                        return Err(Error::Limit);
                    }
                    let end = self
                        .status
                        .decision_by
                        .checked_add(p.decision_blocks)
                        .ok_or(Error::Overflow)?;
                    clocks(&mut self.status, end, p.appeal_blocks)?;
                    self.status.deferrals.push((now, reason));
                } else if let Step::Refuse(reason) = step {
                    self.refuse(state, Error::Unauthorized, reason)?;
                } else {
                    self.hear(state)?;
                }
            }
            Step::Appeal(reason) => {
                if signer != &self.filing.speaker {
                    require(signer, &self.filing.principal)?;
                }
                evidence(reason)?;
                if !matches!(phase, Phase::DecisionDue | Phase::Refused)
                    || now < self.status.appeal_from
                {
                    return Err(Error::Pending);
                }
                if now > self.status.appeal_until {
                    return Err(Error::Expired);
                }
                self.status.appeal = Some(reason);
                self.status.phase = Phase::Appealed;
                let capacity = p
                    .reviewers
                    .iter()
                    .filter(|officer| !self.conflicted(state, officer))
                    .count();
                if capacity < usize::from(p.review_quorum) {
                    self.status.refusal = Some(Error::Capacity);
                }
            }
            Step::OrderHearing(order) => {
                if phase != Phase::Appealed {
                    return Err(Error::Pending);
                }
                let officer = p
                    .reviewers
                    .iter()
                    .find(|o| &o.account == signer)
                    .ok_or(Error::Unauthorized)?;
                if self.conflicted(state, officer) {
                    return Err(Error::Conflict);
                }
                // All endorsements are for one canonical remedy tied to the appeal.
                let expected =
                    digest(&(self.status.case, self.status.appeal.ok_or(Error::Evidence)?))?;
                if order != expected {
                    return Err(Error::Evidence);
                }
                if !self.endorsements.insert(signer.clone()) {
                    return Err(Error::Duplicate);
                }
                self.status.order = Some(order);
                if self.endorsements.len() >= usize::from(p.review_quorum) {
                    self.hear(state)?;
                }
            }
            Step::Publish(item) => {
                if phase != Phase::Hearing {
                    return Err(Error::Pending);
                }
                let row = state.accredited(signer)?;
                if matches!(item.kind, MaterialKindV1::Competing)
                    && self.interests.contains(&row.holder.group)
                {
                    return Err(Error::Conflict);
                }
                self.publish(signer, item)?;
            }
            Step::AttestAvailable(root) | Step::Close(root) => {
                require(signer, &p.auditor.account)?;
                if phase != Phase::Hearing || root != self.status.record || !self.complete() {
                    return Err(Error::Evidence);
                }
                if matches!(step, Step::AttestAvailable(_)) {
                    if self.available {
                        return Err(Error::Duplicate);
                    }
                    self.available = true;
                } else {
                    if !self.available {
                        return Err(Error::Evidence);
                    }
                    self.status.phase = Phase::Closed;
                    state.investigations = state
                        .investigations
                        .checked_sub(p.investigation_cost)
                        .ok_or(Error::Limit)?;
                    return Ok(Some(transfer(
                        &p.escrow,
                        &self.filing.attestor,
                        p.investigation_cost,
                    )));
                }
            }
        }
        Ok(None)
    }

    fn hear(&mut self, state: &CivicStateV1) -> Result<()> {
        if state.unreserved_investigation_cash()? < state.policy.investigation_cost {
            return Err(Error::Capacity);
        }
        self.status.phase = Phase::Hearing;
        Ok(())
    }

    fn complete(&self) -> bool {
        use MaterialKindV1 as Kind;
        [Kind::Proposal, Kind::Competing, Kind::NoAction]
            .iter()
            .all(|kind| self.docket.iter().any(|(_, item)| &item.kind == kind))
            && self
                .docket
                .iter()
                .any(|(_, item)| matches!(item.kind, Kind::Translation(_)))
    }

    fn publish(&mut self, signer: &AccountId, item: PublicationV1) -> Result<()> {
        use MaterialKindV1 as Kind;
        if self.docket.len() >= MAX_MATERIALS {
            return Err(Error::Capacity);
        }
        evidence(item.content)?;
        if self
            .docket
            .iter()
            .any(|(_, prior)| prior.content == item.content)
        {
            return Err(Error::Duplicate);
        }
        match item.kind {
            Kind::Question => {
                self.status.unanswered = self
                    .status
                    .unanswered
                    .checked_add(1)
                    .ok_or(Error::Overflow)?
            }
            Kind::Response(id) => {
                if !self
                    .docket
                    .iter()
                    .any(|(_, q)| q.content == id && q.kind == Kind::Question)
                {
                    return Err(Error::Evidence);
                }
                if !self
                    .docket
                    .iter()
                    .any(|(_, response)| response.kind == Kind::Response(id))
                {
                    self.status.unanswered = self
                        .status
                        .unanswered
                        .checked_sub(1)
                        .ok_or(Error::Evidence)?;
                }
            }
            Kind::Translation(id) if !self.docket.iter().any(|(_, prior)| prior.content == id) => {
                return Err(Error::Evidence);
            }
            _ => {}
        }
        self.status.record = digest(&(self.status.record, signer.clone(), item.clone()))?;
        self.docket.push((signer.clone(), item));
        self.available = false;
        Ok(())
    }

    pub(super) fn validate(&self, state: &CivicStateV1, key: &Id) -> Result<()> {
        let p = &state.policy;
        let s = &self.status;
        if *key != s.case
            || digest(&self.filing)? != *key
            || s.received > state.height
            || s.threshold != p.threshold
            || usize::from(s.support) != self.support.len()
            || self.support.is_empty()
            || self.support.len() > MAX_CIVIC_ACCOUNTS
            || self.interests.len() > MAX_CIVIC_ACCOUNTS
            || (s.support < s.threshold) != (s.phase == Phase::Collecting)
            || s.deferrals.len() > usize::from(p.max_deferrals)
            || self.docket.len() > MAX_MATERIALS
            || self.endorsements.len() > usize::from(p.review_quorum)
            || self.endorsements.iter().any(|who| {
                !p.reviewers
                    .iter()
                    .any(|officer| &officer.account == who && !self.conflicted(state, officer))
            })
            || (s.phase == Phase::Closed && (!self.available || !self.complete()))
            || (self.available && !matches!(s.phase, Phase::Hearing | Phase::Closed))
        {
            return Err(Error::Evidence);
        }
        let mut replay = self.clone();
        replay.status.record = *key;
        replay.status.unanswered = 0;
        replay.docket.clear();
        for (author, item) in &self.docket {
            replay.publish(author, item.clone())?;
        }
        if replay.status.record != s.record || replay.status.unanswered != s.unanswered {
            return Err(Error::Evidence);
        }
        Ok(())
    }
}
