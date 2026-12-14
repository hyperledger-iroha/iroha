// Admission quota, growth reserve and reclamation tests for the sidecar store.
// Included into `sidecar_store::tests`, so every private store item is in scope.

fn quota_test_sponsor_v1(seed: u8) -> AccountId {
    AccountId::new(
        KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
            .public_key()
            .clone(),
    )
}

fn empty_quota_test_state_v1() -> SidecarStoreStateV1 {
    SidecarStoreStateV1 {
        inventory: InventoryIndex::default(),
        index: BTreeMap::new(),
        by_leg: BTreeMap::new(),
        provisional_index: BTreeMap::new(),
        provisional_by_leg: BTreeMap::new(),
        pool_reservations: BTreeMap::new(),
        nullifier_reservations: BTreeMap::new(),
        output_reservations: BTreeMap::new(),
        pending: BTreeMap::new(),
        next_pending_ticket: 0,
        canonical_bytes: 0,
        accounting: SidecarAccountingV1::default(),
        priced: PricedCustodyIndexV1::default(),
        poisoned: false,
    }
}

fn certified_record_len_v1(fixture: &SidecarFixtureV1) -> u64 {
    norito::encode_canonical(&DurablePrivateSettlementSidecarV1::new(
        fixture.sidecar.clone(),
    ))
    .expect("canonical certified record")
    .len() as u64
}

#[test]
fn sidecar_store_config_sponsor_quota_is_closed_and_defaults_fit_the_totals() {
    let config = PrivateSettlementSidecarStoreConfigV1::default();
    assert_eq!(
        config.max_unbound_records_per_sponsor(),
        PRIVATE_SETTLEMENT_SIDECAR_DEFAULT_MAX_UNBOUND_RECORDS_PER_SPONSOR_V1
    );
    assert_eq!(
        config.max_unbound_bytes_per_sponsor(),
        PRIVATE_SETTLEMENT_SIDECAR_DEFAULT_MAX_UNBOUND_BYTES_PER_SPONSOR_V1
    );
    assert!(config.max_unbound_records_per_sponsor() <= config.max_records());
    assert!(config.max_unbound_bytes_per_sponsor() <= config.max_total_bytes());
    let unbounded = PrivateSettlementSidecarStoreConfigV1::new(7, 9).expect("bounded config");
    assert_eq!(unbounded.max_unbound_records_per_sponsor(), 7);
    assert_eq!(unbounded.max_unbound_bytes_per_sponsor(), 9);
    assert_eq!(
        unbounded.with_sponsor_quota(0, 1),
        Err(PrivateSettlementSidecarStoreErrorV1::ConfigurationInvalid)
    );
    assert_eq!(
        unbounded.with_sponsor_quota(1, 0),
        Err(PrivateSettlementSidecarStoreErrorV1::ConfigurationInvalid)
    );
    let narrowed = unbounded.with_sponsor_quota(2, 3).expect("narrowed quota");
    assert_eq!(narrowed.max_records(), 7);
    assert_eq!(narrowed.max_total_bytes(), 9);
    assert_eq!(narrowed.max_unbound_records_per_sponsor(), 2);
    assert_eq!(narrowed.max_unbound_bytes_per_sponsor(), 3);
}

#[test]
fn sidecar_sponsor_quotas_are_isolated_per_sponsor_and_ignore_bound_material() {
    let sponsor_a = quota_test_sponsor_v1(0xA1);
    let sponsor_b = quota_test_sponsor_v1(0xB2);
    let config = PrivateSettlementSidecarStoreConfigV1::new(16, 1 << 30)
        .and_then(|config| config.with_sponsor_quota(1, 15))
        .expect("quota config");
    let mut state = empty_quota_test_state_v1();

    state
        .accounting
        .charge(&sponsor_a, true, true, 10)
        .expect("charge sponsor a");
    assert_eq!(
        admit_new_record_v1(&state, config, &sponsor_a, 1),
        Err(PrivateSettlementSidecarStoreErrorV1::SponsorQuotaExceeded)
    );
    admit_new_record_v1(&state, config, &sponsor_b, 15)
        .expect("another sponsor keeps its whole quota");
    assert_eq!(
        admit_new_record_v1(&state, config, &sponsor_b, 16),
        Err(PrivateSettlementSidecarStoreErrorV1::SponsorQuotaExceeded)
    );

    // Bound (prepared or finalized) material never counts against a quota.
    state
        .accounting
        .charge(&sponsor_b, false, true, 1_000)
        .expect("charge bound material");
    admit_new_record_v1(&state, config, &sponsor_b, 15)
        .expect("bound material leaves the quota free");

    // The byte dimension binds independently of the record dimension.
    let bytes_config = config.with_sponsor_quota(8, 15).expect("byte quota");
    admit_new_record_v1(&state, bytes_config, &sponsor_a, 5).expect("exactly at the byte quota");
    assert_eq!(
        admit_new_record_v1(&state, bytes_config, &sponsor_a, 6),
        Err(PrivateSettlementSidecarStoreErrorV1::SponsorQuotaExceeded)
    );

    state
        .accounting
        .release(&sponsor_a, true, true, 10)
        .expect("release sponsor a");
    state
        .accounting
        .release(&sponsor_b, false, true, 1_000)
        .expect("release bound material");
    assert_eq!(state.accounting, SidecarAccountingV1::default());
    assert_eq!(
        state.accounting.release(&sponsor_a, true, true, 10),
        Err(PrivateSettlementSidecarStoreErrorV1::Corrupt),
        "releasing material that was never charged is corruption"
    );
}

#[test]
fn sidecar_admission_holds_one_growth_reserve_per_live_record() {
    let sponsor = quota_test_sponsor_v1(0xC3);
    let reserve = PRIVATE_SETTLEMENT_SIDECAR_GROWTH_RESERVE_BYTES_V1;
    let config =
        PrivateSettlementSidecarStoreConfigV1::new(16, 100 + 2 * reserve).expect("reserve config");
    let mut state = empty_quota_test_state_v1();
    assert_eq!(
        admit_new_record_v1(&state, config, &sponsor, 0),
        Err(PrivateSettlementSidecarStoreErrorV1::CapacityExceeded)
    );
    assert_eq!(
        admit_new_record_v1(
            &state,
            PrivateSettlementSidecarStoreConfigV1::default(),
            &sponsor,
            PRIVATE_SETTLEMENT_SIDECAR_MAX_ADMITTED_RECORD_BYTES_V1 + 1,
        ),
        Err(PrivateSettlementSidecarStoreErrorV1::CapacityExceeded)
    );
    admit_new_record_v1(
        &state,
        PrivateSettlementSidecarStoreConfigV1::default(),
        &sponsor,
        PRIVATE_SETTLEMENT_SIDECAR_MAX_ADMITTED_RECORD_BYTES_V1,
    )
    .expect("largest admissible record");

    admit_new_record_v1(&state, config, &sponsor, 100 + reserve).expect("one record, one reserve");
    state.canonical_bytes = 60;
    state
        .accounting
        .charge(&sponsor, true, true, 60)
        .expect("one live record");
    // 60 retained + 40 new + two reserves is exactly the total.
    admit_new_record_v1(&state, config, &sponsor, 40).expect("exactly at the total");
    assert_eq!(
        admit_new_record_v1(&state, config, &sponsor, 41),
        Err(PrivateSettlementSidecarStoreErrorV1::CapacityExceeded)
    );
    // A terminal record no longer holds a reserve.
    state
        .accounting
        .release(&sponsor, true, true, 60)
        .expect("leave live set");
    state
        .accounting
        .charge(&sponsor, true, false, 60)
        .expect("terminal record");
    admit_new_record_v1(&state, config, &sponsor, 40 + reserve)
        .expect("terminal record frees its reserve");
}

#[test]
fn sidecar_sponsor_quota_refuses_unbound_uploads_and_survives_restart() {
    let first = sidecar_fixture_with_threshold_and_ordinal(1, 0);
    let second = sidecar_fixture_with_threshold_and_ordinal(1, 1);
    let sponsor = first.sidecar.manifest.sponsor().clone();
    assert_eq!(second.sidecar.manifest.sponsor(), &sponsor);
    let config = PrivateSettlementSidecarStoreConfigV1::default()
        .with_sponsor_quota(
            1,
            PRIVATE_SETTLEMENT_SIDECAR_DEFAULT_MAX_UNBOUND_BYTES_PER_SPONSOR_V1,
        )
        .expect("one-record sponsor quota");
    let temp = tempfile::tempdir().expect("temporary parent");
    let root = temp.path().join("sponsor-quota");
    let store = PrivateSettlementFileSidecarStoreV1::open(&root, config).expect("store");
    let first_material = provisional_material_fixture(&first);
    assert_eq!(
        store.store_provisional_unverified_for_tests(first_material.clone(), 11),
        Ok(PrivateSettlementSidecarStoreOutcomeV1::Stored)
    );
    let charged = store.accounting_v1();
    let usage = charged.unbound(&sponsor);
    assert_eq!(usage.records, 1);
    assert!(usage.bytes > 0);
    assert_eq!(charged.live_records, 1);
    assert_eq!(
        store.store_provisional_unverified_for_tests(provisional_material_fixture(&second), 11),
        Err(PrivateSettlementSidecarStoreErrorV1::SponsorQuotaExceeded)
    );
    assert_eq!(
        store.store_provisional_unverified_for_tests(first_material.clone(), 12),
        Ok(PrivateSettlementSidecarStoreOutcomeV1::AlreadyStored),
        "an exact retry stays idempotent at the quota"
    );
    assert_eq!(store.accounting_v1(), charged);
    drop(store);

    let reopened = PrivateSettlementFileSidecarStoreV1::open(&root, config).expect("reopen");
    assert_eq!(reopened.accounting_v1(), charged);
    assert_eq!(
        reopened.store_provisional_unverified_for_tests(provisional_material_fixture(&second), 12),
        Err(PrivateSettlementSidecarStoreErrorV1::SponsorQuotaExceeded)
    );
}

#[test]
fn sidecar_quota_is_returned_by_a_prepare_certificate_not_a_local_vote_across_restart() {
    let first = sidecar_fixture_with_threshold_and_ordinal(1, 0);
    let second = sidecar_fixture_with_threshold_and_ordinal(1, 1);
    let sponsor = first.sidecar.manifest.sponsor().clone();
    let first_digest = first.sidecar.payload_digest();
    let config = PrivateSettlementSidecarStoreConfigV1::default()
        .with_sponsor_quota(
            1,
            PRIVATE_SETTLEMENT_SIDECAR_DEFAULT_MAX_UNBOUND_BYTES_PER_SPONSOR_V1,
        )
        .expect("one-record sponsor quota");
    let temp = tempfile::tempdir().expect("temporary parent");
    let root = temp.path().join("prepare-binding");
    let store = PrivateSettlementFileSidecarStoreV1::open(&root, config).expect("store");
    store
        .store(first.sidecar.clone())
        .expect("collecting record");
    assert_eq!(store.accounting_v1().unbound(&sponsor).records, 1);
    assert_eq!(
        store.store(second.sidecar.clone()),
        Err(PrivateSettlementSidecarStoreErrorV1::SponsorQuotaExceeded)
    );
    // Staging the verified leg is what this node does before returning its
    // own Prepare vote. One vote is not a certificate: the charge stays.
    stage_fixture(&store, &first, first_digest);
    let voted = store.accounting_v1();
    assert_eq!(voted.unbound(&sponsor).records, 1);
    assert_eq!(
        store.store(second.sidecar.clone()),
        Err(PrivateSettlementSidecarStoreErrorV1::SponsorQuotaExceeded),
        "a local Prepare vote does not return the sponsor quota"
    );
    drop(store);
    let store = PrivateSettlementFileSidecarStoreV1::open(&root, config).expect("reopen voted");
    assert_eq!(store.accounting_v1(), voted);

    // The persisted, verified Prepare certificate ends the charge.
    store
        .record_prepare_certificate(
            first_digest,
            phase_certificate(
                &first,
                PrivateSettlementPhaseV1::Prepare,
                private_settlement_reserved_prepared_bundle_digest_v1(),
            ),
            13,
        )
        .expect("durable Prepare QC");
    let prepared = store.accounting_v1();
    assert_eq!(prepared.unbound(&sponsor), SidecarUsageV1::default());
    assert_eq!(
        prepared.live_records, 1,
        "prepared material keeps its reserve"
    );
    assert_eq!(
        store.store(second.sidecar.clone()),
        Ok(PrivateSettlementSidecarStoreOutcomeV1::Stored)
    );
    let mixed = store.accounting_v1();
    assert_eq!(mixed.unbound(&sponsor).records, 1);
    assert_eq!(mixed.live_records, 2);
    drop(store);

    let reopened = PrivateSettlementFileSidecarStoreV1::open(&root, config).expect("reopen");
    assert_eq!(reopened.accounting_v1(), mixed);
}

#[test]
fn sidecar_signed_uploads_keep_their_retention_after_expiry_then_return_capacity() {
    let first = sidecar_fixture_with_threshold_and_ordinal(1, 0);
    let second = sidecar_fixture_with_threshold_and_ordinal(1, 1);
    let sponsor = first.sidecar.manifest.sponsor().clone();
    let expiry = first.sidecar.manifest.expiry_height;
    let retention = first
        .sidecar
        .payload
        .availability
        .body
        .retention_until_height;
    assert!(expiry < retention);
    let config = PrivateSettlementSidecarStoreConfigV1::default()
        .with_sponsor_quota(
            2,
            PRIVATE_SETTLEMENT_SIDECAR_DEFAULT_MAX_UNBOUND_BYTES_PER_SPONSOR_V1,
        )
        .expect("two-record sponsor quota");
    let temp = tempfile::tempdir().expect("temporary parent");
    let root = temp.path().join("expiry-reclamation");
    let store = PrivateSettlementFileSidecarStoreV1::open(&root, config).expect("store");

    // A provisional upload that was never promoted.
    store
        .store_provisional_unverified_for_tests(provisional_material_fixture(&first), 11)
        .expect("provisional upload");
    // A certified upload that never bound a Prepare.
    let second_digest = second.sidecar.payload_digest();
    store
        .store(second.sidecar.clone())
        .expect("collecting upload");
    assert_eq!(store.accounting_v1().unbound(&sponsor).records, 2);

    assert_eq!(store.prune(expiry).expect("nothing expires early"), 0);
    assert_eq!(
        store
            .reconcile_terminal_state(second_digest, None, None, expiry + 1)
            .expect("height expiry"),
        PrivateSettlementReconciliationOutcomeV1::Expired
    );
    let expired = store.accounting_v1();
    assert_eq!(expired.unbound(&sponsor).records, 2);
    assert_eq!(
        expired.live_records, 1,
        "only the provisional record is live"
    );
    // Both copies are covered by a share this validator signed, so neither
    // the manifest expiry nor a terminal lifecycle releases them.
    assert_eq!(
        store
            .prune(expiry + 1)
            .expect("signed custody outlives expiry"),
        0
    );
    assert_eq!(store.accounting_v1(), expired);
    drop(store);

    let reopened = PrivateSettlementFileSidecarStoreV1::open(&root, config).expect("reopen");
    assert_eq!(reopened.accounting_v1(), expired);
    assert_eq!(
        reopened
            .prune(retention)
            .expect("retain through signed retention"),
        0
    );
    assert_eq!(
        reopened
            .prune(retention + 1)
            .expect("reclaim after signed retention"),
        2
    );
    assert_eq!(reopened.accounting_v1(), SidecarAccountingV1::default());
    let state = reopened.state.lock().expect("store state");
    assert_eq!(state.canonical_bytes, 0);
    assert!(state.index.is_empty());
    assert!(state.provisional_index.is_empty());
    admit_new_record_v1(&state, config, &sponsor, 1).expect("capacity returned");
}

#[test]
fn sidecar_staged_material_is_never_reclaimed_before_retention() {
    let fixture = sidecar_fixture();
    let digest = fixture.sidecar.payload_digest();
    let expiry = fixture.sidecar.manifest.expiry_height;
    let retention = fixture
        .sidecar
        .payload
        .availability
        .body
        .retention_until_height;
    let temp = tempfile::tempdir().expect("temporary parent");
    let root = temp.path().join("bound-retention");
    let store = PrivateSettlementFileSidecarStoreV1::open(
        &root,
        PrivateSettlementSidecarStoreConfigV1::default(),
    )
    .expect("store");
    stage_fixture(&store, &fixture, digest);
    assert_eq!(store.prune(u64::MAX).expect("prepared is in flight"), 0);
    assert_eq!(
        store
            .reconcile_terminal_state(digest, None, None, expiry + 1)
            .expect("prepared record expires"),
        PrivateSettlementReconciliationOutcomeV1::Expired
    );
    assert_eq!(store.prune(expiry + 1).expect("bound record kept"), 0);
    assert_eq!(store.prune(retention).expect("kept through retention"), 0);
    assert_eq!(store.prune(retention + 1).expect("retention passed"), 1);
    assert_eq!(store.accounting_v1(), SidecarAccountingV1::default());
}

#[test]
fn sidecar_growth_reserve_keeps_certified_transitions_inside_the_byte_total() {
    let first = sidecar_fixture_with_threshold_and_ordinal(1, 0);
    let second = sidecar_fixture_with_threshold_and_ordinal(1, 1);
    let first_digest = first.sidecar.payload_digest();
    let first_len = certified_record_len_v1(&first);
    let second_len = certified_record_len_v1(&second);
    let config = PrivateSettlementSidecarStoreConfigV1::new(
        4,
        first_len + PRIVATE_SETTLEMENT_SIDECAR_GROWTH_RESERVE_BYTES_V1 + second_len,
    )
    .expect("tight byte total");
    let temp = tempfile::tempdir().expect("temporary parent");
    let store = PrivateSettlementFileSidecarStoreV1::open(temp.path().join("reserve"), config)
        .expect("store");
    store.store(first.sidecar.clone()).expect("first record");
    // Without the reserve the second record would fit and leave the first
    // record's certified growth unfunded.
    assert_eq!(
        store.store(second.sidecar.clone()),
        Err(PrivateSettlementSidecarStoreErrorV1::CapacityExceeded)
    );
    // Audit, verified-leg staging and the prepared reservations all succeed.
    stage_fixture(&store, &first, first_digest);
    let state = store.state.lock().expect("store state");
    assert!(state.canonical_bytes > first_len, "the record grew");
    assert!(state.canonical_bytes <= config.max_total_bytes());
    assert_eq!(state.accounting.live_records, 1);
}

#[test]
fn sidecar_store_opens_above_reduced_bounds_serves_custody_and_admits_nothing_new() {
    let first = sidecar_fixture_with_threshold_and_ordinal(1, 0);
    let second = sidecar_fixture_with_threshold_and_ordinal(1, 1);
    let temp = tempfile::tempdir().expect("temporary parent");
    let root = temp.path().join("reduced-bounds");
    let store = PrivateSettlementFileSidecarStoreV1::open(
        &root,
        PrivateSettlementSidecarStoreConfigV1::default(),
    )
    .expect("store");
    store.store(first.sidecar.clone()).expect("first record");
    let second_material = provisional_material_fixture(&second);
    assert_eq!(
        store.store_provisional_unverified_for_tests(second_material.clone(), 11),
        Ok(PrivateSettlementSidecarStoreOutcomeV1::Stored)
    );
    drop(store);

    // The operator lowers the record count and byte total below what the
    // store already holds. Signed custody must stay readable and drainable.
    let reduced = PrivateSettlementSidecarStoreConfigV1::new(1, 1).expect("reduced bounds");
    let reopened = PrivateSettlementFileSidecarStoreV1::open(&root, reduced)
        .expect("a store above reduced bounds still opens");
    reopened
        .fetch_for_committee(first.sidecar.payload_digest(), &first.validator, 12)
        .expect("durable custody is still served");
    assert_eq!(
        reopened.store_provisional_unverified_for_tests(second_material, 12),
        Ok(PrivateSettlementSidecarStoreOutcomeV1::AlreadyStored),
        "an exact retry is recognised before any capacity check"
    );
    let state = reopened.state.lock().expect("store state");
    assert_eq!(
        admit_new_record_v1(&state, reopened.config, &quota_test_sponsor_v1(0xC3), 1),
        Err(PrivateSettlementSidecarStoreErrorV1::CapacityExceeded),
        "nothing new is admitted until the store is back within its bounds"
    );
}

/// All policy slots must approve, including distinct multisig identities
/// with large member keys and individual ML-DSA-87 approval signatures.
fn maximum_roster_fixture(member_count: u8) -> SidecarFixtureV1 {
    use iroha_data_model::{
        account::{MultisigMember, MultisigPolicy},
        nexus::{PRIVATE_SETTLEMENT_MAX_AUDITORS_V1, PrivateSettlementCapsulePaddingV1},
    };
    let keys: Vec<_> = (1..=member_count)
        .map(|i| KeyPair::from_seed(vec![i; 32], Algorithm::MlDsa87))
        .collect();
    let auditors = (1..PRIVATE_SETTLEMENT_MAX_AUDITORS_V1)
        .map(|i| {
            let index = u8::try_from(i).unwrap();
            let members = keys
                .iter()
                .map(|key| MultisigMember::new(key.public_key().clone(), u16::from(index)).unwrap())
                .collect();
            let policy = MultisigPolicy::new(1, members).unwrap();
            let mut rng = iroha_crypto::rng_from_seed_slice(&[0x95, index]);
            ApsAuditorCredentialV1 {
                auditor: AccountId::new_multisig(policy),
                signing: KeyPair::from_seed(vec![0x80 + index; 32], Algorithm::MlDsa87),
                hybrid: HybridKeyPair::generate(&mut rng).unwrap(),
            }
        })
        .collect();
    restricted_fixture_from(aps_sidecar_material_fixture_with_auditors_v1(
        0,
        ApsSettlementAccountsV1::with_algorithm(Algorithm::Ed25519),
        PrivateSettlementCapsulePaddingV1::KiB16,
        auditors,
    ))
}

#[test]
fn oversized_approval_roster_is_refused_before_reservation_or_publication() {
    use PrivateSettlementSidecarStoreErrorV1::CapacityExceeded;
    let fixture = maximum_roster_fixture(16);
    let material = provisional_material_fixture(&fixture);
    // Each approval carries a fixed-width account commitment. Even a full
    // roster of large multisig identities fits, but the store must reserve
    // the entire growth allowance before promising custody.
    let reserve = PRIVATE_SETTLEMENT_SIDECAR_GROWTH_RESERVE_BYTES_V1;
    assert!(lifecycle_growth_bound_v1(&material).unwrap() <= reserve);
    let short = PrivateSettlementSidecarStoreConfigV1::new(
        1,
        provisional_record_len(&material, 11) + reserve - 1,
    )
    .unwrap();

    // Exercise the independent growth check before upload verification.
    // Eight copies exceed the reserve in ML-DSA-87 signatures alone.
    let mut oversized = material.clone();
    for _ in 0..3 {
        oversized.audit_policy.body.auditors.extend_from_within(..);
    }
    assert!(oversized.audit_policy.validate().is_err());
    assert!(
        provisional_record_len(&oversized, 11)
            <= PRIVATE_SETTLEMENT_SIDECAR_MAX_ADMITTED_RECORD_BYTES_V1
    );
    assert!(lifecycle_growth_bound_v1(&oversized).unwrap() > reserve);
    let temp = tempfile::tempdir().unwrap();
    for (name, material, config) in [
        ("short", material, short),
        ("oversized", oversized, Default::default()),
    ] {
        let store =
            PrivateSettlementFileSidecarStoreV1::open(temp.path().join(name), config).unwrap();
        let (result, events) = fault_tests::cut(1, || {
            store.store_provisional_unverified_for_tests(material, 11)
        });
        assert_eq!(result, Err(CapacityExceeded), "{name}");
        assert!(events.is_empty());
        let state = store.state.lock().unwrap();
        assert_eq!(state.next_pending_ticket, 0);
        assert!(state.pending.is_empty() && state.provisional_index.is_empty());
        assert_eq!(state.accounting, SidecarAccountingV1::default());
        assert!(!state.poisoned);
    }
}

#[test]
fn maximum_auditor_count_and_phase_certificates_fit_the_admitted_growth() {
    let fixture = maximum_roster_fixture(2);
    let material = provisional_material_fixture(&fixture);
    let initial = provisional_record_len(&material, 11);
    let growth = lifecycle_growth_bound_v1(&material).unwrap();
    assert!(growth <= PRIVATE_SETTLEMENT_SIDECAR_GROWTH_RESERVE_BYTES_V1);
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("journal");
    let total = initial + PRIVATE_SETTLEMENT_SIDECAR_GROWTH_RESERVE_BYTES_V1;
    let config = PrivateSettlementSidecarStoreConfigV1::new(1, total).unwrap();
    let store = PrivateSettlementFileSidecarStoreV1::open(&root, config).unwrap();
    let digest = fixture.sidecar.payload_digest();
    store
        .store_provisional_unverified_for_tests(material, 11)
        .unwrap();
    store.promote(fixture.sidecar.clone()).unwrap();
    let first = audit_approval(&store, &fixture, digest, 12);
    let mut approvals = vec![first.clone()];
    for credential in &fixture.additional_auditors {
        let mut body = first.body.clone();
        body.auditor_id = credential.auditor.clone();
        approvals.push(
            PrivateSettlementAuditApprovalV1::sign(body, credential.signing.private_key()).unwrap(),
        );
    }
    approvals.sort_by(|left, right| left.body.auditor_id.cmp(&right.body.auditor_id));
    store.record_audited(digest, approvals.clone(), 12).unwrap();
    let availability = store.durable_availability_evidence(digest).unwrap();
    let verified = validated_private_settlement_leg_for_sidecar_test_v1(
        &fixture.sidecar.manifest,
        &fixture.sidecar.payload,
        &approvals,
        availability.evidence_digest(),
        12,
    );
    store.stage_verified(digest, verified, 12).unwrap();
    let receipt = global_receipt_fixture(&fixture);
    let leg = &receipt.legs[0];
    store
        .record_prepare_certificate(digest, leg.prepare.clone(), 13)
        .unwrap();
    store
        .record_commit_certificate(
            digest,
            leg.commit.clone(),
            leg.commit.body.prepared_bundle_digest,
            14,
        )
        .unwrap();
    drop(store);
    let reopened = PrivateSettlementFileSidecarStoreV1::open(&root, config).unwrap();
    let used = reopened.state.lock().unwrap().canonical_bytes;
    assert!(used > initial);
    assert!(used <= initial + growth);
    assert!(used <= total);
}
