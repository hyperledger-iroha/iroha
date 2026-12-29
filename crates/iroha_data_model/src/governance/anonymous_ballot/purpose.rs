//! Why an anonymous-ballot attempt may exist (design §12.3).
//!
//! Every attempt of the anonymous definition family records its purpose at creation, and
//! the purpose travels into its boards and its certificate. A candidate-testing attempt
//! runs the real protocol on a network whose original signed genesis selected the
//! candidate; a qualified attempt runs under the owner's recorded qualification; a
//! network-bootstrap attempt requires the deployment’s own activated four-seat certificate
//! and permits only runtime upgrades. Candidate
//! testing and production never mix: production enactment accepts only
//! [`ParliamentBallotPurposeV1::Qualified`] and [`ParliamentBallotPurposeV1::NetworkBootstrap`].
//! A network-bootstrap purpose is not a qualification: it never makes the binding ballot
//! available to SCCP.
//!
//! A purpose is a recorded fact, not authority by itself. Core derives it from committed
//! State and this release ([`ParliamentBallotPurposeV1::select_v1`]); no instruction
//! payload carries a caller-chosen purpose.

use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};

use super::{Digest512, PARLIAMENT_BALLOT_QUALIFICATION_V1, ParliamentCandidateTestingPolicyV1};
use crate::{DeriveJsonDeserialize, DeriveJsonSerialize, governance::types::ProposalKind};

/// SHA-256 of the exact owner authorization record of the Taira Parliament bootstrap,
/// `owner-authorization-parliament-bootstrap-20261202.json`
/// (`6b31722aa92491584b0180164c51059ecaf69897691c1a6688e95a2c0752fe20`), which the owner
/// confirmed as written on 2026-12-02 (`owner-authorization-parliament-bootstrap-20261202.confirmation.json`);
/// both are retained with the original deployment evidence.
pub const TAIRA_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1: [u8; 32] = [
    0x6b, 0x31, 0x72, 0x2a, 0xa9, 0x24, 0x91, 0x58, 0x4b, 0x01, 0x80, 0x16, 0x4c, 0x51, 0x05, 0x9e,
    0xca, 0xf6, 0x98, 0x97, 0x69, 0x1c, 0x1a, 0x66, 0x88, 0xe9, 0x5a, 0x2c, 0x07, 0x52, 0xfe, 0x20,
];

/// SHA-256 of the separate owner decision for the 2536 genesis, retained in
/// `specs/runtime/owner-authorization-parliament-bootstrap-2536-20261226.json`.
pub const TAIRA_2536_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1: [u8; 32] = [
    0xfa, 0xab, 0xe5, 0xd3, 0x61, 0xe0, 0x65, 0x69, 0x5f, 0x1f, 0x05, 0x92, 0xbb, 0xae, 0x86, 0xfe,
    0x99, 0x69, 0xeb, 0xdf, 0xbe, 0x7b, 0xac, 0xda, 0xab, 0x61, 0x52, 0x8c, 0x10, 0x73, 0xaa, 0x36,
];

/// The exact authorization and plan in block 2,282. They are inseparable.
/// No replacement plan can use this historical authorization.
pub(crate) const TAIRA_2536_COMMITTED_AUTHORIZATION: [u8; 32] = [
    0x19, 0x05, 0x16, 0x8a, 0x84, 0x68, 0x8a, 0xab, 0x19, 0xaa, 0xbd, 0xc6, 0x4e, 0xdc, 0x9b, 0xb9,
    0x65, 0x67, 0x4c, 0xfb, 0xf9, 0xe5, 0xc3, 0xe3, 0xce, 0xc2, 0x0e, 0x30, 0x63, 0x6b, 0x88, 0x40,
];
/// Domain-separated identity of the plan signed by all four seats.
pub(crate) const TAIRA_2536_COMMITTED_PLAN: [u8; 32] = [
    0x4b, 0x51, 0x7b, 0x5d, 0xa4, 0x5f, 0x21, 0x0c, 0xea, 0xef, 0x63, 0xcb, 0xa0, 0xb1, 0x6e, 0x0f,
    0x97, 0xbd, 0xc9, 0x74, 0x09, 0x57, 0x71, 0x4b, 0xf6, 0x5c, 0x9f, 0x25, 0x33, 0x92, 0xd2, 0x5b,
];

/// Why a purpose is not one this release may record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ParliamentBallotPurposeErrorV1 {
    /// The candidate policy is not the supported V1 candidate selection.
    #[error("the candidate-testing policy is not the supported V1 candidate")]
    UnsupportedCandidate,
    /// The qualification digest is not the record this release names, or it names none.
    #[error("the qualification is not the record this release names")]
    Unqualified,
    /// A candidate-testing purpose was offered where production authority is required.
    #[error("a candidate-testing attempt carries no production authority")]
    CandidateTesting,
    /// The network-bootstrap authority names another owner authorization or no plan.
    #[error("the network-bootstrap authority is not one this release recognizes")]
    UnauthorizedNetworkBootstrap,
    /// A network-bootstrap purpose was offered for a proposal other than a runtime upgrade.
    #[error("a network-bootstrap attempt may decide only a runtime upgrade")]
    RuntimeUpgradeOnly,
    /// Nothing gives an attempt created now a purpose: the release is unqualified, the
    /// network has no activated network-bootstrap authority and its genesis selected no
    /// candidate testing.
    #[error(
        "no anonymous Parliament attempt may be created: the release is unqualified, the \
         network has no network-bootstrap authority and genesis selected no candidate testing"
    )]
    Unavailable,
}

/// The network-bootstrap production authority of one deployment (design §12.3, owner decision
/// D1 option B): the activated four-seat certificate's plan and the owner authorization it
/// exercised. It is production authority for runtime-upgrade attempts of that deployment only.
/// It is not a qualification record and grants no SCCP authority. Core accepts it only while
/// the chain retains exactly that plan's certificate and its change set activated.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(
    name = "iroha_data_model::governance::anonymous_ballot::ParliamentNetworkBootstrapV1"
)]
pub struct ParliamentNetworkBootstrapV1 {
    /// SHA-256 of the owner decision in the signed bootstrap plan.
    #[norito(json = "crate::json_helpers::fixed_bytes_hex")]
    pub authorization_digest: [u8; 32],
    /// Identity of the activated certificate plan
    /// (`TairaParliamentBootstrapPlanV1::id`), never zero.
    #[norito(json = "crate::json_helpers::fixed_bytes_hex")]
    pub plan: [u8; 32],
}

impl ParliamentNetworkBootstrapV1 {
    /// The authority of the original Taira bootstrap plan.
    #[must_use]
    pub const fn taira_v1(plan: [u8; 32]) -> Self {
        Self {
            authorization_digest: TAIRA_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1,
            plan,
        }
    }

    /// The current decisions require a nonzero plan. The decision already
    /// executed at 2,282 identifies only the plan in that receipt.
    #[must_use]
    pub fn is_recognized(&self) -> bool {
        ((self.authorization_digest == TAIRA_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1
            || self.authorization_digest == TAIRA_2536_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1)
            && self.plan != [0; 32])
            || (self.authorization_digest == TAIRA_2536_COMMITTED_AUTHORIZATION
                && self.plan == TAIRA_2536_COMMITTED_PLAN)
    }
}

/// Why an anonymous-ballot attempt, its boards and its certificate exist.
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
#[norito(
    tag = "kind",
    content = "detail",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[norito_schema(name = "iroha_data_model::governance::anonymous_ballot::ParliamentBallotPurposeV1")]
pub enum ParliamentBallotPurposeV1 {
    /// Candidate testing under the policy the network's original signed genesis selected.
    /// It grants no qualification, SCCP or production enactment authority.
    #[codec(index = 0)]
    CandidateTesting(ParliamentCandidateTestingPolicyV1),
    /// Production under the owner's qualification record with this digest.
    #[codec(index = 1)]
    Qualified(Digest512),
    /// Production under one deployment's activated network-bootstrap authority, for runtime
    /// upgrades only. It is never a qualification and never SCCP authority.
    #[codec(index = 2)]
    NetworkBootstrap(ParliamentNetworkBootstrapV1),
}

impl ParliamentBallotPurposeV1 {
    /// The purpose of an attempt about `proposal` created now, from the release's
    /// qualification, the network's activated network-bootstrap authority and its committed
    /// candidate-testing policy.
    ///
    /// A qualified release creates qualified attempts whatever the genesis selected. On an
    /// unqualified release a network with a valid network-bootstrap authority creates
    /// network-bootstrap attempts about runtime upgrades and refuses every other proposal;
    /// otherwise candidate attempts exist only where genesis selected the candidate.
    ///
    /// # Errors
    /// [`ParliamentBallotPurposeErrorV1::RuntimeUpgradeOnly`] for another proposal under the
    /// network-bootstrap authority, or [`ParliamentBallotPurposeErrorV1::Unavailable`] when
    /// nothing gives the attempt a purpose.
    pub fn select_v1(
        bootstrap: Option<&ParliamentNetworkBootstrapV1>,
        candidate: Option<&ParliamentCandidateTestingPolicyV1>,
        proposal: &ProposalKind,
    ) -> Result<Self, ParliamentBallotPurposeErrorV1> {
        Self::select_with(
            PARLIAMENT_BALLOT_QUALIFICATION_V1,
            bootstrap,
            candidate,
            proposal,
        )
    }

    /// [`Self::select_v1`] for an explicit qualification, so the rule is testable while
    /// the release names none.
    fn select_with(
        qualification: Option<Digest512>,
        bootstrap: Option<&ParliamentNetworkBootstrapV1>,
        candidate: Option<&ParliamentCandidateTestingPolicyV1>,
        proposal: &ProposalKind,
    ) -> Result<Self, ParliamentBallotPurposeErrorV1> {
        if let Some(qualification) = qualification {
            return Ok(Self::Qualified(qualification));
        }
        if let Some(bootstrap) = bootstrap
            && bootstrap.is_recognized()
        {
            let purpose = Self::NetworkBootstrap(*bootstrap);
            purpose.admits(proposal)?;
            return Ok(purpose);
        }
        match candidate {
            Some(policy) if policy.validate().is_ok() => Ok(Self::CandidateTesting(*policy)),
            _ => Err(ParliamentBallotPurposeErrorV1::Unavailable),
        }
    }

    /// Whether this purpose may decide `proposal`: a network-bootstrap purpose decides only
    /// runtime upgrades.
    ///
    /// # Errors
    /// [`ParliamentBallotPurposeErrorV1::RuntimeUpgradeOnly`] for another proposal under a
    /// network-bootstrap purpose.
    pub fn admits(&self, proposal: &ProposalKind) -> Result<(), ParliamentBallotPurposeErrorV1> {
        match (self, proposal) {
            (Self::NetworkBootstrap(_), ProposalKind::RuntimeUpgrade(_))
            | (Self::CandidateTesting(_) | Self::Qualified(_), _) => Ok(()),
            (Self::NetworkBootstrap(_), _) => {
                Err(ParliamentBallotPurposeErrorV1::RuntimeUpgradeOnly)
            }
        }
    }

    /// Whether this purpose carries production authority: the only purposes production
    /// enactment accepts. Only [`Self::Qualified`] is a qualification.
    #[must_use]
    pub const fn is_production(&self) -> bool {
        matches!(self, Self::Qualified(_) | Self::NetworkBootstrap(_))
    }

    /// Require production authority: the one gate of production enactment and of the
    /// binding-ballot availability SCCP reads. A candidate certificate never passes it,
    /// whatever its ballots decided.
    ///
    /// # Errors
    /// [`ParliamentBallotPurposeErrorV1::CandidateTesting`] for a candidate purpose, or
    /// [`ParliamentBallotPurposeErrorV1::Unqualified`] for a qualification this release
    /// does not name.
    pub fn require_production(&self) -> Result<(), ParliamentBallotPurposeErrorV1> {
        self.require_production_with(PARLIAMENT_BALLOT_QUALIFICATION_V1)
    }

    fn require_production_with(
        &self,
        qualification: Option<Digest512>,
    ) -> Result<(), ParliamentBallotPurposeErrorV1> {
        match self {
            Self::CandidateTesting(_) => Err(ParliamentBallotPurposeErrorV1::CandidateTesting),
            Self::Qualified(_) | Self::NetworkBootstrap(_) => self.validate_with(qualification),
        }
    }

    /// Check a recorded purpose against this release: the supported candidate, exactly the
    /// qualification record the release names, or exactly the network-bootstrap
    /// authorization it names.
    ///
    /// # Errors
    /// [`ParliamentBallotPurposeErrorV1`] for another candidate or qualification.
    pub fn validate(&self) -> Result<(), ParliamentBallotPurposeErrorV1> {
        self.validate_with(PARLIAMENT_BALLOT_QUALIFICATION_V1)
    }

    fn validate_with(
        &self,
        qualification: Option<Digest512>,
    ) -> Result<(), ParliamentBallotPurposeErrorV1> {
        match self {
            Self::CandidateTesting(policy) => policy
                .validate()
                .map_err(|_| ParliamentBallotPurposeErrorV1::UnsupportedCandidate),
            Self::Qualified(digest) if qualification == Some(*digest) => Ok(()),
            Self::Qualified(_) => Err(ParliamentBallotPurposeErrorV1::Unqualified),
            Self::NetworkBootstrap(bootstrap) if bootstrap.is_recognized() => Ok(()),
            Self::NetworkBootstrap(_) => {
                Err(ParliamentBallotPurposeErrorV1::UnauthorizedNetworkBootstrap)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        governance::{
            anonymous_ballot::{ProofProfileIdV1, test_fixtures},
            types::RuntimeUpgradeProposal,
        },
        runtime::lifecycle::RuntimeNoticeV1,
    };

    const CANDIDATE: ParliamentCandidateTestingPolicyV1 =
        ParliamentCandidateTestingPolicyV1::CANDIDATE_V1;
    const TAIRA: ParliamentNetworkBootstrapV1 = ParliamentNetworkBootstrapV1::taira_v1([0x61; 32]);

    fn qualification(tag: u8) -> Digest512 {
        Digest512::new([tag; 64])
    }

    fn runtime() -> ProposalKind {
        ProposalKind::RuntimeUpgrade(RuntimeUpgradeProposal {
            proposal_operator: test_fixtures::account(),
            action: crate::runtime::lifecycle::test_schedule(42),
            notice: RuntimeNoticeV1 {
                blocks: 1,
                ms: 1,
                approval_cushion_ms: 0,
            },
            proposed_ms: 0,
        })
    }

    fn deploy() -> ProposalKind {
        test_fixtures::proposal()
    }

    #[test]
    fn this_release_creates_candidate_attempts_only_where_genesis_selected_them() {
        // The release names no qualification record.
        assert_eq!(PARLIAMENT_BALLOT_QUALIFICATION_V1, None);
        for proposal in [runtime(), deploy()] {
            assert_eq!(
                ParliamentBallotPurposeV1::select_v1(None, None, &proposal),
                Err(ParliamentBallotPurposeErrorV1::Unavailable)
            );
            let selected = ParliamentBallotPurposeV1::select_v1(None, Some(&CANDIDATE), &proposal)
                .expect("genesis selected the candidate");
            assert_eq!(
                selected,
                ParliamentBallotPurposeV1::CandidateTesting(CANDIDATE)
            );
            assert!(!selected.is_production());
            assert_eq!(selected.validate(), Ok(()));
            assert_eq!(selected.admits(&proposal), Ok(()));
        }

        // A policy this release does not support selects nothing.
        let unsupported = ParliamentCandidateTestingPolicyV1 {
            version: 2,
            ..CANDIDATE
        };
        assert_eq!(
            ParliamentBallotPurposeV1::select_v1(None, Some(&unsupported), &runtime()),
            Err(ParliamentBallotPurposeErrorV1::Unavailable)
        );
        assert_eq!(
            ParliamentBallotPurposeV1::CandidateTesting(unsupported).validate(),
            Err(ParliamentBallotPurposeErrorV1::UnsupportedCandidate)
        );
        let another_profile = ParliamentCandidateTestingPolicyV1 {
            profile: ProofProfileIdV1::new([0x55; ProofProfileIdV1::LENGTH]),
            ..CANDIDATE
        };
        assert_eq!(
            ParliamentBallotPurposeV1::select_v1(None, Some(&another_profile), &runtime()),
            Err(ParliamentBallotPurposeErrorV1::Unavailable)
        );
    }

    #[test]
    fn a_qualified_release_creates_only_qualified_attempts() {
        let record = qualification(0x71);
        for bootstrap in [None, Some(&TAIRA)] {
            for candidate in [None, Some(&CANDIDATE)] {
                for proposal in [runtime(), deploy()] {
                    let selected = ParliamentBallotPurposeV1::select_with(
                        Some(record),
                        bootstrap,
                        candidate,
                        &proposal,
                    )
                    .expect("a qualified release always selects");
                    assert_eq!(selected, ParliamentBallotPurposeV1::Qualified(record));
                    assert!(selected.is_production());
                    assert_eq!(selected.validate_with(Some(record)), Ok(()));
                }
            }
        }
    }

    #[test]
    fn a_network_bootstrap_authority_selects_production_for_runtime_upgrades_only() {
        // The authority outranks the candidate, and refuses everything but runtime upgrades
        // instead of falling back to candidate testing.
        for candidate in [None, Some(&CANDIDATE)] {
            let selected =
                ParliamentBallotPurposeV1::select_v1(Some(&TAIRA), candidate, &runtime())
                    .expect("the bootstrap authority decides runtime upgrades");
            assert_eq!(selected, ParliamentBallotPurposeV1::NetworkBootstrap(TAIRA));
            assert!(selected.is_production());
            assert_eq!(selected.validate(), Ok(()));
            assert_eq!(selected.require_production(), Ok(()));
            assert_eq!(
                ParliamentBallotPurposeV1::select_v1(Some(&TAIRA), candidate, &deploy()),
                Err(ParliamentBallotPurposeErrorV1::RuntimeUpgradeOnly)
            );
        }
        let purpose = ParliamentBallotPurposeV1::NetworkBootstrap(TAIRA);
        assert_eq!(purpose.admits(&runtime()), Ok(()));
        assert_eq!(
            purpose.admits(&deploy()),
            Err(ParliamentBallotPurposeErrorV1::RuntimeUpgradeOnly)
        );
        // Another authorization, or no plan, is no authority: creation falls through to the
        // candidate, and a recorded purpose naming it is refused everywhere.
        for other in [
            ParliamentNetworkBootstrapV1 {
                authorization_digest: [0x5a; 32],
                plan: [0x61; 32],
            },
            ParliamentNetworkBootstrapV1::taira_v1([0; 32]),
        ] {
            assert!(!other.is_recognized());
            assert_eq!(
                ParliamentBallotPurposeV1::select_v1(Some(&other), None, &runtime()),
                Err(ParliamentBallotPurposeErrorV1::Unavailable)
            );
            assert_eq!(
                ParliamentBallotPurposeV1::select_v1(Some(&other), Some(&CANDIDATE), &runtime()),
                Ok(ParliamentBallotPurposeV1::CandidateTesting(CANDIDATE))
            );
            let forged = ParliamentBallotPurposeV1::NetworkBootstrap(other);
            assert_eq!(
                forged.validate(),
                Err(ParliamentBallotPurposeErrorV1::UnauthorizedNetworkBootstrap)
            );
            assert_eq!(
                forged.require_production(),
                Err(ParliamentBallotPurposeErrorV1::UnauthorizedNetworkBootstrap)
            );
        }
        // It is production authority, never a qualification.
        assert!(!super::super::parliament_ballot_qualified_v1());
        assert_eq!(
            purpose.validate_with(Some(qualification(0x71))),
            Ok(()),
            "a later qualified release keeps the bootstrap history valid"
        );
    }

    #[test]
    fn a_qualified_purpose_needs_exactly_the_release_record() {
        let purpose = ParliamentBallotPurposeV1::Qualified(qualification(0x71));
        // This release names no record, so no recorded qualification is valid in it.
        assert_eq!(
            purpose.validate(),
            Err(ParliamentBallotPurposeErrorV1::Unqualified)
        );
        assert_eq!(
            purpose.validate_with(Some(qualification(0x72))),
            Err(ParliamentBallotPurposeErrorV1::Unqualified)
        );
        // A candidate purpose stays a candidate under a qualified release: it is valid
        // history and never production.
        let candidate = ParliamentBallotPurposeV1::CandidateTesting(CANDIDATE);
        assert_eq!(candidate.validate_with(Some(qualification(0x71))), Ok(()));
        assert!(!candidate.is_production());
    }

    #[test]
    fn only_the_release_qualification_or_bootstrap_carries_production_authority() {
        let record = qualification(0x71);
        let candidate = ParliamentBallotPurposeV1::CandidateTesting(CANDIDATE);
        let qualified = ParliamentBallotPurposeV1::Qualified(record);
        let bootstrap = ParliamentBallotPurposeV1::NetworkBootstrap(TAIRA);
        // A candidate is refused whether or not the release is qualified.
        for release in [None, Some(record)] {
            assert_eq!(
                candidate.require_production_with(release),
                Err(ParliamentBallotPurposeErrorV1::CandidateTesting)
            );
            assert_eq!(bootstrap.require_production_with(release), Ok(()));
        }
        assert_eq!(qualified.require_production_with(Some(record)), Ok(()));
        assert_eq!(
            qualified.require_production_with(Some(qualification(0x72))),
            Err(ParliamentBallotPurposeErrorV1::Unqualified)
        );
        // This release names no record: only the network bootstrap is production in it.
        assert_eq!(
            candidate.require_production(),
            Err(ParliamentBallotPurposeErrorV1::CandidateTesting)
        );
        assert_eq!(
            qualified.require_production(),
            Err(ParliamentBallotPurposeErrorV1::Unqualified)
        );
        assert_eq!(bootstrap.require_production(), Ok(()));
    }

    #[test]
    fn purposes_roundtrip_with_distinct_canonical_encodings() {
        let purposes = [
            ParliamentBallotPurposeV1::CandidateTesting(CANDIDATE),
            ParliamentBallotPurposeV1::Qualified(qualification(0x71)),
            ParliamentBallotPurposeV1::NetworkBootstrap(TAIRA),
        ];
        let mut encodings = Vec::new();
        for purpose in purposes {
            let bytes = norito::encode_canonical(&purpose).expect("encode");
            assert_eq!(
                norito::decode_canonical::<ParliamentBallotPurposeV1>(&bytes).expect("decode"),
                purpose
            );
            let json = norito::json::to_json(&purpose).expect("json");
            assert_eq!(
                norito::json::from_str::<ParliamentBallotPurposeV1>(&json).expect("from json"),
                purpose
            );
            encodings.push(bytes);
        }
        encodings.sort();
        encodings.dedup();
        assert_eq!(encodings.len(), 3);
    }
}
