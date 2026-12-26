//! Bounded migration, cursor and mirror semantics.
use super::*;
use iroha_data_model::bridge::SccpNetworkV1 as Network;

const COUNTS: &str = "world.sccp_pending_counts";

fn network(seed: u8) -> NetworkId {
    NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
        iroha_crypto::Hash::new([seed; 32]),
    ))
}

fn compact<T: codec::Encode>(value: &T) -> Result<Vec<u8>, norito::Error> {
    codec::encode_bare_with_layout(value, WireLayout::Compact)
}

fn key(revision: u32) -> Vec<u8> {
    compact(&(Network::TonTestnet, revision)).unwrap()
}

#[test]
fn copy_uses_typed_order_and_a_bounded_lookahead() {
    let keys = [key(255), key(256), key(257), key(258)];
    let value = compact(&(8_u64, 3_u64)).unwrap();
    let rows = keys.each_ref().map(|key| Row { key, value: &value });
    let mut record = MigrationRecordV1::started(1);
    let first = stage(&network(1), COUNTS, &record, &rows[..3]).unwrap();
    assert_eq!(first.effects.len(), 2);
    assert_eq!(first.cursor, keys[1]);
    assert_eq!(first.effects[0].value.as_ref(), Some(&value));
    assert_eq!(
        first.effects[0].namespace,
        "world.sccp_pending_counts_governed_v1"
    );
    assert!(!first.exhausted);
    assert_eq!(
        stage(&network(1), COUNTS, &record, &rows),
        Err(MigrationError::StageLimit)
    );
    assert_eq!(
        stage(&network(1), COUNTS, &record, &[rows[0], rows[0]]),
        Err(MigrationError::InvalidOrder)
    );
    assert_eq!(
        stage(&network(1), COUNTS, &record, &[rows[1], rows[0]]),
        Err(MigrationError::InvalidOrder)
    );
    record.cursor = first.cursor;
    assert_eq!(
        stage(&network(1), COUNTS, &record, &rows[1..]),
        Err(MigrationError::InvalidOrder)
    );
    let second = stage(&network(1), COUNTS, &record, &rows[2..]).unwrap();
    assert_eq!(second.cursor, keys[3]);
    assert!(second.exhausted);
    record.status = MigrationStatusV1::Complete(3);
    assert_eq!(
        stage(&network(1), COUNTS, &record, &rows[..1]),
        Err(MigrationError::WrongPhase)
    );
    record.status = MigrationStatusV1::CutOver(4);
    let drained = stage(&network(1), COUNTS, &record, &rows[..3]).unwrap();
    assert_eq!(drained.effects.len(), 2);
    assert!(
        drained
            .effects
            .iter()
            .all(|m| m.namespace == COUNTS && m.value.is_none())
    );
    assert!(!drained.exhausted);
    assert!(stage(&network(1), COUNTS, &record, &[]).unwrap().exhausted);
}

#[test]
fn no_prefix_is_returned_on_invalid_source_or_extension() {
    let good = key(1);
    let value = compact(&(0_u64, 1_u64)).unwrap();
    let record = MigrationRecordV1::started(1);
    let bad = compact(&(Network::TonTestnetKusd, 2_u32)).unwrap();
    let first = Row {
        key: &good,
        value: &value,
    };
    for second in [
        Row {
            key: &bad,
            value: &value,
        },
        Row {
            key: &key(2),
            value: &value[..value.len() - 1],
        },
    ] {
        assert_eq!(
            stage(&network(1), COUNTS, &record, &[first, second]),
            Err(MigrationError::InvalidSource)
        );
    }
    assert_eq!(
        stage(&network(1), "world.consensus_schedule", &record, &[]),
        Err(MigrationError::UnknownTable)
    );
    assert_eq!(
        barrier(&network(1), COUNTS, &record, &bad, None),
        Err(MigrationError::InvalidSource)
    );
}

#[test]
fn mirror_keeps_writes_and_deletions_through_faults_and_completion() {
    let mut record = MigrationRecordV1::started(1);
    let value = compact(&(9_u64, 12_u64)).unwrap();
    assert_eq!(
        barrier(&network(1), COUNTS, &record, &key(1), Some(&value)).unwrap(),
        None
    );
    record.cursor = key(2);
    for status in [MigrationStatusV1::Running, MigrationStatusV1::Faulted(2)] {
        record.status = status;
        assert_eq!(
            barrier(&network(1), COUNTS, &record, &key(1), Some(&value))
                .unwrap()
                .unwrap()
                .value
                .as_ref(),
            Some(&value)
        );
        assert!(
            barrier(&network(1), COUNTS, &record, &key(2), None)
                .unwrap()
                .unwrap()
                .value
                .is_none()
        );
        assert!(
            barrier(&network(1), COUNTS, &record, &key(3), None)
                .unwrap()
                .is_none()
        );
    }
    record.status = MigrationStatusV1::Complete(3);
    assert!(
        barrier(&network(1), COUNTS, &record, &key(3), Some(&value))
            .unwrap()
            .is_some()
    );
    record.status = MigrationStatusV1::CutOver(4);
    assert_eq!(
        barrier(&network(1), COUNTS, &record, &key(1), None),
        Err(MigrationError::WrongPhase)
    );
}

#[test]
fn completed_mirrors_and_drains_validate_the_retained_cursor() {
    let root = network(1);
    let mut record = MigrationRecordV1::started(1);
    let valid = key(1);
    let row = Row {
        key: &valid,
        value: &[],
    };
    // An empty table can complete without a cursor. Later insertions and
    // deletions must still mirror even though there is no copied prefix.
    record.status = MigrationStatusV1::Complete(2);
    assert!(
        barrier(&root, COUNTS, &record, &valid, None)
            .unwrap()
            .is_some()
    );
    for cursor in [
        valid[..valid.len() - 1].to_vec(),
        compact(&(Network::TonTestnetKusd, 1_u32)).unwrap(),
    ] {
        record.cursor = cursor;
        record.status = MigrationStatusV1::Complete(2);
        assert_eq!(
            barrier(&root, COUNTS, &record, &valid, None),
            Err(MigrationError::InvalidSource)
        );
        record.status = MigrationStatusV1::CutOver(3);
        for rows in [&[][..], &[row][..]] {
            assert_eq!(
                stage(&root, COUNTS, &record, rows),
                Err(MigrationError::InvalidSource)
            );
        }
    }
    // A valid drain starts at the first remaining key even if that key
    // precedes the last copied key. It preserves the cursor exactly.
    record.cursor = key(2);
    let drained = stage(&root, COUNTS, &record, &[row]).unwrap();
    assert_eq!(drained.cursor, record.cursor);
    assert_eq!(drained.effects.len(), 1);
    assert_eq!(drained.effects[0].key, valid);
    assert!(drained.effects[0].value.is_none());
}

#[test]
fn replica_tombstones_and_cursors_require_the_storage_owners_key() {
    const REPLICAS: &str = "world.soracloud_inrou_replica_runtime";
    let key = |service: &str, version: &str, slot: &str| {
        compact(&(service.to_owned(), version.to_owned(), slot.to_owned())).unwrap()
    };
    let root = network(1);
    let valid = key("portal", "2026.4", "10");
    let mut record = MigrationRecordV1::started(1);
    for malformed in [
        key("", "2026.4", "1"),
        key("portal", "", "1"),
        key("portal", "bad version", "1"),
        key("portal", "v\0", "1"),
        key("portal", "2026.4", ""),
        key("portal", "2026.4", "0"),
        key("portal", "2026.4", "+1"),
        key("portal", "2026.4", "01"),
        key("portal", "2026.4", "65536"),
    ] {
        record.cursor = malformed.clone();
        assert_eq!(
            stage(&root, REPLICAS, &record, &[]),
            Err(MigrationError::InvalidSource)
        );
        assert_eq!(
            barrier(&root, REPLICAS, &record, &valid, None),
            Err(MigrationError::InvalidSource)
        );
        record.cursor.clear();
        record.status = MigrationStatusV1::Complete(3);
        assert_eq!(
            barrier(&root, REPLICAS, &record, &malformed, None),
            Err(MigrationError::InvalidSource)
        );
        record.status = MigrationStatusV1::CutOver(4);
        let row = Row {
            key: &malformed,
            value: &[],
        };
        assert_eq!(
            stage(&root, REPLICAS, &record, &[row]),
            Err(MigrationError::InvalidSource)
        );
        record.status = MigrationStatusV1::Running;
    }
    record.cursor = key("portal", "2026.4", "65535");
    assert!(stage(&root, REPLICAS, &record, &[]).unwrap().exhausted);
    // "10" precedes "2" in the installed storage order.
    record.cursor = key("portal", "2026.4", "2");
    let deletion = barrier(&root, REPLICAS, &record, &valid, None)
        .unwrap()
        .unwrap();
    assert_eq!(deletion.key, valid);
    assert!(deletion.value.is_none());
}

#[test]
fn every_table_rejects_a_noncanonical_key_before_emitting_an_effect() {
    let record = MigrationRecordV1::started(1);
    let mut namespaces = std::collections::BTreeSet::new();
    for table in tables::TABLES {
        assert!(namespaces.insert(table.source));
        assert!(namespaces.insert(table.destination));
        let malformed = Row {
            key: b"invalid-key",
            value: b"invalid-value",
        };
        assert_eq!(
            stage(&network(1), table.source, &record, &[malformed]),
            Err(MigrationError::InvalidSource),
            "{}",
            table.source
        );
        assert_eq!(
            barrier(&network(1), table.source, &record, malformed.key, None),
            Err(MigrationError::InvalidSource),
            "{}",
            table.source
        );
        assert_eq!(
            stage(&network(1), table.destination, &record, &[]),
            Err(MigrationError::UnknownTable)
        );
    }
    assert_eq!(namespaces.len(), 54);
}

#[test]
fn network_domain_is_checked_in_the_value_with_an_unchanged_key() {
    let namespace = "world.sccp_destination_words";
    let key = compact(&[42_u8; 32]).unwrap();
    let record = MigrationRecordV1::started(1);
    let original = compact(&(Network::TonTestnet, 2_u32)).unwrap();
    let copied = stage(
        &network(1),
        namespace,
        &record,
        &[Row {
            key: &key,
            value: &original,
        }],
    )
    .unwrap();
    assert_eq!(copied.effects[0].value.as_ref(), Some(&original));
    let extended = compact(&(Network::TonTestnetKusd, 2_u32)).unwrap();
    assert_eq!(
        stage(
            &network(1),
            namespace,
            &record,
            &[Row {
                key: &key,
                value: &extended
            }]
        ),
        Err(MigrationError::InvalidSource)
    );
    assert!(
        stage(&network(1), namespace, &record, &[])
            .unwrap()
            .exhausted
    );
}

#[test]
fn stage_and_mirror_bind_escrow_to_the_same_source_root() {
    use iroha_data_model::sccp::{
        escrow::sccp_network_escrow_account_id_v1, registry::SccpRouteV1,
    };
    let root = network(1);
    let asset = Network::TonTestnet;
    let routes = "world.sccp_routes";
    let escrow = sccp_network_escrow_account_id_v1(&root, asset).unwrap();
    let route = SccpRouteV1::empty(asset, escrow).unwrap();
    let key = compact(&asset).unwrap();
    let value = compact(&route).unwrap();
    let row = Row {
        key: &key,
        value: &value,
    };
    let mut record = MigrationRecordV1::started(1);
    let copied = stage(&root, routes, &record, &[row]).unwrap();
    assert_eq!(
        stage(&network(2), routes, &record, &[row]),
        Err(MigrationError::InvalidSource)
    );
    assert_eq!(
        stage(
            &root,
            routes,
            &record,
            &[Row {
                key: &key,
                value: &norito::encode_canonical(&route).unwrap()
            }]
        ),
        Err(MigrationError::InvalidSource)
    );
    record.status = MigrationStatusV1::Complete(2);
    assert_eq!(
        barrier(&root, routes, &record, &key, Some(&value))
            .unwrap()
            .as_ref(),
        copied.effects.first()
    );
    assert_eq!(
        barrier(&network(2), routes, &record, &key, Some(&value)),
        Err(MigrationError::InvalidSource)
    );
}

#[test]
fn allocation_refusal_cannot_classify_a_leaf_as_invalid() {
    let refusal =
        classify_decode_attempt::<()>(|| Err(norito::Error::AllocationFailed { bytes: 64 }))
            .unwrap_err();
    assert_eq!(
        classify(refusal, MigrationError::InvalidSource),
        MigrationError::Deferred(DecodeAttemptErrorKind::Allocator)
    );
}
