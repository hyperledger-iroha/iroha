//! Rules for the precommitted, privately administered civic participation trial.

use super::*;

/// An approved expense schedule, in minor units per participant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::civic::ServiceCostsV1")]
pub struct ServiceCostsV1 {
    /// Time and lost wages.
    pub time: u64,
    /// Cover for relief workers.
    pub relief: u64,
    /// Accessibility arrangements.
    pub access: u64,
    /// Travel.
    pub travel: u64,
    /// Interpretation and translation.
    pub translation: u64,
}

impl ServiceCostsV1 {
    /// Maximum required prefunding per service, including accessibility and cover.
    ///
    /// # Errors
    /// Refuses an unrepresentable total.
    pub fn total(self) -> Result<u64, RefusalV1> {
        [
            self.time,
            self.relief,
            self.access,
            self.travel,
            self.translation,
        ]
        .into_iter()
        .try_fold(0u64, |a, b| a.checked_add(b).ok_or(RefusalV1::Overflow))
    }
}

/// The frozen invitation and substitution rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::civic::PanelRuleV1")]
pub enum PanelRuleV1 {
    /// No substitutions after sealing and no transfer of credentials.
    #[codec(index = 0)]
    Binding,
    /// Continuity by pre-ranked advisory substitutes is expressly permitted.
    #[codec(index = 1)]
    AdvisoryWithReplacement,
}

/// One independently governed campaign. Expiry never causes automatic renewal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::civic::ParticipationTermsV1")]
pub struct ParticipationTermsV1 {
    /// Distinct precommitted campaign identifier.
    pub campaign: [u8; 32],
    /// Last block for enrollment, pledges and verified corrections.
    pub cutoff: u64,
    /// Exact future native pulse height.
    pub slot: u64,
    /// First height when pooled backing has expired.
    pub maturity: u64,
    /// Period for which substituted personal backing stays committed.
    pub withdrawal_delay: u64,
    /// Escrowed principal per selected applicant.
    pub registration_floor: u64,
    /// Independent floor at an election snapshot.
    pub election_floor: u64,
    /// Minimum continuous tenure before fresh qualification.
    pub tenure: u64,
    /// Independently verified service requirement.
    pub required_services: u16,
    /// Commitment to uniform pool ownership, loss sharing and appeals.
    pub backing_terms: [u8; 32],
    /// Number of original invitations, before responses.
    pub invitations: u16,
    /// Maximum number of invitation alternates.
    pub alternates: u16,
    /// Minimum size for publication of each treatment group.
    pub cohort_floor: u16,
    /// Maximum prepaid obligation per invitation and substitute.
    pub costs: ServiceCostsV1,
    /// Initial payment in the randomized advance arm.
    pub advance: u64,
    /// First height at which a hearing may seal; subsequent postponement
    /// cannot change the ranking.
    pub seal_from: u64,
    /// End of the experiment and last service claim date.
    pub service_end: u64,
    /// First height at which only aggregate outcomes may remain.
    pub erase_from: u64,
    /// Role and substitution rule, fixed before invitations.
    pub panel: PanelRuleV1,
}

impl ParticipationTermsV1 {
    /// Verify the calendar, budget, privacy and selection commitments.
    ///
    /// # Errors
    /// Refuses incoherent, underfundable or unbounded terms.
    pub fn validate(&self) -> Result<(), RefusalV1> {
        let count = usize::from(self.invitations) + usize::from(self.alternates);
        let cost = self.costs.total()?;
        if self.campaign == [0; 32]
            || self.backing_terms == [0; 32]
            || self.cutoff == 0
            || self.slot <= self.cutoff
            || self.maturity <= self.slot
            || self.withdrawal_delay == 0
            || self.registration_floor == 0
            || self.election_floor == 0
            || self.cohort_floor < 2
            || self.invitations / 2 < self.cohort_floor
            || count > MAX_CIVIC_ACCOUNTS
            || self.advance == 0
            || self.advance > cost
            || self.seal_from <= self.slot
            || self.service_end <= self.seal_from
            || self.erase_from <= self.service_end
        {
            return Err(RefusalV1::InvalidTerms);
        }
        self.maturity
            .checked_add(self.withdrawal_delay)
            .ok_or(RefusalV1::Overflow)?;
        self.slot
            .checked_add(self.tenure)
            .ok_or(RefusalV1::Overflow)?;
        self.prefunding()?;
        Ok(())
    }

    /// Total cost ceiling, reserving every alternate before inviting anyone.
    ///
    /// # Errors
    /// Refuses arithmetic overflow.
    pub fn prefunding(&self) -> Result<u64, RefusalV1> {
        self.costs
            .total()?
            .checked_mul(u64::from(self.invitations) + u64::from(self.alternates))
            .ok_or(RefusalV1::Overflow)
    }
}

/// Service-accounting steps. No choice, ballot reference, credential,
/// identifying claim details or private reason can be submitted.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::civic::ServiceActionV1")]
pub enum ServiceActionV1 {
    /// Prepay the full schedule before enrollment closes.
    #[codec(index = 0)]
    Fund,
    /// Volunteer for assignment before the arrangement and availability are known.
    #[codec(index = 1)]
    Enroll,
    /// Pay the assigned advance before recording availability.
    #[codec(index = 2)]
    ReceiveAdvance,
    /// Declare availability.
    #[codec(index = 3)]
    Available,
    /// Decline an invitation, without recording a personal reason.
    #[codec(index = 4)]
    Decline,
    /// Seal the service roster once, under its frozen rule.
    #[codec(index = 5)]
    Seal,
    /// Auditor confirms attendance independently of a ballot.
    #[codec(index = 6)]
    Attend(AccountId),
    /// Depart, recording only whether a public question remains unanswered.
    #[codec(index = 7)]
    Leave(bool),
    /// Auditor confirms service, regardless of any vote.
    #[codec(index = 8)]
    Complete(AccountId),
    /// Collect earned pay once, net of any advance.
    #[codec(index = 9)]
    Reimburse,
    /// Reconcile unused service funding to its original source after claim close.
    #[codec(index = 10)]
    Refund,
    /// Delete individual service rows after claim close and keep aggregates.
    #[codec(index = 11)]
    Purge,
}

/// Counts within one invitation cohort. Substitutes have their own denominator.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::civic::CohortV1")]
pub struct CohortV1 {
    /// All invitations, including nonrespondents.
    pub invited: u16,
    /// Positive availability declarations.
    pub available: u16,
    /// Explicit refusals.
    pub declined: u16,
    /// Attended.
    pub attended: u16,
    /// Departed after accepting.
    pub departed: u16,
    /// Completed service.
    pub completed: u16,
    /// Recorded outstanding questions on departure.
    pub unanswered: u16,
    /// Advances received plus earned reimbursements paid or irrevocably
    /// reserved for their beneficiaries, in minor units. Collection of a
    /// reserve does not increase this total a second time.
    pub paid: u64,
}

impl CohortV1 {
    /// Check the service outcomes that can coexist for these invitees.
    /// Departures may be recorded before or after attendance.
    #[must_use]
    pub fn consistent(&self) -> bool {
        usize::from(self.invited) <= MAX_CIVIC_ACCOUNTS
            && u32::from(self.available) + u32::from(self.declined) <= u32::from(self.invited)
            && self.attended <= self.available
            && self.completed <= self.attended
            && self.unanswered <= self.departed
            && u32::from(self.completed) + u32::from(self.departed) <= u32::from(self.available)
    }
}

/// Privacy-filtered results for one trial.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::civic::ParticipationReportV1")]
pub struct ParticipationReportV1 {
    /// Original invitations assigned an advance.
    pub prepaid: CohortV1,
    /// Original invitations under ordinary reimbursement terms.
    pub ordinary: CohortV1,
    /// Substitutions before seal.
    pub before_seal: u16,
    /// Substitutions after an advisory seal.
    pub after_seal: u16,
    /// Invited substitutes only. Absent when fewer than the approved cohort
    /// floor received invitations, even if the standby list was larger.
    pub alternates: Option<CohortV1>,
}
