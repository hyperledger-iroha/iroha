//! Quarantine reconciliation (§4.10): one proof window, immutable rate and exact settlement.
//!
//! Proofs bind an authenticated destination finalization to its canonical payload preimage.
//! Window close and claim accounting touch one fixed-size retained record; proof ids have
//! separate original-pool custody, and the scheduler reads an ordered deadline index.

use super::{
    Error, eligibility::TransactionParent, escrow, hold, light_clients,
    original_read::OriginalRead, reconciliation_store as records, risk, store,
};
use crate::state::{StateReadOnly, StateTransaction, WorldReadOnly};
use iroha_data_model::{
    account::AccountId,
    bridge::SccpNetworkV1,
    isi::sccp::{FundSccpReconciliationV1, ProveSccpForgedMintV1},
    sccp::{
        events::{
            SccpEvent, SccpForgedMintProvenV1, SccpReconciledClaimSettledV1,
            SccpReconciliationOpenedV1, SccpReconciliationSettledV1,
        },
        light_client::{SccpLcCheckpointV1, SccpLcPointV1},
        params::{SCCP_MIN_FORGERY_EVIDENCE_GRACE_MS_V1, SCCP_MIN_HEARTBEAT_MS_V1},
        reconciliation::{SccpReconciliationRatioV1, SccpReconciliationStateV1},
        registry::{SCCP_ROUTE_NETWORKS_V1, SccpRouteActivationV1},
        risk::SccpProofWindowV1,
    },
};
use iroha_sccp::{
    light_client::{proof::SccpNormalizedEventV1, state::SccpLcStateView},
    v1::{amount::taira_units, hashes, network, payload::SccpTransferPayloadRefV1},
};

fn refuse(reason: impl core::fmt::Display) -> Error {
    Error::InvariantViolation(format!("SCCP reconciliation: {reason}").into())
}

/// Whether the sole reconciliation window has fixed its permanent rate.
#[must_use]
pub fn is_reconciled(
    world: &(impl WorldReadOnly + ?Sized),
    network: SccpNetworkV1,
    revision: u32,
) -> bool {
    records::get(world, &(network, revision)).is_some_and(|record| record.rho.is_some())
}

/// Execution and the original-parent self-claim classifier share this boundary.
pub(super) fn claims_closed(
    source: &(impl super::eligibility::EligibilityRead + ?Sized),
    key: records::Key,
) -> bool {
    source
        .route(key.0)
        .and_then(|route| route.revisions.get(&key.1))
        .is_some_and(|revision| revision.activation == SccpRouteActivationV1::Retired)
        || source
            .reconciliation(key)
            .is_some_and(|record| record.rho.is_some())
}

/// A terminal refusal creates neither a pending claim nor a replay marker. An
/// exhausted deployment may still produce authenticated events.
pub(super) fn check_open(
    world: &(impl WorldReadOnly + ?Sized),
    key: records::Key,
) -> Result<(), Error> {
    if claims_closed(&super::eligibility::Current(world), key) {
        return Err(refuse(
            "SccpClaimsClosed: revision no longer accepts claims or refunds",
        ));
    }
    Ok(())
}

fn cutoff_time(opened_at_ms: u64, latest_deadline_ms: u64) -> Result<u64, Error> {
    latest_deadline_ms
        .max(opened_at_ms)
        .checked_add(SCCP_MIN_FORGERY_EVIDENCE_GRACE_MS_V1)
        .ok_or_else(|| refuse("source cutoff overflow"))
}

/// A replacement client must respect the pinned hash at the cut and the
/// ordering of authenticated source clocks on either side of it.
fn at_or_before(earlier: SccpLcPointV1, later: SccpLcPointV1) -> bool {
    earlier == later
        || (earlier.source_height < later.source_height
            && earlier.source_time_ms <= later.source_time_ms)
}

/// Whether an authenticated view of the source chain shows that `cut` is not on it: `head` is
/// another block at its height, `head` orders the two points one way by height and the other
/// way by clock, or `retained` is another block at the height of the cut.
pub(crate) fn contradicts(
    cut: SccpLcPointV1,
    head: SccpLcPointV1,
    retained: Option<&SccpLcCheckpointV1>,
) -> bool {
    !(at_or_before(cut, head) || at_or_before(head, cut))
        || retained.is_some_and(|row| !is_at(row, cut))
}

fn is_at(checkpoint: &SccpLcCheckpointV1, point: SccpLcPointV1) -> bool {
    checkpoint.data.source_height == point.source_height
        && checkpoint.data.block_hash == point.block_hash
        && checkpoint.data.source_time_ms == point.source_time_ms
}

/// Forget the heights that the discarded light client of `chain` verified above its
/// replacement's `head`, on every route of that chain.
/// It was frozen because its data cannot be trusted, and nothing bounds a height it accepted:
/// waiting for the honest chain to reach a forged one would close no window ever again.
pub(super) fn forget_unvetted_heights(
    state: &mut StateTransaction<'_, '_>,
    chain: SccpNetworkV1,
    head: SccpLcPointV1,
) -> Result<(), Error> {
    let revisions = SCCP_ROUTE_NETWORKS_V1
        .into_iter()
        .filter(|network| network.source_chain() == chain)
        .filter_map(|network| Some((network, store::routes::get(&*state.world, &network)?)))
        .flat_map(|(network, route)| route.revisions.keys().map(move |id| (network, *id)))
        .collect::<Vec<_>>();
    for key in revisions {
        let mut row = risk::get(&*state.world, key);
        if row.latest_verified_height > head.source_height {
            row.latest_verified_height = head.source_height;
            risk::put(state, key, row)?;
        }
    }
    Ok(())
}

/// A higher head does not override conflicting evidence at the pinned height.
/// Checkpoints can expire, and TON has no per-height EVM checkpoint table.
fn checkpoint_agrees(
    view: &impl SccpLcStateView,
    route: SccpNetworkV1,
    cut: SccpLcPointV1,
) -> bool {
    view.checkpoint(route.source_chain(), cut.source_height)
        .is_none_or(|row| is_at(&row, cut))
}

/// After the finalized source cut, only proofs through that point may enroll.
/// For TON the verifier supplies the registering masterchain height.
pub(super) fn check_cutoff(
    world: &(impl WorldReadOnly + ?Sized),
    key: records::Key,
    finality: SccpLcPointV1,
    taira_ms: u64,
    view: &impl SccpLcStateView,
) -> Result<(), Error> {
    check_open(world, key)?;
    let Some(record) = records::get(world, &key) else {
        return Ok(());
    };
    let row = risk::get(world, key);
    let head = view
        .light_client(key.0.source_chain())
        .map(|client| client.head.latest_finalized);
    if let Some(window) = row.proof_window {
        if !at_or_before(finality, window.source)
            || !checkpoint_agrees(view, key.0, window.source)
            || head.is_some_and(|point| {
                !at_or_before(window.source, point) && !at_or_before(point, window.source)
            })
        {
            return Err(refuse(
                "SccpAfterCutoff: event is outside the finalized source cut",
            ));
        }
    } else if let Some(head) = head {
        // Once both clocks reach the target, a stream of new proofs cannot
        // repeatedly push the required catch-up height beyond the client.
        // Keep accepting everything through any previously proven height.
        let target = cutoff_time(record.opened_at_ms, row.latest_deadline_ms)?;
        if taira_ms >= target
            && head.source_time_ms >= target
            && finality.source_height > head.source_height.max(row.latest_verified_height)
        {
            return Err(refuse(
                "SccpAdvanceRequired: advance the source head before proving this height",
            ));
        }
    }
    Ok(())
}

/// A proof may authenticate a newer height than the retained light-client head.
/// The eventual cutoff must cover every height we have already accepted.
pub(super) fn accept_proof(
    state: &mut StateTransaction<'_, '_>,
    key: records::Key,
    finality: SccpLcPointV1,
) -> Result<(), Error> {
    check_cutoff(
        &*state.world,
        key,
        finality,
        state.block_unix_timestamp_ms(),
        &light_clients::WorldLightClientView(&*state.world),
    )?;
    let mut row = risk::get(&*state.world, key);
    if finality.source_height > row.latest_verified_height {
        row.latest_verified_height = finality.source_height;
        risk::put(state, key, row)?;
    }
    Ok(())
}

/// Keep the exact pending face in step with proof insertion and terminal settlement.
/// This includes claims registered before quarantine, with no history walk on closure.
pub(super) fn adjust_face(
    state: &mut StateTransaction<'_, '_>,
    key: records::Key,
    amount: u128,
    enroll: bool,
) -> Result<(), Error> {
    let mut row = risk::get(&*state.world, key);
    row.pending_inbound_amount = if enroll {
        row.pending_inbound_amount.checked_add(amount)
    } else {
        row.pending_inbound_amount.checked_sub(amount)
    }
    .ok_or_else(|| refuse("registered inbound amount out of range"))?;
    risk::put(state, key, row)
}

/// Enact Parliament's opening of the sole proof window of a quarantined revision.
/// # Errors
/// Refuses absent quarantine, an existing window, empty duration or timestamp overflow.
pub fn open(
    state: &mut StateTransaction<'_, '_>,
    network: SccpNetworkV1,
    revision: u32,
    window_ms: u64,
) -> Result<(), Error> {
    let key = (network, revision);
    let world = &*state.world;
    if !risk::selected(world.runtime_selection()) || store::parameters::get(world).is_none() {
        return Err(refuse(
            "source cutoff requires active risk accounting and parameters",
        ));
    }
    if store::routes::get(world, &network)
        .and_then(|route| route.revisions.get(&revision))
        .is_none_or(|record| record.quarantine.is_none())
    {
        return Err(refuse("revision is not quarantined"));
    }
    if records::get(world, &key).is_some() || window_ms == 0 {
        return Err(refuse("window exists or duration is zero"));
    }
    if !risk::permits_reconciliation(world) {
        return Err(refuse(
            "SCCP reconciliation completion instructions are unavailable",
        ));
    }
    let opened_at_ms = state.block_unix_timestamp_ms();
    let latest_deadline = risk::get(world, key).latest_deadline_ms;
    let earliest_cut = cutoff_time(opened_at_ms, latest_deadline)?;
    let closes_at_ms = opened_at_ms
        .checked_add(window_ms)
        .ok_or_else(|| refuse("window deadline overflow"))?
        .max(earliest_cut);
    records::put(
        state,
        key,
        SccpReconciliationStateV1 {
            opened_at_ms,
            closes_at_ms,
            forged_supply: 0,
            rho: None,
            settled_face: 0,
        },
    )?;
    state
        .world
        .emit_events(Some(SccpEvent::ReconciliationOpened(
            SccpReconciliationOpenedV1 {
                network,
                revision,
                opened_at_ms,
                closes_at_ms,
            },
        )));
    Ok(())
}

/// Contribute existing XOR to the uncovered face of one open reconciliation.
/// The signed authority is the sole payer. The contribution increases the same
/// reserved backing used for pending refunds and burns, in that order, and
/// creates no new outbound nonce, commitment, refund or repayment entitlement.
///
/// # Errors
/// Rejects a stale quote, an inactive window, an unsupported amount or a refused debit.
pub(super) fn execute_fund(
    instruction: FundSccpReconciliationV1,
    authority: &AccountId,
    state: &mut StateTransaction<'_, '_>,
) -> Result<(), Error> {
    risk::require_funding_selected(state)?;
    let world = &*state.world;
    let key = (instruction.network, instruction.revision);
    if !store::parameters::get(world)
        .as_ref()
        .is_some_and(|params| params.enabled)
        || TransactionParent(&state.world).degraded_run() != 0
        || hold::fast_taira(world, key.0, Some(state.block_unix_timestamp_ms()))
        || escrow::is_escrow(world, authority)
    {
        return Err(refuse(
            "XOR contributions are unavailable for this authority or route",
        ));
    }
    let window = records::get(world, &key)
        .filter(|w| w.rho.is_none() && w.opened_at_ms == instruction.opened_at_ms)
        .ok_or_else(|| refuse("contribution requires the named open reconciliation"))?;
    let mut route = store::routes::get(world, &key.0)
        .cloned()
        .ok_or_else(|| refuse("unknown contribution route"))?;
    let revision = route
        .revisions
        .get_mut(&key.1)
        .filter(|r| {
            r.activation.settles()
                && r.quarantine
                    .is_some_and(|q| q.certificate_id == instruction.quarantine_certificate_id)
        })
        .ok_or_else(|| refuse("contribution requires the named unpaused quarantine"))?;
    if revision.liability != instruction.expected_liability {
        return Err(refuse("stale contribution liability"));
    }
    let amount = taira_units(&instruction.amount)
        .map_err(|error| refuse(format_args!("contribution amount: {error}")))?;
    // Each independent pool has u128 face. The eligible backing cannot exceed
    // the u128 deployment cap even when their mathematical sum is larger.
    let face = records::pending_refunds(world, &key)
        .saturating_add(risk::get(world, key).pending_inbound_amount);
    revision.liability = revision
        .liability
        .checked_add(amount)
        .filter(|&after| {
            after <= face
                && after <= revision.max_wrapped_supply
                && after.checked_add(window.forged_supply).is_some()
        })
        .ok_or_else(|| refuse("contribution exceeds uncovered face or revision limits"))?;
    // The movement's canonical binding also includes the payer and the escrow
    // asset ids. While the quarantine holds, liability can only rise, so the
    // same signed quote cannot debit twice, even in one transaction.
    let binding = hashes::keccak256(&[
        FundSccpReconciliationV1::WIRE_ID.as_bytes(),
        state.network_id().as_bytes(),
        &key.0.domain_id().to_be_bytes(),
        &key.1.to_be_bytes(),
        &instruction.quarantine_certificate_id,
        &instruction.opened_at_ms.to_be_bytes(),
        &instruction.expected_liability.to_be_bytes(),
        &amount.to_be_bytes(),
    ]);
    escrow::lock(state, key.0, authority, amount, binding)?;
    store::routes::insert(state, key.0, route)?;
    Ok(())
}

/// Permissionless forged-mint proof during a quarantined revision's open proof window.
/// # Errors
/// Refuses a closed window, invalid source proof or payload binding, a genuine or repeated
/// message id, or forged-supply overflow. Original local resource refusals abort publication.
pub fn execute_prove(
    instruction: &ProveSccpForgedMintV1,
    _authority: &AccountId,
    state: &mut StateTransaction<'_, '_>,
) -> Result<(), Error> {
    let (network, revision) = (instruction.network, instruction.revision);
    let key = (network, revision);
    let mut record = records::get(&*state.world, &key)
        .copied()
        .ok_or_else(|| refuse("window is absent"))?;
    if record.rho.is_some() {
        return Err(refuse("proof window is closed"));
    }
    let route = store::routes::get(&*state.world, &network)
        .and_then(|route| route.revisions.get(&revision))
        .filter(|route| route.quarantine.is_some())
        .ok_or_else(|| refuse("revision is not quarantined"))?;
    let deployment = route.deployment;
    let liability = route.liability;
    // Borrowed canonical parsing allocates no scratch payload or variable fields.
    let bytes = instruction.proof.payload.as_bytes();
    let payload = SccpTransferPayloadRefV1::decode(bytes)
        .map_err(|error| refuse(format_args!("payload: {error}")))?;
    if !payload.is_outbound()
        || payload.target() != Some(network)
        || payload.route_revision != revision
    {
        return Err(refuse("payload belongs to another lane or revision"));
    }
    let lane = network::lane_bytes(
        SccpNetworkV1::SoraTaira,
        network,
        state.network_id().as_bytes(),
    )
    .ok_or_else(|| refuse("invalid external lane"))?;
    let message_id = hashes::message_id(&lane, &hashes::payload_hash(bytes));
    if store::outbound_messages::get(&*state.world, &message_id)
        .is_some_and(|original| original.network == network && original.revision == revision)
    {
        return Err(refuse("message was genuinely recorded on Taira"));
    }
    if records::proven(&*state.world, key, &message_id) {
        return Err(refuse("forged mint was already proven"));
    }
    let next_supply = record
        .forged_supply
        .checked_add(payload.amount)
        .filter(|sum| liability.checked_add(*sum).is_some())
        .ok_or_else(|| refuse("liability plus forged supply overflows"))?;
    let verified = light_clients::verify_source_proof(state, network, &instruction.proof.source)?;
    let SccpNormalizedEventV1::Finalized {
        emitter,
        message_id: proven_id,
        nonce,
        amount,
        ..
    } = verified.event
    else {
        return Err(refuse("proof does not authenticate a finalization"));
    };
    bind_finalization(
        &deployment,
        &emitter,
        (message_id, payload.nonce, payload.amount),
        (proven_id, nonce, amount),
    )?;
    accept_proof(state, key, verified.finality)?;
    records::prove(state, key, message_id, payload.amount)?;
    record.forged_supply = next_supply;
    records::put(state, key, record)?;
    state
        .world
        .emit_events(Some(SccpEvent::ForgedMintProven(SccpForgedMintProvenV1 {
            network,
            revision,
            message_id,
            amount: payload.amount,
        })));
    Ok(())
}

/// Bind the authenticated event to its registered deployment and canonical payload.
fn bind_finalization(
    deployment: &iroha_data_model::sccp::deployment::SccpDeploymentV1,
    emitter: &iroha_sccp::light_client::proof::SccpSourceEmitterV1,
    (message_id, payload_nonce, payload_amount): ([u8; 32], u64, u128),
    (proven_id, nonce, amount): ([u8; 32], u64, Option<u128>),
) -> Result<(), Error> {
    if !cfg!(all(test, sumeragi_core_mutation = "HC287"))
        && (!emitter.matches(deployment)
            || proven_id != message_id
            || nonce != payload_nonce
            || amount.is_some_and(|amount| amount != payload_amount))
    {
        return Err(refuse(
            "finalization differs from its deployment or payload",
        ));
    }
    Ok(())
}

/// Wait for finalized source time to pass the last possible mint and allow a
/// day to submit voids. Then pin that source prefix and give proof submitters
/// an entire evidence grace in liability-clock time. An unusable client moves
/// the next check forward. Reinitialization restarts the grace without
/// expanding the set of eligible source events, unless the replacement
/// contradicts the cut. No event can then be proven through it, so the
/// replacement's own finalized head becomes the cut.
fn proof_grace(
    state: &mut StateTransaction<'_, '_>,
    key: records::Key,
    record: &mut SccpReconciliationStateV1,
) -> Result<bool, Error> {
    let now = state.block_unix_timestamp_ms();
    let profiles = light_clients::executing_profiles(state)?;
    let usable = light_clients::usable_in_transaction(state, &profiles, key.0)?;
    let world = &*state.world;
    let mut row = risk::get(world, key);
    let target = cutoff_time(record.opened_at_ms, row.latest_deadline_ms)?;
    let lc = *store::liability_clock::get(world);
    // A profile enacted in this block owns the new subject revision, but the
    // outgoing verifier still executes. Neither can start or finish grace yet.
    let revision = light_clients::progress_revision(state, key.0);
    let mut moved_cut = false;
    let chain = key.0.source_chain();
    let point = store::light_clients::get(world, &chain)
        .filter(|_| usable)
        .map(|client| client.head.latest_finalized)
        .filter(|point| {
            point.source_time_ms >= target && point.source_height >= row.latest_verified_height
        })
        .filter(|point| {
            let Some(window) = row.proof_window else {
                return true;
            };
            let cut = window.source;
            // Only a later governed revision may overrule the cut. The client that pinned it
            // cannot, however its own data came to conflict.
            moved_cut = revision.is_some_and(|revision| revision > window.light_client_revision)
                && contradicts(
                    cut,
                    *point,
                    store::light_client_checkpoints::get(world, &(chain, cut.source_height)),
                );
            moved_cut
                || (at_or_before(cut, *point)
                    && checkpoint_agrees(&light_clients::WorldLightClientView(world), key.0, cut))
        });
    let wait = if let Some((point, revision)) = point.zip(revision) {
        let parameters = store::parameters::get(world)
            .as_ref()
            .ok_or_else(|| refuse("missing proof window parameters"))?;
        let window = row.proof_window.get_or_insert(SccpProofWindowV1 {
            source: point,
            light_client_revision: revision,
            start_lc: lc,
            window_ms: parameters.forgery_evidence_grace_ms,
            refund_shortfall: None,
        });
        if window.light_client_revision != revision {
            window.light_client_revision = revision;
            window.start_lc = lc;
            if moved_cut && !cfg!(all(test, sumeragi_core_mutation = "HC1060")) {
                window.source = point;
            }
        }
        let remaining = window
            .window_ms
            .saturating_sub(lc.saturating_sub(window.start_lc));
        if remaining == 0 {
            return Ok(true);
        }
        remaining
    } else {
        if let Some(window) = row.proof_window.as_mut() {
            window.start_lc = lc;
        }
        SCCP_MIN_HEARTBEAT_MS_V1
    };
    record.closes_at_ms = now
        .checked_add(wait)
        .ok_or_else(|| refuse("source retry deadline overflow"))?;
    risk::put(state, key, row)?;
    records::put(state, key, *record)?;
    Ok(false)
}

/// Advance a due proof window or fix its two independent rates in constant work.
/// # Errors
/// Refuses missing route liability, overflow or original local State admission failure.
/// Returns false only if the window is absent, already closed or not yet due.
pub fn end_one(
    state: &mut StateTransaction<'_, '_>,
    network: SccpNetworkV1,
    revision: u32,
) -> Result<bool, Error> {
    let key = (network, revision);
    let Some(mut record) = records::get(&*state.world, &key).copied() else {
        return Ok(false);
    };
    if record.rho.is_some() || state.block_unix_timestamp_ms() < record.closes_at_ms {
        return Ok(false);
    }
    if !proof_grace(state, key, &mut record)? {
        // The rank-three item consumed its due entry by rescheduling it.
        return Ok(true);
    }
    let guard = super::conservation::CloseGuard::capture(&*state.world, key)?;
    let liability = guard.liability;
    let mut row = risk::get(&*state.world, key);
    let refunds = if cfg!(all(test, sumeragi_core_mutation = "HC289")) {
        0
    } else {
        records::pending_refunds(&*state.world, &key)
    };
    if liability < refunds {
        let window = row
            .proof_window
            .as_mut()
            .ok_or_else(|| refuse("missing proof cutoff"))?;
        window.refund_shortfall = Some(SccpReconciliationRatioV1 {
            backing: liability,
            denominator: refunds,
        });
        risk::put(state, key, row)?;
    }
    // The proven forgery total is independent evidence. Pay against actual
    // enrolled face, never more than face when some tokens were not presented.
    let backing = liability
        .saturating_sub(refunds)
        .min(row.pending_inbound_amount);
    record.rho = Some(SccpReconciliationRatioV1 {
        backing,
        denominator: row.pending_inbound_amount.max(1),
    });
    records::put(state, key, record)?;
    state
        .world
        .emit_events(Some(SccpEvent::ReconciliationSettled(
            SccpReconciliationSettledV1 {
                network,
                revision,
                backing,
                forged_supply: record.forged_supply,
            },
        )));
    // Every enrolled face is positive. Check the expected booking from the
    // original amounts independently of the pending counters used by the writer.
    let empty = refunds == 0 && row.pending_inbound_amount == 0;
    reserve_residual(state, key)?;
    guard.verify(&*state.world, empty)?;
    Ok(true)
}

/// Retain rounding dust and unused backing in the governed stranded account.
/// No claimant wins a race for the last unit. A late or unreachable void is
/// a matter for an explicit ReleaseStranded decision, never an automatic debit.
pub(super) fn reserve_residual(
    state: &mut StateTransaction<'_, '_>,
    key: records::Key,
) -> Result<(), Error> {
    let world = &*state.world;
    if !is_reconciled(world, key.0, key.1)
        || store::pending_count(world, &key) != (0, 0)
        || risk::get(world, key).pending_inbound_amount != 0
        || records::pending_refunds(world, &key) != 0
    {
        return Ok(());
    }
    let mut route = store::routes::get(world, &key.0)
        .cloned()
        .ok_or_else(|| refuse("missing residual route"))?;
    let revision = route
        .revisions
        .get_mut(&key.1)
        .ok_or_else(|| refuse("missing residual revision"))?;
    if revision.liability != 0 {
        route.stranded = route
            .stranded
            .checked_add(revision.liability)
            .ok_or_else(|| refuse("stranded reserve overflow"))?;
        revision.liability = 0;
        store::routes::insert(state, key.0, route)?;
    }
    Ok(())
}

/// The exact payout for a reconciled claim, absent for ordinary settlement.
/// # Errors
/// Refuses structurally corrupt stored ratios; valid rates always yield a u128 payout.
pub(super) fn claim_payout(
    world: &(impl WorldReadOnly + ?Sized),
    network: SccpNetworkV1,
    revision: u32,
    amount: u128,
    liability: u128,
) -> Result<Option<u128>, Error> {
    let key = (network, revision);
    let Some(record) = records::get(world, &key) else {
        return Ok(None);
    };
    let Some(rate) = record.rho else {
        return Ok(None);
    };
    let available = liability.saturating_sub(records::pending_refunds(world, &key));
    iroha_sccp::v1::reconciliation::payout(rate.backing, rate.denominator, amount, available)
        .map(Some)
        .ok_or_else(|| refuse("invalid stored settlement rate"))
}

/// Advance face accounting only after a claim has actually left Pending in this transaction.
/// # Errors
/// Refuses original local State admission failure; ordinary claims have no reconciliation effect.
pub(super) fn claim_settled(
    state: &mut StateTransaction<'_, '_>,
    network: SccpNetworkV1,
    revision: u32,
    message_id: [u8; 32],
    amount: u128,
    payout: u128,
) -> Result<(), Error> {
    let key = (network, revision);
    let Some(mut record) = records::get(&*state.world, &key)
        .copied()
        .filter(|record| record.rho.is_some())
    else {
        return Ok(());
    };
    record.settled_face = record
        .settled_face
        .checked_add(amount)
        .ok_or_else(|| refuse("registered face overflow"))?;
    records::put(state, key, record)?;
    state
        .world
        .emit_events(Some(SccpEvent::ReconciledClaimSettled(
            SccpReconciledClaimSettledV1 {
                network,
                revision,
                message_id,
                amount,
                payout,
            },
        )));
    reserve_residual(state, key)
}

#[cfg(test)]
pub(super) mod tests;
