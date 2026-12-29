//! Strict JSON coverage for citizenship, citizen referenda and Parliament lifecycle instructions.

use iroha_crypto::{Algorithm, Hash, KeyPair};
use iroha_data_model::{
    account::AccountId,
    governance::{
        anonymous_ballot::{
            AnonymousParliamentTransitionV1, CredentialCommitmentV1, CredentialRegistrationV1,
            RegistrationAuthorizationV1, RegistrationProofBytesV1,
        },
        types::{BallotAttemptId, BodyElectionAttemptId, GovernanceAttemptId, ParliamentBody},
    },
    isi::{
        framed_instruction_payload,
        governance::{
            ParliamentInvitationDecisionV1, ParliamentLifecycleTransitionV1,
            ParliamentRecordBallotDropoutV1, ParliamentRecordInvitationResponseV1,
        },
    },
};

use super::*;
use crate::{
    decode_instruction_frame, encode_instruction_frame, instruction_json_from_wire_pair,
    instruction_to_json_value, value_to_instruction,
};

const PREFIX: u16 = 753;

fn member_transitions() -> Value {
    json::from_slice(include_bytes!(
        "../../../fixtures/governance/parliament_member_transitions_v1.json"
    ))
    .expect("shared member-transition fixture")
}

fn accept(body: ParliamentBody) -> SubmitAnonymousParliamentTransitionV1 {
    SubmitAnonymousParliamentTransitionV1 {
        governance_attempt_id: GovernanceAttemptId::new([1; 32]),
        transition: AnonymousParliamentTransitionV1::RecordInvitationResponse(
            ParliamentRecordInvitationResponseV1 {
                election_attempt_id: BodyElectionAttemptId::new([2; 32]),
                body,
                decision: ParliamentInvitationDecisionV1::Accept,
            },
        ),
    }
}

// Structural fixture. Only Core can verify a registration against an open election.
fn registration() -> RegisterParliamentCredentialV1 {
    RegisterParliamentCredentialV1 {
        governance_attempt_id: GovernanceAttemptId::new([1; 32]),
        election_attempt_id: BodyElectionAttemptId::new([2; 32]),
        registration: CredentialRegistrationV1 {
            commitment: CredentialCommitmentV1::new([3; 128]),
            authorization: RegistrationAuthorizationV1::new([4; 64]),
            proof: RegistrationProofBytesV1::new(vec![5; 160_148]).unwrap(),
        },
    }
}

fn instructions() -> Vec<(&'static str, InstructionBox)> {
    let owner = AccountId::new(
        KeyPair::try_from_seed(vec![0x41; 32], Algorithm::Ed25519)
            .expect("test key")
            .public_key()
            .clone(),
    );
    let referendum = |details_digest| CreateCitizenReferendumV1 {
        referendum_id: "park-lights.2026".to_owned(),
        title: "Park lights".to_owned(),
        question: "Keep the lights on\nuntil midnight?".to_owned(),
        details_digest,
        start_height: 10,
        end_height: u64::MAX,
    };
    vec![
        (
            "SubmitAnonymousParliamentTransitionV1",
            accept(ParliamentBody::RulesCommittee).into(),
        ),
        ("RegisterParliamentCredentialV1", registration().into()),
        ("UnregisterCitizen", UnregisterCitizen { owner }.into()),
        ("CreateCitizenReferendumV1", referendum(None).into()),
        (
            "CreateCitizenReferendumV1",
            referendum(Some(Hash::new(b"details"))).into(),
        ),
        (
            "SubmitParliamentLifecycleTransitionV1",
            SubmitParliamentLifecycleTransitionV1 {
                governance_attempt_id: GovernanceAttemptId::new([0x33; 32]),
                transition: ParliamentLifecycleTransitionV1::RecordBallotDropout(
                    ParliamentRecordBallotDropoutV1 {
                        ballot_attempt_id: BallotAttemptId::new([0x34; 32]),
                    },
                ),
            }
            .into(),
        ),
    ]
}

#[test]
fn every_envelope_round_trips_through_json_and_frames() {
    for (name, native) in instructions() {
        let value = instruction_to_json_value(&native).expect("render");
        let fields = value.as_object().expect("envelope");
        assert_eq!(
            fields.keys().map(String::as_str).collect::<Vec<_>>(),
            [name]
        );
        let (wire, payload) = framed_instruction_payload(&native).expect("draft");
        assert_eq!(
            instruction_json_from_wire_pair(wire, &payload).expect("draft JSON"),
            value
        );
        assert_eq!(value_to_instruction(value.clone()).expect("parse"), native);
        let text = json::to_json(&value).expect("text");
        let frame = encode_instruction_frame(&text, PREFIX).expect("frame");
        assert_eq!(
            frame,
            norito::encode_canonical(&native).expect("native frame")
        );
        let decoded = decode_instruction_frame(&frame, PREFIX).expect("decode");
        assert_eq!(
            json::from_json::<Value>(&decoded).expect("decoded JSON"),
            value
        );
    }
}

#[test]
fn unknown_missing_and_mistyped_fields_are_refused() {
    for (name, native) in instructions() {
        let value = instruction_to_json_value(&native).expect("render");
        let payload = value[name].as_object().expect("payload").clone();
        let admitted = |payload: json::Map| {
            value_to_instruction(crate::instruction_envelope(name, Value::Object(payload))).is_ok()
        };
        assert!(admitted(payload.clone()));

        let mut unknown = payload.clone();
        unknown.insert("unexpected".to_owned(), Value::Bool(true));
        assert!(!admitted(unknown), "{name}: unknown field");
        for field in payload.keys() {
            let mut missing = payload.clone();
            missing.remove(field);
            assert!(!admitted(missing), "{name}: missing {field}");
            let mut mistyped = payload.clone();
            mistyped.insert(field.clone(), Value::Bool(true));
            assert!(!admitted(mistyped), "{name}: mistyped {field}");
        }

        let mut mixed = value.as_object().expect("envelope").clone();
        mixed.insert("Extra".to_owned(), Value::Null);
        assert!(
            value_to_instruction(Value::Object(mixed)).is_err(),
            "{name}"
        );
    }
}

#[test]
fn rules_that_need_no_ledger_state_are_checked_at_admission() {
    let refused = |name: &str, native: InstructionBox, reason: &str| {
        let value = instruction_to_json_value(&native).expect("render");
        let error = value_to_instruction(value).expect_err(name).to_string();
        assert!(error.contains(reason), "{name}: {error}");
    };
    refused(
        "direct jury acceptance",
        accept(ParliamentBody::PolicyJury).into(),
        "registering its credential",
    );
    refused(
        "missing attempt",
        RegisterParliamentCredentialV1 {
            governance_attempt_id: GovernanceAttemptId::new([0; 32]),
            ..registration()
        }
        .into(),
        "governance attempt id must be non-zero",
    );
    refused(
        "missing election",
        RegisterParliamentCredentialV1 {
            election_attempt_id: BodyElectionAttemptId::new([0; 32]),
            ..registration()
        }
        .into(),
        "body election attempt id must be non-zero",
    );
    let referendum = |referendum_id: &str, title: &str| CreateCitizenReferendumV1 {
        referendum_id: referendum_id.to_owned(),
        title: title.to_owned(),
        question: "On?".to_owned(),
        details_digest: None,
        start_height: 1,
        end_height: 2,
    };
    refused(
        "proposal alias",
        referendum(&"ab".repeat(32), "Lights").into(),
        "shape of a proposal identifier",
    );
    refused(
        "two-line title",
        referendum("lights", "a\nb").into(),
        "control or text-direction characters",
    );
    refused(
        "inert attempt",
        SubmitParliamentLifecycleTransitionV1 {
            governance_attempt_id: GovernanceAttemptId::new([0; 32]),
            transition: ParliamentLifecycleTransitionV1::CompleteQualification,
        }
        .into(),
        "governance attempt id must be non-zero",
    );
}

/// The SDK's citizenship, referendum and court builders write exactly the JSON that this codec
/// decodes and writes back (`citizenAndCourtInstructions.test.js`).
#[test]
fn every_citizen_and_court_builder_writes_canonical_instruction_json() {
    /// Account prefix of the fixture's literals.
    const FIXTURE_PREFIX: u16 = 369;
    let fixture: Value = json::from_slice(include_bytes!(
        "../../../fixtures/governance/citizen_and_court_instructions_v1.json"
    ))
    .expect("shared instruction fixture");
    let cases = fixture["cases"].as_array().expect("cases");
    assert_eq!(cases.len(), 13);
    for case in cases {
        let instruction = &case["instruction"];
        let text = json::to_json(instruction).expect("text");
        let frame = encode_instruction_frame(&text, FIXTURE_PREFIX)
            .unwrap_or_else(|error| panic!("{text}: {error}"));
        let decoded = decode_instruction_frame(&frame, FIXTURE_PREFIX).expect("decode");
        assert_eq!(
            &json::from_json::<Value>(&decoded).expect("decoded JSON"),
            instruction
        );
    }
}

/// The fixture binds three independent producers: this codec, the SDK builder
/// (`parliamentMemberTransition.test.js`) and Torii's transition draft (`gov/tests.rs`).
#[test]
fn member_transition_json_yields_the_frame_that_torii_drafts() {
    let fixture = member_transitions();
    let wire_id = fixture["wire_id"].as_str().expect("wire ID");
    assert_eq!(wire_id, SubmitParliamentLifecycleTransitionV1::WIRE_ID);
    let cases = fixture["cases"].as_array().expect("cases");
    let mut kinds = Vec::new();
    let mut frames = Vec::new();
    for case in cases {
        let name = case["name"].as_str().expect("case name");
        let instruction = value_to_instruction(case["instruction"].clone())
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        let (framed_id, framed) = framed_instruction_payload(&instruction).expect("framed pair");
        assert_eq!(framed_id, wire_id, "{name}");
        assert_eq!(
            instruction_json_from_wire_pair(wire_id, &framed).expect("wire pair"),
            case["instruction"],
            "{name}"
        );
        frames.push((name, hex::encode(framed)));
        kinds.push(case["transition"]["transition"].as_str().expect("kind"));
    }
    let expected: Vec<_> = cases
        .iter()
        .map(|case| {
            (
                case["name"].as_str().expect("case name"),
                case["payload_hex"].as_str().expect("payload").to_owned(),
            )
        })
        .collect();
    assert_eq!(frames, expected);
    kinds.dedup();
    assert_eq!(
        kinds,
        [
            "RecordInvitationResponse",
            "RecordAttemptAbsence",
            "EndorsePublicFinding"
        ]
    );
}
