// The callback stands in for a ticket lookup on the exact view under test.
type TestPin = (ManifestDigest, PinManifestRecord);
type TestOrder = (ReplicationOrderId, ReplicationOrderRecord);

fn recovery_orders() -> (TestPin, TestOrder, TestOrder) {
    let mut pin = sample_manifest(1, PinStatus::Approved(3));
    pin.1.policy.min_replicas = 2;
    let mut original = sample_order(
        1,
        &pin,
        &[[1; 32], [2; 32]],
        ReplicationOrderStatus::Completed(7),
    );
    let mut payload = decode_canonical_order(&original.1).unwrap();
    original.0 = derive_sorafs_auto_replication_order_id_v1(&pin.0);
    original.1.order_id = original.0;
    payload.order_id = *original.0.as_bytes();
    original.1.canonical_order = norito::encode_canonical(&payload).unwrap();
    let replacement = supplemental(&pin, "REP-LOST-1", [3; 32]);
    (pin, original, replacement)
}

fn supplemental(pin: &TestPin, ticket: &str, spare: [u8; 32]) -> TestOrder {
    let mut replacement = sample_order(2, pin, &[spare], ReplicationOrderStatus::Completed(10));
    let mut payload = decode_canonical_order(&replacement.1).unwrap();
    payload.order_id = ReplicationOrderV1::recovery_id(pin.0.as_bytes(), ticket);
    payload.metadata = vec![sorafs_manifest::capacity::CapacityMetadataEntry {
        key: "sorafs.repair_ticket".into(),
        value: ticket.into(),
    }];
    payload.issued_at = 8;
    payload.sla.ingest_deadline_secs = 12;
    replacement.0 = ReplicationOrderId::new(payload.order_id);
    replacement.1.order_id = replacement.0;
    replacement.1.issued_epoch = payload.issued_at;
    replacement.1.canonical_order = norito::encode_canonical(&payload).unwrap();
    replacement
}

fn project_recovery(
    pins: &[&TestPin],
    orders: &[&TestOrder],
    lost: [u8; 32],
) -> Result<RoutingAuthorityProjection, RoutingAuthorityError> {
    build_routing_authority_projection(
        finalized_identity(30, 3),
        pins.iter().map(|(id, record)| (id, record)),
        orders.iter().map(|(id, record)| (id, record)),
        |pin, record| {
            assert_eq!(pin.digest, record.manifest_digest);
            assert!(
                decode_canonical_order(record)
                    .unwrap()
                    .recovery_ticket()
                    .is_some()
            );
            Ok(lost)
        },
    )
}

#[test]
fn recovery_suppresses_only_the_lost_copy_and_waits_for_spare_completion() {
    let (pin, original, mut replacement) = recovery_orders();
    let completed = project_recovery(&[&pin], &[&original, &replacement], [1; 32]).unwrap();
    let reversed = project_recovery(&[&pin], &[&replacement, &original], [1; 32]).unwrap();
    assert_eq!(completed.canonical_bytes(), reversed.canonical_bytes());
    assert_eq!(
        completed.providers_for_content(&pin.1.root_cid),
        Some(&BTreeSet::from([[2; 32], [3; 32]]))
    );
    assert!(!completed.all_providers().contains(&[1; 32]));

    replacement.1.provider_completions.clear();
    for status in [
        ReplicationOrderStatus::Pending,
        ReplicationOrderStatus::Expired(21),
    ] {
        replacement.1.status = status;
        let incomplete = project_recovery(&[&pin], &[&original, &replacement], [1; 32]).unwrap();
        assert_eq!(
            incomplete.providers_for_content(&pin.1.root_cid),
            Some(&BTreeSet::from([[2; 32]]))
        );
    }
    let retry = supplemental(&pin, "REP-LOST-2", [4; 32]);
    let retried = project_recovery(&[&pin], &[&original, &replacement, &retry], [1; 32]).unwrap();
    assert_eq!(retried.all_providers(), &BTreeSet::from([[2; 32], [4; 32]]));
}

#[test]
fn recovery_rejects_missing_evidence_overlapping_coverage_and_original_spares() {
    let (pin, original, replacement) = recovery_orders();
    let duplicate = supplemental(&pin, "REP-LOST-2", [4; 32]);
    let overlap = supplemental(&pin, "REP-LOST-3", [2; 32]);
    for invalid in [
        project_recovery(&[&pin], &[&replacement], [1; 32]),
        project_recovery(&[&pin], &[&original, &replacement], [9; 32]),
        project_recovery(&[&pin], &[&original, &replacement, &duplicate], [1; 32]),
        project_recovery(&[&pin], &[&original, &overlap], [1; 32]),
        build_test_projection(finalized_identity(30, 3), &[pin], &[original, replacement]),
    ] {
        assert!(matches!(invalid, Err(RoutingAuthorityError::Corrupt)));
    }
}

#[test]
fn recovery_preserves_an_independent_pin_for_the_same_cid() {
    let (pin, original, replacement) = recovery_orders();
    let mut other = sample_manifest(7, PinStatus::Approved(3));
    other.1.root_cid = pin.1.root_cid;
    let grant = sample_order(7, &other, &[[1; 32]], ReplicationOrderStatus::Completed(10));
    let projection =
        project_recovery(&[&pin, &other], &[&replacement, &grant, &original], [1; 32]).unwrap();
    assert_eq!(
        projection.providers_for_content(&pin.1.root_cid),
        Some(&BTreeSet::from([[1; 32], [2; 32], [3; 32]]))
    );
}
