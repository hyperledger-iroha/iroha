//! A sponsor aborts a partly prepared payment, then a complete certified registration.
//!
//! Both payments spend the same note in the first pool. The second one can prepare only
//! after the first Abort released that note, so the case shows the release itself and
//! not only an empty lock table.

use super::*;
use iroha::client::{PrivateSettlementPhaseQuorumError, TransactionWaitOptions};
use iroha_data_model::nexus::{PrivateSettlementAbortReasonV1, PrivateSettlementAbortReceiptV1};
use iroha_test_network::{
    PrivateSettlementRouteControlAction as RouteAction,
    PrivateSettlementRouteControlPhase as RoutePhase,
};

/// More refusals than one bounded Prepare call can request from a voter.
const REFUSALS: u64 = 1_000;
const LOCAL_LOCKS: u64 = 5;

fn allowance() -> Result<u64> {
    Ok(u64::try_from(PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1)?)
}

/// Require the exact local reservations of each validator and an empty replicated plane.
fn require_partial_planes(
    before: &FaultStateSnapshotV1,
    after: &FaultStateSnapshotV1,
    expected: [u64; 12],
) -> Result<()> {
    ensure!(
        before.validators.len() == expected.len() && after.validators.len() == expected.len(),
        "incomplete Prepare inventory"
    );
    for ((old, new), locks) in before
        .validators
        .iter()
        .zip(&after.validators)
        .zip(expected)
    {
        ensure!(
            old.peer_index == new.peer_index
                && old.height == new.height
                && old.ledger_commitment == new.ledger_commitment
                && old.replicated_staged_lock_commitment == new.replicated_staged_lock_commitment
                && fault_count(&new.counts, "staged_locks")? == locks
                && (old.staged_lock_commitment == new.staged_lock_commitment) == (locks == 0),
            "validator {} holds unexpected Prepare reservations",
            new.peer_index
        );
    }
    Ok(())
}

/// Both original pools and one exact marker per aborted bundle in the certified World.
fn check_aborted_cut(
    case: &LiveCase<'_>,
    chain: &mut QualificationChain,
    bundle: &FaultPreparedBundleV1,
    frontiers: &[ProofManagedFrontierPartsV1],
    height: u64,
    markers: &[PrivateSettlementAbortReceiptV1],
) -> Result<()> {
    ensure!(
        frontiers.len() == 2 && bundle.deltas.len() == 2,
        "expected two pools"
    );
    for (delta, frontier) in bundle.deltas.iter().zip(frontiers) {
        let pool = PrivateSettlementPoolKeyV1 {
            route: delta.route,
            pool_id: delta.pool_id,
        };
        let (cut, block) = read_cut(case, chain, pool)?;
        ensure!(cut.height == height, "pool fetched from another tip");
        ensure!(
            row_matches(cut_pool(&cut.contexts)?, frontier, 1),
            "an aborted payment moved its pool"
        );
        let snapshot = &cut.contexts.contexts[0].pool.world;
        let world = snapshot.authenticate(&block)?;
        require_effect_counts(effect_counts(snapshot), Cut::Aborted(markers.len()))?;
        for marker in markers {
            world.verify_table_value(ABORTS, &marker.bundle_id, marker)?;
        }
    }
    Ok(())
}

/// Submit one ordinary Abort, require its exact public marker from every validator, and
/// wait until both lock planes are empty again on every validator.
fn abort(
    case: &LiveCase<'_>,
    before: &FaultStateSnapshotV1,
    manifest: &AtomicPrivateSettlementV1,
    reason: PrivateSettlementAbortReasonV1,
) -> Result<PrivateSettlementAbortReceiptV1> {
    let client = case.sponsor.client();
    let opening = sponsor_nexus_fee_balance(case.sponsor)?;
    let request =
        client.build_private_settlement_abort_request_v1(manifest, reason, allowance()?)?;
    client.submit_private_settlement_bundle_v1(&request)?;
    let decision =
        wait_for_identical_settlement_finality(case.network, *request.transaction.hash().as_ref())?;
    let height = decision.block_header.height().get();
    let expected = PrivateSettlementAbortReceiptV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        network_id: manifest.network_id,
        bundle_id: manifest.bundle_id,
        manifest_digest: manifest.manifest_digest()?,
        finalized_height: height,
        reason,
    };
    for peer in case.network.all_peers() {
        let response = peer
            .client()
            .client()
            .private_settlement_bundle_receipt_v1(manifest.bundle_id)?;
        ensure!(
            matches!(&response, PrivateSettlementBundleReceiptResponseV1::Aborted(marker)
                if *marker == expected),
            "{} returned another terminal state: {response:?}",
            peer.id()
        );
    }
    // The exact signed carrier is acknowledged again without a second fee or effect.
    client.submit_private_settlement_bundle_v1(&request)?;
    let started = Instant::now();
    loop {
        let after = wait_for_converged_fault_state_snapshot(case.network, "aborted")?;
        match process_cuts::require_empty_planes(before, &after, height) {
            Ok(()) => break,
            Err(error) if started.elapsed() > FINALITY_TIMEOUT => return Err(error),
            Err(_) => thread::sleep(POLL_INTERVAL),
        }
    }
    let paid = sponsor_nexus_fee_balance(case.sponsor)?;
    ensure_exact_private_settlement_carrier_fee(&opening, &paid, "abort")?;
    println!("registered-abort reason={reason:?} height={height}");
    Ok(expected)
}

/// Ask one voter for its ordinary Prepare vote.
fn vote(
    case: &LiveCase<'_>,
    bundle: &FaultPreparedBundleV1,
    leg: usize,
    voter: usize,
) -> Result<RouteLossResponseV1> {
    send_prepare_vote_route_loss_probe(
        case.sponsor.client(),
        case.runtime,
        &case.committees[leg].endpoints[voter],
        &bundle.manifest,
        bundle.manifest.legs[leg].payload_digest,
    )
}

fn abort_partial_then_complete(
    case: &LiveCase<'_>,
    routes: &[PrivateSettlementRouteV1],
) -> Result<()> {
    let mut chain = QualificationChain::new(case.network)?;
    let (_, bundles, frontiers) =
        prepare_funded_bundles_with(case, &mut chain, routes, [0, WINNERS], None, |bundle| {
            certify_and_upload_fault_bundle(case.sponsor, bundle, case.committees)
        })?;
    let [first, second] = bundles.as_slice() else {
        return Err(eyre!("expected two funded payments"));
    };
    ensure!(
        first.manifest.bundle_id != second.manifest.bundle_id
            && first.deltas[0]
                .nullifiers
                .contains(&second.deltas[0].nullifiers[0]),
        "the payments do not share the intended note"
    );
    let matrix = fault_endpoint_matrix(case.committees);
    let client = case.sponsor.client();
    let before = wait_for_converged_fault_state_snapshot(case.network, "abort-before")?;
    let height = before.validators[0].height;
    let opening = sponsor_nexus_fee_balance(case.sponsor)?;

    // Two of the four second-committee voters refuse: that leg cannot reach three votes.
    let lane = TopologyShape::new(2).committee_range(2);
    let refusing = lane
        .clone()
        .take(2)
        .map(|index| {
            let control = process_peer(case.network, index)
                .private_settlement_route_control()
                .ok_or_else(|| eyre!("the abort case requires the dedicated test daemon"))?;
            let command = control.arm_private_settlement_route_control(
                RoutePhase::Prepare,
                RouteAction::Loss,
                *first.manifest.bundle_id.as_ref(),
                0,
                REFUSALS,
                REFUSALS,
            )?;
            Ok((index, control, command))
        })
        .collect::<Result<Vec<_>>>()?;
    for voter in 0..VALIDATORS_PER_LANE {
        let reply = vote(case, first, 0, voter)?;
        ensure!(
            matches!(reply, RouteLossResponseV1::Passed),
            "first committee voter {voter} refused: {}",
            reply.describe()
        );
    }
    let certificate = client.certify_private_settlement_prepare_v1(
        &matrix[0],
        &first.manifest,
        first.manifest.legs[0].payload_digest,
        &first.authorities[0],
    )?;
    ensure!(
        certificate.signers_bitmap.count_ones() == 3,
        "the first leg lacks an exact Prepare quorum"
    );
    let refused = client
        .prepare_private_settlement_bundle_v1(
            &matrix,
            &first.manifest,
            &first.authorities,
            &first.deltas,
        )
        .err()
        .ok_or_else(|| eyre!("two refusing voters still produced a complete barrier"))?;
    ensure!(
        refused.chain().any(|cause| cause
            .downcast_ref::<PrivateSettlementPhaseQuorumError>()
            .is_some_and(|quorum| quorum.verified_votes() < 3)),
        "expected a typed Prepare quorum refusal: {refused:?}"
    );
    for (index, control, command) in &refusing {
        let (_, acknowledgement) = case.runtime.block_on(
            control.wait_for_private_settlement_route_control(command, FAULT_CONTROL_TIMEOUT),
        )?;
        ensure!(
            acknowledgement.dropped > 0
                && acknowledgement.dropped == acknowledgement.matched
                && acknowledgement.passed == 0,
            "voter {index} did not refuse every Prepare request"
        );
    }
    let mut expected = [0; 12];
    for voter in TopologyShape::new(2)
        .committee_range(1)
        .chain(lane.clone().skip(2))
    {
        expected[voter] = LOCAL_LOCKS;
    }
    let partial = capture_fault_state_snapshot(case.network, "abort-partial")?;
    require_partial_planes(&before, &partial, expected)?;
    // The competing payment is refused by every voter while the note stays reserved.
    require_prepare_refusals(case, second, height)?;
    ensure!(
        opening == sponsor_nexus_fee_balance(case.sponsor)?,
        "a partial Prepare charged the sponsor"
    );

    let reason = PrivateSettlementAbortReasonV1::ParticipantRejected;
    let mut markers = vec![abort(case, &before, &first.manifest, reason)?];
    check_aborted_cut(
        case,
        &mut chain,
        first,
        &frontiers,
        markers[0].finalized_height,
        &markers,
    )?;
    // Healing the two voters must not revive the aborted payment on any of them.
    for (index, control, _) in &refusing {
        control.arm_private_settlement_route_control(
            RoutePhase::Prepare,
            RouteAction::Pass,
            *first.manifest.bundle_id.as_ref(),
            0,
            0,
            0,
        )?;
        let reply = vote(case, first, 1, index - lane.start)?;
        ensure!(
            matches!(&reply, RouteLossResponseV1::Refused { status: 400, public_code: Some(code) }
                if code == "private_settlement_phase_rejected"),
            "voter {index} revived an aborted payment: {}",
            reply.describe()
        );
    }

    // Every lock plane is empty again. The next Prepare changes only the voters' own planes.
    let unregistered = wait_for_converged_fault_state_snapshot(case.network, "abort-second")?;

    // The released note now reaches a complete barrier, registration and Commit.
    let barrier = client.prepare_private_settlement_bundle_v1(
        &matrix,
        &second.manifest,
        &second.authorities,
        &second.deltas,
    )?;
    verify_prepare_barrier_in_harness(&second.manifest, &second.authorities, &barrier)?;
    let registration =
        client.build_private_settlement_prepare_registration_request_v1(&barrier, allowance()?)?;
    client.submit_private_settlement_bundle_v1(&registration)?;
    let registered = wait_for_identical_settlement_finality(
        case.network,
        *registration.transaction.hash().as_ref(),
    )?;
    let held = wait_for_smoke_prepare_registration(case.network, &unregistered, 2)?;
    expiry::require_held(
        &unregistered,
        &held,
        &held,
        registered.block_header.height().get(),
    )?;
    let commits = client.commit_private_settlement_bundle_v1(&matrix, &barrier)?;
    let finalize = client.build_private_settlement_finalization_request_v1(
        &barrier,
        &commits,
        allowance()?,
    )?;

    let reason = PrivateSettlementAbortReasonV1::SidecarUnavailable;
    markers.push(abort(case, &before, &second.manifest, reason)?);
    check_aborted_cut(
        case,
        &mut chain,
        second,
        &frontiers,
        markers[1].finalized_height,
        &markers,
    )?;
    // The complete Commit set exists, but the committed Abort wins. Ingress may refuse the
    // carrier at once or queue it for a ledger rejection. It must never apply.
    if client
        .submit_private_settlement_bundle_v1(&finalize)
        .is_ok()
    {
        let outcome = client.wait_for_transaction_applied(
            finalize.transaction.hash(),
            TransactionWaitOptions {
                timeout: FINALITY_TIMEOUT,
                poll_interval: POLL_INTERVAL,
            },
        );
        ensure!(outcome.is_err(), "Finalize applied after a committed Abort");
    }
    let tip = committed_height(case.sponsor)?;
    check_aborted_cut(case, &mut chain, second, &frontiers, tip, &markers)?;
    println!(
        "registered-abort processes={} partial_height={} complete_height={} markers=2",
        case.network.all_peers().count(),
        markers[0].finalized_height,
        markers[1].finalized_height
    );
    Ok(())
}

#[test]
#[ignore = "starts twelve validators, proves four funded legs and aborts two payments"]
fn sponsor_abort_releases_a_partial_prepare_and_a_certified_registration() -> Result<()> {
    run_pool_case_with(
        |shape| Ok((n3_smoke_builder_with_genesis(shape, Vec::new()), ())),
        "sponsor_abort_releases_a_partial_prepare_and_a_certified_registration",
        |case, routes, ()| abort_partial_then_complete(case, routes),
    )
}

#[test]
fn partial_planes_require_the_exact_holders_and_unchanged_replicated_state() -> Result<()> {
    let snapshot = |locks: [u64; 12]| FaultStateSnapshotV1 {
        label: "test".to_owned(),
        validators: (0..12)
            .map(|peer_index| FaultStateObservationV1 {
                peer_index,
                response_sha256: String::new(),
                response_hex: String::new(),
                height: 9,
                commitment: String::new(),
                ledger_commitment: "ledger".to_owned(),
                replicated_staged_lock_commitment: "empty-replicated".to_owned(),
                staged_lock_commitment: format!("local-{}", locks[peer_index]),
                counts: norito::json!({ "staged_locks": (locks[peer_index]) }),
            })
            .collect(),
    };
    let expected = [0, 0, 0, 0, 5, 5, 5, 5, 0, 0, 5, 5];
    let before = snapshot([0; 12]);
    require_partial_planes(&before, &snapshot(expected), expected)?;
    for index in 0..12 {
        let mut other = expected;
        other[index] = if other[index] == 0 { 5 } else { 0 };
        assert!(require_partial_planes(&before, &snapshot(other), expected).is_err());
    }
    let mut missing = snapshot(expected);
    missing.validators.pop();
    assert!(require_partial_planes(&before, &missing, expected).is_err());
    for change in [
        |row: &mut FaultStateObservationV1| row.height += 1,
        |row: &mut FaultStateObservationV1| row.ledger_commitment.push('x'),
        |row: &mut FaultStateObservationV1| row.replicated_staged_lock_commitment.push('x'),
        |row: &mut FaultStateObservationV1| row.peer_index += 1,
        |row: &mut FaultStateObservationV1| row.staged_lock_commitment = "local-0".to_owned(),
    ] {
        let mut changed = snapshot(expected);
        change(&mut changed.validators[11]);
        assert!(require_partial_planes(&before, &changed, expected).is_err());
    }
    Ok(())
}
