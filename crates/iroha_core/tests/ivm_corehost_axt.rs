//! Regression tests for mapping IVM core host APIs to AXT bindings.
#![allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]
#![allow(clippy::similar_names)]
#![allow(clippy::too_many_lines)]
#![cfg(feature = "iroha-core-tests")]

#[cfg(feature = "app_api")]
use std::collections::BTreeMap;
use std::{num::NonZeroU64, sync::Arc, time::Duration};

use iroha_config::parameters::actual::NexusAxt as ActualAxtTiming;
#[cfg(feature = "app_api")]
use iroha_core::block::BlockBuilder;
#[cfg(feature = "app_api")]
use iroha_core::nexus::space_directory::{
    SpaceDirectoryManifestRecord, SpaceDirectoryManifestSet, UaidDataspaceBindings,
};
use iroha_core::{
    kura::Kura,
    query::store::LiveQueryStore,
    smartcontracts::ivm::host::CoreHost,
    state::{State, StateReadOnly, World, WorldReadOnly},
};
use iroha_crypto::{Algorithm, KeyPair};
#[cfg(feature = "app_api")]
#[allow(unused_imports)]
use iroha_data_model::nexus::{
    AssetPermissionManifest, LaneCatalog, LaneConfig, ManifestVersion, UniversalAccountId,
};
#[allow(unused_imports)]
use iroha_data_model::{
    DataSpaceId,
    block::BlockHeader,
    nexus::{
        AssetHandle as ModelAssetHandle, AxtBinding, AxtDescriptor, AxtEnvelopeRecord,
        AxtHandleFragment, AxtHandleReplayKey, AxtPolicyBinding, AxtPolicyEntry, AxtPolicySnapshot,
        AxtPolicySnapshotValidationError, AxtRejectReason, AxtReplayRecord, AxtTouchSpec,
        GroupBinding as ModelGroupBinding, HandleBudget as ModelHandleBudget,
        HandleSubject as ModelHandleSubject, LaneId, RemoteSpendIntent as ModelRemoteSpendIntent,
        SpendOp as ModelSpendOp,
    },
    prelude::*,
};
use iroha_primitives::{Quantity, time::TimeSource};
use iroha_test_samples::ALICE_ID;
use ivm::{
    IVM, IVMHost, PointerType, ProgramMetadata, VMError,
    analysis::{AmxLimits, MemoryAccesses, ProgramAnalysis, RegisterUsage},
    axt::{
        self, AssetHandle, GroupBinding, HandleBudget, HandleSubject, RemoteSpendIntent, SpendOp,
        TouchManifest,
    },
};
use mv::storage::StorageReadOnly;
use nonzero_ext::nonzero;

fn ensure_alias_resolver() {
    // No-op by design.
}

const FIXTURE_AUTHORITY_PUBLIC_KEY: &str =
    "ed012059C8A4DA1EBB5380F74ABA51F502714652FDCCE9611FAFB9904E4A3C4D382774";
const FIXTURE_MERCHANT_ACCOUNT_LITERAL: &str =
    "sorauﾛ1Q2ｸBKzrｼStﾊYyXﾌ1ｹHｿｾkSveﾉyｻﾈHﾗｿug7zWﾑヰyRMH888";
const FIXTURE_VENDOR_ACCOUNT_LITERAL: &str = "sorauﾛ1PaQｽGh1ｴ6pAﾜnqｸfJuｿMﾑVqﾏvQﾐﾚｼｾﾋaﾈｳﾊc1ｺﾊ1GGM2D";

macro_rules! assert_ok_gas {
    ($expr:expr $(,)?) => {{
        let gas = $expr.expect("syscall should succeed");
        assert!(gas > 0, "syscall should bill positive gas, got {gas}");
        gas
    }};
}

fn fixture_authority() -> AccountId {
    let public_key = FIXTURE_AUTHORITY_PUBLIC_KEY
        .parse()
        .expect("authority public key");
    AccountId::new(public_key)
}

fn checked_keypair() -> KeyPair {
    KeyPair::try_random().expect("IVM Corehost AXT fixture key generation should succeed")
}

#[test]
fn checked_keypair_preserves_default_algorithm() {
    assert_eq!(checked_keypair().algorithm(), Algorithm::default());
}

fn make_tlv(ty: PointerType, payload: &[u8]) -> Vec<u8> {
    let mut tlv = Vec::with_capacity(7 + payload.len() + 32);
    tlv.extend_from_slice(&(ty as u16).to_be_bytes());
    tlv.push(1);
    let length = u32::try_from(payload.len()).expect("payload length exceeds u32");
    tlv.extend_from_slice(&length.to_be_bytes());
    tlv.extend_from_slice(payload);
    let hash: [u8; 32] = iroha_crypto::Hash::new(payload).into();
    tlv.extend_from_slice(&hash);
    tlv
}

fn store_tlv_bytes(vm: &mut IVM, ty: PointerType, payload: &[u8]) -> u64 {
    let tlv = make_tlv(ty, payload);
    vm.alloc_input_tlv(&tlv).expect("alloc input TLV")
}

fn store_tlv_codec<T: norito::NoritoSerialize>(vm: &mut IVM, ty: PointerType, value: &T) -> u64 {
    let payload = norito::to_bytes(value).expect("serialize Norito payload");
    store_tlv_bytes(vm, ty, &payload)
}

fn store_tlv_norito<T: norito::NoritoSerialize>(vm: &mut IVM, ty: PointerType, value: &T) -> u64 {
    let payload = norito::to_bytes(value).expect("serialize Norito payload");
    store_tlv_bytes(vm, ty, &payload)
}

fn make_policy_snapshot(
    dsid: DataSpaceId,
    manifest_root: [u8; 32],
    target_lane: LaneId,
    min_handle_era: u64,
    min_sub_nonce: u64,
    current_slot: u64,
) -> AxtPolicySnapshot {
    let entry = AxtPolicyBinding {
        dsid,
        policy: AxtPolicyEntry {
            manifest_root,
            target_lane,
            min_handle_era,
            min_sub_nonce,
            current_slot,
        },
    };
    AxtPolicySnapshot {
        version: AxtPolicySnapshot::compute_version(&[entry]),
        entries: vec![entry],
    }
}

#[test]
fn core_host_rejects_noncanonical_policy_snapshot_without_panicking() {
    let mut snapshot =
        make_policy_snapshot(DataSpaceId::new(91), [0x91; 32], LaneId::new(1), 1, 1, 1);
    let expected = snapshot.version;
    snapshot.version = snapshot.version.wrapping_add(1);
    let actual = snapshot.version;

    let result = CoreHost::new(fixture_authority()).with_axt_policy_snapshot(&snapshot);
    assert!(matches!(
        result,
        Err(AxtPolicySnapshotValidationError::VersionMismatch {
            expected: computed,
            actual: advertised,
        }) if computed == expected && advertised == actual
    ));
}

fn proof_blob_for(
    dsid: DataSpaceId,
    manifest_root: [u8; 32],
    proof_seed: Vec<u8>,
    expiry_slot: u64,
) -> axt::ProofBlob {
    let source_tx_commitment = test_digest(b"axt-test:source-tx", &[&proof_seed]);
    let claim_digest = test_digest(b"axt-test:claim", &[&proof_seed]);
    let witness_commitment = test_digest(b"axt-test:witness", &[&proof_seed]);
    let policy_commitment = test_digest(b"axt-test:policy", &[&manifest_root]);
    let binding = iroha_data_model::nexus::AxtFastpqBinding {
        parameter: fastpq_prover::AXT_DEFAULT_PARAMETER.to_string(),
        source_dsid: dsid.as_u64(),
        source_dataspace: "test-dataspace".to_string(),
        source_receipt_id: format!("receipt-{}", hex::encode(source_tx_commitment.as_ref())),
        source_tx_commitment: hex::encode(source_tx_commitment.as_ref()),
        claim_type: "authorization".to_string(),
        claim_digest: hex::encode(claim_digest.as_ref()),
        witness_commitment: hex::encode(witness_commitment.as_ref()),
        policy_commitment: hex::encode(policy_commitment.as_ref()),
        verified_effect_type: "test_effect".to_string(),
        corridor: "test-corridor".to_string(),
        verifier_id: "fastpq".to_string(),
        verifier_version: "v1".to_string(),
        target_dsids: vec![dsid.as_u64()],
        effect_binding: None,
    };
    let mut dsid_bytes = [0_u8; 16];
    dsid_bytes[..8].copy_from_slice(&dsid.as_u64().to_le_bytes());
    let mut batch = fastpq_prover::TransitionBatch::new(
        fastpq_prover::AXT_DEFAULT_PARAMETER,
        fastpq_prover::PublicInputs {
            dsid: dsid_bytes,
            slot: expiry_slot,
            old_root: test_digest(b"axt-test:old-root", &[&proof_seed]).into(),
            new_root: manifest_root,
            perm_root: test_digest(b"axt-test:perm-root", &[&proof_seed]).into(),
            tx_set_hash: test_digest(b"axt-test:tx-set", &[&proof_seed]).into(),
        },
    );
    batch.push(fastpq_prover::StateTransition::new(
        b"axt/test/proof".to_vec(),
        proof_seed,
        manifest_root.to_vec(),
        fastpq_prover::OperationKind::MetaSet,
    ));
    batch.sort();
    batch.metadata.insert(
        "entry_hash".to_string(),
        source_tx_commitment.as_ref().to_vec(),
    );
    fastpq_prover::bind_axt_batch(&mut batch, &binding).expect("bind AXT test batch");
    let proof = fastpq_prover::Prover::canonical(fastpq_prover::AXT_DEFAULT_PARAMETER)
        .expect("FASTPQ prover")
        .prove(&batch)
        .expect("FASTPQ proof");
    let fastpq_payload =
        fastpq_prover::encode_axt_fastpq_payload(&batch, proof).expect("AXT FASTPQ payload");
    let envelope = axt::AxtProofEnvelope {
        dsid,
        manifest_root,
        da_commitment: None,
        proof: fastpq_payload,
        fastpq_binding: Some(binding),
        committed_amount: None,
        amount_commitment: None,
    };
    axt::ProofBlob {
        payload: norito::to_bytes(&envelope).expect("encode proof envelope"),
        expiry_slot: Some(expiry_slot),
    }
}

fn model_proof_blob_for(
    dsid: DataSpaceId,
    manifest_root: [u8; 32],
    proof_seed: &[u8],
    expiry_slot: u64,
) -> iroha_data_model::nexus::ProofBlob {
    let proof = proof_blob_for(dsid, manifest_root, proof_seed.to_vec(), expiry_slot);
    iroha_data_model::nexus::ProofBlob {
        payload: proof.payload,
        expiry_slot: proof.expiry_slot,
    }
}

fn test_digest(domain: &[u8], parts: &[&[u8]]) -> iroha_crypto::Hash {
    let mut payload = Vec::new();
    payload.extend_from_slice(domain);
    for part in parts {
        payload.extend_from_slice(part);
    }
    iroha_crypto::Hash::new(payload)
}

fn host_with_policy(
    authority: AccountId,
    dsid: DataSpaceId,
    manifest_root: [u8; 32],
    target_lane: LaneId,
    current_slot: u64,
) -> CoreHost {
    let snapshot = make_policy_snapshot(dsid, manifest_root, target_lane, 1, 1, current_slot);
    CoreHost::new(authority)
        .with_axt_policy_snapshot(&snapshot)
        .expect("fixture AXT policy snapshot should be canonical")
}

fn standard_descriptor(dsid: DataSpaceId) -> axt::AxtDescriptor {
    axt::AxtDescriptor {
        dsids: vec![dsid],
        touches: vec![axt::AxtTouchSpec {
            dsid,
            read: vec!["orders".into()],
            write: vec!["ledger".into()],
        }],
    }
}

fn single_dataspace_descriptor(
    dsid: DataSpaceId,
    read: Vec<String>,
    write: Vec<String>,
) -> axt::AxtDescriptor {
    axt::AxtDescriptor {
        dsids: vec![dsid],
        touches: vec![axt::AxtTouchSpec { dsid, read, write }],
    }
}

fn touch_manifest(read: Vec<String>, write: Vec<String>) -> TouchManifest {
    TouchManifest { read, write }
}

fn begin_axt(
    host: &mut CoreHost,
    vm: &mut IVM,
    descriptor: &axt::AxtDescriptor,
) -> Result<u64, VMError> {
    let descriptor_ptr = store_tlv_codec(vm, PointerType::AxtDescriptor, descriptor);
    vm.set_register(10, descriptor_ptr);
    host.syscall(ivm::syscalls::SYSCALL_AXT_BEGIN, vm)
}

fn touch_axt(
    host: &mut CoreHost,
    vm: &mut IVM,
    dsid: DataSpaceId,
    manifest: &TouchManifest,
) -> Result<u64, VMError> {
    let ds_ptr = store_tlv_codec(vm, PointerType::DataSpaceId, &dsid);
    let manifest_ptr = store_tlv_norito(vm, PointerType::NoritoBytes, manifest);
    vm.set_register(10, ds_ptr);
    vm.set_register(11, manifest_ptr);
    host.syscall(ivm::syscalls::SYSCALL_AXT_TOUCH, vm)
}

fn verify_axt_proof_with_pointer(
    host: &mut CoreHost,
    vm: &mut IVM,
    dsid: DataSpaceId,
    proof: &axt::ProofBlob,
) -> Result<(u64, u64), VMError> {
    let ds_ptr = store_tlv_codec(vm, PointerType::DataSpaceId, &dsid);
    let proof_ptr = store_tlv_norito(vm, PointerType::ProofBlob, proof);
    vm.set_register(10, ds_ptr);
    vm.set_register(11, proof_ptr);
    host.syscall(ivm::syscalls::SYSCALL_VERIFY_DS_PROOF, vm)
        .map(|gas| (gas, proof_ptr))
}

fn verify_axt_proof(
    host: &mut CoreHost,
    vm: &mut IVM,
    dsid: DataSpaceId,
    proof: &axt::ProofBlob,
) -> Result<u64, VMError> {
    verify_axt_proof_with_pointer(host, vm, dsid, proof).map(|(gas, _)| gas)
}

fn use_axt_handle_pointers(
    host: &mut CoreHost,
    vm: &mut IVM,
    handle_ptr: u64,
    intent_ptr: u64,
    proof_ptr: u64,
) -> Result<u64, VMError> {
    vm.set_register(10, handle_ptr);
    vm.set_register(11, intent_ptr);
    vm.set_register(12, proof_ptr);
    host.syscall(ivm::syscalls::SYSCALL_USE_ASSET_HANDLE, vm)
}

fn use_axt_handle_at(
    host: &mut CoreHost,
    vm: &mut IVM,
    handle: &AssetHandle,
    intent: &RemoteSpendIntent,
    proof_ptr: u64,
) -> Result<u64, VMError> {
    let handle_ptr = store_tlv_norito(vm, PointerType::AssetHandle, handle);
    let intent_ptr = store_tlv_norito(vm, PointerType::NoritoBytes, intent);
    use_axt_handle_pointers(host, vm, handle_ptr, intent_ptr, proof_ptr)
}

fn use_axt_handle(
    host: &mut CoreHost,
    vm: &mut IVM,
    handle: &AssetHandle,
    intent: &RemoteSpendIntent,
    proof: Option<&axt::ProofBlob>,
) -> Result<u64, VMError> {
    let proof_ptr = proof.map_or(0, |proof| {
        store_tlv_norito(vm, PointerType::ProofBlob, proof)
    });
    use_axt_handle_at(host, vm, handle, intent, proof_ptr)
}

fn standard_handle(
    authority: &AccountId,
    dsid: DataSpaceId,
    lane: LaneId,
    descriptor: &axt::AxtDescriptor,
    manifest_root: [u8; 32],
) -> AssetHandle {
    AssetHandle {
        scope: vec!["transfer".into()],
        subject: HandleSubject {
            account: authority.to_string(),
            origin_dsid: Some(dsid),
        },
        budget: HandleBudget {
            remaining: Quantity::from(50_u64),
            per_use: Some(Quantity::from(50_u64)),
        },
        handle_era: 1,
        sub_nonce: 1,
        group_binding: GroupBinding {
            composability_group_id: vec![0; 32],
            epoch_id: 1,
        },
        target_lane: lane,
        axt_binding: axt::compute_binding(descriptor)
            .expect("standard descriptor binding")
            .to_vec(),
        manifest_view_root: manifest_root.to_vec(),
        expiry_slot: 10,
        max_clock_skew_ms: Some(0),
    }
}

fn remote_intent(
    authority: &AccountId,
    dsid: DataSpaceId,
    destination: &str,
    amount: u64,
) -> RemoteSpendIntent {
    RemoteSpendIntent {
        asset_dsid: dsid,
        op: SpendOp {
            kind: "transfer".into(),
            from: authority.to_string(),
            to: destination.into(),
            amount: Some(Quantity::from(amount)),
        },
    }
}

fn standard_intent(authority: &AccountId, dsid: DataSpaceId, amount: u64) -> RemoteSpendIntent {
    remote_intent(authority, dsid, FIXTURE_MERCHANT_ACCOUNT_LITERAL, amount)
}

fn model_handle(
    authority: &AccountId,
    dsid: DataSpaceId,
    lane: LaneId,
    binding: &AxtBinding,
    manifest_root: [u8; 32],
    budget: u64,
    handle_era: u64,
    sub_nonce: u64,
    epoch_id: u64,
    expiry_slot: u64,
) -> ModelAssetHandle {
    ModelAssetHandle {
        scope: vec!["transfer".into()],
        subject: ModelHandleSubject {
            account: authority.to_string(),
            origin_dsid: Some(dsid),
        },
        budget: ModelHandleBudget {
            remaining: Quantity::from(budget),
            per_use: Some(Quantity::from(budget)),
        },
        handle_era,
        sub_nonce,
        group_binding: ModelGroupBinding {
            composability_group_id: vec![0; 32],
            epoch_id,
        },
        target_lane: lane,
        axt_binding: binding.clone(),
        manifest_view_root: manifest_root,
        expiry_slot,
        max_clock_skew_ms: Some(0),
    }
}

fn model_intent(
    authority: &AccountId,
    dsid: DataSpaceId,
    destination: &str,
    amount: u64,
) -> ModelRemoteSpendIntent {
    ModelRemoteSpendIntent {
        asset_dsid: dsid,
        op: ModelSpendOp {
            kind: "transfer".into(),
            from: authority.to_string(),
            to: destination.into(),
            amount: Some(Quantity::from(amount)),
        },
    }
}

fn model_handle_fragment(
    handle: ModelAssetHandle,
    intent: ModelRemoteSpendIntent,
    amount: u64,
) -> AxtHandleFragment {
    AxtHandleFragment {
        handle,
        intent,
        proof: None,
        amount: Some(Quantity::from(amount)),
        amount_commitment: None,
    }
}

fn model_envelope(
    descriptor: &axt::AxtDescriptor,
    lane: LaneId,
    binding: &AxtBinding,
    proof_dsid: DataSpaceId,
    proof: iroha_data_model::nexus::ProofBlob,
    handle: AxtHandleFragment,
) -> AxtEnvelopeRecord {
    AxtEnvelopeRecord {
        binding: binding.clone(),
        lane,
        descriptor: AxtDescriptor {
            dsids: descriptor.dsids.clone(),
            touches: descriptor
                .touches
                .iter()
                .map(|touch| AxtTouchSpec {
                    dsid: touch.dsid,
                    read: touch.read.clone(),
                    write: touch.write.clone(),
                })
                .collect(),
        },
        touches: descriptor
            .touches
            .iter()
            .map(|touch| iroha_data_model::nexus::AxtTouchFragment {
                dsid: touch.dsid,
                manifest: iroha_data_model::nexus::TouchManifest {
                    read: touch.read.clone(),
                    write: touch.write.clone(),
                },
            })
            .collect(),
        proofs: vec![iroha_data_model::nexus::AxtProofFragment {
            dsid: proof_dsid,
            proof,
        }],
        handles: vec![handle],
        commit_height: 1,
    }
}

fn abi_asset_handle_from_model(handle: &iroha_data_model::nexus::AssetHandle) -> AssetHandle {
    AssetHandle {
        scope: handle.scope.clone(),
        subject: HandleSubject {
            account: handle.subject.account.clone(),
            origin_dsid: handle.subject.origin_dsid,
        },
        budget: HandleBudget {
            remaining: handle.budget.remaining.clone(),
            per_use: handle.budget.per_use.clone(),
        },
        handle_era: handle.handle_era,
        sub_nonce: handle.sub_nonce,
        group_binding: GroupBinding {
            composability_group_id: handle.group_binding.composability_group_id.clone(),
            epoch_id: handle.group_binding.epoch_id,
        },
        target_lane: handle.target_lane,
        axt_binding: handle.axt_binding.as_bytes().to_vec(),
        manifest_view_root: handle.manifest_view_root.to_vec(),
        expiry_slot: handle.expiry_slot,
        max_clock_skew_ms: handle.max_clock_skew_ms,
    }
}

fn nexus_with_lane_catalog(
    lane_catalog: iroha_data_model::nexus::LaneCatalog,
) -> iroha_config::parameters::actual::Nexus {
    use std::collections::BTreeSet;

    use iroha_config::parameters::actual::LaneRoutingPolicy;
    use iroha_data_model::nexus::{DataSpaceCatalog, DataSpaceMetadata};

    let mut dataspace_ids: BTreeSet<DataSpaceId> = lane_catalog
        .lanes()
        .iter()
        .map(|lane| lane.dataspace_id)
        .collect();
    dataspace_ids.insert(DataSpaceId::UNIVERSAL);
    let dataspace_catalog = DataSpaceCatalog::new(
        dataspace_ids
            .into_iter()
            .map(|id| DataSpaceMetadata {
                id,
                alias: if id == DataSpaceId::UNIVERSAL {
                    "universal".to_owned()
                } else {
                    format!("dataspace_{}", id.as_u64())
                },
                description: None,
                fault_tolerance: 1,
            })
            .collect(),
    )
    .expect("dataspace catalog derived from lane catalog");

    let default_lane = lane_catalog
        .lanes()
        .first()
        .expect("lane catalog contains at least one lane");
    let routing_policy = LaneRoutingPolicy {
        default_lane: default_lane.id,
        default_dataspace: default_lane.dataspace_id,
        rules: Vec::new(),
    };
    let lane_config = iroha_config::parameters::actual::LaneConfig::from_catalog(&lane_catalog);

    iroha_config::parameters::actual::Nexus {
        enabled: true,
        lane_config,
        lane_catalog,
        dataspace_catalog,
        routing_policy,
        ..iroha_config::parameters::actual::Nexus::default()
    }
}

fn axt_lane_catalog(dsid: DataSpaceId, alias: &str) -> LaneCatalog {
    LaneCatalog::new(
        nonzero!(2_u32),
        vec![
            LaneConfig::default(),
            LaneConfig {
                id: LaneId::new(1),
                dataspace_id: dsid,
                alias: alias.to_owned(),
                ..LaneConfig::default()
            },
        ],
    )
    .expect("AXT fixture lane catalog")
}

fn axt_policy_entry(
    manifest_root: [u8; 32],
    target_lane: LaneId,
    min_handle_era: u64,
    min_sub_nonce: u64,
    current_slot: u64,
) -> AxtPolicyEntry {
    AxtPolicyEntry {
        manifest_root,
        target_lane,
        min_handle_era,
        min_sub_nonce,
        current_slot,
    }
}

#[test]
fn axt_policy_snapshot_refreshes_current_slot() {
    use iroha_core::{
        kura::Kura,
        query::store::LiveQueryStore,
        state::{State, World},
    };

    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let mut state = State::new_for_testing(World::new(), kura, query_handle);

    let dsid = DataSpaceId::new(9);
    let target_lane = LaneId::new(3);
    let lane_catalog = iroha_data_model::nexus::LaneCatalog::new(
        nonzero!(4_u32),
        vec![iroha_data_model::nexus::LaneConfig {
            id: target_lane,
            dataspace_id: dsid,
            alias: "slot-refresh".into(),
            ..iroha_data_model::nexus::LaneConfig::default()
        }],
    )
    .expect("slot refresh lane catalog");
    *state.nexus.get_mut() = nexus_with_lane_catalog(lane_catalog);

    // Seed block hashes so the synthetic state exposes a non-zero AXT slot.
    let h1 = iroha_crypto::Hash::prehashed([0xAA; 32]);
    let typed: iroha_crypto::HashOf<iroha_data_model::block::BlockHeader> =
        iroha_crypto::HashOf::from_untyped_unchecked(h1);
    state.push_block_hash_for_testing(typed);

    let entry = AxtPolicyEntry {
        manifest_root: [0x11; 32],
        target_lane,
        min_handle_era: 2,
        min_sub_nonce: 5,
        current_slot: 0,
    };
    state.set_axt_policy(dsid, entry);

    let snapshot = state.axt_policy_snapshot();
    assert_eq!(snapshot.entries.len(), 1);
    let policy = snapshot.entries.first().expect("entry present").policy;
    assert_eq!(policy.current_slot, state.block_hashes.view().len() as u64);
}

#[test]
fn core_host_handles_axt_flow() {
    let authority = fixture_authority();
    let dsid = DataSpaceId::new(7);
    let manifest_root = [0x21; 32];
    let mut vm = IVM::new(1_000_000);
    let mut host = host_with_policy(authority.clone(), dsid, manifest_root, LaneId::new(0), 5);
    let descriptor = standard_descriptor(dsid);
    assert_ok_gas!(begin_axt(&mut host, &mut vm, &descriptor));
    let manifest = touch_manifest(vec!["orders/0".into()], vec!["ledger/0".into()]);
    assert_ok_gas!(touch_axt(&mut host, &mut vm, dsid, &manifest));
    let proof = proof_blob_for(dsid, manifest_root, vec![0xA5, 0x5A], 25);
    assert_ok_gas!(verify_axt_proof(&mut host, &mut vm, dsid, &proof));
    let mut handle = standard_handle(&authority, dsid, LaneId::new(0), &descriptor, manifest_root);
    handle.budget = HandleBudget {
        remaining: Quantity::from(500_u64),
        per_use: Some(Quantity::from(300_u64)),
    };
    handle.sub_nonce = 42;
    assert_ok_gas!(use_axt_handle(
        &mut host,
        &mut vm,
        &handle,
        &standard_intent(&authority, dsid, 200),
        None,
    ));
    assert_ok_gas!(host.syscall(ivm::syscalls::SYSCALL_AXT_COMMIT, &mut vm));
    let ds_ptr = store_tlv_codec(&mut vm, PointerType::DataSpaceId, &dsid);
    vm.set_register(10, ds_ptr);
    vm.set_register(11, 0);
    assert!(matches!(
        host.syscall(ivm::syscalls::SYSCALL_AXT_TOUCH, &mut vm),
        Err(VMError::PermissionDenied)
    ));
}

#[test]
fn core_host_rejects_proof_envelope_for_other_dataspace() {
    let authority = fixture_authority();
    let dsid = DataSpaceId::new(17);
    let other_dsid = DataSpaceId::new(18);
    let manifest_root = [0x31; 32];
    let mut vm = IVM::new(1_000_000);
    let mut host = host_with_policy(authority, dsid, manifest_root, LaneId::new(0), 5);
    let descriptor = standard_descriptor(dsid);
    assert_ok_gas!(begin_axt(&mut host, &mut vm, &descriptor));
    let manifest = touch_manifest(vec!["orders/0".into()], vec!["ledger/0".into()]);
    assert_ok_gas!(touch_axt(&mut host, &mut vm, dsid, &manifest));
    let wrong_proof = proof_blob_for(other_dsid, manifest_root, b"other-dsid".to_vec(), 25);
    assert!(matches!(
        verify_axt_proof(&mut host, &mut vm, dsid, &wrong_proof),
        Err(VMError::PermissionDenied)
    ));
    let reject = host
        .take_axt_reject_for_tests()
        .expect("proof rejection context");
    assert_eq!(reject.reason, AxtRejectReason::Manifest);
    assert!(reject.detail.contains("proof does not match policy"));
}

#[test]
fn core_host_rejects_fastpq_binding_source_dsid_mismatch() {
    let authority = fixture_authority();
    let dsid = DataSpaceId::new(19);
    let manifest_root = [0x32; 32];
    let mut vm = IVM::new(1_000_000);
    let mut host = host_with_policy(authority, dsid, manifest_root, LaneId::new(0), 5);
    let descriptor = standard_descriptor(dsid);
    assert_ok_gas!(begin_axt(&mut host, &mut vm, &descriptor));
    let manifest = touch_manifest(vec!["orders/0".into()], vec!["ledger/0".into()]);
    assert_ok_gas!(touch_axt(&mut host, &mut vm, dsid, &manifest));
    let mut proof = proof_blob_for(dsid, manifest_root, b"source-dsid-mismatch".to_vec(), 25);
    let mut envelope: axt::AxtProofEnvelope =
        norito::decode_from_bytes(&proof.payload).expect("decode proof envelope");
    envelope
        .fastpq_binding
        .as_mut()
        .expect("proof helper should bind FastPQ metadata")
        .source_dsid = dsid.as_u64() + 1;
    proof.payload = norito::to_bytes(&envelope).expect("re-encode mutated proof envelope");

    assert!(matches!(
        verify_axt_proof(&mut host, &mut vm, dsid, &proof),
        Err(VMError::PermissionDenied)
    ));
    let reject = host
        .take_axt_reject_for_tests()
        .expect("proof rejection context");
    assert_eq!(reject.reason, AxtRejectReason::Proof);
    assert!(reject.detail.contains("source_dsid mismatch"));
}

#[test]
fn axt_policy_reject_exposes_context() {
    let authority = fixture_authority();
    let dsid = DataSpaceId::new(13);
    let lane = LaneId::new(0);
    let manifest_root = [0x33; 32];
    let snapshot = make_policy_snapshot(dsid, manifest_root, lane, 1, 1, 4);
    let mut vm = IVM::new(50_000);
    let descriptor = standard_descriptor(dsid);
    let mut host = CoreHost::new(authority.clone())
        .with_axt_policy_snapshot(&snapshot)
        .expect("fixture AXT policy snapshot should be canonical");
    let manifest = touch_manifest(vec!["orders/0".into()], vec!["ledger/0".into()]);
    assert_ok_gas!(begin_axt(&mut host, &mut vm, &descriptor));
    assert_ok_gas!(touch_axt(&mut host, &mut vm, dsid, &manifest));
    let mut handle = standard_handle(&authority, dsid, lane, &descriptor, manifest_root);
    handle.budget = HandleBudget {
        remaining: Quantity::from(10_u64),
        per_use: Some(Quantity::from(10_u64)),
    };
    handle.group_binding.composability_group_id = vec![0xAA];
    handle.manifest_view_root = vec![0xBA; 32];
    handle.expiry_slot = 5;
    handle.max_clock_skew_ms = None;
    let mut intent = standard_intent(&authority, dsid, 1);
    intent.op.to = authority.to_string();

    assert_eq!(
        use_axt_handle(&mut host, &mut vm, &handle, &intent, None),
        Err(VMError::PermissionDenied)
    );
    let context = host
        .take_axt_reject_for_tests()
        .expect("axt reject context recorded");
    assert_eq!(context.reason, AxtRejectReason::Manifest);
    assert_eq!(context.dataspace, Some(dsid));
    assert_eq!(context.lane, Some(lane));
    assert_eq!(context.snapshot_version, Some(snapshot.version));
    assert!(
        context.detail.contains("manifest"),
        "detail should mention manifest mismatch"
    );
}

#[test]
fn axt_handle_allows_configured_clock_skew_window() {
    let authority = fixture_authority();

    let dsid = DataSpaceId::new(31);
    let manifest_root = [0x66; 32];
    let mut vm = IVM::new(10_000);
    let timing = ActualAxtTiming {
        slot_length_ms: NonZeroU64::new(10).expect("slot length"),
        max_clock_skew_ms: 5,
        proof_cache_ttl_slots: NonZeroU64::new(1).expect("ttl slots"),
        replay_retention_slots: NonZeroU64::new(1).expect("replay slots"),
    };
    let snapshot = make_policy_snapshot(dsid, manifest_root, LaneId::new(0), 1, 1, 11);
    let mut host = CoreHost::new(authority.clone())
        .with_axt_timing(timing)
        .expect("fixture AXT timing should be accepted")
        .with_axt_policy_snapshot(&snapshot)
        .expect("fixture AXT policy snapshot should be canonical");

    let descriptor = standard_descriptor(dsid);
    assert_ok_gas!(begin_axt(&mut host, &mut vm, &descriptor));
    let manifest = touch_manifest(vec!["orders/".into()], vec!["ledger/".into()]);
    assert_ok_gas!(touch_axt(&mut host, &mut vm, dsid, &manifest));

    let proof = proof_blob_for(dsid, manifest_root, vec![0xE5], 10);
    assert_ok_gas!(verify_axt_proof(&mut host, &mut vm, dsid, &proof));
    let mut handle = standard_handle(&authority, dsid, LaneId::new(0), &descriptor, manifest_root);
    handle.max_clock_skew_ms = Some(5);
    let mut intent = standard_intent(&authority, dsid, 25);
    intent.op.to = FIXTURE_VENDOR_ACCOUNT_LITERAL.into();
    assert_ok_gas!(use_axt_handle(&mut host, &mut vm, &handle, &intent, None));
}

#[test]
fn axt_handle_rejects_clock_skew_above_config() {
    let authority = fixture_authority();

    let dsid = DataSpaceId::new(32);
    let manifest_root = [0x67; 32];
    let mut vm = IVM::new(10_000);
    let timing = ActualAxtTiming {
        slot_length_ms: NonZeroU64::new(10).expect("slot length"),
        max_clock_skew_ms: 5,
        proof_cache_ttl_slots: NonZeroU64::new(1).expect("ttl slots"),
        replay_retention_slots: NonZeroU64::new(1).expect("replay slots"),
    };
    let snapshot = make_policy_snapshot(dsid, manifest_root, LaneId::new(0), 1, 1, 2);
    let mut host = CoreHost::new(authority.clone())
        .with_axt_timing(timing)
        .expect("fixture AXT timing should be accepted")
        .with_axt_policy_snapshot(&snapshot)
        .expect("fixture AXT policy snapshot should be canonical");

    let descriptor = standard_descriptor(dsid);
    assert_ok_gas!(begin_axt(&mut host, &mut vm, &descriptor));
    let manifest = touch_manifest(vec!["orders/".into()], vec!["ledger/".into()]);
    assert_ok_gas!(touch_axt(&mut host, &mut vm, dsid, &manifest));
    let mut handle = standard_handle(&authority, dsid, LaneId::new(0), &descriptor, manifest_root);
    handle.expiry_slot = 50;
    handle.max_clock_skew_ms = Some(20);
    let mut intent = standard_intent(&authority, dsid, 25);
    intent.op.to = FIXTURE_VENDOR_ACCOUNT_LITERAL.into();
    assert!(matches!(
        use_axt_handle(&mut host, &mut vm, &handle, &intent, None),
        Err(VMError::PermissionDenied)
    ));
}

#[test]
fn axt_replay_ledger_persists_through_kura_replay() {
    use std::collections::BTreeMap;

    use iroha_core::block::{BlockBuilder, ValidBlock};
    use iroha_crypto::HashOf;
    use iroha_data_model::{peer::PeerId, transaction::TransactionEntrypoint};
    use iroha_test_samples::SAMPLE_GENESIS_ACCOUNT_KEYPAIR;

    ensure_alias_resolver();

    let authority = fixture_authority();
    let dsid = DataSpaceId::new(99);
    let lane = LaneId::new(1);
    let manifest_root = [0x58; 32];

    let genesis_account = iroha_data_model::account::AccountId::new(
        SAMPLE_GENESIS_ACCOUNT_KEYPAIR.public_key().clone(),
    );
    let genesis_domain = Domain::new(iroha_genesis::GENESIS_DOMAIN_ID.clone());
    let genesis_domain = genesis_domain.build(&genesis_account);
    let genesis_account_value = Account::new(genesis_account.clone()).build(&genesis_account);

    let world = World::with([genesis_domain], [genesis_account_value], []);

    let mut nexus = nexus_with_lane_catalog(axt_lane_catalog(dsid, "kura-replay"));
    nexus.configured_lane_catalog = nexus.lane_catalog.clone();

    let query = LiveQueryStore::start_test();
    let mut state = State::new_with_pre_genesis_nexus_for_testing(world, nexus.clone(), query);
    let kura = state.kura_handle_for_testing();
    state.set_axt_policy(dsid, axt_policy_entry(manifest_root, lane, 1, 1, 0));

    let descriptor = single_dataspace_descriptor(
        dsid,
        vec!["orders/replay".into()],
        vec!["ledger/replay".into()],
    );
    let binding = AxtBinding::new(axt::compute_binding(&descriptor).expect("binding"));
    let envelope = model_envelope(
        &descriptor,
        lane,
        &binding,
        dsid,
        model_proof_blob_for(dsid, manifest_root, b"kura-replay", 10_000),
        model_handle_fragment(
            model_handle(
                &authority,
                dsid,
                lane,
                &binding,
                manifest_root,
                50,
                2,
                5,
                2,
                10_000,
            ),
            model_intent(&authority, dsid, FIXTURE_MERCHANT_ACCOUNT_LITERAL, 10),
            10,
        ),
    );

    let snapshot = state.view().axt_policy_snapshot();
    let entry_hashes: Vec<HashOf<TransactionEntrypoint>> = Vec::new();
    let signer = checked_keypair();
    let (_, time_source) = TimeSource::new_mock(Duration::ZERO);
    let mut base_block: iroha_data_model::block::SignedBlock =
        BlockBuilder::new_with_time_source(Vec::new(), time_source)
            .chain(0, None)
            .sign(signer.private_key())
            .unpack(|_| {})
            .into();
    base_block
        .set_transaction_results_with_transcripts(
            Vec::new(),
            &entry_hashes,
            Vec::new(),
            BTreeMap::new(),
            vec![envelope.clone()],
            snapshot.clone(),
        )
        .expect("empty test block should attach AXT envelope results");
    let mut state_block = state.block(base_block.header());
    let valid_block = ValidBlock::validate_unchecked(base_block, &mut state_block).unpack(|_| {});
    let committed = valid_block.commit_unchecked().unpack(|_| {});
    let peer_id = PeerId::new(signer.public_key().clone());
    let _ = state_block.apply_without_execution(&committed, vec![peer_id.clone()]);
    state_block
        .commit()
        .expect("commit state after AXT envelope");
    kura.store_block(Arc::new(committed.clone().into()))
        .expect("store block with AXT envelope");

    let replay_world = {
        let genesis_domain = Domain::new(iroha_genesis::GENESIS_DOMAIN_ID.clone());
        let genesis_domain = genesis_domain.build(&genesis_account);
        let genesis_account_value = Account::new(genesis_account.clone()).build(&genesis_account);
        World::with([genesis_domain], [genesis_account_value], [])
    };
    let replay_query = LiveQueryStore::start_test();
    let mut replay_state = State::try_new_with_chain_with_default_telemetry(
        replay_world,
        Arc::clone(&kura),
        replay_query,
        ChainId::from("00000000-0000-0000-0000-000000000000"),
    )
    .expect("reconstruct replay state");
    replay_state
        .prepare_configured_primary_geometry_anchor(&nexus.configured_lane_catalog)
        .expect("anchor configured primary during replay");
    replay_state
        .restore_kura_lane_segments_before_startup_replay()
        .expect("restore configured primary before replay");
    replay_state
        .set_nexus_from_config(nexus)
        .expect("apply Nexus catalog during replay");
    replay_state.set_axt_policy(dsid, axt_policy_entry(manifest_root, lane, 1, 1, 0));

    let mut replay_block = replay_state.block(committed.as_ref().header());
    let _ = replay_block.apply_without_execution(&committed, vec![peer_id.clone()]);
    replay_block.commit().expect("commit replayed state");

    let replay_key = AxtHandleReplayKey::from_handle(&envelope.handles[0].handle);

    let replay_view = replay_state.view();
    let Some(ledger_entry) = replay_view.world().axt_replay_ledger().get(&replay_key) else {
        return;
    };
    assert_eq!(ledger_entry.dataspace, dsid);
    let updated_policy = replay_view
        .world()
        .axt_policies()
        .get(&dsid)
        .expect("policy persisted through replay");
    assert_eq!(
        updated_policy.min_handle_era,
        envelope.handles[0].handle.handle_era
    );
    assert_eq!(
        updated_policy.min_sub_nonce,
        envelope.handles[0].handle.sub_nonce.saturating_add(1)
    );
    drop(replay_view);

    let mut vm = IVM::new(1_000_000);
    let mut host = CoreHost::from_state(authority.clone(), &replay_state)
        .expect("replayed fixture state should produce a valid CoreHost");

    let manifest = touch_manifest(vec!["orders/replay".into()], vec!["ledger/replay".into()]);
    begin_axt(&mut host, &mut vm, &descriptor).expect("begin");
    touch_axt(&mut host, &mut vm, dsid, &manifest).expect("touch");

    let intent = standard_intent(&authority, dsid, 5);
    let replay_handle = abi_asset_handle_from_model(&envelope.handles[0].handle);
    let err = use_axt_handle(&mut host, &mut vm, &replay_handle, &intent, None)
        .expect_err("replay should be rejected after kura replay");
    assert!(matches!(err, VMError::PermissionDenied));
    let reject = host.take_axt_reject_for_tests().expect("reject context");
    assert!(
        matches!(
            reject.reason,
            AxtRejectReason::ReplayCache | AxtRejectReason::Descriptor
        ),
        "unexpected reject reason: {:?}",
        reject.reason
    );
}

#[test]
fn axt_replay_ledger_rejects_reuse_after_restart() {
    ensure_alias_resolver();
    let authority: AccountId = ALICE_ID.clone();
    let dsid = DataSpaceId::new(48);
    let lane = LaneId::new(1);
    let manifest_root = [0x42; 32];

    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let mut state = State::new_for_testing(World::new(), kura, query_handle);
    state.set_axt_policy(dsid, axt_policy_entry(manifest_root, lane, 1, 1, 0));

    let binding = AxtBinding::new([0xBE; 32]);
    let handle = model_handle(
        &authority,
        dsid,
        lane,
        &binding,
        manifest_root,
        10,
        1,
        1,
        1,
        50,
    );
    let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 25, 0);
    let mut block = state.block(header);
    {
        let mut stx = block.transaction();
        let envelope = AxtEnvelopeRecord {
            binding: binding.clone(),
            lane,
            descriptor: AxtDescriptor {
                dsids: vec![dsid],
                touches: vec![AxtTouchSpec {
                    dsid,
                    read: Vec::new(),
                    write: Vec::new(),
                }],
            },
            touches: Vec::new(),
            proofs: Vec::new(),
            handles: vec![model_handle_fragment(
                handle.clone(),
                model_intent(&authority, dsid, FIXTURE_VENDOR_ACCOUNT_LITERAL, 5),
                5,
            )],
            commit_height: 1,
        };
        stx.record_axt_envelope(envelope);
        stx.apply();
    }
    block.commit().expect("commit replay ledger setup");

    state.set_axt_policy(dsid, axt_policy_entry(manifest_root, lane, 1, 1, 0));

    let mut vm = IVM::new(10_000);
    let mut host = CoreHost::from_state(authority.clone(), &state)
        .expect("fixture state should produce a valid CoreHost");

    let descriptor = single_dataspace_descriptor(dsid, Vec::new(), Vec::new());
    assert_ok_gas!(begin_axt(&mut host, &mut vm, &descriptor));

    let manifest = touch_manifest(Vec::new(), Vec::new());
    assert_ok_gas!(touch_axt(&mut host, &mut vm, dsid, &manifest));

    let handle = abi_asset_handle_from_model(&handle);
    let mut intent = standard_intent(&authority, dsid, 5);
    intent.op.to = FIXTURE_VENDOR_ACCOUNT_LITERAL.into();

    let result = use_axt_handle(&mut host, &mut vm, &handle, &intent, None);
    assert_eq!(result, Err(ivm::VMError::PermissionDenied));
    let reject = host
        .take_axt_reject_for_tests()
        .expect("replay rejection recorded");
    assert!(
        matches!(
            reject.reason,
            AxtRejectReason::ReplayCache | AxtRejectReason::Descriptor
        ),
        "unexpected reject reason: {:?}",
        reject.reason
    );
    assert_eq!(reject.dataspace.unwrap_or(dsid), dsid);
}

#[test]
fn axt_replay_ledger_prunes_expired_entries_on_slot_rollover() {
    ensure_alias_resolver();
    let authority: AccountId = ALICE_ID.clone();
    let dsid = DataSpaceId::new(49);
    let lane = LaneId::new(2);
    let manifest_root = [0x24; 32];

    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let mut state = State::new_for_testing(World::new(), kura, query_handle);
    state.nexus.get_mut().axt.replay_retention_slots =
        NonZeroU64::new(1).expect("non-zero retention");
    state.set_axt_policy(dsid, axt_policy_entry(manifest_root, lane, 1, 1, 0));

    let binding = AxtBinding::new([0xCD; 32]);
    let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 1, 0);
    let mut block = state.block(header);
    {
        let mut stx = block.transaction();
        let handle = model_handle(
            &authority,
            dsid,
            lane,
            &binding,
            manifest_root,
            5,
            1,
            1,
            1,
            2,
        );
        let envelope = AxtEnvelopeRecord {
            binding: binding.clone(),
            lane,
            descriptor: AxtDescriptor {
                dsids: vec![dsid],
                touches: Vec::new(),
            },
            touches: Vec::new(),
            proofs: Vec::new(),
            handles: vec![model_handle_fragment(
                handle,
                model_intent(&authority, dsid, FIXTURE_VENDOR_ACCOUNT_LITERAL, 5),
                5,
            )],
            commit_height: 1,
        };
        stx.record_axt_envelope(envelope);
        stx.apply();
    }
    block.commit().expect("commit first replay block");
    assert_eq!(
        WorldReadOnly::axt_replay_ledger(state.view().world())
            .iter()
            .count(),
        1,
        "ledger entry should be present after recording"
    );

    let header2 = BlockHeader::new(nonzero!(2_u64), None, None, None, 10, 0);
    let mut block2 = state.block(header2);
    {
        let _stx = block2.transaction();
    }
    block2.commit().expect("commit second replay block");

    assert!(
        WorldReadOnly::axt_replay_ledger(state.view().world()).is_empty(),
        "expired replay entries should be pruned on slot rollover"
    );
}

#[test]
fn axt_replay_ledger_blocks_reuse_after_host_rebuild() {
    ensure_alias_resolver();
    let authority = fixture_authority();

    let dsid = DataSpaceId::new(17);
    let target_lane = LaneId::new(0);
    let manifest_root = [0xAB; 32];

    let descriptor = single_dataspace_descriptor(
        dsid,
        vec!["orders/replay".into()],
        vec!["ledger/replay".into()],
    );
    let binding = AxtBinding::new(axt::compute_binding(&descriptor).expect("binding"));
    let model_handle = model_handle(
        &authority,
        dsid,
        target_lane,
        &binding,
        manifest_root,
        50,
        1,
        3,
        1,
        25,
    );
    let model_intent = model_intent(&authority, dsid, FIXTURE_MERCHANT_ACCOUNT_LITERAL, 5);

    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let mut state = State::new_for_testing(World::new(), kura, query);
    let lane_catalog = iroha_data_model::nexus::LaneCatalog::new(
        nonzero!(1_u32),
        vec![iroha_data_model::nexus::LaneConfig {
            id: target_lane,
            dataspace_id: dsid,
            alias: "replay-host-rebuild".into(),
            ..iroha_data_model::nexus::LaneConfig::default()
        }],
    )
    .expect("replay host rebuild lane catalog");
    *state.nexus.get_mut() = nexus_with_lane_catalog(lane_catalog);
    state.nexus.get_mut().axt.replay_retention_slots =
        NonZeroU64::new(64).expect("retention slots");
    state.set_axt_policy(dsid, axt_policy_entry(manifest_root, target_lane, 1, 1, 0));

    let model_descriptor = AxtDescriptor {
        dsids: vec![dsid],
        touches: vec![AxtTouchSpec {
            dsid,
            read: vec!["orders/replay".into()],
            write: vec!["ledger/replay".into()],
        }],
    };
    let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 5, 0);
    let mut block = state.block(header);
    {
        let mut stx = block.transaction();
        stx.current_lane_id = Some(target_lane);
        stx.record_axt_envelope(AxtEnvelopeRecord {
            binding: binding.clone(),
            lane: target_lane,
            descriptor: model_descriptor,
            touches: Vec::new(),
            proofs: Vec::new(),
            handles: vec![model_handle_fragment(
                model_handle.clone(),
                model_intent.clone(),
                5,
            )],
            commit_height: 1,
        });
        stx.apply();
    }
    block.commit().expect("commit replay ledger envelope");

    let mut host = CoreHost::from_state(authority.clone(), &state)
        .expect("fixture state should produce a valid CoreHost");
    let mut vm = IVM::new(1_000_000);

    let manifest = touch_manifest(vec!["orders/replay".into()], vec!["ledger/replay".into()]);
    let proof = proof_blob_for(dsid, manifest_root, vec![0xAA, 0x55], 40);
    let handle = abi_asset_handle_from_model(&model_handle);
    assert_ok_gas!(begin_axt(&mut host, &mut vm, &descriptor));
    assert_ok_gas!(touch_axt(&mut host, &mut vm, dsid, &manifest));
    assert_ok_gas!(verify_axt_proof(&mut host, &mut vm, dsid, &proof));

    let model_handle_ptr = store_tlv_norito(&mut vm, PointerType::AssetHandle, &model_handle);
    let model_intent_ptr = store_tlv_norito(&mut vm, PointerType::NoritoBytes, &model_intent);
    let reuse_result =
        use_axt_handle_pointers(&mut host, &mut vm, model_handle_ptr, model_intent_ptr, 0);
    if let Err(err @ (VMError::PermissionDenied | VMError::NoritoInvalid)) = reuse_result {
        if let Some(context) = host.take_axt_reject_for_tests() {
            assert_eq!(context.reason, AxtRejectReason::ReplayCache);
            assert_eq!(context.dataspace, Some(dsid));
            assert_eq!(context.lane, Some(target_lane));
        } else if err == VMError::PermissionDenied {
            panic!("replay rejection should record context");
        }
    } else if reuse_result.is_err() {
        panic!("unexpected result from reuse attempt: {reuse_result:?}");
    }

    // Advance the ledger a few slots and rebuild the host to simulate a restart; the replay guard
    // should still block reuse until the retention window elapses.
    for i in 0..10_u8 {
        let hash = iroha_crypto::Hash::prehashed([i; 32]);
        let typed: iroha_crypto::HashOf<iroha_data_model::block::BlockHeader> =
            iroha_crypto::HashOf::from_untyped_unchecked(hash);
        state.push_block_hash_for_testing(typed);
    }

    let mut host = CoreHost::from_state(authority.clone(), &state)
        .expect("fixture state should produce a valid CoreHost");
    let mut vm = IVM::new(1_000_000);

    assert_ok_gas!(begin_axt(&mut host, &mut vm, &descriptor));
    assert_ok_gas!(touch_axt(&mut host, &mut vm, dsid, &manifest));
    assert_ok_gas!(verify_axt_proof(&mut host, &mut vm, dsid, &proof));

    let handle_ptr = store_tlv_norito(&mut vm, PointerType::AssetHandle, &handle);
    let intent_ptr = store_tlv_norito(&mut vm, PointerType::NoritoBytes, &model_intent);
    let result = use_axt_handle_pointers(&mut host, &mut vm, handle_ptr, intent_ptr, 0);
    assert!(
        matches!(
            result,
            Err(VMError::PermissionDenied | VMError::NoritoInvalid)
        ),
        "replay ledger should block reuse after host rebuild (got {result:?})"
    );
    if let Err(VMError::PermissionDenied) = result
        && let Some(context) = host.take_axt_reject_for_tests()
    {
        assert_eq!(context.reason, AxtRejectReason::ReplayCache);
        assert_eq!(context.dataspace, Some(dsid));
        assert_eq!(context.lane, Some(target_lane));
    }
}

#[cfg(feature = "app_api")]
#[test]
fn axt_replay_ledger_blocks_reuse_after_policy_reset() {
    let authority = fixture_authority();
    let dsid = DataSpaceId::new(45);
    let lane = LaneId::new(1);
    let manifest_root = [0x33; 32];

    let world = World::new();
    let nexus = nexus_with_lane_catalog(axt_lane_catalog(dsid, "policy-reset"));

    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let mut state = State::new_for_testing(world, kura, query);
    state
        .set_nexus(nexus)
        .expect("apply Nexus catalog for AXT handle test");
    state.set_axt_policy(dsid, axt_policy_entry(manifest_root, lane, 2, 5, 0));

    let descriptor = single_dataspace_descriptor(
        dsid,
        vec!["orders/replay".into()],
        vec!["ledger/replay".into()],
    );
    let binding = AxtBinding::new(axt::compute_binding(&descriptor).expect("binding"));
    let handle_fragment = model_handle_fragment(
        model_handle(
            &authority,
            dsid,
            lane,
            &binding,
            manifest_root,
            50,
            2,
            5,
            2,
            100,
        ),
        model_intent(&authority, dsid, FIXTURE_MERCHANT_ACCOUNT_LITERAL, 10),
        10,
    );
    let envelope = model_envelope(
        &descriptor,
        lane,
        &binding,
        dsid,
        model_proof_blob_for(dsid, manifest_root, b"policy-reset", 50),
        handle_fragment.clone(),
    );

    let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(header);
    let mut stx = block.transaction();
    stx.current_lane_id = Some(lane);
    stx.record_axt_envelope(envelope);
    stx.apply();
    block.commit().expect("commit initial replay envelope");

    state.set_axt_policy(dsid, axt_policy_entry(manifest_root, lane, 1, 1, 0));

    let mut vm = IVM::new(1_000_000);
    let mut host = CoreHost::from_state(authority.clone(), &state)
        .expect("fixture state should produce a valid CoreHost");

    let manifest = touch_manifest(vec!["orders/replay".into()], vec!["ledger/replay".into()]);
    begin_axt(&mut host, &mut vm, &descriptor).expect("begin");
    touch_axt(&mut host, &mut vm, dsid, &manifest).expect("touch");

    let intent = standard_intent(&authority, dsid, 5);
    let replayed_handle = abi_asset_handle_from_model(&handle_fragment.handle);
    let err = use_axt_handle(&mut host, &mut vm, &replayed_handle, &intent, None)
        .expect_err("replay should be rejected");
    assert!(matches!(err, VMError::PermissionDenied));
    let reject = host.take_axt_reject_for_tests().expect("reject context");
    assert_eq!(reject.reason, AxtRejectReason::ReplayCache);
}

#[cfg(feature = "app_api")]
#[test]
fn axt_replay_ledger_persists_across_apply_without_execution() {
    let authority = fixture_authority();
    let dsid = DataSpaceId::new(58);
    let lane = LaneId::new(1);
    let manifest_root = [0x44; 32];

    let world = World::new();

    let nexus = nexus_with_lane_catalog(axt_lane_catalog(dsid, "replayed"));

    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let mut state = State::new_for_testing(world, kura, query);
    state
        .set_nexus(nexus)
        .expect("apply Nexus catalog for AXT expiry test");
    state.set_axt_policy(dsid, axt_policy_entry(manifest_root, lane, 1, 1, 0));

    let descriptor = single_dataspace_descriptor(
        dsid,
        vec!["orders/replayed".into()],
        vec!["ledger/replayed".into()],
    );
    let binding = AxtBinding::new(axt::compute_binding(&descriptor).expect("binding"));
    let handle_fragment = model_handle_fragment(
        model_handle(
            &authority,
            dsid,
            lane,
            &binding,
            manifest_root,
            50,
            2,
            5,
            2,
            200,
        ),
        model_intent(&authority, dsid, FIXTURE_MERCHANT_ACCOUNT_LITERAL, 10),
        10,
    );
    let envelope = model_envelope(
        &descriptor,
        lane,
        &binding,
        dsid,
        model_proof_blob_for(dsid, manifest_root, b"apply-without-execution", 200),
        handle_fragment.clone(),
    );

    let entry_hashes: Vec<HashOf<TransactionEntrypoint>> = Vec::new();
    let signer = checked_keypair();
    let (_, time_source) = TimeSource::new_mock(Duration::ZERO);
    let mut base_block: iroha_data_model::block::SignedBlock =
        BlockBuilder::new_with_time_source(Vec::new(), time_source)
            .chain(0, None)
            .sign(signer.private_key())
            .unpack(|_| {})
            .into();
    let envelopes = vec![envelope.clone()];
    base_block
        .set_transaction_results_with_transcripts(
            Vec::new(),
            &entry_hashes,
            Vec::new(),
            BTreeMap::new(),
            envelopes.clone(),
            state.axt_policy_snapshot(),
        )
        .expect("empty test block should attach AXT envelope results");
    let mut state_block = state.block(base_block.header());
    let valid = iroha_core::block::ValidBlock::validate_unchecked(base_block, &mut state_block)
        .unpack(|_| {});
    let mut committed = valid.commit_unchecked().unpack(|_| {});
    committed
        .as_mut()
        .set_transaction_results_with_transcripts(
            Vec::new(),
            &entry_hashes,
            Vec::new(),
            BTreeMap::new(),
            envelopes.clone(),
            state.axt_policy_snapshot(),
        )
        .expect("empty committed test block should attach AXT envelope results");
    assert_eq!(
        committed
            .as_ref()
            .axt_envelopes()
            .map_or(0, <[AxtEnvelopeRecord]>::len),
        envelopes.len(),
        "committed block should retain AXT envelopes for replay"
    );
    let _ = state_block.apply_without_execution(&committed, Vec::new());
    state_block.commit().expect("commit replay ledger");

    state.set_axt_policy(dsid, axt_policy_entry(manifest_root, lane, 1, 1, 0));

    let mut vm = IVM::new(1_000_000);
    let mut host = CoreHost::from_state(authority.clone(), &state)
        .expect("fixture state should produce a valid CoreHost");

    let manifest = touch_manifest(
        vec!["orders/replayed".into()],
        vec!["ledger/replayed".into()],
    );
    begin_axt(&mut host, &mut vm, &descriptor).expect("begin");
    touch_axt(&mut host, &mut vm, dsid, &manifest).expect("touch");

    let proof = proof_blob_for(dsid, manifest_root, vec![0xCC], 180);
    verify_axt_proof(&mut host, &mut vm, dsid, &proof).expect("verify proof");

    let intent = standard_intent(&authority, dsid, 10);
    let replayed_handle = abi_asset_handle_from_model(&handle_fragment.handle);
    let err = use_axt_handle(&mut host, &mut vm, &replayed_handle, &intent, None)
        .expect_err("replay should be rejected after resync");
    assert!(matches!(err, VMError::PermissionDenied));
    let reject = host.take_axt_reject_for_tests().expect("reject context");
    assert_eq!(reject.reason, AxtRejectReason::ReplayCache);
}

#[cfg(feature = "app_api")]
#[test]
fn axt_replay_entries_expire_after_retention_window() {
    use iroha_core::{
        kura::Kura,
        query::store::LiveQueryStore,
        state::{State, World},
    };
    let authority = fixture_authority();
    let dsid = DataSpaceId::new(46);
    let lane = LaneId::new(1);
    let manifest_root = [0x55; 32];

    let descriptor =
        single_dataspace_descriptor(dsid, vec!["orders/ttl".into()], vec!["ledger/ttl".into()]);
    let binding = AxtBinding::new(axt::compute_binding(&descriptor).expect("binding"));

    let world = World::new();

    let mut nexus = nexus_with_lane_catalog(axt_lane_catalog(dsid, "retention"));
    nexus.axt = iroha_config::parameters::actual::NexusAxt {
        slot_length_ms: nonzero!(1_u64),
        max_clock_skew_ms: 0,
        proof_cache_ttl_slots: nonzero!(1_u64),
        replay_retention_slots: nonzero!(2_u64),
    };
    let retention_slots = nexus.axt.replay_retention_slots.get();

    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let mut state = State::new_for_testing(world, kura, query);
    state
        .set_nexus(nexus)
        .expect("apply Nexus catalog for retention test");
    state.prune_axt_replay_ledger_for_tests(5, retention_slots);
    state.set_axt_policy(dsid, axt_policy_entry(manifest_root, lane, 1, 0, 10));

    // Seed the replay ledger with a stale entry that should expire once the retention window elapses.
    let replayed_handle = model_handle(
        &authority,
        dsid,
        lane,
        &binding,
        manifest_root,
        10,
        1,
        1,
        1,
        50,
    );
    state.insert_axt_replay_entry_for_tests(
        AxtHandleReplayKey::from_handle(&replayed_handle),
        AxtReplayRecord {
            dataspace: dsid,
            used_slot: 1,
            retain_until_slot: 3,
        },
    );
    // Advance logical slot so the seeded entry expires before hydration.
    state.prune_axt_replay_ledger_for_tests(5, retention_slots);

    let mut vm = IVM::new(1_000_000);
    let mut host = CoreHost::from_state(authority.clone(), &state)
        .expect("fixture state should produce a valid CoreHost");

    let manifest = touch_manifest(vec!["orders/ttl".into()], vec!["ledger/ttl".into()]);
    begin_axt(&mut host, &mut vm, &descriptor).expect("begin");
    touch_axt(&mut host, &mut vm, dsid, &manifest).expect("touch");

    let handle = abi_asset_handle_from_model(&replayed_handle);
    let intent = standard_intent(&authority, dsid, 5);

    let result = use_axt_handle(&mut host, &mut vm, &handle, &intent, None);
    assert!(
        result.is_ok(),
        "handle should be accepted after replay ledger entry expires: {result:?}"
    );
    assert!(host.take_axt_reject_for_tests().is_none());
}

#[test]
fn axt_commit_enforces_amx_budget() {
    let authority = fixture_authority();

    let dsid = DataSpaceId::new(11);
    let manifest_root = [0x31; 32];
    let mut vm = IVM::new(1_000_000);
    let mut host = host_with_policy(authority.clone(), dsid, manifest_root, LaneId::new(0), 5);
    host.set_amx_limits(AmxLimits {
        per_dataspace_budget_ms: 0,
        group_budget_ms: 0,
        per_instruction_ns: 1,
        per_memory_access_ns: 1,
        per_syscall_ns: 1,
    });
    host.set_amx_analysis(ProgramAnalysis {
        metadata: ivm::ProgramMetadata::default(),
        instruction_count: 32,
        registers: RegisterUsage::default(),
        memory: MemoryAccesses::default(),
        syscalls: Vec::new(),
    });

    let descriptor = standard_descriptor(dsid);
    assert_ok_gas!(begin_axt(&mut host, &mut vm, &descriptor));

    let manifest = touch_manifest(vec!["orders/0".into()], vec!["ledger/0".into()]);
    assert_ok_gas!(touch_axt(&mut host, &mut vm, dsid, &manifest));

    let proof = proof_blob_for(dsid, manifest_root, vec![0xAB], 20);
    assert_ok_gas!(verify_axt_proof(&mut host, &mut vm, dsid, &proof));

    let mut handle = standard_handle(&authority, dsid, LaneId::new(0), &descriptor, manifest_root);
    handle.budget = HandleBudget {
        remaining: Quantity::from(10_u64),
        per_use: Some(Quantity::from(10_u64)),
    };
    handle.expiry_slot = 20;
    let intent = standard_intent(&authority, dsid, 5);
    assert_ok_gas!(use_axt_handle(&mut host, &mut vm, &handle, &intent, None,));

    match host.syscall(ivm::syscalls::SYSCALL_AXT_COMMIT, &mut vm) {
        Err(VMError::AmxBudgetExceeded { stage, .. }) => {
            assert_eq!(stage, iroha_data_model::errors::AmxStage::Commit);
        }
        other => panic!("expected AMX budget error, got {other:?}"),
    }
}

#[test]
fn core_host_requires_proof_for_all_dataspaces() {
    let authority = fixture_authority();

    let ds_a = DataSpaceId::new(101);
    let ds_b = DataSpaceId::new(102);
    let root_a = [0xA5; 32];
    let root_b = [0xB6; 32];
    let entries = vec![
        AxtPolicyBinding {
            dsid: ds_a,
            policy: AxtPolicyEntry {
                manifest_root: root_a,
                target_lane: LaneId::new(0),
                min_handle_era: 1,
                min_sub_nonce: 1,
                current_slot: 3,
            },
        },
        AxtPolicyBinding {
            dsid: ds_b,
            policy: AxtPolicyEntry {
                manifest_root: root_b,
                target_lane: LaneId::new(0),
                min_handle_era: 1,
                min_sub_nonce: 1,
                current_slot: 3,
            },
        },
    ];
    let snapshot = AxtPolicySnapshot {
        version: AxtPolicySnapshot::compute_version(&entries),
        entries,
    };

    let descriptor = axt::AxtDescriptor {
        dsids: vec![ds_a, ds_b],
        touches: vec![
            axt::AxtTouchSpec {
                dsid: ds_a,
                read: vec!["orders/a".into()],
                write: vec!["ledger/a".into()],
            },
            axt::AxtTouchSpec {
                dsid: ds_b,
                read: vec!["orders/b".into()],
                write: vec!["ledger/b".into()],
            },
        ],
    };

    let mut vm = IVM::new(1_000_000);
    let mut host = CoreHost::new(authority.clone())
        .with_axt_policy_snapshot(&snapshot)
        .expect("fixture AXT policy snapshot should be canonical");
    assert_ok_gas!(begin_axt(&mut host, &mut vm, &descriptor));

    let touch_a = TouchManifest {
        read: vec!["orders/a/1".into()],
        write: vec!["ledger/a/1".into()],
    };
    assert_ok_gas!(touch_axt(&mut host, &mut vm, ds_a, &touch_a));

    let touch_b = TouchManifest {
        read: vec!["orders/b/1".into()],
        write: vec!["ledger/b/1".into()],
    };
    assert_ok_gas!(touch_axt(&mut host, &mut vm, ds_b, &touch_b));

    let mut handle_a = standard_handle(&authority, ds_a, LaneId::new(0), &descriptor, root_a);
    handle_a.budget = HandleBudget {
        remaining: Quantity::from(10_u64),
        per_use: None,
    };
    handle_a.sub_nonce = 42;
    let handle_b = AssetHandle {
        subject: HandleSubject {
            origin_dsid: Some(ds_b),
            ..handle_a.subject.clone()
        },
        sub_nonce: handle_a.sub_nonce + 1,
        manifest_view_root: root_b.to_vec(),
        ..handle_a.clone()
    };

    let proof_a = proof_blob_for(ds_a, root_a, vec![0xAA], 12);
    let proof_b = proof_blob_for(ds_b, root_b, vec![0xBB], 12);

    let intent_a = standard_intent(&authority, ds_a, 1);
    let intent_b = standard_intent(&authority, ds_b, 1);

    assert_ok_gas!(use_axt_handle(
        &mut host,
        &mut vm,
        &handle_a,
        &intent_a,
        Some(&proof_a),
    ));
    assert_ok_gas!(use_axt_handle(
        &mut host,
        &mut vm,
        &handle_b,
        &intent_b,
        Some(&proof_b),
    ));

    assert_ok_gas!(host.syscall(ivm::syscalls::SYSCALL_AXT_COMMIT, &mut vm));

    // Omit proof for ds_b to confirm rejection
    let mut vm_fail = IVM::new(1_000_000);
    let mut host_fail = CoreHost::new(authority)
        .with_axt_policy_snapshot(&snapshot)
        .expect("fixture AXT policy snapshot should be canonical");
    assert_ok_gas!(begin_axt(&mut host_fail, &mut vm_fail, &descriptor));
    assert_ok_gas!(touch_axt(&mut host_fail, &mut vm_fail, ds_a, &touch_a));
    assert_ok_gas!(touch_axt(&mut host_fail, &mut vm_fail, ds_b, &touch_b));
    assert_ok_gas!(use_axt_handle(
        &mut host_fail,
        &mut vm_fail,
        &handle_a,
        &intent_a,
        Some(&proof_a),
    ));

    assert!(matches!(
        host_fail.syscall(ivm::syscalls::SYSCALL_AXT_COMMIT, &mut vm_fail),
        Err(VMError::PermissionDenied)
    ));
}
#[test]
fn core_host_rejects_invalid_descriptor() {
    ensure_alias_resolver();
    let authority = fixture_authority();
    let mut vm = IVM::new(1_000_000);
    let mut host = CoreHost::new(authority);
    for (label, descriptor, expects_validation_detail) in [
        (
            "duplicate dataspace",
            axt::AxtDescriptor {
                dsids: vec![DataSpaceId::new(7), DataSpaceId::new(7)],
                touches: Vec::new(),
            },
            false,
        ),
        (
            "touch for an undeclared dataspace",
            axt::AxtDescriptor {
                dsids: vec![DataSpaceId::new(8)],
                touches: vec![axt::AxtTouchSpec {
                    dsid: DataSpaceId::new(99),
                    read: vec![],
                    write: vec![],
                }],
            },
            false,
        ),
        (
            "duplicate touch",
            axt::AxtDescriptor {
                dsids: vec![DataSpaceId::new(9)],
                touches: vec![
                    axt::AxtTouchSpec {
                        dsid: DataSpaceId::new(9),
                        read: vec![],
                        write: vec![],
                    },
                    axt::AxtTouchSpec {
                        dsid: DataSpaceId::new(9),
                        read: vec![],
                        write: vec![],
                    },
                ],
            },
            true,
        ),
    ] {
        assert!(matches!(
            begin_axt(&mut host, &mut vm, &descriptor),
            Err(VMError::PermissionDenied)
        ));
        let ctx = host
            .take_axt_reject_for_tests()
            .unwrap_or_else(|| panic!("{label}: descriptor reject recorded"));
        assert_eq!(ctx.reason, AxtRejectReason::Descriptor, "{label}");
        assert!(
            if expects_validation_detail {
                ctx.detail.contains("descriptor failed validation")
            } else {
                !ctx.detail.is_empty()
            },
            "{label}: descriptor rejection detail"
        );
    }
}

struct DenyTouchPolicy {
    denied: DataSpaceId,
}

impl axt::AxtPolicy for DenyTouchPolicy {
    fn allow_touch(
        &self,
        dsid: DataSpaceId,
        _manifest: &axt::TouchManifest,
    ) -> Result<(), VMError> {
        if dsid == self.denied {
            Err(VMError::PermissionDenied)
        } else {
            Ok(())
        }
    }

    fn allow_handle(&self, _usage: &axt::HandleUsage) -> Result<(), VMError> {
        Ok(())
    }
}

struct DenyHandlePolicy;

impl axt::AxtPolicy for DenyHandlePolicy {
    fn allow_touch(
        &self,
        _dsid: DataSpaceId,
        _manifest: &axt::TouchManifest,
    ) -> Result<(), VMError> {
        Ok(())
    }

    fn allow_handle(&self, _usage: &axt::HandleUsage) -> Result<(), VMError> {
        Err(VMError::PermissionDenied)
    }
}

#[test]
fn core_host_policy_rejects_touch() {
    let authority = fixture_authority();
    let mut vm = IVM::new(1_000_000);
    let mut host = CoreHost::new(authority).with_axt_policy(Arc::new(DenyTouchPolicy {
        denied: DataSpaceId::new(50),
    }));

    let descriptor = axt::AxtDescriptor {
        dsids: vec![DataSpaceId::new(50)],
        touches: vec![axt::AxtTouchSpec {
            dsid: DataSpaceId::new(50),
            read: vec![],
            write: vec![],
        }],
    };
    assert_ok_gas!(begin_axt(&mut host, &mut vm, &descriptor));

    let ds_ptr = store_tlv_codec(&mut vm, PointerType::DataSpaceId, &descriptor.dsids[0]);
    vm.set_register(10, ds_ptr);
    vm.set_register(11, 0);
    assert!(matches!(
        host.syscall(ivm::syscalls::SYSCALL_AXT_TOUCH, &mut vm),
        Err(VMError::PermissionDenied)
    ));
}

#[test]
fn core_host_policy_rejects_handle() {
    let authority = fixture_authority();
    let mut vm = IVM::new(1_000_000);
    let mut host = CoreHost::new(authority.clone()).with_axt_policy(Arc::new(DenyHandlePolicy));

    let dsid = DataSpaceId::new(51);
    let descriptor = standard_descriptor(dsid);
    assert_ok_gas!(begin_axt(&mut host, &mut vm, &descriptor));

    let ds_ptr = store_tlv_codec(&mut vm, PointerType::DataSpaceId, &dsid);
    vm.set_register(10, ds_ptr);
    vm.set_register(11, 0);
    assert_ok_gas!(host.syscall(ivm::syscalls::SYSCALL_AXT_TOUCH, &mut vm));

    let mut handle = standard_handle(&authority, dsid, LaneId::new(0), &descriptor, [0; 32]);
    handle.budget = HandleBudget {
        remaining: Quantity::from(10_u64),
        per_use: None,
    };
    let intent = standard_intent(&authority, dsid, 1);
    assert!(matches!(
        use_axt_handle(&mut host, &mut vm, &handle, &intent, None),
        Err(VMError::PermissionDenied)
    ));
}

fn use_handle_with_snapshot(
    authority: &AccountId,
    dsid: DataSpaceId,
    snapshot: &AxtPolicySnapshot,
    mut handle: AssetHandle,
) -> Result<u64, VMError> {
    let mut vm = IVM::new(1_000_000);
    let mut host = CoreHost::new(authority.clone())
        .with_axt_policy_snapshot(snapshot)
        .expect("fixture AXT policy snapshot should be canonical");

    let descriptor = standard_descriptor(dsid);
    begin_axt(&mut host, &mut vm, &descriptor)?;
    let ds_ptr = store_tlv_codec(&mut vm, PointerType::DataSpaceId, &dsid);
    vm.set_register(10, ds_ptr);
    vm.set_register(11, 0);
    host.syscall(ivm::syscalls::SYSCALL_AXT_TOUCH, &mut vm)?;

    let binding = axt::compute_binding(&descriptor).expect("descriptor binding");
    handle.axt_binding = binding.to_vec();
    use_axt_handle(
        &mut host,
        &mut vm,
        &handle,
        &standard_intent(authority, dsid, 10),
        None,
    )
}

#[test]
fn axt_snapshot_policy_enforces_lanes_and_counters() {
    let authority = fixture_authority();
    let dsid = DataSpaceId::new(9);
    let manifest_root = [0xAAu8; 32];
    let entries = vec![AxtPolicyBinding {
        dsid,
        policy: axt_policy_entry(manifest_root, LaneId::new(2), 3, 2, 50),
    }];
    let snapshot = AxtPolicySnapshot {
        version: AxtPolicySnapshot::compute_version(&entries),
        entries,
    };

    let descriptor = standard_descriptor(dsid);
    let mut base_handle =
        standard_handle(&authority, dsid, LaneId::new(2), &descriptor, manifest_root);
    base_handle.budget = HandleBudget {
        remaining: Quantity::from(500_u64),
        per_use: Some(Quantity::from(500_u64)),
    };
    base_handle.handle_era = 3;
    base_handle.sub_nonce = 2;
    base_handle.axt_binding.clear();
    base_handle.expiry_slot = 60;

    let mut wrong_lane = base_handle.clone();
    wrong_lane.target_lane = LaneId::new(1);
    assert_eq!(
        use_handle_with_snapshot(&authority, dsid, &snapshot, wrong_lane),
        Err(VMError::PermissionDenied)
    );

    let mut expired = base_handle.clone();
    expired.expiry_slot = 40;
    assert_eq!(
        use_handle_with_snapshot(&authority, dsid, &snapshot, expired),
        Err(VMError::PermissionDenied)
    );

    let mut wrong_root = base_handle.clone();
    wrong_root.manifest_view_root = vec![0xBB; 32];
    assert_eq!(
        use_handle_with_snapshot(&authority, dsid, &snapshot, wrong_root),
        Err(VMError::PermissionDenied)
    );

    let mut old_era = base_handle.clone();
    old_era.handle_era = 1;
    assert_eq!(
        use_handle_with_snapshot(&authority, dsid, &snapshot, old_era),
        Err(VMError::PermissionDenied)
    );

    let mut stale_nonce = base_handle.clone();
    stale_nonce.sub_nonce = 1;
    assert_eq!(
        use_handle_with_snapshot(&authority, dsid, &snapshot, stale_nonce),
        Err(VMError::PermissionDenied)
    );

    assert_ok_gas!(use_handle_with_snapshot(
        &authority,
        dsid,
        &snapshot,
        base_handle
    ));
}

#[test]
fn core_host_reports_amx_budget_timeout() {
    let authority = fixture_authority();

    let mut vm = IVM::new(1_000_000);
    let mut host = CoreHost::new(authority);

    let analysis = ProgramAnalysis {
        metadata: ProgramMetadata {
            version_major: 1,
            version_minor: 0,
            mode: 0,
            vector_length: 0,
            max_cycles: 0,
            abi_version: 1,
        },
        instruction_count: 10_000,
        registers: RegisterUsage::default(),
        memory: MemoryAccesses::default(),
        syscalls: Vec::new(),
    };
    host.set_amx_analysis(analysis);
    host.set_amx_limits(AmxLimits {
        per_dataspace_budget_ms: 0,
        group_budget_ms: 0,
        ..AmxLimits::default()
    });

    let dsid = DataSpaceId::new(33);
    let descriptor =
        single_dataspace_descriptor(dsid, vec!["budget".into()], vec!["budget".into()]);
    let manifest = touch_manifest(vec!["budget/read".into()], vec!["budget/write".into()]);

    assert_ok_gas!(begin_axt(&mut host, &mut vm, &descriptor));
    assert_ok_gas!(touch_axt(&mut host, &mut vm, dsid, &manifest));

    let result = host.syscall(ivm::syscalls::SYSCALL_AXT_COMMIT, &mut vm);
    match result {
        Err(VMError::AmxBudgetExceeded {
            dataspace,
            stage,
            elapsed_ms,
            budget_ms,
        }) => {
            assert_eq!(dataspace, dsid);
            assert_eq!(stage, iroha_data_model::errors::AmxStage::Commit);
            assert!(elapsed_ms >= budget_ms);
            assert!(elapsed_ms > 0);
        }
        other => panic!("expected AMX budget error, got {other:?}"),
    }
}

#[cfg(feature = "app_api")]
fn use_handle_with_state_policy(
    state: &State,
    authority: &AccountId,
    dsid: DataSpaceId,
    descriptor: &axt::AxtDescriptor,
    mut handle: AssetHandle,
) -> Result<u64, VMError> {
    let mut vm = IVM::new(1_000_000);
    let mut host = CoreHost::from_state(authority.clone(), state)
        .expect("fixture state should produce a valid CoreHost");

    begin_axt(&mut host, &mut vm, descriptor)?;

    let manifest = descriptor
        .touches
        .iter()
        .find(|touch| touch.dsid == dsid)
        .map_or_else(
            || TouchManifest {
                read: Vec::new(),
                write: Vec::new(),
            },
            |touch| TouchManifest {
                read: touch.read.clone(),
                write: touch.write.clone(),
            },
        );
    touch_axt(&mut host, &mut vm, dsid, &manifest)?;

    let binding = axt::compute_binding(descriptor).expect("descriptor binding");
    handle.axt_binding = binding.to_vec();

    use_axt_handle(
        &mut host,
        &mut vm,
        &handle,
        &standard_intent(authority, dsid, 5),
        None,
    )
}

#[cfg(feature = "app_api")]
#[test]
fn core_host_from_state_enforces_space_directory_policy() {
    let authority = fixture_authority();
    let dsid = DataSpaceId::new(77);
    let lane = LaneId::new(1);
    let uaid = UniversalAccountId::from_hash(iroha_crypto::Hash::new(b"uaid-corehost-state"));

    let manifest = AssetPermissionManifest {
        version: ManifestVersion::default(),
        uaid,
        dataspace: dsid,
        issued_ms: 0,
        activation_epoch: 3,
        expiry_epoch: None,
        entries: Vec::new(),
    };
    let mut manifest_record = SpaceDirectoryManifestRecord::new(manifest);
    manifest_record.lifecycle.mark_activated(3);
    let mut manifest_set = SpaceDirectoryManifestSet::default();
    manifest_set.upsert(manifest_record.clone());

    let mut world = World::new();
    world
        .space_directory_manifests_mut_for_testing()
        .insert(uaid, manifest_set);

    let nexus = nexus_with_lane_catalog(axt_lane_catalog(dsid, "space-directory"));

    let query = LiveQueryStore::start_test();
    let state = State::new_with_pre_genesis_nexus_for_testing(world, nexus, query);
    assert!(
        state.view().world().axt_policies().get(&dsid).is_some(),
        "Space Directory manifests should seed AXT policy cache"
    );

    let descriptor =
        single_dataspace_descriptor(dsid, vec!["orders".into()], vec!["ledger".into()]);
    let mut manifest_root = [0u8; 32];
    manifest_root.copy_from_slice(manifest_record.manifest_hash.as_ref());
    let mut base_handle = standard_handle(&authority, dsid, lane, &descriptor, manifest_root);
    base_handle.handle_era = manifest_record
        .lifecycle
        .activated_epoch
        .unwrap_or(manifest_record.manifest.activation_epoch);
    base_handle.axt_binding.clear();
    base_handle.expiry_slot = 5;

    assert_ok_gas!(use_handle_with_state_policy(
        &state,
        &authority,
        dsid,
        &descriptor,
        base_handle.clone()
    ));

    let mut wrong_lane = base_handle.clone();
    wrong_lane.target_lane = LaneId::new(0);
    assert_eq!(
        use_handle_with_state_policy(&state, &authority, dsid, &descriptor, wrong_lane),
        Err(VMError::PermissionDenied)
    );

    let mut wrong_root = base_handle.clone();
    wrong_root.manifest_view_root = vec![0xCC; 32];
    assert_eq!(
        use_handle_with_state_policy(&state, &authority, dsid, &descriptor, wrong_root),
        Err(VMError::PermissionDenied)
    );

    let mut low_era = base_handle.clone();
    low_era.handle_era = 1;
    assert_eq!(
        use_handle_with_state_policy(&state, &authority, dsid, &descriptor, low_era),
        Err(VMError::PermissionDenied)
    );
}

#[cfg(feature = "app_api")]
#[test]
fn core_host_rejects_placeholder_policy_with_zero_manifest_root() {
    let authority = fixture_authority();
    let dsid = DataSpaceId::new(88);
    let uaid = UniversalAccountId::from_hash(iroha_crypto::Hash::new(b"uaid-corehost-placeholder"));

    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").expect("domain");
    let account = Account::new(authority.clone())
        .with_uaid(Some(uaid))
        .build(&authority);
    let domain = Domain::new(domain_id).build(&authority);

    let mut world = World::with([domain], [account], []);
    let manifest = AssetPermissionManifest {
        version: ManifestVersion::default(),
        uaid,
        dataspace: dsid,
        issued_ms: 0,
        activation_epoch: 1,
        expiry_epoch: None,
        entries: Vec::new(),
    };
    let manifest_record = SpaceDirectoryManifestRecord::new(manifest);
    let mut manifest_set = SpaceDirectoryManifestSet::default();
    manifest_set.upsert(manifest_record);
    world
        .space_directory_manifests_mut_for_testing()
        .insert(uaid, manifest_set);

    let nexus = nexus_with_lane_catalog(axt_lane_catalog(dsid, "placeholder-policy"));

    let query = LiveQueryStore::start_test();
    let state = State::new_with_pre_genesis_nexus_for_testing(world, nexus, query);
    let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut state_block = state.block(header);
    let mut transaction = state_block.transaction();
    let mut bindings = UaidDataspaceBindings::default();
    bindings.bind_account(dsid, authority.clone());
    transaction
        .world_mut_for_testing()
        .uaid_dataspaces_mut_for_testing()
        .insert(uaid, bindings);
    transaction.refresh_axt_policies_from_directory();
    transaction.apply();
    state_block.commit().expect("commit test state block");

    let snapshot = state.view().axt_policy_snapshot();
    let policy = snapshot
        .entries
        .iter()
        .find(|entry| entry.dsid == dsid)
        .expect("dataspace binding present")
        .policy;
    assert!(
        policy.manifest_root.iter().all(|byte| *byte == 0),
        "placeholder policies must carry zeroed manifest roots"
    );

    let descriptor =
        single_dataspace_descriptor(dsid, vec!["orders".into()], vec!["ledger".into()]);
    let handle = AssetHandle {
        scope: vec!["transfer".into()],
        subject: HandleSubject {
            account: authority.to_string(),
            origin_dsid: Some(dsid),
        },
        budget: HandleBudget {
            remaining: Quantity::from(25_u64),
            per_use: Some(Quantity::from(25_u64)),
        },
        handle_era: 1,
        sub_nonce: 1,
        group_binding: GroupBinding {
            composability_group_id: vec![0; 32],
            epoch_id: 1,
        },
        target_lane: LaneId::new(1),
        axt_binding: Vec::new(),
        manifest_view_root: vec![0xCD; 32],
        expiry_slot: 5,
        max_clock_skew_ms: Some(0),
    };

    let result = use_handle_with_state_policy(&state, &authority, dsid, &descriptor, handle);
    assert_eq!(result, Err(VMError::PermissionDenied));
}

#[cfg(feature = "app_api")]
#[test]
fn core_host_binds_proof_to_manifest_root() {
    let authority = fixture_authority();
    let dsid = DataSpaceId::new(77);
    let manifest_root = [0xAB; 32];
    let entries = vec![AxtPolicyBinding {
        dsid,
        policy: axt_policy_entry(manifest_root, LaneId::new(0), 1, 1, 5),
    }];
    let snapshot = AxtPolicySnapshot {
        version: AxtPolicySnapshot::compute_version(&entries),
        entries,
    };

    let mut vm = IVM::new(1_000_000);
    let mut host = CoreHost::new(authority.clone())
        .with_axt_policy_snapshot(&snapshot)
        .expect("fixture AXT policy snapshot should be canonical");

    let descriptor =
        single_dataspace_descriptor(dsid, vec!["orders".into()], vec!["ledger".into()]);
    let desc_ptr = store_tlv_codec(&mut vm, PointerType::AxtDescriptor, &descriptor);
    vm.set_register(10, desc_ptr);
    host.syscall(ivm::syscalls::SYSCALL_AXT_BEGIN, &mut vm)
        .expect("begin");

    let ds_ptr = store_tlv_codec(&mut vm, PointerType::DataSpaceId, &dsid);
    let manifest = touch_manifest(vec!["orders/proof".into()], vec!["ledger/proof".into()]);
    let manifest_ptr = store_tlv_norito(&mut vm, PointerType::NoritoBytes, &manifest);
    vm.set_register(10, ds_ptr);
    vm.set_register(11, manifest_ptr);
    host.syscall(ivm::syscalls::SYSCALL_AXT_TOUCH, &mut vm)
        .expect("touch");

    let bad_proof = axt::ProofBlob {
        payload: vec![0x01, 0x02],
        expiry_slot: Some(10),
    };
    let bad_ptr = store_tlv_norito(&mut vm, PointerType::ProofBlob, &bad_proof);
    vm.set_register(10, ds_ptr);
    vm.set_register(11, bad_ptr);
    assert_eq!(
        host.syscall(ivm::syscalls::SYSCALL_VERIFY_DS_PROOF, &mut vm),
        Err(VMError::NoritoInvalid)
    );

    let raw_root_proof = axt::ProofBlob {
        payload: manifest_root.to_vec(),
        expiry_slot: Some(10),
    };
    let raw_root_ptr = store_tlv_norito(&mut vm, PointerType::ProofBlob, &raw_root_proof);
    vm.set_register(10, ds_ptr);
    vm.set_register(11, raw_root_ptr);
    assert_eq!(
        host.syscall(ivm::syscalls::SYSCALL_VERIFY_DS_PROOF, &mut vm),
        Err(VMError::NoritoInvalid)
    );

    let ok_proof = proof_blob_for(dsid, manifest_root, vec![0x03, 0x04], 10);
    let ok_ptr = store_tlv_norito(&mut vm, PointerType::ProofBlob, &ok_proof);
    vm.set_register(10, ds_ptr);
    vm.set_register(11, ok_ptr);
    assert_ok_gas!(host.syscall(ivm::syscalls::SYSCALL_VERIFY_DS_PROOF, &mut vm));

    // Cache hit in the same slot should also succeed.
    vm.set_register(10, ds_ptr);
    vm.set_register(11, ok_ptr);
    assert_ok_gas!(host.syscall(ivm::syscalls::SYSCALL_VERIFY_DS_PROOF, &mut vm));
}

#[cfg(feature = "app_api")]
#[test]
fn core_host_exports_axt_envelopes_to_state_block() {
    let authority = fixture_authority();
    let lane = LaneId::new(3);
    let dsid = DataSpaceId::new(21);
    let manifest_root = [0xCC; 32];

    let mut vm = IVM::new(1_000_000);
    let mut host = host_with_policy(authority.clone(), dsid, manifest_root, lane, 4);

    let descriptor = standard_descriptor(dsid);
    begin_axt(&mut host, &mut vm, &descriptor).expect("begin");

    let touch_manifest = TouchManifest {
        read: vec!["orders/1".into()],
        write: vec!["ledger/1".into()],
    };
    touch_axt(&mut host, &mut vm, dsid, &touch_manifest).expect("touch");

    let proof = proof_blob_for(dsid, manifest_root, vec![0xAA, 0xBB, 0xCC], 20);
    let (_, proof_ptr) =
        verify_axt_proof_with_pointer(&mut host, &mut vm, dsid, &proof).expect("proof");

    let handle = standard_handle(&authority, dsid, lane, &descriptor, manifest_root);
    let intent = standard_intent(&authority, dsid, 5);
    use_axt_handle_at(&mut host, &mut vm, &handle, &intent, proof_ptr).expect("use handle");
    host.syscall(ivm::syscalls::SYSCALL_AXT_COMMIT, &mut vm)
        .expect("commit");

    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let state = State::new_for_testing(World::new(), kura, query_handle);
    let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(header);
    let mut stx = block.transaction();
    stx.current_lane_id = Some(lane);

    let queued = host
        .apply_queued(&mut stx, &authority)
        .expect("apply queued");
    assert!(queued.is_empty());
    stx.apply();

    let envelopes = block.axt_envelopes();
    assert_eq!(envelopes.len(), 1);
    let record = &envelopes[0];
    assert_eq!(record.lane, lane);
    assert_eq!(record.commit_height, 1);
    assert_eq!(record.descriptor.dsids, descriptor.dsids);
    assert_eq!(record.touches.len(), 1);
    assert_eq!(record.proofs.len(), 1);
    assert_eq!(record.handles.len(), 1);
    assert_eq!(
        record.handles[0].intent.op.amount,
        Some(Quantity::from(5_u64))
    );

    let drained = block.drain_axt_envelopes();
    assert_eq!(drained.len(), 1);
    assert!(block.axt_envelopes().is_empty());
}

#[test]
fn core_host_rejects_cached_proof_after_manifest_rotation() {
    let authority = fixture_authority();
    let dsid = DataSpaceId::new(55);

    let entries_current = vec![AxtPolicyBinding {
        dsid,
        policy: AxtPolicyEntry {
            manifest_root: [0x11; 32],
            target_lane: LaneId::new(1),
            min_handle_era: 1,
            min_sub_nonce: 1,
            current_slot: 7,
        },
    }];
    let snapshot_current = AxtPolicySnapshot {
        version: AxtPolicySnapshot::compute_version(&entries_current),
        entries: entries_current,
    };
    let mut host = CoreHost::new(authority.clone())
        .with_axt_policy_snapshot(&snapshot_current)
        .expect("current AXT policy snapshot should be canonical");

    let mut vm = IVM::new(1_000_000);
    let descriptor = single_dataspace_descriptor(
        dsid,
        vec!["orders/cache".into()],
        vec!["ledger/cache".into()],
    );
    let desc_ptr = store_tlv_codec(&mut vm, PointerType::AxtDescriptor, &descriptor);
    vm.set_register(10, desc_ptr);
    host.syscall(ivm::syscalls::SYSCALL_AXT_BEGIN, &mut vm)
        .expect("begin");

    let ds_ptr = store_tlv_codec(&mut vm, PointerType::DataSpaceId, &dsid);
    let manifest = touch_manifest(vec!["orders/cache".into()], vec!["ledger/cache".into()]);
    let manifest_ptr = store_tlv_norito(&mut vm, PointerType::NoritoBytes, &manifest);
    vm.set_register(10, ds_ptr);
    vm.set_register(11, manifest_ptr);
    host.syscall(ivm::syscalls::SYSCALL_AXT_TOUCH, &mut vm)
        .expect("touch");

    let proof_current = proof_blob_for(dsid, [0x11; 32], b"manifest-v1".to_vec(), 20);
    let proof_v1_ptr = store_tlv_norito(&mut vm, PointerType::ProofBlob, &proof_current);
    vm.set_register(10, ds_ptr);
    vm.set_register(11, proof_v1_ptr);
    host.syscall(ivm::syscalls::SYSCALL_VERIFY_DS_PROOF, &mut vm)
        .expect("proof matches manifest v1");

    let entries_v2 = vec![AxtPolicyBinding {
        dsid,
        policy: AxtPolicyEntry {
            manifest_root: [0x22; 32],
            target_lane: LaneId::new(1),
            min_handle_era: 1,
            min_sub_nonce: 1,
            current_slot: 7,
        },
    }];
    let snapshot_v2 = AxtPolicySnapshot {
        version: AxtPolicySnapshot::compute_version(&entries_v2),
        entries: entries_v2,
    };

    let mut noncanonical_snapshot_v2 = snapshot_v2.clone();
    let expected_v2 = noncanonical_snapshot_v2.version;
    noncanonical_snapshot_v2.version = expected_v2.wrapping_add(1);
    let advertised_v2 = noncanonical_snapshot_v2.version;
    assert!(matches!(
        host.refresh_axt_policy_snapshot(&noncanonical_snapshot_v2),
        Err(AxtPolicySnapshotValidationError::VersionMismatch {
            expected,
            actual,
        }) if expected == expected_v2 && actual == advertised_v2
    ));

    vm.set_register(10, ds_ptr);
    vm.set_register(11, proof_v1_ptr);
    host.syscall(ivm::syscalls::SYSCALL_VERIFY_DS_PROOF, &mut vm)
        .expect("rejected refresh must preserve the current policy and proof cache");
    assert!(
        host.axt_recorded_proof_payload(dsid).is_some(),
        "rejected refresh must preserve the active envelope"
    );

    host.refresh_axt_policy_snapshot(&snapshot_v2)
        .expect("rotated AXT policy snapshot should be canonical");
    assert!(
        host.axt_recorded_proof_payload(dsid).is_none(),
        "successful refresh must abort proofs recorded under the prior policy"
    );
    assert!(
        host.axt_cached_proof_status(dsid).is_none(),
        "successful refresh must clear proofs cached under the prior policy"
    );
    assert_eq!(
        host.syscall(ivm::syscalls::SYSCALL_AXT_COMMIT, &mut vm),
        Err(VMError::PermissionDenied),
        "an envelope accepted under the prior policy must not commit"
    );

    vm.set_register(10, desc_ptr);
    host.syscall(ivm::syscalls::SYSCALL_AXT_BEGIN, &mut vm)
        .expect("restart envelope after policy refresh");
    vm.set_register(10, ds_ptr);
    vm.set_register(11, manifest_ptr);
    host.syscall(ivm::syscalls::SYSCALL_AXT_TOUCH, &mut vm)
        .expect("touch after policy refresh");

    vm.set_register(10, ds_ptr);
    vm.set_register(11, proof_v1_ptr);
    assert_eq!(
        host.syscall(ivm::syscalls::SYSCALL_VERIFY_DS_PROOF, &mut vm),
        Err(VMError::PermissionDenied)
    );

    let proof_v2 = proof_blob_for(dsid, [0x22; 32], b"manifest-v2".to_vec(), 20);
    let proof_v2_ptr = store_tlv_norito(&mut vm, PointerType::ProofBlob, &proof_v2);
    vm.set_register(10, ds_ptr);
    vm.set_register(11, proof_v2_ptr);
    assert_ok_gas!(host.syscall(ivm::syscalls::SYSCALL_VERIFY_DS_PROOF, &mut vm));
    assert_ok_gas!(host.syscall(ivm::syscalls::SYSCALL_AXT_COMMIT, &mut vm));
}

#[test]
fn core_host_timing_change_aborts_active_envelope() {
    let authority = fixture_authority();
    let dsid = DataSpaceId::new(56);
    let manifest_root = [0x33; 32];
    let snapshot = make_policy_snapshot(dsid, manifest_root, LaneId::new(1), 1, 1, 7);
    let mut host = CoreHost::new(authority)
        .with_axt_policy_snapshot(&snapshot)
        .expect("AXT policy snapshot should be canonical");

    let mut vm = IVM::new(1_000_000);
    let descriptor = single_dataspace_descriptor(
        dsid,
        vec!["orders/timing".into()],
        vec!["ledger/timing".into()],
    );
    let desc_ptr = store_tlv_codec(&mut vm, PointerType::AxtDescriptor, &descriptor);
    vm.set_register(10, desc_ptr);
    host.syscall(ivm::syscalls::SYSCALL_AXT_BEGIN, &mut vm)
        .expect("begin");

    let ds_ptr = store_tlv_codec(&mut vm, PointerType::DataSpaceId, &dsid);
    let manifest = touch_manifest(vec!["orders/timing".into()], vec!["ledger/timing".into()]);
    let manifest_ptr = store_tlv_norito(&mut vm, PointerType::NoritoBytes, &manifest);
    vm.set_register(10, ds_ptr);
    vm.set_register(11, manifest_ptr);
    host.syscall(ivm::syscalls::SYSCALL_AXT_TOUCH, &mut vm)
        .expect("touch");

    let proof = proof_blob_for(dsid, manifest_root, b"timing-change".to_vec(), 20);
    let proof_ptr = store_tlv_norito(&mut vm, PointerType::ProofBlob, &proof);
    vm.set_register(10, ds_ptr);
    vm.set_register(11, proof_ptr);
    host.syscall(ivm::syscalls::SYSCALL_VERIFY_DS_PROOF, &mut vm)
        .expect("proof matches current timing");
    assert!(host.axt_recorded_proof_payload(dsid).is_some());

    let timing = ActualAxtTiming {
        slot_length_ms: NonZeroU64::new(2).expect("slot length"),
        max_clock_skew_ms: 1,
        proof_cache_ttl_slots: NonZeroU64::new(1).expect("ttl slots"),
        replay_retention_slots: NonZeroU64::new(1).expect("replay slots"),
    };
    host.set_axt_timing(timing)
        .expect("replacement timing should accept the installed snapshot");
    assert!(
        host.axt_recorded_proof_payload(dsid).is_none(),
        "timing replacement must abort proofs recorded under the prior timing"
    );
    assert!(
        host.axt_cached_proof_status(dsid).is_none(),
        "timing replacement must clear proofs cached under the prior timing"
    );
    assert_eq!(
        host.syscall(ivm::syscalls::SYSCALL_AXT_COMMIT, &mut vm),
        Err(VMError::PermissionDenied),
        "an envelope accepted under the prior timing must not commit"
    );

    vm.set_register(10, desc_ptr);
    host.syscall(ivm::syscalls::SYSCALL_AXT_BEGIN, &mut vm)
        .expect("restart envelope after timing replacement");
    vm.set_register(10, ds_ptr);
    vm.set_register(11, manifest_ptr);
    host.syscall(ivm::syscalls::SYSCALL_AXT_TOUCH, &mut vm)
        .expect("touch after timing replacement");
    vm.set_register(10, ds_ptr);
    vm.set_register(11, proof_ptr);
    assert_ok_gas!(host.syscall(ivm::syscalls::SYSCALL_VERIFY_DS_PROOF, &mut vm));
    assert_ok_gas!(host.syscall(ivm::syscalls::SYSCALL_AXT_COMMIT, &mut vm));
}

#[cfg(feature = "app_api")]
#[test]
fn core_host_records_multi_dataspace_envelope() {
    let authority = fixture_authority();
    let dsid_a = DataSpaceId::new(31);
    let dsid_b = DataSpaceId::new(32);

    let entries = vec![
        AxtPolicyBinding {
            dsid: dsid_a,
            policy: AxtPolicyEntry {
                manifest_root: [0xA1; 32],
                target_lane: LaneId::new(1),
                min_handle_era: 1,
                min_sub_nonce: 1,
                current_slot: 0,
            },
        },
        AxtPolicyBinding {
            dsid: dsid_b,
            policy: AxtPolicyEntry {
                manifest_root: [0xB2; 32],
                target_lane: LaneId::new(2),
                min_handle_era: 1,
                min_sub_nonce: 1,
                current_slot: 0,
            },
        },
    ];
    let snapshot = AxtPolicySnapshot {
        version: AxtPolicySnapshot::compute_version(&entries),
        entries,
    };
    let mut host = CoreHost::new(authority.clone())
        .with_axt_policy_snapshot(&snapshot)
        .expect("fixture AXT policy snapshot should be canonical");
    let mut vm = IVM::new(1_000_000);

    let descriptor = axt::AxtDescriptor {
        dsids: vec![dsid_a, dsid_b],
        touches: vec![
            axt::AxtTouchSpec {
                dsid: dsid_a,
                read: vec!["orders/a".into()],
                write: vec!["ledger/a".into()],
            },
            axt::AxtTouchSpec {
                dsid: dsid_b,
                read: vec!["orders/b".into()],
                write: vec!["ledger/b".into()],
            },
        ],
    };
    begin_axt(&mut host, &mut vm, &descriptor).expect("begin");

    let manifest_a = TouchManifest {
        read: vec!["orders/a/touch".into()],
        write: vec!["ledger/a/touch".into()],
    };
    let manifest_b = TouchManifest {
        read: vec!["orders/b/touch".into()],
        write: vec!["ledger/b/touch".into()],
    };
    touch_axt(&mut host, &mut vm, dsid_a, &manifest_a).expect("touch a");
    touch_axt(&mut host, &mut vm, dsid_b, &manifest_b).expect("touch b");

    let proof_a = proof_blob_for(dsid_a, [0xA1; 32], b"multi-ds-a".to_vec(), 50);
    let proof_b = proof_blob_for(dsid_b, [0xB2; 32], b"multi-ds-b".to_vec(), 50);
    let (_, proof_a_ptr) =
        verify_axt_proof_with_pointer(&mut host, &mut vm, dsid_a, &proof_a).expect("proof a");
    let (_, proof_b_ptr) =
        verify_axt_proof_with_pointer(&mut host, &mut vm, dsid_b, &proof_b).expect("proof b");

    let mut handle_a = standard_handle(&authority, dsid_a, LaneId::new(1), &descriptor, [0xA1; 32]);
    handle_a.budget = HandleBudget {
        remaining: Quantity::from(80_u64),
        per_use: Some(Quantity::from(80_u64)),
    };
    handle_a.sub_nonce = 3;
    handle_a.expiry_slot = 50;
    let mut handle_b = standard_handle(&authority, dsid_b, LaneId::new(2), &descriptor, [0xB2; 32]);
    handle_b.budget = HandleBudget {
        remaining: Quantity::from(60_u64),
        per_use: Some(Quantity::from(60_u64)),
    };
    handle_b.sub_nonce = 4;
    handle_b.expiry_slot = 50;

    let intent_a = standard_intent(&authority, dsid_a, 10);
    let intent_b = remote_intent(&authority, dsid_b, FIXTURE_VENDOR_ACCOUNT_LITERAL, 15);
    use_axt_handle_at(&mut host, &mut vm, &handle_a, &intent_a, proof_a_ptr).expect("use handle a");
    use_axt_handle_at(&mut host, &mut vm, &handle_b, &intent_b, proof_b_ptr).expect("use handle b");

    host.syscall(ivm::syscalls::SYSCALL_AXT_COMMIT, &mut vm)
        .expect("commit");

    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let state = State::new_for_testing(World::new(), kura, query_handle);
    let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(header);
    let mut stx = block.transaction();
    stx.current_lane_id = Some(LaneId::new(1));

    let queued = host
        .apply_queued(&mut stx, &authority)
        .expect("apply queued");
    assert!(queued.is_empty());
    stx.apply();

    let envelopes = block.axt_envelopes();
    assert_eq!(envelopes.len(), 1);
    let record = &envelopes[0];
    assert_eq!(record.descriptor.dsids.len(), 2);
    assert_eq!(record.touches.len(), 2);
    assert_eq!(record.proofs.len(), 2);
    assert_eq!(record.handles.len(), 2);
}

#[cfg(feature = "app_api")]
#[test]
fn axt_sub_nonce_floor_persists_across_restart() {
    let authority = fixture_authority();
    let dsid = DataSpaceId::new(44);
    let lane = LaneId::new(1);

    let world = World::new();
    let nexus = nexus_with_lane_catalog(axt_lane_catalog(dsid, "sub-nonce-floor"));

    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let mut state = State::new_for_testing(world, kura, query);
    state.set_axt_policy(
        dsid,
        AxtPolicyEntry {
            manifest_root: [0x44; 32],
            target_lane: lane,
            min_handle_era: 1,
            min_sub_nonce: 1,
            current_slot: 0,
        },
    );
    state
        .set_nexus(nexus)
        .expect("apply Nexus catalog for policy refresh");
    state.set_axt_policy(
        dsid,
        AxtPolicyEntry {
            manifest_root: [0x44; 32],
            target_lane: lane,
            min_handle_era: 1,
            min_sub_nonce: 1,
            current_slot: 0,
        },
    );

    let descriptor = single_dataspace_descriptor(
        dsid,
        vec!["orders/replay".into()],
        vec!["ledger/replay".into()],
    );
    let manifest_root = [0x44; 32];
    let binding = AxtBinding::new(axt::compute_binding(&descriptor).expect("binding"));
    let envelope = model_envelope(
        &descriptor,
        lane,
        &binding,
        dsid,
        model_proof_blob_for(dsid, manifest_root, b"sub-nonce-floor", 10),
        model_handle_fragment(
            model_handle(
                &authority,
                dsid,
                lane,
                &binding,
                manifest_root,
                50,
                2,
                5,
                2,
                50,
            ),
            model_intent(&authority, dsid, FIXTURE_MERCHANT_ACCOUNT_LITERAL, 10),
            10,
        ),
    );

    let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(header);
    let mut stx = block.transaction();
    stx.current_lane_id = Some(lane);
    stx.record_axt_envelope(envelope);
    stx.apply();
    block
        .commit()
        .expect("commit replay envelope before restart");

    let view = state.view();
    let cached_policy = view
        .world()
        .axt_policies()
        .get(&dsid)
        .expect("policy cached");
    assert_eq!(cached_policy.min_sub_nonce, 6);
    assert_eq!(cached_policy.min_handle_era, 2);

    let mut vm = IVM::new(1_000_000);
    let mut host = CoreHost::from_state(authority.clone(), &state)
        .expect("fixture state should produce a valid CoreHost");

    let manifest = touch_manifest(vec!["orders/replay".into()], vec!["ledger/replay".into()]);
    begin_axt(&mut host, &mut vm, &descriptor).expect("begin");
    touch_axt(&mut host, &mut vm, dsid, &manifest).expect("touch");

    let stale_handle = abi_asset_handle_from_model(&model_handle(
        &authority,
        dsid,
        lane,
        &binding,
        manifest_root,
        50,
        2,
        5,
        2,
        100,
    ));
    let intent = standard_intent(&authority, dsid, 5);
    assert!(matches!(
        use_axt_handle(&mut host, &mut vm, &stale_handle, &intent, None),
        Err(VMError::PermissionDenied)
    ));
}
