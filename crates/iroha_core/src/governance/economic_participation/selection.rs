//! Counterfactual registrations and sortition snapshots for an approved
//! sponsorship campaign. They are private analytical records and carry no
//! electoral power. Only the existing electorate tables can award live seats.

use iroha_data_model::governance::types::{
    GovernanceAttemptId, ParliamentBody, checked_parliament_candidate_root_v1,
};

use super::*;

/// Campaign facts are taken from the last confirmed review at or before
/// cutoff. A later renewal of general standing never extends this term.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::governance::economic_participation::CampaignStanding")]
pub(super) struct CampaignStanding {
    service_eligible: bool,
    completed_services: u16,
    valid_through: u64,
}

impl From<&AccreditationV1> for CampaignStanding {
    fn from(row: &AccreditationV1) -> Self {
        Self {
            service_eligible: row.service_eligible,
            completed_services: row.completed_services,
            valid_through: row.valid_through,
        }
    }
}

impl CampaignStanding {
    pub(super) fn eligible(self, at: u64) -> bool {
        self.service_eligible && at <= self.valid_through
    }

    fn permits_renewal(self, row: &AccreditationV1) -> bool {
        self.service_eligible == row.service_eligible
            && self.completed_services == row.completed_services
            && self.valid_through <= row.valid_through
    }
}

impl CivicStateV1 {
    fn active_enrollment(&self, key: &AccountId, terms: &ParticipationTermsV1) -> bool {
        (self.backing.applicants.contains_key(key)
            && (self.height <= terms.maturity || self.backing.personal.contains_key(key)))
            || (self.trial.enrolled.contains_key(key) && self.height <= terms.service_end)
    }

    // Confirmation, not proposal or applicant acceptance, is the effective
    // correction. Both rosters must see the same change on the cutoff block.
    pub(super) fn correct_enrollment(&mut self, row: &AccreditationV1) -> Result<()> {
        let Some(terms) = self.policy.experiment else {
            return Ok(());
        };
        let key = &row.holder.account;
        let active = self.active_enrollment(key, &terms);
        for frozen in [
            self.backing.applicants.get_mut(key),
            self.trial.enrolled.get_mut(key),
        ]
        .into_iter()
        .flatten()
        {
            if self.height <= terms.cutoff {
                *frozen = row.into();
            } else if active && !frozen.permits_renewal(row) {
                return Err(Error::Closed);
            }
        }
        Ok(())
    }

    pub(super) fn validate_enrollment(&self, terms: &ParticipationTermsV1) -> Result<()> {
        for roster in [&self.backing.applicants, &self.trial.enrolled] {
            for (key, frozen) in roster {
                let row = self.accreditation.get(key).ok_or(Error::Evidence)?;
                if frozen.valid_through == 0
                    || self.height <= terms.cutoff && *frozen != row.into()
                    || self
                        .trial
                        .enrolled
                        .get(key)
                        .is_some_and(|other| other != frozen)
                    || self.active_enrollment(key, terms) && !frozen.permits_renewal(row)
                {
                    return Err(Error::Evidence);
                }
            }
        }
        Ok(())
    }
}

/// Standing under the selected trial, separate from an election decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::governance::economic_participation::ProposedRegistrationV1")]
pub struct ProposedRegistrationV1 {
    /// One frozen campaign.
    pub campaign: Id,
    /// First backed height. A change of principal source preserves tenure.
    pub since: u64,
    /// One funded principal in this mandate's units.
    pub principal: u64,
    /// True only after atomic substitution of personal funds.
    pub personal: bool,
    /// Earliest possible return, subject to all other live holds.
    pub withdraw_from: u64,
}

/// Eligibility at a specified height using the same canonical candidate
/// commitment as native anonymous sortition. Never a live sortition request.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::governance::economic_participation::ProposedElectorateV1")]
pub struct ProposedElectorateV1 {
    /// Frozen campaign, thresholds and eligibility rules.
    pub terms: ParticipationTermsV1,
    /// Commitment to the verified allocation.
    pub draw: Id,
    /// Committed snapshot height.
    pub height: u64,
    /// Attempt used for this comparison.
    pub attempt: GovernanceAttemptId,
    /// Body used for this comparison.
    pub body: ParliamentBody,
    /// Strictly increasing account identities.
    pub candidates: Vec<AccountId>,
    /// Native Parliament candidate root over exactly the above list.
    pub candidate_root: Id,
}

impl CivicStateV1 {
    /// Return current backing, including a personal substitution, even when
    /// tenure or service history would preclude an election.
    #[must_use]
    pub fn proposed_registration(
        &self,
        member: &AccountId,
        height: u64,
    ) -> Option<ProposedRegistrationV1> {
        let t = self.policy.experiment?;
        if height < self.height || height < t.slot || !self.backed(member) {
            return None;
        }
        let (personal, principal, withdraw_from) = match self.backing.personal.get(member) {
            Some(amount) => (true, *amount, t.maturity.checked_add(t.withdrawal_delay)?),
            None if height < t.maturity => (false, t.registration_floor, t.maturity),
            None => return None,
        };
        if principal < t.registration_floor {
            return None;
        }
        Some(ProposedRegistrationV1 {
            campaign: t.campaign,
            since: t.slot,
            personal,
            principal,
            withdraw_from,
        })
    }

    /// Apply the independent election floor, uninterrupted tenure and reviewed
    /// service requirement to one backed experimental registration.
    #[must_use]
    pub fn eligible_for_service(&self, member: &AccountId, height: u64) -> bool {
        let Some(t) = self.policy.experiment else {
            return false;
        };
        self.proposed_registration(member, height)
            .is_some_and(|entry| {
                entry.principal >= t.election_floor
                    && height
                        .checked_sub(entry.since)
                        .is_some_and(|age| age >= t.tenure)
            })
            && self
                .backing
                .applicants
                .get(member)
                .is_some_and(|a| a.eligible(height) && a.completed_services >= t.required_services)
    }

    /// Build a private comparison snapshot. There are no caller-supplied
    /// electors, exclusions, threshold overrides or funding assumptions.
    ///
    /// # Errors
    /// Refuses missing campaign authority, unavailable allocation, retrospective
    /// queries against current state, inconsistent registrations or root failures.
    pub fn proposed_electorate(
        &self,
        attempt: GovernanceAttemptId,
        body: ParliamentBody,
        height: u64,
    ) -> Result<ProposedElectorateV1> {
        if height < self.height {
            return Err(Error::Stale);
        }
        let terms = self.policy.experiment.ok_or(Error::Closed)?;
        let draw = self.backing.draw.ok_or(Error::Pending)?;
        self.validate()?;
        let candidates: Vec<_> = self
            .backing
            .selected
            .iter()
            .filter(|who| self.eligible_for_service(who, height))
            .cloned()
            .collect();
        let candidate_root = checked_parliament_candidate_root_v1(attempt, body, &candidates)
            .map_err(|_| Error::Evidence)?;
        Ok(ProposedElectorateV1 {
            terms,
            draw,
            height,
            attempt,
            body,
            candidates,
            candidate_root,
        })
    }
}
