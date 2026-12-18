use Event::{CleanStaging, CreateChild, OpenLock, OpenRoot, Publish, Remove, Sync};
use PrivateSettlementSidecarLifecycleV1 as Phase;
use PrivateSettlementSidecarStoreErrorV1 as Error;
use SidecarInventorySlotV1::{Creating, Held, Vacant};
use fault_tests::{Event, cut, cut_flush};

/// Each run gets a fresh namespace. A prefix of length n cuts before call n+1.
/// The last iteration admits all calls and reopens the acknowledged result.
fn every_prefix(sequence: impl Fn(&Path) -> Vec<Event>, exercise: impl Fn(&Path, usize, &[Event])) {
    let tmp = tempfile::tempdir().unwrap();
    let parent = tmp.path().canonicalize().unwrap();
    for completed in 0.. {
        let root = parent.join(format!("cut-{completed}"));
        let events = sequence(&root);
        exercise(&root, completed, &events);
        if completed == events.len() {
            break;
        }
    }
}

fn interrupt<T: std::fmt::Debug>(
    completed: usize,
    expected: &[Event],
    operation: impl FnOnce() -> Result<T, Error>,
) {
    let (result, actual) = cut(completed + 1, operation);
    assert_eq!(actual, expected[..(completed + 1).min(expected.len())]);
    if completed == expected.len() {
        result.unwrap();
    } else {
        assert!(
            matches!(result, Err(Error::Backend | Error::Corrupt)),
            "cut after {completed} calls: {result:?}"
        );
    }
}

fn slot_on_disk(root: &Path, number: u32) -> Option<SidecarInventorySlotV1> {
    match fs::read(root.join(INVENTORY_DIRECTORY).join(number.to_string())) {
        Ok(bytes) => Some(norito::decode_canonical(&bytes).unwrap()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => panic!("reading slot {number}: {error}"),
    }
}

fn warm_open(root: &Path) -> Vec<Event> {
    let staging = root.join(SIDECAR_STAGING_DIRECTORY_V1);
    vec![
        OpenRoot(root.to_owned()),
        OpenLock(staging.join(SIDECAR_WRITER_LOCK_FILE_V1)),
        Sync(root.to_owned()),
        Sync(staging.clone()),
        Sync(root.join(INVENTORY_DIRECTORY)),
        CleanStaging(staging),
    ]
}

fn initialization(root: &Path, size_exists: bool) -> Vec<Event> {
    let staging = root.join(SIDECAR_STAGING_DIRECTORY_V1);
    let mut events = vec![OpenRoot(root.to_owned())];
    if !size_exists {
        events.push(CreateChild(staging.clone()));
    }
    events.extend([
        OpenLock(staging.join(SIDECAR_WRITER_LOCK_FILE_V1)),
        CleanStaging(staging.clone()),
        if size_exists {
            Sync(root.to_owned())
        } else {
            Publish(root.join(INVENTORY_SIZE))
        },
        CreateChild(root.join(INVENTORY_DIRECTORY)),
        Sync(root.to_owned()),
        Sync(root.to_owned()),
        Sync(staging.clone()),
        Sync(root.join(INVENTORY_DIRECTORY)),
        CleanStaging(staging),
    ]);
    events
}

#[test]
fn initialization_and_size_only_recovery_survive_every_io_cut() {
    for size_exists in [false, true] {
        every_prefix(
            |root| initialization(root, size_exists),
            |root, completed, expected| {
                let open = || PrivateSettlementFileSidecarStoreV1::open(root, Default::default());
                if size_exists {
                    // Stop the real initializer just before mkdir(.inventory).
                    interrupt(5, &initialization(root, false), open);
                    assert!(root.join(INVENTORY_SIZE).exists());
                    assert!(!root.join(INVENTORY_DIRECTORY).exists());
                }
                interrupt(completed, expected, open);
                let store = open_inventory_test_store(root);
                assert!(store.inventory_directory.entries(0).unwrap().is_empty());
                assert_eq!(store.staged_lock_evidence_v1().unwrap().counts.total, 0);
            },
        );
    }
}

fn commit_then_prune(
    store: &PrivateSettlementFileSidecarStoreV1,
    fixture: &SidecarFixtureV1,
    receipt: &PrivateSettlementReceiptV1,
) -> Result<(), Error> {
    let sidecar = &fixture.sidecar;
    let digest = sidecar.payload_digest();
    store.store_provisional_unverified_for_tests(
        provisional_material_fixture(fixture),
        sidecar.stored_at_height,
    )?;
    store.promote(sidecar.clone())?;
    let approval = audit_approval(store, fixture, digest, 12);
    store.record_audit_approval(digest, approval.clone(), 12)?;
    let availability = store.durable_availability_evidence(digest)?;
    let verified = validated_private_settlement_leg_for_sidecar_test_v1(
        &sidecar.manifest,
        &sidecar.payload,
        &[approval],
        availability.evidence_digest(),
        12,
    );
    store.stage_verified(digest, verified, 12)?;
    let leg = &receipt.legs[0];
    store.record_prepare_certificate(digest, leg.prepare.clone(), 13)?;
    store.record_commit_certificate(
        digest,
        leg.commit.clone(),
        leg.commit.body.prepared_bundle_digest,
        14,
    )?;
    store.reconcile_terminal_state(digest, Some(receipt), None, receipt.finalized_height)?;
    assert_eq!(
        store.prune(sidecar.payload.availability.body.retention_until_height + 1)?,
        1
    );
    Ok(())
}

fn check_five_reservations(store: &PrivateSettlementFileSidecarStoreV1, digest: Hash) {
    let state = store.state.lock().unwrap();
    let keys = state.index[&digest].reservations.as_ref().unwrap();
    assert_eq!(keys.nullifiers.len(), 2);
    for key in &keys.nullifiers {
        assert_eq!(state.nullifier_reservations.get(key), Some(&digest));
    }
    assert_eq!(keys.output_commitments.len(), 3);
    for key in &keys.output_commitments {
        assert_eq!(state.output_reservations.get(key), Some(&digest));
    }
}

#[test]
fn promote_audit_prepare_certify_finalize_and_prune_survive_every_write_cut() {
    let fixture = sidecar_fixture();
    let digest = fixture.sidecar.payload_digest();
    let receipt = global_receipt_fixture(&fixture);
    // Keep another payment live on the same committed anchor through every durable cut.
    let other = restricted_fixture_from(aps_sidecar_material_fixture_for_payment_v1(
        1,
        0,
        ApsSettlementAccountsV1::with_algorithm(Algorithm::Ed25519),
        iroha_data_model::nexus::PrivateSettlementCapsulePaddingV1::KiB16,
        0x10,
    ));
    let first = &fixture.sidecar.payload.statement;
    let second = &other.sidecar.payload.statement;
    assert_eq!(
        (
            first.route,
            first.pool_id,
            first.anchor_epoch,
            first.anchor_root
        ),
        (
            second.route,
            second.pool_id,
            second.anchor_epoch,
            second.anchor_root
        )
    );
    assert_ne!(first.bundle_id, second.bundle_id);
    let other_digest = other.sidecar.payload_digest();
    every_prefix(
        |root| {
            let provisional = root.join(provisional_file_name_v1(digest));
            let slot = root.join(INVENTORY_DIRECTORY).join("1");
            let record = root.join(sidecar_file_name_v1(digest));
            vec![
                Publish(provisional.clone()),
                Publish(slot.clone()),
                Publish(root.join(INVENTORY_SIZE)),
                Publish(slot.clone()),
                Publish(record.clone()),
                Publish(slot.clone()),
                Remove(provisional),
                Publish(record.clone()),
                Publish(record.clone()),
                Publish(record.clone()),
                Publish(record.clone()),
                Publish(record.clone()),
                Publish(slot),
                Remove(record),
            ]
        },
        |root, completed, events| {
            let store = open_inventory_test_store(root);
            stage_fixture(&store, &other, other_digest);
            let original = store.staged_lock_evidence_v1().unwrap();
            assert_eq!(original.counts.total, 5);
            interrupt(completed, events, || {
                commit_then_prune(&store, &fixture, &receipt)
            });
            drop(store);

            // Inspect the actual durable prefix before restart has a chance to repair it.
            let slot = match completed {
                0 | 1 => None,
                2 | 3 | 13 | 14 => Some(Vacant),
                4 | 5 => Some(Creating(digest)),
                6..=12 => Some(Held(digest)),
                _ => unreachable!(),
            };
            assert_eq!(slot_on_disk(root, 1), slot);
            assert_eq!(
                root.join(provisional_file_name_v1(digest)).exists(),
                (1..=6).contains(&completed)
            );

            let reopened = open_inventory_test_store(root);
            check_five_reservations(&reopened, other_digest);
            let phase = match completed {
                0..=4 | 14 => None,
                5..=7 => Some(Phase::Collecting),
                8 => Some(Phase::Audited),
                9 | 10 => Some(Phase::Prepared),
                11 => Some(Phase::CommitCertified),
                12 | 13 => Some(Phase::Finalized),
                _ => unreachable!(),
            };
            let state = reopened.state.lock().unwrap();
            assert_eq!(state.index.get(&digest).map(|row| row.lifecycle), phase);
            assert_eq!(
                state.provisional_index.contains_key(&digest),
                (1..=4).contains(&completed)
            );
            drop(state);
            if let Some(phase) = phase {
                let record = reopened.read_record_v1(digest).unwrap();
                assert_eq!(record.prepare_certificate.is_some(), completed >= 10);
                assert_eq!(record.commit_certificate.is_some(), completed >= 11);
                let slot = if phase.is_terminal() {
                    Vacant
                } else {
                    Held(digest)
                };
                assert_eq!(slot_on_disk(root, 1), Some(slot));
            }
            if matches!(phase, Some(Phase::Prepared | Phase::CommitCertified)) {
                check_five_reservations(&reopened, digest);
                assert_eq!(reopened.staged_lock_evidence_v1().unwrap().counts.total, 10);
            } else {
                assert_eq!(reopened.staged_lock_evidence_v1().unwrap(), original);
            }
        },
    );
}

#[test]
fn interrupted_promotion_recovery_survives_a_second_cut_at_every_io() {
    let fixture = sidecar_fixture();
    let digest = fixture.sidecar.payload_digest();
    let other = sidecar_fixture_with_threshold_and_ordinal(1, 1);
    let other_digest = other.sidecar.payload_digest();

    // Promotion writes vacant, size, intent, record, Held, then removes the
    // provisional. Interrupt just before each call that leaves a repair.
    for stopped_before in [2, 4, 5, 6] {
        every_prefix(
            |root| {
                let slot = root.join(INVENTORY_DIRECTORY).join("1");
                let mut io = warm_open(root);
                match stopped_before {
                    2 => io.push(Remove(slot)),
                    4 | 5 => io.push(Publish(slot)),
                    6 => {}
                    _ => unreachable!(),
                }
                if stopped_before >= 5 {
                    io.push(Remove(root.join(provisional_file_name_v1(digest))));
                }
                io
            },
            |root, completed, expected| {
                let store = open_inventory_test_store(root);
                stage_fixture(&store, &other, other_digest);
                let original = store.staged_lock_evidence_v1().unwrap();
                store
                    .store_provisional_unverified_for_tests(
                        provisional_material_fixture(&fixture),
                        fixture.sidecar.stored_at_height,
                    )
                    .unwrap();
                let (result, calls) =
                    cut(stopped_before, || store.promote(fixture.sidecar.clone()));
                assert_eq!(result, Err(Error::Backend));
                assert_eq!(calls.len(), stopped_before);
                let staged_name = ".iroha-fs-1-0.tmp";
                store
                    .staging
                    .write_atomic(staged_name, b"unpublished", PublishMode::CreateNew)
                    .unwrap();
                let staged = store.staging.path().join(staged_name);
                drop(store);

                interrupt(completed, expected, || {
                    PrivateSettlementFileSidecarStoreV1::open(root, Default::default())
                });
                let observed = warm_open(root).len();
                assert_eq!(staged.exists(), completed < observed);
                let repaired = completed > observed;
                let expected_slot = match (stopped_before, repaired) {
                    (2, false) | (4, true) => Some(Vacant),
                    (2, true) => None,
                    (4 | 5, false) => Some(Creating(digest)),
                    (5, true) | (6, _) => Some(Held(digest)),
                    _ => unreachable!(),
                };
                assert_eq!(slot_on_disk(root, 1), expected_slot);

                let reopened = open_inventory_test_store(root);
                assert_eq!(reopened.staged_lock_evidence_v1().unwrap(), original);
                check_five_reservations(&reopened, other_digest);
                assert!(!staged.exists());
                let state = reopened.state.lock().unwrap();
                assert_eq!(
                    state.provisional_index.contains_key(&digest),
                    stopped_before < 5
                );
                assert_eq!(
                    state.index.get(&digest).map(|row| row.lifecycle),
                    (stopped_before >= 5).then_some(Phase::Collecting)
                );
            },
        );
    }
}

#[test]
fn a_failed_final_flush_stops_the_store_until_it_is_reopened() {
    let fixture = sidecar_fixture();
    let digest = fixture.sidecar.payload_digest();
    let expiry = fixture.sidecar.manifest.expiry_height + 1;
    let tmp = tempfile::tempdir().unwrap();
    for terminal in [false, true] {
        let root = tmp.path().join(format!("terminal-{terminal}"));
        let store = open_inventory_test_store(&root);
        let run = |store: &PrivateSettlementFileSidecarStoreV1| {
            if terminal {
                store
                    .reconcile_terminal_state(digest, None, None, expiry)
                    .map(|_| ())
            } else {
                store.store(fixture.sidecar.clone()).map(|_| ())
            }
        };
        if terminal {
            stage_fixture(&store, &fixture, digest);
        }
        assert_eq!(
            cut_flush(1, || run(&store)),
            (Err(Error::Backend), 1),
            "terminal {terminal}"
        );
        assert!(store.state.lock().unwrap().poisoned);
        assert_eq!(run(&store), Err(Error::Backend));
        drop(store);

        let reopened = open_inventory_test_store(&root);
        assert!(!reopened.state.lock().unwrap().poisoned);
        assert_eq!(
            reopened.read_record_v1(digest).unwrap().lifecycle,
            if terminal {
                Phase::Expired
            } else {
                Phase::Collecting
            }
        );
        assert_eq!(
            slot_zero(&reopened),
            if terminal { Vacant } else { Held(digest) }
        );
    }
}

#[test]
fn abort_and_height_expiry_survive_each_terminal_write_cut() {
    let fixture = sidecar_fixture();
    let digest = fixture.sidecar.payload_digest();
    let abort = abort_receipt(
        &fixture,
        20,
        PrivateSettlementAbortReasonV1::ParticipantRejected,
    );
    for terminal in [Phase::Aborted, Phase::Expired] {
        every_prefix(
            |root| {
                vec![
                    Publish(root.join(sidecar_file_name_v1(digest))),
                    Publish(root.join(INVENTORY_DIRECTORY).join("0")),
                ]
            },
            |root, completed, events| {
                let store = open_inventory_test_store(root);
                stage_fixture(&store, &fixture, digest);
                let original = store.staged_lock_evidence_v1().unwrap();
                interrupt(completed, events, || {
                    if terminal == Phase::Aborted {
                        store.reconcile_terminal_state(
                            digest,
                            None,
                            Some(&abort),
                            abort.finalized_height,
                        )
                    } else {
                        store.reconcile_terminal_state(
                            digest,
                            None,
                            None,
                            fixture.sidecar.manifest.expiry_height + 1,
                        )
                    }
                });
                drop(store);
                assert_eq!(
                    slot_on_disk(root, 0),
                    Some(if completed < 2 { Held(digest) } else { Vacant })
                );
                let reopened = open_inventory_test_store(root);
                let row = reopened.read_record_v1(digest).unwrap();
                if completed == 0 {
                    assert_eq!(row.lifecycle, Phase::Prepared);
                    assert_eq!(reopened.staged_lock_evidence_v1().unwrap(), original);
                    check_five_reservations(&reopened, digest);
                } else {
                    assert_eq!(row.lifecycle, terminal);
                    assert!(row.terminal_evidence_digest.is_some());
                    assert_eq!(slot_zero(&reopened), Vacant);
                    assert_eq!(reopened.staged_lock_evidence_v1().unwrap().counts.total, 0);
                }
            },
        );
    }
}

#[test]
fn terminal_slot_recovery_survives_each_restart_io_cut() {
    let fixture = sidecar_fixture();
    let digest = fixture.sidecar.payload_digest();
    every_prefix(
        |root| {
            let mut events = warm_open(root);
            events.push(Publish(root.join(INVENTORY_DIRECTORY).join("0")));
            events
        },
        |root, completed, events| {
            let store = open_inventory_test_store(root);
            stage_fixture(&store, &fixture, digest);
            let (result, writes) = cut(2, || {
                store.reconcile_terminal_state(
                    digest,
                    None,
                    None,
                    fixture.sidecar.manifest.expiry_height + 1,
                )
            });
            assert_eq!(result, Err(Error::Backend));
            assert_eq!(writes.len(), 2);
            drop(store);

            interrupt(completed, events, || {
                PrivateSettlementFileSidecarStoreV1::open(root, Default::default())
            });
            assert_eq!(
                slot_on_disk(root, 0),
                Some(if completed == events.len() {
                    Vacant
                } else {
                    Held(digest)
                })
            );
            let reopened = open_inventory_test_store(root);
            assert_eq!(
                reopened.read_record_v1(digest).unwrap().lifecycle,
                Phase::Expired
            );
            assert_eq!(slot_zero(&reopened), Vacant);
            assert_eq!(reopened.staged_lock_evidence_v1().unwrap().counts.total, 0);
        },
    );
}

#[test]
fn provisional_prune_and_vacant_slot_reuse_survive_each_write_cut() {
    let prior = sidecar_fixture();
    let prior_digest = prior.sidecar.payload_digest();
    let next = sidecar_fixture_with_threshold_and_ordinal(1, 1);
    let digest = next.sidecar.payload_digest();
    every_prefix(
        |root| {
            let provisional = root.join(provisional_file_name_v1(digest));
            let slot = root.join(INVENTORY_DIRECTORY).join("0");
            vec![
                Publish(provisional.clone()),
                Remove(provisional),
                Publish(slot.clone()),
                Publish(root.join(sidecar_file_name_v1(digest))),
                Publish(slot),
            ]
        },
        |root, completed, events| {
            let store = open_inventory_test_store(root);
            store.store(prior.sidecar.clone()).unwrap();
            store
                .reconcile_terminal_state(
                    prior_digest,
                    None,
                    None,
                    prior.sidecar.manifest.expiry_height + 1,
                )
                .unwrap();
            store
                .prune(
                    prior
                        .sidecar
                        .payload
                        .availability
                        .body
                        .retention_until_height
                        + 1,
                )
                .unwrap();
            assert_eq!(slot_zero(&store), Vacant);
            interrupt(completed, events, || {
                store.store_provisional_unverified_for_tests(
                    provisional_material_fixture(&next),
                    next.sidecar.stored_at_height,
                )?;
                assert_eq!(
                    store.prune(
                        next.sidecar
                            .payload
                            .availability
                            .body
                            .retention_until_height
                            + 1
                    )?,
                    1
                );
                store.store(next.sidecar.clone())
            });
            drop(store);
            let reopened = open_inventory_test_store(root);
            assert_eq!(reopened.inventory_directory.entries(1).unwrap(), ["0"]);
            assert_eq!(
                slot_zero(&reopened),
                if completed >= 4 { Held(digest) } else { Vacant }
            );
            let state = reopened.state.lock().unwrap();
            assert_eq!(
                state.provisional_index.contains_key(&digest),
                completed == 1
            );
            assert_eq!(
                state.index.get(&digest).map(|row| row.lifecycle),
                (completed >= 4).then_some(Phase::Collecting)
            );
        },
    );
}
