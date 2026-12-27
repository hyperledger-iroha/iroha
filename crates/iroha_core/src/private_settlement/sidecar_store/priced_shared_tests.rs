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
use iroha_data_model::{
    nexus::{PrivateSettlementPhaseV1, priced_phase_body_v1},
    privacy::PrivacyRootV1,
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

/// The priced leg's reservation keys for the ordinary leg's pool and anchor.
fn ordinary_keys_v1(verified: &ValidatedPrivateSettlementLegV1) -> PricedVerifiedLegKeysV1 {
    PricedVerifiedLegKeysV1::from(verified.delta())
}

/// Disjoint keys under the same note pool anchor as `keys`.
fn disjoint_keys_v1(keys: &PricedVerifiedLegKeysV1, tag: u8) -> PricedVerifiedLegKeysV1 {
    PricedVerifiedLegKeysV1 {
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
    let (evidence, shared, audits) = priced_evidence_v1();
    let tmp = tempfile::tempdir().expect("tempdir");

    // A priced leg and an ordinary leg on the same anchor can both stage
    // when they have no nullifier or output in common, also across a restart.
    let root = tmp.path().join("live");
    let store = open_default(&root);
    let (digest, verified) = audited_ordinary_v1(&store, &fixture);
    let keys = ordinary_keys_v1(&verified());
    let live = priced_leg_v1(
        &evidence,
        &shared,
        0,
        disjoint_keys_v1(&keys, 0x40),
        10,
        STAGE_HEIGHT,
    );
    retain_payment_v1(&store, &evidence, &audits, live.leg_ordinal()).unwrap();
    store
        .stage_priced_prepare_v1(&shared, &live)
        .expect("stage the priced leg");
    drop(store);
    let store = open_default(&root);
    store
        .stage_verified(digest, verified(), STAGE_HEIGHT)
        .expect("a common anchor is not a reservation");
    drop(store);

    // A shared nullifier still excludes an ordinary leg even when its
    // anchor is different, before and after reopening the priced store.
    let root = tmp.path().join("nullifier");
    let store = open_default(&root);
    let (digest, verified) = audited_ordinary_v1(&store, &fixture);
    let mut one_nullifier = disjoint_keys_v1(&keys, 0x50);
    one_nullifier.nullifiers[1] = keys.nullifiers[0];
    one_nullifier.anchor_root = PrivacyRootV1::new([0x50; 32]);
    let live = priced_leg_v1(&evidence, &shared, 1, one_nullifier, 10, STAGE_HEIGHT);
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
        anchor_epoch: 7,
        anchor_root: PrivacyRootV1::new([0x31; 32]),
        nullifiers: Vec::new(),
        output_commitments: Vec::new(),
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

/// Use the actual leg template and key set; the store only verifies custody
/// commitments. Three valid signatures authorize the journal transition test.
fn priced_journal_fixture_v1() -> (
    PricedEvidenceV1,
    [AuditLegV1; 2],
    PricedVerifiedLegV1,
    iroha_data_model::nexus::PricedPhaseCertificateV1,
) {
    let (fixture, evidence, audits) = exchange_with_proofs(ExchangeProofsV1::CustodyOnly);
    let material = &evidence.manifest.intent.material;
    let verified = priced_leg_v1(
        &evidence,
        &evidence.shared(),
        0,
        PricedVerifiedLegKeysV1::from(&evidence.deltas[0]),
        material.authority_context_height,
        material.expiry_height,
    );
    let authority = fixture.authority(&fixture.market, 0);
    let certificate = fixture.certify(*verified.prepare_body(), &authority, [0, 1, 2]);
    (evidence, audits, verified, certificate)
}

#[test]
fn reconciliation_page_keeps_priced_only_retention_active() {
    let (evidence, _, audits) = priced_evidence_v1();
    let tmp = tempfile::tempdir().expect("tempdir");
    let store = open_default(&tmp.path().join("priced-only"));
    retain_payment_v1(&store, &evidence, &audits, 0).expect("retain priced leg");
    let page = store.reconciliation_page(None, 1).expect("priced page");
    assert!(page.candidates.is_empty());
    assert!(!page.store_empty);
}

#[test]
fn priced_inventory_refuses_missing_untracked_and_rolled_back_records() {
    use crate::private_swap::committee_tests::three_proof_tests::with_missing_record;

    let (evidence, audits, leg, certificate) = priced_journal_fixture_v1();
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

#[test]
fn priced_inventory_detects_complete_loss_and_requires_exact_repair() {
    let (evidence, audits, verified, certificate) = priced_journal_fixture_v1();
    let shared = evidence.shared();
    let bundle = verified.bundle_id();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("recipient");
    let donor = open_default(&tmp.path().join("donor"));
    let recipient = open_default(&root);
    for store in [&donor, &recipient] {
        retain_payment_v1(store, &evidence, &audits, 0).unwrap();
        store.stage_priced_prepare_v1(&shared, &verified).unwrap();
    }
    let repair = || {
        PrivateSettlementFileSidecarStoreV1::repair_priced_custody_from_v1(&root, &donor, bundle, 0)
    };
    assert_eq!(repair(), Err(StoreError::StoreAlreadyOpen));
    recipient
        .record_priced_registration_v1(&verified, &certificate)
        .unwrap();
    let deadline = recipient
        .priced_material_v1(bundle.0, 0)
        .unwrap()
        .0
        .local
        .retention_until_height;
    drop(recipient);
    let directory = root.join(PRICED_DIRECTORY_V1);
    fs::rename(&directory, tmp.path().join("original")).unwrap();
    assert_eq!(
        PrivateSettlementFileSidecarStoreV1::open(&root, Default::default()).unwrap_err(),
        StoreError::Corrupt
    );
    // A donor whose APQ1 predates registration cannot replace this vote.
    assert!(repair().is_err());
    assert!(!directory.exists());
    donor
        .record_priced_registration_v1(&verified, &certificate)
        .unwrap();
    assert_eq!(repair(), Ok(3));
    assert_eq!(repair(), Ok(0));
    for file in fs::read_dir(&directory).unwrap() {
        let entry = file.unwrap();
        assert_eq!(
            fs::read(entry.path()).unwrap(),
            fs::read(tmp.path().join("original").join(entry.file_name())).unwrap()
        );
    }
    let reopened = open_default(&root);
    assert_eq!(
        reopened.staged_priced_prepare_v1(bundle.0, 0),
        Ok(Some(verified))
    );
    assert_eq!(
        reopened.priced_shared_evidence_v1(shared.digest().unwrap()),
        Ok(Some(shared))
    );
    assert_eq!(reopened.prune(deadline), Ok(0));
    assert_eq!(reopened.prune(deadline + 1), Ok(1));
    drop(reopened);
    assert_eq!(repair(), Err(StoreError::InvalidTransition));
    assert_eq!(open_default(&root).prune(deadline + 1), Ok(0));
}

#[test]
fn priced_repair_refuses_conflicting_material_and_preserves_present_files() {
    let (evidence, shared, audits) = priced_evidence_v1();
    let bundle = evidence.manifest.intent.bundle_id;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("recipient");
    let donor = open_default(&tmp.path().join("donor"));
    let recipient = open_default(&root);
    for store in [&donor, &recipient] {
        retain_payment_v1(store, &evidence, &audits, 0).unwrap();
    }
    let repair = || {
        PrivateSettlementFileSidecarStoreV1::repair_priced_custody_from_v1(&root, &donor, bundle, 0)
    };
    // No matching inventory slot exists for the other leg.
    drop(recipient);
    assert_eq!(
        PrivateSettlementFileSidecarStoreV1::repair_priced_custody_from_v1(
            &root, &donor, bundle, 1
        ),
        Err(StoreError::InvalidTransition)
    );
    let directory = root.join(PRICED_DIRECTORY_V1);
    let record = |extension: &str| {
        fs::read_dir(&directory)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.extension().is_some_and(|ext| ext == extension))
            .unwrap()
    };
    let local = record("apl1");
    let common = record("apw1");
    fs::remove_file(&common).unwrap();
    assert_eq!(repair(), Ok(1));
    fs::remove_file(&local).unwrap();
    assert_eq!(repair(), Ok(1));
    assert_eq!(
        open_default(&root).priced_shared_evidence_v1(shared.digest().unwrap()),
        Ok(Some(shared))
    );
    fs::remove_file(&common).unwrap();
    fs::write(&local, b"different retained material").unwrap();
    assert_eq!(repair(), Err(StoreError::Corrupt));
    assert_eq!(fs::read(&local).unwrap(), b"different retained material");
    assert!(!common.exists());
}

#[test]
fn priced_journal_recovers_each_create_stage_certify_and_prune_cut() {
    use super::super::fault_tests::cut;
    let (evidence, audits, verified, certificate) = priced_journal_fixture_v1();
    let shared = evidence.shared();
    let bundle = verified.bundle_id();
    let tmp = tempfile::tempdir().unwrap();
    // One cut per actual mutation, including inventory slot growth and
    // replacement. Stop only after observing one uncut completion.
    for step in 0..4 {
        for at in 1.. {
            assert!(at < 32);
            let root = tmp.path().join(format!("step-{step}-cut-{at}"));
            let store = open_default(&root);
            let run = |store: &PrivateSettlementFileSidecarStoreV1, operation| match operation {
                0 => retain_payment_v1(store, &evidence, &audits, 0),
                1 => store.stage_priced_prepare_v1(&shared, &verified),
                2 => store.record_priced_registration_v1(&verified, &certificate),
                3 => store.prune(u64::MAX).map(|_| ()),
                _ => unreachable!(),
            };
            for prior in 0..step {
                run(&store, prior).unwrap();
            }
            let (result, events) = cut(at, || run(&store, step));
            let completed = result.is_ok();
            assert_eq!(completed, events.len() < at);
            drop(store);
            let recovered = open_default(&root);
            // The only legal outcomes of an interrupted rename or unlink
            // are the old and new states of that exact record. Inspect
            // recovery before a retry can hide an untracked or lost file.
            let completed_events = &events[..events.len().min(at - 1)];
            let touched = |extension: &str| {
                use super::super::fault_tests::Event;
                completed_events.iter().any(|event| match event {
                    Event::Publish(path) | Event::Remove(path) => {
                        path.extension().is_some_and(|ext| ext == extension)
                    }
                    _ => false,
                })
            };
            let held = if step == 0 {
                touched("apl1")
            } else {
                !touched("apl1")
            };
            let staged = match step {
                0 => false,
                1 => touched("apq1"),
                2 => true,
                _ => !touched("apq1"),
            };
            let registered = staged && (step == 3 || (step == 2 && touched("apq1")));
            assert_eq!(recovered.priced_material_v1(bundle.0, 0).is_ok(), held);
            assert_eq!(
                recovered
                    .staged_priced_prepare_v1(bundle.0, 0)
                    .unwrap()
                    .as_ref(),
                staged.then_some(&verified)
            );
            assert_eq!(
                recovered.unbound_leg_count_v1(evidence.manifest.intent.material.sponsor()),
                usize::from(held && !registered)
            );
            run(&recovered, step).unwrap();
            if step < 3 {
                recovered.priced_material_v1(bundle.0, 0).unwrap();
                assert_eq!(
                    recovered
                        .staged_priced_prepare_v1(bundle.0, 0)
                        .unwrap()
                        .is_some(),
                    step >= 1
                );
            }
            assert_eq!(recovered.prune(u64::MAX), Ok(usize::from(step < 3)));
            drop(recovered);
            assert_eq!(open_default(&root).prune(u64::MAX), Ok(0));
            if completed {
                break;
            }
        }
    }
}

#[test]
fn each_priced_transition_flushes_once_and_a_failed_flush_stops_the_store() {
    use super::super::fault_tests::cut_flush;
    let (evidence, audits, verified, certificate) = priced_journal_fixture_v1();
    let shared = evidence.shared();
    let bundle = verified.bundle_id();
    let tmp = tempfile::tempdir().unwrap();
    for step in 0..4 {
        for fails in [false, true] {
            let root = tmp.path().join(format!("step-{step}-{fails}"));
            let store = open_default(&root);
            let run = |store: &PrivateSettlementFileSidecarStoreV1, operation| match operation {
                0 => retain_payment_v1(store, &evidence, &audits, 0),
                1 => store.stage_priced_prepare_v1(&shared, &verified),
                2 => store.record_priced_registration_v1(&verified, &certificate),
                3 => store.prune(u64::MAX).map(|_| ()),
                _ => unreachable!(),
            };
            for prior in 0..step {
                run(&store, prior).unwrap();
            }
            let (result, flushes) = cut_flush(if fails { 1 } else { 2 }, || run(&store, step));
            assert_eq!(flushes, 1, "step {step}");
            if !fails {
                result.unwrap();
                continue;
            }
            // Every write was issued, but none is known durable: nothing may be signed over
            // them until a reopen has read back what the disk kept.
            assert_eq!(result, Err(StoreError::Backend));
            for operation in 0..4 {
                assert_eq!(run(&store, operation), Err(StoreError::Backend));
            }
            drop(store);
            let recovered = open_default(&root);
            assert_eq!(
                recovered.priced_material_v1(bundle.0, 0).is_ok(),
                step < 3,
                "step {step}"
            );
            run(&recovered, step).unwrap();
        }
    }
}

#[test]
fn live_priced_commitments_refuse_inventory_loss_before_a_retry() {
    let (evidence, _, audits) = priced_evidence_v1();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("active");
    let store = open_default(&root);
    retain_payment_v1(&store, &evidence, &audits, 0).unwrap();
    let id = evidence.manifest.intent.bundle_id;
    fs::remove_file(root.join(INVENTORY_DIRECTORY).join("0")).unwrap();
    assert_eq!(store.priced_material_v1(id.0, 0), Err(StoreError::Corrupt));
    assert_eq!(
        retain_payment_v1(&store, &evidence, &audits, 0),
        Err(StoreError::Corrupt)
    );
    drop(store);
    assert_eq!(
        PrivateSettlementFileSidecarStoreV1::open(&root, Default::default()).unwrap_err(),
        StoreError::Corrupt
    );
}
