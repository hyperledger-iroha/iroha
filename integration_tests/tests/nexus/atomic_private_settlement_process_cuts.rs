//! One funded payment survives a validator abort at every durable settlement boundary.
//!
//! The dedicated test daemon aborts itself right after the armed record, certificate,
//! block or State publication (`iroha_core::private_settlement::process_cut`). At most
//! one validator of each four-member committee is down at a time, so every abort leaves
//! an exact quorum, and each of the nine cuts stops a different process.

use super::*;
use iroha_test_network::{
    PeerLifecycleEvent, PrivateSettlementProcessCut as Cut, PrivateSettlementProcessCutCommand,
};
use std::os::unix::process::ExitStatusExt as _;

const SIGABRT: i32 = 6;

struct Armed {
    peer_index: usize,
    before_pid: u32,
    events: tokio::sync::broadcast::Receiver<PeerLifecycleEvent>,
    command: PrivateSettlementProcessCutCommand,
}

/// One completed abort and restart, rechecked after the payment is final.
struct Completed {
    peer_index: usize,
    after_pid: u32,
    command: PrivateSettlementProcessCutCommand,
    acknowledgement: Vec<u8>,
}

fn arm(case: &LiveCase<'_>, peer_index: usize, cut: Cut, bundle_id: Hash) -> Result<Armed> {
    let peer = process_peer(case.network, peer_index);
    let before_pid = case
        .runtime
        .block_on(peer.process_id())
        .ok_or_else(|| eyre!("process-cut target has no live PID"))?;
    let events = peer.events();
    let command = peer
        .private_settlement_route_control()
        .ok_or_else(|| eyre!("process cuts require the dedicated test daemon"))?
        .arm_private_settlement_process_cut(cut, *bundle_id.as_ref())?;
    Ok(Armed {
        peer_index,
        before_pid,
        events,
        command,
    })
}

/// Require the durable acknowledgement and SIGABRT of the armed process, then restart it.
fn recover(case: &LiveCase<'_>, mut armed: Armed) -> Result<Completed> {
    let cut = armed.command.boundary;
    let peer = process_peer(case.network, armed.peer_index).clone();
    let control = peer
        .private_settlement_route_control()
        .ok_or_else(|| eyre!("process-cut controller disappeared"))?;
    let started = Instant::now();
    let acknowledgement = loop {
        if let Some(ack) = control.read_private_settlement_process_cut_ack(&armed.command)? {
            break ack;
        }
        ensure!(
            started.elapsed() <= FINALITY_TIMEOUT,
            "validator {} never reached {cut:?}",
            armed.peer_index
        );
        thread::sleep(POLL_INTERVAL);
    };
    ensure!(
        acknowledgement.process_id == armed.before_pid,
        "another process acknowledged {cut:?}"
    );
    let status = case.runtime.block_on(async {
        tokio::time::timeout(FINALITY_TIMEOUT, async {
            loop {
                match armed.events.recv().await {
                    Ok(PeerLifecycleEvent::Terminated { status }) => return Ok(status),
                    Ok(PeerLifecycleEvent::Killed) => {
                        return Err(eyre!("{cut:?} target was killed by the harness"));
                    }
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(error) => return Err(error.into()),
                }
            }
        })
        .await
    })??;
    ensure!(
        status.signal() == Some(SIGABRT),
        "{cut:?} ended with {status:?} instead of its own abort"
    );
    // The child is already reaped. This only retires its supervisor and log tasks.
    ensure!(
        case.runtime.block_on(peer.shutdown_if_started())
            && case.runtime.block_on(peer.process_id()).is_none(),
        "aborted validator still owns a run"
    );
    restart_quorum_progress_peer(
        case.network,
        case.runtime,
        FaultStoppedPeerV1 {
            peer: peer.clone(),
            peer_index: armed.peer_index,
            before_pid: armed.before_pid,
            revision: armed.command.revision,
            command_bytes: armed.command.canonical_bytes.clone(),
        },
    )
    .wrap_err_with(|| format!("restart after {cut:?}"))?;
    let after_pid = case
        .runtime
        .block_on(peer.process_id())
        .ok_or_else(|| eyre!("restarted validator has no live PID"))?;
    println!(
        "process-cut boundary={cut:?} peer={} before_pid={} after_pid={after_pid} recovered_ms={}",
        armed.peer_index,
        armed.before_pid,
        started.elapsed().as_millis()
    );
    Ok(Completed {
        peer_index: armed.peer_index,
        after_pid,
        command: armed.command,
        acknowledgement: acknowledgement.canonical_bytes,
    })
}

/// Upload every leg. The one refused upload is the armed validator, and the restarted
/// validator accepts the identical bytes.
fn upload_through_cut(
    case: &LiveCase<'_>,
    uploads: &[PrivateSettlementLegUploadRequestV1],
    armed: Armed,
) -> Result<Completed> {
    let mut armed = Some(armed);
    let mut completed = None;
    for (ordinal, (upload, committee)) in uploads.iter().zip(case.committees).enumerate() {
        for endpoint in &committee.endpoints {
            let Err(error) = upload_fault_leg(case.sponsor, endpoint, ordinal, upload) else {
                continue;
            };
            let cut = armed
                .take()
                .ok_or_else(|| error.wrap_err("an unarmed validator refused the sidecar"))?;
            completed = Some(recover(case, cut)?);
            upload_fault_leg(case.sponsor, endpoint, ordinal, upload)
                .wrap_err("restarted validator refused its original sidecar")?;
        }
    }
    completed.ok_or_else(|| eyre!("every upload returned past the armed sidecar boundary"))
}

/// Both lock planes are empty again at `height` on every validator.
pub(super) fn require_empty_planes(
    before: &FaultStateSnapshotV1,
    after: &FaultStateSnapshotV1,
    height: u64,
) -> Result<()> {
    ensure!(
        before.validators.len() == 12 && after.validators.len() == 12,
        "incomplete terminal inventory"
    );
    for (old, new) in before.validators.iter().zip(&after.validators) {
        ensure!(
            old.peer_index == new.peer_index
                && new.height == height
                && fault_count(&new.counts, "staged_locks")? == 0
                && old.staged_lock_commitment == new.staged_lock_commitment
                && old.replicated_staged_lock_commitment == new.replicated_staged_lock_commitment,
            "validator {} retained reservations after finality",
            new.peer_index
        );
    }
    Ok(())
}

fn settle_through_every_cut(
    case: &LiveCase<'_>,
    routes: &[PrivateSettlementRouteV1],
) -> Result<()> {
    let shape = TopologyShape::new(2);
    let [global, first, second] = [0, 1, 2].map(|lane| shape.committee_range(lane).start);
    let mut chain = QualificationChain::new(case.network)?;
    let mut completed = Vec::new();
    let (_, bundles, frontiers) =
        prepare_funded_bundles_with(case, &mut chain, routes, 0..=0, None, |bundle| {
            let cut = arm(case, first, Cut::Sidecar, bundle.manifest.bundle_id)?;
            let uploads = certify_fault_bundle(case.sponsor, bundle, case.committees)?;
            completed.push(upload_through_cut(case, &uploads, cut)?);
            Ok(())
        })?;
    let [bundle] = bundles.as_slice() else {
        return Err(eyre!("expected one funded payment"));
    };
    let id = bundle.manifest.bundle_id;
    let matrix = fault_endpoint_matrix(case.committees);
    let client = case.sponsor.client();
    let before = wait_for_converged_fault_state_snapshot(case.network, "process-cuts-before")?;
    let opening = sponsor_nexus_fee_balance(case.sponsor)?;

    let cuts = [
        arm(case, second, Cut::StagedDelta, id)?,
        arm(case, first + 1, Cut::PrepareQc, id)?,
    ];
    let barrier = client.prepare_private_settlement_bundle_v1(
        &matrix,
        &bundle.manifest,
        &bundle.authorities,
        &bundle.deltas,
    )?;
    for cut in cuts {
        completed.push(recover(case, cut)?);
    }
    verify_prepare_barrier_in_harness(&bundle.manifest, &bundle.authorities, &barrier)?;
    ensure!(
        barrier
            == client.recover_or_prepare_private_settlement_bundle_v1(
                &matrix,
                &bundle.manifest,
                &bundle.authorities,
                &bundle.deltas,
            )?,
        "restart changed the complete Prepare barrier"
    );
    // Neither cut above registered anything: the replicated plane is still empty.
    let unregistered = capture_fault_state_snapshot(case.network, "process-cuts-prepared")?;
    for (old, new) in before.validators.iter().zip(&unregistered.validators) {
        ensure!(
            old.height == new.height
                && old.ledger_commitment == new.ledger_commitment
                && old.replicated_staged_lock_commitment == new.replicated_staged_lock_commitment,
            "a pre-registration cut changed replicated state"
        );
    }

    let allowance = u64::try_from(PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1)?;
    let registration =
        client.build_private_settlement_prepare_registration_request_v1(&barrier, allowance)?;
    let registration_id = *registration.transaction.hash().as_ref();
    let cuts = [
        arm(case, global + 1, Cut::RegisterKura, id)?,
        arm(case, second + 1, Cut::RegisterWorld, id)?,
    ];
    client.submit_private_settlement_bundle_v1(&registration)?;
    for cut in cuts {
        completed.push(recover(case, cut)?);
    }
    let registered = wait_for_identical_settlement_finality(case.network, registration_id)?;
    let height = registered.block_header.height().get();
    ensure!(
        height < barrier.manifest.expiry_height,
        "registration already expired"
    );
    let charged = sponsor_nexus_fee_balance(case.sponsor)?;
    ensure_exact_private_settlement_carrier_fee(&opening, &charged, "registration")?;
    let staged = check_registered_cut(case, &mut chain, &barrier, &frontiers, height, None)?;
    let held = wait_for_smoke_prepare_registration(case.network, &before, 2)?;
    expiry::require_held(&before, &held, &held, height)?;

    let cut = arm(case, first + 2, Cut::CommitQc, id)?;
    let commits = client.commit_private_settlement_bundle_v1(&matrix, &barrier)?;
    completed.push(recover(case, cut)?);
    ensure!(
        commits == client.recover_or_commit_private_settlement_bundle_v1(&matrix, &barrier)?,
        "restart changed the Commit certificates"
    );
    let observed = capture_fault_state_snapshot(case.network, "process-cuts-committed")?;
    expiry::require_held(&before, &held, &observed, height)?;
    ensure!(
        staged == check_registered_cut(case, &mut chain, &barrier, &frontiers, height, None)?
            && charged == sponsor_nexus_fee_balance(case.sponsor)?,
        "Commit recovery changed the registered World"
    );

    let finalize =
        client.build_private_settlement_finalization_request_v1(&barrier, &commits, allowance)?;
    let finalize_id = *finalize.transaction.hash().as_ref();
    let cuts = [
        arm(case, global + 2, Cut::FinalizeKura, id)?,
        arm(case, second + 2, Cut::FinalizeWorld, id)?,
        arm(case, first + 3, Cut::Receipt, id)?,
    ];
    client.submit_private_settlement_bundle_v1(&finalize)?;
    for cut in cuts {
        completed.push(recover(case, cut)?);
    }
    let receipt = wait_for_identical_receipt(case.network, id)?;
    let terminal = wait_for_identical_settlement_finality(case.network, finalize_id)?;
    let finalized = terminal.block_header.height().get();
    ensure!(
        receipt.validate_shape().is_ok()
            && receipt.finalized_height == finalized
            && receipt.manifest == barrier.manifest
            && receipt.authority_catalog == barrier.authority_catalog
            && receipt.legs.iter().map(|l| &l.delta).eq(&barrier.deltas)
            && receipt
                .legs
                .iter()
                .map(|l| &l.prepare)
                .eq(&barrier.prepare_certificates)
            && receipt.legs.iter().map(|l| &l.commit).eq(&commits),
        "receipt did not finalize the original certified payment"
    );
    let paid = sponsor_nexus_fee_balance(case.sponsor)?;
    ensure_exact_private_settlement_carrier_fees(&opening, &paid, 2, "process cuts")?;
    check_registered_cut(
        case,
        &mut chain,
        &barrier,
        &frontiers,
        finalized,
        Some(&receipt),
    )?;
    ensure!(
        registered.same_decision(&wait_for_identical_settlement_finality(
            case.network,
            registration_id
        )?),
        "finalization cuts changed the certified registration"
    );
    // Committee reconciliation runs after finality, so its local plane empties later.
    let started = Instant::now();
    let after = loop {
        let after = wait_for_converged_fault_state_snapshot(case.network, "process-cuts-after")?;
        match require_empty_planes(&before, &after, finalized) {
            Ok(()) => break after,
            Err(error) if started.elapsed() > FINALITY_TIMEOUT => return Err(error),
            Err(_) => thread::sleep(POLL_INTERVAL),
        }
    };

    ensure!(
        completed.iter().map(|c| c.command.boundary).eq([
            Cut::Sidecar,
            Cut::StagedDelta,
            Cut::PrepareQc,
            Cut::RegisterKura,
            Cut::RegisterWorld,
            Cut::CommitQc,
            Cut::FinalizeKura,
            Cut::FinalizeWorld,
            Cut::Receipt,
        ]) && completed.len() == Cut::ALL.len(),
        "a durable boundary was not cut"
    );
    // Every restarted process passed its boundaries again without a second abort.
    for cut in &completed {
        let peer = process_peer(case.network, cut.peer_index);
        let acknowledgement = peer
            .private_settlement_route_control()
            .and_then(|control| {
                control
                    .read_private_settlement_process_cut_ack(&cut.command)
                    .transpose()
            })
            .ok_or_else(|| eyre!("process-cut acknowledgement disappeared"))??;
        ensure!(
            acknowledgement.canonical_bytes == cut.acknowledgement
                && case.runtime.block_on(peer.process_id()) == Some(cut.after_pid),
            "{:?} fired twice",
            cut.command.boundary
        );
    }
    println!(
        "process-cuts processes={} cuts={} registered={height} finalized={finalized} receipts=1 terminal_validators={}",
        case.network.all_peers().count(),
        completed.len(),
        after.validators.len()
    );
    Ok(())
}

#[test]
#[ignore = "starts twelve validators, proves two funded legs and aborts nine processes"]
fn registered_funded_spend_survives_an_abort_at_every_durable_boundary() -> Result<()> {
    run_pool_case_with(
        |shape| Ok((n3_smoke_builder_with_genesis(shape, Vec::new()), ())),
        "registered_funded_spend_survives_an_abort_at_every_durable_boundary",
        |case, routes, ()| settle_through_every_cut(case, routes),
    )
}

#[test]
fn terminal_planes_require_every_validator_at_the_exact_height() -> Result<()> {
    let row = |peer_index, locks: u64| FaultStateObservationV1 {
        peer_index,
        response_sha256: String::new(),
        response_hex: String::new(),
        height: 9,
        commitment: String::new(),
        ledger_commitment: String::new(),
        replicated_staged_lock_commitment: "empty-replicated".to_owned(),
        staged_lock_commitment: "empty-local".to_owned(),
        counts: norito::json!({ "staged_locks": locks }),
    };
    let snapshot = || FaultStateSnapshotV1 {
        label: "test".to_owned(),
        validators: (0..12).map(|index| row(index, 0)).collect(),
    };
    let before = snapshot();
    require_empty_planes(&before, &snapshot(), 9)?;
    assert!(require_empty_planes(&before, &snapshot(), 10).is_err());
    let mut missing = snapshot();
    missing.validators.pop();
    assert!(require_empty_planes(&before, &missing, 9).is_err());
    for change in [
        |row: &mut FaultStateObservationV1| row.counts = norito::json!({ "staged_locks": 1 }),
        |row: &mut FaultStateObservationV1| row.staged_lock_commitment.push('x'),
        |row: &mut FaultStateObservationV1| row.replicated_staged_lock_commitment.push('x'),
        |row: &mut FaultStateObservationV1| row.peer_index += 1,
    ] {
        let mut changed = snapshot();
        change(&mut changed.validators[11]);
        assert!(require_empty_planes(&before, &changed, 9).is_err());
    }
    Ok(())
}
