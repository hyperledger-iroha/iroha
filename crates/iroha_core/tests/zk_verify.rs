#![doc = "ZK attachment pre-verify wiring tests (dedup and basic sanity)."]
#![allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]
#![cfg(feature = "zk-tests")]
//! ZK attachment pre-verify wiring tests (dedup and basic sanity).
#![cfg(feature = "zk-preverify")]

use iroha_core::{
    executor::Executor,
    kura::Kura,
    query::store::LiveQueryStore,
    state::{State, WorldReadOnly},
    zk::test_utils::{FixtureEnvelope, halo2_fixture_envelope},
};
use iroha_data_model::{
    ValidationFail,
    confidential::ConfidentialStatus,
    isi::error::{InstructionExecutionError, InvalidParameterError},
    prelude::*,
    proof::{ProofAttachment, ProofAttachmentList, ProofBox, VerifyingKeyId, VerifyingKeyRecord},
    zk::BackendTag,
};
use iroha_test_samples::ALICE_ID;
use mv::storage::StorageReadOnly;
use nonzero_ext::nonzero;

#[path = "common/world_fixture.rs"]
mod test_world;

const TINY_ADD_CIRCUIT_ID: &str = "halo2/ipa:tiny-add-public";

fn bound_halo2_fixture() -> FixtureEnvelope {
    let seed = halo2_fixture_envelope(TINY_ADD_CIRCUIT_ID, [0; 32]);
    let vk_hash = seed.vk_hash("halo2/ipa").expect("fixture verifying key");
    halo2_fixture_envelope(TINY_ADD_CIRCUIT_ID, vk_hash)
}
const UNSUPPORTED_PROTOCOL_ATTACHMENT_BACKENDS: &[&str] = &[
    "halo2/ipa/orchard",
    "stark/fri/miden",
    "anonymous-pgc",
    "verange",
    "zk-ams",
    "zk-x509",
    "sis-hints-anoncred-pq-v0",
    "sis-with-hints",
    "pq-masp-stark-fri",
];

const PRODUCTION_CLAIM_ATTACHMENT_BACKENDS: &[&str] = &[
    "halo2/ipa:production-ready",
    "halo2/ipa:claimed-production",
    "halo2/ipa:mainnet-ready",
    "halo2/ipa:release-ready",
    "halo2/ipa:certified-mainnet",
    "halo2/ipa:third-party-audited",
    "stark/fri/audit-signoff",
    "stark/fri/externally-audited",
    "stark/fri/boi-audited",
    "stark/fri/external-security-review",
    "stark/fri/security-review-passed",
    "stark/fri/S.e.c.u.r.i.t.yReviewPassed",
    "stark/fri/s.e.c.u.r.i.t.y-review-passed",
    "stark/fri/s-e-c-u-r-i-t-y-a-u-d-i-t-e-d",
    "stark/fri/a-u-d-i-t-c-l-a-i-m",
];

fn build_vk_record(
    vk_box: iroha_data_model::proof::VerifyingKeyBox,
    schema_hash: [u8; 32],
) -> VerifyingKeyRecord {
    let commitment = iroha_core::zk::hash_vk(&vk_box);
    let mut record = VerifyingKeyRecord::new_with_owner(
        1,
        TINY_ADD_CIRCUIT_ID,
        None,
        "core",
        BackendTag::Halo2IpaPasta,
        "pallas",
        schema_hash,
        commitment,
    );
    record.vk_len = vk_box.bytes.len() as u32;
    record.status = ConfidentialStatus::Active;
    record.key = Some(vk_box);
    record.gas_schedule_id = Some("halo2_default".into());
    record
}

fn signed_empty_tx_with_attachments(
    network_id: NetworkId,
    attachments: iroha_data_model::proof::ProofAttachmentList,
) -> SignedTransaction {
    TransactionBuilder::new(
        network_id,
        ALICE_ID.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_executable(Executable::Instructions(
        Vec::<InstructionBox>::new().into(),
    ))
    .with_attachments(attachments)
    .sign(iroha_test_samples::ALICE_KEYPAIR.private_key())
}

fn bounded_proof_attachments(attachments: Vec<ProofAttachment>) -> ProofAttachmentList {
    ProofAttachmentList::try_from(attachments)
        .expect("test attachment set is a valid bounded proof list")
}

fn grant_vk_management(
    exec: &Executor,
    stx: &mut iroha_core::state::StateTransaction<'_, '_>,
    authority: &AccountId,
) {
    let permission = iroha_data_model::permission::Permission::new(
        "CanManageVerifyingKeys".parse().expect("permission name"),
        iroha_primitives::json::Json::new(()),
    );
    let grant: InstructionBox = Grant::account_permission(permission, authority.clone()).into();
    exec.execute_instruction(stx, authority, grant)
        .expect("grant vk management");
}

fn test_state() -> State {
    State::new_for_testing(
        test_world::world_with_test_accounts(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    )
}

fn test_header() -> iroha_data_model::block::BlockHeader {
    iroha_data_model::block::BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0)
}

fn fixture_registration(
    name: &str,
    status: ConfidentialStatus,
) -> (VerifyingKeyId, VerifyingKeyRecord, FixtureEnvelope) {
    let fixture = bound_halo2_fixture();
    let vk_box = fixture.vk_box("halo2/ipa").expect("fixture verifying key");
    let mut record = build_vk_record(vk_box, fixture.schema_hash);
    record.status = status;
    (VerifyingKeyId::new("halo2/ipa", name), record, fixture)
}

fn active_fixture_registration(
    name: &str,
) -> (VerifyingKeyId, VerifyingKeyRecord, FixtureEnvelope) {
    fixture_registration(name, ConfidentialStatus::Active)
}

fn register_vk_record(
    exec: &Executor,
    stx: &mut iroha_core::state::StateTransaction<'_, '_>,
    id: VerifyingKeyId,
    record: VerifyingKeyRecord,
) {
    grant_vk_management(exec, stx, &ALICE_ID);
    let instruction: InstructionBox =
        iroha_data_model::isi::verifying_keys::RegisterVerifyingKey { id, record }.into();
    exec.execute_instruction(stx, &ALICE_ID, instruction)
        .expect("register verifying key");
}

fn preverify_error(
    attachment: ProofAttachment,
    registration: Option<(VerifyingKeyId, VerifyingKeyRecord)>,
    expectation: &str,
) -> ValidationFail {
    let state = test_state();
    let mut block = state.block(test_header());
    let exec = Executor::default();
    if let Some((id, record)) = registration {
        let mut stx = block.transaction();
        register_vk_record(&exec, &mut stx, id, record);
        stx.apply();
    }
    let tx = signed_empty_tx_with_attachments(
        &state.chain_id,
        bounded_proof_attachments(vec![attachment]),
    );
    let mut stx = block.transaction();
    exec.execute_transaction(
        &mut stx,
        &ALICE_ID,
        tx,
        &mut iroha_core::smartcontracts::ivm::cache::IvmCache::new(),
    )
    .expect_err(expectation)
}

fn verifyproof_error(
    attachment: ProofAttachment,
    registration: Option<(VerifyingKeyId, VerifyingKeyRecord)>,
    expectation: &str,
) -> ValidationFail {
    let state = test_state();
    let mut block = state.block(test_header());
    let mut stx = block.transaction();
    let exec = Executor::default();
    if let Some((id, record)) = registration {
        register_vk_record(&exec, &mut stx, id, record);
    }
    let verify: InstructionBox = iroha_data_model::isi::zk::VerifyProof::new(attachment).into();
    exec.execute_instruction(&mut stx, &ALICE_ID, verify)
        .expect_err(expectation)
}

#[test]
fn duplicate_proof_in_same_block_is_rejected() {
    let state = test_state();
    let mut block = state.block(test_header());
    let mut ivm_cache = iroha_core::smartcontracts::ivm::cache::IvmCache::new();
    let authority = ALICE_ID.clone();
    let (vk_id, record, fixture) = active_fixture_registration("vk_preverify");
    let exec = Executor::default();
    {
        let mut reg_stx = block.transaction();
        register_vk_record(&exec, &mut reg_stx, vk_id.clone(), record);
        reg_stx.apply();
    }
    let attachments =
        bounded_proof_attachments(vec![iroha_data_model::proof::ProofAttachment::new_ref(
            "halo2/ipa".into(),
            fixture.proof_box("halo2/ipa"),
            vk_id,
        )]);

    let tx1: SignedTransaction = TransactionBuilder::new(
        *state.network_id_ref(),
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_executable(Executable::Instructions(
        Vec::<InstructionBox>::new().into(),
    ))
    .with_attachments(attachments.clone())
    .sign(&private_key);

    let mut stx1 = block.transaction();
    exec.execute_transaction(&mut stx1, &authority, tx1, &mut ivm_cache)
        .expect("first tx should pass pre-verify");
    drop(stx1);

    // Second identical transaction in the same block should hit dedup
    let tx2: SignedTransaction = TransactionBuilder::new(
        *state.network_id_ref(),
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_executable(Executable::Instructions(
        Vec::<InstructionBox>::new().into(),
    ))
    .with_attachments(attachments)
    .sign(&private_key);

    let mut stx2 = block.transaction();
    let err = exec
        .execute_transaction(&mut stx2, &authority, tx2, &mut ivm_cache)
        .expect_err("duplicate proof should be rejected");
    match err {
        ValidationFail::NotPermitted(msg) => {
            assert!(msg.contains("duplicate proof"));
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn verifyproof_isi_records_proof() {
    let state = test_state();

    let mut block = state.block(test_header());
    let mut stx = block.transaction();
    let exec = Executor::default();

    let (vk_id, record, fixture) = active_fixture_registration("vk_main");
    register_vk_record(&exec, &mut stx, vk_id.clone(), record);

    // Verify a proof using VK reference
    let proof_box = fixture.proof_box("halo2/ipa");
    let attachment = ProofAttachment::new_ref("halo2/ipa".into(), proof_box.clone(), vk_id.clone());
    let verify: InstructionBox = iroha_data_model::isi::zk::VerifyProof::new(attachment).into();
    exec.execute_instruction(&mut stx, &ALICE_ID.clone(), verify)
        .expect("verify proof");

    // Apply transaction and ensure a proof record exists
    let pid = iroha_data_model::proof::ProofId {
        backend: "halo2/ipa".into(),
        proof_hash: iroha_core::zk::hash_proof(&proof_box),
    };
    assert!(stx.world.proofs().get(&pid).is_some());
}

#[test]
fn verifyproof_rejects_when_exceeding_size_cap() {
    let mut state = test_state();

    let mut zk_cfg = state.zk.clone();
    zk_cfg.max_proof_size_bytes = 3;
    state
        .set_zk(zk_cfg)
        .expect("empty SCCP outbox accepts verifier test configuration");

    let mut block = state.block(test_header());
    let mut stx = block.transaction();
    let exec = Executor::default();

    let (vk_id, record, fixture) = active_fixture_registration("vk_main");
    register_vk_record(&exec, &mut stx, vk_id.clone(), record);

    let attachment = ProofAttachment::new_ref(
        "halo2/ipa".into(),
        fixture.proof_box("halo2/ipa"),
        vk_id.clone(),
    );
    let verify: InstructionBox = iroha_data_model::isi::zk::VerifyProof::new(attachment).into();
    let err = exec
        .execute_instruction(&mut stx, &ALICE_ID.clone(), verify)
        .expect_err("proof should exceed size cap");
    assert!(matches!(
        err,
        ValidationFail::InstructionFailed(InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(msg)
        )) if msg.contains("max_proof_size_bytes")
    ));
}

#[test]
fn verifyproof_rejects_when_block_cap_hit() {
    let mut state = test_state();

    let mut zk_cfg = state.zk.clone();
    zk_cfg.max_confidential_ops_per_block = 1;
    zk_cfg.max_verify_calls_per_block = 1;
    zk_cfg.max_verify_calls_per_tx = 2;
    zk_cfg.max_proof_bytes_block = 10_000_000;
    zk_cfg.max_proof_size_bytes = 1_000_000;
    state
        .set_zk(zk_cfg)
        .expect("empty SCCP outbox accepts verifier test configuration");

    let mut block = state.block(test_header());
    let mut stx = block.transaction();
    let exec = Executor::default();

    let (vk_id, record, fixture1) = active_fixture_registration("vk_main");
    register_vk_record(&exec, &mut stx, vk_id.clone(), record);

    let attachment = ProofAttachment::new_ref(
        "halo2/ipa".into(),
        fixture1.proof_box("halo2/ipa"),
        vk_id.clone(),
    );
    let verify: InstructionBox = iroha_data_model::isi::zk::VerifyProof::new(attachment).into();
    exec.execute_instruction(&mut stx, &ALICE_ID.clone(), verify)
        .expect("first verify should succeed");

    let fixture2 = bound_halo2_fixture();
    let attachment2 = ProofAttachment::new_ref(
        "halo2/ipa".into(),
        fixture2.proof_box("halo2/ipa"),
        vk_id.clone(),
    );
    let verify2: InstructionBox = iroha_data_model::isi::zk::VerifyProof::new(attachment2).into();
    let err = exec
        .execute_instruction(&mut stx, &ALICE_ID.clone(), verify2)
        .expect_err("second verify should hit block cap");
    assert!(matches!(
        err,
        ValidationFail::InstructionFailed(InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(msg)
        )) if msg.contains("per block exceeded")
    ));
}

#[test]
fn preverify_rejects_missing_vk_reference() {
    let fixture = bound_halo2_fixture();
    let attachments =
        bounded_proof_attachments(vec![iroha_data_model::proof::ProofAttachment::new_ref(
            "halo2/ipa".into(),
            fixture.proof_box("halo2/ipa"),
            vk_id,
        )]);
    let tx: SignedTransaction = TransactionBuilder::new(
        *state.network_id_ref(),
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_executable(Executable::Instructions(
        Vec::<InstructionBox>::new().into(),
    ))
    .with_attachments(attachments)
    .sign(&private_key);

    let mut stx = block.transaction();
    let err = exec
        .execute_transaction(&mut stx, &authority, tx, &mut ivm_cache)
        .expect_err("missing vk_ref should be rejected");
    assert!(matches!(err, ValidationFail::NotPermitted(msg) if msg.contains("verifying key")));
}

#[test]
fn preverify_rejects_proof_backend_mismatch_before_lookup() {
    let attachment = ProofAttachment::new_ref(
        "halo2/ipa".into(),
        ProofBox::new("stark/fri".into(), vec![1, 2, 3]),
        VerifyingKeyId::new("halo2/ipa", "vk_mismatch"),
    );
    let tx = signed_empty_tx_with_attachments(
        *state.network_id_ref(),
        bounded_proof_attachments(vec![attachment]),
    );
    assert!(
        matches!(error, ValidationFail::NotPermitted(message) if message == "malformed proof attachment: proof.backend must match attachment backend")
    );
}

#[test]
fn preverify_rejects_vk_ref_backend_mismatch_before_lookup() {
    let fixture = bound_halo2_fixture();
    let attachment = ProofAttachment::new_ref(
        "halo2/ipa".into(),
        fixture.proof_box("halo2/ipa"),
        VerifyingKeyId::new("stark/fri", "vk_mismatch"),
    );
    let tx = signed_empty_tx_with_attachments(
        *state.network_id_ref(),
        bounded_proof_attachments(vec![attachment]),
    );
    assert!(
        matches!(error, ValidationFail::NotPermitted(message) if message == "malformed proof attachment: vk_ref.backend must match attachment backend")
    );
}

#[test]
fn preverify_rejects_protocol_names_as_backend_labels_before_lookup() {
    for (idx, backend) in UNSUPPORTED_PROTOCOL_ATTACHMENT_BACKENDS
        .iter()
        .copied()
        .enumerate()
    {
        let attachment = ProofAttachment::new_ref(
            backend.into(),
            ProofBox::new(backend.into(), vec![idx as u8, 2, 3]),
            VerifyingKeyId::new(backend, format!("vk_unsupported_protocol_attachment_{idx}")),
        );
        let tx = signed_empty_tx_with_attachments(
            *state.network_id_ref(),
            bounded_proof_attachments(vec![attachment]),
        );
        assert!(
            matches!(&error, ValidationFail::NotPermitted(message) if message.contains("unsupported proof backends")),
            "unexpected preverify error for {backend}: {error:?}"
        );
    }
}

#[test]
fn preverify_rejects_production_claim_backend_labels_before_lookup() {
    for (idx, backend) in PRODUCTION_CLAIM_ATTACHMENT_BACKENDS
        .iter()
        .copied()
        .enumerate()
    {
        let attachment = ProofAttachment::new_ref(
            backend.into(),
            ProofBox::new(backend.into(), vec![idx as u8, 2, 3]),
            VerifyingKeyId::new(backend, format!("vk_production_claim_attachment_{idx}")),
        );
        let tx = signed_empty_tx_with_attachments(
            *state.network_id_ref(),
            bounded_proof_attachments(vec![attachment]),
        );
        assert!(
            matches!(&error, ValidationFail::NotPermitted(message) if message.contains("production-claim proof backends")),
            "unexpected preverify error for {backend}: {error:?}"
        );
    }
}

#[test]
fn preverify_rejects_commitment_only_missing_vk_reference() {
    let fixture = bound_halo2_fixture();
    let mut attachment = ProofAttachment::new_ref(
        "halo2/ipa".into(),
        fixture.proof_box("halo2/ipa"),
        VerifyingKeyId::new("halo2/ipa", "missing_but_committed"),
    );
    attachment.vk_commitment = Some([0xAB; 32]);
    let tx = signed_empty_tx_with_attachments(
        *state.network_id_ref(),
        bounded_proof_attachments(vec![attachment]),
    );
    assert!(
        matches!(error, ValidationFail::NotPermitted(message) if message.contains("verifying key inactive"))
    );
}

#[test]
fn preverify_rejects_inactive_registered_vk_even_with_matching_commitment() {
    let (vk_id, record, fixture) =
        fixture_registration("vk_proposed", ConfidentialStatus::Proposed);
    let expected_commitment = record.commitment;
    let mut attachment = ProofAttachment::new_ref(
        "halo2/ipa".into(),
        fixture.proof_box("halo2/ipa"),
        vk_id.clone(),
    );
    attachment.vk_commitment = Some(expected_commitment);
    let tx = signed_empty_tx_with_attachments(
        *state.network_id_ref(),
        bounded_proof_attachments(vec![attachment]),
    );
    assert!(
        matches!(error, ValidationFail::NotPermitted(message) if message.contains("verifying key inactive"))
    );
}

#[test]
fn verifyproof_requires_registered_verifying_key() {
    let fixture = bound_halo2_fixture();
    let attachment = ProofAttachment::new_ref(
        "halo2/ipa".into(),
        fixture.proof_box("halo2/ipa"),
        VerifyingKeyId::new("halo2/ipa", "missing_vk"),
    );
    let error = verifyproof_error(
        attachment,
        None,
        "verifyproof should require a registered verifying key",
    );
    assert!(
        format!("{error:?}").contains(
            "proof must reference a registered verifying key reference; inline verifying keys are not supported"
        )
    );
}

#[test]
fn verifyproof_rejects_proof_backend_mismatch_before_lookup() {
    let attachment = ProofAttachment::new_ref(
        "halo2/ipa".into(),
        ProofBox::new("stark/fri".into(), vec![1, 2, 3]),
        VerifyingKeyId::new("halo2/ipa", "vk_not_consulted"),
    );
    let error = verifyproof_error(
        attachment,
        None,
        "proof backend mismatch must fail before registry lookup",
    );
    assert!(format!("{error:?}").contains("proof backend mismatch"));
}

#[test]
fn verifyproof_rejects_vk_ref_backend_mismatch_before_lookup() {
    let fixture = bound_halo2_fixture();
    let attachment = ProofAttachment::new_ref(
        "halo2/ipa".into(),
        fixture.proof_box("halo2/ipa"),
        VerifyingKeyId::new("stark/fri", "vk_not_consulted"),
    );
    let error = verifyproof_error(
        attachment,
        None,
        "vk_ref backend mismatch must fail before registry lookup",
    );
    assert!(format!("{error:?}").contains("verifying key backend mismatch"));
}

#[test]
fn verifyproof_rejects_unsupported_backend_before_lookup() {
    let backend = "halo2/unknown-native-v1";
    let attachment = ProofAttachment::new_ref(
        backend.into(),
        ProofBox::new(backend.into(), vec![1, 2, 3]),
        VerifyingKeyId::new(backend, "vk_missing"),
    );
    let error = verifyproof_error(
        attachment,
        None,
        "unsupported proof backend must fail before registry lookup",
    );
    assert!(format!("{error:?}").contains("unsupported proof backends"));
}

#[test]
fn verifyproof_rejects_inactive_registered_verifying_key() {
    let (vk_id, record, fixture) =
        fixture_registration("vk_inactive", ConfidentialStatus::Proposed);
    let attachment = ProofAttachment::new_ref(
        "halo2/ipa".into(),
        fixture.proof_box("halo2/ipa"),
        vk_id.clone(),
    );
    let error = verifyproof_error(
        attachment,
        Some((vk_id, record)),
        "verifyproof must reject inactive verifying keys",
    );
    assert!(format!("{error:?}").contains("verifying key is not active"));
}

#[test]
fn verifyproof_rejects_envelope_vk_hash_mismatch() {
    let (vk_id, record, fixture) =
        fixture_registration("vk_tamper_hash", ConfidentialStatus::Active);
    let mut proof_box = fixture.proof_box("halo2/ipa");
    let mut envelope: iroha_data_model::zk::OpenVerifyEnvelope =
        norito::decode_from_bytes(&proof_box.bytes).expect("decode OpenVerifyEnvelope");
    envelope.vk_hash[0] ^= 0x80;
    proof_box.bytes = norito::to_bytes(&envelope).expect("encode tampered OpenVerifyEnvelope");
    let attachment = ProofAttachment::new_ref("halo2/ipa".into(), proof_box, vk_id.clone());
    let error = verifyproof_error(
        attachment,
        Some((vk_id, record)),
        "tampered envelope vk_hash must not verify",
    );
    assert!(format!("{error:?}").contains("verifying key commitment mismatch"));
}

#[test]
fn verifyproof_rejects_duplicate_proof_record() {
    let state = test_state();

    let mut block = state.block(test_header());
    let mut stx = block.transaction();
    let exec = Executor::default();

    let (vk_id, record, fixture) = active_fixture_registration("vk_duplicate");
    register_vk_record(&exec, &mut stx, vk_id.clone(), record);

    let attachment =
        ProofAttachment::new_ref("halo2/ipa".into(), fixture.proof_box("halo2/ipa"), vk_id);
    let first: InstructionBox =
        iroha_data_model::isi::zk::VerifyProof::new(attachment.clone()).into();
    exec.execute_instruction(&mut stx, &ALICE_ID.clone(), first)
        .expect("first proof verify records proof");

    let duplicate: InstructionBox = iroha_data_model::isi::zk::VerifyProof::new(attachment).into();
    let err = exec
        .execute_instruction(&mut stx, &ALICE_ID.clone(), duplicate)
        .expect_err("duplicate proof record must be rejected");
    assert!(format!("{err:?}").contains("Repetition"));
}

#[test]
fn preverify_rejects_empty_proof_as_malformed() {
    let world = test_world::world_with_test_accounts();
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let state = State::new_for_testing(world, kura, query_handle);

    let header = iroha_data_model::block::BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(header);
    let mut ivm_cache = iroha_core::smartcontracts::ivm::cache::IvmCache::new();
    let exec = Executor::default();

    let authority = ALICE_ID.clone();
    let private_key = iroha_test_samples::ALICE_KEYPAIR.private_key().clone();

    let vk_id = iroha_data_model::proof::VerifyingKeyId::new("halo2/ipa", "vk_empty_proof");
    let fixture = bound_halo2_fixture();
    let vk_box = fixture.vk_box("halo2/ipa").expect("fixture verifying key");
    let vk_record = build_vk_record("vk_empty_proof", vk_box, fixture.schema_hash);
    {
        let mut reg_stx = block.transaction();
        let reg_vk: InstructionBox = iroha_data_model::isi::verifying_keys::RegisterVerifyingKey {
            id: vk_id.clone(),
            record: vk_record,
        }
        .into();
        grant_vk_management(&exec, &mut reg_stx, &authority);
        exec.execute_instruction(&mut reg_stx, &authority, reg_vk)
            .expect("register vk");
        reg_stx.apply();
    }
    let attachments =
        bounded_proof_attachments(vec![iroha_data_model::proof::ProofAttachment::new_ref(
            "halo2/ipa".into(),
            iroha_data_model::proof::ProofBox::new("halo2/ipa".into(), vec![]),
            vk_id,
        )]);

    let tx: SignedTransaction = TransactionBuilder::new(
        *state.network_id_ref(),
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_executable(Executable::Instructions(
        Vec::<InstructionBox>::new().into(),
    ))
    .with_attachments(attachments)
    .sign(&private_key);

    let mut stx = block.transaction();
    let err = exec
        .execute_transaction(&mut stx, &authority, tx, &mut ivm_cache)
        .expect_err("empty proof should be rejected as malformed");
    assert!(matches!(err, ValidationFail::NotPermitted(msg) if msg.contains("malformed proof")));
}

#[test]
fn preverify_rejects_proof_too_big() {
    let world = test_world::world_with_test_accounts();
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let state = State::new_for_testing(world, kura, query_handle);

    let header = iroha_data_model::block::BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(header);
    let mut ivm_cache = iroha_core::smartcontracts::ivm::cache::IvmCache::new();
    let exec = Executor::default();

    let authority = ALICE_ID.clone();
    let private_key = iroha_test_samples::ALICE_KEYPAIR.private_key().clone();

    // Build a proof larger than the current preverify cap (1 MiB)
    let big = vec![0u8; 1_200_000];
    let vk_id = iroha_data_model::proof::VerifyingKeyId::new("halo2/ipa", "vk_big_proof");
    let fixture = bound_halo2_fixture();
    let vk_box = fixture.vk_box("halo2/ipa").expect("fixture verifying key");
    let vk_record = build_vk_record("vk_big_proof", vk_box, fixture.schema_hash);
    {
        let mut reg_stx = block.transaction();
        let reg_vk: InstructionBox = iroha_data_model::isi::verifying_keys::RegisterVerifyingKey {
            id: vk_id.clone(),
            record: vk_record,
        }
        .into();
        grant_vk_management(&exec, &mut reg_stx, &authority);
        exec.execute_instruction(&mut reg_stx, &authority, reg_vk)
            .expect("register vk");
        reg_stx.apply();
    }
    let attachments =
        bounded_proof_attachments(vec![iroha_data_model::proof::ProofAttachment::new_ref(
            "halo2/ipa".into(),
            iroha_data_model::proof::ProofBox::new("halo2/ipa".into(), big),
            vk_id,
        )]);

    let tx: SignedTransaction = TransactionBuilder::new(
        *state.network_id_ref(),
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_executable(Executable::Instructions(
        Vec::<InstructionBox>::new().into(),
    ))
    .with_attachments(attachments)
    .sign(&private_key);

    let mut stx = block.transaction();
    let err = exec
        .execute_transaction(&mut stx, &authority, tx, &mut ivm_cache)
        .expect_err("oversized proof should be rejected");
    assert!(matches!(err, ValidationFail::NotPermitted(msg) if msg.contains("proof too big")));
}

#[test]
fn verifyproof_records_rejected_malformed_halo2_envelope() {
    let state = test_state();

    let mut block = state.block(test_header());
    let mut stx = block.transaction();
    let exec = Executor::default();

    let (vk_id, record, fixture) = active_fixture_registration("vk_bad_proof");
    register_vk_record(&exec, &mut stx, vk_id.clone(), record);

    let mut proof_box = fixture.proof_box("halo2/ipa");
    let mut envelope: iroha_data_model::zk::OpenVerifyEnvelope =
        norito::decode_from_bytes(&proof_box.bytes).expect("decode OpenVerifyEnvelope");
    envelope.proof_bytes[0] ^= 0x01;
    proof_box.bytes = norito::to_bytes(&envelope).expect("encode tampered OpenVerifyEnvelope");

    // Registered VK reference and malformed proof on a supported backend should record rejection.
    let attachment = ProofAttachment::new_ref("halo2/ipa".into(), proof_box, vk_id);
    let verify: InstructionBox =
        iroha_data_model::isi::zk::VerifyProof::new(attachment.clone()).into();
    exec.execute_instruction(&mut stx, &ALICE_ID.clone(), verify)
        .expect("verify should record even if rejected");

    let pid = iroha_data_model::proof::ProofId {
        backend: attachment.backend,
        proof_hash: iroha_core::zk::hash_proof(&attachment.proof),
    };
    let rec = stx.world.proofs().get(&pid).expect("proof record exists");
    assert!(matches!(
        rec.status,
        iroha_data_model::proof::ProofStatus::Rejected
    ));
}
