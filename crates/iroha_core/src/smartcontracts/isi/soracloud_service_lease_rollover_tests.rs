//! Check reporter-table capacity through real three-host revision switches and usage reports.

use super::*;

fn seed_three_reporters(
    stx: &mut StateTransaction<'_, '_>,
    count: usize,
    last_open: bool,
) -> Result<(SoraDeploymentBundleV1, SoraInrouServicePlacementRecordV1), eyre::Report> {
    for (validator, signer) in [
        (&*BOB_ID, &*BOB_KEYPAIR),
        (&*CARPENTER_ID, &*iroha_test_samples::CARPENTER_KEYPAIR),
    ] {
        Register::account(Account::new(validator.clone()))
            .execute(&SAMPLE_GENESIS_ACCOUNT_ID, stx)?;
        record_signer(stx, signer);
        insert_active_public_lane_validator(stx, validator.clone(), 500);
    }
    for validator in [&*ALICE_ID, &*BOB_ID, &*CARPENTER_ID] {
        let capability = sample_inrou_host_capability(validator.clone(), 1, u64::MAX);
        stx.world
            .soracloud_inrou_host_capabilities
            .insert(validator.clone(), capability);
    }
    let mut baseline = sample_hosted_http_service_bundle("rollover", "retired-1364", 0);
    baseline.service.replicas = NonZeroU16::new(3).unwrap();
    baseline.service.rollout.max_unavailable_replicas = 3;
    isi::DeploySoracloudService {
        bundle: baseline.clone(),
        initial_service_configs: BTreeMap::new(),
        initial_service_secrets: BTreeMap::new(),
        precondition: SoraServiceMutationPreconditionV1::ServiceAbsent,
        provenance: bundle_provenance(&baseline),
    }
    .execute(&ALICE_ID, stx)?;
    let name = &baseline.service.service_name;
    let record = stx
        .world
        .soracloud_inrou_service_placements
        .get(&(name.to_string(), baseline.service.service_version.clone()))
        .expect("real placements")
        .clone();
    assert_eq!(record.placements.len(), 3);

    // Keep canonical revision/slot order without executing 1,365 prior releases.
    let height = stx.block_height();
    let deployment = stx
        .world
        .soracloud_service_deployments
        .get_mut(name)
        .unwrap();
    let lease = deployment.service_lease.as_mut().unwrap();
    let epoch = lease.reporting_epoch;
    lease.egress_reporter_checkpoints = (0..count)
        .map(|index| SoraServiceLeaseEgressCheckpointV1 {
            reporting_epoch: epoch,
            assignment: SoraServiceLeaseReporterAssignmentV1 {
                schema_version: SORA_SERVICE_LEASE_REPORTER_ASSIGNMENT_VERSION_V1,
                service_version: format!("retired-{:04}", index / 3),
                placement: record.placements[index % 3].clone(),
                placement_reconciled_at_ms: record.reconciled_at_ms,
            },
            accounted_egress_bytes: 1,
            last_updated_height: height,
            finalize_reporter: !last_open || index + 1 != count,
        })
        .collect();
    lease.refresh_accounted_egress_bytes().unwrap();
    deployment.validate_against_active_bundle(&baseline)?;
    Ok((baseline, record))
}

fn switch_revision(
    stx: &mut StateTransaction<'_, '_>,
    baseline: &SoraDeploymentBundleV1,
) -> Result<SoraDeploymentBundleV1, InstructionExecutionError> {
    let mut candidate = baseline.clone();
    candidate.service.service_version = "2.0.0".to_owned();
    let precondition = exact_service_revision_precondition(baseline, 1);
    isi::UpgradeSoracloudService {
        bundle: candidate.clone(),
        initial_service_configs: BTreeMap::new(),
        initial_service_secrets: BTreeMap::new(),
        precondition: precondition.clone(),
        provenance: bundle_provenance_with_precondition(&candidate, &precondition),
    }
    .execute(&ALICE_ID, stx)?;
    Ok(candidate)
}

fn report(
    stx: &mut StateTransaction<'_, '_>,
    bundle: &SoraDeploymentBundleV1,
    slot: &SoraInrouReplicaPlacementV1,
    epoch: u64,
    bytes: u64,
    terminal: bool,
) -> Result<(), InstructionExecutionError> {
    isi::ReportSoracloudServiceLeaseUsage {
        service_name: bundle.service.service_name.clone(),
        lease_started_height: slot.lease_started_height,
        reporting_epoch: epoch,
        active_service_version: bundle.service.service_version.clone(),
        replica_slot: slot.replica_slot,
        placement_incarnation: slot.placement_incarnation,
        replica_accounted_egress_bytes: bytes,
        finalize_reporter: terminal,
    }
    .execute(&slot.validator_account_id, stx)
}

#[test]
fn inrou_rollover_at_4095_waits_for_terminal_usage_then_opens_all_three_slots()
-> Result<(), eyre::Report> {
    permissioned_soracloud_transaction!(kura, state, block, stx);
    let (baseline, record) = seed_three_reporters(&mut stx, 4_095, true)?;
    let candidate = switch_revision(&mut stx, &baseline)?;
    let name = &baseline.service.service_name;
    let slots = &record.placements;
    let prior = stx
        .world
        .soracloud_service_deployments
        .get(name)
        .unwrap()
        .clone();
    let watermark = crate::soracloud_runtime::latest_soracloud_sequence(&stx.world);
    let error = report(&mut stx, &candidate, &slots[0], 1, 0, false)
        .expect_err("the first new reporter cannot take the last row");
    assert_invalid_parameter_contains(&error, "reporter checkpoints");
    let error = report(&mut stx, &candidate, &slots[0], 2, 0, false)
        .expect_err("the retiring reporter still owes its terminal delivery");
    assert_invalid_parameter_contains(&error, "must be finalized");
    assert_eq!(
        stx.world.soracloud_service_deployments.get(name),
        Some(&prior)
    );
    assert_eq!(
        crate::soracloud_runtime::latest_soracloud_sequence(&stx.world),
        watermark
    );

    report(&mut stx, &baseline, &slots[2], 1, 1, true)?;
    let error = report(&mut stx, &candidate, &slots[0], 2, 1, false)
        .expect_err("the rollover opener must still start at zero");
    assert_invalid_parameter_contains(&error, "at zero");
    report(&mut stx, &candidate, &slots[0], 2, 0, false)?;
    let event = latest_service_audit_event(&stx, name).unwrap();
    event.validate()?;
    let rollover = event.lease_reporting_epoch_rollover.unwrap();
    assert_eq!(rollover.finalized_checkpoint_count, 4_095);
    assert_eq!(rollover.settled_egress_bytes_delta, 4_095);
    assert_eq!(
        rollover.placement_incarnation,
        slots[0].placement_incarnation
    );
    for slot in &slots[1..] {
        report(&mut stx, &candidate, slot, 2, 0, false)?;
    }
    let deployment = stx.world.soracloud_service_deployments.get(name).unwrap();
    let lease = deployment.service_lease.as_ref().unwrap();
    assert_eq!(lease.reporting_epoch, 2);
    assert_eq!(lease.settled_egress_bytes, 4_095);
    assert_eq!(lease.accounted_egress_bytes, 4_095);
    assert_eq!(lease.egress_reporter_checkpoints.len(), 3);
    for (row, slot) in lease.egress_reporter_checkpoints.iter().zip(slots) {
        assert_eq!(row.assignment.placement, *slot);
        assert_eq!(
            row.assignment.service_version,
            candidate.service.service_version
        );
        assert_eq!(row.reporting_epoch, 2);
        assert_eq!(row.accounted_egress_bytes, 0);
        assert!(!row.finalize_reporter);
    }
    Ok(())
}

#[test]
fn inrou_rollover_refuses_premature_settlement_and_preserves_exact_fit() -> Result<(), eyre::Report>
{
    permissioned_soracloud_transaction!(kura, state, block, stx);
    let (baseline, record) = seed_three_reporters(&mut stx, 4_093, false)?;
    let candidate = switch_revision(&mut stx, &baseline)?;
    let slots = &record.placements;
    let error = report(&mut stx, &candidate, &slots[0], 2, 0, false)
        .expect_err("the entire revision still fits");
    assert_invalid_parameter_contains(
        &error,
        "only when the reporter table cannot fit the revision",
    );
    for slot in &slots[..2] {
        report(&mut stx, &candidate, slot, 1, 0, false)?;
    }
    // The prior revision has just one retained identity and needs two
    // additional rows. Its placed reporter would preclude settlement.
    let name = &baseline.service.service_name;
    let version = &baseline.service.service_version;
    let error = isi::RollbackSoracloudService {
        service_name: name.clone(),
        target_version: version.clone(),
        provenance: rollback_provenance(name, version),
    }
    .execute(&ALICE_ID, &mut stx)
    .expect_err("a partial rollback cannot strand the revision on one free row");
    assert_invalid_parameter_contains(&error, "new reporter checkpoints");
    report(&mut stx, &candidate, &slots[2], 1, 0, false)?;
    let deployment = stx.world.soracloud_service_deployments.get(name).unwrap();
    let lease = deployment.service_lease.as_ref().unwrap();
    assert_eq!(
        deployment.current_service_version,
        candidate.service.service_version
    );
    assert_eq!(lease.reporting_epoch, 1);
    assert_eq!(lease.egress_reporter_checkpoints.len(), 4_096);
    Ok(())
}
