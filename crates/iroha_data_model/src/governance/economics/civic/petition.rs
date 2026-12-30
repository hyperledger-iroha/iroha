//! Public record of a challenge. A hearing never authorizes expenditure.

use super::*;

/// Dated request. The case identifier binds the entire filing, including who
/// may speak and the independent disclosures for the proposed transaction.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::civic::FilingV1")]
pub struct FilingV1 {
    /// Affected applicant, also the proposer.
    pub principal: AccountId,
    /// Person entitled to speak at the hearing.
    pub speaker: AccountId,
    /// Intended borrower.
    pub borrower: AccountId,
    /// Proposed underwriter.
    pub underwriter: AccountId,
    /// Proposed custodian.
    pub custodian: AccountId,
    /// Independent attestor.
    pub attestor: AccountId,
    /// Public evidence digest for the request.
    pub evidence: [u8; 32],
}

impl FilingV1 {
    /// Determine the exact filing this principal or their one approved delegate may submit.
    /// A wallet can check its copy of the review. Core repeats the comparison against
    /// committed standing, then checks the submitter and all other control groups.
    ///
    /// # Errors
    /// Refuses a different principal, a different filing, an expired credential or
    /// an unauthorized submitter.
    pub fn case_for(
        &self,
        signer: &AccountId,
        standing: &AccreditationV1,
        height: u64,
    ) -> Result<[u8; 32], RefusalV1> {
        if self.evidence == [0; 32] || standing.holder.account != self.principal {
            return Err(RefusalV1::Evidence);
        }
        if height > standing.valid_through {
            return Err(RefusalV1::Expired);
        }
        let case = super::super::digest(self)?;
        if signer != &self.principal && standing.delegate.as_ref() != Some(&(signer.clone(), case))
        {
            return Err(RefusalV1::Unauthorized);
        }
        Ok(case)
    }
}

/// An authenticated publication in the review docket.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::civic::MaterialKindV1")]
pub enum MaterialKindV1 {
    /// First proposed disposition.
    #[codec(index = 0)]
    Proposal,
    /// Independently proposed alternative.
    #[codec(index = 1)]
    Competing,
    /// Consequences of taking no action.
    #[codec(index = 2)]
    NoAction,
    /// Public question or objection.
    #[codec(index = 3)]
    Question,
    /// Response to a specific question in the same record.
    #[codec(index = 4)]
    Response([u8; 32]),
    /// Dissenting opinion.
    #[codec(index = 5)]
    Dissent,
    /// Published translation of a specific entry.
    #[codec(index = 6)]
    Translation([u8; 32]),
    /// Independent investigation report signed by the designated attestor.
    #[codec(index = 7)]
    Investigation,
}

/// Public, content-addressed material. Private attachments are excluded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::civic::PublicationV1")]
pub struct PublicationV1 {
    /// Relationship to other items in the docket.
    pub kind: MaterialKindV1,
    /// Content digest, unique in this docket.
    pub content: [u8; 32],
}

/// A review of one missing hearing document after general standing expired.
/// Both officers sign the same terms. Only the named author can publish.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::civic::PublicationReviewV1")]
pub struct PublicationReviewV1 {
    /// Previously accredited author. The original role and conflicts still apply.
    pub author: AccountId,
    /// Digest of the author's exact expired accreditation.
    pub standing: [u8; 32],
    /// Docket commitment before publication, including the case identifier.
    pub record: [u8; 32],
    /// The only item this review can admit.
    pub item: PublicationV1,
    /// Commitment to the independent, document-specific eligibility decision.
    pub evidence: [u8; 32],
    /// Inclusive last height for this publication.
    pub valid_through: u64,
}

/// Permissible administrative steps.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::civic::PetitionStepV1")]
pub enum PetitionStepV1 {
    /// Open a case on one's own behalf or under a reviewed delegation.
    #[codec(index = 0)]
    File(Box<FilingV1>),
    /// Record one verified support per distinct subject.
    #[codec(index = 1)]
    Support,
    /// Extend the decision window once, with a public reason.
    #[codec(index = 2)]
    Defer([u8; 32]),
    /// Schedule a funded hearing at first instance.
    #[codec(index = 3)]
    Hear,
    /// Issue a reviewable, reasoned first-instance refusal.
    #[codec(index = 4)]
    Refuse([u8; 32]),
    /// Request independent review of a refusal or missed deadline.
    #[codec(index = 5)]
    Appeal([u8; 32]),
    /// Endorse [the same hearing order](PetitionStatusV1::hearing_order)
    /// after a party appeal or a missed decision deadline.
    #[codec(index = 6)]
    OrderHearing([u8; 32]),
    /// Add retrievable public material to an open hearing.
    #[codec(index = 7)]
    Publish(PublicationV1),
    /// Confirm availability of the exact publication root.
    #[codec(index = 8)]
    AttestAvailable([u8; 32]),
    /// Close against an unchanged, available docket.
    #[codec(index = 9)]
    Close([u8; 32]),
    /// Principal withdraws an uncommitted case with a public reason.
    #[codec(index = 10)]
    Withdraw([u8; 32]),
    /// After the applicable deadline, anyone can close an inactive proceeding.
    /// An attested hearing settles to its attestor. Other hearings release the reserve.
    #[codec(index = 11)]
    Lapse,
    /// Registrar proposes and auditor confirms one identical publication review.
    /// Neither endorsement publishes the item or renews general standing.
    #[codec(index = 12)]
    ReviewPublication(Box<PublicationReviewV1>),
}

/// A petition step always names the business case.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::civic::PetitionCommandV1")]
pub struct PetitionCommandV1 {
    /// Canonical case identifier from the complete filing.
    pub case: [u8; 32],
    /// Authenticated step.
    pub step: PetitionStepV1,
}

/// A procedural finding is distinct from an executable grant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::civic::PetitionPhaseV1")]
pub enum PetitionPhaseV1 {
    /// Collecting support.
    #[codec(index = 0)]
    Collecting,
    /// Threshold met.
    #[codec(index = 1)]
    DecisionDue,
    /// Initial refusal with a right of appeal.
    #[codec(index = 2)]
    Refused,
    /// Pending a disjoint review.
    #[codec(index = 3)]
    Appealed,
    /// Investigation budget committed.
    #[codec(index = 4)]
    Hearing,
    /// An available record has been committed.
    #[codec(index = 5)]
    Closed,
    /// Withdrawn by the affected principal before a hearing was ordered.
    #[codec(index = 6)]
    Withdrawn,
    /// The proceeding ended without support, appeal, remedy or an attested hearing.
    #[codec(index = 7)]
    Lapsed,
}

/// Public status at one height, including the frozen appeal clocks.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::civic::PetitionStatusV1")]
pub struct PetitionStatusV1 {
    /// Stable case identifier.
    pub case: [u8; 32],
    /// Original filing height.
    pub received: u64,
    /// Reviewed standing at receipt.
    pub eligibility: [u8; 32],
    /// Frozen support requirement.
    pub threshold: u16,
    /// Distinct supporters, including the principal.
    pub support: u16,
    /// Current procedural stage.
    pub phase: PetitionPhaseV1,
    /// Original and extended deadlines can be reconstructed from the reasons and policy.
    pub decision_by: u64,
    /// Earliest block accepting an appeal if the case was refused or left unanswered.
    pub appeal_from: u64,
    /// Last block accepting the appeal.
    pub appeal_until: u64,
    /// Inclusive last height for deciding a timely appeal.
    pub review_by: u64,
    /// Inclusive completion deadline, set exactly once when a hearing is ordered.
    pub hearing_by: Option<u64>,
    /// Dated public reasons for every extension.
    pub deferrals: Vec<(u64, [u8; 32])>,
    /// Original refusal or inability to seat a disjoint panel, retained after remedy.
    pub refusal: Option<RefusalV1>,
    /// First-instance public reason.
    pub reason: Option<[u8; 32]>,
    /// Requester's public challenge.
    pub appeal: Option<[u8; 32]>,
    /// Voluntary withdrawal, distinct from a refusal by the agenda authority.
    pub withdrawal: Option<[u8; 32]>,
    /// The exact remedy endorsed by the panel.
    pub order: Option<[u8; 32]>,
    /// Public material root, in publication order.
    pub record: [u8; 32],
    /// Questions without a corresponding response.
    pub unanswered: u16,
}

impl PetitionStatusV1 {
    /// Last inclusive height before an unresolved case can lapse. A hearing
    /// replaces the review clock, and a party appeal replaces the initial
    /// appeal window. These fields also identify the deadline after lapse.
    #[must_use]
    pub fn last_action_height(&self) -> u64 {
        if let Some(by) = self.hearing_by {
            by
        } else if self.appeal.is_some() {
            self.review_by
        } else if self.support < self.threshold {
            self.decision_by
        } else {
            self.appeal_until
        }
    }

    /// Bind the proposed hearing to the case and the party's appeal. When
    /// the agenda office is silent, use the final decision deadline instead.
    /// An appeal supersedes any partial endorsements of that deadline.
    /// Core checks the panel's standing, window, conflicts and quorum.
    ///
    /// # Errors
    /// Returns a refusal if the canonical commitment cannot be encoded.
    pub fn hearing_order(&self) -> Result<[u8; 32], RefusalV1> {
        match self.appeal {
            Some(appeal) => super::super::digest(&(self.case, appeal)),
            None => super::super::digest(&(self.case, self.decision_by)),
        }
    }
}
