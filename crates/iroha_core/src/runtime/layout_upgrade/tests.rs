//! Bounded migration, cursor and mirror semantics.
use super::*;
use iroha_data_model::bridge::SccpNetworkV1 as Network;

const COUNTS: &str = "world.sccp_pending_counts";

fn key(revision: u32) -> Vec<u8> {
    norito::encode_canonical(&(Network::TonTestnet, revision)).unwrap()
}

#[test]
fn copy_uses_typed_order_and_a_bounded_lookahead() {
    let keys = [key(255), key(256), key(257), key(258)];
    let value = norito::encode_canonical(&(8_u64, 3_u64)).unwrap();
    let rows = keys.each_ref().map(|key| Row { key, value: &value });
    let mut record = MigrationRecordV1::started(1);
    let first = stage(COUNTS, &record, &rows[..3]).unwrap();
    assert_eq!(first.effects.len(), 2);
    assert_eq!(first.cursor, keys[1]);
    assert_eq!(first.effects[0].value.as_ref(), Some(&value));
    assert_eq!(
        first.effects[0].namespace,
        "world.sccp_pending_counts_governed_v1"
    );
    assert!(!first.exhausted);
    assert_eq!(
        stage(COUNTS, &record, &rows),
        Err(MigrationError::StageLimit)
    );
    assert_eq!(
        stage(COUNTS, &record, &[rows[0], rows[0]]),
        Err(MigrationError::InvalidOrder)
    );
    assert_eq!(
        stage(COUNTS, &record, &[rows[1], rows[0]]),
        Err(MigrationError::InvalidOrder)
    );
    record.cursor = first.cursor;
    assert_eq!(
        stage(COUNTS, &record, &rows[1..]),
        Err(MigrationError::InvalidOrder)
    );
    let second = stage(COUNTS, &record, &rows[2..]).unwrap();
    assert_eq!(second.cursor, keys[3]);
    assert!(second.exhausted);
    record.status = MigrationStatusV1::Complete(3);
    assert_eq!(
        stage(COUNTS, &record, &rows[..1]),
        Err(MigrationError::WrongPhase)
    );
    record.status = MigrationStatusV1::CutOver(4);
    let drained = stage(COUNTS, &record, &rows[..3]).unwrap();
    assert_eq!(drained.effects.len(), 2);
    assert!(
        drained
            .effects
            .iter()
            .all(|m| m.namespace == COUNTS && m.value.is_none())
    );
    assert!(!drained.exhausted);
    assert!(stage(COUNTS, &record, &[]).unwrap().exhausted);
}

#[test]
fn no_prefix_is_returned_on_invalid_source_or_extension() {
    let good = key(1);
    let value = norito::encode_canonical(&(0_u64, 1_u64)).unwrap();
    let record = MigrationRecordV1::started(1);
    let bad = norito::encode_canonical(&(Network::TonTestnetKusd, 2_u32)).unwrap();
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
            stage(COUNTS, &record, &[first, second]),
            Err(MigrationError::InvalidSource)
        );
    }
    assert_eq!(
        stage("world.consensus_schedule", &record, &[]),
        Err(MigrationError::UnknownTable)
    );
    assert_eq!(
        barrier(COUNTS, &record, &bad, None),
        Err(MigrationError::InvalidSource)
    );
}

#[test]
fn mirror_keeps_writes_and_deletions_through_faults_and_completion() {
    let mut record = MigrationRecordV1::started(1);
    let value = norito::encode_canonical(&(9_u64, 12_u64)).unwrap();
    assert_eq!(
        barrier(COUNTS, &record, &key(1), Some(&value)).unwrap(),
        None
    );
    record.cursor = key(2);
    for status in [MigrationStatusV1::Running, MigrationStatusV1::Faulted(2)] {
        record.status = status;
        assert_eq!(
            barrier(COUNTS, &record, &key(1), Some(&value))
                .unwrap()
                .unwrap()
                .value
                .as_ref(),
            Some(&value)
        );
        assert!(
            barrier(COUNTS, &record, &key(2), None)
                .unwrap()
                .unwrap()
                .value
                .is_none()
        );
        assert!(barrier(COUNTS, &record, &key(3), None).unwrap().is_none());
    }
    record.status = MigrationStatusV1::Complete(3);
    assert!(
        barrier(COUNTS, &record, &key(3), Some(&value))
            .unwrap()
            .is_some()
    );
    record.status = MigrationStatusV1::CutOver(4);
    assert_eq!(
        barrier(COUNTS, &record, &key(1), None),
        Err(MigrationError::WrongPhase)
    );
}

#[test]
fn replica_tombstones_and_cursors_require_the_storage_owners_key() {
    const REPLICAS: &str = "world.soracloud_inrou_replica_runtime";
    let key = |service: &str, version: &str, slot: &str| {
        norito::encode_canonical(&(service.to_owned(), version.to_owned(), slot.to_owned()))
            .unwrap()
    };
    let valid = key("portal", "2026.4", "10");
    let mut record = MigrationRecordV1::started(1);
    for malformed in [
        key("", "2026.4", "1"),
        key("portal", "bad version", "1"),
        key("portal", "2026.4", ""),
        key("portal", "2026.4", "0"),
        key("portal", "2026.4", "+1"),
        key("portal", "2026.4", "01"),
        key("portal", "2026.4", "65536"),
    ] {
        record.cursor = malformed.clone();
        assert_eq!(
            stage(REPLICAS, &record, &[]),
            Err(MigrationError::InvalidSource)
        );
        assert_eq!(
            barrier(REPLICAS, &record, &valid, None),
            Err(MigrationError::InvalidSource)
        );
        record.cursor.clear();
        record.status = MigrationStatusV1::Complete(3);
        assert_eq!(
            barrier(REPLICAS, &record, &malformed, None),
            Err(MigrationError::InvalidSource)
        );
        record.status = MigrationStatusV1::CutOver(4);
        let row = Row {
            key: &malformed,
            value: &[],
        };
        assert_eq!(
            stage(REPLICAS, &record, &[row]),
            Err(MigrationError::InvalidSource)
        );
        record.status = MigrationStatusV1::Running;
    }
    // "10" precedes "2" in the installed storage order.
    record.cursor = key("portal", "2026.4", "2");
    let deletion = barrier(REPLICAS, &record, &valid, None).unwrap().unwrap();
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
            stage(table.source, &record, &[malformed]),
            Err(MigrationError::InvalidSource),
            "{}",
            table.source
        );
        assert_eq!(
            barrier(table.source, &record, malformed.key, None),
            Err(MigrationError::InvalidSource),
            "{}",
            table.source
        );
        assert_eq!(
            stage(table.destination, &record, &[]),
            Err(MigrationError::UnknownTable)
        );
    }
    assert_eq!(namespaces.len(), 54);
}

#[test]
fn network_domain_is_checked_in_the_value_with_an_unchanged_key() {
    let namespace = "world.sccp_destination_words";
    let key = norito::encode_canonical(&[42_u8; 32]).unwrap();
    let record = MigrationRecordV1::started(1);
    let original = norito::encode_canonical(&(Network::TonTestnet, 2_u32)).unwrap();
    let copied = stage(
        namespace,
        &record,
        &[Row {
            key: &key,
            value: &original,
        }],
    )
    .unwrap();
    assert_eq!(copied.effects[0].value.as_ref(), Some(&original));
    let extended = norito::encode_canonical(&(Network::TonTestnetKusd, 2_u32)).unwrap();
    assert_eq!(
        stage(
            namespace,
            &record,
            &[Row {
                key: &key,
                value: &extended
            }]
        ),
        Err(MigrationError::InvalidSource)
    );
    assert!(stage(namespace, &record, &[]).unwrap().exhausted);
}
