//! Ensure CoreHost enforces the same ABI gating as DefaultHost.
#[path = "../../iroha_data_model/tests/fixtures/axt_golden.rs"]
mod axt_golden;
use std::{collections::HashMap, sync::Arc};

use iroha_data_model::{
    nexus as model,
    nexus::{
        AxtPolicyBinding, AxtPolicyEntry, AxtPolicySnapshot, AxtPolicySnapshotValidationError,
        DataSpaceId, LaneId,
    },
    prelude::Quantity,
};
use ivm::{
    CoreHost, IVM, IVMHost, PointerType, VMError,
    axt::{
        self, AssetHandle, AxtProofEnvelope, GroupBinding, HandleBudget, HandleSubject, ProofBlob,
        RemoteSpendIntent, SpendOp, TouchManifest,
    },
    mock_wsv::{DataspaceAxtPolicy, MockWorldStateView, SpaceDirectoryAxtPolicy},
};
mod common;
use common::make_pointer_tlv as make_tlv;

const AXT_VERIFY_EMPTY_GAS: u64 = 64;
const AXT_GAS_BASE: u64 = 16;

fn assert_denied(result: Result<u64, VMError>, context: &str) {
    assert!(
        matches!(&result, Err(VMError::PermissionDenied)),
        "{context}: {result:?}"
    );
}

fn assert_norito_invalid(result: Result<u64, VMError>, context: &str) {
    assert!(
        matches!(&result, Err(VMError::NoritoInvalid)),
        "{context}: {result:?}"
    );
}

fn axt_gas(payload_len: usize) -> u64 {
    AXT_GAS_BASE.saturating_add(u64::try_from(payload_len).unwrap_or(u64::MAX))
}

fn axt_commit_gas(touches: usize, proofs: usize, handles: usize) -> u64 {
    axt_gas(touches.saturating_add(proofs).saturating_add(handles))
}

#[test]
fn core_host_rejects_noncanonical_policy_snapshot_without_panicking() {
    let snapshot = AxtPolicySnapshot {
        version: 1,
        entries: Vec::new(),
    };

    assert!(matches!(
        CoreHost::new().with_axt_policy_snapshot(&snapshot),
        Err(AxtPolicySnapshotValidationError::VersionMismatch {
            expected: 0,
            actual: 1,
        })
    ));
}

fn use_handle_gas(
    handle: &AssetHandle,
    intent: &RemoteSpendIntent,
    proof: Option<&ProofBlob>,
) -> u64 {
    let handle_len = norito::to_bytes(handle).expect("encode handle").len();
    let intent_len = norito::to_bytes(intent).expect("encode intent").len();
    let proof_len = proof
        .map(|p| norito::to_bytes(p).expect("encode proof").len())
        .unwrap_or(0);
    axt_gas(
        handle_len
            .saturating_add(intent_len)
            .saturating_add(proof_len),
    )
}

#[test]
fn core_host_rejects_unknown_syscalls() {
    let mut vm = IVM::new(0);
    let mut host = CoreHost::new();
    // Choose an unknown syscall number outside the canonical list
    assert!(matches!(
        host.syscall(0xFFFF, &mut vm),
        Err(VMError::UnknownSyscall(_))
    ));
}

fn store_tlv(vm: &mut IVM, ty: PointerType, value: &[u8]) -> u64 {
    let tlv = make_tlv(ty, value);
    vm.alloc_input_tlv(&tlv).expect("alloc input")
}

fn try_begin_axt(
    host: &mut CoreHost,
    vm: &mut IVM,
    descriptor: &axt::AxtDescriptor,
) -> (Result<u64, VMError>, u64) {
    let bytes = norito::to_bytes(descriptor).expect("encode descriptor");
    let pointer = store_tlv(vm, PointerType::AxtDescriptor, &bytes);
    vm.set_register(10, pointer);
    (
        host.syscall(ivm::syscalls::SYSCALL_AXT_BEGIN, vm),
        axt_gas(bytes.len()),
    )
}

fn begin_axt(host: &mut CoreHost, vm: &mut IVM, descriptor: &axt::AxtDescriptor) {
    let (result, expected_gas) = try_begin_axt(host, vm, descriptor);
    assert_eq!(result, Ok(expected_gas));
}

fn begin_policy_axt(
    snapshot: &AxtPolicySnapshot,
    dsid: DataSpaceId,
) -> (CoreHost, IVM, axt::AxtDescriptor) {
    let mut host = CoreHost::new()
        .with_axt_policy_snapshot(snapshot)
        .expect("canonical policy snapshot");
    let mut vm = IVM::new(1_000_000);
    let descriptor = make_descriptor(dsid);
    begin_axt(&mut host, &mut vm, &descriptor);
    (host, vm, descriptor)
}

fn set_touch_operands(
    vm: &mut IVM,
    dsid: DataSpaceId,
    manifest: Option<&TouchManifest>,
) -> (u64, usize) {
    let dsid_bytes = norito::to_bytes(&dsid).expect("encode dsid");
    let dsid_pointer = store_tlv(vm, PointerType::DataSpaceId, &dsid_bytes);
    let manifest_len = manifest.map_or(0, |manifest| {
        let bytes = norito::to_bytes(manifest).expect("encode manifest");
        let pointer = store_tlv(vm, PointerType::NoritoBytes, &bytes);
        vm.set_register(11, pointer);
        bytes.len()
    });
    if manifest.is_none() {
        vm.set_register(11, 0);
    }
    vm.set_register(10, dsid_pointer);
    (dsid_pointer, dsid_bytes.len().saturating_add(manifest_len))
}

fn set_handle_operands(
    vm: &mut IVM,
    handle: &AssetHandle,
    intent: &RemoteSpendIntent,
    proof: Option<&ProofBlob>,
) {
    let handle_pointer = store_tlv(
        vm,
        PointerType::AssetHandle,
        &norito::to_bytes(handle).expect("encode handle"),
    );
    let intent_pointer = store_tlv(
        vm,
        PointerType::NoritoBytes,
        &norito::to_bytes(intent).expect("encode intent"),
    );
    let proof_pointer = proof.map_or(0, |proof| {
        store_tlv(
            vm,
            PointerType::ProofBlob,
            &norito::to_bytes(proof).expect("encode proof"),
        )
    });
    vm.set_register(10, handle_pointer);
    vm.set_register(11, intent_pointer);
    vm.set_register(12, proof_pointer);
}

fn set_proof_operands(vm: &mut IVM, dsid: DataSpaceId, proof: &ProofBlob) {
    let dsid_pointer = store_tlv(
        vm,
        PointerType::DataSpaceId,
        &norito::to_bytes(&dsid).expect("encode dsid"),
    );
    let proof_pointer = store_tlv(
        vm,
        PointerType::ProofBlob,
        &norito::to_bytes(proof).expect("encode proof blob"),
    );
    vm.set_register(10, dsid_pointer);
    vm.set_register(11, proof_pointer);
}

fn make_descriptor(dsid: DataSpaceId) -> axt::AxtDescriptor {
    axt::AxtDescriptor {
        dsids: vec![dsid],
        touches: vec![axt::AxtTouchSpec {
            dsid,
            read: vec!["orders".into()],
            write: vec!["ledger".into()],
        }],
    }
}

fn make_handle(
    binding: [u8; 32],
    target_lane: LaneId,
    manifest_root: [u8; 32],
    handle_era: u64,
    sub_nonce: u64,
    expiry_slot: u64,
) -> AssetHandle {
    AssetHandle {
        scope: vec!["transfer".into()],
        subject: HandleSubject {
            account: "sorauﾛ1PﾉｳﾇmEｴWｵebHﾑ6ﾔﾙｲヰiwuCWErJ7uｽoPGｱﾔnjﾑKﾋTCW2PV".into(),
            origin_dsid: None,
        },
        budget: HandleBudget {
            remaining: Quantity::from(200_u64),
            per_use: Some(Quantity::from(150_u64)),
        },
        handle_era,
        sub_nonce,
        group_binding: GroupBinding {
            composability_group_id: vec![0; 32],
            epoch_id: 1,
        },
        target_lane,
        axt_binding: binding.to_vec(),
        manifest_view_root: manifest_root.to_vec(),
        expiry_slot,
        max_clock_skew_ms: Some(0),
        issuer_context: Default::default(),
        issuer_signature: iroha_crypto::Signature::from_bytes(&[1_u8; 64]),
    }
}

fn make_policy_snapshot(
    dsid: DataSpaceId,
    manifest_root: [u8; 32],
    target_lane: LaneId,
    active_handle_era: u64,
    next_handle_counter: u64,
    current_slot: u64,
) -> AxtPolicySnapshot {
    let entries = vec![AxtPolicyBinding {
        dsid,
        policy: AxtPolicyEntry {
            manifest_root,
            target_lane,
            active_handle_era,
            next_handle_counter,
            current_slot,
        },
    }];
    AxtPolicySnapshot {
        version: AxtPolicySnapshot::compute_version(&entries),
        entries,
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

fn proof_blob_for(
    dsid: DataSpaceId,
    manifest_root: [u8; 32],
    proof_bytes: Vec<u8>,
    expiry_slot: u64,
) -> ProofBlob {
    let source_tx_commitment = test_digest(b"ivm-core-host-test:source-tx", &[&proof_bytes]);
    let claim_digest = test_digest(b"ivm-core-host-test:claim", &[&proof_bytes]);
    let witness_commitment = test_digest(b"ivm-core-host-test:witness", &[&proof_bytes]);
    let policy_commitment = test_digest(b"ivm-core-host-test:policy", &[&manifest_root]);
    let envelope = AxtProofEnvelope {
        dsid,
        manifest_root,
        da_commitment: None,
        proof: proof_bytes,
        fastpq_binding: Some(model::AxtFastpqBinding {
            parameter: "fastpq-lane-balanced".to_string(),
            source_dsid: dsid.as_u64(),
            source_dataspace: "ivm-core-host-test-dataspace".to_string(),
            source_receipt_id: format!("receipt-{}", hex::encode(source_tx_commitment.as_ref())),
            source_tx_commitment: hex::encode(source_tx_commitment.as_ref()),
            claim_type: "authorization".to_string(),
            claim_digest: hex::encode(claim_digest.as_ref()),
            witness_commitment: hex::encode(witness_commitment.as_ref()),
            policy_commitment: hex::encode(policy_commitment.as_ref()),
            verified_effect_type: "test_effect".to_string(),
            corridor: "ivm-core-host-test-corridor".to_string(),
            verifier_id: "fastpq".to_string(),
            verifier_version: "v1".to_string(),
            target_dsids: vec![dsid.as_u64()],
            effect_binding: None,
        }),
        committed_amount: None,
        amount_commitment: None,
    };
    ProofBlob {
        payload: norito::to_bytes(&envelope).expect("encode proof envelope"),
        expiry_slot: Some(expiry_slot),
    }
}

#[test]
fn core_host_handles_axt_syscalls_with_valid_tlvs() {
    let dsid = DataSpaceId::new(7);
    let manifest_root = [0x11; 32];
    let snapshot = make_policy_snapshot(dsid, manifest_root, LaneId::new(0), 1, 1, 1);
    let (mut host, mut vm, descriptor) = begin_policy_axt(&snapshot, dsid);

    let binding = axt::compute_binding(&descriptor).expect("binding");
    let handle = make_handle(binding, LaneId::new(0), manifest_root, 1, 1, 10);
    let manifest = TouchManifest {
        read: vec!["orders/0".into()],
        write: vec!["ledger/0".into()],
    };
    let (ds_ptr, touch_len) = set_touch_operands(&mut vm, dsid, Some(&manifest));
    assert_eq!(
        host.syscall(ivm::syscalls::SYSCALL_AXT_TOUCH, &mut vm),
        Ok(axt_gas(touch_len))
    );

    vm.set_register(10, ds_ptr);
    vm.set_register(11, 0);
    assert_eq!(
        host.syscall(ivm::syscalls::SYSCALL_VERIFY_DS_PROOF, &mut vm),
        Ok(AXT_VERIFY_EMPTY_GAS)
    );

    let intent = fixture_intent_with_amount(dsid, 100);
    set_handle_operands(&mut vm, &handle, &intent, None);
    assert_eq!(
        host.syscall(ivm::syscalls::SYSCALL_USE_ASSET_HANDLE, &mut vm),
        Ok(use_handle_gas(&handle, &intent, None))
    );

    assert_eq!(
        host.syscall(ivm::syscalls::SYSCALL_AXT_COMMIT, &mut vm),
        Ok(axt_commit_gas(1, 0, 1))
    );

    // Follow-up calls without an active AXT sequence must be rejected.
    vm.set_register(10, ds_ptr);
    vm.set_register(11, 0);
    assert_denied(
        host.syscall(ivm::syscalls::SYSCALL_AXT_TOUCH, &mut vm),
        "touch after commit",
    );
}

#[test]
fn core_host_rejects_duplicate_touch() {
    let dsid = DataSpaceId::new(8);
    let snapshot = make_policy_snapshot(dsid, [0x12; 32], LaneId::new(0), 1, 1, 1);
    let (mut host, mut vm, _) = begin_policy_axt(&snapshot, dsid);

    let manifest = TouchManifest {
        read: vec!["orders/dup".into()],
        write: vec!["ledger/dup".into()],
    };
    let (ds_ptr, _) = set_touch_operands(&mut vm, dsid, Some(&manifest));
    let manifest_ptr = vm.register(11);
    host.syscall(ivm::syscalls::SYSCALL_AXT_TOUCH, &mut vm)
        .expect("first touch");

    vm.set_register(10, ds_ptr);
    vm.set_register(11, manifest_ptr);
    assert_denied(
        host.syscall(ivm::syscalls::SYSCALL_AXT_TOUCH, &mut vm),
        "duplicate touch",
    );
}

#[test]
fn core_host_rejects_zero_manifest_root_ds_proof() {
    let dsid = DataSpaceId::new(9);
    let snapshot = make_policy_snapshot(dsid, [0; 32], LaneId::new(0), 1, 1, 2);
    let (mut host, mut vm, _) = begin_policy_axt(&snapshot, dsid);

    let manifest = TouchManifest {
        read: vec!["orders/proof".into()],
        write: vec!["ledger/proof".into()],
    };
    set_touch_operands(&mut vm, dsid, Some(&manifest));
    host.syscall(ivm::syscalls::SYSCALL_AXT_TOUCH, &mut vm)
        .expect("touch recorded");

    let proof = proof_blob_for(dsid, [0; 32], vec![0xA5], 10);
    set_proof_operands(&mut vm, dsid, &proof);
    assert_denied(
        host.syscall(ivm::syscalls::SYSCALL_VERIFY_DS_PROOF, &mut vm),
        "zero manifest-root proof",
    );
}

struct DenyAllPolicy;

impl axt::AxtPolicy for DenyAllPolicy {
    fn allow_touch(
        &self,
        _dsid: DataSpaceId,
        _manifest: &axt::TouchManifest,
    ) -> Result<(), VMError> {
        Err(VMError::PermissionDenied)
    }

    fn allow_handle(&self, _usage: &axt::HandleUsage) -> Result<(), VMError> {
        Err(VMError::PermissionDenied)
    }
}

#[test]
fn core_host_policy_rejects_touch_when_policy_denies() {
    let mut vm = IVM::new(1_000_000);
    let host = CoreHost::new().with_axt_policy(Arc::new(DenyAllPolicy));
    let mut host = host;

    let dsid = DataSpaceId::new(3);
    let descriptor = make_descriptor(dsid);
    begin_axt(&mut host, &mut vm, &descriptor);

    set_touch_operands(&mut vm, dsid, None);
    assert_denied(
        host.syscall(ivm::syscalls::SYSCALL_AXT_TOUCH, &mut vm),
        "policy-denied touch",
    );
}

#[test]
fn core_host_enforces_space_directory_policy_on_handles() {
    let dsid = DataSpaceId::new(9);
    let descriptor = make_descriptor(dsid);
    let binding = axt::compute_binding(&descriptor).expect("binding");
    let mut policies = HashMap::new();
    policies.insert(
        dsid,
        DataspaceAxtPolicy {
            manifest_root: [1; 32],
            target_lane: LaneId::new(2),
            active_handle_era: 1,
            next_handle_counter: 1,
            current_slot: 3,
        },
    );
    let policy = SpaceDirectoryAxtPolicy::from_snapshot(policies);
    let mut vm = IVM::new(1_000_000);
    let mut host = CoreHost::new().with_axt_policy(Arc::new(policy));

    // Begin AXT
    begin_axt(&mut host, &mut vm, &descriptor);

    // Touch the dataspace so handles are permitted.
    let (_, touch_len) = set_touch_operands(&mut vm, dsid, None);
    assert_eq!(
        host.syscall(ivm::syscalls::SYSCALL_AXT_TOUCH, &mut vm),
        Ok(axt_gas(touch_len))
    );

    // Lane/manifest match → allowed.
    let handle = make_handle(binding, LaneId::new(2), [1; 32], 1, 1, 10);
    let intent = fixture_intent(dsid);
    set_handle_operands(&mut vm, &handle, &intent, None);
    assert_eq!(
        host.syscall(ivm::syscalls::SYSCALL_USE_ASSET_HANDLE, &mut vm),
        Ok(use_handle_gas(&handle, &intent, None))
    );

    // Lane mismatch → denied.
    let bad_handle = make_handle(binding, LaneId::new(3), [1; 32], 1, 1, 10);
    set_handle_operands(&mut vm, &bad_handle, &intent, None);
    assert_denied(
        host.syscall(ivm::syscalls::SYSCALL_USE_ASSET_HANDLE, &mut vm),
        "handle lane mismatch",
    );
}

fn fixture_intent_with_amount(dsid: DataSpaceId, amount: u64) -> RemoteSpendIntent {
    RemoteSpendIntent {
        asset_dsid: dsid,
        op: SpendOp {
            kind: "transfer".into(),
            from: "sorauﾛ1PﾉｳﾇmEｴWｵebHﾑ6ﾔﾙｲヰiwuCWErJ7uｽoPGｱﾔnjﾑKﾋTCW2PV".into(),
            to: "sorauﾛ1Q2ｸBKzrｼStﾊYyXﾌ1ｹHｿｾkSveﾉyｻﾈHﾗｿug7zWﾑヰyRMH888".into(),
            amount: Some(Quantity::from(amount)),
        },
    }
}

fn fixture_intent(dsid: DataSpaceId) -> RemoteSpendIntent {
    fixture_intent_with_amount(dsid, 50)
}

fn convert_descriptor(model: &model::AxtDescriptor) -> axt::AxtDescriptor {
    axt::AxtDescriptor {
        dsids: model.dsids.clone(),
        touches: model
            .touches
            .iter()
            .map(|touch| axt::AxtTouchSpec {
                dsid: touch.dsid,
                read: touch.read.clone(),
                write: touch.write.clone(),
            })
            .collect(),
    }
}

fn convert_handle(model: &model::AssetHandle) -> AssetHandle {
    AssetHandle {
        scope: model.scope.clone(),
        subject: HandleSubject {
            account: model.subject.account.clone(),
            origin_dsid: model.subject.origin_dsid,
        },
        budget: HandleBudget {
            remaining: model.budget.remaining.clone(),
            per_use: model.budget.per_use.clone(),
        },
        handle_era: model.handle_era,
        sub_nonce: model.sub_nonce,
        group_binding: GroupBinding {
            composability_group_id: model.group_binding.composability_group_id.clone(),
            epoch_id: model.group_binding.epoch_id,
        },
        target_lane: model.target_lane,
        axt_binding: model.axt_binding.as_bytes().to_vec(),
        manifest_view_root: model.manifest_view_root.to_vec(),
        expiry_slot: model.expiry_slot,
        max_clock_skew_ms: model.max_clock_skew_ms,
        issuer_context: Default::default(),
        issuer_signature: model.issuer_signature.clone(),
    }
}

#[derive(Clone, Copy)]
enum HandleMutation {
    None,
    ManifestRoot([u8; 32]),
    ExpirySlot(u64),
    HandleEra(u64),
    SubNonce(u64),
    TargetLane(LaneId),
}

impl HandleMutation {
    fn apply(self, handle: &mut AssetHandle) {
        match self {
            Self::None => {}
            Self::ManifestRoot(root) => handle.manifest_view_root = root.to_vec(),
            Self::ExpirySlot(slot) => handle.expiry_slot = slot,
            Self::HandleEra(era) => handle.handle_era = era,
            Self::SubNonce(nonce) => handle.sub_nonce = nonce,
            Self::TargetLane(lane) => handle.target_lane = lane,
        }
    }
}

fn run_policy_snapshot_case(
    snapshot: &AxtPolicySnapshot,
    dsid: DataSpaceId,
    mutation: HandleMutation,
) -> Result<u64, VMError> {
    let descriptor = make_descriptor(dsid);
    let binding = axt::compute_binding(&descriptor).expect("binding");
    let policy_entry = snapshot
        .entries
        .iter()
        .find(|entry| entry.dsid == dsid)
        .map(|entry| entry.policy);
    let mut host = CoreHost::new()
        .with_axt_policy_snapshot(snapshot)
        .expect("canonical policy snapshot");
    let mut vm = IVM::new(1_000_000);

    let (begin_result, _) = try_begin_axt(&mut host, &mut vm, &descriptor);
    begin_result?;
    let manifest = TouchManifest {
        read: vec!["orders/policy".into()],
        write: vec!["ledger/policy".into()],
    };
    set_touch_operands(&mut vm, dsid, Some(&manifest));
    host.syscall(ivm::syscalls::SYSCALL_AXT_TOUCH, &mut vm)?;

    let mut handle = make_handle(
        binding,
        policy_entry.map_or_else(|| LaneId::new(0), |entry| entry.target_lane),
        policy_entry.map_or([0; 32], |entry| entry.manifest_root),
        policy_entry.map_or(1, |entry| core::cmp::max(entry.active_handle_era, 1)),
        policy_entry.map_or(1, |entry| core::cmp::max(entry.next_handle_counter, 1)),
        policy_entry.map_or(10, |entry| {
            core::cmp::max(entry.current_slot.saturating_add(5), 1)
        }),
    );
    mutation.apply(&mut handle);

    let intent = fixture_intent(dsid);
    set_handle_operands(&mut vm, &handle, &intent, None);
    host.syscall(ivm::syscalls::SYSCALL_USE_ASSET_HANDLE, &mut vm)
}

#[test]
fn core_host_builds_space_directory_policy_from_snapshot() {
    let dsid = DataSpaceId::new(11);
    let snapshot = make_policy_snapshot(dsid, [0xAB; 32], LaneId::new(6), 4, 7, 30);
    assert!(matches!(
        run_policy_snapshot_case(&snapshot, dsid, HandleMutation::None),
        Ok(gas) if gas > 0
    ));
}

#[test]
fn core_host_policy_snapshot_rejects_policy_mismatches() {
    let dsid = DataSpaceId::new(12);
    let snapshot = make_policy_snapshot(dsid, [0xCD; 32], LaneId::new(3), 5, 9, 40);

    for (label, mutation) in [
        (
            "manifest root mismatch",
            HandleMutation::ManifestRoot([0xEE; 32]),
        ),
        ("expired handle", HandleMutation::ExpirySlot(35)),
        ("low handle era", HandleMutation::HandleEra(4)),
        ("future handle era", HandleMutation::HandleEra(6)),
        ("low sub-nonce", HandleMutation::SubNonce(8)),
        ("future sub-nonce", HandleMutation::SubNonce(10)),
    ] {
        assert_denied(run_policy_snapshot_case(&snapshot, dsid, mutation), label);
    }
}

#[test]
fn core_host_policy_snapshot_rejects_unknown_dataspace() {
    let snapshot = make_policy_snapshot(DataSpaceId::new(99), [0x11; 32], LaneId::new(1), 1, 1, 10);
    let result = run_policy_snapshot_case(&snapshot, DataSpaceId::new(100), HandleMutation::None);
    assert_denied(result, "unknown dataspace");
}

fn run_wsv_policy_case(
    wsv: MockWorldStateView,
    dsid: DataSpaceId,
    mutation: HandleMutation,
) -> Result<u64, VMError> {
    let descriptor = make_descriptor(dsid);
    let binding = axt::compute_binding(&descriptor).expect("binding");
    let policies = wsv.axt_policy_snapshot();
    let policy = policies.get(&dsid).cloned().unwrap_or_default();
    let mut host = CoreHost::new().with_wsv_policy(&wsv);
    let mut vm = IVM::new(1_000_000);

    let (begin_result, _) = try_begin_axt(&mut host, &mut vm, &descriptor);
    begin_result?;
    let manifest = TouchManifest {
        read: vec!["orders/wsv".into()],
        write: vec!["ledger/wsv".into()],
    };
    set_touch_operands(&mut vm, dsid, Some(&manifest));
    host.syscall(ivm::syscalls::SYSCALL_AXT_TOUCH, &mut vm)?;

    let mut handle = make_handle(
        binding,
        policy.target_lane,
        policy.manifest_root,
        policy.active_handle_era.max(1),
        policy.next_handle_counter.max(1),
        wsv.current_slot().saturating_add(5),
    );
    mutation.apply(&mut handle);

    let intent = fixture_intent(dsid);
    set_handle_operands(&mut vm, &handle, &intent, None);
    host.syscall(ivm::syscalls::SYSCALL_USE_ASSET_HANDLE, &mut vm)
}

#[test]
fn core_host_builds_policy_from_wsv_snapshot() {
    let dsid = DataSpaceId::new(77);
    let mut wsv = MockWorldStateView::new();
    wsv.set_slot_length_ms(10);
    wsv.set_current_time_ms(50); // current_slot = 5
    wsv.set_axt_policy(
        dsid,
        DataspaceAxtPolicy {
            manifest_root: [0x99; 32],
            target_lane: LaneId::new(4),
            active_handle_era: 2,
            next_handle_counter: 3,
            current_slot: 0,
        },
    );

    let res = run_wsv_policy_case(wsv, dsid, HandleMutation::None);
    assert!(matches!(res, Ok(gas) if gas > 0));
}

#[test]
fn core_host_wsv_policy_rejects_lane_and_expiry_mismatches() {
    let dsid = DataSpaceId::new(78);
    let mut wsv = MockWorldStateView::new();
    wsv.set_slot_length_ms(10);
    wsv.set_current_time_ms(30); // current_slot = 3
    wsv.set_axt_policy(
        dsid,
        DataspaceAxtPolicy {
            manifest_root: [0x55; 32],
            target_lane: LaneId::new(2),
            active_handle_era: 1,
            next_handle_counter: 1,
            current_slot: 0,
        },
    );

    for (label, wsv, mutation) in [
        (
            "wrong lane",
            wsv.clone(),
            HandleMutation::TargetLane(LaneId::new(1)),
        ),
        ("expired handle", wsv, HandleMutation::ExpirySlot(2)),
    ] {
        assert_denied(run_wsv_policy_case(wsv, dsid, mutation), label);
    }
}

#[test]
fn core_host_wsv_policy_respects_explicit_current_slot() {
    let dsid = DataSpaceId::new(79);
    let mut wsv = MockWorldStateView::new();
    wsv.set_current_time_ms(100); // current_slot = 100
    wsv.set_axt_policy(
        dsid,
        DataspaceAxtPolicy {
            manifest_root: [0x33; 32],
            target_lane: LaneId::new(2),
            active_handle_era: 1,
            next_handle_counter: 1,
            current_slot: 5,
        },
    );

    let res = run_wsv_policy_case(wsv, dsid, HandleMutation::ExpirySlot(10));
    assert!(matches!(res, Ok(gas) if gas > 0));
}

#[test]
fn core_host_enforces_policy_snapshot() {
    let dsid = DataSpaceId::new(21);
    let manifest_root = [0xAA; 32];
    let entries = vec![AxtPolicyBinding {
        dsid,
        policy: AxtPolicyEntry {
            manifest_root,
            target_lane: LaneId::new(2),
            active_handle_era: 1,
            next_handle_counter: 1,
            current_slot: 0,
        },
    }];
    let snapshot = AxtPolicySnapshot {
        version: AxtPolicySnapshot::compute_version(&entries),
        entries,
    };
    let (mut host, mut vm, descriptor) = begin_policy_axt(&snapshot, dsid);

    let manifest = TouchManifest {
        read: vec!["orders/policy".into()],
        write: vec!["ledger/policy".into()],
    };
    let (_, touch_len) = set_touch_operands(&mut vm, dsid, Some(&manifest));
    assert_eq!(
        host.syscall(ivm::syscalls::SYSCALL_AXT_TOUCH, &mut vm),
        Ok(axt_gas(touch_len))
    );

    let binding = axt::compute_binding(&descriptor).expect("binding");
    let mut handle = make_handle(binding, LaneId::new(1), manifest_root, 1, 10, 5);
    let intent = fixture_intent_with_amount(dsid, 1);
    let proof = proof_blob_for(dsid, manifest_root, vec![0xBB], 10);

    // Wrong lane -> reject
    set_handle_operands(&mut vm, &handle, &intent, Some(&proof));
    assert_denied(
        host.syscall(ivm::syscalls::SYSCALL_USE_ASSET_HANDLE, &mut vm),
        "wrong policy lane",
    );

    // Correct lane still fails closed when an inline proof requires a real verifier.
    handle.target_lane = LaneId::new(2);
    set_handle_operands(&mut vm, &handle, &intent, Some(&proof));
    assert_denied(
        host.syscall(ivm::syscalls::SYSCALL_USE_ASSET_HANDLE, &mut vm),
        "inline proof without verifier",
    );
    // No handle was accepted after the fail-closed inline proof, so commit only
    // closes the standalone sequence.
    assert_eq!(
        host.syscall(ivm::syscalls::SYSCALL_AXT_COMMIT, &mut vm),
        Ok(axt_commit_gas(1, 0, 0))
    );
}

#[test]
fn core_host_rejects_inline_proof_manifest_mismatch() {
    let dsid = DataSpaceId::new(22);
    let manifest_root = [0xAB; 32];
    let snapshot = make_policy_snapshot(dsid, manifest_root, LaneId::new(0), 1, 1, 4);
    let (mut host, mut vm, descriptor) = begin_policy_axt(&snapshot, dsid);

    let manifest = TouchManifest {
        read: vec!["orders/inline".into()],
        write: vec!["ledger/inline".into()],
    };
    let (_, touch_len) = set_touch_operands(&mut vm, dsid, Some(&manifest));
    assert_eq!(
        host.syscall(ivm::syscalls::SYSCALL_AXT_TOUCH, &mut vm),
        Ok(axt_gas(touch_len))
    );

    let binding = axt::compute_binding(&descriptor).expect("binding");
    let handle = make_handle(binding, LaneId::new(0), manifest_root, 1, 1, 8);
    let intent = fixture_intent_with_amount(dsid, 2);
    let wrong_proof = proof_blob_for(dsid, [0xCD; 32], vec![0xEE, 0xEE], 6);
    set_handle_operands(&mut vm, &handle, &intent, Some(&wrong_proof));
    assert_denied(
        host.syscall(ivm::syscalls::SYSCALL_USE_ASSET_HANDLE, &mut vm),
        "inline proof manifest mismatch",
    );
}

#[test]
fn core_host_rejects_proof_within_skew_without_verifier() {
    use std::num::NonZeroU64;

    let mut vm = IVM::new(1_000_000);
    let dsid = DataSpaceId::new(23);
    let manifest_root = [0xAC; 32];
    let snapshot = make_policy_snapshot(dsid, manifest_root, LaneId::new(0), 1, 1, 5);
    let mut host = CoreHost::new()
        .with_axt_timing(NonZeroU64::new(1).expect("slot length"), 1)
        .and_then(|host| host.with_axt_policy_snapshot(&snapshot))
        .expect("canonical policy snapshot");

    let descriptor = make_descriptor(dsid);
    begin_axt(&mut host, &mut vm, &descriptor);

    let proof = proof_blob_for(dsid, manifest_root, vec![0xAA], 4);
    set_proof_operands(&mut vm, dsid, &proof);
    assert_denied(
        host.syscall(ivm::syscalls::SYSCALL_VERIFY_DS_PROOF, &mut vm),
        "proof within skew without verifier",
    );
    assert!(host.axt_recorded_proof_payload(dsid).is_none());
    let cache_status = host
        .axt_cached_proof_status(dsid)
        .expect("preflight rejection should be cached");
    assert!(!cache_status.0);
    assert_eq!(cache_status.1, Some(manifest_root));
}

#[test]
fn core_host_rejects_inline_proof_zero_expiry_slot() {
    let dsid = DataSpaceId::new(24);
    let manifest_root = [0xAD; 32];
    let snapshot = make_policy_snapshot(dsid, manifest_root, LaneId::new(0), 1, 1, 0);
    let (mut host, mut vm, descriptor) = begin_policy_axt(&snapshot, dsid);

    let manifest = TouchManifest {
        read: vec!["orders/inline".into()],
        write: vec!["ledger/inline".into()],
    };
    let (_, touch_len) = set_touch_operands(&mut vm, dsid, Some(&manifest));
    assert_eq!(
        host.syscall(ivm::syscalls::SYSCALL_AXT_TOUCH, &mut vm),
        Ok(axt_gas(touch_len))
    );

    let binding = axt::compute_binding(&descriptor).expect("binding");
    let handle = make_handle(binding, LaneId::new(0), manifest_root, 1, 1, 10);
    let intent = fixture_intent_with_amount(dsid, 1);
    let proof = proof_blob_for(dsid, manifest_root, vec![0xBB], 0);
    set_handle_operands(&mut vm, &handle, &intent, Some(&proof));
    assert_norito_invalid(
        host.syscall(ivm::syscalls::SYSCALL_USE_ASSET_HANDLE, &mut vm),
        "zero inline-proof expiry",
    );
}

fn exercise_fixture_handle(
    descriptor: &axt::AxtDescriptor,
    snapshot: &AxtPolicySnapshot,
    handle: &AssetHandle,
    intent: &RemoteSpendIntent,
) -> Result<u64, VMError> {
    let slot_length_ms = std::num::NonZeroU64::new(1).expect("non-zero slot length");
    let max_clock_skew_ms = handle.max_clock_skew_ms.map(u64::from).unwrap_or(0);
    let mut host = CoreHost::new()
        .with_axt_timing(slot_length_ms, max_clock_skew_ms)
        .and_then(|host| host.with_axt_policy_snapshot(snapshot))
        .expect("canonical policy snapshot");
    let mut vm = IVM::new(1_000_000);

    let (begin_result, _) = try_begin_axt(&mut host, &mut vm, descriptor);
    begin_result?;

    let dsid = descriptor
        .dsids
        .first()
        .copied()
        .expect("descriptor contains a dataspace");
    let manifest = TouchManifest {
        read: vec!["orders/ready".into()],
        write: vec!["ledger/ready".into()],
    };
    set_touch_operands(&mut vm, dsid, Some(&manifest));
    host.syscall(ivm::syscalls::SYSCALL_AXT_TOUCH, &mut vm)?;

    set_handle_operands(&mut vm, handle, intent, None);
    host.syscall(ivm::syscalls::SYSCALL_USE_ASSET_HANDLE, &mut vm)
}

#[test]
fn core_host_enforces_fixture_snapshot_fields() {
    let model_descriptor: model::AxtDescriptor =
        norito::decode_from_bytes(axt_golden::AXT_DESCRIPTOR).expect("decode descriptor");
    let descriptor = convert_descriptor(&model_descriptor);
    let snapshot: AxtPolicySnapshot =
        norito::decode_from_bytes(axt_golden::AXT_POLICY).expect("decode snapshot");
    let model_handle: model::AssetHandle =
        norito::decode_from_bytes(axt_golden::AXT_HANDLE).expect("decode handle");
    let base_handle = convert_handle(&model_handle);
    let policy_entry = snapshot
        .entries
        .first()
        .expect("snapshot contains policy entry");
    let mut base_intent = fixture_intent(
        descriptor
            .dsids
            .first()
            .copied()
            .expect("dataspace id present"),
    );
    base_intent.op.from = base_handle.subject.account.clone();

    {
        use std::num::NonZeroU64;

        use axt::AxtPolicy;
        let dsid = base_intent.asset_dsid;
        axt::validate_descriptor(&descriptor).expect("fixture descriptor must be canonical");
        let binding = axt::compute_binding(&descriptor).expect("binding");
        assert_eq!(
            base_handle
                .binding_array()
                .expect("fixture handle must carry binding bytes"),
            binding,
            "fixture handle binding must match descriptor"
        );
        let mut state = axt::HostAxtState::new(descriptor.clone(), binding);
        state
            .record_touch(
                dsid,
                TouchManifest {
                    read: vec!["orders/ready".into()],
                    write: vec!["ledger/ready".into()],
                },
            )
            .expect("touch recorded");
        let usage = axt::HandleUsage {
            handle: base_handle.clone(),
            intent: base_intent.clone(),
            proof: None,
            amount: Quantity::from(50_u64),
            amount_commitment: None,
        };
        let max_clock_skew_ms = base_handle.max_clock_skew_ms.map(u64::from).unwrap_or(0);
        let policy = SpaceDirectoryAxtPolicy::from_policy_snapshot_with_timing(
            &snapshot,
            NonZeroU64::new(1).expect("non-zero slot length"),
            max_clock_skew_ms,
        )
        .expect("canonical policy snapshot");
        policy
            .allow_handle(&usage)
            .expect("policy should allow fixture handle");
        state
            .record_handle(usage)
            .expect("state should accept fixture handle");
    }

    let base_result = exercise_fixture_handle(&descriptor, &snapshot, &base_handle, &base_intent);
    assert!(
        matches!(&base_result, Ok(gas) if *gas > 0),
        "fixture handle must be accepted, got {base_result:?}"
    );

    for (label, mutation, zero_clock_skew) in [
        (
            "fixture lane mismatch",
            HandleMutation::TargetLane(LaneId::new(policy_entry.policy.target_lane.as_u32() + 1)),
            false,
        ),
        (
            "fixture manifest-root mismatch",
            HandleMutation::ManifestRoot([0xFF; 32]),
            false,
        ),
        (
            "fixture expiry",
            HandleMutation::ExpirySlot(policy_entry.policy.current_slot.saturating_sub(1)),
            true,
        ),
        (
            "fixture handle era",
            HandleMutation::HandleEra(policy_entry.policy.active_handle_era - 1),
            false,
        ),
        (
            "fixture sub-nonce",
            HandleMutation::SubNonce(policy_entry.policy.next_handle_counter - 1),
            false,
        ),
    ] {
        let mut handle = base_handle.clone();
        mutation.apply(&mut handle);
        if zero_clock_skew {
            handle.max_clock_skew_ms = Some(0);
        }
        let result = exercise_fixture_handle(&descriptor, &snapshot, &handle, &base_intent);
        assert_denied(result, label);
    }

    let empty_snapshot = AxtPolicySnapshot::default();
    let result = exercise_fixture_handle(&descriptor, &empty_snapshot, &base_handle, &base_intent);
    assert_denied(result, "missing fixture policy");
}

#[test]
fn core_host_caches_fail_closed_ds_proof_per_slot() {
    let dsid = DataSpaceId::new(25);
    let manifest_root = [0xAB; 32];
    let snapshot = make_policy_snapshot(dsid, manifest_root, LaneId::new(4), 1, 1, 10);
    let (mut host, mut vm, _) = begin_policy_axt(&snapshot, dsid);

    let manifest = TouchManifest {
        read: vec!["orders/ready".into()],
        write: vec!["ledger/ready".into()],
    };
    set_touch_operands(&mut vm, dsid, Some(&manifest));
    host.syscall(ivm::syscalls::SYSCALL_AXT_TOUCH, &mut vm)
        .expect("touch recorded");

    let proof = proof_blob_for(dsid, manifest_root, vec![0xAA], 50);
    set_proof_operands(&mut vm, dsid, &proof);
    assert_denied(
        host.syscall(ivm::syscalls::SYSCALL_VERIFY_DS_PROOF, &mut vm),
        "initial fail-closed proof verification",
    );
    // Second verification in the same slot should hit the cached rejection.
    assert_denied(
        host.syscall(ivm::syscalls::SYSCALL_VERIFY_DS_PROOF, &mut vm),
        "cached fail-closed proof verification",
    );

    let cache_status = host
        .axt_cached_proof_status(dsid)
        .expect("cache entry present");
    assert!(!cache_status.0, "expected cached proof to be invalid");
    assert_eq!(
        cache_status.1.expect("manifest cached"),
        manifest_root,
        "cached manifest root should match policy"
    );
    assert!(host.axt_recorded_proof_payload(dsid).is_none());

    let host = host
        .with_axt_timing(
            std::num::NonZeroU64::new(2).expect("non-zero slot length"),
            1,
        )
        .expect("cached canonical policy snapshot");
    assert!(
        host.axt_cached_proof_status(dsid).is_none(),
        "timing changes must invalidate proof decisions made under the old window"
    );
}

#[test]
fn core_host_caches_rejected_proof_per_slot() {
    let dsid = DataSpaceId::new(26);
    let manifest_root = [0xCD; 32];
    let snapshot = make_policy_snapshot(dsid, manifest_root, LaneId::new(4), 1, 1, 8);
    let (mut host, mut vm, _) = begin_policy_axt(&snapshot, dsid);

    let manifest = TouchManifest {
        read: vec!["orders".into()],
        write: vec!["ledger".into()],
    };
    set_touch_operands(&mut vm, dsid, Some(&manifest));
    host.syscall(ivm::syscalls::SYSCALL_AXT_TOUCH, &mut vm)
        .expect("touch recorded");

    let wrong_root = [0xEF; 32];
    let proof = proof_blob_for(dsid, wrong_root, vec![0x11, 0x22], 20);
    set_proof_operands(&mut vm, dsid, &proof);
    assert_denied(
        host.syscall(ivm::syscalls::SYSCALL_VERIFY_DS_PROOF, &mut vm),
        "wrong-root proof verification",
    );
    // Cached rejection should short-circuit the retry.
    assert_denied(
        host.syscall(ivm::syscalls::SYSCALL_VERIFY_DS_PROOF, &mut vm),
        "cached wrong-root proof verification",
    );
    assert!(host.axt_recorded_proof_payload(dsid).is_none());
    let cache_status = host
        .axt_cached_proof_status(dsid)
        .expect("cache entry present");
    assert!(!cache_status.0, "cached proof should be marked invalid");
    assert_eq!(
        cache_status.1.expect("cached manifest root"),
        wrong_root,
        "cached manifest root tracks the offending payload"
    );
}

#[test]
fn core_host_fails_closed_multi_dataspace_axt_flow_without_verifier() {
    let dsid_a = DataSpaceId::new(31);
    let dsid_b = DataSpaceId::new(32);
    let descriptor = axt::AxtDescriptor {
        dsids: vec![dsid_a, dsid_b],
        touches: vec![
            axt::AxtTouchSpec {
                dsid: dsid_a,
                read: vec!["orders/".into()],
                write: vec!["ledger/".into()],
            },
            axt::AxtTouchSpec {
                dsid: dsid_b,
                read: vec!["fx/".into()],
                write: vec!["settle/".into()],
            },
        ],
    };
    let policy_a = AxtPolicyBinding {
        dsid: dsid_a,
        policy: AxtPolicyEntry {
            manifest_root: [0xA1; 32],
            target_lane: LaneId::new(3),
            active_handle_era: 1,
            next_handle_counter: 1,
            current_slot: 12,
        },
    };
    let policy_b = AxtPolicyBinding {
        dsid: dsid_b,
        policy: AxtPolicyEntry {
            manifest_root: [0xB2; 32],
            target_lane: LaneId::new(3),
            active_handle_era: 1,
            next_handle_counter: 1,
            current_slot: 12,
        },
    };
    let entries = vec![policy_a, policy_b];
    let snapshot = AxtPolicySnapshot {
        version: AxtPolicySnapshot::compute_version(&entries),
        entries,
    };

    let mut host = CoreHost::new()
        .with_axt_policy_snapshot(&snapshot)
        .expect("canonical policy snapshot");
    let mut vm = IVM::new(1_000_000);

    begin_axt(&mut host, &mut vm, &descriptor);

    for (dsid, manifest) in [
        (
            dsid_a,
            TouchManifest {
                read: vec!["orders/abc".into()],
                write: vec!["ledger/abc".into()],
            },
        ),
        (
            dsid_b,
            TouchManifest {
                read: vec!["fx/spot".into()],
                write: vec!["settle/spot".into()],
            },
        ),
    ] {
        set_touch_operands(&mut vm, dsid, Some(&manifest));
        host.syscall(ivm::syscalls::SYSCALL_AXT_TOUCH, &mut vm)
            .expect("touch recorded");
    }

    for (dsid, root) in [(dsid_a, [0xA1; 32]), (dsid_b, [0xB2; 32])] {
        let proof = proof_blob_for(dsid, root, vec![0x33, 0x44], 40);
        set_proof_operands(&mut vm, dsid, &proof);
        assert_denied(
            host.syscall(ivm::syscalls::SYSCALL_VERIFY_DS_PROOF, &mut vm),
            "multi-dataspace proof without verifier",
        );
        let cache_status = host
            .axt_cached_proof_status(dsid)
            .expect("preflight rejection cached");
        assert!(!cache_status.0);
        assert_eq!(cache_status.1, Some(root));
    }

    assert_eq!(
        host.syscall(ivm::syscalls::SYSCALL_AXT_COMMIT, &mut vm),
        Ok(axt_commit_gas(2, 0, 0))
    );
}

#[test]
fn core_host_rejects_zero_manifest_root_policy() {
    let dsid = DataSpaceId::new(17);
    let descriptor = make_descriptor(dsid);
    let binding = axt::compute_binding(&descriptor).expect("binding");
    let handle = make_handle(binding, LaneId::new(4), [0; 32], 0, 0, 5);
    let intent = fixture_intent(dsid);
    let snapshot = make_policy_snapshot(dsid, [0; 32], LaneId::new(4), 0, 0, 1);

    assert_denied(
        exercise_fixture_handle(&descriptor, &snapshot, &handle, &intent),
        "zero manifest-root policy",
    );
}
