//! Replay Lean's Parliament ballot, validator support, frozen windows and receipt custody decisions.

use std::num::NonZeroU64;

use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair, PublicKey};
use iroha_data_model::{
    NetworkId,
    governance::{
        GovernanceAnchorV1,
        anonymous_ballot::{
            BallotOutcomeV1, ParliamentDecisionRuleV1, RuntimeEnactmentReceiptV1,
            RuntimeEnactmentResultsV1,
        },
        types::{
            GovernanceAttemptId, GovernanceAttemptStatusV1, GovernanceStageV1, ParliamentBody,
            RiskTierV1,
        },
    },
    runtime::{
        definition::SelectionId,
        lifecycle::{
            ChangeSetId, ChangeSetRecordV1, ChangeSetStatusV1, ChangeSetV1, RootScopeV1,
            RuntimeNoticeV1, SignedSupportAttestationV1, SupportAttestationV1, committee_supports,
        },
    },
};
use norito::derive::JsonDeserialize;

#[derive(JsonDeserialize)]
struct Vectors {
    ballots: Vec<Ballot>,
    support: Vec<Support>,
    notices: Vec<Notice>,
    windows: Vec<Window>,
    receipt_traces: Vec<ReceiptTrace>,
}

#[derive(Debug, JsonDeserialize)]
struct Ballot {
    body: String,
    emergency: bool,
    seats: u16,
    aye: u32,
    nay: u32,
    abstain: u32,
    decision: Option<Decision>,
}

#[derive(Debug, PartialEq, Eq, JsonDeserialize)]
struct Decision {
    outcome: String,
    narrow: bool,
}

#[derive(Debug, JsonDeserialize)]
struct Support {
    members: Vec<u8>,
    height: u64,
    witnesses: Vec<Witness>,
    supported: bool,
}

#[derive(Debug, JsonDeserialize)]
struct Witness {
    validator: u8,
    signer: u8,
    change: u8,
    valid_from: u64,
    valid_until: u64,
}

#[derive(Debug, JsonDeserialize)]
struct Notice {
    proposed: u64,
    approved: u64,
    delay: u64,
    cushion: u64,
    now: u64,
    elapsed: bool,
}

#[derive(Debug, JsonDeserialize)]
struct Window {
    effective: u64,
    blocks: NonZeroU64,
    valid_from: u64,
    valid_until: u64,
    end: Option<u64>,
    covers: bool,
}

#[derive(JsonDeserialize)]
struct ReceiptTrace {
    name: String,
    height: u64,
    time: u64,
    steps: Vec<ReceiptStep>,
}

#[derive(Debug, JsonDeserialize)]
struct ReceiptStep {
    attempt: u8,
    height: u64,
    position: u32,
    time: u64,
    status: String,
    accepted: bool,
    held: Vec<u8>,
}

impl ReceiptStep {
    fn receipt(&self) -> RuntimeEnactmentReceiptV1 {
        RuntimeEnactmentReceiptV1 {
            anchor: GovernanceAnchorV1 {
                height: self.height,
                position: self.position,
                timestamp_ms: self.time,
            },
            governance_attempt_id: GovernanceAttemptId::new([self.attempt; 32]),
            status: match self.status.as_str() {
                "enacted" => GovernanceAttemptStatusV1::Enacted,
                "superseded" => GovernanceAttemptStatusV1::Superseded,
                "failed" => GovernanceAttemptStatusV1::ExecutionFailed,
                label => panic!("unknown receipt status {label}"),
            },
            stage: GovernanceStageV1::Enactment,
            attempt_state_digest: [self.attempt; 64].into(),
        }
    }
}

fn vectors() -> Vectors {
    norito::json::from_str(include_str!(
        "../../../formal/lean/vectors/parliament_upgrade.json"
    ))
    .expect("valid Lean conformance vectors")
}

#[test]
fn binding_jury_decisions_match_lean() {
    for case in vectors().ballots {
        let body = match case.body.as_str() {
            "public" => ParliamentBody::RulesCommittee,
            "policy" => ParliamentBody::PolicyJury,
            "confirmation" => ParliamentBody::ConfirmationJury,
            label => panic!("unknown body {label}"),
        };
        let tier = if case.emergency {
            RiskTierV1::Emergency
        } else {
            RiskTierV1::Standard
        };
        let actual = ParliamentDecisionRuleV1::V1
            .decide(body, tier, case.seats, case.aye, case.nay, case.abstain)
            .ok()
            .map(|decision| Decision {
                outcome: match decision.outcome {
                    BallotOutcomeV1::Approved => "approved",
                    BallotOutcomeV1::Rejected => "rejected",
                    BallotOutcomeV1::NoQuorum => "no_quorum",
                }
                .into(),
                narrow: decision.narrow,
            });
        assert_eq!(actual, case.decision, "{case:?}");
    }
}

fn network() -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
        b"parliament upgrade",
    )))
}

fn key(member: u8) -> KeyPair {
    KeyPair::from_seed(vec![member; 32], Algorithm::Ed25519)
}

fn committee(members: &[u8]) -> Vec<PublicKey> {
    members
        .iter()
        .map(|member| key(*member).public_key().clone())
        .collect()
}

impl Witness {
    fn signed(&self) -> SignedSupportAttestationV1 {
        let attestation = SupportAttestationV1 {
            network: network(),
            root: RootScopeV1::Universal,
            change_set: ChangeSetId([self.change; 32]),
            predecessor: SelectionId([2; 32]),
            successor: SelectionId([3; 32]),
            tested_checkpoint: 90,
            valid_from: self.valid_from,
            valid_until: self.valid_until,
            release: [1; 32],
            validator: key(self.validator).public_key().clone(),
        };
        attestation.sign(key(self.signer).private_key()).unwrap()
    }
}

#[test]
fn signed_committee_support_matches_lean() {
    for case in vectors().support {
        let attestations: Vec<_> = case.witnesses.iter().map(Witness::signed).collect();
        assert_eq!(
            committee_supports(
                &committee(&case.members),
                &attestations,
                ChangeSetId([7; 32]),
                case.height
            ),
            case.supported,
            "{case:?}"
        );
    }
}

fn scheduled(effective_height: u64, support_window_blocks: NonZeroU64) -> ChangeSetRecordV1 {
    ChangeSetRecordV1 {
        change_set: ChangeSetV1 {
            network: network(),
            root: RootScopeV1::Universal,
            predecessor: SelectionId([2; 32]),
            successor: SelectionId([3; 32]),
            effective_height,
            publish: Vec::new(),
            transitions: Vec::new(),
            qualification: [0; 32],
        },
        status: ChangeSetStatusV1::Scheduled,
        proposed_ms: 0,
        approved_height: 1,
        approved_ms: 0,
        notice: RuntimeNoticeV1 {
            blocks: 0,
            ms: 0,
            approval_cushion_ms: 0,
        },
        support_window_blocks,
        attestations: Vec::new(),
    }
}

#[test]
fn frozen_notice_matches_lean() {
    for case in vectors().notices {
        let mut record = scheduled(100, NonZeroU64::MIN);
        record.proposed_ms = case.proposed;
        record.approved_ms = case.approved;
        record.notice.ms = case.delay;
        record.notice.approval_cushion_ms = case.cushion;
        assert_eq!(record.notice_elapsed(case.now), case.elapsed, "{case:?}");
    }
}

#[test]
fn checked_window_and_signed_coverage_match_lean() {
    for case in vectors().windows {
        let record = scheduled(case.effective, case.blocks);
        let end = record.support_window_end();
        assert_eq!(end, case.end, "{case:?}");
        let vote = Witness {
            validator: 1,
            signer: 1,
            change: 7,
            valid_from: case.valid_from,
            valid_until: case.valid_until,
        }
        .signed();
        let covers = end.is_some_and(|end| {
            vote.attestation
                .covers(ChangeSetId([7; 32]), case.effective, end)
        });
        assert_eq!(covers, case.covers, "{case:?}");
    }
}

#[test]
fn receipt_custody_matches_lean_at_every_prefix() {
    for trace in vectors().receipt_traces {
        let mut custody = RuntimeEnactmentResultsV1::new(trace.height, trace.time);
        let mut expected = Vec::new();
        for step in trace.steps {
            let receipt = step.receipt();
            // The model uses a fitting length. Check the complete materialized frame for every input.
            assert!(norito::canonical_frame_len(&receipt).unwrap() <= 1024);
            let result = custody.admit(receipt);
            assert_eq!(
                result.is_ok(),
                step.accepted,
                "{}: {step:?}: {result:?}",
                trace.name
            );
            if step.accepted {
                expected.push(receipt);
            }
            // Compare full original receipts even after refusal, as well as Lean's pass-order projection.
            assert_eq!(
                custody.receipts(),
                expected.as_slice(),
                "{}: {step:?}",
                trace.name
            );
            let attempts: Vec<_> = custody
                .receipts()
                .iter()
                .map(|held| held.governance_attempt_id.as_bytes()[0])
                .collect();
            assert_eq!(attempts, step.held, "{}: {step:?}", trace.name);
        }
    }
}
