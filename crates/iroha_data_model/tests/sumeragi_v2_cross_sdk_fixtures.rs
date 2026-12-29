//! Rust-authority checks for shared Sumeragi v2 SDK wire fixtures.

use std::collections::BTreeMap;

use iroha_crypto::HashOf;
use iroha_data_model::block::consensus_v2::*;
use norito::codec::{DecodeAll, Encode};

#[path = "../src/bin/sumeragi_v2_wire_fixtures/common.rs"]
mod fixture_common;

use fixture_common::{context, merge_carrier_qc, peer, qc, round, subject};

const FIXTURES: &str = include_str!("../../../fixtures/sumeragi_v2/wire_v2.tsv");

fn fixture_rows() -> BTreeMap<(String, String), String> {
    FIXTURES
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let mut columns = line.split('\t');
            let kind = columns.next().expect("fixture kind");
            let name = columns.next().expect("fixture name");
            let hex = columns.next().expect("fixture hex");
            let expectation = columns.next().expect("fixture expectation");
            assert!(columns.next().is_none(), "fixture row has extra columns");
            assert!(matches!(expectation, "accept" | "reject"));
            ((kind.to_owned(), name.to_owned()), hex.to_owned())
        })
        .collect()
}

#[test]
fn shared_sdk_accept_fixtures_are_exact_current_rust_encodings() {
    let context = context();
    let prepare = qc(&context, 1, GlobalPhase::Prepare);
    let merge_carrier_prepare = merge_carrier_qc(&context);
    assert_eq!(merge_carrier_prepare.validate(&context), Ok(()));
    let timeout = TimeoutCertificate {
        round: round(&context, 2),
        groups: vec![TimeoutVoteGroup {
            highest_prepare_qc: Some(prepare.clone()),
            signers: vec![0, 1, 2],
            aggregate_signature: vec![0x33; 48],
        }],
    };
    let manifest = PayloadManifest::derive(
        &context,
        round(&context, 1),
        subject(9),
        4,
        &[b"body".to_vec()],
    )
    .expect("derive canonical fixture manifest");
    let body_request = CertifiedBodyRequest {
        round: manifest.round,
        subject: manifest.subject,
        certificate: prepare.clone(),
        requester: context.roster[3].validator.clone(),
        signature: vec![0x44; 48],
    };
    let proposal = Proposal {
        round: manifest.round,
        proposer: 2,
        subject: manifest.subject,
        manifest: manifest.clone(),
        justification: ProposalJustification::Timeout(TimeoutJustification {
            timeout_certificate: timeout.clone(),
            highest_prepare_qc: Some(prepare.clone()),
        }),
        signature: vec![0x55; 48],
    };

    let mut messages = BTreeMap::new();
    let mut insert_message = |name: &str, payload| {
        messages.insert(name.to_owned(), ConsensusMessageV2::new(payload).encode());
    };
    insert_message("proposal", ConsensusMessageV2Payload::Proposal(proposal));
    insert_message(
        "vote",
        ConsensusMessageV2Payload::Vote(Vote {
            round: manifest.round,
            proposal_round: manifest.round,
            phase: GlobalPhase::Prepare,
            subject: manifest.subject,
            execution_commitment: prepare.execution_commitment,
            signer: 0,
            signature: vec![1],
        }),
    );
    insert_message(
        "quorum_certificate",
        ConsensusMessageV2Payload::QuorumCertificate(prepare.clone()),
    );
    insert_message(
        "quorum_certificate_merge_carrier",
        ConsensusMessageV2Payload::QuorumCertificate(merge_carrier_prepare),
    );
    insert_message(
        "timeout_vote",
        ConsensusMessageV2Payload::TimeoutVote(TimeoutVote {
            round: timeout.round,
            highest_prepare_qc: Some(prepare.clone()),
            signer: 0,
            signature: vec![2],
        }),
    );
    insert_message(
        "timeout_certificate",
        ConsensusMessageV2Payload::TimeoutCertificate(timeout.clone()),
    );
    insert_message(
        "payload_manifest",
        ConsensusMessageV2Payload::PayloadManifest(manifest.clone()),
    );
    insert_message(
        "payload_chunk",
        ConsensusMessageV2Payload::PayloadChunk(PayloadChunk {
            manifest_hash: HashOf::new(&manifest),
            index: 0,
            bytes: b"body".to_vec(),
            sender: 0,
            signature: vec![0x66; 48],
        }),
    );
    insert_message(
        "certified_body_request",
        ConsensusMessageV2Payload::CertifiedBodyRequest(body_request.clone()),
    );
    insert_message(
        "certified_body_response",
        ConsensusMessageV2Payload::CertifiedBodyResponse(CertifiedBodyResponse {
            request_hash: HashOf::new(&body_request),
            manifest: manifest.clone(),
            body: b"body".to_vec(),
            responder: 0,
            signature: vec![3],
        }),
    );

    let commit_request = CommitCertificateRequest {
        protocol_version: PROTOCOL_VERSION,
        chain_id: context.chain_id.clone(),
        context_id: context.id(),
        height: context.height,
        requester: peer(99),
        signature: vec![0x81; 48],
    };
    assert_eq!(commit_request.validate(&context), Ok(()));
    let mut reproposal_commit = prepare.clone();
    reproposal_commit.round = round(&context, 9);
    reproposal_commit.proposal_round = reproposal_commit.round;
    reproposal_commit.phase = GlobalPhase::Commit;
    assert_eq!(reproposal_commit.validate(&context), Ok(()));
    assert_eq!(reproposal_commit.proposal_round.view, 9);
    assert_eq!(reproposal_commit.round.view, 9);
    let commit_response = CommitCertificateResponse {
        request_hash: HashOf::new(&commit_request),
        certificate: reproposal_commit.clone(),
        responder: peer(100),
        signature: vec![0x82; 48],
    };
    assert_eq!(
        commit_response.validate_against(&context, &commit_request),
        Ok(())
    );
    insert_message(
        "commit_certificate_request",
        ConsensusMessageV2Payload::CommitCertificateRequest(commit_request.clone()),
    );
    insert_message(
        "commit_vote_reproposal",
        ConsensusMessageV2Payload::Vote(Vote {
            round: reproposal_commit.round,
            proposal_round: reproposal_commit.proposal_round,
            phase: GlobalPhase::Commit,
            subject: reproposal_commit.subject,
            execution_commitment: reproposal_commit.execution_commitment,
            signer: 0,
            signature: vec![0x7A],
        }),
    );
    insert_message(
        "commit_quorum_certificate_reproposal",
        ConsensusMessageV2Payload::QuorumCertificate(reproposal_commit),
    );
    insert_message(
        "commit_certificate_response",
        ConsensusMessageV2Payload::CommitCertificateResponse(commit_response.clone()),
    );

    let status = fixture_common::status(&context, &prepare, &timeout);
    status
        .validate()
        .expect("canonical status fixture is valid");

    let rows = fixture_rows();
    let accepted_names = rows
        .keys()
        .filter_map(|(kind, name)| (kind == "message").then_some(name.clone()))
        .collect::<Vec<_>>();
    assert_eq!(accepted_names, messages.keys().cloned().collect::<Vec<_>>());
    for (name, encoded) in messages {
        assert_eq!(
            rows.get(&("message".to_owned(), name.clone())),
            Some(&hex::encode(encoded)),
            "stale Rust-authority fixture for {name}"
        );
    }
    assert_eq!(
        rows.get(&("status".to_owned(), "compact".to_owned())),
        Some(&hex::encode(status.encode()))
    );
    assert_eq!(
        rows.get(&(
            "preimage".to_owned(),
            "commit_certificate_request".to_owned()
        )),
        Some(&hex::encode(commit_request.signature_preimage()))
    );
    assert_eq!(
        rows.get(&(
            "preimage".to_owned(),
            "commit_certificate_response".to_owned()
        )),
        Some(&hex::encode(commit_response.signature_preimage()))
    );
}

#[test]
fn shared_sdk_negative_fixtures_fail_rust_structure_or_protocol_validation() {
    let context = context();
    let rows = fixture_rows();
    let decode = |kind: &str, name: &str| {
        let encoded = rows
            .get(&(kind.to_owned(), name.to_owned()))
            .unwrap_or_else(|| panic!("missing {kind}/{name} fixture"));
        let bytes = hex::decode(encoded).expect("fixture is valid hex");
        let mut cursor = bytes.as_slice();
        ConsensusMessageV2::decode_all(&mut cursor)
    };

    for name in [
        "truncated",
        "trailing_byte",
        "retired_zero_prepare_tag",
        "unknown_payload_tag",
        "commit_request_truncated_signature",
        "commit_response_truncated_signature",
        "commit_request_invalid_chain_utf8",
        "execution_commitment_missing_merge_carrier_field",
    ] {
        assert!(
            decode("negative_message", name).is_err(),
            "{name} unexpectedly decoded as canonical Rust wire"
        );
    }

    let wrong_version = decode("negative_message", "wrong_protocol_version")
        .expect("wrong outer version is structurally decodable");
    assert!(wrong_version.validate_version().is_err());

    let noncanonical = decode("negative_message", "noncanonical_signers")
        .expect("noncanonical signer order is structurally decodable");
    let ConsensusMessageV2Payload::QuorumCertificate(certificate) = noncanonical.payload else {
        panic!("noncanonical signer fixture used the wrong payload")
    };
    assert!(certificate.validate(&context).is_err());

    let merge_carrier_wrong_version = decode(
        "negative_message",
        "execution_commitment_merge_carrier_wrong_version",
    )
    .expect("wrong merge-carrier version is structurally decodable");
    let ConsensusMessageV2Payload::QuorumCertificate(certificate) =
        merge_carrier_wrong_version.payload
    else {
        panic!("wrong merge-carrier version fixture used the wrong payload")
    };
    assert!(certificate.validate(&context).is_err());

    let overlapping = decode("negative_message", "overlapping_timeout_groups")
        .expect("overlapping groups are structurally decodable");
    let ConsensusMessageV2Payload::TimeoutCertificate(certificate) = overlapping.payload else {
        panic!("overlapping group fixture used the wrong payload")
    };
    assert!(certificate.validate(&context).is_err());

    for name in [
        "commit_request_wrong_nested_protocol",
        "commit_request_empty_signature",
    ] {
        let message =
            decode("negative_message", name).expect("invalid request is structurally decodable");
        let ConsensusMessageV2Payload::CommitCertificateRequest(request) = message.payload else {
            panic!("{name} used the wrong payload")
        };
        assert!(
            request.validate(&context).is_err(),
            "{name} passed validation"
        );
    }

    for name in [
        "commit_response_empty_signature",
        "commit_response_prepare_certificate",
    ] {
        let message =
            decode("negative_message", name).expect("invalid response is structurally decodable");
        let ConsensusMessageV2Payload::CommitCertificateResponse(response) = message.payload else {
            panic!("{name} used the wrong payload")
        };
        assert!(
            response.validate(&context).is_err(),
            "{name} passed validation"
        );
    }

    for name in [
        "commit_vote_split_round",
        "commit_quorum_certificate_split_round",
    ] {
        let message = decode("negative_message", name)
            .expect("split-round evidence is structurally decodable");
        let rejected = match message.payload {
            ConsensusMessageV2Payload::Vote(vote) => vote.validate(&context).is_err(),
            ConsensusMessageV2Payload::QuorumCertificate(certificate) => {
                certificate.validate(&context).is_err()
            }
            _ => panic!("{name} used the wrong payload"),
        };
        assert!(rejected, "{name} passed same-round validation");
    }

    let canonical_request =
        decode("message", "commit_certificate_request").expect("canonical request decodes");
    let ConsensusMessageV2Payload::CommitCertificateRequest(canonical_request) =
        canonical_request.payload
    else {
        panic!("canonical request fixture used the wrong payload")
    };
    for name in [
        "commit_response_wrong_request_hash",
        "commit_response_wrong_context",
        "commit_response_wrong_height",
    ] {
        let message =
            decode("negative_binding", name).expect("binding corruption is structurally decodable");
        let ConsensusMessageV2Payload::CommitCertificateResponse(response) = message.payload else {
            panic!("{name} used the wrong payload")
        };
        assert!(
            response
                .validate_against(&context, &canonical_request)
                .is_err(),
            "{name} passed exact-request validation"
        );
    }

    for name in ["wrong_protocol_version", "truncated"] {
        let encoded = rows
            .get(&("negative_status".to_owned(), name.to_owned()))
            .expect("negative status fixture");
        let bytes = hex::decode(encoded).expect("status fixture is valid hex");
        let mut cursor = bytes.as_slice();
        let decoded = SumeragiV2Status::decode_all(&mut cursor);
        if name == "truncated" {
            assert!(decoded.is_err());
        } else {
            let status = decoded.expect("wrong status version is structurally decodable");
            assert_ne!(status.protocol_version, PROTOCOL_VERSION);
        }
    }
}
