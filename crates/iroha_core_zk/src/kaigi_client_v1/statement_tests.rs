use super::*;
use crate::kaigi_client_v1::{KaigiClientErrorCodeV1 as Code, kaigi_verifying_key_hashes_v1};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use iroha_crypto::{Algorithm, HashOf, KeyPair};
use iroha_data_model::{
    isi::{
        InstructionBox,
        kaigi::{CreateKaigi, EndKaigi, JoinKaigi, LeaveKaigi, RecordKaigiUsage},
    },
    kaigi::{KAIGI_STALE_ROSTER_ROOT_ERROR_V1, KAIGI_STALE_USAGE_CONTEXT_ERROR_V1, KaigiRecord},
};
use norito::json::Value;

fn account(seed: u8) -> AccountId {
    AccountId::new(
        KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
            .public_key()
            .clone(),
    )
}

fn statement(action: KaigiStatementActionV1) -> KaigiStatementV1 {
    KaigiStatementV1 {
        network_id: NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
            [7; 32],
        ))),
        call_id: norito::json::from_str(
            r#"{"domain_id":"kaigi.universal","call_name":"client-proof"}"#,
        )
        .unwrap(),
        host_id: account(1),
        action,
    }
}

fn blinding(seed: u8) -> [u8; 32] {
    let mut bytes = [0; 32];
    bytes[0] = seed;
    bytes
}

fn derive(
    statement: &KaigiStatementV1,
    seed: u8,
) -> Result<KaigiStatementOutputsV1, KaigiClientErrorV1> {
    derive_kaigi_statement_v1(
        statement,
        &take_kaigi_blinding_v1(&mut blinding(seed)).unwrap(),
    )
}

fn fixture() -> Value {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/kaigi/private_proofs_v1.json"
    );
    norito::json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_else(|| panic!("{key}"))
}

fn base64(value: &Value, key: &str) -> Vec<u8> {
    BASE64.decode(text(value, key)).unwrap()
}

fn hexadecimal(value: &Value, key: &str) -> Vec<u8> {
    hex::decode(text(value, key)).unwrap()
}

#[test]
fn every_action_has_one_canonical_bounded_frame_with_a_stable_tag() {
    let scalar = KaigiAuthorizationScalarV1::from_le_bytes([5; 32]).unwrap();
    let authorization_root = KaigiRecord::compute_roster_root(&[]);
    for (tag, action) in [
        KaigiStatementActionV1::HostCreate,
        KaigiStatementActionV1::Join {
            subject_id: account(2),
            participation_sequence: 1,
        },
        KaigiStatementActionV1::Leave {
            subject_id: account(2),
            participation_sequence: 1,
            active_commitment: scalar,
        },
        KaigiStatementActionV1::HostEnd {
            authorization_root,
            host_commitment: scalar,
        },
        KaigiStatementActionV1::Usage {
            authorization_root,
            segment_index: 0,
            duration_ms: 1,
            billed_gas: 0,
            host_commitment: scalar,
        },
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(norito::codec::encode_adaptive(&action)[0] as usize, tag);
        let statement = statement(action);
        let frame = statement.to_frame().unwrap();
        assert!(frame.len() <= KAIGI_STATEMENT_MAX_BYTES_V1);
        assert_eq!(KaigiStatementV1::from_frame(&frame).unwrap(), statement);
        for altered in [&frame[..frame.len() - 1], &[&frame[..], &[0]].concat()] {
            let error = KaigiStatementV1::from_frame(altered).unwrap_err();
            assert_eq!(error.code(), Code::InvalidStatement);
        }
    }
    for size in [0, KAIGI_STATEMENT_MAX_BYTES_V1 + 1] {
        let error = KaigiStatementV1::from_frame(&vec![0; size]).unwrap_err();
        assert_eq!(error.code(), Code::InvalidInput);
    }
}

#[test]
fn outputs_track_the_original_identity_and_reject_a_foreign_opening() {
    let join = statement(KaigiStatementActionV1::Join {
        subject_id: account(2),
        participation_sequence: 1,
    });
    let joined = derive(&join, 9).unwrap();
    let leave = statement(KaigiStatementActionV1::Leave {
        subject_id: account(2),
        participation_sequence: 1,
        active_commitment: joined.commitment,
    });
    let left = derive(&leave, 9).unwrap();
    assert_eq!(left.commitment, joined.commitment);
    assert_ne!(left.nullifier, joined.nullifier);
    assert_ne!(left.pre_roster_root, joined.pre_roster_root);

    let created = derive(&statement(KaigiStatementActionV1::HostCreate), 9).unwrap();
    let empty = KaigiRecord::compute_roster_root(&[]);
    assert_eq!(created.pre_roster_root, empty);
    let end = statement(KaigiStatementActionV1::HostEnd {
        authorization_root: empty,
        host_commitment: created.commitment,
    });
    let usage = statement(KaigiStatementActionV1::Usage {
        authorization_root: empty,
        segment_index: 0,
        duration_ms: 1_200,
        billed_gas: 345,
        host_commitment: created.commitment,
    });
    assert_eq!(derive(&usage, 9).unwrap().commitment, created.commitment);
    for (statement, name) in [
        (&leave, "activeCommitment"),
        (&end, "hostCommitment"),
        (&usage, "hostCommitment"),
    ] {
        let error = derive(statement, 10).unwrap_err();
        assert_eq!(error.code(), Code::BlindingMismatch);
        assert!(error.to_string().contains(name));
    }
}

#[test]
fn byte_calls_clear_the_blinding_on_success_and_on_every_refusal() {
    let frame = statement(KaigiStatementActionV1::HostCreate)
        .to_frame()
        .unwrap();
    let mut secret = blinding(9);
    let outputs = derive_kaigi_outputs_bytes_v1(&frame, &mut secret).unwrap();
    assert_eq!(secret, [0; 32]);
    assert_eq!(
        KaigiStatementOutputsV1::from_bytes(&outputs)
            .unwrap()
            .to_bytes(),
        outputs
    );
    for call in [
        |frame: &[u8], secret: &mut [u8]| derive_kaigi_outputs_bytes_v1(frame, secret).map(drop),
        |frame: &[u8], secret: &mut [u8]| prove_kaigi_artifacts_bytes_v1(frame, secret).map(drop),
    ] {
        let mut secret = blinding(9);
        assert_eq!(
            call(&frame[1..], &mut secret).unwrap_err().code(),
            Code::InvalidStatement
        );
        assert_eq!(secret, [0; 32]);
        let mut short = [9; 31];
        assert_eq!(
            call(&frame, &mut short).unwrap_err().code(),
            Code::InvalidInput
        );
        assert_eq!(short, [0; 31]);
    }
}

#[test]
fn artifact_framing_is_bounded_and_canonical() {
    let outputs = derive(&statement(KaigiStatementActionV1::HostCreate), 9).unwrap();
    let artifacts = KaigiStatementArtifactsV1 {
        outputs,
        proof: vec![1, 2, 3],
    };
    let bytes = artifacts.to_bytes();
    assert_eq!(bytes.len(), KAIGI_OUTPUTS_BYTES_V1 + 3);
    assert_eq!(
        KaigiStatementArtifactsV1::from_bytes(&bytes).unwrap(),
        artifacts
    );
    let mut scalar = bytes.clone();
    scalar[..32].fill(0xff);
    let mut unmarked = bytes.clone();
    unmarked[95] &= 0xfe;
    let mut oversized = bytes.clone();
    oversized.resize(KAIGI_ARTIFACTS_MAX_BYTES_V1 + 1, 0);
    for altered in [&bytes[..95], &bytes[..96], &scalar, &unmarked, &oversized] {
        let error = KaigiStatementArtifactsV1::from_bytes(altered).unwrap_err();
        assert_eq!(error.code(), Code::ProofRejected);
    }
}

#[test]
fn a_fresh_proof_verifies_only_under_its_statement_and_pinned_key() {
    let [authorization, usage] = kaigi_verifying_key_hashes_v1().unwrap();
    let join = |participation_sequence| {
        statement(KaigiStatementActionV1::Join {
            subject_id: account(2),
            participation_sequence,
        })
        .to_frame()
        .unwrap()
    };
    let mut secret = blinding(9);
    let artifacts = prove_kaigi_artifacts_bytes_v1(&join(1), &mut secret).unwrap();
    assert_eq!(secret, [0; 32]);
    verify_kaigi_artifacts_bytes_v1(&join(1), &artifacts, &authorization).unwrap();
    for (frame, key, code) in [
        (join(2), &authorization[..], Code::ProofRejected),
        (join(1), &usage[..], Code::KeyMismatch),
        (join(1), &authorization[..31], Code::InvalidInput),
    ] {
        let error = verify_kaigi_artifacts_bytes_v1(&frame, &artifacts, key).unwrap_err();
        assert_eq!(error.code(), code);
    }
}

#[test]
fn shared_fixture_cases_match_the_canonical_derivation_and_instructions() {
    let fixture = fixture();
    let keys = kaigi_verifying_key_hashes_v1().unwrap();
    assert_eq!(hexadecimal(&fixture, "authorization_key_hash"), keys[0]);
    assert_eq!(hexadecimal(&fixture, "usage_key_hash"), keys[1]);
    assert_eq!(
        text(&fixture, "stale_roster_root_error"),
        KAIGI_STALE_ROSTER_ROOT_ERROR_V1
    );
    assert_eq!(
        text(&fixture, "stale_usage_context_error"),
        KAIGI_STALE_USAGE_CONTEXT_ERROR_V1
    );
    let cases = fixture["cases"].as_array().unwrap();
    assert_eq!(
        cases
            .iter()
            .map(|case| text(case, "name"))
            .collect::<Vec<_>>(),
        ["create", "join", "leave", "end", "usage"]
    );
    for case in cases {
        let name = text(case, "name");
        let frame = base64(case, "statement");
        let secret = match name {
            "join" | "leave" => "participant_blinding",
            _ => "host_blinding",
        };
        let outputs =
            derive_kaigi_outputs_bytes_v1(&frame, &mut hexadecimal(&fixture, secret)).unwrap();
        let expected = ["commitment", "nullifier", "pre_roster_root"]
            .map(|key| hexadecimal(case, key))
            .concat();
        assert_eq!(outputs.as_slice(), expected);
        let proof = base64(case, "proof");
        verify_kaigi_artifacts_bytes_v1(
            &frame,
            &[expected, proof.clone()].concat(),
            &keys[usize::from(name == "usage")],
        )
        .unwrap();
        let instruction: InstructionBox =
            norito::decode_from_bytes(&base64(case, "instruction")).unwrap();
        let any = instruction.as_any();
        let carried = match name {
            "create" => any.downcast_ref::<CreateKaigi>().unwrap().proof.clone(),
            "join" => any.downcast_ref::<JoinKaigi>().unwrap().proof.clone(),
            "leave" => any.downcast_ref::<LeaveKaigi>().unwrap().proof.clone(),
            "end" => any.downcast_ref::<EndKaigi>().unwrap().proof.clone(),
            _ => any
                .downcast_ref::<RecordKaigiUsage>()
                .unwrap()
                .proof
                .clone(),
        };
        assert_eq!(carried, Some(proof));
    }
}

#[test]
fn every_shared_fixture_negative_is_refused_with_its_stable_code() {
    let fixture = fixture();
    let cases = fixture["cases"].as_array().unwrap();
    let negatives = fixture["negatives"].as_array().unwrap();
    assert!(negatives.len() >= 40);
    for negative in negatives {
        let name = text(negative, "case");
        let case = cases
            .iter()
            .find(|case| text(case, "name") == name)
            .unwrap();
        let part = |key: &str, original: Vec<u8>| {
            if negative[key].is_null() {
                original
            } else {
                base64(negative, key)
            }
        };
        let statement = part("statement", base64(case, "statement"));
        let outputs = part(
            "outputs",
            ["commitment", "nullifier", "pre_roster_root"]
                .map(|key| hexadecimal(case, key))
                .concat(),
        );
        let proof = part("proof", base64(case, "proof"));
        let pinned = if name == "usage" {
            "usage_key_hash"
        } else {
            "authorization_key_hash"
        };
        let key = part("key_hash", hexadecimal(&fixture, pinned));
        let error = verify_kaigi_artifacts_bytes_v1(&statement, &[outputs, proof].concat(), &key)
            .unwrap_err();
        assert_eq!(
            i64::from(error.code() as i32),
            negative["code"].as_i64().unwrap(),
            "{name}/{}: {error}",
            text(negative, "name")
        );
    }
}
