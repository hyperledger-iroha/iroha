//! Exact reporter-incarnation, ordering and accounting validation.
use super::*;

fn checkpoint() -> SoraServiceLeaseEgressCheckpointV1 {
    SoraServiceLeaseEgressCheckpointV1 {
        reporting_epoch: 1,
        assignment: SoraServiceLeaseReporterAssignmentV1 {
            schema_version: SORA_SERVICE_LEASE_REPORTER_ASSIGNMENT_VERSION_V1,
            service_version: "1.0.0".to_owned(),
            placement: SoraInrouReplicaPlacementV1 {
                replica_slot: 1,
                economic_clock: SoraServiceLeaseClockV1::CanonicalBlockHeight,
                lease_started_height: 10,
                placement_incarnation: Hash::new(b"checkpoint-placement"),
                host_availability: SoraInrouReplicaHostAvailabilityV1::Available,
                validator_account_id: sample_account_id(202),
                peer_id: sample_peer_id(202),
                selected_guest_isa: SoraInrouGuestIsaV1::X8664,
            },
            placement_reconciled_at_ms: 1,
        },
        accounted_egress_bytes: 7,
        last_updated_height: 1,
        finalize_reporter: false,
    }
}

#[test]
fn checkpoint_phase_binds_epoch_replica_and_exact_lease_incarnation() {
    let mut baseline = sample_hosted_service_lease(1);
    baseline.egress_reporter_checkpoints.push(checkpoint());
    baseline.refresh_accounted_egress_bytes().unwrap();
    assert_eq!(baseline.validate(), Ok(()));
    for changed_coordinate in 0..4 {
        let mut lease = baseline.clone();
        let row = &mut lease.egress_reporter_checkpoints[0];
        match changed_coordinate {
            0 => row.reporting_epoch += 1,
            1 => row.assignment.placement.replica_slot += 1,
            2 => row.assignment.placement.lease_started_height += 1,
            3 => row.last_updated_height = 0,
            _ => unreachable!(),
        }
        assert_soracloud_invalid_field(
            lease.validate().unwrap_err(),
            "egress_reporter_checkpoints",
        );
    }
}

#[test]
fn revision_rollover_reserves_all_slots_before_the_first_checkpoint() {
    let mut lease = sample_hosted_service_lease(3);
    let mut retired = checkpoint();
    retired.finalize_reporter = true;
    let maximum = SORA_SERVICE_LEASE_MAX_EGRESS_REPORTER_CHECKPOINTS_V1;
    lease.egress_reporter_checkpoints = (0..maximum - 3)
        .map(|index| {
            let mut row = retired.clone();
            row.assignment.service_version = format!("retired-{index:04}");
            row
        })
        .collect();
    assert!(!lease.requires_reporting_rollover_for_revision("returning"));
    for slot in 1..=3 {
        let mut row = checkpoint();
        row.assignment.service_version = "returning".to_owned();
        row.assignment.placement.replica_slot = slot;
        row.assignment.placement.placement_incarnation = Hash::new(slot.to_be_bytes());
        lease.egress_reporter_checkpoints.push(row);
        assert!(lease.requires_reporting_rollover_for_revision("new"));
        assert_eq!(
            lease.requires_reporting_rollover_for_revision("returning"),
            slot == 3
        );
        if slot == 2 {
            assert_eq!(lease.egress_reporter_checkpoints.len(), 4095);
            assert!(!lease.requires_reporting_rollover_for_revision("retired-0000"));
        }
    }
    lease.refresh_accounted_egress_bytes().unwrap();
    lease
        .validate()
        .expect("a complete roster may fill the epoch exactly");
}

#[test]
fn revision_rollover_repartitions_only_terminal_usage_for_a_fresh_roster() {
    let mut lease = sample_hosted_service_lease(3);
    let share = lease.egress_window_for_slot(1, 0, u64::MAX).unwrap();
    assert!(share > 0);
    let mut prior = checkpoint();
    prior.finalize_reporter = true;
    prior.accounted_egress_bytes = 0;
    lease.egress_reporter_checkpoints = (0..4095)
        .map(|i| {
            let mut row = prior.clone();
            row.assignment.service_version = format!("old-{i:04}");
            row
        })
        .collect();
    lease.egress_reporter_checkpoints[0].accounted_egress_bytes = share;
    lease.refresh_accounted_egress_bytes().unwrap();
    lease.validate().unwrap();
    assert_eq!(lease.egress_window_for_slot(1, 0, 1).unwrap(), 0);
    assert!(!lease.has_revision_egress("old-0000", 1, 0).unwrap());
    assert!(!lease.has_revision_egress("new", 4, 0).unwrap());
    for slot in 1..=3 {
        assert!(lease.has_revision_egress("new", slot, 0).unwrap());
    }
    lease.egress_reporter_checkpoints[0].finalize_reporter = false;
    assert!(!lease.has_revision_egress("new", 1, 0).unwrap());
    lease.egress_reporter_checkpoints[0].finalize_reporter = true;
    for slot in [2_u16, 3] {
        let row = &mut lease.egress_reporter_checkpoints[usize::from(slot)];
        row.assignment.placement.replica_slot = slot;
        row.accounted_egress_bytes = share;
    }
    lease.refresh_accounted_egress_bytes().unwrap();
    assert!(!lease.has_revision_egress("new", 1, 0).unwrap());
}

#[test]
fn reporting_rollover_audit_accepts_only_possible_terminal_counts() {
    use norito::codec::DecodeAll as _;

    let placement = checkpoint().assignment.placement;
    let mut audit = SoraServiceLeaseReportingEpochRolloverV1 {
        schema_version: SORA_SERVICE_LEASE_REPORTING_EPOCH_ROLLOVER_VERSION_V1,
        economic_clock: placement.economic_clock,
        lease_started_height: placement.lease_started_height,
        previous_reporting_epoch: 1,
        new_reporting_epoch: 2,
        reporter_account_id: placement.validator_account_id,
        active_service_version: "next".to_owned(),
        replica_slot: placement.replica_slot,
        placement_incarnation: placement.placement_incarnation,
        finalized_checkpoint_count: 0,
        settled_egress_bytes_delta: 7,
        settled_egress_bytes: 10,
    };
    for count in 4093..=4096 {
        audit.finalized_checkpoint_count = count;
        audit.validate().expect("reachable V1 rollover count");
        let encoded = audit.encode();
        let decoded = SoraServiceLeaseReportingEpochRolloverV1::decode_all(&mut encoded.as_slice())
            .expect("decode exact rollover count");
        assert_eq!(decoded, audit);
    }
    for count in [0, 4092, 4097, u32::MAX] {
        audit.finalized_checkpoint_count = count;
        assert_soracloud_invalid_field(audit.validate().unwrap_err(), "finalized_checkpoint_count");
    }
}

#[test]
fn reporting_rollover_audit_binds_the_opening_assignment_to_the_same_lease() {
    let assignment = checkpoint().assignment;
    let placement = &assignment.placement;
    let mut event = sample_service_audit_event();
    event.action = SoraServiceLifecycleActionV1::LeaseReportingEpochRollover;
    event.block_height = placement.lease_started_height + 1;
    event.from_version = Some(assignment.service_version.clone());
    event.to_version = assignment.service_version.clone();
    event.signer = KeyPair::from_seed(vec![202; 32], Algorithm::Ed25519)
        .public_key()
        .clone();
    event.governance_tx_hash = None;
    event.binding_name = None;
    event.state_key = None;
    event.policy_name = None;
    event.policy_snapshot_hash = None;
    event.jurisdiction_tag = None;
    event.consent_evidence_hash = None;
    event.break_glass = None;
    event.break_glass_reason = None;
    event.service_lease_commitment = Some(Hash::new(b"lease-after-rollover"));
    event.lease_reporting_epoch_rollover = Some(SoraServiceLeaseReportingEpochRolloverV1 {
        schema_version: SORA_SERVICE_LEASE_REPORTING_EPOCH_ROLLOVER_VERSION_V1,
        economic_clock: placement.economic_clock,
        lease_started_height: placement.lease_started_height,
        previous_reporting_epoch: 1,
        new_reporting_epoch: 2,
        reporter_account_id: placement.validator_account_id.clone(),
        active_service_version: assignment.service_version.clone(),
        replica_slot: placement.replica_slot,
        placement_incarnation: placement.placement_incarnation,
        finalized_checkpoint_count: 4095,
        settled_egress_bytes_delta: 7,
        settled_egress_bytes: 10,
    });
    event.lease_usage = Some(SoraServiceLeaseUsageAuditV1 {
        schema_version: SORA_SERVICE_LEASE_USAGE_AUDIT_VERSION_V1,
        reporting_epoch: 2,
        assignment,
        replica_accounted_egress_bytes: 0,
        finalize_reporter: false,
    });
    event.validate().expect("same lease and reporter");
    let reject = |changed: SoraServiceAuditEventV1| {
        assert_soracloud_invalid_field(
            changed.validate().unwrap_err(),
            "lease_reporting_epoch_rollover",
        );
    };
    let mut changed = event.clone();
    changed
        .lease_reporting_epoch_rollover
        .as_mut()
        .unwrap()
        .lease_started_height += 1;
    reject(changed);
    let mut changed = event.clone();
    changed
        .lease_reporting_epoch_rollover
        .as_mut()
        .unwrap()
        .placement_incarnation = Hash::new(b"reassigned");
    reject(changed);
    event.to_version = "other".to_owned();
    event.from_version = Some(event.to_version.clone());
    reject(event);
}

#[test]
fn checkpoint_count_and_order_precede_exact_aggregate_accounting() {
    let mut lease = sample_hosted_service_lease(1);
    lease.settled_egress_bytes = 5;
    lease.egress_reporter_checkpoints.push(checkpoint());
    lease.refresh_accounted_egress_bytes().unwrap();
    assert_eq!(lease.accounted_egress_bytes, 12);
    assert_eq!(lease.validate(), Ok(()));
    let mut next = checkpoint();
    next.assignment.service_version = "2.0.0".to_owned();
    lease.egress_reporter_checkpoints.push(next);
    lease.refresh_accounted_egress_bytes().unwrap();
    assert_eq!(lease.validate(), Ok(()));
    lease.accounted_egress_bytes = 0;
    lease.egress_reporter_checkpoints.swap(0, 1);
    assert_soracloud_invalid_field(lease.validate().unwrap_err(), "egress_reporter_checkpoints");
    lease.egress_reporter_checkpoints.swap(0, 1);
    assert_soracloud_invalid_field(lease.validate().unwrap_err(), "accounted_egress_bytes");
    lease.egress_reporter_checkpoints =
        vec![checkpoint(); SORA_SERVICE_LEASE_MAX_EGRESS_REPORTER_CHECKPOINTS_V1 + 1];
    assert_eq!(
        lease.validate(),
        Err(invalid_field(
            "sora service lease state",
            "egress_reporter_checkpoints",
            "exceeds the protocol reporter checkpoint limit"
        ))
    );
    lease.egress_reporter_checkpoints.truncate(1);
    lease.settled_egress_bytes = u128::MAX;
    assert_soracloud_invalid_field(lease.validate().unwrap_err(), "accounted_egress_bytes");
}
