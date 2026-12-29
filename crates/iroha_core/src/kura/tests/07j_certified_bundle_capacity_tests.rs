struct PreparedAutonomousCertification {
    network_id: iroha_data_model::NetworkId,
    epoch: u64,
    session: crate::lane_consensus::CommittedLaneBlockSession,
    signer_pops: BTreeMap<PublicKey, Vec<u8>>,
    source: DurableAutonomousLaneMergeSource,
    plan: CertifiedBundleCapacityPlan,
}

fn prepare_autonomous_certification_for_capacity(
    kura: &Kura,
    lane_config: &RuntimeLaneConfig,
    lane_id: LaneId,
) -> PreparedAutonomousCertification {
    let lane = lane_config.entry(lane_id).expect("capacity lane");
    let signer = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let (_, _, payload) = autonomous_lane_payload_for_kura(lane_id, lane.dataspace_id, 1, &signer);
    prepare_autonomous_certification_for_capacity_payload(kura, lane_config, &payload, &signer)
}

fn prepare_autonomous_certification_for_capacity_payload(
    kura: &Kura,
    lane_config: &RuntimeLaneConfig,
    payload: &LaneExecutablePayloadV1,
    signer: &KeyPair,
) -> PreparedAutonomousCertification {
    let descriptor = &payload.origin_proposal.descriptor;
    let lane_id = descriptor.lane_id;
    let lane_block_height = descriptor.lane_block_height;
    let network_id = payload.network_id;
    let epoch = payload.epoch;
    install_autonomous_lane_marker_for_kura(kura, lane_config, payload);
    kura.persist_lane_executable_payload(payload, network_id, epoch)
        .expect("persist composite-capacity payload");
    let recovered = kura
        .recover_autonomous_lane_block_payload(&payload.origin_proposal, network_id, epoch)
        .expect("recover composite-capacity input");
    kura.persist_lane_block_execution_input(&recovered)
        .expect("persist composite-capacity input");
    let availability =
        durable_lane_payload_availability_for_kura(payload, &payload.origin_proposal, signer);
    kura.persist_lane_payload_availability_certificate(
        lane_id,
        lane_block_height,
        availability.clone(),
        network_id,
        epoch,
    )
    .expect("persist composite-capacity READY evidence");
    let (mut session, signer_pops) =
        committed_lane_block_session_for_kura_proposal(&payload.origin_proposal, signer);
    session.prepare_qc = availability.certificate;
    let artifact = CertifiedLaneBlockArtifact::new(session.clone(), signer_pops.clone());
    let source = {
        let _prune_guard = kura.prune_lock.lock();
        kura.durable_autonomous_lane_merge_source_under_prune_guard(
            lane_id,
            lane_block_height,
            network_id,
            epoch,
            Some(&artifact),
            false,
        )
        .expect("construct exact pre-certificate autonomous source")
    };
    let plan = {
        let _geometry_guard = kura.lane_geometry_lock.lock();
        let entry = kura
            .lane_storage_entry(lane_id)
            .expect("capacity plan lane");
        let _sidecar_guard = kura.sidecar_lock.lock();
        kura.certified_bundle_capacity_plan(&entry, &artifact, &source)
            .expect("construct exact composite byte plan")
    };
    PreparedAutonomousCertification {
        network_id,
        epoch,
        session,
        signer_pops,
        source,
        plan,
    }
}

fn autonomous_capacity_payload_at(
    lane_id: LaneId,
    dataspace_id: DataSpaceId,
    lane_block_height: u64,
    proposal_height: u64,
    signer: &KeyPair,
) -> LaneExecutablePayloadV1 {
    let (_, _, payload) =
        autonomous_lane_payload_for_kura(lane_id, dataspace_id, lane_block_height, signer);
    repropose_autonomous_lane_payload_for_kura(&payload, proposal_height, signer)
}

struct PreparedCertifiedBundleReset {
    prepared: PreparedAutonomousCertification,
    authority: crate::state::CertifiedLaneBlockPersistenceAuthority,
    old_slot: CertifiedLaneBlockArtifact,
    old_tip: CertifiedLaneBlockArtifact,
}

fn prepare_certified_bundle_reset_fixture(
    kura: &Kura,
    lane_config: &RuntimeLaneConfig,
    lane_id: LaneId,
) -> PreparedCertifiedBundleReset {
    let lane = lane_config.entry(lane_id).expect("reset capacity lane");
    let signer = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let old_slot_payload =
        autonomous_capacity_payload_at(lane_id, lane.dataspace_id, 1, 90, &signer);
    let old_tip_payload =
        autonomous_capacity_payload_at(lane_id, lane.dataspace_id, 513, 100, &signer);
    let fresh_payload = autonomous_capacity_payload_at(lane_id, lane.dataspace_id, 1, 101, &signer);
    install_autonomous_lane_marker_for_kura(kura, lane_config, &fresh_payload);

    let (old_slot_session, old_slot_pops) =
        committed_lane_block_session_for_kura_proposal(&old_slot_payload.origin_proposal, &signer);
    let old_slot = CertifiedLaneBlockArtifact::new(old_slot_session.clone(), old_slot_pops.clone());
    kura.persist_committed_lane_block_session(&old_slot_session, &old_slot_pops)
        .expect("persist occupied pre-reset certified slot");

    let (old_tip_session, old_tip_pops) =
        committed_lane_block_session_for_kura_proposal(&old_tip_payload.origin_proposal, &signer);
    let old_tip = CertifiedLaneBlockArtifact::new(old_tip_session.clone(), old_tip_pops.clone());
    kura.persist_committed_lane_block_session(&old_tip_session, &old_tip_pops)
        .expect("persist high pre-reset certified frontier");

    let prepared = prepare_autonomous_certification_for_capacity_payload(
        kura,
        lane_config,
        &fresh_payload,
        &signer,
    );
    let descriptor = &fresh_payload.origin_proposal.descriptor;
    let authority = crate::state::CertifiedLaneBlockPersistenceAuthority::for_test(
        lane_id,
        descriptor.dataspace_id,
        descriptor.lane_incarnation,
        Some(100),
    );
    PreparedCertifiedBundleReset {
        prepared,
        authority,
        old_slot,
        old_tip,
    }
}

fn certified_bundle_reserved_for(
    plan: &CertifiedBundleCapacityPlan,
    components: impl IntoIterator<Item = CertifiedBundleCapacityComponent>,
) -> u64 {
    CertifiedBundleCapacityReservation {
        plan: plan.clone(),
        outstanding_components: components.into_iter().collect(),
    }
    .reserved_bytes()
    .expect("composite reservation byte count")
}

fn initial_certified_bundle_reserved(plan: &CertifiedBundleCapacityPlan) -> u64 {
    certified_bundle_reserved_for(plan, plan.component_bytes.keys().copied())
}

kura_logical_cases!(#[test] sync certified_bundle_reservation_rejects_a_missing_outstanding_transient_entry, "certified_bundle_reservation_rejects_a_missing_outstanding_transient_entry", "crates/iroha_core/src/kura/tests/07j_certified_bundle_capacity_tests.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "ac26807850465b66d8b693eb51a430d2207afd217c91d3143526912794132f55", "f757e0b8fad6db1f07e5d635ace375dcf6144b09a72087b3cba1d004d546df36", "76a7602e14cbd05bf8d2243b56f259d1e751d56c106b250ce4a509feb269a773", 3 => { let (temp_dir, config) = test_config("missing transient-entry temp dir", BLOCKS_IN_MEMORY); let lane_config = two_lane_runtime_config(); let lane_id = LaneId::new(1); let (kura, _) = Kura::new(&config, &lane_config).expect("missing transient-entry Kura"); let mut plan = prepare_autonomous_certification_for_capacity(&kura, &lane_config, lane_id).plan; let component = plan .component_transient_bytes .keys() .next() .copied() .expect("capacity plan carries a transient component"); assert!(plan.component_bytes.contains_key(&component)); assert!(plan.component_transient_bytes.remove(&component).is_some()); assert_eq!( CertifiedBundleCapacityReservation { plan, outstanding_components: BTreeSet::from([component]), } .reserved_bytes(), None, ); }; #[test] sync certified_bundle_rejects_mismatched_authority_before_reserving_or_writing, "certified_bundle_rejects_mismatched_authority_before_reserving_or_writing", "crates/iroha_core/src/kura/tests/07j_certified_bundle_capacity_tests.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "8da722c2747c6d2013fd682ce8d7fd1568ed4da1bb7079d2396d4a45703a7cf3", "69e387a4a8bf3b7079c6a052457af65ecaae4a3a33e2be33f34e612ad9c74c43", "03431ea3ff9c95cd04fcf807f398b6a9ba903987ca66f363fcfcee1c2d0dcd64", 2 => { let (temp_dir, config) = test_config("mismatched authority temp dir", BLOCKS_IN_MEMORY); let lane_config = two_lane_runtime_config(); let lane_id = LaneId::new(1); let (kura, _) = Kura::new(&config, &lane_config).expect("mismatched authority Kura"); let prepared = prepare_autonomous_certification_for_capacity(&kura, &lane_config, lane_id); let descriptor = &prepared.session.proposal.descriptor; let authority = crate::state::CertifiedLaneBlockPersistenceAuthority::for_test( LaneId::new(0), descriptor.dataspace_id, descriptor.lane_incarnation, None, ); let tree_before = snapshot_regular_test_tree(temp_dir.path()); kura.persist_committed_lane_block_session_with_authority( &prepared.session, &prepared.signer_pops, &authority, ) .expect_err("mismatched authority must reject before composite admission"); assert_eq!(snapshot_regular_test_tree(temp_dir.path()), tree_before); assert_eq!( kura.certified_bundle_capacity_reserved_bytes() .expect("mismatched authority reservation inventory"), 0, ); }; #[test] sync certified_bundle_authorized_active_slot_reset_publishes_exact_bundle, "certified_bundle_authorized_active_slot_reset_publishes_exact_bundle", "crates/iroha_core/src/kura/tests/07j_certified_bundle_capacity_tests.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f6f138533e2610c153624d2c3bbdf2f07e27601ca9137faaaaa7c8e7cad6172c", "bd8ab77b23d2d4d34f77c12fe620091df04803c2a1e5a62260a0b002fbe6accc", "760dbc1b54d661553f0dddce10dd418ff1650c09e77f5f19a8e52a571fa27f8b", 6 => { let (temp_dir, config) = test_config("authorized reset temp dir", BLOCKS_IN_MEMORY); let lane_config = two_lane_runtime_config(); let lane_id = LaneId::new(1); let (kura, _) = Kura::new(&config, &lane_config).expect("authorized reset Kura"); let fixture = prepare_certified_bundle_reset_fixture(&kura, &lane_config, lane_id); assert_eq!( kura.read_certified_lane_block_artifact(lane_id, 1), Some(fixture.old_slot.clone()) ); assert_eq!( kura.latest_certified_lane_block_frontier(lane_id), Some(fixture.old_tip.clone()) ); let expected = fixture.prepared.source.bundle.certified.clone(); kura.persist_committed_lane_block_session_with_authority( &fixture.prepared.session, &fixture.prepared.signer_pops, &fixture.authority, ) .expect("authorized reset replaces the active slot and high frontier"); assert_eq!( kura.certified_bundle_capacity_reserved_bytes() .expect("authorized reset reservation inventory"), 0 ); assert_eq!( kura.latest_certified_lane_block_frontier(lane_id), Some(expected.clone()) ); assert_eq!( kura.read_certified_lane_block_artifact(lane_id, 1), Some(expected) ); assert_eq!( kura.durable_autonomous_lane_merge_source( lane_id, 1, fixture.prepared.network_id, fixture.prepared.epoch, ) .expect("authorized reset publishes an exact durable bundle"), fixture.prepared.source ); }; #[test] sync certified_bundle_active_slot_reset_without_authority_is_read_only, "certified_bundle_active_slot_reset_without_authority_is_read_only", "crates/iroha_core/src/kura/tests/07j_certified_bundle_capacity_tests.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "ce9c4ff9a05fa6de0d1f9d2193c11fb5fdf167033192511d893ed13c61d9a940", "8754d968062c206781adbabbf1c0938380732bc86dea3c9133c3b4f86a3bb182", "65f6f7735b2e09ca41c49fac353a9fd1333bed7846f1845b4e7a575202a9e1f6", 4 => { let (temp_dir, config) = test_config("unauthorized reset temp dir", BLOCKS_IN_MEMORY); let lane_config = two_lane_runtime_config(); let lane_id = LaneId::new(1); let (kura, _) = Kura::new(&config, &lane_config).expect("unauthorized reset Kura"); let fixture = prepare_certified_bundle_reset_fixture(&kura, &lane_config, lane_id); let tree_before = snapshot_regular_test_tree(temp_dir.path()); let reservations_before = kura.certified_bundle_capacity_reservations.lock().clone(); kura.persist_committed_lane_block_session( &fixture.prepared.session, &fixture.prepared.signer_pops, ) .expect_err("same-incarnation reset without authority must fail before admission"); assert_eq!(snapshot_regular_test_tree(temp_dir.path()), tree_before); assert_eq!( *kura.certified_bundle_capacity_reservations.lock(), reservations_before ); assert_eq!( kura.read_certified_lane_block_artifact(lane_id, 1), Some(fixture.old_slot) ); assert_eq!( kura.latest_certified_lane_block_frontier(lane_id), Some(fixture.old_tip) ); }; #[test] sync certified_bundle_regressed_proposal_height_rejects_before_reserving, "certified_bundle_regressed_proposal_height_rejects_before_reserving", "crates/iroha_core/src/kura/tests/07j_certified_bundle_capacity_tests.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "6b5a26ff2d323827c9d04cc1473db2000e393ad6135cfc7e04f79f28605d6ce1", "3446223514fe32fe3d6e234513b5c8bbf644af298b2cc78e4a6559d918340256", "d3d08301a711297f4db69f23b21070a1298a14acf38456acf844e2047aa2eaa9", 3 => { let (temp_dir, config) = test_config("proposal regression temp dir", BLOCKS_IN_MEMORY); let lane_config = two_lane_runtime_config(); let lane_id = LaneId::new(1); let lane = lane_config .entry(lane_id) .expect("proposal regression lane"); let signer = checked_keypair_with_algorithm(Algorithm::BlsNormal); let incoming_payload = autonomous_capacity_payload_at(lane_id, lane.dataspace_id, 2, 99, &signer); let (kura, _) = Kura::new(&config, &lane_config).expect("proposal regression Kura"); let prepared = prepare_autonomous_certification_for_capacity_payload( &kura, &lane_config, &incoming_payload, &signer, ); let existing_payload = autonomous_capacity_payload_at(lane_id, lane.dataspace_id, 1, 100, &signer); let (existing_session, existing_pops) = committed_lane_block_session_for_kura_proposal(&existing_payload.origin_proposal, &signer); let existing = CertifiedLaneBlockArtifact::new(existing_session.clone(), existing_pops.clone()); kura.persist_committed_lane_block_session(&existing_session, &existing_pops) .expect("persist higher-proposal lower-lane-height frontier"); let tree_before = snapshot_regular_test_tree(temp_dir.path()); let reservations_before = kura.certified_bundle_capacity_reservations.lock().clone(); let incoming = prepared.source.bundle.certified.clone(); let error = { let _prune_guard = kura.prune_lock.lock(); kura.ensure_certified_bundle_capacity_reservation_under_prune_guard( &incoming, &prepared.source, None, ) }; error.expect_err( "higher lane height with regressed proposal height must fail composite preflight", ); assert_eq!(snapshot_regular_test_tree(temp_dir.path()), tree_before); assert_eq!( *kura.certified_bundle_capacity_reservations.lock(), reservations_before ); assert_eq!( kura.latest_certified_lane_block_frontier(lane_id), Some(existing) ); });

fn exact_certified_bundle_limit(kura: &Kura, plan: &CertifiedBundleCapacityPlan) -> u64 {
    kura.refresh_disk_usage_bytes()
        .expect("refresh composite-capacity accounting");
    let used = kura
        .kura_disk_usage_bytes()
        .expect("measure composite physical bytes");
    let (persisted_count, unindexed_bytes) = kura
        .persisted_count_and_unindexed_bytes()
        .expect("measure composite pending-block cursor");
    let pending = kura
        .pending_block_bytes(persisted_count, unindexed_bytes)
        .expect("measure pending canonical blocks");
    let terminal = kura
        .autonomous_global_terminal_outcome_reserved_bytes()
        .expect("measure terminal reservations");
    let post_wsv = kura
        .post_wsv_lane_artifact_budget_reserved_bytes()
        .expect("measure post-WSV reservations");
    let existing = kura
        .certified_bundle_capacity_reserved_bytes()
        .expect("measure existing composite reservations");
    used.checked_add(pending)
        .and_then(|bytes| bytes.checked_add(terminal))
        .and_then(|bytes| bytes.checked_add(post_wsv))
        .and_then(|bytes| bytes.checked_add(existing))
        .and_then(|bytes| {
            bytes.checked_add(Kura::canonical_prune_intent_maintenance_headroom_bytes())
        })
        .and_then(|bytes| bytes.checked_add(initial_certified_bundle_reserved(plan)))
        .expect("exact composite capacity fits")
}

kura_logical_cases!(#[test] sync certified_bundle_composite_exact_limit_is_atomic_and_retry_leaks_nothing, "certified_bundle_composite_exact_limit_is_atomic_and_retry_leaks_nothing", "crates/iroha_core/src/kura/tests/07j_certified_bundle_capacity_tests.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "cd7e2e1e7829c5195825bf9d69a529930c2d3a491e05ceddbb15418c8bcc1564", "29931c7caf1233e4075957980f2a56010d53256cc3fdd0234fd260de9a4cbebf", "378ef0ed3b9a52610cc2956ec715c8f3efacb9b4b9e3ad410a5219c43724a1f5", 8 => { let (temp_dir, config) = test_config("composite capacity temp dir", BLOCKS_IN_MEMORY); let lane_config = two_lane_runtime_config(); let lane_id = LaneId::new(1); let (mut kura, _) = Kura::new(&config, &lane_config).expect("composite capacity Kura"); let prepared = prepare_autonomous_certification_for_capacity(&kura, &lane_config, lane_id); let exact_limit = exact_certified_bundle_limit(&kura, &prepared.plan); let tree_before = snapshot_regular_test_tree(temp_dir.path()); let accounting_before = kura.disk_usage.load(Ordering::Relaxed); let reservations_before = kura.certified_bundle_capacity_reservations.lock().clone(); Arc::get_mut(&mut kura) .expect("exclusive composite capacity Kura") .max_disk_usage_bytes = exact_limit - 1; let error = kura .persist_committed_lane_block_session(&prepared.session, &prepared.signer_pops) .expect_err("one byte below the complete composite peak must reject"); assert!(matches!( error, Error::StorageBudgetExceeded { limit, required, .. } if limit == exact_limit - 1 && required == exact_limit )); assert_eq!(snapshot_regular_test_tree(temp_dir.path()), tree_before); assert_eq!(kura.disk_usage.load(Ordering::Relaxed), accounting_before); assert_eq!( *kura.certified_bundle_capacity_reservations.lock(), reservations_before ); Arc::get_mut(&mut kura) .expect("exclusive composite capacity Kura remains") .max_disk_usage_bytes = exact_limit; kura.persist_committed_lane_block_session(&prepared.session, &prepared.signer_pops) .expect("the exact complete composite peak succeeds"); assert_eq!( kura.certified_bundle_capacity_reserved_bytes() .expect("completed composite reservations"), 0 ); let published = kura .durable_autonomous_lane_merge_source(lane_id, 1, prepared.network_id, prepared.epoch) .expect("exact bundle is merge eligible"); assert_eq!(published, prepared.source); let completed_tree = snapshot_regular_test_tree(temp_dir.path()); kura.persist_committed_lane_block_session(&prepared.session, &prepared.signer_pops) .expect("exact completed retry stutters"); assert_eq!(snapshot_regular_test_tree(temp_dir.path()), completed_tree); assert_eq!( kura.certified_bundle_capacity_reserved_bytes() .expect("retry composite reservations"), 0 ); }; #[test] sync certified_bundle_frontier_crash_rebuilds_exact_remaining_obligation, "certified_bundle_frontier_crash_rebuilds_exact_remaining_obligation", "crates/iroha_core/src/kura/tests/07j_certified_bundle_capacity_tests.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "b3e3f101ec7f1bb3dd717ee80407d1fc4af8294002a69fc152b1c9642ca79daf", "614304c8ad71108385dadfb8336449730d72e8bc8e3b72f581bb2beb4d020b19", "7f87a6233b88e9160a9eff84303bfa1ad28b596a76927ddf7b40bccca80f1555", 4 => { let (temp_dir, config) = test_config("frontier crash temp dir", BLOCKS_IN_MEMORY); let lane_config = two_lane_runtime_config(); let lane_id = LaneId::new(1); let (kura, _) = Kura::new(&config, &lane_config).expect("frontier crash Kura"); let prepared = prepare_autonomous_certification_for_capacity(&kura, &lane_config, lane_id); fail_after_next_autonomous_certified_frontier_for_tests(); kura.persist_committed_lane_block_session(&prepared.session, &prepared.signer_pops) .expect_err("inject crash after strict frontier publication"); let expected = certified_bundle_reserved_for( &prepared.plan, [ CertifiedBundleCapacityComponent::CertifiedPair, CertifiedBundleCapacityComponent::AutonomousBundlePair, ], ); assert_eq!( kura.certified_bundle_capacity_reserved_bytes() .expect("frontier-crash reservation"), expected ); assert!( kura.read_certified_lane_block_artifact(lane_id, 1) .is_none() ); let reservation_before = kura.certified_bundle_capacity_reservations.lock().clone(); kura.rebuild_certified_bundle_capacity_reservations_on_startup() .expect("rebuild frontier-crash obligation"); assert_eq!( *kura.certified_bundle_capacity_reservations.lock(), reservation_before ); kura.repair_autonomous_lane_merge_bundles_on_startup() .expect("repair certificate and bundle from frontier"); assert_eq!( kura.certified_bundle_capacity_reserved_bytes() .expect("frontier repair reservations"), 0 ); }; #[test] sync certified_frontier_build_only_restart_promotes_then_rebuilds_remaining_obligation, "certified_frontier_build_only_restart_promotes_then_rebuilds_remaining_obligation", "crates/iroha_core/src/kura/tests/07j_certified_bundle_capacity_tests.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f139b834ecb039592da19ff86f8fda790af5127612acc9bc4f1a5d7d34c69b2b", "1701f456de91097025f402b3e6d54b7bc57f7bcadc97e933cfd5c38accdbe746", "216d450f780b60ba5b2473c3aea8644186ccf6718149dc04e77e44927675775c", 6 => { let (temp_dir, config) = test_config("frontier build-only temp dir", BLOCKS_IN_MEMORY); let lane_config = two_lane_runtime_config(); let lane_id = LaneId::new(1); let lane = lane_config .entry(lane_id) .expect("frontier build-only lane"); let (kura, _) = Kura::new(&config, &lane_config).expect("frontier build-only Kura"); let prepared = prepare_autonomous_certification_for_capacity(&kura, &lane_config, lane_id); fail_after_next_certified_frontier_build_for_tests(); kura.persist_committed_lane_block_session(&prepared.session, &prepared.signer_pops) .expect_err("inject crash after frontier build fsync"); let (frontier_path, build_path) = Kura::latest_certified_lane_block_frontier_paths_for_entry(lane, temp_dir.path()); assert!(!frontier_path.exists()); assert!(build_path.exists()); kura.rebuild_certified_bundle_capacity_reservations_on_startup() .expect("authenticate and promote exact frontier build"); assert!(frontier_path.exists()); assert!(!build_path.exists()); assert_eq!( kura.certified_bundle_capacity_reserved_bytes() .expect("promoted-build reservation"), certified_bundle_reserved_for( &prepared.plan, [ CertifiedBundleCapacityComponent::CertifiedPair, CertifiedBundleCapacityComponent::AutonomousBundlePair, ], ) ); kura.repair_autonomous_lane_merge_bundles_on_startup() .expect("finish promoted frontier publication"); assert_eq!( kura.certified_bundle_capacity_reserved_bytes() .expect("promoted-build repair reservations"), 0 ); }; #[test] sync certified_frontier_build_conflict_fails_before_rebuild_map_publication, "certified_frontier_build_conflict_fails_before_rebuild_map_publication", "crates/iroha_core/src/kura/tests/07j_certified_bundle_capacity_tests.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "99dd59b3958c4c5e7e38faaf2624eb75f0c0af2dcaa23e008ce16544d751dee0", "6700f0d8ded697513fa6e46a87bab75a73b62a65a575992622888540dda0eeff", "9ec57fe2d0055c6587d595240e5345bede235452c71bda69260ee5dcd14d7f35", 4 => { let (temp_dir, config) = test_config("frontier build conflict temp dir", BLOCKS_IN_MEMORY); let lane_config = two_lane_runtime_config(); let lane_id = LaneId::new(1); let lane = lane_config .entry(lane_id) .expect("frontier build conflict lane"); let (kura, _) = Kura::new(&config, &lane_config).expect("frontier build conflict Kura"); let prepared = prepare_autonomous_certification_for_capacity(&kura, &lane_config, lane_id); fail_after_next_certified_frontier_build_for_tests(); kura.persist_committed_lane_block_session(&prepared.session, &prepared.signer_pops) .expect_err("leave authenticated frontier build"); let (frontier_path, build_path) = Kura::latest_certified_lane_block_frontier_paths_for_entry(lane, temp_dir.path()); let mut conflict_artifact = prepared.source.bundle.certified.clone(); conflict_artifact.signer_pops.clear(); let conflict = LatestCertifiedLaneBlockFrontierV1::new(conflict_artifact) .expect("seal conflicting canonical frontier"); fs::write( &frontier_path, norito::encode_canonical(&conflict).expect("encode conflicting frontier"), ) .expect("stage conflicting durable frontier"); let reservations_before = kura.certified_bundle_capacity_reservations.lock().clone(); let tree_before = snapshot_regular_test_tree(temp_dir.path()); kura.rebuild_certified_bundle_capacity_reservations_on_startup() .expect_err("conflicting frontier and build must fail closed"); assert_eq!(snapshot_regular_test_tree(temp_dir.path()), tree_before); assert!(frontier_path.exists()); assert!(build_path.exists()); assert_eq!( *kura.certified_bundle_capacity_reservations.lock(), reservations_before ); }; #[test] sync certified_pair_crash_rebuilds_only_bundle_obligation, "certified_pair_crash_rebuilds_only_bundle_obligation", "crates/iroha_core/src/kura/tests/07j_certified_bundle_capacity_tests.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "344679e5ee00d03a1fda7fd19a5f527ff7fdb340a8628f4108d26e212895a1ed", "12fccf55c52bb4051edc1653d7760e910fc80afd85c2912a7bfc6a350d1729f6", "82a0fc54e4748d83d968b42b763b9e24fb6aecf834222c4a18ac46bcb51fc7cc", 3 => { let (temp_dir, config) = test_config("bundle crash temp dir", BLOCKS_IN_MEMORY); let lane_config = two_lane_runtime_config(); let lane_id = LaneId::new(1); let (kura, _) = Kura::new(&config, &lane_config).expect("bundle crash Kura"); let prepared = prepare_autonomous_certification_for_capacity(&kura, &lane_config, lane_id); fail_next_autonomous_merge_bundle_persistence_for_tests(); kura.persist_committed_lane_block_session(&prepared.session, &prepared.signer_pops) .expect_err("inject crash after strict certified pair"); let expected = certified_bundle_reserved_for( &prepared.plan, [CertifiedBundleCapacityComponent::AutonomousBundlePair], ); assert_eq!( kura.certified_bundle_capacity_reserved_bytes() .expect("bundle-crash reservation"), expected ); let reservation_before = kura.certified_bundle_capacity_reservations.lock().clone(); kura.rebuild_certified_bundle_capacity_reservations_on_startup() .expect("rebuild bundle-only obligation"); assert_eq!( *kura.certified_bundle_capacity_reservations.lock(), reservation_before ); kura.repair_autonomous_lane_merge_bundles_on_startup() .expect("repair missing autonomous bundle"); assert_eq!( kura.certified_bundle_capacity_reserved_bytes() .expect("bundle repair reservations"), 0 ); }; #[test] sync durable_bundle_pair_crash_rebuild_consumes_obligation_from_exact_readback, "durable_bundle_pair_crash_rebuild_consumes_obligation_from_exact_readback", "crates/iroha_core/src/kura/tests/07j_certified_bundle_capacity_tests.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "b46feb88decc5e0c98b15e305f9a4eb5b5c45e74782996dc5a42820ed7770a76", "c5aa7459d5fbf4aaa6e354a166e46de7b509b036a12ecc44cb316300ac692c58", "0b28dd3de5af19e79e8ff91bf03641215f551aeccd18de92909971529b08e087", 3 => { let (temp_dir, config) = test_config("durable bundle-pair crash temp dir", BLOCKS_IN_MEMORY); let lane_config = two_lane_runtime_config(); let lane_id = LaneId::new(1); let (kura, _) = Kura::new(&config, &lane_config).expect("durable bundle-pair Kura"); let prepared = prepare_autonomous_certification_for_capacity(&kura, &lane_config, lane_id); fail_after_next_autonomous_merge_bundle_pair_for_tests(); kura.persist_committed_lane_block_session(&prepared.session, &prepared.signer_pops) .expect_err("inject crash after durable bundle pair and before reservation consumption"); assert_eq!( kura.certified_bundle_capacity_reserved_bytes() .expect("pre-restart durable bundle reservation"), certified_bundle_reserved_for( &prepared.plan, [CertifiedBundleCapacityComponent::AutonomousBundlePair], ) ); kura.rebuild_certified_bundle_capacity_reservations_on_startup() .expect("strict bundle readback consumes rebuilt obligation"); assert_eq!( kura.certified_bundle_capacity_reserved_bytes() .expect("rebuilt durable bundle reservation"), 0 ); assert_eq!( kura.durable_autonomous_lane_merge_source(lane_id, 1, prepared.network_id, prepared.epoch,) .expect("durable bundle remains exact after rebuild"), prepared.source ); }; #[test] sync bundle_pair_append_intent_rebuilds_then_repairs_exact_obligation, "bundle_pair_append_intent_rebuilds_then_repairs_exact_obligation", "crates/iroha_core/src/kura/tests/07j_certified_bundle_capacity_tests.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "15add72d71252d2431c7d7a537afda7ee9fa00a17509ef4637f1d614a9a55901", "dde8a8c08978d748acc22fd11ca9a4a0591215144138c1e396ee5e6a75dafb8b", "ac6d262f70033861432e383686176085d7d52648981026e27e96a0ef71df6e6a", 7 => { let (temp_dir, config) = test_config("bundle append-intent temp dir", BLOCKS_IN_MEMORY); let lane_config = two_lane_runtime_config(); let lane_id = LaneId::new(1); let lane = lane_config .entry(lane_id) .expect("bundle append-intent lane"); let (mut kura, _) = Kura::new(&config, &lane_config).expect("bundle append-intent Kura"); let prepared = prepare_autonomous_certification_for_capacity(&kura, &lane_config, lane_id); let exact_limit = exact_certified_bundle_limit(&kura, &prepared.plan); Arc::get_mut(&mut kura) .expect("exclusive bundle append-intent Kura") .max_disk_usage_bytes = exact_limit; fail_next_autonomous_merge_bundle_append_data_sync_for_tests(); kura.persist_committed_lane_block_session(&prepared.session, &prepared.signer_pops) .expect_err("inject bundle-pair append-intent crash"); let (_, bundle_index_path) = Kura::autonomous_lane_merge_bundle_paths_for_entry(lane, temp_dir.path()); let intent_path = Kura::bound_progress_append_intent_path(&bundle_index_path); assert!(intent_path.exists()); let expected = certified_bundle_reserved_for( &prepared.plan, [CertifiedBundleCapacityComponent::AutonomousBundlePair], ); assert_eq!( kura.certified_bundle_capacity_reserved_bytes() .expect("bundle append-intent reservation"), expected ); kura.rebuild_certified_bundle_capacity_reservations_on_startup() .expect("rebuild exact bundle append-intent obligation"); assert_eq!( kura.certified_bundle_capacity_reserved_bytes() .expect("rebuilt bundle append-intent reservation"), expected ); assert!( intent_path.exists(), "rebuild is read-only for pair intents" ); kura.repair_autonomous_lane_merge_bundles_on_startup() .expect("recover exact bundle append intent"); assert!(!intent_path.exists()); assert_eq!( kura.certified_bundle_capacity_reserved_bytes() .expect("repaired bundle append-intent reservation"), 0 ); assert_eq!( kura.durable_autonomous_lane_merge_source(lane_id, 1, prepared.network_id, prepared.epoch,) .expect("repaired bundle source is exact"), prepared.source ); }; #[test] sync certified_pair_append_intent_rebuilds_and_repairs_at_original_exact_limit, "certified_pair_append_intent_rebuilds_and_repairs_at_original_exact_limit", "crates/iroha_core/src/kura/tests/07j_certified_bundle_capacity_tests.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "9064973adc687ae3ccec6414e0ea81ee6425b05de23891947ab0380e3bbb78dc", "8a11501178b717c310a44f8116c8552f84721127892ca7383ae879cdf944ca53", "a135f452a1edfde0df3a2fbb7212e7d99fa4658ee67a9f8b56b3e2bdaf29ce20", 5 => { let (temp_dir, config) = test_config("certified append-intent temp dir", BLOCKS_IN_MEMORY); let lane_config = two_lane_runtime_config(); let lane_id = LaneId::new(1); let lane = lane_config .entry(lane_id) .expect("certified append-intent lane"); let (mut kura, _) = Kura::new(&config, &lane_config).expect("certified append-intent Kura"); let prepared = prepare_autonomous_certification_for_capacity(&kura, &lane_config, lane_id); let exact_limit = exact_certified_bundle_limit(&kura, &prepared.plan); Arc::get_mut(&mut kura) .expect("exclusive certified append-intent Kura") .max_disk_usage_bytes = exact_limit; fail_next_bound_progress_append_data_sync_for_tests(); kura.persist_committed_lane_block_session(&prepared.session, &prepared.signer_pops) .expect_err("inject certified-pair append-intent crash"); let (_, certified_index_path) = Kura::certified_lane_block_paths_for_entry(lane, temp_dir.path()); let intent_path = Kura::bound_progress_append_intent_path(&certified_index_path); assert!(intent_path.exists()); kura.rebuild_certified_bundle_capacity_reservations_on_startup() .expect("original exact limit admits certified append recovery"); assert!( kura.certified_bundle_capacity_reserved_bytes() .expect("certified append recovery reservation") > 0 ); kura.repair_autonomous_lane_merge_bundles_on_startup() .expect("repair certified append and downstream bundle at exact limit"); assert!(!intent_path.exists()); assert_eq!( kura.certified_bundle_capacity_reserved_bytes() .expect("certified append repair reservation"), 0 ); assert_eq!( kura.durable_autonomous_lane_merge_source(lane_id, 1, prepared.network_id, prepared.epoch,) .expect("certified append repair source is exact"), prepared.source ); });

fn assert_authenticated_append_build_restart_at_exact_limit(
    calls_before_failure: usize,
    bundle_role: bool,
) {
    let (temp_dir, config) = test_config("authenticated append-build temp dir", BLOCKS_IN_MEMORY);
    let lane_config = two_lane_runtime_config();
    let lane_id = LaneId::new(1);
    let lane = lane_config
        .entry(lane_id)
        .expect("authenticated build lane");
    let (mut kura, _) = Kura::new(&config, &lane_config).expect("authenticated build Kura");
    let prepared = prepare_autonomous_certification_for_capacity(&kura, &lane_config, lane_id);
    let exact_limit = exact_certified_bundle_limit(&kura, &prepared.plan);
    Arc::get_mut(&mut kura)
        .expect("exclusive authenticated build Kura")
        .max_disk_usage_bytes = exact_limit;
    fail_after_bound_progress_append_build_for_tests(calls_before_failure);
    kura.persist_committed_lane_block_session(&prepared.session, &prepared.signer_pops)
        .expect_err("inject crash after authenticated append-build fsync");

    let (_, index_path) = if bundle_role {
        Kura::autonomous_lane_merge_bundle_paths_for_entry(lane, temp_dir.path())
    } else {
        Kura::certified_lane_block_paths_for_entry(lane, temp_dir.path())
    };
    let build_path = Kura::bound_progress_append_build_path(&index_path);
    let intent_path = Kura::bound_progress_append_intent_path(&index_path);
    assert!(build_path.exists());
    assert!(!intent_path.exists());
    kura.refresh_disk_usage_bytes()
        .expect("refresh authenticated build physical usage");

    kura.rebuild_certified_bundle_capacity_reservations_on_startup()
        .expect("authenticated append build is admitted at its original exact limit");
    assert!(
        build_path.exists(),
        "capacity rebuild must remain read-only"
    );
    let expected = if bundle_role {
        certified_bundle_reserved_for(
            &prepared.plan,
            [CertifiedBundleCapacityComponent::AutonomousBundlePair],
        )
    } else {
        certified_bundle_reserved_for(
            &prepared.plan,
            [
                CertifiedBundleCapacityComponent::CertifiedPair,
                CertifiedBundleCapacityComponent::AutonomousBundlePair,
            ],
        )
    };
    assert_eq!(
        kura.certified_bundle_capacity_reserved_bytes()
            .expect("authenticated build restart reservation"),
        expected
    );
    kura.repair_autonomous_lane_merge_bundles_on_startup()
        .expect("discard authenticated build and retry exact publication");
    assert!(!build_path.exists());
    assert_eq!(
        kura.certified_bundle_capacity_reserved_bytes()
            .expect("authenticated build repair reservation"),
        0
    );
    assert_eq!(
        kura.durable_autonomous_lane_merge_source(lane_id, 1, prepared.network_id, prepared.epoch,)
            .expect("authenticated build repair source is exact"),
        prepared.source
    );
}

kura_logical_cases!(#[test] sync certified_and_bundle_authenticated_append_builds_restart_at_original_exact_limit, "certified_and_bundle_authenticated_append_builds_restart_at_original_exact_limit", "crates/iroha_core/src/kura/tests/07j_certified_bundle_capacity_tests.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "7bad1ad036baf9a4351574a22aca115a216477e884157c361abb8899a22662a6", "d4d647ad3dd04d8734ed08e9e437d7d2ea8dd7d2084eef008f7341076971380b", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { assert_authenticated_append_build_restart_at_exact_limit(0, false); assert_authenticated_append_build_restart_at_exact_limit(1, true); });

fn assert_append_recovery_restart_rejects_one_under(build_only: bool) {
    let (temp_dir, config) = test_config("one-under append recovery temp dir", BLOCKS_IN_MEMORY);
    let lane_config = two_lane_runtime_config();
    let lane_id = LaneId::new(1);
    let lane = lane_config.entry(lane_id).expect("one-under recovery lane");
    let (mut kura, _) = Kura::new(&config, &lane_config).expect("one-under recovery Kura");
    let prepared = prepare_autonomous_certification_for_capacity(&kura, &lane_config, lane_id);
    let exact_limit = exact_certified_bundle_limit(&kura, &prepared.plan);
    Arc::get_mut(&mut kura)
        .expect("exclusive one-under recovery Kura")
        .max_disk_usage_bytes = exact_limit;
    if build_only {
        fail_after_bound_progress_append_build_for_tests(1);
    } else {
        fail_next_bound_progress_append_data_sync_for_tests();
    }
    kura.persist_committed_lane_block_session(&prepared.session, &prepared.signer_pops)
        .expect_err("inject authenticated append recovery crash");

    let (_, index_path) = if build_only {
        Kura::autonomous_lane_merge_bundle_paths_for_entry(lane, temp_dir.path())
    } else {
        Kura::certified_lane_block_paths_for_entry(lane, temp_dir.path())
    };
    let recovery_path = if build_only {
        Kura::bound_progress_append_build_path(&index_path)
    } else {
        Kura::bound_progress_append_intent_path(&index_path)
    };
    assert!(recovery_path.exists());
    kura.refresh_disk_usage_bytes()
        .expect("refresh one-under recovery physical usage");
    Arc::get_mut(&mut kura)
        .expect("exclusive one-under recovery Kura remains")
        .max_disk_usage_bytes = exact_limit - 1;
    let tree_before = snapshot_regular_test_tree(temp_dir.path());
    let reservations_before = kura.certified_bundle_capacity_reservations.lock().clone();

    let error = kura
        .rebuild_certified_bundle_capacity_reservations_on_startup()
        .expect_err("one byte below the authenticated recovery envelope must reject");
    assert!(matches!(
        error,
        Error::StorageBudgetExceeded { limit, required, .. }
            if limit == exact_limit - 1 && required == exact_limit
    ));
    assert_eq!(snapshot_regular_test_tree(temp_dir.path()), tree_before);
    assert_eq!(
        *kura.certified_bundle_capacity_reservations.lock(),
        reservations_before
    );
}

kura_logical_cases!(#[test] sync append_intent_and_build_restart_preflight_reject_one_under_without_mutation, "append_intent_and_build_restart_preflight_reject_one_under_without_mutation", "crates/iroha_core/src/kura/tests/07j_certified_bundle_capacity_tests.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "ee511df2be0dbd7d2ed1ca5de1f87106fa25a5f3691eec5093daeb163b8fc212", "6fea10e48e85c5b733edaf31fb0656c40f9c14871c5a87c117d9d23ef83e5e81", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { assert_append_recovery_restart_rejects_one_under(false); assert_append_recovery_restart_rejects_one_under(true); }; #[test] sync lane_retirement_is_blocked_by_outstanding_certified_bundle_reservation, "lane_retirement_is_blocked_by_outstanding_certified_bundle_reservation", "crates/iroha_core/src/kura/tests/07j_certified_bundle_capacity_tests.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "ef0daab55589f1d89bfc288b105c47e9ca2b2b23759781715d657d9b5290eb39", "486615d68a1425e562815ee6c8b933e924e78da07b9c2330743f6976e990b8cd", "6fcb063aebe60742adbef5a97f99d3554c7e7fcaaceb26bbd3b49fb30b872b81", 1 => { let (temp_dir, config) = test_config("retirement blocker temp dir", BLOCKS_IN_MEMORY); let lane_config = two_lane_runtime_config(); let lane_id = LaneId::new(1); let lane = lane_config.entry(lane_id).expect("retirement blocker lane"); let (kura, _) = Kura::new(&config, &lane_config).expect("retirement blocker Kura"); let prepared = prepare_autonomous_certification_for_capacity(&kura, &lane_config, lane_id); fail_after_next_autonomous_certified_frontier_for_tests(); kura.persist_committed_lane_block_session(&prepared.session, &prepared.signer_pops) .expect_err("leave an outstanding composite reservation"); assert!( kura.certified_bundle_capacity_reserved_bytes() .expect("retirement blocker reservation") > 0 ); kura.preflight_retire_lane_storage(lane) .expect_err("lane retirement must not outrun composite publication capacity"); }; #[test] sync certified_bundle_preflight_rejects_lone_append_build_without_mutation, "certified_bundle_preflight_rejects_lone_append_build_without_mutation", "crates/iroha_core/src/kura/tests/07j_certified_bundle_capacity_tests.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "3d29f88e16aee1068f8ebe250a7c7c7f847a44b6a3545e3780265ba86e355d8e", "9cd89cf178ca225d35f0ce56166591e308d2cb4e2cc61bcacb5c9dd23de380c6", "353e37f0d1122c48b2f703ea662eebd6dcdeaae7dd00b91ac1bfe84e77e805f0", 2 => { let (temp_dir, config) = test_config("lone append-build temp dir", BLOCKS_IN_MEMORY); let lane_config = two_lane_runtime_config(); let lane_id = LaneId::new(1); let (kura, _) = Kura::new(&config, &lane_config).expect("lone append-build Kura"); let prepared = prepare_autonomous_certification_for_capacity(&kura, &lane_config, lane_id); let lane = lane_config.entry(lane_id).expect("lone-build lane"); let (_, index_path) = Kura::certified_lane_block_paths_for_entry(lane, temp_dir.path()); let build_path = Kura::bound_progress_append_build_path(&index_path); fs::write(&build_path, b"forged lone append build").expect("stage lone append build"); let tree_before = snapshot_regular_test_tree(temp_dir.path()); let reservations_before = kura.certified_bundle_capacity_reservations.lock().clone(); kura.persist_committed_lane_block_session(&prepared.session, &prepared.signer_pops) .expect_err("a lone unauthenticated append build must fail closed"); assert_eq!(snapshot_regular_test_tree(temp_dir.path()), tree_before); assert_eq!( *kura.certified_bundle_capacity_reservations.lock(), reservations_before ); }; #[test] sync certified_bundle_preflight_rejects_authenticated_mismatched_append_build, "certified_bundle_preflight_rejects_authenticated_mismatched_append_build", "crates/iroha_core/src/kura/tests/07j_certified_bundle_capacity_tests.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "ba8bd30eaedc8d7eb34a0b57333e5b8b6dc2b97a7419f826c8ce1a16cca4033d", "ad75fcc2299fe80b75599cfe4681536a809c33c28fef36a6bb63af7ee2ec161f", "353e37f0d1122c48b2f703ea662eebd6dcdeaae7dd00b91ac1bfe84e77e805f0", 2 => { let (temp_dir, config) = test_config("mismatched append-build temp dir", BLOCKS_IN_MEMORY); let lane_config = two_lane_runtime_config(); let lane_id = LaneId::new(1); let lane = lane_config .entry(lane_id) .expect("mismatched append-build lane"); let (kura, _) = Kura::new(&config, &lane_config).expect("mismatched append-build Kura"); let prepared = prepare_autonomous_certification_for_capacity(&kura, &lane_config, lane_id); fail_after_bound_progress_append_build_for_tests(0); kura.persist_committed_lane_block_session(&prepared.session, &prepared.signer_pops) .expect_err("leave exact certified append build"); let (_, index_path) = Kura::certified_lane_block_paths_for_entry(lane, temp_dir.path()); let build_path = Kura::bound_progress_append_build_path(&index_path); let mut intent = norito::decode_canonical::<BoundProgressAppendIntentV1>( &fs::read(&build_path).expect("read exact append build"), ) .expect("decode exact append build"); intent.payload_hash = Hash::new(b"another certified payload"); fs::write( &build_path, norito::encode_canonical(&intent.seal()).expect("encode mismatched sealed append build"), ) .expect("replace build with mismatched sealed intent"); let tree_before = snapshot_regular_test_tree(temp_dir.path()); let reservations_before = kura.certified_bundle_capacity_reservations.lock().clone(); kura.rebuild_certified_bundle_capacity_reservations_on_startup() .expect_err("sealed append build for another payload must fail closed"); assert_eq!(snapshot_regular_test_tree(temp_dir.path()), tree_before); assert_eq!( *kura.certified_bundle_capacity_reservations.lock(), reservations_before ); }; #[test] sync certified_bundle_preflight_checks_bad_older_history_beneath_exact_append_intent, "certified_bundle_preflight_checks_bad_older_history_beneath_exact_append_intent", "crates/iroha_core/src/kura/tests/07j_certified_bundle_capacity_tests.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "ae79181599f1bc175f4263bb588acf0234fad7459d0e73842561daa69a9c28d3", "29e28ce056be4c138d478dbe8477158d0eaabaa91d70ff81356fd7519f7be1b5", "3dab0b1a81e95a750ae98446117b6c54f9c1ec4d120e233fcea8096cfcd7aa5e", 4 => { let (temp_dir, config) = test_config("append preimage conflict temp dir", BLOCKS_IN_MEMORY); let lane_config = two_lane_runtime_config(); let lane_id = LaneId::new(1); let lane = lane_config.entry(lane_id).expect("append preimage lane"); let (first, first_pops) = sample_committed_lane_block_session_for_kura(lane_id, lane.dataspace_id, 1); let (second, second_pops) = sample_committed_lane_block_session_for_kura(lane_id, lane.dataspace_id, 2); let (kura, _) = test_kura_with_default_lane_markers(&config, &lane_config); kura.persist_committed_lane_block_session(&first, &first_pops) .expect("persist stable older certified history"); fail_next_bound_progress_append_data_sync_for_tests(); kura.persist_committed_lane_block_session(&second, &second_pops) .expect_err("leave exact current certified append intent"); let (data_path, index_path) = Kura::certified_lane_block_paths_for_entry(lane, temp_dir.path()); let intent_path = Kura::bound_progress_append_intent_path(&index_path); assert!(intent_path.exists()); let mut data = fs::read(&data_path).expect("read certified pair with append suffix"); data[0] ^= 1; fs::write(&data_path, data).expect("corrupt only older stable certified payload"); let tree_before = snapshot_regular_test_tree(temp_dir.path()); let reservations_before = kura.certified_bundle_capacity_reservations.lock().clone(); kura.rebuild_certified_bundle_capacity_reservations_on_startup() .expect_err("bad older history beneath an exact intent must fail before repair"); assert_eq!(snapshot_regular_test_tree(temp_dir.path()), tree_before); assert!(intent_path.exists()); assert_eq!( *kura.certified_bundle_capacity_reservations.lock(), reservations_before ); }; #[test] sync certified_bundle_stale_incarnation_reservation_blocks_aba_without_mutation, "certified_bundle_stale_incarnation_reservation_blocks_aba_without_mutation", "crates/iroha_core/src/kura/tests/07j_certified_bundle_capacity_tests.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "42ac77c82990dbbafedeb7e12b5abf9e871b37f8dbf9b990d1608a6c34767c4c", "78f9852dbf5ffcd88416550ac0b0e5d04bb619bc172398b49986ced0d15ad252", "353e37f0d1122c48b2f703ea662eebd6dcdeaae7dd00b91ac1bfe84e77e805f0", 2 => { let (temp_dir, config) = test_config("ABA reservation temp dir", BLOCKS_IN_MEMORY); let lane_config = two_lane_runtime_config(); let lane_id = LaneId::new(1); let (kura, _) = Kura::new(&config, &lane_config).expect("ABA reservation Kura"); let prepared = prepare_autonomous_certification_for_capacity(&kura, &lane_config, lane_id); let mut stale_plan = prepared.plan.clone(); stale_plan.identity.lane_incarnation = Hash::new(b"retired composite incarnation"); let stale_identity = stale_plan.identity; kura.certified_bundle_capacity_reservations.lock().insert( stale_identity, CertifiedBundleCapacityReservation { outstanding_components: stale_plan.component_bytes.keys().copied().collect(), plan: stale_plan, }, ); let reservations_before = kura.certified_bundle_capacity_reservations.lock().clone(); let tree_before = snapshot_regular_test_tree(temp_dir.path()); kura.persist_committed_lane_block_session(&prepared.session, &prepared.signer_pops) .expect_err("a stale same-route reservation must block lane-ID ABA"); assert_eq!(snapshot_regular_test_tree(temp_dir.path()), tree_before); assert_eq!( *kura.certified_bundle_capacity_reservations.lock(), reservations_before ); }; #[test] sync certified_bundle_startup_rebuild_publishes_nothing_on_late_route_error, "certified_bundle_startup_rebuild_publishes_nothing_on_late_route_error", "crates/iroha_core/src/kura/tests/07j_certified_bundle_capacity_tests.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "855196a5a64b5a437980e75e491ee8802e8ce6e1ced1c9ea0757d630ca087526", "647027dcb4207970742f5f4cede73c08072d9fdbf6e71685fd215630207c9133", "f92cfabe1055521abfb4cff71c46d7090779af8db8eb455442903fc787256dcd", 2 => { let (temp_dir, config) = test_config("late-route rebuild temp dir", BLOCKS_IN_MEMORY); let lane0 = ModelLaneConfig::default(); let lane1 = ModelLaneConfig { id: LaneId::new(1), alias: "beta".to_owned(), ..ModelLaneConfig::default() }; let lane2 = ModelLaneConfig { id: LaneId::new(2), alias: "gamma".to_owned(), ..ModelLaneConfig::default() }; let catalog = LaneCatalog::new(nonzero!(3_u32), vec![lane0, lane1, lane2]).expect("three-lane catalog"); let lane_config = RuntimeLaneConfig::from_catalog(&catalog); let (kura, _) = Kura::new(&config, &lane_config).expect("late-route rebuild Kura"); let prepared = prepare_autonomous_certification_for_capacity(&kura, &lane_config, LaneId::new(1)); fail_after_next_autonomous_certified_frontier_for_tests(); kura.persist_committed_lane_block_session(&prepared.session, &prepared.signer_pops) .expect_err("leave a valid first-route frontier obligation"); let reservations_before = kura.certified_bundle_capacity_reservations.lock().clone(); assert_eq!(reservations_before.len(), 1); let lane2 = lane_config .entry(LaneId::new(2)) .expect("late failing lane"); let (late_frontier_path, _) = Kura::latest_certified_lane_block_frontier_paths_for_entry(lane2, temp_dir.path()); fs::write(&late_frontier_path, b"malformed late-route frontier") .expect("stage malformed late-route frontier"); kura.rebuild_certified_bundle_capacity_reservations_on_startup() .expect_err("late-route conflict must fail the whole rebuild"); assert_eq!( *kura.certified_bundle_capacity_reservations.lock(), reservations_before, "a late rebuild error must not publish a partial replacement map" ); });
