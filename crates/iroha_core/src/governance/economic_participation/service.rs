//! Private service-administration ledger. One-time civic payee accounts are
//! distinct from seat credentials. Only cohort totals are public.

use super::*;
use ServiceActionV1 as Action;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::governance::economic_participation::Arm")]
enum Arm {
    Advance,
    Ordinary,
    Alternate,
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::governance::economic_participation::Invitation")]
struct Invitation {
    arm: Arm,
    invited: bool,
    paid: u64,
    available: bool,
    declined: bool,
    attended: bool,
    left: bool,
    completed: bool,
    unanswered: bool,
    reimbursed: bool,
}

impl Invitation {
    fn new(arm: Arm) -> Self {
        Self {
            arm,
            invited: arm != Arm::Alternate,
            paid: 0,
            available: false,
            declined: false,
            attended: false,
            left: false,
            completed: false,
            unanswered: false,
            reimbursed: false,
        }
    }

    fn current(&self) -> bool {
        self.invited && !self.declined && !self.left
    }

    fn tally(&self, group: &mut CohortV1) -> Result<()> {
        // Bound by MAX_CIVIC_ACCOUNTS before every call.
        group.invited += 1;
        group.available += u16::from(self.available);
        group.declined += u16::from(self.declined);
        group.attended += u16::from(self.attended);
        group.departed += u16::from(self.left);
        group.completed += u16::from(self.completed);
        group.unanswered += u16::from(self.unanswered);
        group.paid = group.paid.checked_add(self.paid).ok_or(Error::Overflow)?;
        Ok(())
    }
}

// Reconcile privately even after deleting individual rows. A redacted public
// amount must never count as zero when computing the funder's refund.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::governance::economic_participation::ServiceTotals")]
struct ServiceTotals {
    prepaid: CohortV1,
    ordinary: CohortV1,
    before_seal: u16,
    after_seal: u16,
    alternate_paid: u64,
}

impl ServiceTotals {
    fn publish(self, floor: u16) -> Result<ParticipationReportV1> {
        if floor < 2 || self.prepaid.invited < floor || self.ordinary.invited < floor {
            return Err(Error::Capacity);
        }
        let substitutes = u32::from(self.before_seal) + u32::from(self.after_seal);
        Ok(ParticipationReportV1 {
            prepaid: self.prepaid,
            ordinary: self.ordinary,
            before_seal: self.before_seal,
            after_seal: self.after_seal,
            alternate_paid: (substitutes >= u32::from(floor)).then_some(self.alternate_paid),
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::governance::economic_participation::Trial")]
pub(super) struct Trial {
    funder: Option<AccountId>,
    pub(super) cash: u64,
    refunded: bool,
    pub(super) enrolled: BTreeMap<AccountId, selection::CampaignStanding>,
    invitations: BTreeMap<AccountId, Invitation>,
    alternates: Vec<AccountId>,
    sealed: bool,
    before: u16,
    after: u16,
    archived: Option<ServiceTotals>,
}

impl Trial {
    pub(super) fn awaiting_erasure(&self) -> bool {
        !self.enrolled.is_empty()
    }

    pub(super) fn retain_parties(&self, accounts: &mut BTreeSet<AccountId>) {
        if !self.refunded {
            accounts.extend(self.funder.iter().cloned());
        }
        accounts.extend(self.enrolled.keys().cloned());
    }

    pub(super) const fn archived(&self) -> bool {
        self.archived.is_some()
    }

    pub(super) fn includes_group(&self, state: &CivicStateV1, group: Id) -> bool {
        self.enrolled.keys().any(|a| {
            state
                .accreditation
                .get(a)
                .is_none_or(|row| row.holder.group == group)
        })
    }

    pub(super) fn draw(&mut self, t: &ParticipationTermsV1, key: Id) -> Result<()> {
        // Insufficient volunteers cannot hold the bond campaign hostage.
        let count = usize::from(t.invitations);
        if self.funder.is_none() || self.enrolled.len() < count {
            return Ok(());
        }
        let mut ranked = backing::rank_enrolled(&self.enrolled, t.slot, key, 1)?;
        if ranked.len() < count {
            return Ok(());
        }
        self.alternates = ranked.split_off(count);
        self.alternates.truncate(usize::from(t.alternates));
        let mixed = backing::rank(&ranked.into_iter().collect(), key, 2)?;
        for (index, account) in mixed.into_iter().enumerate() {
            let arm = if index < count / 2 {
                Arm::Advance
            } else {
                Arm::Ordinary
            };
            self.invitations.insert(account, Invitation::new(arm));
        }
        for alternate in &self.alternates {
            self.invitations
                .insert(alternate.clone(), Invitation::new(Arm::Alternate));
        }
        Ok(())
    }

    fn totals(&self) -> Result<ServiceTotals> {
        if let Some(report) = self.archived {
            return Ok(report);
        }
        if self.invitations.len() > MAX_CIVIC_ACCOUNTS {
            return Err(Error::Capacity);
        }
        let mut report = ServiceTotals {
            before_seal: self.before,
            after_seal: self.after,
            ..Default::default()
        };
        for invite in self.invitations.values() {
            match invite.arm {
                Arm::Advance => invite.tally(&mut report.prepaid)?,
                Arm::Ordinary => invite.tally(&mut report.ordinary)?,
                Arm::Alternate => {
                    report.alternate_paid = report
                        .alternate_paid
                        .checked_add(invite.paid)
                        .ok_or(Error::Overflow)?
                }
            }
        }
        Ok(report)
    }

    fn substitute(&mut self, t: &ParticipationTermsV1) -> Result<()> {
        if self.sealed && t.panel == PanelRuleV1::Binding {
            return Ok(());
        }
        if let Some(next) = self.alternates.iter().find_map(|id| {
            self.invitations
                .get(id)
                .filter(|row| !row.invited)
                .map(|_| id.clone())
        }) {
            self.invitations
                .get_mut(&next)
                .ok_or(Error::Evidence)?
                .invited = true;
            let counter = if self.sealed {
                &mut self.after
            } else {
                &mut self.before
            };
            *counter = counter.checked_add(1).ok_or(Error::Overflow)?;
        }
        Ok(())
    }

    pub(super) fn purge(&mut self) -> Result<()> {
        if self.archived.is_some() {
            return Err(Error::Duplicate);
        }
        self.archived = Some(self.totals()?);
        self.enrolled.clear();
        self.invitations.clear();
        self.alternates.clear();
        Ok(())
    }

    pub(super) fn validate(&self, state: &CivicStateV1) -> Result<()> {
        let Some(t) = &state.policy.experiment else {
            return if self == &Self::default() {
                Ok(())
            } else {
                Err(Error::Evidence)
            };
        };
        if self.enrolled.len() > MAX_CIVIC_ACCOUNTS
            || self.invitations.len() > self.enrolled.len()
            || self.alternates.len() > usize::from(t.alternates)
            || (self.after != 0 && (!self.sealed || t.panel == PanelRuleV1::Binding))
            || self.archived.is_some() && (!self.enrolled.is_empty() || state.height < t.erase_from)
            || self.refunded && (self.cash != 0 || state.height <= t.service_end)
            || self.archived.is_none() && state.height >= t.erase_from
            || self.archived.is_some()
                && (!self.invitations.is_empty() || !self.alternates.is_empty())
            || self.funder.as_ref().is_some_and(|funder| {
                state
                    .accreditation
                    .get(funder)
                    .is_none_or(|row| self.includes_group(state, row.holder.group))
            })
            || self.funder.is_none() && (self.refunded || !self.invitations.is_empty())
        {
            return Err(Error::Evidence);
        }
        let cost = t.costs.total()?;
        for (id, row) in &self.invitations {
            if !self
                .enrolled
                .get(id)
                .is_some_and(|entry| entry.eligible(t.slot))
                || row.paid > cost
                || row.reimbursed && !row.attended
                || row.attended && !row.available
                || row.available && (!row.invited || row.declined)
                || row.completed && (!row.attended || row.left)
                || row.unanswered && !row.left
                || row.left && !row.available
                || row.attended && !self.sealed
                || row.declined && !row.invited
                || row.reimbursed && row.paid != cost
                || !row.reimbursed
                    && row.paid != 0
                    && (row.arm != Arm::Advance || row.paid != t.advance)
                || row.arm == Arm::Advance
                    && (row.available || row.declined)
                    && row.paid < t.advance
            {
                return Err(Error::Evidence);
            }
        }
        let report = self.totals()?;
        if report.before_seal != self.before
            || report.after_seal != self.after
            || u32::from(self.before) + u32::from(self.after) > u32::from(t.alternates)
            || ((report.prepaid.invited != 0 || report.ordinary.invited != 0)
                && (report.prepaid.invited != t.invitations / 2
                    || report.ordinary.invited != t.invitations - t.invitations / 2))
        {
            return Err(Error::Evidence);
        }
        for group in [report.prepaid, report.ordinary] {
            if u32::from(group.available) + u32::from(group.declined) > u32::from(group.invited)
                || group.attended > group.available
                || group.completed > group.attended
                || group.unanswered > group.departed
                || u32::from(group.completed) + u32::from(group.departed)
                    > u32::from(group.available)
                || group.paid
                    > cost
                        .checked_mul(u64::from(group.invited))
                        .ok_or(Error::Overflow)?
            {
                return Err(Error::Evidence);
            }
        }
        let paid = report
            .prepaid
            .paid
            .checked_add(report.ordinary.paid)
            .and_then(|n| n.checked_add(report.alternate_paid))
            .ok_or(Error::Overflow)?;
        let total = if self.funder.is_some() {
            t.prefunding()?
        } else {
            0
        };
        if paid > total || !self.refunded && total - paid != self.cash {
            return Err(Error::Evidence);
        }
        Ok(())
    }
}

impl CivicStateV1 {
    /// Private view for the authenticated payee. The first value indicates
    /// advance payment and the second indicates a substitute invitation.
    /// This record contains no ballot or credential identifier.
    #[must_use]
    pub fn service_invitation(&self, payee: &AccountId) -> Option<(bool, bool)> {
        let row = self.trial.invitations.get(payee)?;
        row.invited
            .then_some((row.arm == Arm::Advance, row.arm == Arm::Alternate))
    }

    /// Release sufficiently large aggregate cohorts at the committed view
    /// height. The final claim block is inclusive. A quiet campaign needs no
    /// additional transaction to publish its original invitation counts.
    ///
    /// # Errors
    /// Refuses a view older than the civic state, pending or undersized groups
    /// and corrupt accounting.
    pub fn participation_report_at(&self, height: u64) -> Result<ParticipationReportV1> {
        if height < self.height {
            return Err(Error::Stale);
        }
        let t = self.policy.experiment.as_ref().ok_or(Error::Closed)?;
        if height <= t.service_end {
            return Err(Error::Pending);
        }
        self.trial.totals()?.publish(t.cohort_floor)
    }

    pub(super) fn service(
        &mut self,
        signer: &AccountId,
        step: Action,
    ) -> Result<Option<CivicTransferV1>> {
        let t = self.policy.experiment.as_ref().ok_or(Error::Closed)?;
        let escrow = &self.policy.escrow;
        let now = self.height;
        if now > t.service_end && !matches!(step, Action::Purge | Action::Refund) {
            return Err(Error::Expired);
        }
        if matches!(step, Action::Fund | Action::Enroll) {
            let group = self.accredited(signer)?.holder.group;
            if (step == Action::Fund && self.trial.includes_group(self, group))
                || (step == Action::Enroll
                    && self.trial.funder.as_ref().is_some_and(|funder| {
                        self.accreditation
                            .get(funder)
                            .is_none_or(|row| row.holder.group == group)
                    }))
            {
                return Err(Error::Conflict);
            }
        }
        let trial = &mut self.trial;
        match step {
            Action::Fund => {
                if now > t.cutoff {
                    return Err(Error::Expired);
                }
                if trial.funder.is_some() {
                    return Err(Error::Duplicate);
                }
                trial.funder = Some(signer.clone());
                trial.cash = t.prefunding()?;
                return Ok(Some(transfer(signer, escrow, trial.cash)));
            }
            Action::Enroll => {
                let standing = self.require_applicant(signer, t)?;
                if self
                    .trial
                    .enrolled
                    .insert(signer.clone(), standing)
                    .is_some()
                {
                    return Err(Error::Duplicate);
                }
            }
            Action::Seal => {
                if now < t.seal_from {
                    return Err(Error::Pending);
                }
                if trial.sealed {
                    return Err(Error::Duplicate);
                }
                if trial
                    .invitations
                    .values()
                    .filter(|row| row.current() && row.available)
                    .count()
                    != usize::from(t.invitations)
                {
                    return Err(Error::Capacity);
                }
                // Permissionless at the committed time with a complete roster.
                trial.sealed = true;
            }
            Action::Refund => {
                require(signer, trial.funder.as_ref().ok_or(Error::Unauthorized)?)?;
                if now <= t.service_end {
                    return Err(Error::Pending);
                }
                if trial.refunded {
                    return Err(Error::Duplicate);
                }
                trial.refunded = true;
                let remaining = std::mem::take(&mut trial.cash);
                if remaining != 0 {
                    return Ok(Some(transfer(escrow, signer, remaining)));
                }
            }
            Action::Purge => {
                if now < t.erase_from {
                    return Err(Error::Pending);
                }
                trial.purge()?;
            }
            _ => {
                let who = match &step {
                    Action::Attend(member) | Action::Complete(member) => {
                        require(signer, &self.policy.auditor.account)?;
                        member
                    }
                    _ => signer,
                };
                let row = trial
                    .invitations
                    .get_mut(who)
                    .filter(|a| a.invited)
                    .ok_or(Error::Unauthorized)?;
                let payment = match step {
                    Action::ReceiveAdvance
                        if row.arm == Arm::Advance
                            && row.paid == 0
                            && !row.available
                            && row.current() =>
                    {
                        t.advance
                    }
                    Action::Decline | Action::Available if row.current() && !row.available => {
                        if row.arm == Arm::Advance && row.paid != t.advance {
                            return Err(Error::Pending);
                        }
                        if matches!(step, Action::Decline) {
                            row.declined = true;
                            trial.substitute(t)?;
                        } else {
                            row.available = true;
                        }
                        return Ok(None);
                    }
                    Action::Attend(_)
                        if trial.sealed && row.current() && row.available && !row.attended =>
                    {
                        row.attended = true;
                        return Ok(None);
                    }
                    Action::Complete(_) if row.current() && row.attended && !row.completed => {
                        row.completed = true;
                        return Ok(None);
                    }
                    Action::Leave(unanswered)
                        if row.current() && row.available && !row.completed =>
                    {
                        row.left = true;
                        row.unanswered = unanswered;
                        trial.substitute(t)?;
                        return Ok(None);
                    }
                    Action::Reimburse if row.attended && !row.reimbursed => {
                        row.reimbursed = true;
                        t.costs
                            .total()?
                            .checked_sub(row.paid)
                            .ok_or(Error::Evidence)?
                    }
                    _ => return Err(Error::Closed),
                };
                row.paid = row.paid.checked_add(payment).ok_or(Error::Overflow)?;
                trial.cash = trial.cash.checked_sub(payment).ok_or(Error::Limit)?;
                if payment != 0 {
                    return Ok(Some(transfer(escrow, signer, payment)));
                }
            }
        }
        Ok(None)
    }
}
