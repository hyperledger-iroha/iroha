//! Integration tests covering the `SoraFS` pin registry flows.
#![allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]

use std::{collections::BTreeSet, convert::TryInto, env, fs, path::PathBuf};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STD};
use iroha_core::{
    smartcontracts::Execute,
    state::{State, WorldReadOnly},
};
use iroha_crypto::{Algorithm, KeyPair, PrivateKey, PublicKey, Signature};
use iroha_data_model::{
    isi::{
        error::{InstructionExecutionError, InvalidParameterError},
        sorafs::{
            ApprovePinManifest, BindManifestAlias, CompleteReplicationOrder, IssueReplicationOrder,
            RegisterPinManifest, RetirePinManifest,
        },
    },
    prelude::*,
    sorafs::{
        capacity::ProviderId,
        pin_registry::{
            ManifestAliasBinding, ManifestAliasId, ManifestDigest, PinManifestRecord, PinPolicy,
            ReplicationOrderId, StorageClass,
        },
    },
};
use mv::storage::StorageReadOnly;
use norito::{decode_from_bytes, json, json::Value, to_bytes};
use sorafs_manifest::{
    AliasBindingV1, CouncilSignature, ReplicationOrderV1,
    pin_registry::{AliasProofBundleV1, alias_merkle_root, alias_proof_signature_digest},
};

#[path = "common/pin_registry_fixture.rs"]
mod pin_registry_fixture;
use pin_registry_fixture::{
    alice, block_header, bootstrap_sorafs, checked_ed25519_public_key_bytes, chunk_digest_for_seed,
    completion_anchor, completion_authority, council_keypair, default_chunker, default_digest,
    default_policy, fixture_seed_for_digest, make_state, manifest_digest_for_seed,
    manifest_fixture, manifest_fixture_with_chunk_digest, replication_order, root_cid_for_manifest,
    seed_completion_anchor, snapshot_json,
};

const FIXTURE_PATH: &str = "tests/fixtures/sorafs_pin_registry/snapshot.json";

#[test]
fn pin_registry_snapshot_matches_fixture() {
    let state = make_state();
    seed_completion_anchor(&state);
    assert_eq!(
        state
            .view()
            .block_hashes()
            .first()
            .map(|hash| *hash.as_ref()),
        Some(completion_anchor().block_hash),
        "provider completion anchor must name the exact committed prefix"
    );
    let mut block = state.block(block_header(2));
    let mut tx = block.transaction();
    bootstrap_sorafs(&mut tx);

    let (digest, chunk_digest) = manifest_ids_for_seed(0xAA);
    let council_keys = council_keypair();

    register_and_approve(&mut tx, digest, chunk_digest, &council_keys);

    let alias_binding =
        bind_manifest_alias(&mut tx, digest, 12, 36, &council_keys).expect("bind alias");

    let providers = [
        ProviderId::new([0x51; 32]),
        ProviderId::new([0x52; 32]),
        ProviderId::new([0x53; 32]),
    ];
    let order_id = ReplicationOrderId::new([0x44; 32]);
    let order_struct = replication_order(order_id, digest, &providers, 3);
    issue_replication_order(&mut tx, order_id, order_struct, 20, 28)
        .expect("issue replication order");

    for provider_id in providers {
        CompleteReplicationOrder {
            order_id,
            provider_id,
            completion_epoch: 25,
            expected_authority: completion_authority(&alice()),
            expected_assignment_revision: 1,
            finalized_anchor: completion_anchor(),
        }
        .execute(&alice(), &mut tx)
        .expect("complete provider replication assignment");
    }

    tx.apply();
    block.commit().expect("commit block");

    let view = state.view();
    let world = view.world();

    let manifest = world.pin_manifests().get(&digest).expect("manifest stored");
    let alias_id = ManifestAliasId::from(&alias_binding);
    let alias_record = world
        .manifest_aliases()
        .get(&alias_id)
        .expect("alias stored");
    let order_record = world
        .replication_orders()
        .get(&order_id)
        .expect("order stored");

    let snapshot = snapshot_json(manifest, alias_record, order_record);
    let fixture = load_fixture();

    if env::var_os("UPDATE_FIXTURES").is_some() {
        let fixture_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(FIXTURE_PATH);
        let mut payload = norito::json::to_vec_pretty(&snapshot).expect("serialize fixture");
        payload.push(b'\n');
        fs::write(&fixture_path, payload).expect("write fixture");
        panic!(
            "fixture updated: {}. Re-run tests without UPDATE_FIXTURES to verify.",
            fixture_path.display()
        );
    }

    assert_eq!(
        snapshot, fixture,
        "generated snapshot does not match fixture JSON"
    );
}

#[test]
fn alias_proof_fixture_decodes() {
    let fixture = load_fixture();
    let alias_entry = fixture["aliases"]
        .as_array()
        .and_then(|array| array.first())
        .and_then(Value::as_object)
        .expect("alias fixture entry");

    let proof_b64 = alias_entry
        .get("proof_b64")
        .and_then(Value::as_str)
        .expect("alias proof base64");
    let proof_bytes = BASE64_STD
        .decode(proof_b64)
        .expect("alias proof base64 decoding");

    let bundle: AliasProofBundleV1 =
        decode_from_bytes(&proof_bytes).expect("decode alias proof bundle");

    assert_eq!(bundle.binding.alias, "sora/docs");
    assert_eq!(bundle.binding.bound_at, 12);
    assert_eq!(bundle.binding.expiry_epoch, 36);
    assert_eq!(
        bundle.binding.manifest_cid.as_slice(),
        root_cid_for_manifest(default_digest()).as_bytes()
    );
    assert!(
        !bundle.council_signatures.is_empty(),
        "alias proof bundle must contain council signatures"
    );

    let reencoded = to_bytes(&bundle).expect("re-encode alias proof bundle");
    assert_eq!(
        BASE64_STD.encode(reencoded),
        proof_b64,
        "alias proof bundle must roundtrip to the fixture payload"
    );

    let first_sig = &bundle.council_signatures[0];
    let signer =
        PublicKey::from_bytes(Algorithm::Ed25519, &first_sig.signer).expect("parse signer key");
    let signature = Signature::try_from_bytes(&first_sig.signature)
        .expect("council fixture signature must pass checked admission");
    let digest = alias_proof_signature_digest(&bundle);
    signature
        .verify(&signer, digest.as_ref())
        .expect("council signature verifies");
}

#[test]
fn replication_order_fixture_decodes() {
    let fixture = load_fixture();
    let order_entry = fixture["replication_orders"]
        .as_array()
        .and_then(|array| array.first())
        .and_then(Value::as_object)
        .expect("replication order fixture entry");

    let order_b64 = order_entry
        .get("canonical_order_b64")
        .and_then(Value::as_str)
        .expect("replication order base64");
    let order_bytes = BASE64_STD
        .decode(order_b64)
        .expect("replication order base64 decoding");

    let order: ReplicationOrderV1 =
        decode_from_bytes(&order_bytes).expect("decode replication order");

    assert_eq!(order.order_id, [0x44; 32]);
    assert_eq!(order.manifest_digest, *default_digest().as_bytes());
    assert_eq!(order.target_replicas, 3);
    assert_eq!(order.assignments.len(), 3);
    assert_eq!(
        order.chunking_profile,
        format!(
            "{}.{}@{}",
            default_chunker().namespace,
            default_chunker().name,
            default_chunker().semver
        )
    );
    assert_eq!(order.issued_at, 1_700_000_000);
    assert_eq!(order.deadline_at, 1_700_086_400);

    let reencoded = to_bytes(&order).expect("re-encode replication order");
    assert_eq!(
        BASE64_STD.encode(reencoded),
        order_b64,
        "replication order canonical payload must match fixture bytes"
    );
}

#[test]
fn duplicate_alias_binding_is_rejected() {
    let state = make_state();
    let council_keys = council_keypair();

    {
        let mut block = state.block(block_header(1));
        let mut tx = block.transaction();
        bootstrap_sorafs(&mut tx);
        let (digest, chunk_digest) = manifest_ids_for_seed(0xAA);

        register_and_approve(&mut tx, digest, chunk_digest, &council_keys);

        bind_manifest_alias(&mut tx, digest, 12, 36, &council_keys)
            .expect("initial alias bind succeeds");

        tx.apply();
        block.commit().expect("commit block");
    }

    let (digest_b, chunk_digest_b) = manifest_ids_for_seed(0xBB);

    let mut block = state.block(block_header(2));
    let mut tx = block.transaction();
    bootstrap_sorafs(&mut tx);

    register_and_approve(&mut tx, digest_b, chunk_digest_b, &council_keys);
    let err = bind_manifest_alias(&mut tx, digest_b, 16, 36, &council_keys)
        .expect_err("duplicate alias binding must fail");

    let message = smart_contract_error_message(err);
    assert!(
        message.contains("alias `sora/docs` is already"),
        "expected duplicate alias error message, got {message}"
    );
}

#[test]
fn replication_order_with_mismatched_profile_is_rejected() {
    let state = make_state();
    let council_keys = council_keypair();
    let (digest, chunk_digest) = manifest_ids_for_seed(0xAA);

    let mut block = state.block(block_header(1));
    let mut tx = block.transaction();
    bootstrap_sorafs(&mut tx);

    register_and_approve(&mut tx, digest, chunk_digest, &council_keys);

    let providers = [
        ProviderId::new([0x61; 32]),
        ProviderId::new([0x62; 32]),
        ProviderId::new([0x63; 32]),
    ];
    let order_id = ReplicationOrderId::new([0x45; 32]);
    let mut order_struct = replication_order(order_id, digest, &providers, 3);
    order_struct.chunking_profile = "sorafs.chunker@9.9.9".into();
    let err = issue_replication_order(&mut tx, order_id, order_struct, 20, 28)
        .expect_err("replication order with mismatched profile must be rejected");

    let message = smart_contract_error_message(err);
    assert!(
        message.contains("unknown chunker handle"),
        "expected unknown chunker handle validation failure, got {message}"
    );
}

#[test]
fn alias_binding_with_expiry_before_bound_is_rejected() {
    let state = make_state();
    let council_keys = council_keypair();

    let mut block = state.block(block_header(1));
    let mut tx = block.transaction();
    bootstrap_sorafs(&mut tx);
    let (digest, chunk_digest) = manifest_ids_for_seed(0xAA);

    register_and_approve(&mut tx, digest, chunk_digest, &council_keys);

    let err = bind_manifest_alias(&mut tx, digest, 12, 10, &council_keys)
        .expect_err("expiry before bound must be rejected");

    let message = smart_contract_error_message(err);
    assert!(
        message.contains("expiry epoch"),
        "expected expiry-before-bound rejection, got {message}"
    );
}

#[test]
fn alias_binding_exceeding_retention_is_rejected() {
    let state = make_state();
    let council_keys = council_keypair();

    let mut block = state.block(block_header(1));
    let mut tx = block.transaction();
    bootstrap_sorafs(&mut tx);
    let (digest, chunk_digest) = manifest_ids_for_seed(0xAA);

    register_and_approve(&mut tx, digest, chunk_digest, &council_keys);

    let err = bind_manifest_alias(&mut tx, digest, 12, 100, &council_keys)
        .expect_err("expiry after retention must be rejected");

    let message = smart_contract_error_message(err);
    assert!(
        message.contains("retention"),
        "expected retention guard, got {message}"
    );
}

#[test]
fn replication_order_below_min_replicas_is_rejected() {
    let state = make_state();
    let council_keys = council_keypair();
    let (digest, chunk_digest) = manifest_ids_for_seed(0xAA);

    let mut block = state.block(block_header(1));
    let mut tx = block.transaction();
    bootstrap_sorafs(&mut tx);

    register_and_approve(&mut tx, digest, chunk_digest, &council_keys);

    let providers = [
        ProviderId::new([0x71; 32]),
        ProviderId::new([0x72; 32]),
        ProviderId::new([0x73; 32]),
    ];
    let order_id = ReplicationOrderId::new([0x46; 32]);
    let order_struct = replication_order(order_id, digest, &providers, 1);
    let err = issue_replication_order(&mut tx, order_id, order_struct, 20, 28)
        .expect_err("replication order below minimum replicas must be rejected");

    let message = smart_contract_error_message(err);
    assert!(
        message.contains("target replicas"),
        "expected target replicas rejection, got {message}"
    );
}

#[test]
fn register_manifest_rejects_unknown_chunker_profile() {
    let state = make_state();
    let mut block = state.block(block_header(1));
    let mut tx = block.transaction();
    bootstrap_sorafs(&mut tx);

    let mut manifest = manifest_fixture(0xCC);
    manifest.chunking.namespace = "unknown".into();
    manifest.chunking.name = "mystery".into();

    let err = RegisterPinManifest {
        manifest_payload: manifest.encode().expect("encode invalid manifest"),
        submitted_epoch: 5,
        alias: None,
        successor_of: None,
    }
    .execute(&alice(), &mut tx)
    .expect_err("manifest with unknown chunker must be rejected");

    let message = smart_contract_error_message(err);
    assert!(
        message.contains("chunker descriptor mismatch"),
        "expected chunker descriptor validation failure, got {message}"
    );
}

#[test]
fn register_manifest_rejects_policy_above_governance_replica_ceiling() {
    let mut state = make_state();
    state.gov.sorafs_pin_policy.max_replicas_ceiling = Some(2);

    assert_governed_policy_rejection(
        state,
        default_policy(),
        "pin policy exceeds maximum replicas 2",
    );
}

#[test]
fn register_manifest_rejects_policy_beyond_governance_retention_ceiling() {
    let mut state = make_state();
    state.gov.sorafs_pin_policy.max_retention_epoch = Some(30);

    let mut policy = default_policy();
    policy.retention_epoch = 31;
    assert_governed_policy_rejection(state, policy, "pin retention epoch must be <= 30");
}

#[test]
fn register_manifest_rejects_storage_class_outside_governance_allowlist() {
    let mut state = make_state();
    state.gov.sorafs_pin_policy.allowed_storage_classes =
        Some(BTreeSet::from([StorageClass::Cold]));

    assert_governed_policy_rejection(
        state,
        default_policy(),
        "storage class `Hot` is not permitted by policy",
    );
}

#[test]
fn register_manifest_rejects_unknown_successor() {
    let state = make_state();
    let mut block = state.block(block_header(1));
    let mut tx = block.transaction();
    bootstrap_sorafs(&mut tx);

    let unknown_parent = manifest_digest_for_seed(0xF1);

    let err = register_manifest(&mut tx, 0xE1, 5, Some(unknown_parent))
        .expect_err("successor must reference existing manifest");

    let message = smart_contract_error_message(err);
    assert!(
        message.contains("is not registered"),
        "expected unknown successor message, got {message}"
    );
}

#[test]
fn register_manifest_rejects_self_successor() {
    let state = make_state();
    let mut block = state.block(block_header(1));
    let mut tx = block.transaction();
    bootstrap_sorafs(&mut tx);

    let digest = manifest_digest_for_seed(0xE2);

    let err = register_manifest(&mut tx, 0xE2, 5, Some(digest))
        .expect_err("manifest cannot succeed itself");

    let message = smart_contract_error_message(err);
    assert!(
        message.contains("cannot declare itself as successor"),
        "expected self-successor guard message, got {message}"
    );
}

#[test]
fn register_manifest_accepts_active_successor() {
    let state = make_state();
    let mut block = state.block(block_header(1));
    let mut tx = block.transaction();
    bootstrap_sorafs(&mut tx);

    let parent = manifest_digest_for_seed(0xE3);
    register_manifest(&mut tx, 0xE3, 5, None).expect("register predecessor");
    tx.apply();
    block.commit().expect("commit predecessor");

    let mut block = state.block(block_header(2));
    let mut tx = block.transaction();
    bootstrap_sorafs(&mut tx);
    register_manifest(&mut tx, 0xE4, 6, Some(parent))
        .expect("active predecessor should accept successor");

    let stored = tx
        .world()
        .pin_manifests()
        .get(&manifest_digest_for_seed(0xE4))
        .expect("successor stored");
    assert_eq!(stored.successor_of, Some(parent));
}

#[test]
fn register_manifest_rejects_retired_successor() {
    let state = make_state();
    let council_keys = council_keypair();
    let parent = manifest_digest_for_seed(0xE5);

    let mut block = state.block(block_header(1));
    let mut tx = block.transaction();
    bootstrap_sorafs(&mut tx);
    register_and_approve(&mut tx, parent, chunk_digest_for_seed(0xE5), &council_keys);
    tx.apply();
    block.commit().expect("commit approved predecessor");

    let mut block = state.block(block_header(2));
    let mut tx = block.transaction();
    bootstrap_sorafs(&mut tx);
    RetirePinManifest {
        digest: parent,
        retired_epoch: 20,
        reason: None,
    }
    .execute(&alice(), &mut tx)
    .expect("retire predecessor");
    tx.apply();
    block.commit().expect("commit retirement");

    let mut block = state.block(block_header(3));
    let mut tx = block.transaction();
    bootstrap_sorafs(&mut tx);
    let err = register_manifest(&mut tx, 0xE6, 30, Some(parent))
        .expect_err("successor must reject retired predecessor");

    let message = smart_contract_error_message(err);
    assert!(
        message.contains("was retired"),
        "expected retired successor guard message, got {message}"
    );
}

#[test]
fn register_manifest_with_successor_persists_pointer() {
    let state = make_state();
    let council_keys = council_keypair();
    let parent = manifest_digest_for_seed(0xE7);

    let mut block = state.block(block_header(1));
    let mut tx = block.transaction();
    bootstrap_sorafs(&mut tx);
    register_and_approve(&mut tx, parent, chunk_digest_for_seed(0xE7), &council_keys);
    tx.apply();
    block.commit().expect("commit approved predecessor");

    let mut block = state.block(block_header(2));
    let mut tx = block.transaction();
    bootstrap_sorafs(&mut tx);

    let child = manifest_digest_for_seed(0xE8);
    register_manifest(&mut tx, 0xE8, 40, Some(parent)).expect("register successor manifest");

    let stored = tx
        .world()
        .pin_manifests()
        .get(&child)
        .cloned()
        .expect("successor stored");
    assert_eq!(stored.successor_of.as_ref(), Some(&parent));
}

#[test]
fn bind_alias_rejects_expiry_before_bound_epoch() {
    let state = make_state();
    let council_keys = council_keypair();
    let (digest, chunk_digest) = manifest_ids_for_seed(0xD1);

    let mut block = state.block(block_header(1));
    let mut tx = block.transaction();
    bootstrap_sorafs(&mut tx);

    register_and_approve(&mut tx, digest, chunk_digest, &council_keys);

    let err = bind_manifest_alias(&mut tx, digest, 20, 18, &council_keys)
        .expect_err("alias expiry earlier than bound epoch must be rejected");

    let message = smart_contract_error_message(err);
    assert!(
        message.contains("expiry epoch must be greater than or equal to bound epoch"),
        "expected expiry guard message, got {message}"
    );
}

#[test]
fn bind_alias_rejects_bound_epoch_before_approval() {
    let state = make_state();
    let council_keys = council_keypair();
    let (digest, chunk_digest) = manifest_ids_for_seed(0xD2);

    let mut block = state.block(block_header(1));
    let mut tx = block.transaction();
    bootstrap_sorafs(&mut tx);

    register_and_approve(&mut tx, digest, chunk_digest, &council_keys);

    let err = bind_manifest_alias(&mut tx, digest, 4, 20, &council_keys)
        .expect_err("alias bound epoch before approval must be rejected");

    let message = smart_contract_error_message(err);
    assert!(
        message.contains("bound_epoch 4 precedes manifest approval epoch 5"),
        "expected approval-bound guard message, got {message}"
    );
}

#[test]
fn bind_alias_rejects_expiry_after_retention_epoch() {
    let state = make_state();
    let council_keys = council_keypair();
    let (digest, chunk_digest) = manifest_ids_for_seed(0xD3);

    let mut block = state.block(block_header(1));
    let mut tx = block.transaction();
    bootstrap_sorafs(&mut tx);

    register_and_approve(&mut tx, digest, chunk_digest, &council_keys);

    let err = bind_manifest_alias(
        &mut tx,
        digest,
        12,
        default_policy().retention_epoch + 5,
        &council_keys,
    )
    .expect_err("alias expiry beyond retention must be rejected");

    let message = smart_contract_error_message(err);
    assert!(
        message.contains("expiry epoch"),
        "expected retention guard message, got {message}"
    );
}

fn smart_contract_error_message(err: InstructionExecutionError) -> String {
    match err {
        InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
            message,
        )) => message,
        other => panic!("expected invalid parameter error, received {other:?}"),
    }
}

fn pin_fee_balance(
    tx: &iroha_core::state::StateTransaction<'_, '_>,
    account: &AccountId,
) -> Quantity {
    let asset_id = AssetId::new(tx.gov.sorafs_pin_fee_asset_id.clone(), account.clone());
    tx.world()
        .assets()
        .get(&asset_id)
        .map_or_else(Quantity::zero, |value| value.clone().into_inner())
}

fn assert_governed_policy_rejection(state: State, policy: PinPolicy, expected_message: &str) {
    let mut block = state.block(block_header(1));
    let mut tx = block.transaction();
    bootstrap_sorafs(&mut tx);
    let alice_balance_before = pin_fee_balance(&tx, &alice());
    let treasury_account = tx.gov.sorafs_pin_fee_treasury_account.clone();
    let treasury_balance_before = pin_fee_balance(&tx, &treasury_account);

    let mut manifest = manifest_fixture(0xAA);
    manifest.pin_policy = sorafs_manifest::PinPolicy {
        min_replicas: policy.min_replicas,
        storage_class: match policy.storage_class {
            StorageClass::Hot => sorafs_manifest::StorageClass::Hot,
            StorageClass::Warm => sorafs_manifest::StorageClass::Warm,
            StorageClass::Cold => sorafs_manifest::StorageClass::Cold,
        },
        retention_epoch: policy.retention_epoch,
    };
    let submitted_digest =
        ManifestDigest::from_manifest(&manifest).expect("digest governed policy fixture");
    let err = RegisterPinManifest {
        manifest_payload: manifest.encode().expect("encode governed policy fixture"),
        submitted_epoch: 5,
        alias: None,
        successor_of: None,
    }
    .execute(&alice(), &mut tx)
    .expect_err("governance policy must reject manifest registration");

    let message = smart_contract_error_message(err);
    assert!(
        message.contains(expected_message),
        "expected `{expected_message}` in policy rejection, got {message}"
    );
    assert!(
        tx.world().pin_manifests().get(&submitted_digest).is_none(),
        "rejected manifest policy must not store registry state"
    );
    assert_eq!(
        pin_fee_balance(&tx, &alice()),
        alice_balance_before,
        "rejected manifest policy must not charge the submitter"
    );
    assert_eq!(
        pin_fee_balance(&tx, &treasury_account),
        treasury_balance_before,
        "rejected manifest policy must not credit the treasury"
    );
}

fn manifest_payload_for_seed(seed: u8) -> Vec<u8> {
    manifest_fixture(seed)
        .encode()
        .expect("encode fixture manifest")
}

fn register_manifest(
    tx: &mut iroha_core::state::StateTransaction<'_, '_>,
    seed: u8,
    submitted_epoch: u64,
    successor_of: Option<ManifestDigest>,
) -> Result<(), InstructionExecutionError> {
    RegisterPinManifest {
        manifest_payload: manifest_payload_for_seed(seed),
        submitted_epoch,
        alias: None,
        successor_of,
    }
    .execute(&alice(), tx)
}

fn manifest_ids_for_seed(seed: u8) -> (ManifestDigest, [u8; 32]) {
    (manifest_digest_for_seed(seed), chunk_digest_for_seed(seed))
}

fn register_and_approve(
    tx: &mut iroha_core::state::StateTransaction<'_, '_>,
    digest: ManifestDigest,
    chunk_digest: [u8; 32],
    council_keys: &KeyPair,
) {
    let seed = fixture_seed_for_digest(digest);
    let manifest = manifest_fixture_with_chunk_digest(seed, chunk_digest);
    assert_eq!(
        ManifestDigest::from_manifest(&manifest).expect("digest registration fixture"),
        digest,
        "registration helper chunk digest must match the fixture digest"
    );
    RegisterPinManifest {
        manifest_payload: manifest.encode().expect("encode registration fixture"),
        submitted_epoch: 5,
        alias: None,
        successor_of: None,
    }
    .execute(&alice(), tx)
    .expect("register manifest");

    let stored = tx
        .world()
        .pin_manifests()
        .get(&digest)
        .expect("manifest stored")
        .clone();
    tx.gov.sorafs_pin_policy.require_council_signatures = true;
    tx.gov.sorafs_pin_policy.approval_quorum = 1;
    tx.gov.sorafs_pin_policy.approval_signers =
        vec![iroha_config::parameters::actual::SorafsPinApprovalSigner {
            signer_id: "council-a".to_owned(),
            public_key: council_keys.public_key().clone(),
            valid_from_block_height: 0,
            revoked_at_block_height: None,
        }];
    let envelope = build_envelope(&stored, council_keys);

    ApprovePinManifest {
        digest,
        approved_epoch: 5,
        council_envelope: Some(envelope),
        council_envelope_digest: None,
    }
    .execute(&alice(), tx)
    .expect("approve manifest");
}

fn issue_replication_order(
    tx: &mut iroha_core::state::StateTransaction<'_, '_>,
    order_id: ReplicationOrderId,
    order: ReplicationOrderV1,
    issued_epoch: u64,
    deadline_epoch: u64,
) -> Result<(), InstructionExecutionError> {
    let order_payload = norito::to_bytes(&order).expect("encode replication order");
    IssueReplicationOrder {
        order_id,
        order_payload,
        issued_epoch,
        deadline_epoch,
    }
    .execute(&alice(), tx)
}

fn alias_binding_for(
    digest: ManifestDigest,
    namespace: &str,
    name: &str,
    bound_at: u64,
    expiry_epoch: u64,
    council_keys: &KeyPair,
) -> ManifestAliasBinding {
    let binding_payload = AliasBindingV1 {
        alias: format!("{namespace}/{name}"),
        manifest_cid: root_cid_for_manifest(digest).as_bytes().to_vec(),
        bound_at,
        expiry_epoch,
    };

    let merkle_path: Vec<[u8; 32]> = Vec::new();
    let registry_root =
        alias_merkle_root(&binding_payload, &merkle_path).expect("compute alias proof merkle root");

    let generated_at_unix = 1_700_000_000;
    let expires_at_unix = generated_at_unix + 86_400;

    let mut bundle = AliasProofBundleV1 {
        binding: binding_payload,
        registry_root,
        registry_height: bound_at,
        generated_at_unix,
        expires_at_unix,
        merkle_path,
        council_signatures: Vec::new(),
    };

    let digest = alias_proof_signature_digest(&bundle);
    let signature = checked_signature(
        council_keys.private_key(),
        digest.as_ref(),
        "alias proof council signature",
    );
    let public_bytes = checked_ed25519_public_key_bytes(council_keys, "alias council public key");
    let signer: [u8; 32] = public_bytes
        .try_into()
        .expect("ed25519 public key must contain 32 bytes");

    bundle.council_signatures.push(CouncilSignature {
        signer,
        signature: signature.payload().to_vec(),
    });

    let proof = to_bytes(&bundle).expect("encode alias proof bundle");
    ManifestAliasBinding {
        name: name.to_owned(),
        namespace: namespace.to_owned(),
        proof,
    }
}

fn bind_manifest_alias(
    tx: &mut iroha_core::state::StateTransaction<'_, '_>,
    digest: ManifestDigest,
    bound_epoch: u64,
    expiry_epoch: u64,
    council_keys: &KeyPair,
) -> Result<ManifestAliasBinding, InstructionExecutionError> {
    let binding = alias_binding_for(
        digest,
        "sora",
        "docs",
        bound_epoch,
        expiry_epoch,
        council_keys,
    );
    BindManifestAlias {
        digest,
        binding: binding.clone(),
        bound_epoch,
        expiry_epoch,
    }
    .execute(&alice(), tx)?;
    Ok(binding)
}

fn checked_signature(private_key: &PrivateKey, payload: &[u8], context: &str) -> Signature {
    Signature::try_new(private_key, payload)
        .unwrap_or_else(|err| panic!("{context} should sign successfully: {err}"))
}

fn build_envelope(record: &PinManifestRecord, keypair: &KeyPair) -> Vec<u8> {
    let mut sig_entry = json::Map::new();
    let signature = checked_signature(
        keypair.private_key(),
        record.digest.as_bytes(),
        "pin manifest envelope signature",
    );
    let public_bytes_hex = hex::encode(checked_ed25519_public_key_bytes(
        keypair,
        "pin fixture signer public key",
    ));
    sig_entry.insert("algorithm".into(), Value::from("ed25519"));
    sig_entry.insert("signer".into(), Value::from(public_bytes_hex));
    sig_entry.insert(
        "signature".into(),
        Value::from(hex::encode(signature.payload())),
    );
    sig_entry.insert(
        "signer_multihash".into(),
        Value::from(keypair.public_key().to_string()),
    );

    let mut envelope = json::Map::new();
    envelope.insert(
        "chunk_digest_sha3_256".into(),
        Value::from(hex::encode(record.chunk_digest_sha3_256)),
    );
    envelope.insert(
        "manifest_blake3".into(),
        Value::from(hex::encode(record.digest.as_bytes())),
    );
    envelope.insert("profile".into(), Value::from(record.chunker.to_handle()));
    envelope.insert(
        "signatures".into(),
        Value::Array(vec![Value::Object(sig_entry)]),
    );

    let mut serialized = json::to_vec_pretty(&Value::Object(envelope)).expect("serialize envelope");
    serialized.push(b'\n');
    serialized
}

fn load_fixture() -> Value {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let path = manifest_dir.join(FIXTURE_PATH);
    let json_str = fs::read_to_string(path).expect("fixture readable");
    norito::json::from_str(&json_str).expect("fixture parses as JSON")
}
