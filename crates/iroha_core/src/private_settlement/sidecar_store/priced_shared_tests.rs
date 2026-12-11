// Ordinary and priced custody in one store: both admission paths apply one
// record count and byte total, and staged legs of both kinds hold their keys
// against each other, also across a restart.

use crate::private_settlement::state::ValidatedPrivateSettlementLegV1;
use crate::private_swap::{
    apx1_tests::shape_apx1_market_v1,
    committee::{PricedSharedEvidenceV1, PricedVerifiedLegKeysV1, PricedVerifiedLegV1},
    committee_tests::PricedEvidenceV1,
    tests::priced_fixture_with_market,
};
use iroha_data_model::nexus::{PrivateSettlementPhaseV1, priced_phase_body_v1};

use PrivateSettlementSidecarStoreErrorV1 as StoreError;

/// Height at which the ordinary leg is audited and staged.
const STAGE_HEIGHT: u64 = 12;

/// A priced swap whose APX1 wire is a placeholder: the store addresses and
/// bounds the shared object but never verifies it.
fn priced_evidence_v1() -> (PricedEvidenceV1, PricedSharedEvidenceV1) {
    let fixture = priced_fixture_with_market(false, shape_apx1_market_v1);
    let evidence = PricedEvidenceV1::build(&fixture, &fixture.ledger, |_, _| vec![0xA5; 4096]);
    let shared = evidence.shared();
    (evidence, shared)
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
        Hash::new([b'L', ordinal]),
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

#[test]
fn a_priced_leg_holds_its_keys_against_ordinary_staging_until_it_expires_also_after_reopen() {
    let fixture = sidecar_fixture();
    let (evidence, shared) = priced_evidence_v1();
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
    let (evidence, shared) = priced_evidence_v1();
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
    let (evidence, shared) = priced_evidence_v1();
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
    // The shared object and the staged leg.
    let priced = (priced_shared_record_len_v1(&shared) + priced_staged_record_len_v1(&leg)) as u64;
    let tmp = tempfile::tempdir().expect("tempdir");

    // Priced first: the ordinary upload counts the priced records and bytes.
    let root = tmp.path().join("priced-first");
    open_default(&root)
        .stage_priced_prepare_v1(&shared, &leg)
        .expect("stage the priced leg");
    for (records, bytes) in [(3, ordinary + priced - 1), (2, ordinary + priced)] {
        assert_eq!(
            open_with(&root, records, bytes)
                .store_provisional_unverified_for_tests(material.clone(), stored_at)
                .map(|_| ()),
            Err(StoreError::CapacityExceeded),
            "{records} records, {bytes} bytes"
        );
    }
    open_with(&root, 3, ordinary + priced)
        .store_provisional_unverified_for_tests(material.clone(), stored_at)
        .expect("exactly at the shared bounds");

    // Ordinary first: the priced leg counts the ordinary record and the
    // growth reserve of a live ordinary record.
    let root = tmp.path().join("ordinary-first");
    open_default(&root)
        .store_provisional_unverified_for_tests(material.clone(), stored_at)
        .expect("store the ordinary record");
    for (records, bytes) in [(3, ordinary + priced - 1), (2, ordinary + priced)] {
        assert_eq!(
            open_with(&root, records, bytes).stage_priced_prepare_v1(&shared, &leg),
            Err(StoreError::CapacityExceeded),
            "{records} records, {bytes} bytes"
        );
    }
    let store = open_with(&root, 3, ordinary + priced);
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
        store.stage_priced_prepare_v1(&shared, &other),
        Err(StoreError::CapacityExceeded)
    );
    // An exact retry of the staged leg writes nothing and is not refused.
    store
        .stage_priced_prepare_v1(&shared, &leg)
        .expect("an exact retry");

    // An upload admitted for proof verification but not yet written holds
    // its share, reserve included, until it is published or dropped.
    let root = tmp.path().join("pending");
    let store = open_with(&root, 3, ordinary + priced - 1);
    let pending = store
        .admit_provisional_unverified_for_tests(material.clone(), stored_at)
        .expect("admit the upload");
    assert_eq!(
        store.stage_priced_prepare_v1(&shared, &leg),
        Err(StoreError::CapacityExceeded)
    );
    drop(pending);
    store
        .stage_priced_prepare_v1(&shared, &leg)
        .expect("the dropped upload returned its share");
    assert_eq!(
        store
            .store_provisional_unverified_for_tests(material, stored_at)
            .map(|_| ()),
        Err(StoreError::CapacityExceeded)
    );
}
