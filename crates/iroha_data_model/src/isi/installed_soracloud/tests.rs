//! Acceptance and refusal cases for the installed SoraCloud definitions.

use iroha_crypto::{Algorithm, KeyPair, Signature};
use iroha_model_base::peer::PeerId;
use norito::{
    NoritoDeserialize, NoritoSchema, NoritoSerialize,
    core::DecodeFromSlice,
    json::{self, JsonDeserialize, JsonSerialize},
};

use super::*;
use crate::isi::{
    registry::payload_layout, soracloud as successor, test_support::assert_slice_roundtrip,
};

fn roundtrip<T>(value: &T)
where
    T: Eq
        + std::fmt::Debug
        + NoritoSerialize
        + for<'a> NoritoDeserialize<'a>
        + JsonSerialize
        + JsonDeserialize,
{
    let frame = norito::encode_canonical(value).unwrap();
    assert_eq!(&norito::decode_canonical::<T>(&frame).unwrap(), value);
    let document = json::to_json(value).unwrap();
    assert_eq!(&json::from_str::<T>(&document).unwrap(), value);
}

fn signer() -> KeyPair {
    KeyPair::try_from_seed(vec![0x42; 32], Algorithm::Ed25519).unwrap()
}

fn replica() -> SoraInrouReplicaRuntimeStateV1 {
    let key = signer().public_key().clone();
    SoraInrouReplicaRuntimeStateV1 {
        schema_version: current::SORA_INROU_REPLICA_RUNTIME_STATE_VERSION_V1,
        service_name: "portal".parse().unwrap(),
        service_version: "2026.4".into(),
        replica_slot: 1,
        placement_incarnation: Hash::new(b"placement"),
        validator_account_id: AccountId::new(key.clone()),
        peer_id: PeerId::from(key).to_string(),
        selected_guest_isa: SoraInrouGuestIsaV1::X8664,
        health_status: SoraServiceHealthStatusV1::Healthy,
        load_factor_bps: 375,
        materialized_bundle_hash: Hash::new(b"bundle"),
        reporting_epoch: 1,
        accounted_egress_bytes: 4_096,
        updated_at_ms: 130_000,
        last_error: None,
    }
}

#[test]
fn installed_payloads_match_pins_and_require_new_signed_instructions() {
    const PINS: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../specs/runtime_baseline_instruction_layouts.tsv"
    ));
    macro_rules! check {
        ($name:ident { $($fields:tt)* }) => {{
            let value = $name { $($fields)* };
            assert_eq!(<$name as NoritoSchema>::nominal_name(),
                concat!("iroha_data_model::isi::soracloud::", stringify!($name)));
            let row = format!("soracloud::{}\t{}", stringify!($name), payload_layout::<$name>());
            assert!(PINS.lines().any(|pin| pin == row), "{row}");
            roundtrip(&value);
            assert_slice_roundtrip(value.clone());
            assert_eq!(value.partial_cmp(&value), Some(Ordering::Equal));
            let mut bytes = value.encode();
            assert!($name::decode_from_slice(&bytes[..bytes.len() - 1]).is_err());
            bytes.push(0);
            assert!($name::decode_from_slice(&bytes).is_err());
            assert!(matches!(
                successor::$name::try_from(value),
                Err(MigrationError::FreshInstructionRequired(_))
            ));
        }};
    }
    let state = replica();
    let key = signer();
    let provenance = ManifestProvenance {
        signer: key.public_key().clone(),
        signature: Signature::try_new(key.private_key(), b"installed-codec-test").unwrap(),
    };
    check!(RollbackSoracloudService {
        service_name: state.service_name.clone(),
        target_version: "2026.3".into(),
        provenance: provenance.clone(),
    });
    check!(AdvanceSoracloudRollout {
        service_name: state.service_name.clone(),
        rollout_handle: "portal:rollout:2".into(),
        healthy: true,
        promote_to_percent: Some(50),
        governance_tx_hash: Hash::new(b"governance"),
        provenance: provenance.clone(),
    });
    check!(WithdrawSoracloudInrouHost {
        validator_account_id: state.validator_account_id.clone(),
        provenance,
    });
    check!(ClearSoracloudInrouReplicaRuntimeState {
        service_name: state.service_name.clone(),
        service_version: state.service_version.clone(),
        replica_slot: state.replica_slot,
        expected_placement_incarnation: state.placement_incarnation,
    });
    check!(SetSoracloudInrouReplicaRuntimeState { state });
}

fn deployment() -> SoraServiceDeploymentStateV1 {
    let economics = current::SoraHttpServiceEconomicsV1::default();
    let lease = SoraServiceLeaseStateV1 {
        schema_version: current::SORA_SERVICE_LEASE_STATE_VERSION_V1,
        economic_clock: SoraServiceLeaseClockV1::CanonicalBlockHeight,
        status: SoraServiceLeaseStatusV1::Active,
        quota_class: economics.quota_class,
        replica_count: NonZeroU16::new(2).unwrap(),
        deployment_deposit: economics.deployment_deposit,
        prepaid_runtime_balance: economics.prepaid_runtime_balance,
        runtime_price_per_block: economics.runtime_price_per_block,
        storage_price_per_gib_block: economics.storage_price_per_gib_block,
        egress_price_per_mib: economics.egress_price_per_mib,
        lease_started_height: 10,
        lease_expires_height: 15,
        reporting_epoch: 2,
        settled_egress_bytes: 42,
        egress_reporter_checkpoints: Vec::new(),
        accounted_egress_bytes: 42,
        last_status_reason: None,
    };
    SoraServiceDeploymentStateV1 {
        schema_version: current::SORA_SERVICE_DEPLOYMENT_STATE_VERSION_V1,
        service_name: "portal".parse().unwrap(),
        current_service_version: "2026.4".into(),
        current_service_manifest_hash: Hash::new(b"service"),
        current_container_manifest_hash: Hash::new(b"container"),
        revision_count: 2,
        process_generation: 2,
        process_started_sequence: 7,
        config_generation: 0,
        secret_generation: 0,
        service_configs: BTreeMap::new(),
        service_secrets: BTreeMap::new(),
        fhe_policy_records: BTreeMap::new(),
        active_rollout: None,
        last_rollout: None,
        service_lease: Some(lease),
        lease_volume_states: Vec::new(),
    }
}

#[test]
fn deployment_migration_preserves_representable_lease_and_material_bytes() {
    for status in [
        None,
        Some(SoraServiceLeaseStatusV1::Active),
        Some(SoraServiceLeaseStatusV1::Expired),
        Some(SoraServiceLeaseStatusV1::Exhausted),
    ] {
        let mut installed = deployment();
        if let Some(status) = status {
            let lease = installed.service_lease.as_mut().unwrap();
            lease.status = status;
            roundtrip(&status);
            roundtrip(lease);
        } else {
            installed.service_lease = None;
        }
        roundtrip(&installed);
        let key = installed.service_name.clone();
        let payload = installed.encode();
        let converted = installed.migrate(&key).unwrap();
        assert_eq!(converted.encode(), payload);
        roundtrip(&converted);
    }
}

#[test]
fn deployment_migration_does_not_activate_suspensions_or_repair_invalid_rows() {
    let mut installed = deployment();
    let key = installed.service_name.clone();
    assert_eq!(
        installed.clone().migrate(&"other".parse().unwrap()),
        Err(MigrationError::WrongKey)
    );
    let lease = installed.service_lease.as_mut().unwrap();
    lease.status = SoraServiceLeaseStatusV1::Suspended;
    lease.last_status_reason = Some("policy hold".into());
    roundtrip(&installed);
    assert_eq!(
        installed.clone().migrate(&key),
        Err(MigrationError::SuspendedLease)
    );
    let lease = installed.service_lease.as_mut().unwrap();
    lease.status = SoraServiceLeaseStatusV1::Expired;
    lease.accounted_egress_bytes += 1;
    assert!(matches!(
        installed.migrate(&key),
        Err(MigrationError::InvalidDeployment(_))
    ));
    let mut excessive = deployment();
    let lease = excessive.service_lease.as_mut().unwrap();
    lease.accounted_egress_bytes = u128::MAX;
    lease.settled_egress_bytes = u128::MAX;
    assert!(matches!(
        excessive.migrate(&key),
        Err(MigrationError::InvalidDeployment(_))
    ));
    let mut invalid = deployment();
    invalid.process_generation = 0;
    assert!(matches!(
        invalid.migrate(&key),
        Err(MigrationError::InvalidDeployment(_))
    ));
}

#[test]
fn replica_key_checks_slot_bounds_even_when_the_value_matches() {
    let mut installed = replica();
    let mut key = (
        installed.service_name.to_string(),
        installed.service_version.clone(),
        String::from("0"),
    );
    installed.replica_slot = 0;
    assert_eq!(
        SoraInrouReplicaRuntimeStateV1::validate_storage_key(&key),
        Err(MigrationError::WrongKey)
    );
    assert_eq!(
        installed.clone().migrate(&key),
        Err(MigrationError::WrongKey)
    );
    installed.replica_slot = u16::MAX;
    key.2 = installed.replica_slot.to_string();
    SoraInrouReplicaRuntimeStateV1::validate_storage_key(&key).unwrap();
    assert_eq!(
        installed.clone().migrate(&key),
        Err(MigrationError::LiveReplica)
    );
    installed.service_version = "invalid version".into();
    key.1 = installed.service_version.clone();
    assert_eq!(installed.migrate(&key), Err(MigrationError::WrongKey));
}

#[test]
fn replica_migration_requires_canonical_key_and_an_empty_source_table() {
    let installed = replica();
    roundtrip(&installed);
    let mut key = (
        String::from("portal"),
        String::from("2026.4"),
        String::from("01"),
    );
    assert_eq!(
        installed.clone().migrate(&key),
        Err(MigrationError::WrongKey)
    );
    key.2 = "1".into();
    assert_eq!(
        installed.clone().migrate(&key),
        Err(MigrationError::LiveReplica)
    );
    key.1 = "2026.5".into();
    assert_eq!(
        installed.clone().migrate(&key),
        Err(MigrationError::WrongKey)
    );
    key.1 = installed.service_version.clone();
    key.0 = "other".into();
    assert_eq!(installed.migrate(&key), Err(MigrationError::WrongKey));
}
