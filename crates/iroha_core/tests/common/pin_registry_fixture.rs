//! Shared deterministic fixtures for the pin-registry example and integration tests.

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STD};
use iroha_core::{
    kura::Kura,
    query::store::LiveQueryStore,
    smartcontracts::Execute,
    state::{State, World, WorldReadOnly},
};
use iroha_crypto::{Algorithm, Hash, KeyPair, PrivateKey};
use iroha_data_model::{
    isi::sorafs::{RegisterProviderOwner, SetProviderIngestCompletionAuthority},
    prelude::*,
    sorafs::{
        capacity::ProviderId,
        pin_registry::{
            ChunkerProfileHandle, ManifestAliasRecord, ManifestDigest, ManifestRootCid,
            PinManifestRecord, PinPolicy, PinStatus, ProviderIngestCompletionAuthorityV1,
            ProviderIngestCompletionSignerPolicyV1, ProviderIngestFinalizedAnchorV1,
            ReplicationOrderCompletionRecord, ReplicationOrderId, ReplicationOrderRecord,
            ReplicationOrderStatus, StorageClass,
        },
    },
};
use iroha_executor_data_model::permission::sorafs::{
    CanApproveSorafsPin, CanBindSorafsAlias, CanCompleteSorafsReplicationOrder,
    CanIssueSorafsReplicationOrder, CanRegisterSorafsPin, CanRegisterSorafsProviderOwner,
    CanRetireSorafsPin,
};
use mv::storage::StorageReadOnly;
use norito::{json, json::Value};
use sorafs_manifest::{
    DagCodecId, GovernanceProofs, ManifestBuilder, ManifestV1, REPLICATION_ORDER_VERSION_V1,
    ReplicationAssignmentV1, ReplicationOrderSlaV1, ReplicationOrderV1, chunker_registry,
};

pub(crate) fn make_state() -> State {
    let kura = Kura::blank_kura_for_testing();
    let live = LiveQueryStore::start_test();
    let default_domain = DomainId::try_new(
        iroha_data_model::account::address::default_domain_name().as_ref(),
        "universal",
    )
    .expect("default account domain label");
    let alice = alice();
    let bob = iroha_test_samples::BOB_ID.clone();
    let domain = Domain::new(default_domain.clone()).build(&alice);
    let alice_account = Account::new(alice.clone()).build(&alice);
    let bob_account = Account::new(bob.clone()).build(&bob);
    let world = World::with(
        [domain],
        [alice_account, bob_account],
        std::iter::empty::<AssetDefinition>(),
    );
    State::new_for_testing(world, kura, live)
}

fn completion_anchor_header() -> iroha_data_model::block::BlockHeader {
    iroha_data_model::block::BlockHeader::new(nonzero_ext::nonzero!(1_u64), None, None, None, 42, 0)
}

pub(crate) fn completion_anchor() -> ProviderIngestFinalizedAnchorV1 {
    ProviderIngestFinalizedAnchorV1 {
        height: 1,
        block_hash: *iroha_crypto::HashOf::new(&completion_anchor_header()).as_ref(),
    }
}

pub(crate) fn seed_completion_anchor(state: &State) {
    let mut committed_hashes = state.block_hashes.block();
    committed_hashes.push_for_tests(iroha_crypto::HashOf::new(&completion_anchor_header()));
    committed_hashes.commit_for_tests();
}

pub(crate) fn completion_authority(owner: &AccountId) -> ProviderIngestCompletionAuthorityV1 {
    ProviderIngestCompletionAuthorityV1::new(
        owner.clone(),
        ProviderIngestCompletionSignerPolicyV1 {
            policy_id: [0xA1; 32],
            revision: 1,
            predecessor_digest: None,
            policy_digest: [0xA2; 32],
        },
    )
}

fn seed_public_pin_fee_assets(tx: &mut iroha_core::state::StateTransaction<'_, '_>) {
    let fee_asset_id = tx.gov.sorafs_pin_fee_asset_id.clone();
    if let Some(domain_id) = fee_asset_id.try_domain().cloned()
        && tx.world().domains().get(&domain_id).is_none()
    {
        Register::domain(Domain::new(domain_id))
            .execute(&alice(), tx)
            .expect("register SoraFS fee asset domain");
    }
    let treasury = tx.gov.sorafs_pin_fee_treasury_account.clone();
    if tx.world().account(&treasury).is_err() {
        Register::account(NewAccount::new(treasury))
            .execute(&alice(), tx)
            .expect("register SoraFS fee treasury account");
    }
    if tx.world().asset_definitions().get(&fee_asset_id).is_none() {
        let definition = AssetDefinition::numeric(fee_asset_id.clone()).with_name(
            fee_asset_id
                .try_name()
                .map_or_else(|| "xor".to_owned(), ToString::to_string),
        );
        Register::asset_definition(definition)
            .execute(&alice(), tx)
            .expect("register SoraFS fee asset definition");
    }
    seed_pin_fee_balance(tx, &alice(), 10_000_000_000_000);
}

fn seed_pin_fee_balance(
    tx: &mut iroha_core::state::StateTransaction<'_, '_>,
    account: &AccountId,
    amount: u128,
) {
    let asset_id = AssetId::new(tx.gov.sorafs_pin_fee_asset_id.clone(), account.clone());
    Mint::asset_quantity(amount, asset_id)
        .execute(&alice(), tx)
        .expect("mint SoraFS public pin fee balance");
}

pub(crate) fn block_header(height: u64) -> iroha_data_model::block::BlockHeader {
    iroha_data_model::block::BlockHeader::new(
        std::num::NonZeroU64::new(height).expect("height must be non-zero"),
        None,
        None,
        None,
        0,
        0,
    )
}

pub(crate) fn default_digest() -> ManifestDigest {
    manifest_digest_for_seed(0xAA)
}

pub(crate) fn manifest_fixture_with_chunk_digest(
    seed: u8,
    chunk_digest_sha3_256: [u8; 32],
) -> ManifestV1 {
    let commitment = seed.max(1);
    ManifestBuilder::new()
        .root_cid(sorafs_manifest::canonical_manifest_root_cid(
            [commitment; 32],
        ))
        .dag_codec(DagCodecId(chunker_registry::MANIFEST_DAG_CODEC))
        .chunking_from_registry(chunker_registry::default_descriptor().id)
        .chunk_digest_sha3_256(chunk_digest_sha3_256)
        .por_root([commitment.wrapping_add(2).max(1); 32])
        .content_length(default_content_length())
        .car_digest([commitment.wrapping_add(1).max(1); 32])
        .car_size(default_content_length() + 4096)
        .pin_policy(sorafs_manifest::PinPolicy {
            min_replicas: default_policy().min_replicas,
            storage_class: sorafs_manifest::StorageClass::Hot,
            retention_epoch: default_policy().retention_epoch,
        })
        .governance(GovernanceProofs::default())
        .build()
        .expect("fixture manifest")
}

pub(crate) fn chunk_digest_for_seed(seed: u8) -> [u8; 32] {
    [seed.wrapping_add(0x23).max(1); 32]
}

pub(crate) fn manifest_fixture(seed: u8) -> ManifestV1 {
    manifest_fixture_with_chunk_digest(seed, chunk_digest_for_seed(seed))
}

pub(crate) fn manifest_digest_for_seed(seed: u8) -> ManifestDigest {
    ManifestDigest::from_manifest(&manifest_fixture(seed)).expect("digest fixture manifest")
}

pub(crate) fn fixture_seed_for_digest(digest: ManifestDigest) -> u8 {
    (1..=u8::MAX)
        .find(|seed| manifest_digest_for_seed(*seed) == digest)
        .expect("manifest digest must belong to a fixture seed")
}

pub(crate) fn root_cid_for_manifest(digest: ManifestDigest) -> ManifestRootCid {
    ManifestRootCid::try_from_slice(&manifest_fixture(fixture_seed_for_digest(digest)).root_cid)
        .expect("canonical root CID")
}

pub(crate) fn default_content_length() -> u64 {
    1_073_741_824
}

pub(crate) fn default_chunker() -> ChunkerProfileHandle {
    let descriptor = chunker_registry::default_descriptor();
    ChunkerProfileHandle {
        profile_id: descriptor.id.0,
        namespace: descriptor.namespace.to_owned(),
        name: descriptor.name.to_owned(),
        semver: descriptor.semver.to_owned(),
        multihash_code: descriptor.multihash_code,
    }
}

pub(crate) fn default_policy() -> PinPolicy {
    PinPolicy {
        min_replicas: 3,
        storage_class: StorageClass::Hot,
        retention_epoch: 42,
    }
}

pub(crate) fn bootstrap_sorafs(tx: &mut iroha_core::state::StateTransaction<'_, '_>) {
    if tx.tx_call_hash.is_none() {
        tx.tx_call_hash = Some(Hash::prehashed([0x91; Hash::LENGTH]));
    }

    let alice = alice();
    let default_domain = DomainId::try_new(
        iroha_data_model::account::address::default_domain_name().as_ref(),
        "universal",
    )
    .expect("default account domain label");
    if tx.world().domains().get(&default_domain).is_none() {
        Register::domain(Domain::new(default_domain.clone()))
            .execute(&alice, tx)
            .expect("register default domain");
    }
    if tx.world().account(&alice).is_err() {
        Register::account(NewAccount::new(alice.clone()))
            .execute(&alice, tx)
            .expect("register sorafs authority");
    }

    {
        let world = &mut tx.world;
        for permission in [
            Permission::from(CanRegisterSorafsPin),
            Permission::from(CanApproveSorafsPin),
            Permission::from(CanRetireSorafsPin),
            Permission::from(CanBindSorafsAlias),
            Permission::from(CanIssueSorafsReplicationOrder),
            Permission::from(CanCompleteSorafsReplicationOrder),
            Permission::from(CanRegisterSorafsProviderOwner),
        ] {
            world.add_account_permission(&alice, permission);
        }
    }
    seed_public_pin_fee_assets(tx);

    for provider_id in [
        ProviderId::new([0x51; 32]),
        ProviderId::new([0x52; 32]),
        ProviderId::new([0x53; 32]),
        ProviderId::new([0x61; 32]),
        ProviderId::new([0x62; 32]),
        ProviderId::new([0x63; 32]),
        ProviderId::new([0x71; 32]),
        ProviderId::new([0x72; 32]),
        ProviderId::new([0x73; 32]),
    ] {
        RegisterProviderOwner {
            provider_id,
            owner: alice.clone(),
        }
        .execute(&alice, tx)
        .expect("register provider owner");
        let expected_current = tx
            .world()
            .provider_ingest_completion_authorities()
            .get(&provider_id)
            .cloned();
        SetProviderIngestCompletionAuthority::new(
            provider_id,
            expected_current,
            completion_authority(&alice),
        )
        .execute(&alice, tx)
        .expect("register provider completion authority");
    }
}

pub(crate) fn replication_order(
    order_id: ReplicationOrderId,
    manifest: ManifestDigest,
    providers: &[ProviderId],
    target_replicas: u16,
) -> ReplicationOrderV1 {
    let assignments = providers
        .iter()
        .map(|provider| ReplicationAssignmentV1 {
            provider_id: *provider.as_bytes(),
            slice_gib: 512,
            lane: None,
        })
        .collect();
    ReplicationOrderV1 {
        version: REPLICATION_ORDER_VERSION_V1,
        order_id: *order_id.as_bytes(),
        manifest_cid: root_cid_for_manifest(manifest).as_bytes().to_vec(),
        manifest_digest: *manifest.as_bytes(),
        chunking_profile: format!(
            "{}.{}@{}",
            default_chunker().namespace,
            default_chunker().name,
            default_chunker().semver
        ),
        target_replicas,
        assignments,
        issued_at: 1_700_000_000,
        deadline_at: 1_700_086_400,
        sla: ReplicationOrderSlaV1 {
            ingest_deadline_secs: 86_400,
            min_availability_percent_milli: 99_500,
            min_por_success_percent_milli: 98_000,
        },
        metadata: Vec::new(),
    }
}

pub(crate) fn council_keypair() -> KeyPair {
    let secret_bytes = [0x11; 32];
    let private =
        PrivateKey::from_bytes(Algorithm::Ed25519, &secret_bytes).expect("private key bytes");
    KeyPair::from_private_key(private).expect("derive keypair")
}

pub(crate) fn checked_ed25519_public_key_bytes<'a>(
    keypair: &'a KeyPair,
    context: &str,
) -> &'a [u8] {
    let (algorithm, public_bytes) = keypair
        .public_key()
        .try_to_bytes()
        .unwrap_or_else(|err| panic!("{context} must be well-formed: {err}"));
    assert_eq!(algorithm, Algorithm::Ed25519, "{context} must be Ed25519");
    public_bytes
}

pub(crate) fn alice() -> AccountId {
    AccountId::new(
        "ed0120BDF918243253B1E731FA096194C8928DA37C4D3226F97EEBD18CF5523D758D6C"
            .parse()
            .expect("public key"),
    )
}

pub(crate) fn snapshot_json(
    manifest: &PinManifestRecord,
    alias: &ManifestAliasRecord,
    order: &ReplicationOrderRecord,
) -> Value {
    let manifest_obj = manifest_snapshot(manifest);
    let alias_obj = alias_snapshot(alias);
    let order_obj = order_snapshot(order);

    let mut root = json::Map::new();
    root.insert(
        "manifests".into(),
        Value::Array(vec![Value::Object(manifest_obj)]),
    );
    root.insert(
        "aliases".into(),
        Value::Array(vec![Value::Object(alias_obj)]),
    );
    root.insert(
        "replication_orders".into(),
        Value::Array(vec![Value::Object(order_obj)]),
    );
    Value::Object(root)
}

fn manifest_snapshot(manifest: &PinManifestRecord) -> json::Map {
    let mut manifest_obj = json::Map::new();
    manifest_obj.insert(
        "digest_hex".into(),
        Value::String(hex::encode(manifest.digest.as_bytes())),
    );
    manifest_obj.insert(
        "root_cid_hex".into(),
        Value::String(hex::encode(manifest.root_cid.as_bytes())),
    );
    let (status_label, status_epoch) = match manifest.status {
        PinStatus::Pending => ("pending", None),
        PinStatus::Approved(epoch) => ("approved", Some(epoch)),
        PinStatus::Retired(epoch) => ("retired", Some(epoch)),
    };
    manifest_obj.insert("status".into(), Value::String(status_label.into()));
    manifest_obj.insert(
        "status_epoch".into(),
        status_epoch.map_or(Value::Null, Value::from),
    );
    manifest_obj.insert(
        "chunk_digest_sha3_256_hex".into(),
        Value::String(hex::encode(manifest.chunk_digest_sha3_256)),
    );
    manifest_obj.insert(
        "chunker_handle".into(),
        Value::String(manifest.chunker.to_handle()),
    );
    let mut policy_obj = json::Map::new();
    policy_obj.insert(
        "min_replicas".into(),
        Value::from(manifest.policy.min_replicas),
    );
    policy_obj.insert(
        "storage_class".into(),
        Value::String(
            match manifest.policy.storage_class {
                StorageClass::Hot => "hot",
                StorageClass::Warm => "warm",
                StorageClass::Cold => "cold",
            }
            .into(),
        ),
    );
    policy_obj.insert(
        "retention_epoch".into(),
        Value::from(manifest.policy.retention_epoch),
    );
    manifest_obj.insert("policy".into(), Value::Object(policy_obj));
    manifest_obj.insert(
        "submitted_by".into(),
        Value::String(manifest.submitted_by.to_string()),
    );
    manifest_obj.insert(
        "submitted_epoch".into(),
        Value::from(manifest.submitted_epoch),
    );
    manifest_obj.insert(
        "alias_label".into(),
        manifest.alias.as_ref().map_or(Value::Null, |binding| {
            Value::String(format!("{}/{}", binding.namespace, binding.name))
        }),
    );
    manifest_obj.insert(
        "council_envelope_digest_hex".into(),
        manifest
            .council_envelope_digest
            .map_or(Value::Null, |digest| Value::String(hex::encode(digest))),
    );
    manifest_obj
}

fn alias_snapshot(alias: &ManifestAliasRecord) -> json::Map {
    let mut alias_obj = json::Map::new();
    alias_obj.insert(
        "alias_label".into(),
        Value::String(alias.alias_id().as_label()),
    );
    alias_obj.insert(
        "namespace".into(),
        Value::String(alias.binding.namespace.clone()),
    );
    alias_obj.insert("name".into(), Value::String(alias.binding.name.clone()));
    alias_obj.insert(
        "manifest_digest_hex".into(),
        Value::String(hex::encode(alias.manifest.as_bytes())),
    );
    alias_obj.insert("bound_by".into(), Value::String(alias.bound_by.to_string()));
    alias_obj.insert("bound_epoch".into(), Value::from(alias.bound_epoch));
    alias_obj.insert("expiry_epoch".into(), Value::from(alias.expiry_epoch));
    alias_obj.insert(
        "proof_b64".into(),
        Value::String(BASE64_STD.encode(&alias.binding.proof)),
    );
    alias_obj
}

fn order_completion_snapshot(completion: &ReplicationOrderCompletionRecord) -> Value {
    let mut map = json::Map::new();
    map.insert(
        "provider_id_hex".into(),
        Value::String(hex::encode(completion.provider_id.as_bytes())),
    );
    map.insert(
        "completed_by".into(),
        Value::String(completion.completed_by.to_string()),
    );
    map.insert(
        "completion_epoch".into(),
        Value::from(completion.completion_epoch),
    );
    map.insert(
        "assignment_revision".into(),
        Value::from(completion.assignment_revision),
    );
    map.insert(
        "expected_owner".into(),
        Value::String(completion.completion_authority.provider_owner.to_string()),
    );
    map.insert(
        "signer_policy_id_hex".into(),
        Value::String(hex::encode(
            completion.completion_authority.signer_policy.policy_id,
        )),
    );
    map.insert(
        "signer_policy_revision".into(),
        Value::from(completion.completion_authority.signer_policy.revision),
    );
    map.insert(
        "signer_policy_predecessor_digest_hex".into(),
        completion
            .completion_authority
            .signer_policy
            .predecessor_digest
            .map_or(Value::Null, |digest| Value::String(hex::encode(digest))),
    );
    map.insert(
        "signer_policy_digest_hex".into(),
        Value::String(hex::encode(
            completion.completion_authority.signer_policy.policy_digest,
        )),
    );
    map.insert(
        "finalized_height".into(),
        Value::from(completion.finalized_anchor.height),
    );
    map.insert(
        "finalized_block_hash_hex".into(),
        Value::String(hex::encode(completion.finalized_anchor.block_hash)),
    );
    Value::Object(map)
}

fn order_assignment_snapshot(assignment: &ReplicationAssignmentV1) -> Value {
    let mut map = json::Map::new();
    map.insert(
        "provider_id_hex".into(),
        Value::String(hex::encode(assignment.provider_id)),
    );
    map.insert("slice_gib".into(), Value::from(assignment.slice_gib));
    Value::Object(map)
}

fn order_snapshot(order: &ReplicationOrderRecord) -> json::Map {
    let order_payload: ReplicationOrderV1 =
        norito::decode_from_bytes(&order.canonical_order).expect("decode order payload");
    let mut order_obj = json::Map::new();
    order_obj.insert(
        "order_id_hex".into(),
        Value::String(hex::encode(order.order_id.as_bytes())),
    );
    order_obj.insert(
        "manifest_digest_hex".into(),
        Value::String(hex::encode(order.manifest_digest.as_bytes())),
    );
    order_obj.insert(
        "manifest_root_cid_hex".into(),
        Value::String(hex::encode(order.manifest_root_cid.as_bytes())),
    );
    order_obj.insert(
        "issued_by".into(),
        Value::String(order.issued_by.to_string()),
    );
    order_obj.insert("issued_epoch".into(), Value::from(order.issued_epoch));
    order_obj.insert("deadline_epoch".into(), Value::from(order.deadline_epoch));
    order_obj.insert(
        "assignment_revision".into(),
        Value::from(order.assignment_revision),
    );
    let (status_label, status_epoch) = match order.status {
        ReplicationOrderStatus::Pending => ("pending", None),
        ReplicationOrderStatus::Completed(epoch) => ("completed", Some(epoch)),
        ReplicationOrderStatus::Expired(epoch) => ("expired", Some(epoch)),
    };
    order_obj.insert("status".into(), Value::String(status_label.into()));
    order_obj.insert(
        "status_epoch".into(),
        status_epoch.map_or(Value::Null, Value::from),
    );
    order_obj.insert(
        "provider_completions".into(),
        Value::Array(
            order
                .provider_completions
                .iter()
                .map(order_completion_snapshot)
                .collect(),
        ),
    );
    order_obj.insert(
        "target_replicas".into(),
        Value::from(order_payload.target_replicas),
    );
    order_obj.insert(
        "assignments".into(),
        Value::Array(
            order_payload
                .assignments
                .iter()
                .map(order_assignment_snapshot)
                .collect(),
        ),
    );
    order_obj.insert(
        "canonical_order_b64".into(),
        Value::String(BASE64_STD.encode(&order.canonical_order)),
    );
    order_obj.insert(
        "sla_ingest_deadline_secs".into(),
        Value::from(order_payload.sla.ingest_deadline_secs),
    );
    order_obj.insert(
        "sla_min_availability_percent_milli".into(),
        Value::from(order_payload.sla.min_availability_percent_milli),
    );
    order_obj.insert(
        "sla_min_por_success_percent_milli".into(),
        Value::from(order_payload.sla.min_por_success_percent_milli),
    );
    order_obj
}
