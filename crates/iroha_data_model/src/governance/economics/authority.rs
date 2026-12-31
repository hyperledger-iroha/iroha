//! Parliament's closed economic proposal vocabulary. A motion fixes the published text,
//! conflicts and evidence before the first draw. A later assembly references an actual
//! enactment receipt while keeping that motion byte-for-byte identical.

use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};

use super::{MandateV1, RefusalV1};
use crate::{
    DeriveJsonDeserialize, DeriveJsonSerialize,
    account::AccountId,
    governance::types::{FIRST_RELEASE_MAX_EXACT_JSON_U64, GovernanceAttemptId, ParliamentBody},
    runtime::lifecycle::ChangeSetId,
};

/// Change to one facility's authority. No action disburses a loan.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::governance::economics::authority::EconomicActionV1")]
#[norito(tag = "kind", content = "detail", deny_unknown_fields)]
pub enum EconomicActionV1 {
    /// Add a power on an empty head.
    #[codec(index = 0)]
    Grant,
    /// Replace the prospective terms. Outstanding business retains the terms it accepted.
    #[codec(index = 1)]
    Amend,
    /// Stop new business while retaining the completion path.
    #[codec(index = 2)]
    Suspend,
    /// Lift a suspension without increasing the remaining budget or duration.
    #[codec(index = 3)]
    Resume,
    /// Extinguish a power independently of any choice of successor.
    #[codec(index = 4)]
    Terminate,
    /// Grant a named recipient the separately extinguished power.
    #[codec(index = 5)]
    Transfer,
}

impl EconomicActionV1 {
    /// A grant must leave time to enroll in the fixed campaign. Check the
    /// inclusive deadline both before inviting citizens and on activation.
    /// Later revisions must still be able to service the original experiment.
    ///
    /// # Errors
    /// Returns a decoding refusal or an expired enrollment window.
    pub fn check_enrollment(self, mandate: &MandateV1, height: u64) -> Result<(), RefusalV1> {
        if self == EconomicActionV1::Grant
            && let Some(bytes) = &mandate.civic_policy
            && let Some(terms) = super::read_frame::<super::civic::CivicPolicyV1>(bytes)?.experiment
            && height > terms.cutoff
        {
            return Err(RefusalV1::Expired);
        }
        Ok(())
    }

    /// Whether the motion must traverse two disjoint assemblies and binding citizen assent.
    #[must_use]
    pub const fn constitutional(self) -> bool {
        matches!(
            self,
            Self::Grant | Self::Amend | Self::Terminate | Self::Transfer
        )
    }
}

/// The prior assembly identifiers are links to committed anonymous Parliament attempts,
/// never caller-supplied vote totals or an advisory referendum.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::governance::economics::authority::EconomicStageV1")]
#[norito(tag = "kind", content = "detail", deny_unknown_fields)]
pub enum EconomicStageV1 {
    /// Suspension or resumption under the existing terms.
    #[codec(index = 0)]
    Ordinary,
    /// Initial constitutional approval. No facility effect.
    #[codec(index = 1)]
    FirstAssembly,
    /// Fresh draw after the first assembly's receipt and the published interval.
    #[codec(index = 2)]
    SecondAssembly(GovernanceAttemptId),
    /// Separate anonymous vote of every citizen on the roll the first assembly fixed. Its
    /// quorum counts the whole roll.
    #[codec(index = 3)]
    CitizenAssent(GovernanceAttemptId),
}

impl EconomicStageV1 {
    /// Only these stages can install authority after all other gates succeed.
    #[must_use]
    pub const fn final_stage(self) -> bool {
        matches!(self, Self::Ordinary | Self::CitizenAssent(_))
    }
}

/// Public evidence owed by different bodies. Each digest commits a separate public record
/// including its dissent. Neither protected case files nor ballots appear in these records.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::governance::economics::authority::EconomicFindingsV1")]
#[norito(deny_unknown_fields)]
pub struct EconomicFindingsV1 {
    /// Admissibility, publication and eligibility.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub rules: [u8; 32],
    /// Competing proposals and the option of no change.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub agenda: [u8; 32],
    /// Interests, beneficiaries and excluded controllers.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub interests: [u8; 32],
    /// Independent review, alternatives and unanswered questions.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub review: [u8; 32],
    /// Domestic, foreign and common authority boundaries.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub coordination: [u8; 32],
    /// MPC coverage, exposure and loss analysis.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub coverage_and_loss: [u8; 32],
    /// FMA custody, finality and market impact analysis.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub custody_and_markets: [u8; 32],
    /// Oversight conflict checks, appeals and remedies.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub conflicts_and_appeals: [u8; 32],
}

/// The economic pipeline's public bodies, in deliberation order.
pub const ECONOMIC_REVIEW_BODIES_V1: [ParliamentBody; 8] = [
    ParliamentBody::RulesCommittee,
    ParliamentBody::AgendaCouncil,
    ParliamentBody::InterestPanel,
    ParliamentBody::ReviewPanel,
    ParliamentBody::CoordinationCouncil,
    ParliamentBody::MpcCommittee,
    ParliamentBody::FmaCommittee,
    ParliamentBody::OversightCommittee,
];

impl EconomicFindingsV1 {
    /// The record a public body must endorse for this motion.
    #[must_use]
    pub fn required(&self, body: ParliamentBody) -> Option<[u8; 32]> {
        use ParliamentBody as B;
        match body {
            B::RulesCommittee => Some(self.rules),
            B::AgendaCouncil => Some(self.agenda),
            B::InterestPanel => Some(self.interests),
            B::ReviewPanel => Some(self.review),
            B::CoordinationCouncil => Some(self.coordination),
            B::MpcCommittee => Some(self.coverage_and_loss),
            B::FmaCommittee => Some(self.custody_and_markets),
            B::OversightCommittee => Some(self.conflicts_and_appeals),
            _ => None,
        }
    }
}

/// Additional evidence and clocks fixed for all three constitutional votes. V1 uses
/// the canonical anonymous decision rule on each ballot, including its fixed quorum.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::governance::economics::authority::ConstitutionalTermsV1")]
#[norito(deny_unknown_fields)]
pub struct ConstitutionalTermsV1 {
    /// Published disposition of all affected powers and obligations.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub disposition: [u8; 32],
    /// Paid investigation of the strongest competing proposal.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub funded_alternative: [u8; 32],
    /// Resolution of the objections to affected rights.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub challenges: [u8; 32],
    /// Reviewed electorate, abstention, privacy, notice and correction procedure.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub electorate_review: [u8; 32],
    /// Starts at zero. The same proposer may bring the same text again as the next round,
    /// [`MOTION_WINDOW_MS_V1`](super::roll::MOTION_WINDOW_MS_V1) after the round before last
    /// opened one of its three votes. Core takes the voter roll itself, so no motion names one.
    pub round: u32,
    /// Minimum elapsed time after receipt before opening the next assembly attempt.
    pub interval_ms: u64,
    /// Minimum elapsed time from the second receipt before the binding assent attempt.
    pub notice_ms: u64,
}

/// One immutable motion shared across the assemblies and the citizen vote.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::governance::economics::authority::EconomicMotionV1")]
#[norito(deny_unknown_fields)]
pub struct EconomicMotionV1 {
    /// Signed proposer and explicitly recused participant, fixed across the three attempts.
    pub proposer: AccountId,
    /// Exact network lineage.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub root: [u8; 32],
    /// All versions and motions of the same facility contend on one subject.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub facility: [u8; 32],
    /// Change of power, independent of spending.
    pub action: EconomicActionV1,
    /// Canonical Norito frame of the prospective mandate, including its quantitative annex.
    pub mandate: Vec<u8>,
    /// Proposer, current officers and incoming officers in strict account order.
    pub recusals: Vec<AccountId>,
    /// Public bodies' separate, role-specific evidence commitments.
    pub findings: EconomicFindingsV1,
    /// Mandatory exactly for constitutional actions.
    #[norito(required)]
    pub constitution: Option<ConstitutionalTermsV1>,
    /// Technical prerequisite, which must be active separately at the final effect.
    #[norito(required)]
    pub required_upgrade: Option<ChangeSetId>,
}

impl EconomicMotionV1 {
    /// The identity of this exact text, round included. A nominee accepts this value, and
    /// one acceptance covers all three votes on it.
    ///
    /// # Errors
    /// Returns the original Norito refusal to the caller for local deferral.
    pub fn digest(&self) -> Result<[u8; 32], norito::core::DecodeAttemptError> {
        crate::governance::checked_fingerprint(b"iroha.governance.economics.motion.v1", self)
    }
}

/// The typed economic variant of a parliamentary proposal.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::governance::economics::authority::EconomicProposalV1")]
#[norito(deny_unknown_fields)]
pub struct EconomicProposalV1 {
    /// Text approved without a material change by every required vote.
    pub motion: EconomicMotionV1,
    /// Stage and its exact predecessor, separate from ordinary narrow-result confirmation.
    pub stage: EconomicStageV1,
}

impl EconomicProposalV1 {
    /// Maximum embedded mandate frame size (bytes).
    pub const MAX_MANDATE_BYTES: usize = super::MAX_OPERATION_BYTES;
    /// Maximum number of accounts in the published recusal list.
    pub const MAX_RECUSALS: usize = 256;

    /// Derive the exclusion list for the exact proposed roles, including unaccepted nominees.
    /// The incumbent roles are included even when a transfer changes them.
    ///
    /// # Errors
    /// Fails for a missing or wrong predecessor or an invalid civic policy.
    pub fn required_recusals(
        proposer: &AccountId,
        terms: &MandateV1,
        prior: Option<&MandateV1>,
    ) -> Result<Vec<AccountId>, RefusalV1> {
        if prior.map(MandateV1::id).transpose()? != terms.predecessor {
            return Err(RefusalV1::Stale);
        }
        let mut accounts = std::collections::BTreeSet::from([proposer.clone()]);
        for mandate in std::iter::once(terms).chain(prior) {
            accounts.extend(offices(mandate)?.into_iter().map(|(_, account)| account));
        }
        if accounts.len() > Self::MAX_RECUSALS {
            return Err(RefusalV1::Capacity);
        }
        Ok(accounts.into_iter().collect())
    }

    /// Everyone who must sign an acceptance of the motion before it can be opened: each
    /// person it names for an office they do not hold under the mandate `in_force`. Naming
    /// someone excludes them from the voters, so nobody may be named against their will. An
    /// incumbent who keeps the same office accepted it before. Asking again would let an
    /// officer veto the motion that limits or ends their power. The proposer signs the
    /// motion itself.
    ///
    /// # Errors
    /// Fails for an invalid civic policy.
    pub fn required_acceptances(
        proposer: &AccountId,
        terms: &MandateV1,
        in_force: Option<&MandateV1>,
    ) -> Result<Vec<AccountId>, RefusalV1> {
        let held = in_force.map(offices).transpose()?.unwrap_or_default();
        let named: std::collections::BTreeSet<_> = offices(terms)?
            .into_iter()
            .filter(|office| !held.contains(office))
            .map(|(_, account)| account)
            .filter(|account| account != proposer)
            .collect();
        Ok(named.into_iter().collect())
    }

    /// Validate static bounds, proposal shape and the distinct record for each body.
    #[must_use]
    pub fn invariant_error(&self) -> Option<&'static str> {
        let m = &self.motion;
        if m.root == [0; 32]
            || m.facility == [0; 32]
            || m.mandate.is_empty()
            || m.mandate.len() > Self::MAX_MANDATE_BYTES
            || m.recusals.len() > Self::MAX_RECUSALS
            || m.recusals.windows(2).any(|p| p[0] >= p[1])
            || m.recusals.binary_search(&m.proposer).is_err()
            || m.proposer.class() == crate::account::AccountClass::Protocol
            || m.required_upgrade.is_some_and(|id| id.0 == [0; 32])
        {
            return Some("invalid economic mandate identity, frame or recusals");
        }
        let mut records = std::collections::BTreeSet::new();
        for body in ECONOMIC_REVIEW_BODIES_V1 {
            if !m
                .findings
                .required(body)
                .is_some_and(|root| root != [0; 32] && records.insert(root))
            {
                return Some("missing or repeated economic finding");
            }
        }
        if m.action.constitutional() != m.constitution.is_some()
            || m.action.constitutional() == matches!(self.stage, EconomicStageV1::Ordinary)
            || matches!(self.stage, EconomicStageV1::SecondAssembly(id) | EconomicStageV1::CitizenAssent(id)
                if id.as_bytes() == &[0;32])
        {
            return Some("wrong economic vote stage");
        }
        if let Some(c) = &m.constitution
            && ([
                c.disposition,
                c.funded_alternative,
                c.challenges,
                c.electorate_review,
            ]
            .into_iter()
            .any(|root| root == [0; 32] || !records.insert(root))
                || [c.interval_ms, c.notice_ms]
                    .into_iter()
                    .any(|n| n == 0 || n > FIRST_RELEASE_MAX_EXACT_JSON_U64))
        {
            return Some("missing constitutional evidence or invalid interval");
        }
        None
    }

    /// Decode the one canonical mandate and require its subject, generation and disclosed roles.
    ///
    /// # Errors
    /// Returns the original Norito refusal on codec failure, or a noncanonical refusal for
    /// malformed terms. Core preserves local refusals separately from permanent verdicts.
    pub fn checked_mandate(&self) -> Result<MandateV1, norito::core::DecodeAttemptError> {
        norito::core::classify_decode_attempt(|| {
            let m = &self.motion;
            if self.invariant_error().is_some() {
                return Err(norito::Error::NonCanonicalEncoding);
            }
            let terms: MandateV1 = norito::decode_canonical(&m.mandate)?;
            if norito::encode_canonical(&terms)? != m.mandate
                || terms.validate().is_err()
                || terms.root != m.root
                || terms.facility != m.facility
                || terms.predecessor.is_none() != (m.action == EconomicActionV1::Grant)
                || terms
                    .roles()
                    .into_iter()
                    .any(|a| m.recusals.binary_search(a).is_err())
            {
                return Err(norito::Error::NonCanonicalEncoding);
            }
            Ok(terms)
        })
    }
}

/// Every office a mandate and its civic policy name, with the person named for it. All
/// reviewers hold the same office.
/// Every office a mandate fills, with its holder.
///
/// # Errors
/// Fails for an invalid civic policy.
pub fn offices(
    mandate: &MandateV1,
) -> Result<std::collections::BTreeSet<(Office, AccountId)>, RefusalV1> {
    let mut named: std::collections::BTreeSet<_> = [
        Office::Manager,
        Office::Custodian,
        Office::Auditor,
        Office::Appeal,
        Office::Publisher,
    ]
    .into_iter()
    .zip(mandate.roles().into_iter().cloned())
    .collect();
    if let Some(bytes) = &mandate.civic_policy {
        let policy: super::civic::CivicPolicyV1 = super::read_frame(bytes)?;
        policy.validate()?;
        named.extend([
            (Office::Registrar, policy.registrar.account),
            (Office::CivicAuditor, policy.auditor.account),
            (Office::Agenda, policy.agenda.account),
            (
                Office::InvestigationTreasury,
                policy.investigation_treasury.account,
            ),
        ]);
        named.extend(
            policy
                .reviewers
                .into_iter()
                .map(|officer| (Office::Reviewer, officer.account)),
        );
    }
    Ok(named)
}

/// An office that excludes its holder from the voters.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Office {
    /// Runs the facility.
    Manager,
    /// Holds its money.
    Custodian,
    /// Audits it.
    Auditor,
    /// Hears appeals.
    Appeal,
    /// Publishes its records.
    Publisher,
    /// Keeps the register of participants.
    Registrar,
    /// Audits petitions and services.
    CivicAuditor,
    /// Sets the agenda of petitions.
    Agenda,
    /// Pays for investigations.
    InvestigationTreasury,
    /// Reviews petitions.
    Reviewer,
}

/// Result retained by the governed facility together with the enacted mandate.
/// A serialized copy carries no execution authority. Core only consumes a G3-certified action.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::authority::AuthorizationV1")]
pub struct AuthorizationV1 {
    /// Exact network lineage.
    pub root: [u8; 32],
    /// Facility identity.
    pub facility: [u8; 32],
    /// New revision.
    pub sequence: u64,
    /// Canonical mandate identity.
    pub mandate: [u8; 32],
    /// Last authorized mandate, including a suspended or terminated one.
    pub predecessor: Option<[u8; 32]>,
    /// Enacted change of power.
    pub action: EconomicActionV1,
    /// World key of the final parliamentary decision, distinct from its earlier assemblies.
    pub attempt: GovernanceAttemptId,
    /// Executing anonymous certificate identifier.
    pub certificate: [u8; 32],
    /// Height of G3 execution.
    pub activated_at: u64,
}

impl AuthorizationV1 {
    /// Check that the receipt binds this exact mandate and a nonempty certificate.
    /// This does not authenticate a certificate or permit any action.
    ///
    /// # Errors
    /// Returns a typed refusal for an inconsistent receipt.
    pub fn validate(&self, mandate: &MandateV1) -> Result<(), RefusalV1> {
        mandate.validate()?;
        if self.root != mandate.root
            || self.facility != mandate.facility
            || self.sequence != mandate.sequence
            || self.predecessor != mandate.predecessor
            || self.mandate != mandate.id()?
            || self.attempt.as_bytes() == &[0; 32]
            || self.certificate == [0; 32]
            || self.activated_at == 0
            || self.predecessor.is_none() != (self.action == EconomicActionV1::Grant)
        {
            return Err(RefusalV1::Unauthorized);
        }
        self.action.check_enrollment(mandate, self.activated_at)
    }
}

#[cfg(test)]
mod tests;
