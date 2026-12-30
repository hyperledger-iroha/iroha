//! Civic access and paid service under a governed economic mandate.
//!
//! Heights are inclusive unless the field names an exclusive cutoff. All money
//! uses the mandate's minor units. Only public document commitments and opaque
//! review references travel here. Individual explanations, ballots, personnel
//! files and the evidence behind the eligibility review stay outside this record.

use crate::account::AccountId;
use norito::codec::{Decode, Encode};

use super::RefusalV1;

mod petition;
mod service;
pub use petition::*;
pub use service::*;

/// Maximum petition, sponsor or participation command after Norito framing.
pub const MAX_CIVIC_COMMAND_BYTES: usize = 16 * 1024;
/// Maximum distinct independently accredited applicants per mandate.
pub const MAX_CIVIC_ACCOUNTS: usize = 512;
/// Maximum public cases per mandate.
pub const MAX_PETITIONS: usize = 128;
/// Maximum number of public documents per case.
pub const MAX_MATERIALS: usize = 64;

/// An independently disclosed control group. Several accounts may share one.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::civic::OfficerV1")]
pub struct OfficerV1 {
    /// Signing authority.
    pub account: AccountId,
    /// Nonzero controlling-party commitment.
    pub group: [u8; 32],
}

/// Reviewed public standing, independent of account balance or citizenship.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::civic::AccreditationV1")]
pub struct AccreditationV1 {
    /// Affected applicant or service provider and its control disclosure.
    pub holder: OfficerV1,
    /// Unique pseudonymous subject under this mandate's reviewed process.
    pub subject: [u8; 32],
    /// Reference to an eligibility decision, including any correction.
    pub evidence: [u8; 32],
    /// Whether the decision reviewed this applicant for civic service.
    pub service_eligible: bool,
    /// Prior completed services verified independently of the ballot system.
    pub completed_services: u16,
    /// Sole delegated submitter and the exact reviewed filing digest.
    pub delegate: Option<(AccountId, [u8; 32])>,
    /// Last height for new reliance. Prior obligations survive.
    pub valid_through: u64,
}

/// The rules and roles frozen before any civic case is admitted.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::civic::CivicPolicyV1")]
pub struct CivicPolicyV1 {
    /// Restricted account in the parent mandate's denomination.
    pub escrow: AccountId,
    /// Eligibility intake.
    pub registrar: OfficerV1,
    /// Confirms independent review and publication availability.
    pub auditor: OfficerV1,
    /// First-instance hearing authority.
    pub agenda: OfficerV1,
    /// Disjoint panel in canonical account order.
    pub reviewers: Vec<OfficerV1>,
    /// Minimum disjoint endorsements compelling a hearing.
    pub review_quorum: u16,
    /// Supporters required, counting the filer once.
    pub threshold: u16,
    /// Minimum blocks between filings from either principal or sponsor.
    pub filing_interval: u64,
    /// Last day for new filings, expressed as an inclusive block height.
    pub filing_end: u64,
    /// Decision window from receipt and length of each allowed deferral.
    pub decision_blocks: u64,
    /// Maximum documented deferrals, frozen on filing.
    pub max_deferrals: u16,
    /// Window for an appeal after a refusal or a missed decision.
    pub appeal_blocks: u64,
    /// Additional blocks for panel review after the appeal window, and for
    /// publication and attestation after a hearing is ordered.
    pub completion_blocks: u64,
    /// Ring-fenced investigation budget required for a hearing.
    pub investigation_cost: u64,
    /// Separate owner of unspent investigation cash.
    pub investigation_treasury: OfficerV1,
    /// Commitment to standing, corrections, recusal, evidence and withdrawal rules.
    pub procedure: [u8; 32],
    /// Optional independently authorized sponsorship and invitation experiment.
    pub experiment: Option<ParticipationTermsV1>,
}

impl CivicPolicyV1 {
    /// Check bounds, independent officeholders, and accounting and calendar limits.
    ///
    /// # Errors
    /// Refuses inert policy, ambiguous roles, invalid clocks or arithmetic overflow.
    pub fn validate(&self) -> Result<(), RefusalV1> {
        if self.procedure == [0; 32]
            || self.threshold == 0
            || usize::from(self.threshold) > MAX_CIVIC_ACCOUNTS
            || self.filing_interval == 0
            || self.filing_end == 0
            || self.decision_blocks == 0
            || self.appeal_blocks == 0
            || self.completion_blocks == 0
            || self.investigation_cost == 0
            || self.max_deferrals > 8
            || self.review_quorum < 2
            || usize::from(self.review_quorum) > self.reviewers.len()
            || self.reviewers.len() > 32
            || !self
                .reviewers
                .windows(2)
                .all(|w| w[0].account < w[1].account)
        {
            return Err(RefusalV1::InvalidTerms);
        }
        let mut accounts = std::collections::BTreeSet::from([&self.escrow]);
        let mut groups = std::collections::BTreeSet::new();
        for officer in [
            &self.registrar,
            &self.auditor,
            &self.agenda,
            &self.investigation_treasury,
        ]
        .into_iter()
        .chain(&self.reviewers)
        {
            if officer.account.class() == crate::account::AccountClass::Protocol
                || officer.group == [0; 32]
                || !accounts.insert(&officer.account)
                || !groups.insert(officer.group)
            {
                return Err(RefusalV1::Conflict);
            }
        }
        self.decision_blocks
            .checked_mul(1 + u64::from(self.max_deferrals))
            .and_then(|end| end.checked_add(self.appeal_blocks))
            .and_then(|end| end.checked_add(self.filing_end))
            .and_then(|end| end.checked_add(self.completion_blocks))
            .and_then(|end| end.checked_add(self.completion_blocks))
            // A permissionless close must be possible after the final inclusive height.
            .and_then(|end| end.checked_add(1))
            .ok_or(RefusalV1::Overflow)?;
        if let Some(terms) = &self.experiment {
            terms.validate()?;
        }
        Ok(())
    }
}

/// One signed request. No variant grants economic power, names a beneficiary
/// of pooled sponsorship, alters a sealed jury or supplies a random seed.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::civic::CivicActionV1")]
pub enum CivicActionV1 {
    /// Record independently reviewable standing or a corrected decision.
    #[codec(index = 0)]
    Accredit(AccreditationV1),
    /// Auditor countersigns the exact proposed disclosure.
    #[codec(index = 1)]
    Confirm(AccreditationV1),
    /// Credit restricted investigation funds, separate from service pay.
    #[codec(index = 2)]
    FundInvestigations(u64),
    /// Apply an intake, hearing or remedy step.
    #[codec(index = 3)]
    Petition(PetitionCommandV1),
    /// Back the anonymous pool for its entire frozen term.
    #[codec(index = 4)]
    Subscribe(u64),
    /// Submit one's own reviewed candidacy before the draw.
    #[codec(index = 5)]
    ApplyForBacking,
    /// Replace expiring pooled collateral with one's own funds.
    #[codec(index = 6)]
    SubstitutePersonalBond,
    /// Anyone can return a matured, unencumbered subscription to its recorded owner.
    #[codec(index = 7)]
    ReturnSubscription(AccountId),
    /// Anyone can release a replacement bond to its owner after the delay and all holds.
    #[codec(index = 8)]
    ReleasePersonalBond(AccountId),
    /// Enroll in, pay for, or service an invitation experiment.
    #[codec(index = 9)]
    Service(ServiceActionV1),
    /// Record a due verified pulse without asking a participant to act.
    #[codec(index = 10)]
    RecordDraw,
    /// Withdraw a pending unconfirmed review for correction.
    #[codec(index = 11)]
    CancelReview(AccountId),
    /// Anyone can return unused funds to the treasury once all proceedings end.
    #[codec(index = 12)]
    ReturnInvestigationFunds,
    /// Opt into the exact reviewed standing and its account retention rule.
    /// A registrar's nomination alone cannot impose an obligation.
    #[codec(index = 13)]
    Accept(AccreditationV1),
}

impl CivicActionV1 {
    /// Decode only a bounded, canonical Norito frame with no trailing data.
    ///
    /// # Errors
    /// Rejects oversized, malformed and noncanonical requests.
    pub fn from_frame(bytes: &[u8]) -> Result<Self, RefusalV1> {
        if bytes.len() > MAX_CIVIC_COMMAND_BYTES {
            return Err(RefusalV1::Limit);
        }
        super::read_frame(bytes)
    }
}

/// Existing funds moved by the host in the same transaction as a state update.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::civic::CivicTransferV1")]
pub struct CivicTransferV1 {
    /// Either the signer or the mandate's restricted civic escrow.
    pub from: AccountId,
    /// Registered beneficiary or the civic escrow.
    pub to: AccountId,
    /// Positive amount in the mandate denomination.
    pub amount: u64,
}

/// Receipt of a civic operation, with no executable parliamentary authority.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::civic::CivicReceiptV1")]
pub struct CivicReceiptV1 {
    /// Block height supplied by the runtime.
    pub height: u64,
    /// Present only for a petition or remedy.
    pub petition: Option<PetitionStatusV1>,
    /// The exact cash effect, if any.
    pub transfer: Option<CivicTransferV1>,
}

#[cfg(test)]
mod tests;
