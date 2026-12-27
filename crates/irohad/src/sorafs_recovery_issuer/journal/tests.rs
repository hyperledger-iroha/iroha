//! Local custody tests using signed single-spare orders. These observations confer no finality.

use super::*;
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    isi::sorafs::IssueReplicationOrder,
    sorafs::pin_registry::ReplicationOrderId,
    transaction::{FeePaymentIntent, TransactionBuilder},
};
use iroha_fs::PublishMode;
use sorafs_manifest::capacity::{
    CapacityMetadataEntry, REPLICATION_ORDER_VERSION_V1, ReplicationAssignmentV1,
    ReplicationOrderSlaV1, ReplicationOrderV1,
};

fn fixture() -> (tempfile::TempDir, PrivateDirectory, Scope, Attempt) {
    let temp = tempfile::tempdir().unwrap();
    let root = PrivateDirectory::open_or_create(temp.path().join("recovery")).unwrap();
    let key = KeyPair::try_from_seed(vec![69; 32], Algorithm::Ed25519).unwrap();
    let scope = Scope {
        network: NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
            b"recovery journal test",
        ))),
        authority: AccountId::new(key.public_key().clone()),
        manifest: [23; 32],
        provider: [42; 32],
    };
    let ticket = "REP-RECOVERY-1";
    let order = ReplicationOrderV1 {
        version: REPLICATION_ORDER_VERSION_V1,
        order_id: ReplicationOrderV1::recovery_id(&scope.manifest, ticket),
        manifest_cid: sorafs_manifest::canonical_manifest_root_cid([9; 32]),
        manifest_digest: scope.manifest,
        chunking_profile: "sorafs.sf1@1.0.0".into(),
        target_replicas: 1,
        assignments: vec![ReplicationAssignmentV1 {
            provider_id: [7; 32],
            slice_gib: 1,
            lane: None,
        }],
        issued_at: 1_700_000_000,
        deadline_at: 1_700_000_300,
        sla: ReplicationOrderSlaV1 {
            ingest_deadline_secs: 300,
            min_availability_percent_milli: 99_000,
            min_por_success_percent_milli: 98_000,
        },
        metadata: vec![CapacityMetadataEntry {
            key: "sorafs.repair_ticket".into(),
            value: ticket.into(),
        }],
    };
    order.validate().unwrap();
    let issue = IssueReplicationOrder::new(
        ReplicationOrderId::new(order.order_id),
        norito::encode_canonical(&order).unwrap(),
        order.issued_at,
        order.deadline_at,
    );
    let transaction = TransactionBuilder::new(
        scope.network,
        scope.authority.clone(),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([issue])
    .try_sign(key.private_key())
    .unwrap();
    let attempt = Attempt {
        ticket_id: ticket.into(),
        planned_at_unix_ms: order.issued_at * 1_000 + 87,
        height: 17,
        block_hash: [3; 32],
        transaction,
    };
    (temp, root, scope, attempt)
}

#[test]
fn sole_dispatch_survives_restart_before_queue_and_before_receipt() {
    let (_temp, root, scope, attempt) = fixture();
    let slot = Slot::open(root.path(), &scope).unwrap();
    assert!(Slot::open(root.path(), &scope).is_err(), "exclusive lock");
    assert!(slot.read().unwrap().is_none());
    assert!(slot.mark_dispatch(&attempt).is_err());
    slot.store(&attempt).unwrap();
    slot.store(&attempt).unwrap();
    assert!(slot.mark_applied(&attempt, 18, [4; 32]).is_err());
    drop(slot);

    let slot = Slot::open(root.path(), &scope).unwrap();
    let recovered = slot.read().unwrap().unwrap();
    assert_eq!(recovered, attempt);
    assert_eq!(
        recovered.transaction.encode_wire_v1().unwrap(),
        attempt.transaction.encode_wire_v1().unwrap()
    );
    assert!(!slot.dispatched(&attempt).unwrap());
    assert!(slot.mark_dispatch(&attempt).unwrap());
    drop(slot); // The caller may or may not have reached the queue.

    let slot = Slot::open(root.path(), &scope).unwrap();
    assert!(slot.dispatched(&attempt).unwrap());
    assert!(!slot.mark_dispatch(&attempt).unwrap());
    assert!(slot.application(&attempt).unwrap().is_none());
    assert!(slot.mark_applied(&attempt, 17, [4; 32]).is_err());
    assert!(slot.mark_applied(&attempt, 18, [0; 32]).is_err());
    slot.mark_applied(&attempt, 18, [4; 32]).unwrap();
    drop(slot);

    let slot = Slot::open(root.path(), &scope).unwrap();
    assert_eq!(
        slot.application(&attempt).unwrap(),
        Some(RepairFinalizedCursorV1 {
            height: 18,
            block_hash: [4; 32]
        })
    );
    slot.mark_applied(&attempt, 18, [4; 32]).unwrap();
    assert!(slot.mark_applied(&attempt, 18, [5; 32]).is_err());
    assert!(!slot.mark_dispatch(&attempt).unwrap());
    assert_eq!(root.entries(1).unwrap().len(), 1);
}

#[test]
fn attempts_cannot_rotate_ticket_or_planning_cut_within_one_replica_slot() {
    let (_temp, root, scope, attempt) = fixture();
    let slot = Slot::open(root.path(), &scope).unwrap();
    slot.store(&attempt).unwrap();
    for different in [
        Attempt {
            ticket_id: "REP-SECOND".into(),
            ..attempt.clone()
        },
        Attempt {
            planned_at_unix_ms: attempt.planned_at_unix_ms + 1,
            ..attempt.clone()
        },
        Attempt {
            block_hash: [11; 32],
            ..attempt.clone()
        },
    ] {
        assert!(slot.store(&different).is_err());
        assert!(slot.mark_dispatch(&different).is_err());
        assert!(slot.application(&different).is_err());
    }
    assert_eq!(slot.read().unwrap(), Some(attempt.clone()));
    assert!(slot.mark_dispatch(&attempt).unwrap());
    let other = Scope {
        provider: [99; 32],
        ..scope.clone()
    };
    let second = Slot::open(root.path(), &other).unwrap();
    assert!(second.read().unwrap().is_none());
    second
        .journal
        .write_operation(&slot.operation(&attempt).unwrap())
        .unwrap();
    assert!(second.read().is_err(), "copied operation crossed scopes");
    drop(second);
    assert!(Slot::open(root.path(), &other).is_err());
    let foreign = Scope {
        network: NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(b"other"))),
        ..scope
    };
    let other = Slot::open(root.path(), &foreign).unwrap();
    assert!(other.store(&attempt).is_err());
    assert!(other.read().unwrap().is_none());
}

#[test]
fn copied_journal_cannot_migrate_or_lose_its_signed_original() {
    let (temp, root, scope, attempt) = fixture();
    let missing = temp.path().join("missing");
    assert!(Slot::open(&missing, &scope).is_err());
    assert!(!missing.exists());
    let slot = Slot::open(root.path(), &scope).unwrap();
    slot.store(&attempt).unwrap();
    assert!(slot.mark_dispatch(&attempt).unwrap());
    let name = slot.journal.path().file_name().unwrap();
    let original = root.open_child(name).unwrap();
    let other = PrivateDirectory::open_or_create(temp.path().join("other")).unwrap();
    let copy = other.create_child(name).unwrap();
    for file in original.entries(5).unwrap() {
        #[cfg(windows)]
        if file == "lock" {
            // The journal holds a writable, exclusively locked handle. Verify
            // the exact empty contents through the same metadata access as
            // Slot::open_under, without releasing custody to read the copy.
            let lock = original.open_read(&file).unwrap();
            assert_eq!(lock.metadata().unwrap().len(), 0);
            copy.write_atomic(&file, &[], PublishMode::CreateNew)
                .unwrap();
            continue;
        }
        let bytes = original.read(&file, 512 * 1024).unwrap();
        copy.write_atomic(&file, &bytes, PublishMode::CreateNew)
            .unwrap();
    }
    assert!(Slot::open(other.path(), &scope).is_err());
    original
        .write_atomic("operation.json", b"{}", PublishMode::Replace)
        .unwrap();
    assert!(slot.mark_dispatch(&attempt).is_err());
    drop(slot);
    assert!(Slot::open(root.path(), &scope).is_err());
}

#[test]
fn a_held_slot_cannot_reissue_after_a_marker_disappears() {
    let (_temp, root, scope, attempt) = fixture();
    let slot = Slot::open(root.path(), &scope).unwrap();
    slot.store(&attempt).unwrap();
    assert!(slot.mark_dispatch(&attempt).unwrap());
    std::fs::remove_file(slot.journal.path().join("submission.json")).unwrap();
    assert!(slot.mark_dispatch(&attempt).is_err());
    assert!(slot.read().is_err());
}

#[cfg(unix)]
#[test]
fn displaced_root_blocks_held_slot_and_fresh_dispatch_until_original_returns() {
    let (temp, root, scope, attempt) = fixture();
    let slot = Slot::open_under(&root, &scope).unwrap();
    slot.store(&attempt).unwrap();
    let displaced = temp.path().join("displaced");
    std::fs::rename(root.path(), &displaced).unwrap();
    assert!(slot.read().is_err());
    assert!(slot.mark_dispatch(&attempt).is_err());
    let replacement = PrivateDirectory::open_or_create(root.path()).unwrap();
    assert!(slot.mark_dispatch(&attempt).is_err());
    assert!(Slot::open_under(&root, &scope).is_err());
    assert!(replacement.entries(1).unwrap().is_empty());
    drop(replacement);
    std::fs::remove_dir(root.path()).unwrap();
    std::fs::rename(&displaced, root.path()).unwrap();
    assert!(slot.mark_dispatch(&attempt).unwrap());
    std::fs::rename(root.path(), &displaced).unwrap();
    assert!(slot.mark_applied(&attempt, 18, [4; 32]).is_err());
    std::fs::rename(&displaced, root.path()).unwrap();
    assert!(!slot.mark_dispatch(&attempt).unwrap());
    assert!(slot.application(&attempt).unwrap().is_none());
}

#[cfg(windows)]
#[test]
fn held_slot_pins_its_original_root_against_rename() {
    let (temp, root, scope, attempt) = fixture();
    let slot = Slot::open_under(&root, &scope).unwrap();
    slot.store(&attempt).unwrap();
    let path = root.path().to_owned();
    drop(root);
    assert!(std::fs::rename(path, temp.path().join("displaced")).is_err());
    assert!(slot.mark_dispatch(&attempt).unwrap());
    assert!(!slot.mark_dispatch(&attempt).unwrap());
}

#[test]
fn exposure_and_receipts_must_commit_to_the_exact_original() {
    let (_temp, root, scope, attempt) = fixture();
    for invalidate_submission in [true, false] {
        let mut distinct = scope.clone();
        distinct.provider[0] = u8::from(invalidate_submission);
        let slot = Slot::open(root.path(), &distinct).unwrap();
        slot.store(&attempt).unwrap();
        if invalidate_submission {
            let mut other = slot.operation(&attempt).unwrap();
            other.planned_at_unix_ms += 1;
            assert!(slot.journal.record_submission(&other).unwrap());
        } else {
            assert!(slot.mark_dispatch(&attempt).unwrap());
            slot.journal
                .write_applied_evidence(&Applied {
                    operation: [9; 32],
                    height: 18,
                    block_hash: [4; 32],
                })
                .unwrap();
        }
        assert!(slot.mark_dispatch(&attempt).is_err());
        drop(slot);
        assert!(Slot::open(root.path(), &distinct).is_err());
    }
}

#[test]
fn corrupted_or_out_of_order_evidence_never_enables_dispatch() {
    let (_temp, root, scope, attempt) = fixture();
    for (index, name) in [
        "unexpected.json",
        "payload.json",
        "retired.json",
        "submission.json",
        "applied.json",
        "operation.json",
    ]
    .into_iter()
    .enumerate()
    {
        let mut scope = scope.clone();
        scope.provider[0] = u8::try_from(index).unwrap();
        let slot = Slot::open(root.path(), &scope).unwrap();
        let directory = root
            .open_child(slot.journal.path().file_name().unwrap())
            .unwrap();
        if name == "operation.json" {
            let mut record = slot.operation(&attempt).unwrap();
            record.wire.push_str("00");
            slot.journal.write_operation(&record).unwrap();
        } else if name == "applied.json" {
            slot.store(&attempt).unwrap();
            slot.journal
                .write_applied_evidence(&Applied {
                    operation: slot.operation(&attempt).unwrap().commitment,
                    height: 18,
                    block_hash: [4; 32],
                })
                .unwrap();
        } else {
            directory
                .write_atomic(name, b"true", PublishMode::CreateNew)
                .unwrap();
        }
        assert!(slot.read().is_err(), "{name}");
        assert!(slot.store(&attempt).is_err(), "{name}");
        drop(slot);
        assert!(Slot::open(root.path(), &scope).is_err(), "{name}");
    }
}

#[test]
fn a_successor_is_bound_to_the_exact_attempt_it_replaces() {
    let (_temp, root, scope, attempt) = fixture();
    let mut attempts = Attempts::open(&root, &scope).unwrap();
    assert!(attempts.succeed(&root).is_err(), "nothing to replace");
    attempts.current().store(&attempt).unwrap();
    assert!(attempts.current().mark_dispatch(&attempt).unwrap());
    let next = attempts.succeed(&root).unwrap();
    assert!(next.read().unwrap().is_none());
    assert!(next.mark_dispatch(&attempt).is_err());
    // Holding the chain excludes another issuer from every attempt in it.
    assert!(Attempts::open(&root, &scope).is_err());
    drop(attempts);

    // A crash between publication and signing leaves the empty successor current.
    let attempts = Attempts::open(&root, &scope).unwrap();
    assert_eq!(attempts.count(), 2);
    assert!(attempts.current().read().unwrap().is_none());
    attempts.current().store(&attempt).unwrap();
    assert!(!attempts.current().dispatched(&attempt).unwrap());
    assert!(attempts.slots[0].dispatched(&attempt).unwrap());
    let first = attempts.slots[0].journal.path().to_path_buf();
    drop(attempts);

    // Losing or substituting the replaced attempt breaks the chain closed.
    let bytes = std::fs::read(first.join("operation.json")).unwrap();
    std::fs::remove_file(first.join("submission.json")).unwrap();
    std::fs::remove_file(first.join("operation.json")).unwrap();
    assert!(Attempts::open(&root, &scope).is_err());
    let directory = root.open_child(first.file_name().unwrap()).unwrap();
    directory
        .write_atomic("operation.json", &bytes, PublishMode::CreateNew)
        .unwrap();
    assert_eq!(Attempts::open(&root, &scope).unwrap().count(), 2);
}

#[test]
fn a_copy_has_a_finite_chain_of_attempts() {
    let (_temp, root, scope, attempt) = fixture();
    let mut attempts = Attempts::open(&root, &scope).unwrap();
    for count in 1..usize::from(MAX_ATTEMPTS) {
        assert_eq!(attempts.count(), count);
        assert!(!attempts.exhausted());
        attempts.current().store(&attempt).unwrap();
        attempts.succeed(&root).unwrap();
    }
    attempts.current().store(&attempt).unwrap();
    assert!(attempts.exhausted());
    assert!(attempts.succeed(&root).is_err());
    drop(attempts);
    let attempts = Attempts::open(&root, &scope).unwrap();
    assert_eq!(attempts.count(), usize::from(MAX_ATTEMPTS));
    assert!(attempts.exhausted());
}
