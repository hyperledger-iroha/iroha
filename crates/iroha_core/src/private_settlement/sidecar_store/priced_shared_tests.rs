// Ordinary and priced custody in one store: both admission paths apply one
// record count and byte total, and staged legs of both kinds hold their keys
// against each other, also across a restart.

use crate::private_settlement::{
    sidecar_store::priced::tests::priced_local_and_reserve_bytes_v1,
    state::ValidatedPrivateSettlementLegV1,
};
use crate::private_swap::{
    committee::{PricedSharedEvidenceV1, PricedVerifiedLegKeysV1, PricedVerifiedLegV1},
    committee_tests::{
        PricedEvidenceV1,
        three_proof_tests::{AuditLegV1, ExchangeProofsV1, exchange_with_proofs, fixture_upload},
    },
};
use iroha_data_model::nexus::{
    PricedPhaseCertificateV1, PrivateSettlementPhaseV1, priced_phase_body_v1,
};

use PrivateSettlementSidecarStoreErrorV1 as StoreError;

/// Height at which the ordinary leg is audited and staged.
const STAGE_HEIGHT: u64 = 12;

/// A priced swap whose APX1 wire is a placeholder: the store addresses and
/// bounds the shared object but never verifies it.
fn priced_evidence_v1() -> (PricedEvidenceV1, PricedSharedEvidenceV1, [AuditLegV1; 2]) {
    let (_, evidence, audits) = exchange_with_proofs(ExchangeProofsV1::CustodyOnly);
    let shared = evidence.shared();
    (evidence, shared, audits)
}

/// Hold the actual capsule and policy even when a lock test selects synthetic keys.
fn retain_payment_v1(
    store: &PrivateSettlementFileSidecarStoreV1,
    evidence: &PricedEvidenceV1,
    audits: &[AuditLegV1; 2],
    ordinal: u8,
) -> Result<(), StoreError> {
    let index = usize::from(ordinal);
    let request = evidence.request(index);
    let (upload, body) = fixture_upload(&request, &audits[index]);
    store.retain_priced_material_v1(&upload, body)
}

/// A verified priced leg `ordinal` of `evidence` over `keys`, verified at
/// `verified_at` and settleable through `expiry`.
fn priced_leg_v1(
    evidence: &PricedEvidenceV1,
    shared: &PricedSharedEvidenceV1,
    ordinal: u8,
    keys: PricedVerifiedLegKeysV1,
    verified_at: u64,
    expiry: u64,
) -> PricedVerifiedLegV1 {
    let mut body = priced_phase_body_v1(
        &evidence.manifest,
        &evidence.authorities,
        usize::from(ordinal),
        PrivateSettlementPhaseV1::Prepare,
        None,
    )
    .expect("Prepare body");
    body.route = keys.route;
    body.authority_context_height = verified_at;
    body.expiry_height = expiry;
    let leg = PricedVerifiedLegV1::from_parts_for_store_tests_v1(
        body,
        shared.digest().expect("shared evidence digest"),
        evidence
            .request(usize::from(ordinal))
            .local
            .digest()
            .unwrap(),
        keys,
        verified_at,
    );
    assert!(leg.is_well_formed());
    leg
}

/// The keys of the ordinary leg `verified`: a priced leg over them takes the
/// same parent head, nullifiers and output commitments of the same note pool.
fn ordinary_keys_v1(verified: &ValidatedPrivateSettlementLegV1) -> PricedVerifiedLegKeysV1 {
    let (parent_epoch, parent_root) = verified.parent_head();
    PricedVerifiedLegKeysV1 {
        route: verified.delta().route,
        pool_id: verified.pool_id(),
        parent_epoch,
        parent_root,
        nullifiers: verified.nullifiers().to_vec(),
        output_commitments: verified.output_commitments().to_vec(),
        successor_epoch: parent_epoch + 1,
        successor_root: PrivacyRootV1::new([0x5A; 32]),
    }
}

/// Keys of the same note pool that share nothing with `keys`.
fn disjoint_keys_v1(keys: &PricedVerifiedLegKeysV1, tag: u8) -> PricedVerifiedLegKeysV1 {
    PricedVerifiedLegKeysV1 {
        parent_root: PrivacyRootV1::new([tag; 32]),
        nullifiers: vec![
            PrivacyNullifierV1::new([tag ^ 0x11; 32]),
            PrivacyNullifierV1::new([tag ^ 0x12; 32]),
        ],
        output_commitments: vec![
            PrivacyCommitmentV1::new([tag ^ 0x21; 32]),
            PrivacyCommitmentV1::new([tag ^ 0x22; 32]),
            PrivacyCommitmentV1::new([tag ^ 0x23; 32]),
        ],
        ..keys.clone()
    }
}

/// The ordinary record of `fixture`, stored, promoted and audit-approved in
/// `store`; returns its digest and a fresh verified leg that stages it.
fn audited_ordinary_v1(
    store: &PrivateSettlementFileSidecarStoreV1,
    fixture: &SidecarFixtureV1,
) -> (Hash, impl Fn() -> ValidatedPrivateSettlementLegV1 + use<>) {
    let sidecar = fixture.sidecar.clone();
    let digest = sidecar.payload_digest();
    store
        .store_provisional_unverified_for_tests(
            provisional_material_fixture(fixture),
            sidecar.stored_at_height,
        )
        .expect("store the provisional record");
    store.promote(sidecar.clone()).expect("promote");
    let approval = audit_approval(store, fixture, digest, STAGE_HEIGHT);
    store
        .record_audit_approval(digest, approval.clone(), STAGE_HEIGHT)
        .expect("record the audit approval");
    let availability = store
        .durable_availability_evidence(digest)
        .expect("availability evidence")
        .evidence_digest();
    let verified = move || {
        validated_private_settlement_leg_for_sidecar_test_v1(
            &sidecar.manifest,
            &sidecar.payload,
            std::slice::from_ref(&approval),
            availability,
            STAGE_HEIGHT,
        )
    };
    (digest, verified)
}

fn open_with(
    root: &Path,
    max_records: usize,
    max_total_bytes: u64,
) -> PrivateSettlementFileSidecarStoreV1 {
    PrivateSettlementFileSidecarStoreV1::open(
        root,
        PrivateSettlementSidecarStoreConfigV1::new(max_records, max_total_bytes).expect("config"),
    )
    .expect("open the store")
}

fn open_default(root: &Path) -> PrivateSettlementFileSidecarStoreV1 {
    PrivateSettlementFileSidecarStoreV1::open(
        root,
        PrivateSettlementSidecarStoreConfigV1::default(),
    )
    .expect("open the store")
}

/// Use the exchange's own keys and a three-member Prepare certificate. The
/// custody fixture omits expensive proof generation, as the journal never verifies it.
fn priced_inventory_fixture() -> (
    PricedEvidenceV1,
    [AuditLegV1; 2],
    PricedVerifiedLegV1,
    PricedPhaseCertificateV1,
) {
    let (fixture, evidence, audits) = exchange_with_proofs(ExchangeProofsV1::CustodyOnly);
    let terms = &evidence.manifest.intent.material;
    let leg = priced_leg_v1(
        &evidence,
        &evidence.shared(),
        0,
        (&evidence.deltas[0]).into(),
        terms.authority_context_height,
        terms.expiry_height,
    );
    let certificate = fixture.certify(
        *leg.prepare_body(),
        &fixture.authority(&fixture.market, 0),
        [0, 1, 2],
    );
    (evidence, audits, leg, certificate)
}

#[test]
fn priced_inventory_refuses_missing_untracked_and_rolled_back_records() {
    use crate::private_swap::committee_tests::three_proof_tests::with_missing_record;

    let (evidence, audits, leg, certificate) = priced_inventory_fixture();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("sidecar");
    let refuses = || {
        assert_eq!(
            PrivateSettlementFileSidecarStoreV1::open(&root, Default::default()).unwrap_err(),
            StoreError::Corrupt
        );
    };
    let store = open_default(&root);
    retain_payment_v1(&store, &evidence, &audits, 0).unwrap();
    let slot = slot_zero(&store);
    assert_ne!(slot, SidecarInventorySlotV1::Vacant);
    drop(store);

    // An availability promise is already live before any Prepare exists.
    with_missing_record(tmp.path(), "apl1", refuses);
    let directory = root.join(PRICED_DIRECTORY_V1);
    let displaced = tmp.path().join("displaced");
    fs::rename(&directory, &displaced).unwrap();
    refuses();
    fs::rename(&displaced, &directory).unwrap();

    let store = open_default(&root);
    publish_test_slot(
        &store,
        "0",
        SidecarInventorySlotV1::Vacant,
        PublishMode::Replace,
    );
    drop(store);
    refuses();
    fs::write(
        root.join(".inventory/0"),
        norito::encode_canonical(&slot).unwrap(),
    )
    .unwrap();

    // A canonical payment for the same leg with a different retention promise
    // must not replace the original even before the stage pins its digest.
    let request = evidence.request(0);
    let (upload, mut changed) = fixture_upload(&request, &audits[0]);
    changed.local.retention_until_height += 1;
    let other = tmp.path().join("other");
    open_default(&other)
        .retain_priced_material_v1(&upload, changed)
        .unwrap();
    let file = |extension: &str| {
        fs::read_dir(&directory)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.extension().is_some_and(|ext| ext == extension))
            .unwrap()
    };
    let local = file("apl1");
    let original = fs::read(&local).unwrap();
    let replacement = other
        .join(PRICED_DIRECTORY_V1)
        .join(local.file_name().unwrap());
    fs::write(&local, fs::read(replacement).unwrap()).unwrap();
    refuses();
    fs::write(&local, original).unwrap();

    let store = open_default(&root);
    store
        .stage_priced_prepare_v1(&evidence.shared(), &leg)
        .unwrap();
    drop(store);
    with_missing_record(tmp.path(), "apq1", refuses);
    let stage = file("apq1");
    let unregistered = fs::read(&stage).unwrap();
    open_default(&root)
        .record_priced_registration_v1(&leg, &certificate)
        .unwrap();
    let sponsor = evidence.manifest.intent.material.sponsor();
    assert_eq!(open_default(&root).unbound_leg_count_v1(sponsor), 0);
    with_missing_record(tmp.path(), "apq1", refuses);
    assert_ne!(fs::read(&stage).unwrap(), unregistered);
    fs::write(&stage, unregistered).unwrap();
    refuses();
}

/// Replay the same authorized deletion from a fresh root for every failure
/// during restart, including after removing just the staged result.
fn check_priced_deletion_recovery(
    parent: &Path,
    register: impl Fn(&PrivateSettlementFileSidecarStoreV1) -> Result<(), StoreError>,
    deadline: u64,
    prune_calls: &[fault_tests::Event],
) {
    use fault_tests::{Event, cut};

    let before_unlink = 1 + prune_calls
        .iter()
        .position(|event| {
            matches!(event, Event::Remove(path) if path.extension().is_some_and(|ext| ext == "apq1"))
        })
        .expect("prune removes the staged record");
    for at in 1.. {
        let root = parent.join(format!("restart-{at}"));
        let store = open_default(&root);
        register(&store).unwrap();
        let (result, _) = cut(before_unlink, || store.prune(deadline + 1));
        assert_eq!(result, Err(StoreError::Backend));
        drop(store);

        let (interrupted, calls) = cut(at, || {
            PrivateSettlementFileSidecarStoreV1::open(&root, Default::default())
        });
        let complete = calls.len() < at;
        if complete {
            drop(interrupted.unwrap());
        } else {
            assert!(matches!(
                interrupted,
                Err(StoreError::Backend | StoreError::Corrupt)
            ));
        }
        let store = open_default(&root);
        assert_eq!(slot_zero(&store), SidecarInventorySlotV1::Vacant);
        assert_eq!(store.accounting_v1(), SidecarAccountingV1::default());
        assert_eq!(store.prune(deadline + 1), Ok(0));
        assert_eq!(
            fs::read_dir(root.join(PRICED_DIRECTORY_V1))
                .unwrap()
                .count(),
            0
        );
        if complete {
            break;
        }
    }
}

#[test]
fn priced_inventory_reopens_after_every_custody_and_prune_io_cut() {
    use fault_tests::{Event, cut};

    let (evidence, audits, leg, certificate) = priced_inventory_fixture();
    let request = evidence.request(0);
    let (upload, body) = fixture_upload(&request, &audits[0]);
    let deadline = body.local.retention_until_height;
    let sponsor = evidence.manifest.intent.material.sponsor();
    let bundle = leg.bundle_id().0;
    let register = |store: &PrivateSettlementFileSidecarStoreV1| {
        store.retain_priced_material_v1(&upload, body)?;
        store.stage_priced_prepare_v1(&request.shared, &leg)?;
        store.record_priced_registration_v1(&leg, &certificate)
    };
    let tmp = tempfile::tempdir().unwrap();
    let probe = open_default(&tmp.path().join("probe"));
    let (registered, writes) = cut(usize::MAX, || register(&probe));
    registered.unwrap();
    assert_eq!(probe.prune(deadline), Ok(0));
    let (pruned, removals) = cut(usize::MAX, || probe.prune(deadline + 1));
    assert_eq!(pruned, Ok(1));
    assert_eq!(slot_zero(&probe), SidecarInventorySlotV1::Vacant);
    drop(probe);
    check_priced_deletion_recovery(tmp.path(), register, deadline, &removals);

    // The failure occurs before the selected operation. Only earlier calls
    // reached the filesystem. The first durable prune intent authorizes
    // recovery to finish deleting this leg even if both files still exist.
    let total = writes.len() + removals.len();
    for completed in 0..=total {
        let root = tmp.path().join(format!("cut-{completed}"));
        let store = open_default(&root);
        let (result, calls) = cut(completed + 1, || {
            register(&store)?;
            store.prune(deadline + 1)
        });
        drop(store);
        if completed == total {
            assert_eq!(result, Ok(1));
        } else {
            assert!(matches!(
                result,
                Err(StoreError::Backend | StoreError::Corrupt)
            ));
        }
        let published = |extension: &str| {
            calls[..completed]
                .iter()
                .filter(|event| match event {
                    Event::Publish(path) => path.extension().is_some_and(|ext| ext == extension),
                    _ => false,
                })
                .count()
        };
        let deleting = calls[..completed]
            .iter()
            .skip(writes.len())
            .any(|event| matches!(event, Event::Publish(path) if path.ends_with(".inventory/0")));
        let held = published("apl1") == 1 && !deleting;
        let stages = published("apq1");
        let reopened = open_default(&root);
        let payment = reopened.priced_material_v1(bundle, 0);
        if held {
            assert_eq!(payment, Ok((body, leg.local_leg_digest())));
            assert_eq!(
                reopened.priced_shared_evidence_v1(body.shared_evidence_digest),
                Ok(Some(request.shared.clone()))
            );
        } else {
            assert_eq!(payment, Err(StoreError::InvalidTransition));
        }
        assert_eq!(
            reopened
                .staged_priced_prepare_v1(bundle, 0)
                .unwrap()
                .as_ref(),
            (held && stages > 0).then_some(&leg),
            "after {completed} calls"
        );
        assert_eq!(
            reopened.unbound_leg_count_v1(sponsor),
            usize::from(held && stages < 2)
        );
        assert_eq!(reopened.prune(deadline + 1), Ok(usize::from(held)));
        assert!(
            reopened
                .priced_shared_evidence_v1(body.shared_evidence_digest)
                .unwrap()
                .is_none()
        );
        drop(reopened);

        // A repaired slot can be reused without extending the inventory.
        let store = open_default(&root);
        register(&store).unwrap();
        assert_eq!(store.inventory_directory.entries(1).unwrap(), ["0"]);
        assert_eq!(store.unbound_leg_count_v1(sponsor), 0);
    }
}

#[test]
fn a_priced_leg_holds_its_keys_against_ordinary_staging_until_it_expires_also_after_reopen() {
    let fixture = sidecar_fixture();
    let (evidence, shared, audits) = priced_evidence_v1();
    let tmp = tempfile::tempdir().expect("tempdir");

    // A priced leg settleable at the staging height holds the parent head:
    // the ordinary leg is refused, before and after a restart.
    let root = tmp.path().join("live");
    let store = open_default(&root);
    let (digest, verified) = audited_ordinary_v1(&store, &fixture);
    let keys = ordinary_keys_v1(&verified());
    let head_only = PricedVerifiedLegKeysV1 {
        nullifiers: disjoint_keys_v1(&keys, 0x40).nullifiers,
        output_commitments: disjoint_keys_v1(&keys, 0x40).output_commitments,
        ..keys.clone()
    };
    let live = priced_leg_v1(&evidence, &shared, 0, head_only, 10, STAGE_HEIGHT);
    retain_payment_v1(&store, &evidence, &audits, live.leg_ordinal()).unwrap();
    store
        .stage_priced_prepare_v1(&shared, &live)
        .expect("stage the priced leg");
    assert_eq!(
        store.stage_verified(digest, verified(), STAGE_HEIGHT),
        Err(StoreError::Conflict)
    );
    drop(store);
    let store = open_default(&root);
    assert_eq!(
        store.stage_verified(digest, verified(), STAGE_HEIGHT),
        Err(StoreError::Conflict)
    );
    drop(store);

    // A shared nullifier alone holds it as well.
    let root = tmp.path().join("nullifier");
    let store = open_default(&root);
    let (digest, verified) = audited_ordinary_v1(&store, &fixture);
    let mut one_nullifier = disjoint_keys_v1(&keys, 0x50);
    one_nullifier.nullifiers[1] = keys.nullifiers[0];
    let live = priced_leg_v1(&evidence, &shared, 1, one_nullifier, 10, STAGE_HEIGHT + 5);
    retain_payment_v1(&store, &evidence, &audits, live.leg_ordinal()).unwrap();
    store
        .stage_priced_prepare_v1(&shared, &live)
        .expect("stage the priced leg");
    assert_eq!(
        store.stage_verified(digest, verified(), STAGE_HEIGHT),
        Err(StoreError::Conflict)
    );
    drop(store);

    // A priced leg that expired before the staging height holds nothing.
    let root = tmp.path().join("expired");
    let store = open_default(&root);
    let (digest, verified) = audited_ordinary_v1(&store, &fixture);
    let expired = priced_leg_v1(&evidence, &shared, 0, keys.clone(), 10, STAGE_HEIGHT - 1);
    retain_payment_v1(&store, &evidence, &audits, expired.leg_ordinal()).unwrap();
    store
        .stage_priced_prepare_v1(&shared, &expired)
        .expect("stage the priced leg");
    drop(store);
    let store = open_default(&root);
    store
        .stage_verified(digest, verified(), STAGE_HEIGHT)
        .expect("an expired priced leg holds no key");
    assert_eq!(
        store
            .public_status(digest, STAGE_HEIGHT)
            .expect("status")
            .lifecycle,
        PrivateSettlementSidecarLifecycleV1::Prepared
    );
}

#[test]
fn a_staged_ordinary_leg_holds_its_keys_against_priced_staging_also_after_reopen() {
    let fixture = sidecar_fixture();
    let (evidence, shared, audits) = priced_evidence_v1();
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().join("store");
    let store = open_default(&root);
    let (digest, verified) = audited_ordinary_v1(&store, &fixture);
    let keys = ordinary_keys_v1(&verified());
    store
        .stage_verified(digest, verified(), STAGE_HEIGHT)
        .expect("stage the ordinary leg");

    let mut one_output = disjoint_keys_v1(&keys, 0x60);
    one_output.output_commitments[2] = keys.output_commitments[0];
    let held = priced_leg_v1(
        &evidence,
        &shared,
        0,
        one_output,
        STAGE_HEIGHT,
        STAGE_HEIGHT + 5,
    );
    retain_payment_v1(&store, &evidence, &audits, held.leg_ordinal()).unwrap();
    assert_eq!(
        store.stage_priced_prepare_v1(&shared, &held),
        Err(StoreError::Conflict)
    );
    drop(store);
    let store = open_default(&root);
    assert_eq!(
        store.stage_priced_prepare_v1(&shared, &held),
        Err(StoreError::Conflict)
    );
    let free = priced_leg_v1(
        &evidence,
        &shared,
        0,
        disjoint_keys_v1(&keys, 0x70),
        STAGE_HEIGHT,
        STAGE_HEIGHT + 5,
    );
    store
        .stage_priced_prepare_v1(&shared, &free)
        .expect("disjoint keys of the same pool are free");
}

#[test]
fn ordinary_and_priced_custody_share_one_capacity_total_in_both_orders() {
    let fixture = sidecar_fixture();
    let material = provisional_material_fixture(&fixture);
    let stored_at = fixture.sidecar.stored_at_height;
    // An ordinary upload's frame plus its growth reserve.
    let ordinary =
        private_settlement_empty_store_admission_bytes_for_tests_v1(&material, stored_at);
    let (evidence, shared, audits) = priced_evidence_v1();
    let keys = PricedVerifiedLegKeysV1 {
        route: fixture.sidecar.payload.statement.route,
        pool_id: fixture.sidecar.payload.statement.pool_id,
        parent_epoch: 7,
        parent_root: PrivacyRootV1::new([0x31; 32]),
        nullifiers: Vec::new(),
        output_commitments: Vec::new(),
        successor_epoch: 8,
        successor_root: PrivacyRootV1::new([0x32; 32]),
    };
    let leg = priced_leg_v1(
        &evidence,
        &shared,
        0,
        disjoint_keys_v1(&keys, 0x80),
        STAGE_HEIGHT,
        STAGE_HEIGHT + 5,
    );
    let tmp = tempfile::tempdir().expect("tempdir");
    let retain = |store: &PrivateSettlementFileSidecarStoreV1| {
        retain_payment_v1(store, &evidence, &audits, leg.leg_ordinal())
    };

    // Priced first. Even on reopen, the ordinary upload must leave room
    // for the entire Prepare slot behind the two retained objects.
    let root = tmp.path().join("priced-first");
    retain(&open_default(&root)).unwrap();
    let (local, reserve) = priced_local_and_reserve_bytes_v1(&root, &leg);
    let pair = local + u64::try_from(priced_shared_record_len_v1(&shared)).unwrap();
    let reserved = pair + reserve;
    let priced = pair + u64::try_from(priced_staged_record_len_v1(&leg)).unwrap();
    assert!(priced < reserved);
    assert_eq!(
        open_with(&root, 4, ordinary + reserved - 1)
            .store_provisional_unverified_for_tests(material.clone(), stored_at)
            .map(|_| ()),
        Err(StoreError::CapacityExceeded)
    );
    // Lowering capacity cannot prevent a promised Prepare. Once staged,
    // the exact APQ1 frame replaces the larger admission reserve.
    open_with(&root, 2, pair)
        .stage_priced_prepare_v1(&shared, &leg)
        .expect("consume the reserved Prepare slot");
    for (records, bytes) in [(4, ordinary + priced - 1), (3, ordinary + priced)] {
        assert_eq!(
            open_with(&root, records, bytes)
                .store_provisional_unverified_for_tests(material.clone(), stored_at)
                .map(|_| ()),
            Err(StoreError::CapacityExceeded),
            "{records} records, {bytes} bytes"
        );
    }
    open_with(&root, 4, ordinary + priced)
        .store_provisional_unverified_for_tests(material.clone(), stored_at)
        .expect("exactly at the shared bounds");

    // Ordinary first: the priced leg counts the ordinary record and the
    // growth reserve of a live ordinary record.
    let root = tmp.path().join("ordinary-first");
    open_default(&root)
        .store_provisional_unverified_for_tests(material.clone(), stored_at)
        .expect("store the ordinary record");
    for (records, bytes) in [(4, ordinary + reserved - 1), (3, ordinary + reserved)] {
        assert_eq!(
            retain(&open_with(&root, records, bytes)),
            Err(StoreError::CapacityExceeded),
            "{records} records, {bytes} bytes"
        );
    }
    let store = open_with(&root, 4, ordinary + reserved);
    retain(&store).expect("admit at the shared record and byte bounds");
    store
        .stage_priced_prepare_v1(&shared, &leg)
        .expect("exactly at the shared bounds");
    // The store is full: nothing more of either kind enters.
    let other = priced_leg_v1(
        &evidence,
        &shared,
        1,
        disjoint_keys_v1(&keys, 0x90),
        STAGE_HEIGHT,
        STAGE_HEIGHT + 5,
    );
    assert_eq!(
        retain_payment_v1(&store, &evidence, &audits, other.leg_ordinal()),
        Err(StoreError::CapacityExceeded)
    );
    assert_eq!(
        store.stage_priced_prepare_v1(&shared, &other),
        Err(StoreError::InvalidTransition)
    );
    // An exact retry of the staged leg writes nothing and is not refused.
    store
        .stage_priced_prepare_v1(&shared, &leg)
        .expect("an exact retry");

    // An upload admitted for proof verification but not yet written holds
    // its share, reserve included, until it is published or dropped.
    let root = tmp.path().join("pending");
    let store = open_with(&root, 4, ordinary + priced - 1);
    let pending = store
        .admit_provisional_unverified_for_tests(material.clone(), stored_at)
        .expect("admit the upload");
    assert_eq!(retain(&store), Err(StoreError::CapacityExceeded));
    drop(pending);
    retain(&store).expect("the dropped upload returned its share");
    store
        .stage_priced_prepare_v1(&shared, &leg)
        .expect("the dropped upload returned its share");
    assert_eq!(
        store
            .store_provisional_unverified_for_tests(material.clone(), stored_at)
            .map(|_| ()),
        Err(StoreError::CapacityExceeded)
    );

    // The reverse order spends precisely the same pending capacity.
    let root = tmp.path().join("pending-priced");
    let store = open_with(&root, 4, ordinary + reserved - 1);
    let request = evidence.request(0);
    let (upload, body) = fixture_upload(&request, &audits[0]);
    let pending = store.admit_priced_material_v1(&upload, body).unwrap();
    assert_eq!(
        store
            .store_provisional_unverified_for_tests(material.clone(), stored_at)
            .map(|_| ()),
        Err(StoreError::CapacityExceeded)
    );
    drop(pending);
    store
        .store_provisional_unverified_for_tests(material, stored_at)
        .expect("dropping the priced upload releases the slot and both objects");
}
