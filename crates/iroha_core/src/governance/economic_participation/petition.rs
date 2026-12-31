//! Filing and review are separate from any motion executable by Parliament.

use super::*;
use PetitionPhaseV1 as Phase;
use PetitionStepV1 as Step;

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::governance::economic_participation::Case")]
pub(super) struct Case {
    filing: FilingV1,
    submitter: AccountId,
    // Frozen with the private case so restore detects a substituted fee
    // program, even if both programs have the same owner or control group.
    fee_sponsor: Option<FeeSponsorProgramRevisionKey>,
    status: PetitionStatusV1,
    interests: BTreeSet<Id>,
    support: BTreeSet<Id>,
    endorsements: BTreeSet<AccountId>,
    docket: Vec<(AccountId, PublicationV1)>,
    // One pending or confirmed exception for this exact docket. Any
    // publication invalidates it, including a competing author's submission.
    review: Option<(PublicationReviewV1, bool)>,
    available: bool,
}

fn clocks(status: &mut PetitionStatusV1, end: u64, policy: &CivicPolicyV1) -> Result<()> {
    status.decision_by = end;
    status.appeal_from = end.checked_add(1).ok_or(Error::Overflow)?;
    review_window(status, policy)
}

fn review_window(status: &mut PetitionStatusV1, policy: &CivicPolicyV1) -> Result<()> {
    status.appeal_until = status
        .appeal_from
        .checked_add(policy.appeal_blocks - 1)
        .ok_or(Error::Overflow)?;
    status.review_by = status
        .appeal_until
        .checked_add(policy.completion_blocks)
        .ok_or(Error::Overflow)?;
    Ok(())
}

impl CivicStateV1 {
    /// The only new cash allowed during completion is a shortfall on
    /// already filed cases. The obligation classifier sees the stored height.
    /// Execution and journal replay recheck at the actual block height.
    pub(crate) fn funds_pending_hearings(
        &self,
        action: &CivicActionV1,
        height: Option<u64>,
    ) -> bool {
        let CivicActionV1::FundInvestigations(amount) = action else {
            return false;
        };
        let at = height.unwrap_or(self.height);
        if *amount == 0 || at < self.height {
            return false;
        }
        let pending = self
            .cases
            .values()
            .filter(|row| {
                matches!(
                    row.status.phase,
                    Phase::Collecting | Phase::DecisionDue | Phase::Refused | Phase::Appealed
                ) && at <= row.status.last_action_height()
            })
            .count();
        // Both operands are bounded by u64, including the smaller MAX_PETITIONS.
        let needed = pending as u128 * u128::from(self.policy.investigation_cost);
        self.unreserved_investigation_cash()
            .is_ok_and(|free| u128::from(free) + u128::from(*amount) <= needed)
    }

    pub(super) fn investigation_open(&self) -> bool {
        self.height <= self.policy.filing_end
            || self.cases.values().any(|row| row.unresolved(self.height))
    }
    /// Public receipt for the latest step, including earliest lawful appeal.
    #[must_use]
    pub fn petition_status(&self, case: Id) -> Option<&PetitionStatusV1> {
        self.cases.get(&case).map(|row| &row.status)
    }

    /// Current docket commitment attested by the auditor. Any further
    /// publication clears the attestation until the new record is checked.
    #[must_use]
    pub fn petition_attested_root(&self, case: Id) -> Option<Id> {
        let row = self.cases.get(&case)?;
        row.available.then_some(row.status.record)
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
        sponsor: Option<&FeeSponsorProgramRevisionKey>,
    ) -> Result<(PetitionStatusV1, Option<CivicTransferV1>)> {
        let id = command.case;
        let mut row = if let Step::File(filing) = command.step {
            if self.height > self.policy.filing_end {
                return Err(Error::Expired);
            }
            if self.cases.contains_key(&id) {
                return Err(Error::Duplicate);
            }
            if self.cases.len() >= MAX_PETITIONS {
                return Err(Error::Capacity);
            }
            let row = Case::file(self, signer, id, *filing, sponsor)?;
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
    pub(super) fn unresolved(&self, height: u64) -> bool {
        match self.status.phase {
            Phase::Collecting => height <= self.status.decision_by,
            Phase::DecisionDue | Phase::Refused => height <= self.status.appeal_until,
            Phase::Hearing | Phase::Appealed => true,
            Phase::Closed | Phase::Withdrawn | Phase::Lapsed => false,
        }
    }

    pub(super) fn retain_parties(&self, accounts: &mut BTreeSet<AccountId>) {
        // Only the principal signed this exact filing (directly or by
        // delegation). Merely being mentioned cannot immobilize a party.
        accounts.insert(self.filing.principal.clone());
        if self.docket.iter().any(|(author, item)| {
            author == &self.filing.attestor && item.kind == MaterialKindV1::Investigation
        }) {
            accounts.insert(self.filing.attestor.clone());
        }
    }

    fn file(
        state: &CivicStateV1,
        signer: &AccountId,
        case: Id,
        filing: FilingV1,
        sponsor: Option<&FeeSponsorProgramRevisionKey>,
    ) -> Result<Self> {
        let principal = state.accredited(&filing.principal)?;
        if filing.case_for(signer, principal, state.height)? != case {
            return Err(Error::Evidence);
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
        for account in [signer, &filing.principal, &filing.speaker]
            .into_iter()
            .chain(sponsor.map(|key| &key.program_id.sponsor))
        {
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
            review_by: 0,
            hearing_by: None,
            deferrals: Vec::new(),
            refusal: None,
            reason: None,
            appeal: None,
            withdrawal: None,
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
            &state.policy,
        )?;
        Ok(Self {
            filing,
            submitter: signer.clone(),
            fee_sponsor: sponsor.cloned(),
            status,
            interests,
            support: BTreeSet::from([principal.subject]),
            endorsements: BTreeSet::new(),
            docket: Vec::new(),
            review: None,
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
        if self.conflicted(&state.policy.agenda) {
            self.refuse(state, Error::Conflict, state.policy.procedure)?;
        } else if state.unreserved_investigation_cash()? < state.policy.investigation_cost {
            self.refuse(state, Error::Capacity, state.policy.procedure)?;
        }
        Ok(())
    }

    pub(super) fn closed(&self) -> bool {
        self.status.phase == Phase::Closed
    }

    fn conflicted(&self, officer: &OfficerV1) -> bool {
        self.interests.contains(&officer.group)
    }

    fn refuse(&mut self, state: &CivicStateV1, code: Error, reason: Id) -> Result<()> {
        evidence(reason)?;
        self.status.phase = Phase::Refused;
        self.status.refusal = Some(code);
        self.status.reason = Some(reason);
        self.status.appeal_from = state.height;
        review_window(&mut self.status, &state.policy)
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
        if matches!(phase, Phase::Closed | Phase::Withdrawn | Phase::Lapsed) {
            return Err(Error::Closed);
        }
        // Preserve the reserve and the retained parties until an explicit
        // terminal step. No late endorsements or changes to an expired docket.
        if matches!(phase, Phase::Hearing | Phase::Appealed)
            && now > self.status.last_action_height()
            && !matches!(step, Step::Lapse)
        {
            return Err(Error::Expired);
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
            Step::Withdraw(reason) => {
                require(signer, &self.filing.principal)?;
                evidence(reason)?;
                if phase == Phase::Hearing || !self.unresolved(now) {
                    return Err(Error::Closed);
                }
                self.status.withdrawal = Some(reason);
                self.status.phase = Phase::Withdrawn;
            }
            Step::Lapse => {
                if now <= self.status.last_action_height() {
                    return Err(Error::Pending);
                }
                if self.available {
                    return self.settle(state).map(Some);
                }
                self.review = None;
                self.status.phase = Phase::Lapsed;
            }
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
                if self.conflicted(&p.agenda) {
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
                    clocks(&mut self.status, end, p)?;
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
                // The party's appeal supersedes an uncompleted panel motion.
                // Votes on the missed deadline cannot count for the appeal.
                self.endorsements.clear();
                self.status.order = None;
                self.status.appeal = Some(reason);
                self.status.phase = Phase::Appealed;
                let capacity = p
                    .reviewers
                    .iter()
                    .filter(|officer| !self.conflicted(officer))
                    .count();
                if capacity < usize::from(p.review_quorum) {
                    self.status.refusal = Some(Error::Capacity);
                }
            }
            Step::OrderHearing(order) => {
                if phase == Phase::DecisionDue && now > self.status.decision_by {
                    if now > self.status.appeal_until {
                        return Err(Error::Expired);
                    }
                } else if phase != Phase::Appealed {
                    return Err(Error::Pending);
                }
                let officer = p
                    .reviewers
                    .iter()
                    .find(|o| &o.account == signer)
                    .ok_or(Error::Unauthorized)?;
                if self.conflicted(officer) {
                    return Err(Error::Conflict);
                }
                if order != self.status.hearing_order()? {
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
            Step::ReviewPublication(review) => {
                if phase != Phase::Hearing {
                    return Err(Error::Pending);
                }
                let registrar = signer == &p.registrar.account;
                if !registrar {
                    require(signer, &p.auditor.account)?;
                }
                let row = state
                    .accreditation
                    .get(&review.author)
                    .ok_or(Error::Unauthorized)?;
                if row.valid_through >= now || review.evidence == row.evidence {
                    return Err(Error::InvalidTerms);
                }
                if now > review.valid_through {
                    return Err(Error::Expired);
                }
                if review.standing != digest(row)? {
                    return Err(Error::Stale);
                }
                self.check_review(state, &review)?;
                if registrar {
                    if self
                        .review
                        .as_ref()
                        .is_some_and(|(prior, _)| prior == review.as_ref())
                    {
                        return Err(Error::Duplicate);
                    }
                    self.review = Some((*review, false));
                } else {
                    let (requested, confirmed) = self.review.as_mut().ok_or(Error::Pending)?;
                    if *requested != *review {
                        return Err(Error::Evidence);
                    }
                    if *confirmed {
                        return Err(Error::Duplicate);
                    }
                    *confirmed = true;
                }
            }
            Step::Publish(item) => {
                if phase != Phase::Hearing {
                    return Err(Error::Pending);
                }
                let row = state.accreditation.get(signer).ok_or(Error::Unauthorized)?;
                if now > row.valid_through {
                    let Some((r, true)) = &self.review else {
                        return Err(Error::Expired);
                    };
                    if &r.author != signer
                        || r.item != item
                        || now > r.valid_through
                        || r.record != self.status.record
                        || r.standing != digest(row)?
                    {
                        return Err(Error::Expired);
                    }
                    self.check_review(state, r)?;
                }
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
                    return self.settle(state).map(Some);
                }
            }
        }
        Ok(None)
    }

    fn settle(&mut self, state: &mut CivicStateV1) -> Result<CivicTransferV1> {
        if self.status.phase != Phase::Hearing || !self.available || !self.complete() {
            return Err(Error::Evidence);
        }
        let policy = &state.policy;
        state.investigations = state
            .investigations
            .checked_sub(policy.investigation_cost)
            .ok_or(Error::Limit)?;
        self.review = None;
        self.status.phase = Phase::Closed;
        Ok(transfer(
            &policy.escrow,
            &self.filing.attestor,
            policy.investigation_cost,
        ))
    }

    fn hear(&mut self, state: &CivicStateV1) -> Result<()> {
        if state.unreserved_investigation_cash()? < state.policy.investigation_cost {
            return Err(Error::Capacity);
        }
        self.status.hearing_by = Some(
            state
                .height
                .checked_add(state.policy.completion_blocks)
                .ok_or(Error::Overflow)?,
        );
        self.status.phase = Phase::Hearing;
        Ok(())
    }

    fn complete(&self) -> bool {
        self.missing_materials(None) == 0
    }

    // Recheck the exact role, mandatory material, translation references
    // and remaining capacity. Time and current accreditation are checked
    // when signing and using the review. Dormant approvals may expire.
    fn check_review(&self, state: &CivicStateV1, r: &PublicationReviewV1) -> Result<()> {
        let row = state
            .accreditation
            .get(&r.author)
            .ok_or(Error::Unauthorized)?;
        evidence(r.evidence)?;
        evidence(r.standing)?;
        if self.status.phase != Phase::Hearing || self.status.record != r.record {
            return Err(Error::Stale);
        }
        if r.valid_through < self.status.received
            || self.missing_materials(Some(r.item.kind)) >= self.missing_materials(None)
        {
            return Err(Error::InvalidTerms);
        }
        if r.item.kind == MaterialKindV1::Competing && self.interests.contains(&row.holder.group) {
            return Err(Error::Conflict);
        }
        self.clone().publish(&r.author, r.item)
    }

    // An optional publication or a second item of one required kind must
    // leave room for each still-missing kind. A translation may refer to
    // any earlier entry, including a question or a competing proposal.
    fn missing_materials(&self, candidate: Option<MaterialKindV1>) -> usize {
        use MaterialKindV1 as Kind;
        let mut kinds = self
            .docket
            .iter()
            .map(|(_, item)| item.kind)
            .chain(candidate);
        let missing = [
            Kind::Proposal,
            Kind::Competing,
            Kind::NoAction,
            Kind::Investigation,
        ]
        .into_iter()
        .filter(|required| !kinds.clone().any(|kind| kind == *required))
        .count();
        missing + usize::from(!kinds.any(|kind| matches!(kind, Kind::Translation(_))))
    }

    fn publish(&mut self, signer: &AccountId, item: PublicationV1) -> Result<()> {
        use MaterialKindV1 as Kind;
        if item.kind == Kind::Investigation {
            require(signer, &self.filing.attestor)?;
        }
        if item.kind == Kind::Proposal && signer != &self.filing.speaker {
            require(signer, &self.filing.principal)?;
        }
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
        if self.docket.len() + 1 + self.missing_materials(Some(item.kind)) > MAX_MATERIALS {
            return Err(Error::Capacity);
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
        self.status.record = digest(&(self.status.record, signer.clone(), item))?;
        self.docket.push((signer.clone(), item));
        self.review = None;
        self.available = false;
        Ok(())
    }

    fn validate_clocks(&self, state: &CivicStateV1) -> Result<()> {
        let s = &self.status;
        let p = &state.policy;
        let mut deadline = s
            .received
            .checked_add(p.decision_blocks)
            .ok_or(Error::Overflow)?;
        let mut earliest = s.received;
        for &(at, reason) in &s.deferrals {
            evidence(reason)?;
            if at < earliest || at > deadline || at > state.height {
                return Err(Error::Evidence);
            }
            earliest = at;
            deadline = deadline
                .checked_add(p.decision_blocks)
                .ok_or(Error::Overflow)?;
        }
        let valid_start = if let Some(reason) = s.reason {
            evidence(reason)?;
            s.refusal.is_some()
                && s.appeal_from >= earliest
                && s.appeal_from <= deadline.min(state.height)
        } else {
            deadline.checked_add(1) == Some(s.appeal_from)
        };
        let before_appeal = state.height < s.appeal_from;
        if !valid_start
            || s.decision_by != deadline
            || s.appeal_from.checked_add(p.appeal_blocks - 1) != Some(s.appeal_until)
            || s.appeal_until.checked_add(p.completion_blocks) != Some(s.review_by)
            || (matches!(s.phase, Phase::Hearing | Phase::Closed) && s.hearing_by.is_none())
            || s.hearing_by.is_some_and(|by| {
                !matches!(s.phase, Phase::Hearing | Phase::Closed | Phase::Lapsed)
                    || s.support < s.threshold
                    || by.checked_sub(p.completion_blocks).is_none_or(|at| {
                        at < earliest
                            || at > state.height.min(s.review_by)
                            || (s.appeal.is_some() && at < s.appeal_from)
                    })
            })
            || (s.phase == Phase::Refused && (s.refusal.is_none() || s.reason.is_none()))
            || (s.phase == Phase::Appealed && s.appeal.is_none())
            || s.appeal
                .is_some_and(|appeal| appeal == [0; 32] || before_appeal)
        {
            return Err(Error::Evidence);
        }
        let scheduled = s.hearing_by.is_some();
        let endorsed = !self.endorsements.is_empty();
        if endorsed != s.order.is_some()
            || (endorsed
                && (s.order != Some(s.hearing_order()?)
                    || s.support < s.threshold
                    || before_appeal))
        {
            return Err(Error::Evidence);
        }
        if (scheduled && (s.appeal.is_some() || endorsed))
            != (self.endorsements.len() == usize::from(p.review_quorum))
            || ((scheduled || endorsed)
                && s.appeal.is_none()
                && (s.refusal.is_some() || self.conflicted(&p.agenda)))
            || (!scheduled && !self.docket.is_empty())
        {
            return Err(Error::Evidence);
        }
        if let Some(by) = s.hearing_by
            && s.appeal.is_none()
        {
            let at = by.checked_sub(p.completion_blocks).ok_or(Error::Evidence)?;
            if (endorsed && !(s.appeal_from..=s.appeal_until).contains(&at))
                || (!endorsed && at > s.decision_by)
            {
                return Err(Error::Evidence);
            }
        }
        Ok(())
    }

    fn validate_interests(&self, state: &CivicStateV1) -> Result<()> {
        let f = &self.filing;
        let row = |account: &AccountId| state.accreditation.get(account).ok_or(Error::Evidence);
        evidence(self.status.eligibility)?;
        evidence(f.evidence)?;
        let mut interests = BTreeSet::new();
        for account in [&f.underwriter, &f.custodian, &f.attestor] {
            if !interests.insert(row(account)?.holder.group) {
                return Err(Error::Conflict);
            }
        }
        let mut speakers = BTreeSet::new();
        if self
            .fee_sponsor
            .as_ref()
            .is_some_and(|key| key.revision == 0)
        {
            return Err(Error::Evidence);
        }
        for account in [&f.borrower, &f.principal, &f.speaker, &self.submitter]
            .into_iter()
            .chain(self.fee_sponsor.as_ref().map(|key| &key.program_id.sponsor))
        {
            let group = row(account)?.holder.group;
            if interests.contains(&group) {
                return Err(Error::Conflict);
            }
            speakers.insert(group);
        }
        interests.extend(speakers);
        if !self.support.contains(&row(&f.principal)?.subject) {
            return Err(Error::Evidence);
        }
        let mut count = 0;
        for supporter in state
            .accreditation
            .values()
            .filter(|a| self.support.contains(&a.subject))
        {
            count += 1;
            interests.insert(supporter.holder.group);
        }
        if count != self.support.len() || interests != self.interests {
            return Err(Error::Evidence);
        }
        Ok(())
    }

    pub(super) fn validate(&self, state: &CivicStateV1, key: &Id) -> Result<()> {
        let p = &state.policy;
        let s = &self.status;
        if *key != s.case
            || digest(&self.filing)? != *key
            || s.received > state.height
            || s.received == 0
            || s.received > p.filing_end
            || s.threshold != p.threshold
            || usize::from(s.support) != self.support.len()
            || self.support.is_empty()
            || self.support.len() > MAX_CIVIC_ACCOUNTS
            || self.interests.len() > MAX_CIVIC_ACCOUNTS
            || (!matches!(s.phase, Phase::Withdrawn | Phase::Lapsed)
                && (s.support < s.threshold) != (s.phase == Phase::Collecting))
            || (s.phase == Phase::Withdrawn) != s.withdrawal.is_some()
            || s.withdrawal == Some([0; 32])
            || s.phase == Phase::Lapsed && state.height <= s.last_action_height()
            || s.deferrals.len() > usize::from(p.max_deferrals)
            || self.docket.len() > MAX_MATERIALS
            || self.endorsements.len() > usize::from(p.review_quorum)
            || self.endorsements.iter().any(|who| {
                !p.reviewers
                    .iter()
                    .any(|officer| &officer.account == who && !self.conflicted(officer))
            })
            || (s.phase == Phase::Closed && (!self.available || !self.complete()))
            || (self.available
                && (!self.complete() || !matches!(s.phase, Phase::Hearing | Phase::Closed)))
        {
            return Err(Error::Evidence);
        }
        self.validate_clocks(state)?;
        self.validate_interests(state)?;
        if let Some((review, _)) = &self.review {
            self.check_review(state, review)?;
        }
        let mut replay = self.clone();
        replay.status.record = *key;
        replay.status.unanswered = 0;
        replay.docket.clear();
        for (author, item) in &self.docket {
            let row = state.accreditation.get(author).ok_or(Error::Evidence)?;
            if item.kind == MaterialKindV1::Competing && self.interests.contains(&row.holder.group)
            {
                return Err(Error::Conflict);
            }
            replay.publish(author, *item)?;
        }
        if replay.status.record != s.record || replay.status.unanswered != s.unanswered {
            return Err(Error::Evidence);
        }
        Ok(())
    }
}
