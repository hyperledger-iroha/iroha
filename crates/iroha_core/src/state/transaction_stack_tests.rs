//! Stack bounds and apply/discard semantics for the owned transaction journal.

use super::*;

#[test]
fn state_transaction_keeps_world_journal_off_the_stack() {
    // Ordinary output execution moves this handle through several nested frames.
    // Growing it with every World store previously exhausted a 2 MiB test stack.
    assert!(
        size_of::<StateTransaction<'_, '_>>() <= 32 * 1024,
        "StateTransaction must remain a compact owner, got {} bytes",
        size_of::<StateTransaction<'_, '_>>(),
    );
}

#[test]
fn world_transaction_apply_discard_and_unwind_on_bounded_stack() {
    std::thread::Builder::new()
        .name("world-transaction-stack".into())
        // Pin the ordinary libtest budget even if the caller sets RUST_MIN_STACK.
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            let world = World::default();
            let mut block = world.block();
            block.tx_sequences.insert(ALICE_ID.clone(), 7);
            *block.soradns_last_publish_ms.get_mut() = Some(11);
            let initial_catalog = block.dataspace_catalog.clone();
            let changed_catalog = DataSpaceCatalog::new(vec![DataSpaceMetadata {
                description: Some("transaction-local catalog".into()),
                ..DataSpaceMetadata::default()
            }])
            .expect("valid catalog");
            let event = EventBox::Time(TimeEvent::new(
                iroha_data_model::events::time::TimeInterval {
                    since_ms: 11,
                    length_ms: 1,
                },
            ));

            // Both an ordinary discard and unwinding must restore the original
            // map/cell checkpoints and leave the parent event/catalog sinks alone.
            for unwind in [false, true] {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut transaction =
                        block.transaction_without_telemetry(RuntimeLaneConfig::default(), 0);
                    transaction.tx_sequences.insert(ALICE_ID.clone(), 8);
                    *transaction.soradns_last_publish_ms.get_mut() = Some(12);
                    *transaction.dataspace_catalog = changed_catalog.clone();
                    transaction.external_event_buf.push(event.clone());
                    assert!(!unwind, "discard the original journal during unwinding")
                }));
                assert_eq!(result.is_err(), unwind);
                assert_eq!(block.tx_sequences.get(&ALICE_ID), Some(&7));
                assert_eq!(*block.soradns_last_publish_ms.get(), Some(11));
                assert_eq!(block.dataspace_catalog, initial_catalog);
                assert!(block.external_event_buf.is_empty());
            }

            let mut transaction =
                block.transaction_without_telemetry(RuntimeLaneConfig::default(), 0);
            transaction.tx_sequences.insert(ALICE_ID.clone(), 9);
            *transaction.soradns_last_publish_ms.get_mut() = Some(13);
            *transaction.dataspace_catalog = changed_catalog.clone();
            transaction.external_event_buf.push(event.clone());
            transaction.apply();
            assert_eq!(block.tx_sequences.get(&ALICE_ID), Some(&9));
            assert_eq!(*block.soradns_last_publish_ms.get(), Some(13));
            assert_eq!(block.dataspace_catalog, changed_catalog);
            assert_eq!(block.external_event_buf, vec![event]);
            // A fresh destination after an apply sees exactly the committed
            // parent and starts with no private events or map changes.
            let next = block.transaction_without_telemetry(RuntimeLaneConfig::default(), 0);
            assert_eq!(next.tx_sequences.get(&ALICE_ID), Some(&9));
            assert!(next.external_event_buf.is_empty());
            assert_eq!(*next.soradns_last_publish_ms.get(), Some(13));
        })
        .expect("spawn with the ordinary stack budget")
        .join()
        .expect("transaction apply and discard stay within the stack budget");
}

fn journal_event(name: &str) -> SharedDataEvent {
    SharedDataEvent::from(DataEvent::Domain(data_pre::DomainEvent::Deleted(
        DomainId::try_new(name, "universal").expect("domain id"),
    )))
}

#[test]
fn applied_siblings_reuse_empty_event_buffers_in_order() {
    let state = blank_test_state();
    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, 0, 0));
    let first = journal_event("first");
    let second = journal_event("second");
    let mut child = block.transaction();
    child
        .world
        .emit_shared_data_events([first.clone(), second.clone()]);
    let external = child.world.external_event_buf.as_ptr();
    let internal = child.world.internal_event_buf.as_ptr();
    assert!(
        child
            .execute_data_triggers_dfs(&ALICE_ID)
            .unwrap()
            .is_empty()
    );
    child.apply();

    let mut sibling = block.transaction();
    assert!(sibling.world.external_event_buf.is_empty());
    assert!(sibling.world.internal_event_buf.is_empty());
    assert_eq!(sibling.world.external_event_buf.as_ptr(), external);
    assert_eq!(sibling.world.internal_event_buf.as_ptr(), internal);
    sibling.world.emit_shared_data_events([first.clone()]);
    sibling.apply();
    assert_eq!(
        block.world.external_event_buf,
        vec![
            EventBox::Data(first.clone()),
            EventBox::Data(second),
            EventBox::Data(first)
        ]
    );
    // A direct apply without trigger dispatch must drop pending internal events.
    let next = block.transaction();
    assert_eq!(next.world.internal_event_buf.capacity(), 0);
    assert_eq!(next.world.external_event_buf.as_ptr(), external);
}

#[test]
fn discarded_and_unwinding_siblings_drop_private_event_buffers() {
    let world = World::default();
    let mut block = world.block();
    let applied = journal_event("applied");
    let discarded = journal_event("discarded");
    let mut expected = Vec::new();
    for unwind in [false, true] {
        let mut warm = block.transaction_without_telemetry(RuntimeLaneConfig::default(), 0);
        warm.emit_shared_data_events([applied.clone()]);
        warm.internal_event_buf.clear();
        warm.apply();
        expected.push(EventBox::Data(applied.clone()));

        let mut child = block.transaction_without_telemetry(RuntimeLaneConfig::default(), 0);
        assert!(child.external_event_buf.capacity() > 0);
        assert!(child.internal_event_buf.capacity() > 0);
        child.emit_shared_data_events([discarded.clone()]);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            assert!(!unwind, "discard private events during unwind");
            drop(child);
        }));
        assert_eq!(result.is_err(), unwind);
        assert_eq!(block.external_event_buf, expected);
        let next = block.transaction_without_telemetry(RuntimeLaneConfig::default(), 0);
        assert_eq!(next.external_event_buf.capacity(), 0);
        assert_eq!(next.internal_event_buf.capacity(), 0);
    }
}

#[test]
fn large_applied_child_publishes_events_without_retaining_its_buffers() {
    let world = World::default();
    let mut block = world.block();
    let mut child = block.transaction_without_telemetry(RuntimeLaneConfig::default(), 0);
    let event = journal_event("large");
    child.emit_shared_data_events([(); MAX_RETAINED_EVENT_CAPACITY + 1].map(|()| event.clone()));
    child.internal_event_buf.clear();
    child.apply();
    assert_eq!(
        block.external_event_buf,
        vec![EventBox::Data(event); MAX_RETAINED_EVENT_CAPACITY + 1]
    );
    let next = block.transaction_without_telemetry(RuntimeLaneConfig::default(), 0);
    assert_eq!(next.external_event_buf.capacity(), 0);
    assert_eq!(next.internal_event_buf.capacity(), 0);
}

#[test]
fn world_sparse_map_children_retain_parent_application_counts() {
    let world = World::default();
    let mut block = world.block();
    let initial = block.tx_sequences.write_observation();
    let untouched = block.account_aliases.write_observation();
    let mut child = block.transaction_without_telemetry(RuntimeLaneConfig::default(), 0);
    child.tx_sequences.insert(ALICE_ID.clone(), 1);
    child.apply();

    let reader = block.transaction_without_telemetry(RuntimeLaneConfig::default(), 0);
    assert_eq!(reader.tx_sequences.get(&*ALICE_ID), Some(&1));
    reader.apply();
    let mut discarded = block.transaction_without_telemetry(RuntimeLaneConfig::default(), 0);
    discarded.tx_sequences.insert(ALICE_ID.clone(), 2);
    drop(discarded);
    assert_eq!(block.tx_sequences.get(&*ALICE_ID), Some(&1));
    assert_eq!(
        block.tx_sequences.write_observation(),
        (initial.0, initial.1 + 2)
    );
    assert_eq!(
        block.account_aliases.write_observation(),
        (untouched.0, untouched.1 + 2)
    );
}

#[test]
fn world_sparse_siblings_keep_one_counter_per_success_after_repeated_edits() {
    let world = World::default();
    let mut block = world.block();
    let mut expected = None;
    let mut applied = 0;
    for value in 1..=128 {
        let mut child = block.transaction_without_telemetry(RuntimeLaneConfig::default(), 0);
        assert_eq!(child.tx_sequences.get(&*ALICE_ID).copied(), expected);
        assert_eq!(child.tx_sequences.get_before_block(&*ALICE_ID), None);
        if value % 4 == 0 {
            child.tx_sequences.insert(ALICE_ID.clone(), value);
        }
        if value % 3 == 0 {
            drop(child);
        } else {
            child.apply();
            if value % 4 == 0 {
                expected = Some(value);
            }
            applied += 1;
        }
        assert_eq!(block.tx_sequences.write_observation(), (false, applied));
        assert_eq!(block.account_aliases.write_observation(), (false, applied));
    }
    assert_eq!(block.tx_sequences.get(&*ALICE_ID).copied(), expected);
    assert_eq!(block.tx_sequences.get_before_block(&*ALICE_ID), None);
}

#[test]
fn state_child_uses_effective_catalog_without_publishing_on_discard() {
    let state = blank_test_state();
    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, 0, 0));
    let original = block.world.dataspace_catalog.clone();
    let effective = DataSpaceCatalog::new(vec![DataSpaceMetadata {
        description: Some("effective State projection".into()),
        ..DataSpaceMetadata::default()
    }])
    .expect("effective catalog");
    block.nexus.dataspace_catalog = effective.clone();
    assert_ne!(original, effective);
    let discarded = block.transaction();
    assert_eq!(*discarded.world.dataspace_catalog, effective);
    assert_eq!(discarded.nexus.dataspace_catalog, effective);
    drop(discarded);
    assert_eq!(block.world.dataspace_catalog, original);

    // A direct World child continues to see the World projection.
    let direct = block
        .world
        .transaction_without_telemetry(RuntimeLaneConfig::default(), 0);
    assert_eq!(*direct.dataspace_catalog, original);
    drop(direct);
    block.transaction().apply();
    assert_eq!(block.world.dataspace_catalog, effective);
}

#[test]
fn single_lane_projection_matches_active_map_and_survives_repeated_refresh() {
    let mut nexus = iroha_config::parameters::actual::Nexus::default();
    let expected = axt_active_lane_map_at_height(&nexus, 1);
    assert_eq!(expected.len(), 1);
    let mut projection = TransactionLaneMap::active(&nexus, 1);
    assert!(matches!(projection, TransactionLaneMap::Single(..)));
    assert_eq!(*projection.materialize(), expected);
    assert_eq!(*projection.materialize(), expected);

    // The original projection stays frozen if the next child sees a new catalog.
    nexus.dataspace_catalog = DataSpaceCatalog::new(Vec::new()).expect("empty catalog");
    let mut replaced = TransactionLaneMap::active(&nexus, 1);
    assert_eq!(
        *replaced.materialize(),
        axt_active_lane_map_at_height(&nexus, 1)
    );
    assert_eq!(*projection.materialize(), expected);
}

#[test]
fn directory_refresh_and_expiry_use_the_original_lane_projection() {
    let world = World::default();
    let mut block = world.block();
    let uaid = UniversalAccountId::from_hash(Hash::new(b"transaction-lane-projection"));
    let dataspace = DataSpaceId::new(73);
    let lane = LaneId::new(19);
    let mut record = SpaceDirectoryManifestRecord::new(AssetPermissionManifest {
        version: ManifestVersion::default(),
        uaid,
        dataspace,
        issued_ms: 0,
        activation_epoch: 1,
        expiry_epoch: Some(8),
        entries: Vec::new(),
    });
    record.lifecycle.mark_activated(1);
    let mut manifests = SpaceDirectoryManifestSet::default();
    manifests.upsert(record);
    block.space_directory_manifests.insert(uaid, manifests);

    let mut child = block
        .try_transaction_with_axt_lane_map(
            #[cfg(feature = "telemetry")]
            None,
            None,
            5,
            BTreeMap::from([(dataspace, lane)]),
        )
        .expect("World admission");
    child.refresh_axt_policies_from_directory();
    let policy = child
        .axt_policies
        .get(&dataspace)
        .expect("projected policy");
    assert_eq!(policy.target_lane, lane);
    assert_eq!(policy.current_slot, 5);
    assert_eq!(child.expire_due_space_directory_manifests(8, 9), 1);
    assert_eq!(child.axt_current_slot, 9);
    assert_eq!(
        child.axt_lane_map.materialize().get(&dataspace),
        Some(&lane)
    );
    assert!(child.axt_policies.get(&dataspace).is_none());
    drop(child);
    assert!(
        block
            .space_directory_manifests
            .get(&uaid)
            .unwrap()
            .get(&dataspace)
            .unwrap()
            .is_active()
    );
}

#[test]
fn transaction_configuration_borrows_until_write_and_respects_publication_rules() {
    let state = blank_test_state();
    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, 0, 0));
    let settlement = std::ptr::from_ref(&block.settlement_engine);
    let fraud = std::ptr::from_ref(&block.fraud_monitoring);
    let compliance = block.lane_compliance.as_deref().map(std::ptr::from_ref);
    let pipeline = std::ptr::from_ref(&block.pipeline);
    let nexus = std::ptr::from_ref(&block.nexus);
    let zk = std::ptr::from_ref(&block.zk);
    let lanes = std::ptr::from_ref(&block.lane_incarnations);
    let lineage = std::ptr::from_ref(&block.lane_incarnation_lineage);
    let activations = std::ptr::from_ref(&block.lane_incarnation_activation_heights);
    let workers = block.pipeline.workers;
    let slot = block.nexus.axt.slot_length_ms;
    let limit = block.zk.max_verify_batch;
    let lane = LaneId::new(49);

    for commit in [false, true] {
        let mut tx = block.transaction();
        assert!(std::ptr::eq(settlement, tx.settlement_engine()));
        assert!(std::ptr::eq(fraud, tx.fraud_monitoring));
        assert_eq!(compliance, tx.lane_compliance.map(std::ptr::from_ref));
        assert!(std::ptr::eq(pipeline, &*tx.pipeline));
        assert!(std::ptr::eq(nexus, &*tx.nexus));
        assert!(std::ptr::eq(zk, &*tx.zk));
        assert!(std::ptr::eq(lanes, &*tx.lane_incarnations));
        assert!(std::ptr::eq(lineage, &*tx.lane_incarnation_lineage));
        assert!(std::ptr::eq(
            activations,
            &*tx.lane_incarnation_activation_heights
        ));
        tx.pipeline.workers = workers ^ 1;
        tx.nexus.axt.slot_length_ms = nonzero!(9999_u64);
        tx.lane_incarnations.insert(lane, Hash::new(b"child"));
        tx.lane_incarnation_activation_heights.insert(lane, 11);
        tx.zk.max_verify_batch = limit ^ 1;
        let private = std::ptr::from_ref(&*tx.zk);
        assert_ne!(private, zk);
        tx.zk.max_verify_batch = limit ^ 2;
        assert!(std::ptr::eq(private, &*tx.zk));
        if commit {
            tx.apply();
        } else {
            drop(tx);
        }
        // Pipeline edits are local. Only a lifecycle transition can promote
        // the catalog and lane maps. ZK edits follow ordinary application.
        assert_eq!(block.pipeline.workers, workers);
        assert_eq!(block.nexus.axt.slot_length_ms, slot);
        assert!(!block.lane_incarnations.contains_key(&lane));
        assert!(
            !block
                .lane_incarnation_activation_heights
                .contains_key(&lane)
        );
        assert_eq!(
            block.zk.max_verify_batch,
            if commit { limit ^ 2 } else { limit }
        );
    }
    block.transaction().apply();
    assert_eq!(block.zk.max_verify_batch, limit ^ 2);
}

#[test]
fn world_field_apply_keeps_later_rollbacks_armed_until_the_last_success() {
    struct Gate(bool);
    impl Gate {
        fn apply(self) {
            assert!(self.0, "injected failure between map applications");
        }
    }
    struct Fields<'a, 'b> {
        first: WorldMap<'a, 'b, u64, u64>,
        gate: Gate,
        last: WorldMap<'a, 'b, u64, u64>,
    }

    for succeed in [false, true] {
        let left = Storage::from_iter([(1_u64, 10_u64)]);
        let right = Storage::from_iter([(1_u64, 20_u64)]);
        let (mut first, mut last) = (left.block(), right.block());
        let mut fields = Box::new(Fields {
            first: first.deferred_transaction(),
            gate: Gate(succeed),
            last: last.deferred_transaction(),
        });
        fields.first.insert(1, 11);
        fields.last.insert(1, 21);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            apply_world_fields! {
                fields.first.apply_in_place();
                fields.gate.apply();
                fields.last.apply_in_place();
            }
        }));
        assert_eq!(result.is_ok(), succeed);
        assert_eq!(first.write_observation(), (false, 1));
        assert_eq!(first.get(&1), Some(&11));
        assert_eq!(last.write_observation(), (false, u64::from(succeed)));
        assert_eq!(last.get(&1), Some(if succeed { &21 } else { &20 }));
    }
}
