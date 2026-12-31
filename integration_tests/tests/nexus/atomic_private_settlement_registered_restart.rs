//! A funded two-pool registration survives an ordinary committee process restart.
//! The expiry case also observes local locks through the dedicated test daemon.

#[path = "atomic_private_settlement_registered_expiry.rs"]
mod expiry;
#[path = "atomic_private_settlement_process_cuts.rs"]
mod process_cuts;
#[path = "atomic_private_settlement_registered_abort.rs"]
mod sponsor_abort;
#[path = "atomic_private_settlement_storage_loss.rs"]
mod storage_loss;

use super::*;
use iroha_data_model::{
    nexus::{PrivateSettlementNullifierKeyV1, PrivateSettlementOutputKeyV1},
    sumeragi_finality::WorldStateSnapshotV1,
};

const LOCKS: &str = "world.private_settlement_staged_locks";
const NULLIFIERS: &str = "world.private_settlement_nullifiers";
const OUTPUTS: &str = "world.private_settlement_outputs";
const RECEIPTS: &str = "world.private_settlement_receipts";
const ABORTS: &str = "world.private_settlement_aborts";

/// Restart a Prepare signer and hold out its only non-signer. This requires the same
/// three audited members at Commit. Each pair is (local process, BLS roster bit).
fn restart_pair(
    positions: [usize; VALIDATORS_PER_LANE],
    prepare: u8,
) -> Result<[(usize, usize); 2]> {
    let mut sorted = positions;
    sorted.sort_unstable();
    ensure!(sorted == [0, 1, 2, 3], "not a four-seat roster permutation");
    ensure!(
        prepare & !0x0f == 0 && prepare.count_ones() == 3,
        "not an exact Prepare quorum"
    );
    let mut members = positions.into_iter().enumerate();
    let signed = |&(_, position): &(usize, usize)| prepare & (1 << position) != 0;
    Ok([
        members
            .clone()
            .find(signed)
            .ok_or_else(|| eyre!("no restart signer"))?,
        members
            .find(|seat| !signed(seat))
            .ok_or_else(|| eyre!("no separate offline member"))?,
    ])
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Cut {
    Registered,
    Finalized,
    Expired,
    /// Markers of bundles whose sponsor aborted them.
    Aborted(usize),
}

fn require_effect_counts(rows: [usize; 5], cut: Cut) -> Result<()> {
    // One bundle and, in each pool, two nullifiers, three outputs and three recipients.
    // The complete certified World contains no derived recipient or expiry index rows.
    let expected = match cut {
        Cut::Registered => [17, 0, 0, 0, 0],
        Cut::Finalized => [0, 4, 6, 1, 0],
        Cut::Expired => [0; 5],
        Cut::Aborted(markers) => [0, 0, 0, 0, markers],
    };
    ensure!(
        rows == expected,
        "unexpected lock, nullifier, output, receipt or abort counts {rows:?}"
    );
    Ok(())
}

/// Rows of each settlement effect table in one complete World snapshot.
fn effect_counts(snapshot: &WorldStateSnapshotV1) -> [usize; 5] {
    [LOCKS, NULLIFIERS, OUTPUTS, RECEIPTS, ABORTS].map(|field| {
        snapshot
            .entries
            .iter()
            .filter(|row| row.field_id == field)
            .count()
    })
}

fn require_live_retry(registered: u64, finalized: u64, tip: u64, expiry: u64) -> Result<()> {
    ensure!(
        registered < finalized
            && finalized == tip
            && tip.checked_add(1).is_some_and(|next| next <= expiry),
        "out-of-order settlement, moving tip or expired retry"
    );
    Ok(())
}

fn require_live_signature(
    created: Duration,
    lifetime: Option<Duration>,
    now: Duration,
) -> Result<()> {
    ensure!(
        now >= created
            && lifetime
                .and_then(|ttl| created.checked_add(ttl))
                .is_some_and(|end| now < end),
        "retry outside the signed transaction lifetime"
    );
    Ok(())
}

#[test]
fn restart_pairs_prepare_signer_with_excluded_roster_seat() -> Result<()> {
    let positions = [2, 0, 3, 1];
    for missing in 0..4 {
        let bitmap = 0x0f ^ (1 << missing);
        let [(a, first), (b, second)] = restart_pair(positions, bitmap)?;
        assert_ne!(a, b);
        assert_eq!([first, second], [positions[a], positions[b]]);
        assert_ne!(first, missing);
        assert_eq!(second, missing);
        ensure_commit_signers_exclude(bitmap, second)?;
        assert!(ensure_commit_signers_exclude(bitmap, first).is_err());
    }
    assert_eq!(restart_pair(positions, 0b1011)?, [(1, 0), (0, 2)]);
    for invalid in [0, 3, 15, 0b10011] {
        assert!(restart_pair(positions, invalid).is_err());
    }
    assert!(restart_pair([0, 0, 1, 2], 7).is_err());
    assert!(restart_pair([0, 1, 2, 4], 7).is_err());
    Ok(())
}

#[test]
fn restart_requires_one_complete_transition_and_a_live_next_height() -> Result<()> {
    for (cut, rows) in [
        (Cut::Registered, [17, 0, 0, 0, 0]),
        (Cut::Finalized, [0, 4, 6, 1, 0]),
        (Cut::Expired, [0; 5]),
        (Cut::Aborted(2), [0, 0, 0, 0, 2]),
    ] {
        for stage in [
            Cut::Registered,
            Cut::Finalized,
            Cut::Expired,
            Cut::Aborted(2),
        ] {
            assert_eq!(require_effect_counts(rows, stage).is_ok(), stage == cut);
        }
        for i in 0..rows.len() {
            let mut changed = rows;
            changed[i] += 1;
            assert!(require_effect_counts(changed, cut).is_err());
            if rows[i] > 0 {
                changed[i] = rows[i] - 1;
                assert!(require_effect_counts(changed, cut).is_err());
            }
        }
    }
    require_live_retry(3, 4, 4, 5)?;
    assert!(require_live_retry(4, 4, 4, 5).is_err());
    assert!(require_live_retry(3, 4, 5, 6).is_err());
    assert!(require_live_retry(3, 4, 4, 4).is_err());
    assert!(require_live_retry(3, u64::MAX, u64::MAX, u64::MAX).is_err());
    Ok(())
}

#[test]
fn restart_retry_stays_inside_original_signed_lifetime() -> Result<()> {
    let start = Duration::from_millis(10);
    let lifetime = Some(Duration::from_millis(3));
    require_live_signature(start, lifetime, start)?;
    require_live_signature(start, lifetime, Duration::from_millis(12))?;
    assert!(require_live_signature(start, lifetime, Duration::from_millis(13)).is_err());
    assert!(require_live_signature(start, lifetime, Duration::ZERO).is_err());
    assert!(require_live_signature(start, None, start).is_err());
    assert!(require_live_signature(Duration::MAX, lifetime, Duration::MAX).is_err());
    Ok(())
}

/// Check both certified pool frontiers and the complete canonical financial tables at one tip.
/// Counts plus containment bind the full key sets. The staged lock keys are private to Core.
fn check_registered_cut(
    case: &LiveCase<'_>,
    chain: &mut QualificationChain,
    barrier: &PrivateSettlementPrepareBarrierV1,
    frontiers: &[ProofManagedFrontierPartsV1],
    height: u64,
    receipt: Option<&PrivateSettlementReceiptV1>,
) -> Result<Hash> {
    ensure!(
        frontiers.len() == 2 && barrier.deltas.len() == 2,
        "expected two pools"
    );
    let mut nullifiers = Vec::new();
    let mut outputs = Vec::new();
    let mut root = None;
    for (delta, frontier) in barrier.deltas.iter().zip(frontiers) {
        ensure!(
            delta.account_batch_digest.is_none()
                && delta.anchor_epoch == 1
                && delta.anchor_root == frontier.root,
            "expected an original funded note anchor"
        );
        let pool = PrivateSettlementPoolKeyV1 {
            route: delta.route,
            pool_id: delta.pool_id,
        };
        let (cut, block) = read_cut(case, chain, pool)?;
        ensure!(cut.height == height, "pool fetched from another tip");
        let row = cut_pool(&cut.contexts)?;
        if receipt.is_some() {
            let next = append_outputs(
                pool_namespace(pool.pool_id)?,
                frontier,
                &delta.output_commitments,
            )?;
            ensure!(
                next.root != frontier.root && row_matches(row, &next, 2),
                "incorrect funded append"
            );
            nullifiers.extend(
                delta
                    .nullifiers
                    .iter()
                    .map(|&nullifier| PrivateSettlementNullifierKeyV1 { pool, nullifier }),
            );
            outputs.extend(
                delta
                    .output_commitments
                    .iter()
                    .map(|&commitment| PrivateSettlementOutputKeyV1 { pool, commitment }),
            );
        } else {
            ensure!(
                row_matches(row, frontier, 1),
                "premature append at registration"
            );
        }
        let snapshot = &cut.contexts.contexts[0].pool.world;
        let world = snapshot.authenticate(&block)?;
        if let Some(first) = root {
            ensure!(world.world_root() == first, "pool cuts disagree on World");
            let counts = effect_counts(snapshot);
            let cut = if receipt.is_some() {
                Cut::Finalized
            } else if height > barrier.manifest.expiry_height {
                Cut::Expired
            } else {
                Cut::Registered
            };
            require_effect_counts(counts, cut)?;
            ensure!(
                nullifiers.len() == counts[1] && outputs.len() == counts[2],
                "wrong key cardinalities"
            );
            world.verify_table_keys_within(NULLIFIERS, &nullifiers)?;
            world.verify_table_keys_within(OUTPUTS, &outputs)?;
            if let Some(receipt) = receipt {
                world.verify_table_value(RECEIPTS, &barrier.manifest.bundle_id, receipt)?;
            }
        }
        root = Some(world.world_root());
    }
    root.ok_or_else(|| eyre!("no authenticated pool cut"))
}

enum Completion {
    Finalize,
    Expire(std::net::TcpListener, expiry::DeliveryPlan),
}

fn settle_after_restart(
    case: &LiveCase<'_>,
    routes: &[PrivateSettlementRouteV1],
    completion: Completion,
) -> Result<()> {
    let mut chain = QualificationChain::new(case.network)?;
    let lifetime = match &completion {
        Completion::Finalize => None,
        Completion::Expire(..) => NonZeroU64::new(2),
    };
    let (_, bundles, frontiers) =
        prepare_funded_bundles(case, &mut chain, routes, 0..=0, lifetime)?;
    let [bundle] = bundles.as_slice() else {
        return Err(eyre!("expected one funded payment"));
    };
    let mut before = match completion {
        Completion::Finalize => None,
        Completion::Expire(listener, plan) => Some((
            expiry::Baseline::capture(case, &bundle.manifest, plan)?,
            listener,
        )),
    };
    let matrix = fault_endpoint_matrix(case.committees);
    let client = case.sponsor.client();
    let barrier = client.prepare_private_settlement_bundle_v1(
        &matrix,
        &bundle.manifest,
        &bundle.authorities,
        &bundle.deltas,
    )?;
    verify_prepare_barrier_in_harness(&bundle.manifest, &bundle.authorities, &barrier)?;
    ensure!(
        barrier.deltas == bundle.deltas && barrier.prepare_certificates.len() == 2,
        "changed funded deltas or missing Prepare"
    );
    let range = TopologyShape::new(2).committee_range(1);
    let mut positions = [0; VALIDATORS_PER_LANE];
    for (position, index) in positions.iter_mut().zip(range.clone()) {
        let validator = PeerId::from(
            process_peer(case.network, index)
                .bls_public_key()
                .ok_or_else(|| eyre!("missing BLS identity"))?
                .clone(),
        );
        *position =
            committee_roster_position(&case.committees[0].authority.validators, &validator)?;
    }
    let [(restart, recovered), (hold, absent)] =
        restart_pair(positions, barrier.prepare_certificates[0].signers_bitmap)?;
    let restarted = range.start + restart;
    if let Some((baseline, _)) = before.as_mut() {
        // restart_pair selected the first signer and the sole non-signer.
        // Keep another actual Prepare signer alive across both carriers.
        let owner = range
            .clone()
            .find(|&i| i != restarted && i != range.start + hold)
            .ok_or_else(|| eyre!("no uninterrupted Prepare signer"))?;
        baseline.observe_registration(case, &mut chain, owner)?;
    }
    let allowance = u64::try_from(PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1)?;
    let registration =
        client.build_private_settlement_prepare_registration_request_v1(&barrier, allowance)?;
    let id = *registration.transaction.hash().as_ref();
    let opening = sponsor_nexus_fee_balance(case.sponsor)?;
    client.submit_private_settlement_bundle_v1(&registration)?;
    let decision = wait_for_identical_settlement_finality(case.network, id)?;
    let registered = decision.block_header.height().get();
    ensure!(
        registered < barrier.manifest.expiry_height,
        "registration already expired"
    );
    let charged = sponsor_nexus_fee_balance(case.sponsor)?;
    ensure_exact_private_settlement_carrier_fee(&opening, &charged, "registration")?;
    let staged = check_registered_cut(case, &mut chain, &barrier, &frontiers, registered, None)?;

    let registration_at_peer = || -> Result<CertifiedSettlement> {
        let peer = process_peer(case.network, restarted);
        let history = authenticated_native_history(case.network, &peer.client())?;
        certified_settlement(&history, id)?.ok_or_else(|| eyre!("missing certified registration"))
    };
    let original = registration_at_peer()?;
    let pending = before
        .map(|(baseline, listener)| {
            baseline.registered(
                case,
                &registration.transaction,
                &decision,
                restarted,
                listener,
            )
        })
        .transpose()?;
    let stopped = stop_peer_for_quorum_progress(case.network, case.runtime, restarted, 1)?;
    restart_quorum_progress_peer(case.network, case.runtime, stopped)?;
    let replayed = wait_for_identical_settlement_finality(case.network, id)?;
    ensure!(
        decision.same_decision(&replayed)
            && original.same_decision(&decision)
            && original == registration_at_peer()?,
        "restart changed certified registration or local wire"
    );
    ensure!(
        staged == check_registered_cut(case, &mut chain, &barrier, &frontiers, registered, None)?,
        "restart changed registered World"
    );

    if let Some(pending) = pending {
        return pending.expire(case, &mut chain, &barrier, &frontiers);
    }

    // A fresh Commit cannot reach quorum without the restarted signer. Restore the
    // other member even on a failed vote collection, before requesting finality.
    let offline = stop_peer_for_quorum_progress(case.network, case.runtime, range.start + hold, 2)?;
    let votes = client.commit_private_settlement_bundle_v1(&matrix, &barrier);
    restart_quorum_progress_peer(case.network, case.runtime, offline)?;
    let commits = votes?;
    ensure!(commits.len() == 2, "missing Commit");
    ensure_commit_signers_exclude(commits[0].signers_bitmap, absent)?;
    ensure!(
        commits[0].signers_bitmap & (1 << recovered) != 0
            && commits[0].signers_bitmap == barrier.prepare_certificates[0].signers_bitmap,
        "Commit did not recover the exact original Prepare signer set"
    );
    ensure!(
        charged == sponsor_nexus_fee_balance(case.sponsor)?,
        "fee before Finalize"
    );
    let finalize =
        client.build_private_settlement_finalization_request_v1(&barrier, &commits, allowance)?;
    let final_id = *finalize.transaction.hash().as_ref();
    client.submit_private_settlement_bundle_v1(&finalize)?;
    let bundle_id = bundle.manifest.bundle_id;
    let receipt = wait_for_identical_receipt(case.network, bundle_id)?;
    let terminal = wait_for_identical_settlement_finality(case.network, final_id)?;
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
    ensure_exact_private_settlement_carrier_fee(&charged, &paid, "finalization")?;
    ensure_exact_private_settlement_carrier_fees(&opening, &paid, 2, "registered restart")?;
    let settled = check_registered_cut(
        case,
        &mut chain,
        &barrier,
        &frontiers,
        finalized,
        Some(&receipt),
    )?;

    let tip = committed_height(case.sponsor)?;
    let expiry = barrier.manifest.expiry_height;
    require_live_retry(registered, finalized, tip, expiry)?;
    let live_signature = || -> Result<()> {
        require_live_signature(
            finalize.transaction.creation_time(),
            finalize.transaction.time_to_live(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?,
        )
    };
    live_signature()?;
    let acknowledgment = client.submit_private_settlement_bundle_v1(&finalize)?;
    live_signature()?;
    ensure_finalized_retry_acknowledgment(
        &acknowledgment,
        bundle_id,
        Hash::from(finalize.transaction.hash()),
        tip,
        expiry,
    )?;
    ensure!(
        wait_for_identical_receipt(case.network, bundle_id)? == receipt,
        "retry changed receipt"
    );
    ensure!(
        terminal.same_decision(&wait_for_identical_settlement_finality(
            case.network,
            final_id
        )?) && decision.same_decision(&wait_for_identical_settlement_finality(case.network, id)?),
        "retry changed certified decisions"
    );
    ensure!(
        settled
            == check_registered_cut(
                case,
                &mut chain,
                &barrier,
                &frontiers,
                finalized,
                Some(&receipt)
            )?
            && paid == sponsor_nexus_fee_balance(case.sponsor)?,
        "retry changed financial state"
    );
    ensure!(
        chain.input_height(
            client,
            finalized,
            registration.transaction.hash_as_entrypoint()
        )? == registered
            && chain.input_height(client, finalized, finalize.transaction.hash_as_entrypoint())?
                == finalized,
        "unexpected registration or finalization inclusion"
    );
    println!(
        "registered-restart processes={} registered={registered} finalized={finalized} expiry={expiry} recovered_roster_bit={recovered} absent_roster_bit={absent} carriers=2 receipts=1 staged_locks=0 nullifiers=4 outputs=6",
        case.network.all_peers().count()
    );
    Ok(())
}

#[test]
#[ignore = "starts twelve validators, proves two funded legs and restarts committee processes"]
fn registered_funded_spend_restarts_before_commit_and_finalizes_once() -> Result<()> {
    run_pool_case(
        "registered_funded_spend_restarts_before_commit_and_finalizes_once",
        |case, routes| settle_after_restart(case, routes, Completion::Finalize),
    )
}

/// The same payment, stop and restart when every validator signs in ML-DSA-65: the recovered
/// member re-creates its Prepare signer, and both certificates carry three separate signatures.
#[test]
#[ignore = "starts twelve ML-DSA-65 validators, proves two funded legs and restarts committee processes"]
fn registered_funded_spend_restarts_on_ml_dsa_validators() -> Result<()> {
    run_pool_case_with(
        |shape| Ok((localnet_builder(shape).with_ml_dsa_validators(), ())),
        "registered_funded_spend_restarts_on_ml_dsa_validators",
        |case, routes, ()| {
            ensure_validator_suite(case.network, PrivateSettlementCommitteeSuiteV1::MlDsa65)?;
            for committee in case.committees {
                ensure!(
                    committee.authority.suite() == Ok(PrivateSettlementCommitteeSuiteV1::MlDsa65)
                        && committee.authority.validator_pops.is_empty(),
                    "participant authority is not an ML-DSA-65 roster without proofs of possession"
                );
            }
            settle_after_restart(case, routes, Completion::Finalize)
        },
    )
}
