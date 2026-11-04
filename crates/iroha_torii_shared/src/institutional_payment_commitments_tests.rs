//! Native preimage joins against retained compiled payloads; no finality claim.
use super::*;
use crate::institutional_payment_operations::{
    InstitutionalProposalResolvedV1, PreparedInstitutionalCheckerActionV1,
    ReviewedInstitutionalOriginalV1,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use iroha_data_model::{
    account::address::ChainDiscriminantGuard,
    institutional_fee::institutional_proposal_id_v1,
    isi::institutional_fee::{ApproveInstitutionalPaymentV1, ProposeInstitutionalPaymentV1},
    transaction::{Executable, TransactionBuilder},
};
use iroha_executor_data_model::isi::multisig::MultisigInstructionBox;
use norito::json::Value;
use sha2::{Digest as _, Sha256};

const MAKER: &str = include_str!("../tests/fixtures/institutional_commitments/maker.json");
const CHECKER: &str = include_str!("../tests/fixtures/institutional_commitments/checker.json");

fn fields(mut bytes: &[u8], flags: u8) -> Vec<&[u8]> {
    let mut fields = Vec::new();
    while !bytes.is_empty() {
        let (length, prefix) = norito::core::read_len_from_slice_with_flags(bytes, flags).unwrap();
        let end = prefix.checked_add(length).unwrap();
        fields.push(bytes.get(prefix..end).unwrap());
        bytes = &bytes[end..];
        assert!(fields.len() <= 32);
    }
    fields
}

fn assert_institutional_owner(
    preimages: &InstitutionalCommitmentPreimagesV1,
    network: NetworkId,
    payer: &AccountId,
    nonce: [u8; 32],
    expected: Hash,
) {
    let frame = preimages.institutional_occurrence_frame();
    assert!(frame.len() <= 8 * 1024);
    assert_eq!(
        norito::decode_canonical::<(NetworkId, AccountId, [u8; 32])>(frame).unwrap(),
        (network, payer.clone(), nonce)
    );
    let view = norito::core::from_bytes_view(frame).unwrap();
    let original = fields(view.as_bytes(), view.flags());
    assert_eq!(original.len(), 3);
    assert_eq!(original[0], norito::codec::encode_adaptive(&network));
    assert_eq!(original[1], norito::codec::encode_adaptive(payer));
    assert_eq!(original[2], norito::codec::encode_adaptive(&nonce));
    assert_eq!(
        Hash::new_from_chunks(&[b"iroha.institutional_fee.occurrence.v1\0", frame]),
        expected
    );
    assert_ne!(
        Hash::new_from_chunks(&[b"iroha.institutional_fee.occurrence.v1\0", view.as_bytes()]),
        expected
    );
}

fn assert_cancellation_owners(
    preimages: &InstitutionalCommitmentPreimagesV1,
    network: NetworkId,
    payer: &AccountId,
    nonce: MultisigProposalNonce,
    instructions: &Vec<InstructionBox>,
    expected: (MultisigProposalId, HashOf<Vec<InstructionBox>>),
) {
    let frame = preimages.cancellation_occurrence_frame().unwrap();
    assert!(frame.len() <= 8 * 1024);
    let occurrence = norito::core::from_bytes_view(frame).unwrap();
    let original = fields(occurrence.as_bytes(), occurrence.flags());
    assert_eq!(original.len(), 4);
    assert_eq!(
        original[0],
        norito::codec::encode_adaptive(&"iroha.multisig.proposal-occurrence.v1".to_owned())
    );
    assert_eq!(original[1], norito::codec::encode_adaptive(&network));
    assert_eq!(original[2], norito::codec::encode_adaptive(payer));
    assert_eq!(original[3], norito::codec::encode_adaptive(&nonce));
    assert_eq!(
        Hash::new(occurrence.as_bytes()).as_ref(),
        expected.0.as_ref()
    );
    assert_ne!(Hash::new(frame).as_ref(), expected.0.as_ref());
    let frame = preimages.cancellation_instructions_frame().unwrap();
    assert!(frame.len() <= 8 * 1024);
    assert_eq!(
        &norito::decode_canonical::<Vec<InstructionBox>>(frame).unwrap(),
        instructions
    );
    let vector = norito::core::from_bytes_view(frame).unwrap();
    assert_eq!(
        vector.as_bytes(),
        norito::codec::encode_adaptive(instructions)
    );
    assert_eq!(Hash::new(vector.as_bytes()).as_ref(), expected.1.as_ref());
    assert_ne!(Hash::new(frame).as_ref(), expected.1.as_ref());
}

fn maker_original() -> InstitutionalCommitmentPreimagesV1 {
    assert_eq!(
        hex::encode(Sha256::digest(MAKER.as_bytes())),
        "9f01cc91796e9d52fa7e195d4e16f006b375d340a9874522dfb9216c259b1207"
    );
    let capture: Value = norito::json::from_str(MAKER).unwrap();
    let payload = hex::decode(capture["vectors"][0]["payload_hex"].as_str().unwrap()).unwrap();
    let builder = TransactionBuilder::decode_payload(&payload).unwrap();
    assert_eq!(builder.encode_payload(), payload);
    assert_eq!(
        hex::encode(builder.payload_hash_bytes()),
        capture["vectors"][0]["payload_hash_hex"].as_str().unwrap()
    );
    let Executable::Instructions(instructions) = &builder.payload().instructions else {
        panic!("native maker instruction");
    };
    let propose = instructions[0]
        .as_any()
        .downcast_ref::<ProposeInstitutionalPaymentV1>()
        .unwrap();
    let checker = hex::decode(capture["vectors"][1]["payload_hex"].as_str().unwrap()).unwrap();
    let checker = TransactionBuilder::decode_payload(&checker).unwrap();
    let Executable::Instructions(checker_instructions) = &checker.payload().instructions else {
        panic!("native approve instruction");
    };
    let approved = checker_instructions[0]
        .as_any()
        .downcast_ref::<ApproveInstitutionalPaymentV1>()
        .unwrap();
    assert_eq!(approved.account_id, propose.terms.account_id);
    let frames = InstitutionalCommitmentPreimagesV1::for_institutional(
        &propose.terms.network_id,
        &propose.terms.account_id,
        &propose.proposal_nonce,
        approved.proposal_id,
    )
    .unwrap();
    assert_institutional_owner(
        &frames,
        propose.terms.network_id,
        &propose.terms.account_id,
        propose.proposal_nonce,
        approved.proposal_id,
    );
    assert!(frames.cancellation_occurrence_frame().is_none());
    assert!(frames.cancellation_instructions_frame().is_none());
    frames
}

fn checker_originals() -> Vec<PreparedInstitutionalCheckerActionV1> {
    assert_eq!(
        hex::encode(Sha256::digest(CHECKER.as_bytes())),
        "c18bb4e51c7fbd9d30303e386030f862d4085d00061eb03d1c7b396b1179909c"
    );
    let capture: Value = norito::json::from_str(CHECKER).unwrap();
    let response: InstitutionalProposalResolvedV1 =
        norito::json::from_value(capture["original_response"].clone()).unwrap();
    let cancellation: InstitutionalProposalResolvedV1 =
        norito::json::from_value(capture["cancellation_response"].clone()).unwrap();
    let original = response.proposal.as_ref().unwrap();
    let review = |response: &InstitutionalProposalResolvedV1| {
        ReviewedInstitutionalOriginalV1::from_operational_read(
            response,
            original.terms.network_id,
            &original.terms.account_id,
            original.proposal_id,
            original.terms_hash,
        )
        .unwrap()
    };
    let wrapper = cancellation
        .cancellation
        .as_ref()
        .unwrap()
        .decode_for(original)
        .unwrap();
    let mut prepared = Vec::new();
    for case in capture["cases"].as_array().unwrap() {
        let payload = STANDARD
            .decode(case["payload_base64"].as_str().unwrap())
            .unwrap();
        let builder = TransactionBuilder::decode_payload(&payload).unwrap();
        let transaction = builder.into_payload().unwrap();
        let actor = transaction.authority;
        let now = transaction.creation_time_ms;
        let nonce = transaction.nonce.unwrap();
        let fee = transaction.fee_payment;
        let action = match case["operation"].as_str().unwrap() {
            "approve" => review(&response)
                .prepare_approve(actor, now, nonce, fee)
                .unwrap(),
            "cancel_propose" => {
                let Executable::Instructions(instructions) = transaction.instructions else {
                    panic!("native cancellation proposal");
                };
                let MultisigInstructionBox::Propose(proposed) =
                    MultisigInstructionBox::try_from(&instructions[0]).unwrap()
                else {
                    panic!("native generic proposal");
                };
                review(&response)
                    .prepare_cancel_propose(actor, now, nonce, proposed.proposal_nonce, fee)
                    .unwrap()
            }
            "cancel_approve" => review(&cancellation)
                .prepare_cancel_approve(&wrapper, actor, now, nonce, fee)
                .unwrap(),
            other => panic!("unexpected captured operation {other}"),
        };
        assert_eq!(action.payload(), payload);
        assert_eq!(
            hex::encode(action.signing_message()),
            case["signing_message_hex"].as_str().unwrap()
        );
        assert_eq!(
            hex::encode(action.pipeline_hash().as_ref()),
            case["pipeline_hash_hex"].as_str().unwrap()
        );
        assert_eq!(
            hex::encode(action.proposal_id().as_ref()),
            case["proposal_id_hex"].as_str().unwrap()
        );
        assert_eq!(
            hex::encode(action.terms_hash().as_ref()),
            case["terms_hash_hex"].as_str().unwrap()
        );
        assert_eq!(
            action.expires_at_ms().to_string(),
            case["expires_at_ms"].as_str().unwrap()
        );
        assert_institutional_owner(
            action.commitment_preimages(),
            original.terms.network_id,
            &original.terms.account_id,
            original.proposal_nonce,
            original.proposal_id,
        );
        if let Some(expected) = action.cancellation() {
            assert_eq!(
                expected.0.to_string(),
                case["cancellation"]["proposal_id"].as_str().unwrap()
            );
            assert_eq!(
                hex::encode(expected.1.as_ref()),
                case["cancellation"]["instructions_hash_hex"]
                    .as_str()
                    .unwrap()
            );
            assert_cancellation_owners(
                action.commitment_preimages(),
                original.terms.network_id,
                &original.terms.account_id,
                wrapper.proposal_nonce,
                &wrapper.instructions,
                expected,
            );
        } else {
            assert!(
                action
                    .commitment_preimages()
                    .cancellation_occurrence_frame()
                    .is_none()
            );
            assert!(
                action
                    .commitment_preimages()
                    .cancellation_instructions_frame()
                    .is_none()
            );
        }
        prepared.push(action);
    }
    assert_eq!(prepared.len(), 3);
    assert_eq!(
        prepared[1]
            .commitment_preimages()
            .cancellation_occurrence_frame(),
        prepared[2]
            .commitment_preimages()
            .cancellation_occurrence_frame()
    );
    assert_eq!(
        prepared[1]
            .commitment_preimages()
            .cancellation_instructions_frame(),
        prepared[2]
            .commitment_preimages()
            .cancellation_instructions_frame()
    );
    prepared
}

#[test]
fn commitment_preimages_preserve_retained_native_maker_checker_payloads_and_hashes() {
    let _prefix = ChainDiscriminantGuard::enter(753);
    maker_original();
    checker_originals();
}

#[test]
fn commitment_preimages_refuse_wrong_occurrence_and_vector_before_exposure() {
    let _prefix = ChainDiscriminantGuard::enter(753);
    let capture: Value = norito::json::from_str(CHECKER).unwrap();
    let response: InstitutionalProposalResolvedV1 =
        norito::json::from_value(capture["cancellation_response"].clone()).unwrap();
    let original = response.proposal.as_ref().unwrap();
    let wrapper = response
        .cancellation
        .as_ref()
        .unwrap()
        .decode_for(original)
        .unwrap();
    let network = original.terms.network_id;
    let payer = &original.terms.account_id;
    let nonce = original.proposal_nonce;
    let make = || {
        InstitutionalCommitmentPreimagesV1::for_institutional(
            &network,
            payer,
            &nonce,
            original.proposal_id,
        )
        .unwrap()
    };
    assert!(
        InstitutionalCommitmentPreimagesV1::for_institutional(
            &network,
            payer,
            &nonce,
            Hash::new(b"foreign occurrence")
        )
        .is_err()
    );
    let wrong_nonce = MultisigProposalNonce::new([17; 32]).unwrap();
    let expected = (wrapper.proposal_id, HashOf::new(&wrapper.instructions));
    assert!(
        make()
            .with_cancellation(
                &network,
                payer,
                &wrong_nonce,
                &wrapper.instructions,
                expected.0,
                expected.1
            )
            .is_err()
    );
    let mut changed = wrapper.instructions.clone();
    changed.push(changed[0].clone());
    assert!(
        make()
            .with_cancellation(
                &network,
                payer,
                &wrapper.proposal_nonce,
                &changed,
                expected.0,
                expected.1
            )
            .is_err()
    );
    assert!(
        make()
            .with_cancellation(
                &network,
                payer,
                &wrapper.proposal_nonce,
                &wrapper.instructions,
                expected.0,
                HashOf::from_untyped_unchecked(Hash::new(b"foreign fingerprint"))
            )
            .is_err()
    );
    let original_id = institutional_proposal_id_v1(&network, payer, &nonce).unwrap();
    let original_frame = make().institutional_occurrence_frame().to_vec();
    let mut damaged = original_frame.clone();
    *damaged.last_mut().unwrap() ^= 1;
    assert!(norito::decode_canonical::<(NetworkId, AccountId, [u8; 32])>(&damaged).is_err());
    assert_ne!(
        Hash::new_from_chunks(&[b"iroha.institutional_fee.occurrence.v1\0", &damaged]),
        original_id
    );
    damaged = original_frame;
    damaged.push(0);
    assert!(norito::decode_canonical::<(NetworkId, AccountId, [u8; 32])>(&damaged).is_err());
}

fn captured_frame(frame: &[u8]) -> Value {
    let header = norito::core::Header::read(frame).unwrap();
    let view = norito::core::from_bytes_view(frame).unwrap();
    let schema_hex = hex::encode(header.schema);
    let major = header.major;
    let minor = header.minor;
    let flags = header.flags;
    let frame_base64 = STANDARD.encode(frame);
    let bare_base64 = STANDARD.encode(view.as_bytes());
    norito::json!({
        "schema_hex": schema_hex, "major": major, "minor": minor, "flags": flags,
        "frame_base64": frame_base64, "bare_base64": bare_base64
    })
}

#[test]
#[ignore = "explicit compiled native frame capture; syntax only, not financial qualification"]
fn emit_institutional_commitment_preimage_frames() {
    let _prefix = ChainDiscriminantGuard::enter(753);
    let maker = maker_original();
    let actions = checker_originals();
    let frames = actions[1].commitment_preimages();
    let institutional = captured_frame(maker.institutional_occurrence_frame());
    let cancellation_occurrence = captured_frame(frames.cancellation_occurrence_frame().unwrap());
    let cancellation_instructions =
        captured_frame(frames.cancellation_instructions_frame().unwrap());
    let maker_fixture_sha256 = hex::encode(Sha256::digest(MAKER.as_bytes()));
    let checker_fixture_sha256 = hex::encode(Sha256::digest(CHECKER.as_bytes()));
    let output = norito::json!({
        "schema": "iroha.institutional_payment.commitment_preimages.native_capture.v1",
        "scope": "compiled native frame identities and retained payload/hash equality; no policy, signing permission, custody, finality or monetary execution",
        "maker_fixture_sha256": maker_fixture_sha256,
        "checker_fixture_sha256": checker_fixture_sha256,
        "institutional_occurrence": institutional,
        "cancellation_occurrence": cancellation_occurrence,
        "cancellation_instructions": cancellation_instructions
    });
    println!(
        "INSTITUTIONAL_COMMITMENT_PREIMAGE_FRAMES_V1={}",
        norito::json::to_json(&output).unwrap()
    );
}
