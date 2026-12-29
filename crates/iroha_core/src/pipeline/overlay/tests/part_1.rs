use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    ChainId, Registrable,
    confidential::ConfidentialStatus,
    domain::{Domain, DomainId},
    isi::smart_contract_code::RemoveSmartContractBytes,
    metadata::Metadata,
    nexus::DataSpaceId,
    prelude::{IvmBytecode, TransactionBuilder},
    proof::{
        ProofAttachment, ProofAttachmentList, VerifyingKeyBox, VerifyingKeyId, VerifyingKeyRecord,
    },
    transaction::{Executable, IvmProved, SignedTransaction},
    zk::BackendTag,
};
use iroha_primitives::json::Json;
use iroha_test_samples::gen_account_in;
use nonzero_ext::nonzero;

use super::*;
use crate::state::State;

fn build_wonderland_account(authority: &AccountId) -> iroha_data_model::account::Account {
    iroha_data_model::account::Account::new(authority.clone()).build(authority)
}

fn checked_keypair() -> KeyPair {
    KeyPair::try_random().expect("overlay fixture key generation should succeed")
}

struct ProvedTestContext {
    state: State,
    key_pair: KeyPair,
    authority: AccountId,
    metadata: Metadata,
}

impl ProvedTestContext {
    fn transaction(
        &self,
        bytecode: &IvmBytecode,
        overlay: &iroha_primitives::const_vec::ConstVec<InstructionBox>,
        events_commitment: Hash,
        gas_policy_commitment: Hash,
        attachments: ProofAttachmentList,
    ) -> SignedTransaction {
        TransactionBuilder::new(
            self.state.chain_id.clone(),
            self.authority.clone(),
            test_fee_payment(),
        )
        .with_metadata(self.metadata.clone())
        .with_executable(Executable::IvmProved(IvmProved {
            bytecode: bytecode.clone(),
            overlay: overlay.clone(),
            events_commitment,
            gas_policy_commitment,
        }))
        .with_attachments(attachments)
        .sign(self.key_pair.private_key())
    }

    fn replay_commitments(
        &self,
        bytecode: &IvmBytecode,
        overlay: &iroha_primitives::const_vec::ConstVec<InstructionBox>,
        summary: &crate::smartcontracts::ivm::cache::ProgramSummary,
        overlay_hash: Hash,
        vk_record: &VerifyingKeyRecord,
    ) -> (Hash, Hash) {
        let transaction = TransactionBuilder::new(
            self.state.chain_id.clone(),
            self.authority.clone(),
            test_fee_payment(),
        )
        .with_metadata(self.metadata.clone())
        .with_executable(Executable::IvmProved(IvmProved {
            bytecode: bytecode.clone(),
            overlay: overlay.clone(),
            events_commitment: Hash::new(b"replay-events"),
            gas_policy_commitment: Hash::new(b"replay-gas-policy"),
        }))
        .sign(self.key_pair.private_key());
        let replay = replay_ivm_proved_overlay(
            &self.state.view(),
            &transaction,
            summary,
            TEST_GAS_LIMIT,
            overlay_hash,
        )
        .expect("ivm proved replay");
        let gas_policy = expected_ivm_gas_policy_commitment(
            summary.code_hash,
            overlay_hash,
            &vk_record.circuit_id,
            vk_record.version,
            vk_record
                .gas_schedule_id
                .as_deref()
                .expect("gas schedule id must be set"),
            TEST_GAS_LIMIT,
            replay.gas_used,
            replay.trace_hash,
        );
        (replay.events_commitment, gas_policy)
    }
}

fn one_proof_attachment(
    backend: &str,
    proof: iroha_data_model::proof::ProofBox,
    vk_id: VerifyingKeyId,
) -> ProofAttachmentList {
    ProofAttachmentList::try_from(vec![ProofAttachment::new_ref(
        backend.to_owned().into(),
        proof,
        vk_id,
    )])
    .expect("one attachment is a valid bounded proof list")
}

fn proved_test_context(
    bytecode: &IvmBytecode,
    nonce: u64,
    vk_id: &VerifyingKeyId,
    vk_record: &VerifyingKeyRecord,
) -> ProvedTestContext {
    let key_pair = checked_keypair();
    let authority = AccountId::new(key_pair.public_key().clone());
    let domain =
        Domain::new(DomainId::try_new("wonderland", "universal").unwrap()).build(&authority);
    let account = build_wonderland_account(&authority);
    let mut world = crate::state::World::with([domain], [account], []);
    let contract_address = bind_sample_raw_contract(&mut world, &authority, bytecode, nonce);
    world
        .verifying_keys
        .insert(vk_id.clone(), vk_record.clone());
    world.verifying_keys_by_circuit.insert(
        (vk_record.circuit_id.clone(), vk_record.version),
        vk_id.clone(),
    );

    let kura = crate::kura::Kura::blank_kura_for_testing();
    let query = crate::query::store::LiveQueryStore::start_test();
    let mut state = State::new_for_testing(world, kura, query);
    state.zk.halo2.enabled = matches!(vk_record.backend, BackendTag::Halo2IpaPasta);
    state.zk.stark.enabled = matches!(vk_record.backend, BackendTag::Stark);
    state.zk.verify_timeout = std::time::Duration::ZERO;

    let mut metadata = Metadata::default();
    bind_sample_raw_metadata(&mut metadata, &contract_address);
    ProvedTestContext {
        state,
        key_pair,
        authority,
        metadata,
    }
}

fn sample_zk_program_and_hash(
    overlay: &iroha_primitives::const_vec::ConstVec<InstructionBox>,
) -> (
    IvmBytecode,
    crate::smartcontracts::ivm::cache::ProgramSummary,
    Hash,
    Hash,
) {
    let bytecode = IvmBytecode::from_compiled(sample_program_zk_mode().0);
    let summary = crate::smartcontracts::ivm::cache::IvmCache::new()
        .summarize_program(bytecode.as_ref())
        .expect("summarize IVM program");
    let code_hash = Hash::prehashed(*summary.code_hash.as_ref());
    let overlay_hash = Hash::new(&norito::to_bytes(overlay).expect("encode overlay"));
    (bytecode, summary, code_hash, overlay_hash)
}

fn halo2_vk_record(
    fixture: &crate::zk::test_utils::FixtureEnvelope,
    name: &str,
    circuit_id: &str,
    schema_hash: [u8; 32],
    activation_height: Option<u64>,
) -> (VerifyingKeyId, VerifyingKeyRecord) {
    let vk_id = VerifyingKeyId::new("halo2/ipa", name);
    let vk_box = fixture
        .vk_box("halo2/ipa")
        .expect("fixture provides vk bytes");
    let vk_commitment = fixture
        .vk_hash("halo2/ipa")
        .expect("fixture provides vk hash");
    let mut record = VerifyingKeyRecord::new(
        1,
        circuit_id,
        BackendTag::Halo2IpaPasta,
        "pasta",
        schema_hash,
        vk_commitment,
    );
    record.status = ConfidentialStatus::Active;
    record.activation_height = activation_height;
    record.gas_schedule_id = Some("sched_0".to_owned());
    record.max_proof_bytes = 8 * 1024 * 1024;
    record.key = Some(vk_box);
    (vk_id, record)
}

fn stark_vk_record() -> (
    &'static str,
    &'static str,
    VerifyingKeyBox,
    VerifyingKeyId,
    VerifyingKeyRecord,
) {
    let backend = "stark/fri/sha256-goldilocks";
    let circuit_id = "stark/fri/sha256-goldilocks:ivm-execution-v1";
    let vk_id = VerifyingKeyId::new(backend, "ivm_execution_stark");
    let payload = crate::zk_stark::StarkFriVerifyingKeyV1 {
        version: 1,
        circuit_id: circuit_id.to_owned(),
        n_log2: crate::zk_stark::STARK_FRI_CONSENSUS_MIN_N_LOG2,
        blowup_log2: crate::zk_stark::STARK_FRI_CONSENSUS_MIN_BLOWUP_LOG2,
        fold_arity: 2,
        queries: crate::zk_stark::STARK_FRI_CONSENSUS_MIN_QUERIES,
        merkle_arity: 2,
        hash_fn: crate::zk_stark::STARK_HASH_SHA256_V1,
    };
    let vk_box = VerifyingKeyBox::new(
        backend.into(),
        norito::to_bytes(&payload).expect("encode STARK VK payload"),
    );
    let mut record = VerifyingKeyRecord::new(
        1,
        circuit_id,
        BackendTag::Stark,
        "goldilocks",
        crate::zk::ivm_execution_public_inputs_schema_hash(),
        crate::zk::hash_vk(&vk_box),
    );
    record.status = ConfidentialStatus::Active;
    record.gas_schedule_id = Some("sched_0".to_owned());
    record.max_proof_bytes = 8 * 1024 * 1024;
    record.key = Some(vk_box.clone());
    (backend, circuit_id, vk_box, vk_id, record)
}

#[test]
fn ivm_proved_canonical_boundaries_reject_alternate_outer_and_nested_layouts() {
    let open = StarkFriOpenProofV1 {
        version: 1,
        public_inputs: vec![vec![[7_u8; 32]]],
        envelope_bytes: vec![1, 2, 3],
    };
    let canonical_open = norito::encode_canonical(&open).expect("canonical STARK open proof");
    assert_eq!(
        decode_ivm_proved_stark_open_proof(&canonical_open)
            .expect("canonical nested proof must decode"),
        open
    );

    let alternate_flags =
        norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    let alternate_open = {
        let _alternate = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        norito::to_bytes(&open).expect("alternate-layout STARK open proof")
    };
    assert_ne!(alternate_open, canonical_open);
    assert!(decode_ivm_proved_stark_open_proof(&alternate_open).is_err());

    let envelope = ZkOpenVerifyEnvelope {
        backend: ZkBackendTag::Stark,
        circuit_id: "stark/fri/sha256-goldilocks:ivm-execution-v1".to_owned(),
        vk_hash: [9_u8; 32],
        public_inputs: b"ivm-execution-v1".to_vec(),
        proof_bytes: canonical_open,
        aux: Vec::new(),
    };
    let canonical_envelope =
        norito::encode_canonical(&envelope).expect("canonical OpenVerifyEnvelope");
    assert_eq!(
        decode_ivm_proved_open_envelope(&canonical_envelope)
            .expect("canonical outer envelope must decode"),
        envelope
    );

    let alternate_envelope = {
        let _alternate = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        norito::to_bytes(&envelope).expect("alternate-layout OpenVerifyEnvelope")
    };
    assert_ne!(alternate_envelope, canonical_envelope);
    assert!(decode_ivm_proved_open_envelope(&alternate_envelope).is_err());

    let nested_alternate_envelope = ZkOpenVerifyEnvelope {
        proof_bytes: alternate_open,
        ..envelope
    };
    let nested_alternate_bytes = norito::encode_canonical(&nested_alternate_envelope)
        .expect("canonical outer envelope with alternate nested proof");
    let decoded_outer = decode_ivm_proved_open_envelope(&nested_alternate_bytes)
        .expect("outer envelope remains canonical");
    assert!(decode_ivm_proved_stark_open_proof(&decoded_outer.proof_bytes).is_err());
}

#[test]
fn ivm_proved_commitment_encoders_ignore_ambient_norito_layout() {
    let trace = IvmTraceBundleV1 {
        register_trace: Vec::new(),
        constraints: Vec::new(),
        memory_log: Vec::new(),
        register_log: Vec::new(),
        step_log: Vec::new(),
    };
    let overlay: iroha_primitives::const_vec::ConstVec<InstructionBox> = Vec::new().into();
    let expected_trace_hash = expected_ivm_trace_hash(&trace).expect("canonical trace commitment");
    let expected_overlay = norito::encode_canonical(&overlay).expect("canonical overlay encoding");

    let alternate_flags =
        norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    let _alternate = norito::core::DecodeFlagsGuard::enter(alternate_flags);
    assert_eq!(
        expected_ivm_trace_hash(&trace).expect("ambient-independent trace commitment"),
        expected_trace_hash
    );
    assert_eq!(
        encode_proved_overlay_bounded(&overlay, expected_overlay.len())
            .expect("bounded canonical overlay"),
        expected_overlay
    );
}

#[test]
fn checked_keypair_preserves_default_algorithm() {
    assert_eq!(checked_keypair().algorithm(), Algorithm::default());
}

#[test]
fn pre_execution_cycle_ceiling_accepts_exact_bound() {
    let meta = ivm::ProgramMetadata {
        max_cycles: 42,
        ..ivm::ProgramMetadata::default()
    };

    enforce_pre_execution_policy(
        NonZeroU64::new(42).expect("test ceiling is non-zero"),
        &meta,
    )
    .expect("artifact at the configured ceiling should be admitted");
}

#[test]
fn header_policy_rejects_zero_cycle_limit() {
    let meta = ivm::ProgramMetadata {
        max_cycles: 0,
        ..ivm::ProgramMetadata::default()
    };

    assert!(matches!(
        validate_header_policy(&meta),
        Err(IvmAdmissionError::MissingMaxCycles)
    ));
}

#[test]
fn pre_execution_cycle_ceiling_rejects_over_bound() {
    let meta = ivm::ProgramMetadata {
        max_cycles: 43,
        ..ivm::ProgramMetadata::default()
    };

    let error = enforce_pre_execution_policy(
        NonZeroU64::new(42).expect("test ceiling is non-zero"),
        &meta,
    )
    .expect_err("artifact above the configured ceiling must fail closed");
    assert!(matches!(
        error,
        OverlayBuildError::HeaderPolicy(
            IvmAdmissionError::MaxCyclesExceedsUpperBound(info)
        ) if info.max_cycles == 43 && info.upper_bound == 42
    ));
}

fn mutate_open_verify_envelope_proof_box(
    mut proof: iroha_data_model::proof::ProofBox,
    mutate: impl FnOnce(&mut ZkOpenVerifyEnvelope),
) -> iroha_data_model::proof::ProofBox {
    let mut envelope: ZkOpenVerifyEnvelope =
        norito::decode_from_bytes(&proof.bytes).expect("decode OpenVerifyEnvelope fixture");
    mutate(&mut envelope);
    proof.bytes = norito::to_bytes(&envelope).expect("encode mutated OpenVerifyEnvelope");
    proof
}

#[test]
fn empty_overlay_is_noop() {
    let ovl = TxOverlay::default();
    assert!(ovl.is_empty());
}

#[test]
fn plain_ivm_axt_only_overlay_persists_envelope_and_replay_guard() {
    use iroha_data_model::{
        block::BlockHeader,
        nexus::{AxtHandleReplayKey, DataSpaceId, LaneId},
    };
    use ivm::axt::{
        AssetHandle, GroupBinding, HandleBudget, HandleSubject, HandleUsage, ProofBlob,
        RemoteSpendIntent, SpendOp, TouchManifest,
    };
    use nonzero_ext::nonzero;

    let authority = AccountId::new(checked_keypair().public_key().clone());
    let dsid = DataSpaceId::UNIVERSAL;
    let lane = LaneId::new(0);
    let (descriptor, binding) = ivm::axt::AxtDescriptor::builder()
        .dataspace(dsid)
        .build_with_binding()
        .expect("AXT descriptor");
    let handle = AssetHandle {
        scope: vec!["transfer".to_owned()],
        subject: HandleSubject {
            account: authority.to_string(),
            origin_dsid: Some(dsid),
        },
        budget: HandleBudget {
            remaining: "10".parse().expect("canonical handle quantity"),
            per_use: Some("10".parse().expect("canonical per-use quantity")),
        },
        handle_era: 1,
        sub_nonce: 1,
        group_binding: GroupBinding {
            composability_group_id: vec![0xA5; 32],
            epoch_id: 1,
        },
        target_lane: lane,
        axt_binding: binding.to_vec(),
        manifest_view_root: vec![0x5A; 32],
        expiry_slot: 40,
        max_clock_skew_ms: Some(0),
    };
    let intent = RemoteSpendIntent {
        asset_dsid: dsid,
        op: SpendOp {
            kind: "transfer".to_owned(),
            from: authority.to_string(),
            to: "destination".to_owned(),
            amount: Some("5".parse().expect("canonical spend quantity")),
        },
    };
    let replay_key = AxtHandleReplayKey::from_parts(binding, 1, 1, lane);
    let mut completed = ivm::axt::HostAxtState::new(descriptor, binding);
    completed
        .record_touch(
            dsid,
            TouchManifest {
                read: Vec::new(),
                write: Vec::new(),
            },
        )
        .expect("record empty canonical touch");
    completed
        .record_proof(
            dsid,
            Some(ProofBlob {
                payload: vec![1],
                expiry_slot: None,
            }),
            None,
        )
        .expect("record AXT proof");
    completed
        .record_handle(HandleUsage {
            handle,
            intent,
            proof: None,
            amount: "5".parse().expect("canonical used quantity"),
            amount_commitment: None,
        })
        .expect("record AXT handle");
    completed.validate_commit().expect("completed AXT fixture");

    let state = crate::state::State::new_for_testing(
        crate::state::World::default(),
        crate::kura::Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
    );
    let overlay = tx_overlay_from_host_queued(
        &state.view(),
        Vec::new(),
        1,
        vec![completed],
        BTreeMap::new(),
        BTreeMap::new(),
    );
    assert!(
        !overlay.is_empty(),
        "AXT-only plain IVM execution must not collapse into an empty overlay"
    );
    assert!(overlay.has_durable_state_changes());

    let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(header);
    let mut state_tx = block.transaction();
    overlay
        .apply(&mut state_tx, &authority)
        .expect("AXT-only plain IVM overlay applies");
    state_tx.apply();

    assert_eq!(block.axt_envelopes().len(), 1);
    assert_eq!(block.axt_envelopes()[0].binding.as_bytes(), &binding);
    assert!(
        block.world.axt_replay_ledger.get(&replay_key).is_some(),
        "plain overlay application must retain the consumed handle replay guard"
    );
}

#[test]
fn ivm_proved_axt_only_replay_is_not_dropped() {
    use iroha_data_model::block::BlockHeader;
    use nonzero_ext::nonzero;

    let (descriptor, binding) = ivm::axt::AxtDescriptor::builder()
        .dataspace(iroha_data_model::nexus::DataSpaceId::UNIVERSAL)
        .build_with_binding()
        .expect("AXT descriptor");
    let mut completed = ivm::axt::HostAxtState::new(descriptor, binding);
    completed
        .record_proof(
            iroha_data_model::nexus::DataSpaceId::UNIVERSAL,
            Some(ivm::axt::ProofBlob {
                payload: vec![1],
                expiry_slot: None,
            }),
            None,
        )
        .expect("record AXT proof");
    completed.validate_commit().expect("completed AXT fixture");

    let state = crate::state::State::new_for_testing(
        crate::state::World::default(),
        crate::kura::Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
    );
    let overlay = tx_overlay_from_ivm_proved_replay(
        &state.view(),
        IvmProvedReplay {
            queued: Vec::new(),
            completed_axt: vec![completed],
            durable_state_overlay: BTreeMap::new(),
            durable_state_authorizations: BTreeMap::new(),
            access_log: None,
            events_commitment: Hash::new(b"events"),
            gas_used: 1,
            trace_hash: Hash::new(b"trace"),
        },
    );
    assert!(
        !overlay.is_empty(),
        "AXT-only proved replay must not collapse into an empty overlay"
    );
    assert!(overlay.has_durable_state_changes());

    let authority = AccountId::new(checked_keypair().public_key().clone());
    let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(header);
    let mut state_tx = block.transaction();
    overlay
        .apply(&mut state_tx, &authority)
        .expect("AXT-only proved replay applies without active fee policy");
    state_tx.apply();
    let envelopes = block.axt_envelopes();
    assert_eq!(envelopes.len(), 1, "verified AXT envelope must persist");
    assert_eq!(envelopes[0].binding.as_bytes(), &binding);
    assert_eq!(envelopes[0].commit_height, 1);
}

#[test]
fn overlay_byte_size_cache_matches_norito_instruction_sum() {
    let instructions: Vec<InstructionBox> = vec![
        iroha_data_model::isi::Log::new(iroha_logger::Level::INFO, "cached-size-a".to_owned())
            .into(),
        iroha_data_model::isi::Log::new(iroha_logger::Level::INFO, "cached-size-b".to_owned())
            .into(),
    ];
    let expected = instructions
        .iter()
        .map(|instruction| NoritoEncode::encode(instruction).len())
        .sum();
    let overlay = TxOverlay::from_instructions(instructions);

    assert_eq!(overlay.byte_size(), expected);
    assert_eq!(overlay.byte_size.get(), Some(&expected));
    assert_eq!(overlay.byte_size(), expected);
}

#[test]
fn overlay_rejects_ivm_without_fee_payment_gas_bound() {
    let (program, _header_len, _meta) = sample_program();
    let kp = checked_keypair();
    let authority = AccountId::new(kp.public_key().clone());
    let domain =
        Domain::new(DomainId::try_new("wonderland", "universal").unwrap()).build(&authority);
    let account = build_wonderland_account(&authority);
    let world = crate::state::World::with([domain], [account], []);
    let kura = crate::kura::Kura::blank_kura_for_testing();
    let query_handle = crate::query::store::LiveQueryStore::start_test();
    let state =
        crate::state::State::new_with_chain(world, kura, query_handle, ChainId::from("chain"));

    let tx = TransactionBuilder::new(
        state.chain_id.clone(),
        authority,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_executable(Executable::Ivm(IvmBytecode::from_compiled(program)))
    .sign(kp.private_key());

    let err = build_overlay_for_transaction(&tx, &state.view())
        .expect_err("overlay should require a typed fee-payment gas bound");
    assert!(matches!(
        err,
        OverlayBuildError::GasLimit(msg) if msg.contains("missing gas limit in fee payment intent")
    ));
}

#[test]
fn overlay_rejects_ivm_proved_overlay_bind_standin_circuit() {
    let overlay: iroha_primitives::const_vec::ConstVec<InstructionBox> = Vec::new().into();
    let (bytecode, _summary, code_hash, overlay_hash) = sample_zk_program_and_hash(&overlay);
    let fixture = crate::zk::test_utils::halo2_ivm_overlay_bind_envelope(code_hash, overlay_hash);

    let (vk_id, vk_record) = halo2_vk_record(
        &fixture,
        "ivm_overlay_bind",
        "halo2/ipa:ivm-overlay-bind",
        fixture.schema_hash,
        Some(1),
    );

    let context = proved_test_context(&bytecode, 101, &vk_id, &vk_record);
    let attachments = one_proof_attachment("halo2/ipa", fixture.proof_box("halo2/ipa"), vk_id);
    let events_commitment = Hash::new(b"events");
    let gas_policy_commitment = Hash::new(b"gas-policy");
    let tx = context.transaction(
        &bytecode,
        &overlay,
        events_commitment,
        gas_policy_commitment,
        attachments,
    );

    let err = build_overlay_for_transaction(&tx, &context.state.view())
        .expect_err("overlay-bind stand-in must be rejected");
    assert!(matches!(
        err,
        OverlayBuildError::ZkProof(msg) if msg.contains("binding-only stand-in circuit")
    ));
}

#[test]
#[allow(clippy::too_many_lines)]
fn proved_overlay_builder_carries_complete_entrypoint_authorization() {
    use iroha_data_model::permission::{Permission, Permissions};
    use std::sync::Arc;

    const REQUIRED_PERMISSION: &str = "CanBuildProvedOverlay";
    let compiler =
        ivm::KotodamaCompiler::new_with_options(ivm::kotodama::compiler::CompilerOptions {
            force_zk: true,
            max_cycles: 10_000,
            mode: ivm::kotodama::compiler::CompilerMode::Production,
            ..ivm::kotodama::compiler::CompilerOptions::default()
        });
    let (program, manifest) = compiler
        .compile_source_with_manifest(
            r#"
seiyaku ProtectedProvedOverlay {
  state StateMap<int, int> Values;

  kotoage fn open() -> int authorize("CanBuildProvedOverlay") {
    let current = Values.get(7).unwrap_or(0);
    Values[7] = current + 11;
    ledger::account::set_detail(
      account: context::authority(),
      key: Name::parse("proved_overlay_applied"),
      value: Json::parse("{\"source\":\"top_level\"}")
    );
    return 0;
  }
}
"#,
        )
        .expect("compile protected ZK-mode contract");
    let bytecode = IvmBytecode::from_compiled(program.clone());

    let mut ivm_cache = crate::smartcontracts::ivm::cache::IvmCache::new();
    let summary = ivm_cache
        .summarize_program(bytecode.as_ref())
        .expect("summarize IVM program");
    let code_hash = Hash::prehashed(*summary.code_hash.as_ref());
    let vk_fixture = crate::zk::test_utils::halo2_ivm_execution_envelope(
        code_hash,
        Hash::new(b"vk-seed-overlay"),
        Hash::new(b"vk-events"),
        Hash::new(b"vk-gas-policy"),
    );

    let (vk_id, vk_record) = halo2_vk_record(
        &vk_fixture,
        "ivm_execution",
        "halo2/ipa:ivm-execution-v1",
        vk_fixture.schema_hash,
        Some(1),
    );
    let vk_commitment = vk_record.commitment;

    let kp = checked_keypair();
    let authority = AccountId::new(kp.public_key().clone());
    let domain =
        Domain::new(DomainId::try_new("wonderland", "universal").unwrap()).build(&authority);
    let account = build_wonderland_account(&authority);
    let mut world = crate::state::World::with([domain], [account], []);
    let contract_address = ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        &authority,
        92,
        iroha_data_model::nexus::DataSpaceId::UNIVERSAL,
    )
    .expect("derive proved-overlay contract address");
    let contract_alias = iroha_data_model::smart_contract::ContractAlias::from_components(
        "proved",
        Some("wonderland"),
        "universal",
    )
    .expect("valid proved-overlay contract alias");
    world
        .contract_code
        .insert(summary.code_hash, program.clone());
    world
        .contract_manifests
        .insert(summary.code_hash, manifest.signed(&kp));
    world
        .contract_instances
        .insert(contract_address.clone(), summary.code_hash);
    world
        .bind_contract_alias(&contract_address, contract_alias.clone(), None, None, 0)
        .expect("bind proved-overlay contract alias");
    let mut permissions = Permissions::new();
    assert!(permissions.insert(Permission::new(
        REQUIRED_PERMISSION.to_owned(),
        iroha_primitives::json::Json::new(()),
    )));
    world
        .account_permissions_mut_for_testing()
        .insert(authority.clone(), permissions);
    world
        .verifying_keys
        .insert(vk_id.clone(), vk_record.clone());
    world.verifying_keys_by_circuit.insert(
        (vk_record.circuit_id.clone(), vk_record.version),
        vk_id.clone(),
    );

    let kura = crate::kura::Kura::blank_kura_for_testing();
    let query = crate::query::store::LiveQueryStore::start_test();
    let mut state = crate::state::State::new_for_testing(world, Arc::clone(&kura), query);
    state.zk.halo2.enabled = true;
    // Unit tests should validate overlay plumbing, not benchmark ZK verifiers. Disable
    // time-based rejection so slow debug builds don't flap.
    state.zk.verify_timeout = std::time::Duration::ZERO;

    let mut metadata = iroha_data_model::metadata::Metadata::default();
    metadata.insert(
        "contract_entrypoint".parse().expect("metadata key"),
        iroha_primitives::json::Json::new("open"),
    );
    metadata.insert(
        "contract_address".parse().expect("metadata key"),
        iroha_primitives::json::Json::new(contract_address.to_string()),
    );
    metadata.insert(
        "contract_alias".parse().expect("metadata key"),
        iroha_primitives::json::Json::new(contract_alias.to_string()),
    );
    let derivation_tx = TransactionBuilder::new(
        state.chain_id.clone(),
        authority.clone(),
        test_fee_payment(),
    )
    .with_metadata(metadata.clone())
    .with_executable(Executable::Ivm(bytecode.clone()))
    .sign(kp.private_key());
    let proved =
        derive_ivm_proved_payload_from_ivm_execution(&state.view(), &derivation_tx, &vk_record)
            .expect("derive non-empty proved overlay payload");
    assert_eq!(
        proved.overlay.len(),
        1,
        "top-level set_account_detail must produce one proved instruction"
    );
    let overlay_hash = {
        let bytes = norito::to_bytes(&proved.overlay).expect("encode derived proved overlay");
        Hash::new(&bytes)
    };
    let fixture = crate::zk::test_utils::halo2_ivm_execution_envelope(
        code_hash,
        overlay_hash,
        proved.events_commitment,
        proved.gas_policy_commitment,
    );
    assert_eq!(
        fixture
            .vk_hash("halo2/ipa")
            .expect("derived fixture provides vk hash"),
        vk_commitment,
        "the real payload envelope must use the registered execution verifying key"
    );

    let attachments =
        one_proof_attachment("halo2/ipa", fixture.proof_box("halo2/ipa"), vk_id.clone());

    let tx = TransactionBuilder::new(
        state.chain_id.clone(),
        authority.clone(),
        test_fee_payment(),
    )
    .with_metadata(metadata)
    .with_executable(Executable::IvmProved(IvmProved {
        bytecode: proved.bytecode,
        overlay: proved.overlay.clone(),
        events_commitment: proved.events_commitment,
        gas_policy_commitment: proved.gas_policy_commitment,
    }))
    .with_attachments(attachments)
    .sign(kp.private_key());

    // Proof validity is governed by the on-chain verifier record. Local backend enablement
    // controls proving/tooling availability and must not fork proof-carrying admission.
    state.zk.halo2.enabled = false;
    state.zk.stark.enabled = false;
    let overlay_built =
        build_overlay_for_transaction(&tx, &state.view()).expect("proved execution overlay");
    let prepared_header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let prepared = build_prepared_overlay_for_transaction_with_accounts_zk(
        &tx,
        state.view().accounts_snapshot(),
        &state.view(),
        false,
        &prepared_header,
        StreamingOverlayMetadata::default(),
        &mut ivm_cache,
        true,
        None,
    )
    .expect("prepare proved execution overlay with access capture");
    assert_eq!(
        prepared.access_fence,
        VmAccessFence::Global,
        "the proved program's ledger write must retain a global scheduler fence"
    );
    assert!(
        prepared.force_live_rebuild,
        "proved programs with ledger access must be replayed against live scheduler state"
    );
    let prepared_reads =
        DurableStateReadSnapshot::capture(&tx, prepared.access_log.as_ref(), &state.view())
            .expect("proved StateMap read must produce a durable-state snapshot");
    assert!(prepared_reads.is_current(&state.view()));
    let marker: Name = "proved_overlay_applied"
        .parse()
        .expect("valid proved-overlay marker");
    let built: Vec<InstructionBox> = overlay_built.instructions().cloned().collect();
    let expected_instruction: InstructionBox = iroha_data_model::isi::SetKeyValue::account(
        authority.clone(),
        marker.clone(),
        Json::from(norito::json!({ "source": "top_level" })),
    )
    .into();
    assert_eq!(built, vec![expected_instruction]);
    assert_eq!(built.as_slice(), proved.overlay.as_ref());

    let execute_with_current_local_verifier_config = |state: &crate::state::State| {
        let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
        let mut block = state.block(header);
        let mut state_transaction = block.transaction();
        let executor = state_transaction.world.executor.clone();
        let mut execution_cache = crate::smartcontracts::ivm::cache::IvmCache::new();
        executor
            .execute_transaction(
                &mut state_transaction,
                &authority,
                tx.clone(),
                &mut execution_cache,
            )
            .expect("governed proved execution must not depend on local verifier enablement");
        let marker_value = state_transaction
            .world
            .account(&authority)
            .expect("authority account after proved execution")
            .metadata()
            .get(&marker)
            .cloned();
        let durable_state = state_transaction
            .world
            .smart_contract_state
            .iter()
            .map(|(path, value)| (path.clone(), value.clone()))
            .collect::<Vec<_>>();
        (
            marker_value,
            durable_state,
            state_transaction.last_tx_gas_used,
        )
    };
    let executor_without_local_backend = execute_with_current_local_verifier_config(&state);

    let prepared_without_local_backend: Vec<InstructionBox> =
        prepared.overlay.instructions().cloned().collect();
    let prepared_without_local_backend_durable = prepared.overlay.durable_state_overlay.clone();
    let prepared_without_local_backend_gas = prepared.overlay.ivm_gas_used;
    let prepared_without_local_backend_authorization =
        prepared.overlay.entrypoint_authorization.clone();

    state.zk.halo2.enabled = true;
    let locally_enabled_overlay = build_overlay_for_transaction(&tx, &state.view())
        .expect("local Halo2 enablement must not change governed proved admission");
    let locally_enabled_prepared = build_prepared_overlay_for_transaction_with_accounts_zk(
        &tx,
        state.view().accounts_snapshot(),
        &state.view(),
        true,
        &prepared_header,
        StreamingOverlayMetadata::default(),
        &mut ivm_cache,
        true,
        None,
    )
    .expect("local Halo2 enablement must not change prepared proved admission");
    let executor_with_local_backend = execute_with_current_local_verifier_config(&state);
    assert_eq!(
        executor_with_local_backend, executor_without_local_backend,
        "executor effects and gas must be independent of local verifier enablement"
    );
    assert_eq!(
        locally_enabled_overlay
            .instructions()
            .cloned()
            .collect::<Vec<_>>(),
        built,
        "local verifier enablement must not change proved replay instructions"
    );
    assert_eq!(
        &locally_enabled_overlay.durable_state_overlay, &overlay_built.durable_state_overlay,
        "local verifier enablement must not change proved durable-state replay"
    );
    assert_eq!(
        locally_enabled_overlay.ivm_gas_used, overlay_built.ivm_gas_used,
        "local verifier enablement must not change proved replay gas"
    );
    assert_eq!(
        &locally_enabled_overlay.entrypoint_authorization, &overlay_built.entrypoint_authorization,
        "local verifier enablement must not change proved entrypoint authorization"
    );
    assert_eq!(
        locally_enabled_prepared
            .overlay
            .instructions()
            .cloned()
            .collect::<Vec<_>>(),
        prepared_without_local_backend,
        "prepared proved replay instructions must be independent of local verifier enablement"
    );
    assert_eq!(
        &locally_enabled_prepared.overlay.durable_state_overlay,
        &prepared_without_local_backend_durable,
        "prepared proved durable-state replay must be independent of local verifier enablement"
    );
    assert_eq!(
        locally_enabled_prepared.overlay.ivm_gas_used, prepared_without_local_backend_gas,
        "prepared proved replay gas must be independent of local verifier enablement"
    );
    assert_eq!(
        &locally_enabled_prepared.overlay.entrypoint_authorization,
        &prepared_without_local_backend_authorization,
        "prepared proved authorization must be independent of local verifier enablement"
    );
    assert_eq!(locally_enabled_prepared.access_fence, prepared.access_fence);
    assert_eq!(
        locally_enabled_prepared.force_live_rebuild,
        prepared.force_live_rebuild
    );

    state.pipeline.dynamic_prepass = !state.pipeline.dynamic_prepass;
    state.pipeline.access_set_cache_enabled = !state.pipeline.access_set_cache_enabled;
    state.pipeline.parallel_overlay = !state.pipeline.parallel_overlay;
    state.pipeline.parallel_apply = !state.pipeline.parallel_apply;
    state.pipeline.workers = state.pipeline.workers.saturating_add(1);
    state.pipeline.cache_size = state.pipeline.cache_size.saturating_add(1);
    state.pipeline.ivm_cache_max_decoded_ops =
        state.pipeline.ivm_cache_max_decoded_ops.saturating_add(1);
    state.pipeline.ivm_cache_max_bytes = state.pipeline.ivm_cache_max_bytes.saturating_add(1);
    state.pipeline.ivm_prover_threads = state.pipeline.ivm_prover_threads.saturating_add(1);
    let rebuilt: Vec<InstructionBox> = build_overlay_for_transaction(&tx, &state.view())
        .expect("operator-only pipeline performance settings must not change proved validity")
        .instructions()
        .cloned()
        .collect();
    assert_eq!(
        rebuilt, built,
        "restart-time performance configuration changes must preserve ABI V1 replay output"
    );

    assert_eq!(
        overlay_built.durable_state_overlay.len(),
        1,
        "deterministic proved replay must retain the StateMap write"
    );
    let (durable_path, durable_value) = overlay_built
        .durable_state_overlay
        .iter()
        .next()
        .expect("one proved StateMap write");
    let durable_path = durable_path.clone();
    let durable_value = durable_value
        .clone()
        .expect("the proved StateMap operation stores a value");
    let authorization = overlay_built
        .entrypoint_authorization
        .as_ref()
        .expect("proved overlay must retain selected entrypoint authorization");
    assert_eq!(authorization.entrypoint, "open");
    assert_eq!(
        authorization.permission.as_deref(),
        Some(REQUIRED_PERMISSION)
    );
    assert_eq!(&authorization.contract_address, &contract_address);
    assert_eq!(authorization.contract_alias.as_ref(), Some(&contract_alias));
    assert_eq!(authorization.code_hash, summary.code_hash);
    assert_eq!(
        overlay_built
            .durable_state_authorizations
            .get(&durable_path)
            .and_then(Option::as_ref),
        Some(authorization),
        "the proved StateMap write must retain the complete root authorization snapshot"
    );
    assert!(authorization.owns_durable_state_path(&durable_path));

    let execution_contexts = overlay_built
        .execution_contexts
        .as_deref()
        .expect("proved host write must retain its execution context");
    assert_eq!(execution_contexts.len(), 1);
    assert_eq!(
        execution_contexts[0].entrypoint_authorization.as_ref(),
        Some(authorization),
        "the queued host write must retain the complete root authorization snapshot"
    );
    let runtime_context = execution_contexts[0]
        .contract_runtime_context
        .as_ref()
        .expect("proved host write must retain its contract runtime context");
    assert_eq!(&runtime_context.contract_address, &contract_address);
    assert_eq!(
        runtime_context.contract_alias.as_ref(),
        Some(&contract_alias)
    );
    assert_eq!(runtime_context.entrypoint, "open");

    let replacement_alias = iroha_data_model::smart_contract::ContractAlias::from_components(
        "proved2",
        Some("wonderland"),
        "universal",
    )
    .expect("valid replacement proved-overlay alias");
    let changed_code_hash = Hash::new(b"changed-proved-overlay-code");
    for (mutation, expected_error) in [
        ("permission", REQUIRED_PERMISSION),
        ("instance", "no longer active"),
        ("code", "changed code binding"),
        ("alias", "changed alias binding"),
        ("alias_lease", "changed alias binding"),
    ] {
        let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
        let mut block = state.block(header);
        let mut state_tx = block.transaction();
        match mutation {
            "permission" => {
                state_tx.world.account_permissions.remove(authority.clone());
            }
            "instance" => {
                state_tx
                    .world
                    .contract_instances
                    .remove(contract_address.clone());
            }
            "code" => {
                state_tx
                    .world
                    .contract_instances
                    .insert(contract_address.clone(), changed_code_hash);
            }
            "alias" => {
                state_tx
                    .world
                    .bind_contract_alias(
                        &contract_address,
                        replacement_alias.clone(),
                        None,
                        None,
                        1,
                    )
                    .expect("replace proved-overlay contract alias");
            }
            "alias_lease" => {
                state_tx
                    .world
                    .bind_contract_alias(
                        &contract_address,
                        contract_alias.clone(),
                        Some(10),
                        Some(20),
                        1,
                    )
                    .expect("refresh the same alias with different lease provenance");
            }
            _ => unreachable!("complete mutation fixture"),
        }

        let error = overlay_built
            .apply(&mut state_tx, &authority)
            .expect_err("stale proved authorization must reject before its host write");
        assert!(
            matches!(
                &error,
                ValidationFail::NotPermitted(message)
                    if message.contains(expected_error)
            ),
            "unexpected {mutation} mutation error: {error:?}"
        );
        if mutation == "code" {
            let ValidationFail::NotPermitted(message) = &error else {
                unreachable!("code mutation is reported as a permission denial");
            };
            assert!(
                message.contains(&contract_address.to_string())
                    && message.contains(&summary.code_hash.to_string())
                    && message.contains(&changed_code_hash.to_string()),
                "proved code-drift revalidation must identify the address and both hashes: {error:?}"
            );
        }
        assert!(
            state_tx
                .world
                .account(&authority)
                .expect("authority account")
                .metadata()
                .get(&marker)
                .is_none(),
            "{mutation} mutation must reject before the proved metadata write"
        );
        assert!(
            state_tx
                .world
                .smart_contract_state
                .get(&durable_path)
                .is_none(),
            "{mutation} mutation must reject before the proved StateMap write"
        );
    }

    {
        let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
        let mut block = state.block(header);
        let mut state_tx = block.transaction();
        overlay_built
            .apply(&mut state_tx, &authority)
            .expect("unchanged permission and binding must apply the proved host write");
        assert!(
            state_tx
                .world
                .account(&authority)
                .expect("authority account")
                .metadata()
                .get(&marker)
                .is_some(),
            "granted proved authorization must apply the queued metadata write"
        );
        assert_eq!(
            state_tx.world.smart_contract_state.get(&durable_path),
            Some(&durable_value),
            "granted proved authorization must apply the replayed StateMap write"
        );
    }

    state
        .world
        .smart_contract_state_mut_for_testing()
        .insert(durable_path, durable_value);
    assert!(
        !prepared_reads.is_current(&state.view()),
        "a conflicting predecessor write must invalidate the proved replay read snapshot"
    );
    let error = build_prepared_overlay_for_transaction_with_accounts_zk(
        &tx,
        state.view().accounts_snapshot(),
        &state.view(),
        true,
        &prepared_header,
        StreamingOverlayMetadata::default(),
        &mut ivm_cache,
        true,
        None,
    )
    .expect_err("the original proof must not authorize replay after a predecessor conflict");
    assert!(
        matches!(
            &error,
            OverlayBuildError::IvmProvedReplay(message)
                if message.contains("commitment mismatch")
                    || message.contains("deterministic IVM replay")
        ),
        "unexpected predecessor-conflict error: {error:?}"
    );

    let mut unbounded = vk_record.clone();
    unbounded.max_proof_bytes = 0;
    state.world.verifying_keys.insert(vk_id.clone(), unbounded);
    let error = build_overlay_for_transaction(&tx, &state.view())
        .expect_err("proved execution requires an explicit governed proof-size limit");
    assert!(
        matches!(
            &error,
            OverlayBuildError::ZkProof(message)
                if message.contains("governed max_proof_bytes")
        ),
        "unexpected unbounded-verifier error: {error:?}"
    );

    let mut withdrawn = vk_record;
    withdrawn.withdraw_height = Some(1);
    state.world.verifying_keys.insert(vk_id, withdrawn);
    let error = build_overlay_for_transaction(&tx, &state.view())
        .expect_err("a verifier withdrawn at the execution height must reject admission");
    assert!(
        matches!(
            &error,
            OverlayBuildError::ZkProof(message)
                if message.contains("not active at the execution height")
        ),
        "unexpected withdrawn-verifier error: {error:?}"
    );
}

#[test]
fn overlay_rejects_ivm_proved_backend_tag_mismatches_before_verify() {
    let overlay: iroha_primitives::const_vec::ConstVec<InstructionBox> = Vec::new().into();
    let (bytecode, _summary, code_hash, overlay_hash) = sample_zk_program_and_hash(&overlay);
    let events_commitment = Hash::new(b"events");
    let gas_policy_commitment = Hash::new(b"gas-policy");
    let fixture = crate::zk::test_utils::halo2_ivm_execution_envelope(
        code_hash,
        overlay_hash,
        events_commitment,
        gas_policy_commitment,
    );

    let (vk_id, vk_record) = halo2_vk_record(
        &fixture,
        "ivm_execution",
        "halo2/ipa:ivm-execution-v1",
        fixture.schema_hash,
        None,
    );

    let mut context = proved_test_context(&bytecode, 102, &vk_id, &vk_record);
    let wrong_ref_tx = context.transaction(
        &bytecode,
        &overlay,
        events_commitment,
        gas_policy_commitment,
        one_proof_attachment(
            "halo2/ipa",
            fixture.proof_box("halo2/ipa"),
            VerifyingKeyId::new("stark/fri", "ivm_execution"),
        ),
    );
    let err = build_overlay_for_transaction(&wrong_ref_tx, &context.state.view())
        .expect_err("mismatched attachment verifier-key backend must reject before lookup");
    assert!(matches!(
        err,
        OverlayBuildError::ZkProof(msg)
            if msg.contains("proof attachment verifier-key backend mismatch")
    ));

    let mut bad_record = vk_record;
    bad_record.backend = BackendTag::Stark;
    context
        .state
        .world
        .verifying_keys
        .insert(vk_id.clone(), bad_record);
    let bad_record_tx = context.transaction(
        &bytecode,
        &overlay,
        events_commitment,
        gas_policy_commitment,
        one_proof_attachment("halo2/ipa", fixture.proof_box("halo2/ipa"), vk_id),
    );
    let err = build_overlay_for_transaction(&bad_record_tx, &context.state.view())
        .expect_err("mismatched verifier record backend tag must reject before verify");
    assert!(matches!(
        err,
        OverlayBuildError::ZkProof(msg) if msg.contains("verifying key backend tag mismatch")
    ));
}

#[test]
#[cfg(feature = "zk-stark")]
fn overlay_accepts_stark_ivm_proved_binding_air_proof() {
    let overlay: iroha_primitives::const_vec::ConstVec<InstructionBox> = Vec::new().into();
    let (bytecode, summary, code_hash, overlay_hash) = sample_zk_program_and_hash(&overlay);

    let (backend, circuit_id, vk_box, vk_id, vk_record) = stark_vk_record();

    let context = proved_test_context(&bytecode, 103, &vk_id, &vk_record);
    let (events_commitment, gas_policy_commitment) =
        context.replay_commitments(&bytecode, &overlay, &summary, overlay_hash, &vk_record);
    let proof_box = crate::zk::prove_stark_fri_ivm_execution_envelope(
        backend,
        circuit_id,
        &vk_box,
        code_hash,
        overlay_hash,
        events_commitment,
        gas_policy_commitment,
    )
    .expect("STARK binding AIR proof");
    let tx = context.transaction(
        &bytecode,
        &overlay,
        events_commitment,
        gas_policy_commitment,
        one_proof_attachment(backend, proof_box, vk_id),
    );

    let overlay_built = build_overlay_for_transaction(&tx, &context.state.view())
        .expect("proved execution overlay");
    let built: Vec<InstructionBox> = overlay_built.instructions().cloned().collect();
    assert_eq!(built.as_slice(), overlay.as_ref());
}

#[test]
#[cfg(feature = "zk-stark")]
fn overlay_stark_prover_rejects_circuit_mismatch() {
    let overlay: iroha_primitives::const_vec::ConstVec<InstructionBox> = Vec::new().into();
    let (bytecode, summary, code_hash, overlay_hash) = sample_zk_program_and_hash(&overlay);

    let (backend, _circuit_id, vk_box, vk_id, vk_record) = stark_vk_record();

    let context = proved_test_context(&bytecode, 104, &vk_id, &vk_record);
    let (events_commitment, gas_policy_commitment) =
        context.replay_commitments(&bytecode, &overlay, &summary, overlay_hash, &vk_record);

    let err = crate::zk::prove_stark_fri_ivm_execution_envelope(
        backend,
        "stark/fri/sha256-goldilocks:not-ivm-execution-v1",
        &vk_box,
        code_hash,
        overlay_hash,
        events_commitment,
        gas_policy_commitment,
    )
    .expect_err("mismatched STARK circuit must be rejected");
    assert!(
        err.contains("circuit_id mismatch")
            || err.contains("circuit id mismatch")
            || err.contains("STARK IVM execution proving requires"),
        "unexpected mismatch error: {err}"
    );
}

#[test]
fn overlay_rejects_ivm_proved_when_commitments_mismatch() {
    let overlay: iroha_primitives::const_vec::ConstVec<InstructionBox> = Vec::new().into();
    let (bytecode, summary, code_hash, overlay_hash) = sample_zk_program_and_hash(&overlay);
    let vk_fixture = crate::zk::test_utils::halo2_ivm_execution_envelope(
        code_hash,
        overlay_hash,
        Hash::new(b"vk-events"),
        Hash::new(b"vk-gas-policy"),
    );

    let (vk_id, vk_record) = halo2_vk_record(
        &vk_fixture,
        "ivm_execution",
        "halo2/ipa:ivm-execution-v1",
        vk_fixture.schema_hash,
        None,
    );

    let mut context = proved_test_context(&bytecode, 105, &vk_id, &vk_record);
    let (expected_events_commitment, expected_gas_policy_commitment) =
        context.replay_commitments(&bytecode, &overlay, &summary, overlay_hash, &vk_record);

    // Let oversized public-input metadata reach the shared envelope validator instead of
    // the existing outer proof-size guard.
    context.state.zk.halo2.max_envelope_bytes = usize::MAX;
    context.state.zk.halo2.max_proof_bytes = usize::MAX;

    let build_tx = |events_commitment: Hash,
                    gas_policy_commitment: Hash,
                    mutate_envelope: Option<fn(&mut ZkOpenVerifyEnvelope)>| {
        let fixture = crate::zk::test_utils::halo2_ivm_execution_envelope(
            code_hash,
            overlay_hash,
            events_commitment,
            gas_policy_commitment,
        );
        let mut proof_box = fixture.proof_box("halo2/ipa");
        if let Some(mutate) = mutate_envelope {
            proof_box = mutate_open_verify_envelope_proof_box(proof_box, mutate);
        }
        context.transaction(
            &bytecode,
            &overlay,
            events_commitment,
            gas_policy_commitment,
            one_proof_attachment("halo2/ipa", proof_box, vk_id.clone()),
        )
    };

    let invalid_envelope_cases: [(&str, fn(&mut ZkOpenVerifyEnvelope), &str); 6] = [
        (
            "empty circuit id",
            |env| env.circuit_id.clear(),
            "circuit id is empty",
        ),
        (
            "zero verifier-key hash",
            |env| env.vk_hash = [0u8; 32],
            "verifier-key hash is zero",
        ),
        (
            "empty public inputs",
            |env| env.public_inputs.clear(),
            "public inputs are empty",
        ),
        (
            "oversized public inputs",
            |env| {
                env.public_inputs = vec![
                    0xA5;
                    iroha_data_model::zk::OPEN_VERIFY_DEFAULT_MAX_PUBLIC_INPUT_BYTES
                        + 1
                ];
            },
            "public inputs length",
        ),
        (
            "empty proof bytes",
            |env| env.proof_bytes.clear(),
            "proof bytes are empty",
        ),
        (
            "auxiliary bytes",
            |env| env.aux = b"ignored-hint".to_vec(),
            "auxiliary bytes must be empty",
        ),
    ];
    for (label, mutate, expected_msg) in invalid_envelope_cases {
        let tx = build_tx(
            expected_events_commitment,
            expected_gas_policy_commitment,
            Some(mutate),
        );
        let err = match build_overlay_for_transaction(&tx, &context.state.view()) {
            Ok(_) => panic!("{label} must be rejected"),
            Err(err) => err,
        };
        assert!(
            matches!(
                &err,
                OverlayBuildError::ZkProof(msg)
                    if msg.contains("invalid OpenVerifyEnvelope")
                        && msg.contains(expected_msg)
            ),
            "unexpected {label} error: {err:?}"
        );
    }

    let bad_events_tx = build_tx(
        Hash::new(b"bad-events"),
        expected_gas_policy_commitment,
        None,
    );
    let err = build_overlay_for_transaction(&bad_events_tx, &context.state.view())
        .expect_err("events commitment mismatch must be rejected");
    assert!(
        matches!(
            &err,
            OverlayBuildError::IvmProvedReplay(msg)
                if msg.contains("events commitment mismatch")
        ),
        "unexpected error: {err:?}"
    );

    let bad_gas_policy_tx = build_tx(
        expected_events_commitment,
        Hash::new(b"bad-gas-policy"),
        None,
    );
    let err = build_overlay_for_transaction(&bad_gas_policy_tx, &context.state.view())
        .expect_err("gas policy commitment mismatch must be rejected");
    assert!(
        matches!(
            &err,
            OverlayBuildError::IvmProvedReplay(msg)
                if msg.contains("gas policy commitment mismatch")
        ),
        "unexpected error: {err:?}"
    );
}

#[test]
fn overlay_rejects_ivm_proved_when_overlay_hash_mismatches() {
    use iroha_data_model::{isi::Log, level::Level};

    let overlay_ok: iroha_primitives::const_vec::ConstVec<InstructionBox> = Vec::new().into();
    let overlay_bad: iroha_primitives::const_vec::ConstVec<InstructionBox> =
        vec![InstructionBox::from(Log {
            level: Level::INFO,
            msg: "tampered".to_owned(),
        })]
        .into();

    let (bytecode, _summary, code_hash, overlay_ok_hash) = sample_zk_program_and_hash(&overlay_ok);
    let events_commitment = Hash::new(b"events");
    let gas_policy_commitment = Hash::new(b"gas-policy");
    let fixture = crate::zk::test_utils::halo2_ivm_execution_envelope(
        code_hash,
        overlay_ok_hash,
        events_commitment,
        gas_policy_commitment,
    );

    let (vk_id, vk_record) = halo2_vk_record(
        &fixture,
        "ivm_execution",
        "halo2/ipa:ivm-execution-v1",
        fixture.schema_hash,
        None,
    );

    let context = proved_test_context(&bytecode, 108, &vk_id, &vk_record);
    let tx = context.transaction(
        &bytecode,
        &overlay_bad,
        events_commitment,
        gas_policy_commitment,
        one_proof_attachment("halo2/ipa", fixture.proof_box("halo2/ipa"), vk_id),
    );

    let err = build_overlay_for_transaction(&tx, &context.state.view())
        .expect_err("overlay hash mismatch must be rejected");
    assert!(matches!(
        err,
        OverlayBuildError::ZkProof(msg) if msg.contains("proof public inputs do not match")
    ));
}

#[test]
fn overlay_rejects_ivm_proved_when_vk_schema_hash_mismatches() {
    let overlay: iroha_primitives::const_vec::ConstVec<InstructionBox> = Vec::new().into();
    let (bytecode, _summary, code_hash, overlay_hash) = sample_zk_program_and_hash(&overlay);
    let events_commitment = Hash::new(b"events");
    let gas_policy_commitment = Hash::new(b"gas-policy");
    let fixture = crate::zk::test_utils::halo2_ivm_execution_envelope(
        code_hash,
        overlay_hash,
        events_commitment,
        gas_policy_commitment,
    );

    let (vk_id, vk_record) = halo2_vk_record(
        &fixture,
        "ivm_execution",
        "halo2/ipa:ivm-execution-v1",
        *Hash::new(b"wrong-schema").as_ref(),
        None,
    );

    let context = proved_test_context(&bytecode, 109, &vk_id, &vk_record);
    let tx = context.transaction(
        &bytecode,
        &overlay,
        events_commitment,
        gas_policy_commitment,
        one_proof_attachment("halo2/ipa", fixture.proof_box("halo2/ipa"), vk_id),
    );

    let err = build_overlay_for_transaction(&tx, &context.state.view())
        .expect_err("schema hash mismatch must be rejected");
    assert!(matches!(
        err,
        OverlayBuildError::ZkProof(msg) if msg.contains("verifying key schema hash mismatch")
    ));
}

#[test]
fn overlay_rejects_ivm_proved_when_replay_overlay_mismatches() {
    use iroha_data_model::{isi::Log, level::Level};

    let overlay: iroha_primitives::const_vec::ConstVec<InstructionBox> =
        vec![InstructionBox::from(Log {
            level: Level::INFO,
            msg: "tampered".to_owned(),
        })]
        .into();

    let (bytecode, summary, code_hash, overlay_hash) = sample_zk_program_and_hash(&overlay);
    let vk_fixture = crate::zk::test_utils::halo2_ivm_execution_envelope(
        code_hash,
        overlay_hash,
        Hash::new(b"vk-events"),
        Hash::new(b"vk-gas-policy"),
    );

    let (vk_id, vk_record) = halo2_vk_record(
        &vk_fixture,
        "ivm_execution",
        "halo2/ipa:ivm-execution-v1",
        vk_fixture.schema_hash,
        None,
    );

    let context = proved_test_context(&bytecode, 110, &vk_id, &vk_record);
    let (events_commitment, gas_policy_commitment) =
        context.replay_commitments(&bytecode, &overlay, &summary, overlay_hash, &vk_record);
    let fixture = crate::zk::test_utils::halo2_ivm_execution_envelope(
        code_hash,
        overlay_hash,
        events_commitment,
        gas_policy_commitment,
    );
    let tx = context.transaction(
        &bytecode,
        &overlay,
        events_commitment,
        gas_policy_commitment,
        one_proof_attachment("halo2/ipa", fixture.proof_box("halo2/ipa"), vk_id),
    );

    let err = build_overlay_for_transaction(&tx, &context.state.view())
        .expect_err("overlay replay mismatch must be rejected");
    assert!(
        matches!(
            &err,
            OverlayBuildError::IvmProvedReplay(msg)
                if msg.contains("deterministic IVM replay")
        ),
        "unexpected error: {err:?}"
    );
}

#[test]
fn derive_ivm_proved_payload_matches_replay_commitments() {
    use std::sync::Arc;

    let (program, _header_len, _meta) = sample_program_zk_mode();
    let bytecode = IvmBytecode::from_compiled(program);

    let kp = checked_keypair();
    let authority = AccountId::new(kp.public_key().clone());
    let domain =
        Domain::new(DomainId::try_new("wonderland", "universal").unwrap()).build(&authority);
    let account = build_wonderland_account(&authority);
    let mut world = crate::state::World::with([domain], [account], []);
    let contract_address = bind_sample_raw_contract(&mut world, &authority, &bytecode, 111);

    let kura = crate::kura::Kura::blank_kura_for_testing();
    let query = crate::query::store::LiveQueryStore::start_test();
    let mut state = crate::state::State::new_for_testing(world, Arc::clone(&kura), query);
    state.zk.halo2.enabled = true;

    let mut metadata = iroha_data_model::metadata::Metadata::default();
    bind_sample_raw_metadata(&mut metadata, &contract_address);

    let tx = TransactionBuilder::new(
        state.chain_id.clone(),
        authority.clone(),
        test_fee_payment(),
    )
    .with_metadata(metadata.clone())
    .with_executable(Executable::Ivm(bytecode.clone()))
    .sign(kp.private_key());

    let mut vk_record = VerifyingKeyRecord::new(
        1,
        "halo2/ipa:ivm-execution-v1",
        BackendTag::Halo2IpaPasta,
        "pasta",
        crate::zk::ivm_execution_public_inputs_schema_hash(),
        [0u8; 32],
    );
    vk_record.gas_schedule_id = Some("sched_0".to_owned());

    let proved = derive_ivm_proved_payload_from_ivm_execution(&state.view(), &tx, &vk_record)
        .expect("derive proved payload");

    let tx_proved = TransactionBuilder::new(state.chain_id.clone(), authority, test_fee_payment())
        .with_metadata(metadata)
        .with_executable(Executable::IvmProved(IvmProved {
            bytecode: proved.bytecode.clone(),
            overlay: proved.overlay.clone(),
            events_commitment: proved.events_commitment,
            gas_policy_commitment: proved.gas_policy_commitment,
        }))
        .sign(kp.private_key());

    let mut ivm_cache = crate::smartcontracts::ivm::cache::IvmCache::new();
    let summary = ivm_cache
        .summarize_program(proved.bytecode.as_ref())
        .expect("summarize IVM program");

    let overlay_hash = {
        let bytes = norito::to_bytes(&proved.overlay).expect("encode overlay");
        Hash::new(&bytes)
    };

    let replay = replay_ivm_proved_overlay(
        &state.view(),
        &tx_proved,
        &summary,
        TEST_GAS_LIMIT,
        overlay_hash,
    )
    .expect("replay proved overlay");

    assert_eq!(
        proved.events_commitment, replay.events_commitment,
        "events commitment should match deterministic replay"
    );

    let expected_gas_policy_commitment = expected_ivm_gas_policy_commitment(
        summary.code_hash,
        overlay_hash,
        &vk_record.circuit_id,
        vk_record.version,
        vk_record
            .gas_schedule_id
            .as_deref()
            .expect("gas schedule id"),
        TEST_GAS_LIMIT,
        replay.gas_used,
        replay.trace_hash,
    );
    assert_eq!(
        proved.gas_policy_commitment, expected_gas_policy_commitment,
        "gas policy commitment should match deterministic replay"
    );
}

#[test]
fn derive_ivm_proved_payload_dispatches_contract_entrypoint_metadata() {
    use std::sync::Arc;

    let compiler =
        ivm::KotodamaCompiler::new_with_options(ivm::kotodama::compiler::CompilerOptions {
            force_zk: true,
            max_cycles: 10_000,
            mode: ivm::kotodama::compiler::CompilerMode::Production,
            ..ivm::kotodama::compiler::CompilerOptions::default()
        });
    let (program, manifest) = compiler
        .compile_source_with_manifest(
            r#"
seiyaku DeriveDispatch {
  error enum DispatchError {
    UnexpectedEntrypoint = 1,
    InvalidAmount = 2,
  }

  kotoage fn main() -> int authorize("DeriveDispatch") {
    require(false, DispatchError::UnexpectedEntrypoint);
    return 0;
  }

  kotoage fn open(int amount) -> int authorize("DeriveDispatch") {
    require(amount == 7, DispatchError::InvalidAmount);
    ledger::account::set_detail(
      account: context::authority(),
      key: Name::parse("derive_dispatch_open"),
      value: Json::parse("{\"entrypoint\":\"open\"}")
    );
    return amount;
  }

  kotoage fn restricted() -> int authorize("AssetOps") {
    return 0;
  }
}
"#,
        )
        .expect("compile ZK-mode contract artifact");
    let bytecode = IvmBytecode::from_compiled(program.clone());

    let kp = checked_keypair();
    let authority = AccountId::new(kp.public_key().clone());
    let domain =
        Domain::new(DomainId::try_new("wonderland", "universal").unwrap()).build(&authority);
    let account = build_wonderland_account(&authority);
    let mut world = crate::state::World::with([domain], [account], []);
    let contract_address = ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        &authority,
        94,
        iroha_data_model::nexus::DataSpaceId::UNIVERSAL,
    )
    .expect("derive proved-payload contract address");
    let code_hash = manifest.code_hash.expect("verified code hash");
    world.contract_code.insert(code_hash, program);
    world.contract_manifests.insert(code_hash, manifest);
    world
        .contract_instances
        .insert(contract_address.clone(), code_hash);
    let mut permissions = iroha_data_model::permission::Permissions::new();
    assert!(
        permissions.insert(iroha_data_model::permission::Permission::new(
            "DeriveDispatch".to_owned(),
            iroha_primitives::json::Json::new(()),
        )),
        "fixture permission should be newly granted"
    );
    world
        .account_permissions_mut_for_testing()
        .insert(authority.clone(), permissions);

    let kura = crate::kura::Kura::blank_kura_for_testing();
    let query = crate::query::store::LiveQueryStore::start_test();
    let mut state = crate::state::State::new_for_testing(world, Arc::clone(&kura), query);
    state.zk.halo2.enabled = true;

    let mut metadata = iroha_data_model::metadata::Metadata::default();
    metadata.insert(
        "contract_entrypoint".parse().expect("metadata key"),
        iroha_primitives::json::Json::new("open"),
    );
    metadata.insert(
        "contract_payload".parse().expect("metadata key"),
        iroha_primitives::json::Json::new(norito::json!({ "amount": "7" })),
    );
    metadata.insert(
        "contract_address".parse().expect("metadata key"),
        iroha_primitives::json::Json::new(contract_address.to_string()),
    );

    let tx = TransactionBuilder::new(
        state.chain_id.clone(),
        authority.clone(),
        test_fee_payment(),
    )
    .with_metadata(metadata)
    .with_executable(Executable::Ivm(bytecode.clone()))
    .sign(kp.private_key());

    let mut vk_record = VerifyingKeyRecord::new(
        1,
        "halo2/ipa:ivm-execution-v1",
        BackendTag::Halo2IpaPasta,
        "pasta",
        crate::zk::ivm_execution_public_inputs_schema_hash(),
        [0u8; 32],
    );
    vk_record.gas_schedule_id = Some("sched_0".to_owned());

    let proved = derive_ivm_proved_payload_from_ivm_execution(&state.view(), &tx, &vk_record)
        .expect("derive proved payload using contract entrypoint metadata");

    let expected: InstructionBox = iroha_data_model::isi::SetKeyValue::account(
        authority.clone(),
        "derive_dispatch_open".parse().expect("valid marker"),
        iroha_primitives::json::Json::from(norito::json!({ "entrypoint": "open" })),
    )
    .into();
    assert_eq!(proved.overlay.as_ref(), &[expected]);

    let mut restricted_metadata = iroha_data_model::metadata::Metadata::default();
    restricted_metadata.insert(
        "contract_entrypoint".parse().expect("metadata key"),
        iroha_primitives::json::Json::new("restricted"),
    );
    restricted_metadata.insert(
        "contract_address".parse().expect("metadata key"),
        iroha_primitives::json::Json::new(contract_address.to_string()),
    );
    let restricted_tx =
        TransactionBuilder::new(state.chain_id.clone(), authority, test_fee_payment())
            .with_metadata(restricted_metadata)
            .with_executable(Executable::Ivm(bytecode))
            .sign(kp.private_key());
    let err =
        derive_ivm_proved_payload_from_ivm_execution(&state.view(), &restricted_tx, &vk_record)
            .expect_err("proved derivation must enforce protected entrypoint permissions");
    assert!(
        matches!(
            &err,
            OverlayBuildError::ContractCall(message)
                if message.contains("requires permission `AssetOps`")
        ),
        "unexpected permission error: {err:?}"
    );
}

#[test]
fn ivm_proved_replay_rejects_nested_or_mismatched_authorization_context() {
    let (authority, _) = gen_account_in("wonderland");
    let (other_authority, _) = gen_account_in("wonderland");
    let root_address = ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        &authority,
        1,
        DataSpaceId::UNIVERSAL,
    )
    .expect("derive root contract address");
    let child_address = ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        &authority,
        2,
        DataSpaceId::UNIVERSAL,
    )
    .expect("derive child contract address");
    let root_authorization = ContractEntrypointAuthorizationSnapshot::new(
        authority.clone(),
        "run".to_owned(),
        Some("RootPermission".to_owned()),
        &code::BoundContractIdentity {
            contract_address: root_address.clone(),
            contract_alias: None,
            contract_alias_binding: None,
            code_hash: Hash::new(b"proved-root-code"),
        },
    );
    let root_context = crate::executor::ContractRuntimeExecutionContext {
        contract_address: root_address.clone(),
        contract_subject: root_address.subject_id(),
        contract_alias: None,
        entrypoint: "run".to_owned(),
    };
    let instruction: InstructionBox = iroha_data_model::isi::Log::new(
        iroha_logger::Level::INFO,
        "proved authorization invariant".to_owned(),
    )
    .into();
    let queued =
        |effect_authority: AccountId,
         contract_runtime_context: Option<crate::executor::ContractRuntimeExecutionContext>,
         entrypoint_authorization: Option<ContractEntrypointAuthorizationSnapshot>| {
            crate::smartcontracts::ivm::host::QueuedInstruction {
                instruction: instruction.clone(),
                authority: effect_authority,
                contract_runtime_context,
                entrypoint_authorization,
            }
        };

    let exact = queued(
        root_context.contract_subject.clone(),
        Some(root_context.clone()),
        Some(root_authorization.clone()),
    );
    validate_ivm_proved_queued_authorization(
        &[exact],
        &authority,
        &root_context,
        &root_authorization,
    )
    .expect("exact top-level proved authorization must be retained");

    let child_authorization = ContractEntrypointAuthorizationSnapshot::new(
        root_address.subject_id(),
        "write".to_owned(),
        Some("ChildPermission".to_owned()),
        &code::BoundContractIdentity {
            contract_address: child_address.clone(),
            contract_alias: None,
            contract_alias_binding: None,
            code_hash: Hash::new(b"proved-child-code"),
        },
    )
    .with_parent(Some(root_authorization.clone()));
    let child_context = crate::executor::ContractRuntimeExecutionContext {
        contract_subject: child_address.subject_id(),
        contract_address: child_address,
        contract_alias: None,
        entrypoint: "write".to_owned(),
    };
    let adversarial = [
        (
            "nested authorization",
            queued(
                root_address.subject_id(),
                Some(child_context),
                Some(child_authorization),
            ),
        ),
        (
            "changed effect authority",
            queued(
                other_authority,
                Some(root_context.clone()),
                Some(root_authorization.clone()),
            ),
        ),
        (
            "missing runtime context",
            queued(
                root_context.contract_subject.clone(),
                None,
                Some(root_authorization.clone()),
            ),
        ),
        (
            "missing authorization snapshot",
            queued(
                root_context.contract_subject.clone(),
                Some(root_context.clone()),
                None,
            ),
        ),
    ];
    for (label, queued) in adversarial {
        let error = validate_ivm_proved_queued_authorization(
            &[queued],
            &authority,
            &root_context,
            &root_authorization,
        )
        .expect_err(label);
        assert!(
            matches!(
                &error,
                OverlayBuildError::ZkProof(message)
                    if message.contains("only exact top-level authorization")
                        && message.contains("nested or mismatched contexts are forbidden")
            ),
            "unexpected {label} error: {error:?}"
        );
    }

    let nested_root = root_authorization
        .clone()
        .with_parent(Some(root_authorization.clone()));
    validate_ivm_proved_queued_authorization(&[], &authority, &root_context, &nested_root)
        .expect_err("proved replay root authorization must itself be top-level");
}

#[test]
fn proved_contract_permission_denies_before_argument_decode_or_proof_validation() {
    let compiler =
        ivm::KotodamaCompiler::new_with_options(ivm::kotodama::compiler::CompilerOptions {
            force_zk: true,
            max_cycles: 10_000,
            ..ivm::kotodama::compiler::CompilerOptions::default()
        });
    let (program, manifest) = compiler
        .compile_source_with_manifest(
            r#"
seiyaku ProtectedProved {
  kotoage fn write(int value) authorize("CanWriteProved") {
    let _value = value;
  }
}
"#,
        )
        .expect("compile protected ZK-mode contract");
    let (authority, keypair) = gen_account_in("wonderland");
    let domain = iroha_data_model::domain::Domain::new(
        DomainId::try_new("wonderland", "universal").expect("valid domain"),
    )
    .build(&authority);
    let account = build_wonderland_account(&authority);
    let contract_address = ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        &authority,
        93,
        iroha_data_model::nexus::DataSpaceId::UNIVERSAL,
    )
    .expect("derive protected proved-call contract address");
    let code_hash = manifest.code_hash.expect("verified code hash");
    let mut world = crate::state::World::with([domain], [account], []);
    world.contract_code.insert(code_hash, program.clone());
    world.contract_manifests.insert(code_hash, manifest);
    world
        .contract_instances
        .insert(contract_address.clone(), code_hash);
    let mut state = State::new_with_chain(
        world,
        crate::kura::Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
        ChainId::from("protected-proved-overlay"),
    );
    state.zk.halo2.enabled = true;

    let mut metadata = Metadata::default();
    metadata.insert(
        "contract_entrypoint".parse().expect("metadata key"),
        Json::new("write"),
    );
    metadata.insert(
        "contract_payload".parse().expect("metadata key"),
        Json::from(norito::json!({ "value": "9" })),
    );
    metadata.insert(
        "contract_address".parse().expect("metadata key"),
        Json::new(contract_address.to_string()),
    );
    let transaction = TransactionBuilder::new(
        ChainId::from("protected-proved-overlay"),
        authority,
        test_fee_payment(),
    )
    .with_metadata(metadata)
    .with_executable(Executable::IvmProved(
        iroha_data_model::transaction::IvmProved {
            bytecode: IvmBytecode::from_compiled(program),
            overlay: Vec::<InstructionBox>::new().into(),
            events_commitment: Hash::new(b"unverified-events"),
            gas_policy_commitment: Hash::new(b"unverified-gas"),
        },
    ))
    .sign(keypair.private_key());

    ivm::reset_argument_record_decode_count();
    let error = build_overlay_for_transaction(&transaction, &state.view())
        .expect_err("missing permission must reject before inspecting the proof");
    assert!(
        matches!(
            &error,
            OverlayBuildError::ContractCall(message)
                if message.contains("CanWriteProved")
        ),
        "permission denial must win over proof-validation errors: {error:?}"
    );
    assert_eq!(
        ivm::argument_record_decode_count(),
        0,
        "denied proved-call arguments must remain undecoded"
    );
}

fn sample_program() -> (Vec<u8>, usize, ivm::ProgramMetadata) {
    let meta = ivm::ProgramMetadata {
        max_cycles: 1,
        version_minor: 1,
        ..ivm::ProgramMetadata::default()
    };
    let mut program = meta.encode();
    program.extend_from_slice(&sample_contract_interface(0).encode_section());
    program.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());
    let parsed = ivm::ProgramMetadata::parse(&program).expect("parse sample program");
    (program, parsed.header_len, parsed.metadata)
}

fn sample_program_zk_mode() -> (Vec<u8>, usize, ivm::ProgramMetadata) {
    let meta = ivm::ProgramMetadata {
        max_cycles: 1,
        version_minor: 1,
        mode: ivm::ivm_mode::ZK,
        ..ivm::ProgramMetadata::default()
    };
    let mut program = meta.encode();
    program.extend_from_slice(
        &sample_contract_interface(ivm::CONTRACT_FEATURE_BIT_ZK).encode_section(),
    );
    program.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());
    let parsed = ivm::ProgramMetadata::parse(&program).expect("parse sample program");
    (program, parsed.header_len, parsed.metadata)
}

fn sample_contract_interface(features_bitmap: u64) -> ivm::EmbeddedContractInterfaceV1 {
    ivm::EmbeddedContractInterfaceV1 {
        seiyaku_name: "OverlayFixture".to_owned(),
        compiler_fingerprint: "iroha-core-overlay-tests".to_owned(),
        abi_hash: ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1),
        features_bitmap,
        access_set_hints: None,
        kotoba: Vec::new(),
        entrypoints: vec![ivm::EmbeddedEntrypointDescriptor {
            name: "main".to_owned(),
            kind: iroha_data_model::smart_contract::manifest::EntryPointKind::Kotoage,
            params: Vec::new(),
            argument_schema: None,
            return_type: None,
            return_schema: None,
            permission: Some("CanInvokeOverlayFixture".to_owned()),
            read_keys: Vec::new(),
            write_keys: Vec::new(),
            access_hints_complete: Some(true),
            access_hints_skipped: Vec::new(),
            triggers: Vec::new(),
            entry_pc: 0,
        }],
        error_codes: Vec::new(),
        states: Vec::new(),
    }
}

fn bind_sample_raw_contract(
    world: &mut crate::state::World,
    authority: &AccountId,
    bytecode: &IvmBytecode,
    nonce: u64,
) -> ContractAddress {
    let verified = ivm::verify_contract_artifact(bytecode.as_ref())
        .expect("sample raw contract artifact must verify");
    let code_hash = verified.code_hash;
    let address = ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        authority,
        nonce,
        DataSpaceId::UNIVERSAL,
    )
    .expect("derive sample raw contract address");
    world
        .contract_code
        .insert(code_hash, bytecode.as_ref().to_vec());
    world
        .contract_manifests
        .insert(code_hash, verified.manifest);
    world.contract_instances.insert(address.clone(), code_hash);
    let mut permissions = iroha_data_model::permission::Permissions::new();
    assert!(
        permissions.insert(iroha_data_model::permission::Permission::new(
            "CanInvokeOverlayFixture".to_owned(),
            iroha_primitives::json::Json::new(()),
        ))
    );
    world
        .account_permissions_mut_for_testing()
        .insert(authority.clone(), permissions);
    address
}

fn bind_sample_raw_metadata(metadata: &mut Metadata, address: &ContractAddress) {
    metadata.insert(
        "contract_entrypoint".parse().expect("metadata key"),
        Json::new("main"),
    );
    metadata.insert(
        "contract_address".parse().expect("metadata key"),
        Json::new(address.to_string()),
    );
}

fn norito_blob<T: norito::NoritoSerialize>(value: &T) -> Vec<u8> {
    norito::to_bytes(value).expect("norito encode payload with header")
}

fn make_tlv(type_id: u16, payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(2 + 1 + 4 + payload.len() + 32);
    v.extend_from_slice(&type_id.to_be_bytes());
    v.push(1u8);
    let payload_len =
        u32::try_from(payload.len()).expect("payload length must fit into u32 for TLV");
    v.extend_from_slice(&payload_len.to_be_bytes());
    v.extend_from_slice(payload);
    let hash = Hash::new(payload);
    v.extend_from_slice(hash.as_ref());
    v
}
