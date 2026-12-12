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
        30,
        pins.iter().map(|(id, record)| (id, record)),
        orders.iter().map(|(id, record)| (id, record)),
        |_| Some([0xA3; 32]),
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
        Some(&BTreeMap::from([[2; 32], [3; 32]].map(|id| (id, 1_000))))
    );
    assert!(!completed.all_providers().contains_key(&[1; 32]));

    replacement.1.provider_completions.clear();
    for status in [
        ReplicationOrderStatus::Pending,
        ReplicationOrderStatus::Expired(21),
    ] {
        replacement.1.status = status;
        let incomplete = project_recovery(&[&pin], &[&original, &replacement], [1; 32]).unwrap();
        assert_eq!(
            incomplete.providers_for_content(&pin.1.root_cid),
            Some(&BTreeMap::from([[2; 32]].map(|id| (id, 1_000))))
        );
    }
    let retry = supplemental(&pin, "REP-LOST-2", [4; 32]);
    let retried = project_recovery(&[&pin], &[&original, &replacement, &retry], [1; 32]).unwrap();
    assert_eq!(
        retried.all_providers(),
        &BTreeMap::from([[2; 32], [4; 32]].map(|id| (id, 1_000)))
    );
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
        Some(&BTreeMap::from(
            [[1; 32], [2; 32], [3; 32]].map(|id| (id, 1_000))
        ))
    );
}

#[test]
fn recovery_requires_historical_membership_for_original_and_spare_completions() {
    let (pin, original, spare) = recovery_orders();
    let project = |missing: u64, substitute: Option<[u8; 32]>| {
        build_routing_authority_projection(
            finalized_identity(30, 3),
            30,
            [(&pin.0, &pin.1)],
            [(&original.0, &original.1), (&spare.0, &spare.1)],
            |height| {
                if height == missing {
                    substitute
                } else {
                    Some([0xA3; 32])
                }
            },
            |_, _| Ok([1; 32]),
        )
    };
    assert!(project(0, None).is_ok());
    for height in [7, 10] {
        assert_eq!(project(height, None), Err(RoutingAuthorityError::Corrupt));
        assert_eq!(
            project(height, Some([0xA5; 32])),
            Err(RoutingAuthorityError::Corrupt)
        );
    }
}

#[test]
fn authoritative_route_expiry_is_scoped_to_each_content_and_provider() {
    let mut first = sample_manifest(1, PinStatus::Approved(3));
    first.1.policy.retention_epoch = 40;
    let mut same_root = sample_manifest(2, PinStatus::Approved(3));
    same_root.1.root_cid = first.1.root_cid;
    same_root.1.policy.retention_epoch = 60;
    let unrelated = sample_manifest(3, PinStatus::Approved(3));
    let orders = [
        sample_order(
            1,
            &first,
            &[[1; 32], [2; 32]],
            ReplicationOrderStatus::Completed(7),
        ),
        sample_order(
            2,
            &same_root,
            &[[2; 32], [3; 32]],
            ReplicationOrderStatus::Completed(10),
        ),
        sample_order(
            3,
            &unrelated,
            &[[1; 32]],
            ReplicationOrderStatus::Completed(10),
        ),
    ];
    let projection = |epoch| {
        build_routing_authority_projection(
            finalized_identity(30, 3),
            epoch,
            [&first, &same_root, &unrelated].map(|(id, pin)| (id, pin)),
            orders.iter().map(|(id, order)| (id, order)),
            |_| Some([0xA3; 32]),
            |_, _| Err(RoutingAuthorityError::Corrupt),
        )
        .unwrap()
    };
    let cid = &first.1.root_cid;
    assert!(projection(6).all_providers().is_empty());
    let early = projection(7);
    assert_eq!(
        early.providers_for_content(cid),
        Some(&BTreeMap::from([([1; 32], 40), ([2; 32], 40)]))
    );
    let joined = projection(39);
    assert_eq!(
        joined.providers_for_content(cid),
        Some(&BTreeMap::from([
            ([1; 32], 40),
            ([2; 32], 60),
            ([3; 32], 60)
        ]))
    );
    assert_eq!(joined.all_providers().get(&[1; 32]), Some(&1_000));
    assert_eq!(
        projection(40).providers_for_content(cid),
        Some(&BTreeMap::from([([2; 32], 60), ([3; 32], 60)]))
    );
    let last = projection(60);
    assert_eq!(last.providers_for_content(cid), None);
    assert_eq!(last.all_providers(), &BTreeMap::from([([1; 32], 1_000)]));
    assert!(projection(1_000).all_providers().is_empty());
}
