//! Canonical row migration and refusal checks for signed evidence.

use super::*;
use crate::private_settlement::{global_state, protocol};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    account::AccountId,
    isi::installed_settlement::{
        PrivateSettlementLegReceiptV1, PrivateSettlementPhaseCertificateV1,
    },
    nexus::{PrivateSettlementPhaseBodyV1, PrivateSettlementQuorumSignatureV1},
    privacy::PRIVACY_IVM_PRIVATE_ENCRYPTED_OUTPUT_BYTES_V1,
    soracloud,
};
use iroha_model_base::peer::PeerId;

fn leaf(value: &impl Encode) -> Vec<u8> {
    encode_bare_with_layout(value, WireLayout::Compact).unwrap()
}

fn deployment() -> cloud::SoraServiceDeploymentStateV1 {
    cloud::SoraServiceDeploymentStateV1 {
        schema_version: soracloud::SORA_SERVICE_DEPLOYMENT_STATE_VERSION_V1,
        service_name: "portal".parse().unwrap(),
        current_service_version: "2026.4".into(),
        current_service_manifest_hash: Hash::new(b"service"),
        current_container_manifest_hash: Hash::new(b"container"),
        revision_count: 2,
        process_generation: 2,
        process_started_sequence: 7,
        config_generation: 0,
        secret_generation: 0,
        service_configs: Default::default(),
        service_secrets: Default::default(),
        fhe_policy_records: Default::default(),
        active_rollout: None,
        last_rollout: None,
        service_lease: None,
        lease_volume_states: Vec::new(),
    }
}

#[test]
fn suspended_lease_requires_resolution_in_both_inspection_and_copy() {
    let mut row = deployment();
    let economics = soracloud::SoraHttpServiceEconomicsV1::default();
    row.service_lease = Some(cloud::SoraServiceLeaseStateV1 {
        schema_version: soracloud::SORA_SERVICE_LEASE_STATE_VERSION_V1,
        economic_clock: soracloud::SoraServiceLeaseClockV1::CanonicalBlockHeight,
        status: cloud::SoraServiceLeaseStatusV1::Suspended,
        quota_class: economics.quota_class,
        replica_count: std::num::NonZeroU16::new(2).unwrap(),
        deployment_deposit: economics.deployment_deposit,
        prepaid_runtime_balance: economics.prepaid_runtime_balance,
        runtime_price_per_block: economics.runtime_price_per_block,
        storage_price_per_gib_block: economics.storage_price_per_gib_block,
        egress_price_per_mib: economics.egress_price_per_mib,
        lease_started_height: 10,
        lease_expires_height: 15,
        reporting_epoch: 2,
        settled_egress_bytes: 42,
        egress_reporter_checkpoints: vec![],
        accounted_egress_bytes: 42,
        last_status_reason: Some("policy hold".into()),
    });
    let key = leaf(&row.service_name);
    let value = leaf(&row);
    assert!(matches!(
        check(DEPLOYMENTS, &key, &value),
        Err(Attempt::Rejected(MigrationError::DrainRequired))
    ));
    assert_eq!(
        migrate(DEPLOYMENTS, &key, &value),
        Err(MigrationError::DrainRequired)
    );
}

#[test]
fn migrated_deployment_keeps_the_exact_key_and_state_and_refuses_noncanonical_inputs() {
    let row = deployment();
    let key = leaf(&row.service_name);
    let value = leaf(&row);
    let migrated = migrate(DEPLOYMENTS, &key, &value).unwrap();
    check(DEPLOYMENTS, &key, &value).unwrap();
    let limits = norito::DecodeLimits::new(usize::MAX, 0, usize::MAX, usize::MAX, usize::MAX);
    assert!(matches!(
        norito::with_decode_limits_scope(limits, || check(DEPLOYMENTS, &key, &value)),
        Err(Attempt::Deferred(reason)) if reason.decode_refusal().is_some()
    ));
    assert_eq!(
        norito::with_decode_limits_scope(limits, || migrate(DEPLOYMENTS, &key, &value)),
        Err(MigrationError::Deferred(
            norito::core::DecodeAttemptErrorKind::EnclosingLimit
        ))
    );
    check(DEPLOYMENTS, &key, &value).unwrap();
    let expected = row.clone().migrate(&row.service_name).unwrap();
    assert_eq!(migrated, leaf(&expected));
    let framed_key = norito::encode_canonical(&row.service_name).unwrap();
    let framed_value = norito::encode_canonical(&row).unwrap();
    let fixed_value = encode_bare_with_layout(&row, WireLayout::Fixed).unwrap();
    let dense_value = encode_bare_with_layout(&row, WireLayout::Dense).unwrap();
    let mut trailing = value.clone();
    trailing.push(0);
    let other = leaf(&"other".parse::<Name>().unwrap());
    for (key, value) in [
        (&other[..], &value[..]),
        (&framed_key[..], &value[..]),
        (&key[..], &framed_value[..]),
        (&key[..], &fixed_value[..]),
        (&key[..], &dense_value[..]),
        (&key[1..], &value[..]),
        (&key[..], &trailing[..]),
        (&key[..], &value[..value.len() - 1]),
    ] {
        assert!(matches!(
            migrate(DEPLOYMENTS, key, value),
            Err(MigrationError::InvalidSource)
        ));
        assert!(matches!(
            check(DEPLOYMENTS, key, value),
            Err(Attempt::Rejected(MigrationError::InvalidSource))
        ));
    }
    assert!(matches!(
        migrate("world.unknown", &key, &value),
        Err(MigrationError::UnknownTable)
    ));
}

#[test]
fn replica_slot_must_be_canonical_and_a_live_report_requires_drain() {
    let public = KeyPair::from_seed(vec![0x42; 32], Algorithm::Ed25519)
        .public_key()
        .clone();
    let row = cloud::SoraInrouReplicaRuntimeStateV1 {
        schema_version: soracloud::SORA_INROU_REPLICA_RUNTIME_STATE_VERSION_V1,
        service_name: "portal".parse().unwrap(),
        service_version: "2026.4".into(),
        replica_slot: 1,
        placement_incarnation: Hash::new(b"placement"),
        validator_account_id: AccountId::new(public.clone()),
        peer_id: PeerId::from(public).to_string(),
        selected_guest_isa: soracloud::SoraInrouGuestIsaV1::X8664,
        health_status: soracloud::SoraServiceHealthStatusV1::Healthy,
        load_factor_bps: 375,
        materialized_bundle_hash: Hash::new(b"bundle"),
        reporting_epoch: 1,
        accounted_egress_bytes: 4_096,
        updated_at_ms: 130_000,
        last_error: None,
    };
    let key = |slot: &str| {
        leaf(&(
            row.service_name.to_string(),
            row.service_version.clone(),
            slot.to_owned(),
        ))
    };
    let value = leaf(&row);
    assert!(matches!(
        migrate(REPLICAS, &key("01"), &value),
        Err(MigrationError::InvalidSource)
    ));
    assert!(matches!(
        migrate(REPLICAS, &key("1"), &value),
        Err(MigrationError::DrainRequired)
    ));
    assert!(matches!(
        check(REPLICAS, &key("01"), &value),
        Err(Attempt::Rejected(MigrationError::InvalidSource))
    ));
    assert!(matches!(
        check(REPLICAS, &key("1"), &value),
        Err(Attempt::Rejected(MigrationError::DrainRequired))
    ));
    assert!(matches!(
        cloud_error(cloud::MigrationError::SuspendedLease),
        MigrationError::DrainRequired
    ));
}

// Use the public test committee to sign the installed IPNE deltas directly.
// No production migration ever modifies a ciphertext or signs a new phase.
fn installed_receipt() -> PrivateSettlementReceiptV1 {
    let (_, mut fixture, credentials) = global_state::tests::fixture();
    for (intent, leg) in fixture.manifest.legs.iter_mut().zip(&mut fixture.legs) {
        for output in &mut leg.delta.encrypted_outputs {
            output.ciphertext = vec![1; PRIVACY_IVM_PRIVATE_ENCRYPTED_OUTPUT_BYTES_V1];
            output.ciphertext[..4].copy_from_slice(b"IPNE");
        }
        intent.delta_digest = leg.delta.digest().unwrap();
        leg.prepare.body.delta_digest = intent.delta_digest;
    }
    let manifest_digest = fixture.manifest.manifest_digest().unwrap();
    for leg in &mut fixture.legs {
        leg.prepare.body.manifest_digest = manifest_digest;
    }
    let prepared_bundle_digest = protocol::private_settlement_prepared_bundle_digest_v1(
        &fixture.manifest,
        &fixture.authority_catalog,
        &fixture
            .legs
            .iter()
            .map(|leg| leg.delta.clone())
            .collect::<Vec<_>>(),
        &fixture
            .legs
            .iter()
            .map(|leg| leg.prepare.clone())
            .collect::<Vec<_>>(),
    )
    .unwrap();
    let legs = fixture
        .legs
        .into_iter()
        .enumerate()
        .map(|(index, leg)| {
            let authority = fixture
                .authority_catalog
                .authority_for_leg(&fixture.manifest, index)
                .unwrap();
            let keys = [0, 1, 2].map(|i| {
                credentials
                    .validator_keys
                    .iter()
                    .find(|key| key.public_key() == authority.validators[i].public_key())
                    .unwrap()
            });
            let sign = |body: PrivateSettlementPhaseBodyV1| {
                let PrivateSettlementQuorumSignatureV1::BlsNormal(aggregate) =
                    PrivateSettlementQuorumSignatureV1::sign_by_members(
                        keys,
                        &body.signature_preimage().unwrap(),
                    )
                    .unwrap()
                else {
                    panic!("BLS test committee")
                };
                PrivateSettlementPhaseCertificateV1 {
                    body,
                    authority_catalog_index: body.leg_ordinal,
                    signers_bitmap: 0b0111,
                    aggregate_signature: aggregate.as_bytes().to_vec(),
                }
            };
            PrivateSettlementLegReceiptV1 {
                delta: leg.delta,
                prepare: sign(leg.prepare.body),
                commit: sign(PrivateSettlementPhaseBodyV1 {
                    phase: leg.commit.body.phase,
                    prepared_bundle_digest,
                    ..leg.prepare.body
                }),
            }
        })
        .collect();
    PrivateSettlementReceiptV1 {
        version: fixture.version,
        manifest: fixture.manifest,
        authority_catalog: fixture.authority_catalog,
        legs,
        finalized_height: fixture.finalized_height,
    }
}

#[test]
fn signed_receipt_survives_verbatim_but_both_types_of_lock_require_drain() {
    let receipt = installed_receipt();
    let id = receipt.manifest.bundle_id;
    let original = leaf(&receipt);
    let original_frame = norito::encode_canonical(&receipt).unwrap();
    let key = leaf(&id);
    let oversized = vec![0; iroha_data_model::nexus::PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1 + 1];
    for invalid in [&original_frame, &oversized] {
        assert_eq!(
            migrate(RECEIPTS, &key, invalid),
            Err(MigrationError::InvalidSource)
        );
        assert!(matches!(
            check(RECEIPTS, &key, invalid),
            Err(Attempt::Rejected(MigrationError::InvalidSource))
        ));
    }
    check(RECEIPTS, &key, &original).unwrap();
    let migrated = migrate(RECEIPTS, &key, &original).unwrap();
    let PrivateSettlementReceiptRecordV1::Installed(retained) =
        super::super::leaf(&migrated).unwrap()
    else {
        panic!("installed public evidence must retain its frame")
    };
    assert_eq!(retained.canonical_bytes(), original_frame);
    let restored = retained.receipt().unwrap();
    assert_eq!(leaf(&restored), original);
    assert_eq!(restored, receipt);
    let other = Hash::new(b"other bundle");
    assert!(matches!(
        migrate(RECEIPTS, &leaf(&other), &original),
        Err(MigrationError::InvalidSource)
    ));
    let mut bad = receipt.clone();
    bad.legs[0].commit.aggregate_signature[0] ^= 1;
    assert!(matches!(
        migrate(RECEIPTS, &leaf(&id), &leaf(&bad)),
        Err(MigrationError::InvalidSource)
    ));
    assert!(matches!(
        check(RECEIPTS, &leaf(&id), &leaf(&bad)),
        Err(Attempt::Rejected(MigrationError::InvalidSource))
    ));

    let prepared_bundle_digest = receipt.legs[0].commit.body.prepared_bundle_digest;
    let bundle_key = leaf(&PrivateSettlementStagedLockKeyV1::Bundle(id));
    let resource_key = leaf(&PrivateSettlementStagedLockKeyV1::Recipient(
        receipt.legs[0].delta.encrypted_outputs[0].recipient,
    ));
    let resource = leaf(&PrivateSettlementStagedLockRecordV1::Resource {
        bundle_id: id,
        prepared_bundle_digest,
        leg_ordinal: 0,
    });
    let bundle = leaf(&PrivateSettlementStagedLockRecordV1::Bundle {
        registered_at_height: receipt.manifest.authority_context_height,
        pinned_locks: vec![],
        barrier: PrivateSettlementPrepareBarrierV1 {
            version: receipt.version,
            manifest: receipt.manifest,
            authority_catalog: receipt.authority_catalog,
            deltas: receipt.legs.iter().map(|leg| leg.delta.clone()).collect(),
            prepare_certificates: receipt.legs.into_iter().map(|leg| leg.prepare).collect(),
            prepared_bundle_digest,
        },
    });
    for (key, value) in [(&bundle_key, &bundle), (&resource_key, &resource)] {
        assert!(matches!(
            migrate(LOCKS, key, value),
            Err(MigrationError::DrainRequired)
        ));
        assert!(matches!(
            check(LOCKS, key, value),
            Err(Attempt::Rejected(MigrationError::DrainRequired))
        ));
    }
    let other_key = leaf(&PrivateSettlementStagedLockKeyV1::Bundle(other));
    for (key, value) in [
        (&resource_key, &bundle),
        (&bundle_key, &resource),
        (&other_key, &bundle),
    ] {
        assert!(matches!(
            migrate(LOCKS, key, value),
            Err(MigrationError::InvalidSource)
        ));
        assert!(matches!(
            check(LOCKS, key, value),
            Err(Attempt::Rejected(MigrationError::InvalidSource))
        ));
    }
}

#[test]
fn barrier_deletions_require_exact_compact_keys_for_every_evidence_table() {
    use super::super::{MigrationRecordV1, MigrationStatusV1, NetworkId, barrier};

    let id = Hash::new(b"bundle");
    let root = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(id));
    let mut record = MigrationRecordV1::started(1);
    record.status = MigrationStatusV1::Complete(2);
    let service = "portal".parse::<Name>().unwrap();
    let slot = (service.to_string(), "2026.4".to_owned(), "1".to_owned());
    let lock = PrivateSettlementStagedLockKeyV1::Bundle(id);
    for (namespace, key, framed) in [
        (RECEIPTS, leaf(&id), norito::encode_canonical(&id).unwrap()),
        (LOCKS, leaf(&lock), norito::encode_canonical(&lock).unwrap()),
        (
            DEPLOYMENTS,
            leaf(&service),
            norito::encode_canonical(&service).unwrap(),
        ),
        (
            REPLICAS,
            leaf(&slot),
            norito::encode_canonical(&slot).unwrap(),
        ),
    ] {
        let deletion = barrier(&root, namespace, &record, &key, None)
            .unwrap()
            .unwrap();
        assert_eq!(deletion.key, key);
        assert_eq!(deletion.value, None);
        let mut trailing = key.clone();
        trailing.push(0);
        for invalid in [&framed[..], &trailing[..], &key[..key.len() - 1], &[]] {
            assert_eq!(
                barrier(&root, namespace, &record, invalid, None),
                Err(MigrationError::InvalidSource)
            );
        }
    }
}

#[test]
fn schema_pairs_cover_only_installed_evidence_tables() {
    for table in [RECEIPTS, LOCKS, DEPLOYMENTS, REPLICAS] {
        let (source, target) = schemas(table).unwrap();
        assert_ne!(source, target);
    }
    assert!(schemas("world.unknown").is_none());
}
