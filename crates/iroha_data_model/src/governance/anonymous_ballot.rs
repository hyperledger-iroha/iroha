//! Anonymous on-chain ballot of the binding Parliament juries.
//!
//! The design is `specs/parliament_private_ballot_design.md` §3 and §8; the byte-level
//! construction is `specs/parliament_ballot_proof_profile.md` §6. Votes and counts are
//! public, a ballot carries no account identity, and its zero-knowledge proof shows that
//! the ballot statement is consistent with one sealed credential without revealing
//! which.
//!
//! This module holds the V1 wire types, their pinned canonical encodings, and the public
//! digests whose formulas need no proof-profile constant:
//!
//! - fixed-length values with raw codecs ([`Digest512`](crate::governance::anonymous_ballot::Digest512), [`CredentialCommitmentV1`](crate::governance::anonymous_ballot::CredentialCommitmentV1),
//!   [`NullifierV1`](crate::governance::anonymous_ballot::NullifierV1), ...) and the exact-length proofs ([`BallotProofBytesV1`](crate::governance::anonymous_ballot::BallotProofBytesV1),
//!   [`RegistrationProofBytesV1`](crate::governance::anonymous_ballot::RegistrationProofBytesV1));
//! - the ballot and its envelope ([`AnonymousBallotV1`](crate::governance::anonymous_ballot::AnonymousBallotV1), [`AnonymousBallotEnvelopeV1`](crate::governance::anonymous_ballot::AnonymousBallotEnvelopeV1),
//!   [`CanonicalAnonymousBallotEnvelopeV1`](crate::governance::anonymous_ballot::CanonicalAnonymousBallotEnvelopeV1)), the stamp preimages (with the once-per-scope
//!   [`EncodedBallotContextV1`](crate::governance::anonymous_ballot::EncodedBallotContextV1)) and the compact corpus entry;
//! - the sealed list, registration mapping, roster preimage and authenticated context;
//! - the attempt policy frozen at admission from `gov.parliament_lifecycle` and
//!   `gov.parliament_ballot` ([`FrozenParliamentAttemptPolicyV1`](crate::governance::anonymous_ballot::FrozenParliamentAttemptPolicyV1)) and the binding-body
//!   ballot policies derived from it at the risk lock ([`FrozenBallotPolicyV1`](crate::governance::anonymous_ballot::FrozenBallotPolicyV1));
//! - the closure record with its checked outcome arithmetic, the committed governance
//!   block-start outputs with their anchors and the output partition, and the pass's
//!   height-progress ticket ([`AdvanceToNativeSlotV1`](crate::governance::anonymous_ballot::AdvanceToNativeSlotV1));
//! - the qualification record and the release-controlled gate constant;
//! - the anonymous definition family (design §12.3): its identifiers
//!   ([`anonymous_governance_attempt_id_v1`](crate::governance::anonymous_ballot::anonymous_governance_attempt_id_v1), [`anonymous_body_instance_id_v1`](crate::governance::anonymous_ballot::anonymous_body_instance_id_v1)), its
//!   attempt-creation and transition payloads ([`CreateAnonymousParliamentAttemptV1`](crate::governance::anonymous_ballot::CreateAnonymousParliamentAttemptV1),
//!   [`SubmitAnonymousParliamentTransitionV1`](crate::governance::anonymous_ballot::SubmitAnonymousParliamentTransitionV1)), the certificate binding of an approved
//!   ballot ([`AnonymousBallotCertificateBindingV1`](crate::governance::anonymous_ballot::AnonymousBallotCertificateBindingV1)) and the complete certificate with
//!   its purpose ([`AnonymousGovernanceCertificateV1`](crate::governance::anonymous_ballot::AnonymousGovernanceCertificateV1));
//! - the purpose of an attempt of the anonymous definition family
//!   ([`ParliamentBallotPurposeV1`](crate::governance::anonymous_ballot::ParliamentBallotPurposeV1)) and what World keeps for it: the compact credential of
//!   an accepted assignment and the board of a sealed body
//!   ([`ParliamentCredentialRecordV1`](crate::governance::anonymous_ballot::ParliamentCredentialRecordV1), [`ParliamentBallotBoardRecordV1`](crate::governance::anonymous_ballot::ParliamentBallotBoardRecordV1)).
//!
//! [`framing`](crate::governance::anonymous_ballot::framing) implements `Frame`, SHA3-512 and the pinned `Enc`; [`digests`](crate::governance::anonymous_ballot::digests) implements
//! the formulas of the integration decisions of 2026-10-18. The digests that bind the
//! construction domain `P16` (`B`, `R`, `scope`, `policy_hash`, `D_reg`, `D_v`) belong to
//! `iroha_parliament_ballot_proof`, which takes the `Enc` bytes produced here as its
//! opaque inputs.
//!
//! **Nothing here is qualified.** [`PARLIAMENT_BALLOT_QUALIFICATION_V1`](crate::governance::anonymous_ballot::PARLIAMENT_BALLOT_QUALIFICATION_V1) is `None`, so
//! binding production use stays disabled until the owner records qualification. Core
//! wiring (the transaction entrypoint, the rejection reason, block-start outputs and their
//! partition, chain parameters, the governance block-start pass, state tables and the gate)
//! is a separate integration phase.

mod ballot;
mod board_record;
mod bytes;
mod candidate_testing;
mod certificate;
mod closure;
mod context;
pub mod digests;
pub mod framing;
mod governance_certificate;
mod identity;
mod instruction;
mod outcome;
mod output;
mod policy;
mod progress;
mod purpose;
mod qualification;
mod registration_input;
mod runtime_enactment;
mod runtime_upgrade;
pub use runtime_enactment::{
    RUNTIME_ENACTMENT_RECEIPT_MAX_BYTES_V1, RUNTIME_ENACTMENT_RESULT_SERVICE_CLOSURE_V1,
    RUNTIME_ENACTMENT_RESULT_SERVICE_V1, RUNTIME_ENACTMENT_RESULTS_PER_BLOCK_V1,
    RuntimeEnactmentReceiptErrorV1, RuntimeEnactmentReceiptV1, RuntimeEnactmentResultsErrorV1,
    RuntimeEnactmentResultsV1,
};
pub use runtime_upgrade::{
    AnonymousRuntimeUpgradeRequestV1, CreateAnonymousRuntimeUpgradeAttemptV1,
};

pub use self::registration_input::RegisterParliamentCredentialV1;

pub(crate) use self::policy::check_body_size;
pub(crate) use self::purpose::{TAIRA_2536_COMMITTED_AUTHORIZATION, TAIRA_2536_COMMITTED_PLAN};
pub use self::{
    ballot::{
        AdmissionStampV1, AnonymousBallotAuthorizationV1, AnonymousBallotCorpusEntryV1,
        AnonymousBallotEnvelopeV1, AnonymousBallotRejectionV1, AnonymousBallotV1, BallotChoiceV1,
        CanonicalAnonymousBallotEnvelopeV1,
    },
    board_record::{
        BALLOT_BOARD_RECORD_MAX_BYTES_V1, BallotCastingClockV1, ParliamentBallotBoardRecordErrorV1,
        ParliamentBallotBoardRecordV1, ParliamentCredentialRecordV1, ParliamentCredentialSourceV1,
    },
    bytes::{
        AdmissionNonceV1, BallotAuthorityBindingV1, BallotProofBytesV1, BallotScopeV1,
        CredentialCommitmentV1, Digest512, FixedBytesErrorV1, NullifierV1, ProofProfileIdV1,
        RegistrationAuthorizationV1, RegistrationProofBytesV1, VoteAuthorizationV1,
    },
    candidate_testing::{
        AuthenticatedParliamentCandidateTestingV1, ParliamentCandidateTestingErrorV1,
        ParliamentCandidateTestingPolicyV1, authenticate_parliament_candidate_genesis_v1,
        parliament_candidate_testing_from_genesis_v1,
    },
    certificate::{AnonymousBallotBindingErrorV1, AnonymousBallotCertificateBindingV1},
    closure::{BallotClosureErrorV1, BallotClosureRecordV1},
    context::{
        AnonymousParliamentRosterRootPreimageV1, AnonymousRosterBindingV1,
        AuthenticatedBallotContextV1, BallotBodyContextV1, BallotContextErrorV1,
        CredentialRegistrationV1, SealedCredentialListBytesV1, SealedCredentialListV1,
        SealedRegistrationPairV1,
    },
    digests::{AnonymousBallotCorpusErrorV1, EncodedBallotContextV1},
    framing::AnonymousBallotCodecErrorV1,
    governance_certificate::{
        AnonymousBodyResultV1, AnonymousGovernanceCertificateErrorV1,
        AnonymousGovernanceCertificateV1, AnonymousParliamentBodyBindingV1,
        AnonymousPublicFindingResultV1, AnonymousSealedBodyV1,
        CheckedAnonymousGovernanceCertificateErrorV1, anonymous_execution_failure_root_v1,
        anonymous_governance_certificate_id_v1, checked_anonymous_execution_failure_root_v1,
        checked_anonymous_governance_certificate_id_v1,
    },
    identity::{
        AnonymousGovernanceAttemptV1, anonymous_body_instance_id_v1,
        anonymous_governance_attempt_id_v1, checked_anonymous_body_instance_id_v1,
        checked_anonymous_governance_attempt_id_v1,
    },
    instruction::{
        AnonymousClosePhaseEarlyV1, AnonymousParliamentTransitionV1,
        CreateAnonymousParliamentAttemptV1, SubmitAnonymousParliamentTransitionV1,
    },
    outcome::{BallotDecisionV1, BallotOutcomeV1, BallotTallyErrorV1, ParliamentDecisionRuleV1},
    output::{
        CASTING_CLOCK_ROW_MAX_BYTES_V1, CastingClockEstablishedV1, CastingOpenedV1,
        GOVERNANCE_START_OUTPUT_BYTES_V1, GOVERNANCE_START_OUTPUT_ROWS_V1,
        GOVERNANCE_START_PRELUDE_ROWS_V1, GOVERNANCE_START_ROW_MAX_BYTES_V1,
        GOVERNANCE_START_ROWS_PER_ITEM_V1, GovernanceBlockStartEventV1,
        GovernanceBlockStartOutputErrorV1, GovernanceBlockStartOutputV1, GovernanceLifecycleItemV1,
        GovernanceOutputAnchorV1, LIFECYCLE_RECEIPT_ROW_MAX_BYTES_V1, LifecycleAppliedV1,
        LifecycleBoardDigestV1, NativeSlotAdvancedV1, SealedCredentialListPublishedV1,
    },
    policy::{
        BallotCapacityCommitmentV1, BodyDecisionModeV1, FrozenBallotPolicyErrorV1,
        FrozenBallotPolicyV1, FrozenBindingAttemptPolicyV1, FrozenLifecyclePolicyV1,
        FrozenParliamentAttemptPolicyV1, FrozenSortitionPolicyV1, RequiredBodyPolicyV1,
    },
    progress::{AdvanceToNativeSlotErrorV1, AdvanceToNativeSlotV1},
    purpose::{
        ParliamentBallotPurposeErrorV1, ParliamentBallotPurposeV1, ParliamentNetworkBootstrapV1,
        TAIRA_2536_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1,
        TAIRA_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1,
    },
    qualification::{
        BallotQualificationRecordV1, BallotSecurityContractV1, BallotSecurityTupleV1,
        BallotServiceContractV1, PARLIAMENT_BALLOT_QUALIFICATION_V1,
        QualifiedBallotParameterBoundsV1, parliament_ballot_qualified_v1,
    },
};
pub use crate::parameter::{
    parliament_ballot::{
        BallotCastingCapacityV1, ParliamentBallotParameterErrorV1, ParliamentBallotParametersV1,
        parliament_ballot_capacity_v1, reserved_ballot_slots_v1, reserved_ballot_wire_bytes_v1,
    },
    parliament_lifecycle::{
        MAX_PARLIAMENT_BODY_ALTERNATES_V1, MAX_PARLIAMENT_CROSS_BODY_ASSIGNMENT_CAP_V1,
        MAX_PARLIAMENT_RANDOMNESS_REDRAWS_V1, MIN_PUBLIC_BODY_TARGET_SEATS_V1,
        ParliamentBodySizingV1, ParliamentLifecycleParameterErrorV1,
        ParliamentLifecycleParametersV1, ParliamentSortitionParametersV1,
    },
};

/// Largest canonical anonymous-ballot envelope frame, `E_max` (integration decision 1).
pub const ANONYMOUS_BALLOT_ENVELOPE_MAX_BYTES_V1: usize = 262_144;

/// `E_wire`: the largest complete canonical anonymous-ballot transaction entrypoint, its
/// per-input framing included (lifecycle decision K4); the wire bytes the honest proposer
/// reserves per anonymous input. The inner envelope keeps its own
/// [`ANONYMOUS_BALLOT_ENVELOPE_MAX_BYTES_V1`] cap.
///
/// Core checks the complete frame of every `TransactionEntrypoint::AnonymousBallot` input
/// against this cap when it accepts the entrypoint, at ingress and again in block execution
/// ([`check_anonymous_ballot_entrypoint_wire_len_v1`]).
pub const ANONYMOUS_BALLOT_ENTRYPOINT_WIRE_MAX_BYTES_V1: usize = 263_168;

/// Check the length of one complete canonical anonymous-ballot transaction entrypoint
/// frame, its per-input framing included, against `E_wire`.
///
/// # Errors
/// [`AnonymousBallotCodecErrorV1::TooLarge`] above
/// [`ANONYMOUS_BALLOT_ENTRYPOINT_WIRE_MAX_BYTES_V1`].
pub const fn check_anonymous_ballot_entrypoint_wire_len_v1(
    actual: usize,
) -> Result<(), AnonymousBallotCodecErrorV1> {
    if actual > ANONYMOUS_BALLOT_ENTRYPOINT_WIRE_MAX_BYTES_V1 {
        return Err(AnonymousBallotCodecErrorV1::TooLarge {
            kind: "anonymous-ballot entrypoint wire",
            actual,
            max: ANONYMOUS_BALLOT_ENTRYPOINT_WIRE_MAX_BYTES_V1,
        });
    }
    Ok(())
}

/// Largest canonical authenticated ballot context, `C_max`, which also bounds the
/// sealed-list object it contains (design §3.3, integration decision 5).
pub const BALLOT_CONTEXT_MAX_BYTES_V1: usize = 163_840;

/// Largest verifier input charged to one proof verification: `E_max + C_max`.
pub const BALLOT_VERIFIER_INPUT_MAX_BYTES_PER_CALL_V1: u64 = 425_984;

/// Fewest sealed seats of a binding body (design §3.3).
pub const MIN_SEALED_SEATS_V1: u16 = 3;

/// Most sealed seats of a binding body (design §3.3).
pub const MAX_SEALED_SEATS_V1: u16 = 1_000;

/// Fewest accepted ballots of a quorate binding ballot; also the turnout floor's lower
/// bound `max(3, Q)` (design §3.7).
pub const MIN_TURNOUT_V1: u16 = 3;

/// Registration-proof verification reservations per block, separate from the ballot
/// budget (integration decision 5; a protocol constant until it is committed policy).
pub const REGISTRATION_RESERVATIONS_PER_BLOCK_V1: u32 = 1;

/// Registration-proof verifier-input bytes per block, separate from the ballot budget.
pub const REGISTRATION_VERIFIER_INPUT_BYTES_PER_BLOCK_V1: u64 = 425_984;

/// Deterministic sample values shared by this module's tests.
#[cfg(test)]
pub(crate) mod test_fixtures {
    use iroha_crypto::{Hash, HashOf};

    use super::*;
    use crate::{
        NetworkId,
        account::AccountId,
        block::BlockHeader,
        governance::{
            GovernanceAnchorV1,
            types::{
                AbiVersion, AssignmentId, BodyElectionAttemptId, BodyInstanceId, ContractAbiHash,
                ContractCodeHash, DeployContractProposal, GovernanceAttemptId, ParliamentBody,
                ProposalContentId, ProposalKind, RiskTierV1,
            },
        },
    };

    /// A fixed Ed25519 account.
    pub fn account() -> AccountId {
        AccountId::new(
            "ed0120BDF918243253B1E731FA096194C8928DA37C4D3226F97EEBD18CF5523D758D6C"
                .parse()
                .expect("public key"),
        )
    }

    /// A fixed contract-deployment proposal.
    pub fn proposal() -> ProposalKind {
        ProposalKind::DeployContract(DeployContractProposal {
            proposal_operator: account(),
            contract_address: "irohac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9gg4yxgjw"
                .parse()
                .expect("contract address"),
            code_hash: ContractCodeHash::new([0xaa; 32]),
            abi_hash: ContractAbiHash::new([0xbb; 32]),
            abi_version: AbiVersion::new(1),
            manifest_provenance: None,
        })
    }

    pub fn network_id() -> NetworkId {
        NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
            Hash::prehashed([0x5a; Hash::LENGTH]),
        ))
    }

    pub fn body_context() -> BallotBodyContextV1 {
        BallotBodyContextV1 {
            network_id: network_id(),
            governance_attempt_id: GovernanceAttemptId::new([0x11; 32]),
            election_attempt_id: BodyElectionAttemptId::new([0x22; 32]),
            body_role: ParliamentBody::PolicyJury,
        }
    }

    /// Commitment `tag` of a sorted list: the tag big-endian in its first two bytes.
    pub fn commitment(tag: u16) -> CredentialCommitmentV1 {
        let mut bytes = [0x77_u8; 128];
        bytes[..2].copy_from_slice(&tag.to_be_bytes());
        CredentialCommitmentV1::new(bytes)
    }

    pub fn commitments(count: u16) -> Vec<CredentialCommitmentV1> {
        (0..count).map(commitment).collect()
    }

    pub fn sealed_list(count: u16) -> SealedCredentialListV1 {
        SealedCredentialListV1::new(
            ProofProfileIdV1::V1,
            Digest512::new([0x33; 64]),
            commitments(count),
        )
        .expect("sorted fixture list")
    }

    pub fn assignment(tag: u8) -> AssignmentId {
        AssignmentId::new([tag; 32])
    }

    /// The SCCP-route pipeline with its conditional Confirmation Jury.
    pub fn pipeline() -> Vec<ParliamentBody> {
        vec![
            ParliamentBody::RulesCommittee,
            ParliamentBody::AgendaCouncil,
            ParliamentBody::InterestPanel,
            ParliamentBody::ReviewPanel,
            ParliamentBody::CoordinationCouncil,
            ParliamentBody::FmaCommittee,
            ParliamentBody::OversightCommittee,
            ParliamentBody::PolicyJury,
            ParliamentBody::ConfirmationJury,
        ]
    }

    /// The attempt snapshot of [`pipeline`] frozen from the default committed parameters at
    /// a 1,000 ms block cadence and the default 3,600-block pulse cadence.
    pub fn attempt_policy() -> FrozenParliamentAttemptPolicyV1 {
        FrozenParliamentAttemptPolicyV1::freeze_v1(
            &pipeline(),
            &ParliamentLifecycleParametersV1::default(),
            Some(&ParliamentBallotParametersV1::default()),
            1_000,
            3_600,
        )
        .expect("default attempt policy")
    }

    /// The Policy Jury snapshot of a standard-tier [`attempt_policy`].
    pub fn policy() -> FrozenBallotPolicyV1 {
        attempt_policy()
            .ballot_policy(RiskTierV1::Standard, ParliamentBody::PolicyJury)
            .expect("default ballot policy")
    }

    pub fn proof() -> BallotProofBytesV1 {
        BallotProofBytesV1::new(vec![0x6b; BallotProofBytesV1::LENGTH]).expect("exact length")
    }

    pub fn ballot(vote: BallotChoiceV1, nullifier: u8) -> AnonymousBallotV1 {
        AnonymousBallotV1 {
            scope: BallotScopeV1::new([0x44; 64]),
            vote,
            nullifier: NullifierV1::new([nullifier; 128]),
            auth_v: VoteAuthorizationV1::new([0x55; 64]),
            profile_id: ProofProfileIdV1::V1,
            stamp: AdmissionStampV1 {
                nonce: AdmissionNonceV1::new([0x66; 32]),
            },
            proof: proof(),
        }
    }

    pub fn envelope(vote: BallotChoiceV1, nullifier: u8) -> AnonymousBallotEnvelopeV1 {
        AnonymousBallotEnvelopeV1 {
            network_id: network_id(),
            ballot: ballot(vote, nullifier),
        }
    }

    pub fn context() -> AuthenticatedBallotContextV1 {
        let list = sealed_list(5);
        AuthenticatedBallotContextV1 {
            body_context: body_context(),
            proposal_digest: Digest512::new([0x88; 64]),
            body_context_digest: list.body_context_digest,
            list_digest: Digest512::new([0x99; 64]),
            seats: list.seats,
            commitments: list.commitments,
            profile_id: ProofProfileIdV1::V1,
            policy: policy(),
            policy_hash: Digest512::new([0xaa; 64]),
        }
    }

    pub const fn anchor(height: u64, position: u32, timestamp_ms: u64) -> GovernanceAnchorV1 {
        GovernanceAnchorV1 {
            height,
            position,
            timestamp_ms,
        }
    }

    /// A valid closure record for `seats` with the given counts; the outcome and the
    /// narrow flag are recomputed under the standard tier.
    pub fn closure(seats: u16, aye: u32, nay: u32, abstain: u32) -> BallotClosureRecordV1 {
        let decision = ParliamentDecisionRuleV1::StrictAyeMajority
            .decide(
                ParliamentBody::PolicyJury,
                RiskTierV1::Standard,
                seats,
                aye,
                nay,
                abstain,
            )
            .expect("valid counts");
        BallotClosureRecordV1 {
            network_id: network_id(),
            proposal_content_id: ProposalContentId::new([0x01; 32]),
            proposal_digest: Digest512::new([0x02; 64]),
            governance_attempt_id: GovernanceAttemptId::new([0x11; 32]),
            election_attempt_id: BodyElectionAttemptId::new([0x22; 32]),
            body_instance_id: BodyInstanceId::new([0x03; 32]),
            body_role: ParliamentBody::PolicyJury,
            scope: BallotScopeV1::new([0x44; 64]),
            seats,
            profile_id: ProofProfileIdV1::V1,
            policy_hash: Digest512::new([0xaa; 64]),
            list_digest: Digest512::new([0x99; 64]),
            registration_mapping_digest: Digest512::new([0x04; 64]),
            opening_anchor: anchor(100, 2, 1_000_000),
            casting_clock_height: 101,
            casting_clock_timestamp_ms: 1_001_000,
            casting_window_ms: 86_400_000,
            closing_ms: 87_401_000,
            closure_anchor: anchor(90_000, 0, 87_401_500),
            corpus_root: Digest512::new([0x05; 64]),
            accepted_ballots: aye + nay + abstain,
            aye,
            nay,
            abstain,
            outcome: decision.outcome,
            narrow: decision.narrow,
        }
    }
}

#[cfg(test)]
mod proof_crate_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::governance::types::{
        MAX_PARLIAMENT_BODY_TARGET_SEATS_V1, MIN_PARLIAMENT_HIDDEN_BALLOT_ANONYMITY_V1,
    };

    #[test]
    fn the_resource_constants_are_the_integration_decisions() {
        assert_eq!(ANONYMOUS_BALLOT_ENVELOPE_MAX_BYTES_V1, 262_144);
        assert_eq!(BALLOT_CONTEXT_MAX_BYTES_V1, 163_840);
        assert_eq!(
            BALLOT_VERIFIER_INPUT_MAX_BYTES_PER_CALL_V1,
            u64::try_from(ANONYMOUS_BALLOT_ENVELOPE_MAX_BYTES_V1 + BALLOT_CONTEXT_MAX_BYTES_V1)
                .expect("small")
        );
        assert_eq!(
            REGISTRATION_VERIFIER_INPUT_BYTES_PER_BLOCK_V1,
            BALLOT_VERIFIER_INPUT_MAX_BYTES_PER_CALL_V1
        );
        assert_eq!(REGISTRATION_RESERVATIONS_PER_BLOCK_V1, 1);
        assert_eq!(
            u32::from(MAX_SEALED_SEATS_V1),
            MAX_PARLIAMENT_BODY_TARGET_SEATS_V1
        );
        assert_eq!(
            u32::from(MIN_SEALED_SEATS_V1),
            MIN_PARLIAMENT_HIDDEN_BALLOT_ANONYMITY_V1
        );
        assert_eq!(MIN_TURNOUT_V1, MIN_SEALED_SEATS_V1);
        // E_wire leaves 1,024 bytes of entrypoint framing around the largest envelope.
        assert_eq!(ANONYMOUS_BALLOT_ENTRYPOINT_WIRE_MAX_BYTES_V1, 263_168);
        assert_eq!(
            ANONYMOUS_BALLOT_ENTRYPOINT_WIRE_MAX_BYTES_V1 - ANONYMOUS_BALLOT_ENVELOPE_MAX_BYTES_V1,
            1_024
        );
    }

    #[test]
    fn the_entrypoint_wire_check_admits_the_cap_and_refuses_one_byte_more() {
        assert_eq!(
            check_anonymous_ballot_entrypoint_wire_len_v1(
                ANONYMOUS_BALLOT_ENTRYPOINT_WIRE_MAX_BYTES_V1
            ),
            Ok(())
        );
        assert_eq!(check_anonymous_ballot_entrypoint_wire_len_v1(0), Ok(()));
        assert_eq!(
            check_anonymous_ballot_entrypoint_wire_len_v1(
                ANONYMOUS_BALLOT_ENTRYPOINT_WIRE_MAX_BYTES_V1 + 1
            ),
            Err(AnonymousBallotCodecErrorV1::TooLarge {
                kind: "anonymous-ballot entrypoint wire",
                actual: 263_169,
                max: 263_168,
            })
        );
    }

    #[test]
    fn a_canonical_envelope_carrier_fits_the_entrypoint_wire_reservation() {
        use norito::codec::Encode as _;
        // The bare carrier of the envelope frame: its length prefix and the exact frame
        // bytes, as the entrypoint will carry it.
        let carrier = CanonicalAnonymousBallotEnvelopeV1::from_envelope(&test_fixtures::envelope(
            BallotChoiceV1::Aye,
            1,
        ))
        .expect("frame");
        let encoded_len = carrier.encode().len();
        let framing = encoded_len - carrier.as_bytes().len();
        assert!(framing > 0);
        assert!(
            encoded_len + 64 <= ANONYMOUS_BALLOT_ENTRYPOINT_WIRE_MAX_BYTES_V1,
            "{encoded_len}"
        );
        // The cap holds for an envelope at its own cap, framing included.
        assert!(
            ANONYMOUS_BALLOT_ENVELOPE_MAX_BYTES_V1 + framing + 64
                <= ANONYMOUS_BALLOT_ENTRYPOINT_WIRE_MAX_BYTES_V1
        );
    }
}
