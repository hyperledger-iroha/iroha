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
    /// Endorse the same order for a hearing, never an award.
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
    /// Dated public reasons for every extension.
    pub deferrals: Vec<(u64, [u8; 32])>,
    /// Original refusal or inability to seat a disjoint panel, retained after remedy.
    pub refusal: Option<RefusalV1>,
    /// First-instance public reason.
    pub reason: Option<[u8; 32]>,
    /// Requester's public challenge.
    pub appeal: Option<[u8; 32]>,
    /// The exact remedy endorsed by the panel.
    pub order: Option<[u8; 32]>,
    /// Public material root, in publication order.
    pub record: [u8; 32],
    /// Questions without a corresponding response.
    pub unanswered: u16,
}
