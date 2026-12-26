//! Delayed, replayed and conflicting SoraCloud writes are refused without changing state.

use super::*;
use crate::state::deserialize::decode_world_component_for_testing;
use iroha_data_model::soracloud::SORA_INROU_HOST_ADVERT_MAX_LIFETIME_MS_V1 as MAX_ADVERT_MS;

const CONFIG: &str = "app/mode";
const SECRET: &str = "app/token";

fn name(value: &str) -> iroha_model_base::name::Name {
    value.parse().expect("valid name")
}

fn signed(payload: &[u8]) -> ManifestProvenance {
    ManifestProvenance {
        signer: ALICE_KEYPAIR.public_key().clone(),
        signature: checked_signature(ALICE_KEYPAIR.private_key(), payload),
    }
}

fn deploy(
    stx: &mut StateTransaction<'_, '_>,
    bundle: &SoraDeploymentBundleV1,
    configs: BTreeMap<String, Json>,
    secrets: BTreeMap<String, SecretEnvelopeV1>,
) -> Result<(), InstructionExecutionError> {
    let precondition = SoraServiceMutationPreconditionV1::ServiceAbsent;
    let payload = iroha_data_model::soracloud::encode_bundle_with_materials_provenance_payload(
        bundle,
        &configs,
        &secrets,
        &precondition,
    )
    .expect("bundle payload");
    isi::DeploySoracloudService {
        bundle: bundle.clone(),
        initial_service_configs: configs,
        initial_service_secrets: secrets,
        precondition,
        provenance: signed(&payload),
    }
    .execute(&ALICE_ID, stx)
}

fn upgrade(
    stx: &mut StateTransaction<'_, '_>,
    bundle: &SoraDeploymentBundleV1,
) -> Result<(), InstructionExecutionError> {
    let precondition = current_revision_precondition(stx, &bundle.service.service_name);
    isi::UpgradeSoracloudService {
        bundle: bundle.clone(),
        initial_service_configs: BTreeMap::new(),
        initial_service_secrets: BTreeMap::new(),
        provenance: bundle_provenance_with_precondition(bundle, &precondition),
        precondition,
    }
    .execute(&ALICE_ID, stx)
}

fn set_config(
    stx: &mut StateTransaction<'_, '_>,
    service: &iroha_model_base::name::Name,
    value: &str,
) -> Result<(), InstructionExecutionError> {
    let value_json = Json::new(value.to_owned());
    let payload = iroha_data_model::soracloud::encode_set_service_config_provenance_payload(
        service.as_ref(),
        CONFIG,
        &value_json,
    )
    .expect("config payload");
    isi::SetSoracloudServiceConfig {
        service_name: service.clone(),
        config_name: CONFIG.to_owned(),
        value_json,
        provenance: signed(&payload),
    }
    .execute(&ALICE_ID, stx)
}

fn delete_config(
    stx: &mut StateTransaction<'_, '_>,
    service: &iroha_model_base::name::Name,
) -> Result<(), InstructionExecutionError> {
    let payload = iroha_data_model::soracloud::encode_delete_service_config_provenance_payload(
        service.as_ref(),
        CONFIG,
    )
    .expect("config payload");
    isi::DeleteSoracloudServiceConfig {
        service_name: service.clone(),
        config_name: CONFIG.to_owned(),
        provenance: signed(&payload),
    }
    .execute(&ALICE_ID, stx)
}

fn delete_secret(
    stx: &mut StateTransaction<'_, '_>,
    service: &iroha_model_base::name::Name,
) -> Result<(), InstructionExecutionError> {
    let payload = iroha_data_model::soracloud::encode_delete_service_secret_provenance_payload(
        service.as_ref(),
        SECRET,
    )
    .expect("secret payload");
    isi::DeleteSoracloudServiceSecret {
        service_name: service.clone(),
        secret_name: SECRET.to_owned(),
        provenance: signed(&payload),
    }
    .execute(&ALICE_ID, stx)
}

fn deployment(
    stx: &StateTransaction<'_, '_>,
    service: &iroha_model_base::name::Name,
) -> SoraServiceDeploymentStateV1 {
    stx.world
        .soracloud_service_deployments
        .get(service)
        .expect("deployed service")
        .clone()
}

/// Start a canary whose baseline needs one config and one secret that the candidate does not.
fn start_canary_with_baseline_materials(
    stx: &mut StateTransaction<'_, '_>,
) -> Result<iroha_model_base::name::Name, InstructionExecutionError> {
    let mut baseline = sample_bundle("portal", "1.0.0", 0);
    baseline.container.required_config_names = vec![CONFIG.to_owned()];
    baseline.container.required_secret_names = vec![SECRET.to_owned()];
    baseline.service.container.manifest_hash = baseline.container_manifest_hash();
    deploy(
        stx,
        &baseline,
        BTreeMap::from([(CONFIG.to_owned(), Json::new("one".to_owned()))]),
        BTreeMap::from([(SECRET.to_owned(), sample_service_secret_envelope())]),
    )?;
    upgrade(stx, &sample_bundle("portal", "1.1.0", 25))?;
    Ok(baseline.service.service_name)
}

#[test]
fn deploy_refuses_a_public_route_that_a_live_service_holds() -> Result<(), eyre::Report> {
    permissioned_soracloud_transaction!(kura, state, state_block, stx);
    let holder = sample_bundle("portal", "1.0.0", 0);
    deploy(&mut stx, &holder, BTreeMap::new(), BTreeMap::new())?;
    let sequence = stx.world.soracloud_service_audit_events.len();

    let mut rival = sample_bundle("rival", "1.0.0", 0);
    rival.service.route = holder.service.route.clone();
    let error = deploy(&mut stx, &rival, BTreeMap::new(), BTreeMap::new())
        .expect_err("one public host and prefix must name one service");
    assert_invariant_contains(&error, "already belongs to service `portal`");
    assert!(
        stx.world
            .soracloud_service_deployments
            .get(&rival.service.service_name)
            .is_none()
    );
    assert_eq!(
        stx.world.soracloud_service_audit_events.len(),
        sequence,
        "a refused deploy writes no event"
    );

    // A deeper prefix on the same host, and an internal route, are separate claims.
    let route = rival.service.route.as_mut().expect("fixture route");
    route.path_prefix = "/api/rival".to_owned();
    deploy(&mut stx, &rival, BTreeMap::new(), BTreeMap::new())?;
    let mut internal = sample_bundle("internal", "1.0.0", 0);
    internal.service.route = holder.service.route;
    internal
        .service
        .route
        .as_mut()
        .expect("fixture route")
        .visibility = SoraRouteVisibilityV1::Internal;
    deploy(&mut stx, &internal, BTreeMap::new(), BTreeMap::new())?;
    Ok(())
}

#[test]
fn only_an_expired_lease_gives_up_its_public_route() -> Result<(), eyre::Report> {
    permissioned_soracloud_transaction!(kura, state, state_block, stx);
    let holder = sample_hosted_http_service_bundle("portal", "1.0.0", 0);
    deploy(&mut stx, &holder, BTreeMap::new(), BTreeMap::new())?;
    let mut rival = sample_bundle("rival", "1.0.0", 0);
    rival.service.route = holder.service.route.clone();

    let height = stx.block_height();
    let lease = |stx: &mut StateTransaction<'_, '_>, status, expires| {
        let lease = stx
            .world
            .soracloud_service_deployments
            .get_mut(&holder.service.service_name)
            .expect("deployed service")
            .service_lease
            .as_mut()
            .expect("hosted lease");
        lease.status = status;
        lease.lease_expires_height = expires;
    };
    lease(&mut stx, SoraServiceLeaseStatusV1::Exhausted, height + 1);
    let error = deploy(&mut stx, &rival, BTreeMap::new(), BTreeMap::new())
        .expect_err("an exhausted lease keeps its route until it expires");
    assert_invariant_contains(&error, "already belongs to service `portal`");
    lease(&mut stx, SoraServiceLeaseStatusV1::Expired, height);
    deploy(&mut stx, &rival, BTreeMap::new(), BTreeMap::new())?;
    Ok(())
}

#[test]
fn canary_keeps_the_materials_that_its_baseline_needs() -> Result<(), eyre::Report> {
    permissioned_soracloud_transaction!(kura, state, state_block, stx);
    let service = start_canary_with_baseline_materials(&mut stx)?;
    let before = deployment(&stx, &service);
    for error in [
        delete_config(&mut stx, &service).expect_err("the baseline still needs its config"),
        delete_secret(&mut stx, &service).expect_err("the baseline still needs its secret"),
    ] {
        assert_invariant_contains(&error, "canary baseline `1.0.0` still needs its materials");
    }
    assert_eq!(deployment(&stx, &service), before);
    set_config(&mut stx, &service, "two")?;

    next_rollout_step(&stx, &service, true, Some(100), Hash::new(b"promote"))
        .execute(&ALICE_ID, &mut stx)?;
    delete_config(&mut stx, &service)?;
    delete_secret(&mut stx, &service)?;
    Ok(())
}

#[test]
fn rollback_names_the_exact_current_revision() -> Result<(), eyre::Report> {
    permissioned_soracloud_transaction!(kura, state, state_block, stx);
    let first = sample_bundle("portal", "1.0.0", 0);
    let service = first.service.service_name.clone();
    deploy(&mut stx, &first, BTreeMap::new(), BTreeMap::new())?;
    let of_first = current_revision_precondition(&stx, &service);
    upgrade(&mut stx, &sample_bundle("portal", "1.1.0", 100))?;
    let of_second = current_revision_precondition(&stx, &service);

    let absent = SoraServiceMutationPreconditionV1::ServiceAbsent;
    let error = signed_rollback(&service, "1.0.0", absent)
        .execute(&ALICE_ID, &mut stx)
        .expect_err("a rollback needs an exact precondition");
    assert_invalid_parameter_contains(&error, "requires a signed `ExactCurrentRevision`");
    set_config(&mut stx, &service, "one")?;
    let current = deployment(&stx, &service);
    for stale in [of_first, of_second] {
        let error = signed_rollback(&service, "1.0.0", stale)
            .execute(&ALICE_ID, &mut stx)
            .expect_err("the revision or its config changed after signing");
        assert_invariant_contains(&error, "rollback precondition failed");
    }
    // The signature covers the precondition.
    let exact = rollback_from_current(&stx, &service, "1.0.0");
    let mut swapped = signed_rollback(
        &service,
        "1.0.0",
        exact_service_revision_precondition(&first, 1),
    );
    swapped.precondition = exact.precondition.clone();
    swapped
        .execute(&ALICE_ID, &mut stx)
        .expect_err("another precondition must not reuse the signature");
    assert_eq!(deployment(&stx, &service), current);

    exact.clone().execute(&ALICE_ID, &mut stx)?;
    let rolled_back = deployment(&stx, &service);
    assert_eq!(rolled_back.current_service_version, "1.0.0");
    let error = exact
        .execute(&ALICE_ID, &mut stx)
        .expect_err("a repeated rollback names a revision that has ended");
    assert_invariant_contains(&error, "rollback precondition failed");
    assert_eq!(deployment(&stx, &service), rolled_back);
    Ok(())
}

#[test]
fn automatic_rollback_makes_the_checks_of_a_signed_rollback() -> Result<(), eyre::Report> {
    permissioned_soracloud_transaction!(kura, state, state_block, stx);
    let service = start_canary_with_baseline_materials(&mut stx)?;
    let fail = |stx: &mut StateTransaction<'_, '_>| {
        next_rollout_step(stx, &service, false, None, Hash::new(b"unhealthy"))
            .execute(&ALICE_ID, stx)
    };
    fail(&mut stx)?;
    let healthy_row = deployment(&stx, &service);
    let events = stx.world.soracloud_service_audit_events.len();

    // Direct writes stand in for a state in which the baseline can no longer run.
    let mut stripped = healthy_row.clone();
    stripped.service_configs.clear();
    stx.world
        .soracloud_service_deployments
        .insert(service.clone(), stripped.clone());
    fail(&mut stx).expect_err("the baseline has lost a required config");
    assert_eq!(deployment(&stx, &service), stripped);
    assert_eq!(stx.world.soracloud_service_audit_events.len(), events);
    stx.world
        .soracloud_service_deployments
        .insert(service.clone(), healthy_row.clone());

    let baseline_key = (service.as_ref().to_owned(), "1.0.0".to_owned());
    let baseline = stx
        .world
        .soracloud_service_revisions
        .get(&baseline_key)
        .expect("baseline revision")
        .clone();
    let mut unsupported = baseline.clone();
    unsupported.service.state_bindings[0].encryption = SoraStateEncryptionV1::FheCiphertext;
    stx.world
        .soracloud_service_revisions
        .insert(baseline_key.clone(), unsupported);
    let error = fail(&mut stx).expect_err("this chain does not run FHE revisions");
    assert_invalid_parameter_contains(&error, "soracloud_fhe_unavailable");
    assert_eq!(deployment(&stx, &service), healthy_row);
    stx.world
        .soracloud_service_revisions
        .insert(baseline_key, baseline);

    fail(&mut stx)?;
    assert_eq!(deployment(&stx, &service).current_service_version, "1.0.0");
    Ok(())
}

#[test]
fn rollout_step_continues_the_exact_last_step() -> Result<(), eyre::Report> {
    permissioned_soracloud_transaction!(kura, state, state_block, stx);
    deploy(
        &mut stx,
        &sample_bundle("portal", "1.0.0", 0),
        BTreeMap::new(),
        BTreeMap::new(),
    )?;
    upgrade(&mut stx, &sample_bundle("portal", "1.1.0", 25))?;
    let service = name("portal");
    let step = next_rollout_step(&stx, &service, false, None, Hash::new(b"unhealthy"));
    step.clone().execute(&ALICE_ID, &mut stx)?;
    let after_one = deployment(&stx, &service);
    let error = step
        .execute(&ALICE_ID, &mut stx)
        .expect_err("one report must not count as two failures");
    assert_invariant_contains(&error, "but the rollout is at sequence");
    assert_eq!(deployment(&stx, &service), after_one);
    assert_eq!(after_one.current_service_version, "1.1.0");
    assert_eq!(
        after_one
            .active_rollout
            .expect("canary continues")
            .health_failures,
        1
    );
    Ok(())
}

#[test]
fn unhealthy_steps_add_up_only_inside_the_health_window() -> Result<(), eyre::Report> {
    permissioned_soracloud_state!(kura, state);
    let service = name("portal");
    soracloud_transaction_at!(state, start_header, start_block, start_tx, 1_000);
    deploy(
        &mut start_tx,
        &sample_bundle("portal", "1.0.0", 0),
        BTreeMap::new(),
        BTreeMap::new(),
    )?;
    upgrade(&mut start_tx, &sample_bundle("portal", "1.1.0", 25))?;
    start_tx.apply();
    start_block.commit_world_overlay_for_testing()?;

    // The fixture window is 30 seconds and two failures roll the canary back.
    for (at_ms, failures, version) in [
        (31_000, 1, "1.1.0"),
        (61_001, 1, "1.1.0"),
        (91_001, 2, "1.0.0"),
    ] {
        soracloud_transaction_at!(state, header, state_block, stx, at_ms);
        next_rollout_step(&stx, &service, false, None, Hash::new(b"unhealthy"))
            .execute(&ALICE_ID, &mut stx)?;
        let row = deployment(&stx, &service);
        assert_eq!(row.current_service_version, version, "at {at_ms} ms");
        assert_eq!(
            row.last_rollout.expect("retained rollout").health_failures,
            failures,
            "at {at_ms} ms"
        );
        stx.apply();
        state_block.commit_world_overlay_for_testing()?;
        decode_world_component_for_testing(&state.world)
            .expect("restore replays the same window rule");
    }
    Ok(())
}

fn advertise(
    stx: &mut StateTransaction<'_, '_>,
    advertised_at_ms: u64,
    expires_at_ms: u64,
) -> Result<(), InstructionExecutionError> {
    let capability =
        sample_inrou_host_capability(ALICE_ID.clone(), advertised_at_ms, expires_at_ms);
    isi::AdvertiseSoracloudInrouHost {
        provenance: inrou_host_advertise_provenance(&capability),
        capability,
    }
    .execute(&ALICE_ID, stx)
}

fn withdraw(
    stx: &mut StateTransaction<'_, '_>,
    advertised_at_ms: u64,
) -> Result<(), InstructionExecutionError> {
    isi::WithdrawSoracloudInrouHost {
        validator_account_id: ALICE_ID.clone(),
        advertised_at_ms,
        provenance: inrou_host_withdraw_provenance_for(&ALICE_KEYPAIR, &ALICE_ID, advertised_at_ms),
    }
    .execute(&ALICE_ID, stx)
}

fn alice_advert(stx: &StateTransaction<'_, '_>) -> SoraInrouHostCapabilityRecordV1 {
    stx.world
        .soracloud_inrou_host_capabilities
        .get(&ALICE_ID)
        .expect("retained advert")
        .clone()
}

#[test]
fn host_adverts_are_newer_live_and_bounded() -> Result<(), eyre::Report> {
    permissioned_soracloud_state!(kura, state);
    soracloud_transaction_at!(state, header, state_block, stx, 150);
    advertise(&mut stx, 100, 400)?;
    let accepted = alice_advert(&stx);
    for (advertised, expires, reason) in [
        (10, 90, "already expired"),
        (101, 150, "already expired"),
        (90, 500, "must be newer"),
        (100, 500, "must be newer"),
        (101, 102 + MAX_ADVERT_MS, "heartbeat_expires_at_ms"),
        (150, u64::MAX, "heartbeat_expires_at_ms"),
        (151, 151 + MAX_ADVERT_MS, "maximum advert lifetime"),
    ] {
        let error = advertise(&mut stx, advertised, expires).expect_err(reason);
        assert_invalid_parameter_contains(&error, reason);
        assert_eq!(alice_advert(&stx), accepted, "{advertised}..{expires}");
    }
    advertise(&mut stx, 150, 150 + MAX_ADVERT_MS)?;
    Ok(())
}

#[test]
fn withdrawal_names_its_advert_and_still_fences_older_ones() -> Result<(), eyre::Report> {
    permissioned_soracloud_state!(kura, state);
    soracloud_transaction_at!(state, header, state_block, stx, 150);
    withdraw(&mut stx, 100).expect_err("there is no advert to withdraw");
    advertise(&mut stx, 100, 400)?;
    advertise(&mut stx, 120, 420)?;
    let latest = alice_advert(&stx);
    let error = withdraw(&mut stx, 100).expect_err("a delayed withdrawal names an older advert");
    assert_invariant_contains(&error, "must name the last accepted advert");
    assert_eq!(alice_advert(&stx), latest);

    withdraw(&mut stx, 120)?;
    let ended = alice_advert(&stx);
    assert!(ended.is_withdrawn());
    for advertised in [100, 120] {
        let error = advertise(&mut stx, advertised, 420)
            .expect_err("a delayed advert must not undo the withdrawal");
        assert_invalid_parameter_contains(&error, "must be newer");
    }
    withdraw(&mut stx, 120).expect_err("the advert has already ended");
    assert_eq!(alice_advert(&stx), ended);
    advertise(&mut stx, 121, 420)?;
    assert!(alice_advert(&stx).can_host_replicas_at(150));
    Ok(())
}

#[test]
fn host_sweep_follows_the_selected_owner_until_the_exact_watermark() -> Result<(), eyre::Report> {
    let deadline = 100 + MAX_ADVERT_MS;
    for governed in [false, true] {
        for (withdrawn, rotated) in [(false, false), (false, true), (true, true)] {
            permissioned_soracloud_state!(kura, state);
            if governed {
                activate_inrou_watermarks(&state);
            }
            soracloud_transaction_at!(state, header, block, seed, 100);
            advertise(&mut seed, 100, 150)?;
            let mut original = alice_advert(&seed);
            if withdrawn {
                withdraw(&mut seed, 100)?;
            }
            if rotated {
                seed.world
                    .public_lane_validators
                    .get_mut(&(LaneId::SINGLE, ALICE_ID.clone()))
                    .expect("active validator fixture")
                    .peer_id = PeerId::from(BOB_KEYPAIR.public_key().clone());
                // A retained unbound host must be marked withdrawn, even before expiry.
                original.withdraw();
            }
            seed.apply();
            block.commit_world_overlay_for_testing()?;

            for now in [149, 150, deadline - 1, deadline] {
                soracloud_transaction_at!(state, sweep_header, sweep_block, tx, now);
                if now == 150 && !rotated {
                    // A different validator's first advert also sweeps the expired row.
                    Register::account(Account::new(BOB_ID.clone()))
                        .execute(&SAMPLE_GENESIS_ACCOUNT_ID, &mut tx)?;
                    record_signer(&mut tx, &BOB_KEYPAIR);
                    insert_active_public_lane_validator(&mut tx, BOB_ID.clone(), 500);
                    let capability = sample_inrou_host_capability(BOB_ID.clone(), now, now + 100);
                    isi::AdvertiseSoracloudInrouHost {
                        provenance: inrou_host_advertise_provenance_for(&BOB_KEYPAIR, &capability),
                        capability,
                    }
                    .execute(&BOB_ID, &mut tx)?;
                } else {
                    isi::ReconcileSoracloudInrouPlacements.execute(&ALICE_ID, &mut tx)?;
                }
                let live = !rotated && now < 150;
                let retain = now < deadline && (live || withdrawn || governed);
                let row = tx.world.soracloud_inrou_host_capabilities.get(&ALICE_ID);
                assert_eq!(
                    row,
                    retain.then_some(&original),
                    "governed={governed} withdrawn={withdrawn} rotated={rotated} now={now}"
                );
                assert_eq!(row.is_some_and(|h| h.can_host_replicas_at(now)), live);
                tx.apply();
                sweep_block.commit_world_overlay_for_testing()?;
            }
        }
    }
    Ok(())
}

#[test]
fn missing_advert_binding_refuses_reconciliation_and_rolls_back_withdrawal()
-> Result<(), eyre::Report> {
    permissioned_soracloud_state!(kura, state);
    soracloud_transaction_at!(state, header, block, seed, 100);
    advertise(&mut seed, 100, 150)?;
    let before = alice_advert(&seed);
    seed.apply();
    block.commit_world_overlay_for_testing()?;

    soracloud_transaction_at!(state, next_header, next_block, sweep, 150);
    let mut invalid = sweep.world.runtime_selection().clone();
    invalid
        .bindings
        .retain(|binding| binding.wire_id != "soracloud::AdvertiseSoracloudInrouHost");
    sweep
        .world
        .runtime_selection
        .set_executing(Some(invalid.clone()));
    let error = isi::ReconcileSoracloudInrouPlacements
        .execute(&ALICE_ID, &mut sweep)
        .expect_err("missing advert binding");
    assert_invariant_contains(&error, "invalid Inrou host selection");
    assert_eq!(alice_advert(&sweep), before);
    drop(sweep);

    let mut failed = next_block.transaction();
    set_current_transaction_hash(&mut failed, b"withdraw-without-advert-owner");
    failed.world.runtime_selection.set_executing(Some(invalid));
    let error = withdraw(&mut failed, 100).expect_err("selection fails after staging withdrawal");
    assert_invariant_contains(&error, "invalid Inrou host selection");
    drop(failed);
    let restored = next_block.transaction();
    assert_eq!(alice_advert(&restored), before);
    Ok(())
}

fn observe(
    stx: &mut StateTransaction<'_, '_>,
    state: &SoraInrouReplicaRuntimeStateV1,
) -> Result<(), InstructionExecutionError> {
    isi::SetSoracloudInrouReplicaRuntimeState {
        state: state.clone(),
    }
    .execute(&ALICE_ID, stx)
}

#[test]
fn replica_observations_only_move_forward() -> Result<(), eyre::Report> {
    permissioned_soracloud_state!(kura, state);
    soracloud_transaction_at!(state, header, state_block, stx, 1_000);
    let (_, mut observed) = seed_active_inrou_replica_runtime_fixture(&mut stx, "portal", "1.0.0")?;
    let service = observed.service_name.clone();
    let key = inrou_replica_runtime_key(&service, "1.0.0", observed.replica_slot);
    observed.updated_at_ms = 500;
    observe(&mut stx, &observed)?;
    let later = |change: &dyn Fn(&mut SoraInrouReplicaRuntimeStateV1)| {
        let mut next = observed.clone();
        next.updated_at_ms = 501;
        change(&mut next);
        next
    };
    for (next, reason) in [
        (later(&|next| next.updated_at_ms = 500), "is not newer"),
        (later(&|next| next.updated_at_ms = 499), "is not newer"),
        (
            later(&|next| next.updated_at_ms = 1_001),
            "later than the block time",
        ),
        (
            later(&|next| next.process_generation = 2),
            "describes process generation 2 but the service runs generation 1",
        ),
        (
            later(&|next| next.config_generation = 1),
            "claims config generation 1 but the service is at generation 0",
        ),
    ] {
        let error = observe(&mut stx, &next).expect_err(reason);
        assert_invalid_parameter_contains(&error, reason);
        assert_eq!(
            stx.world.soracloud_inrou_replica_runtime.get(&key),
            Some(&observed)
        );
    }

    // A config change leaves the row, so readers can see that the guest has the older generation.
    set_config(&mut stx, &service, "two")?;
    assert_eq!(deployment(&stx, &service).config_generation, 1);
    assert_eq!(
        stx.world.soracloud_inrou_replica_runtime.get(&key),
        Some(&observed)
    );
    observe(&mut stx, &later(&|next| next.config_generation = 1))?;
    let error = observe(&mut stx, &later(&|next| next.updated_at_ms = 502))
        .expect_err("a guest does not return to an older config generation");
    assert_invalid_parameter_contains(&error, "is not newer");
    Ok(())
}

#[test]
fn replica_clear_removes_only_the_observation_it_names() -> Result<(), eyre::Report> {
    permissioned_soracloud_state!(kura, state);
    soracloud_transaction_at!(state, header, state_block, stx, 1_000);
    let (_, mut observed) = seed_active_inrou_replica_runtime_fixture(&mut stx, "portal", "1.0.0")?;
    observe(&mut stx, &observed)?;
    let clear =
        |observed: &SoraInrouReplicaRuntimeStateV1| isi::ClearSoracloudInrouReplicaRuntimeState {
            service_name: observed.service_name.clone(),
            service_version: observed.service_version.clone(),
            replica_slot: observed.replica_slot,
            expected_placement_incarnation: observed.placement_incarnation,
            expected_process_generation: observed.process_generation,
            expected_updated_at_ms: observed.updated_at_ms,
        };
    let delayed = clear(&observed);
    observed.updated_at_ms = 600;
    observe(&mut stx, &observed)?;
    let exact = clear(&observed);
    let mut other_process = exact.clone();
    other_process.expected_process_generation = 2;
    let mut other_placement = exact.clone();
    other_placement.expected_placement_incarnation = Hash::new(b"another placement");
    let key = inrou_replica_runtime_key(&observed.service_name, "1.0.0", observed.replica_slot);
    for stale in [delayed, other_process, other_placement] {
        let error = stale
            .execute(&ALICE_ID, &mut stx)
            .expect_err("a clear must name the retained observation");
        assert_invalid_parameter_contains(&error, "does not name the retained observation");
        assert_eq!(
            stx.world.soracloud_inrou_replica_runtime.get(&key),
            Some(&observed)
        );
    }
    exact.clone().execute(&ALICE_ID, &mut stx)?;
    assert!(
        stx.world
            .soracloud_inrou_replica_runtime
            .get(&key)
            .is_none()
    );
    exact.execute(&ALICE_ID, &mut stx)?;
    Ok(())
}

/// Restore the committed state after `corrupt` and return the error text, if any.
fn restore_after(
    build: impl FnOnce(&mut StateTransaction<'_, '_>) -> Result<(), InstructionExecutionError>,
    corrupt: impl FnOnce(&mut StateTransaction<'_, '_>),
) -> Result<Option<String>, eyre::Report> {
    permissioned_soracloud_state!(kura, state);
    soracloud_transaction_at!(state, header, state_block, stx, 1_000);
    build(&mut stx)?;
    corrupt(&mut stx);
    stx.apply();
    state_block.commit_world_overlay_for_testing()?;
    Ok(decode_world_component_for_testing(&state.world)
        .err()
        .map(|error| format!("{error:?}")))
}

#[test]
fn restore_refuses_rows_that_the_handlers_cannot_write() -> Result<(), eyre::Report> {
    fn hosted(stx: &mut StateTransaction<'_, '_>) -> Result<(), InstructionExecutionError> {
        let (_, observed) = seed_active_inrou_replica_runtime_fixture(stx, "portal", "1.0.0")?;
        observe(stx, &observed)
    }
    fn canary(stx: &mut StateTransaction<'_, '_>) -> Result<(), InstructionExecutionError> {
        start_canary_with_baseline_materials(stx).map(|_| ())
    }
    fn replica<'a>(
        stx: &'a mut StateTransaction<'_, '_>,
    ) -> &'a mut SoraInrouReplicaRuntimeStateV1 {
        let key = inrou_replica_runtime_key(&name("portal"), "1.0.0", 1);
        stx.world
            .soracloud_inrou_replica_runtime
            .get_mut(&key)
            .expect("replica observation")
    }
    assert_eq!(restore_after(hosted, |_| {})?, None);
    assert_eq!(restore_after(canary, |_| {})?, None);
    let refusals = [
        (
            restore_after(hosted, |stx| replica(stx).process_generation = 2)?,
            "must describe the current process",
        ),
        (
            restore_after(hosted, |stx| replica(stx).config_generation = 1)?,
            "must describe the current process",
        ),
        (
            restore_after(hosted, |stx| {
                stx.world
                    .soracloud_service_deployments
                    .get_mut(&name("portal"))
                    .expect("deployed service")
                    .lease_volume_states[0]
                    .authoritative_generation = 2;
            })?,
            "must equal 1",
        ),
        (
            restore_after(hosted, |stx| {
                stx.world
                    .soracloud_inrou_host_capabilities
                    .get_mut(&ALICE_ID)
                    .expect("host advert")
                    .withdraw();
            })?,
            "live capability",
        ),
        (
            restore_after(canary, |stx| {
                stx.world
                    .soracloud_service_deployments
                    .get_mut(&name("portal"))
                    .expect("deployed service")
                    .service_configs
                    .clear();
            })?,
            "do not satisfy its canary baseline",
        ),
    ];
    for (error, reason) in refusals {
        let error = error.expect(reason);
        assert!(error.contains(reason), "expected `{reason}` in: {error}");
    }
    Ok(())
}
