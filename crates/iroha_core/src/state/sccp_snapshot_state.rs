//! Mandatory SCCP v1 snapshot envelope with exact MV predecessors (`specs/sccp.md` §4).
//!
//! Core SCCP stores have compound or binary keys without a JSON key codec. The governed
//! risk tables have JSON keys and use the normal runtime installation envelope. For core stores,
//! this module persists them as canonical bare Norito records through the shared snapshot
//! storage envelope and the SCCP cells through their current/predecessor JSON envelopes.
//! The State snapshot carries the envelope under one `sccp` member, bound to the same
//! publication generation as World.
//!
//! Restore applies each store's structural rules and checks the joins between messages,
//! deployments, proof windows and accounting in both images before publication. It uses
//! the original undo entries to replay the latest block's releases and verify that
//! previously fixed cutoffs, prices and unlock times survived the transition.

use super::*;
use crate::smartcontracts::isi::sccp::{
    anchor_record::{AnchorRecordError, RetainedSccpAnchors},
    generation_record::{GenerationRecordError, RetainedSccpGeneration},
    pause_record::{
        PauseRecordError, RetainedSccpFastPause, RetainedSccpFastPauseRound, RetainedSccpPausePanel,
    },
    store,
};
use crate::state::deserialize::StateRestoreError;
use iroha_allocation::{AllocationBudget, AllocationRefusal, AllocationReservation};

mod destinations;
pub(super) mod history;
mod pricing;
mod proof_sources;
pub(super) mod transfers;

/// Snapshot syntax and original resource refusal remain distinct through the State reader.
#[derive(Debug, thiserror::Error)]
pub enum SccpRestoreError {
    /// Malformed canonical current or predecessor data.
    #[error(transparent)]
    Json(#[from] json::Error),
    /// The original enclosing map or Cell allocation refused restoration.
    #[error(transparent)]
    Storage(#[from] mv::storage::AdmittedStorageError),
    /// The complete current/undo graph was refused before any partial owner was created.
    #[error("snapshot SCCP original graph admission refused: {0}")]
    Admission(#[from] AllocationRefusal),
    /// Generation graph admission refused; original allocation identity is retained.
    #[error("sccp_committee_generations: {0}")]
    Generation(#[from] GenerationRecordError),
    /// Stored validator bytes retain the original native decode or allocation refusal.
    #[error("SCCP validator set: {0}")]
    LightClient(#[from] iroha_sccp::light_client::prepared::SccpLcAttemptErrorV1),
    /// Open-anchor graph admission refused; original allocation identity is retained.
    #[error("sccp_anchor_open: {0}")]
    Anchors(#[from] AnchorRecordError),
    /// Pause, panel or endorsement graph failed without discarding its original refusal.
    #[error("SCCP pause State: {0}")]
    Pause(#[from] PauseRecordError),
    /// Fixed reconciliation snapshot decoder refused its original local resources.
    #[error("SCCP reconciliation snapshot decoder: {0}")]
    ReconciliationDecode(norito::core::DecodeResourceError),
}

/// Admit exactly the scratch space needed to check a permanent index. Keep
/// pool refusals distinct from physical failures and invalid snapshot data.
fn index_buffer<T>(
    capacity: usize,
    budget: &AllocationBudget,
) -> Result<iroha_allocation::ChargedBuffer<T>, SccpRestoreError> {
    use iroha_allocation::{ChargedBuffer, ChargedBufferError};
    ChargedBuffer::new(capacity, budget).map_err(|error| match error {
        ChargedBufferError::Admission(original) => SccpRestoreError::Admission(original),
        ChargedBufferError::Allocator { .. } => mv::storage::AdmittedStorageError::Allocator {
            layout: std::alloc::Layout::array::<T>(capacity)
                .expect("physical allocation follows layout admission"),
        }
        .into(),
    })
}

/// Decode the canonical deployment key without narrowing an unknown network.
fn deployment_key(encoded: u64) -> Result<(SccpNetworkV1, u32), SccpRestoreError> {
    use iroha_data_model::sccp::{registry::SCCP_ROUTE_NETWORKS_V1, risk::risk_key};
    let revision = u32::try_from(encoded & u64::from(u32::MAX)).expect("low 32 bits");
    SCCP_ROUTE_NETWORKS_V1
        .into_iter()
        .find(|network| revision != 0 && risk_key(*network, revision) == encoded)
        .map(|network| (network, revision))
        .ok_or_else(|| invalid("sccp_risk", "unknown deployment key").into())
}

/// Match each proof and release counter to its own deployment and liability clock.
/// A later freeze or client replacement may leave historical provenance behind.
/// It must never validate an impossible value in the earlier image.
fn validate_risk_deployments<C: Send + Sync + 'static>(
    risk: &mut Storage<u64, iroha_data_model::sccp::risk::SccpRiskV1>,
    routes: &mut Storage<SccpNetworkV1, SccpRouteV1>,
    governance: &mut Storage<SccpGovernanceSubjectV1, u64>,
    records: &mut crate::smartcontracts::isi::sccp::reconciliation_store::Records,
    clock: &Cell<u64, C>,
    generations: &mut CommitteeStorage,
    current: &Cell<u64, C>,
) -> Result<(), SccpRestoreError> {
    use crate::smartcontracts::isi::sccp::risk::DAY_MS;
    let generations = generations.history();
    let current_id = *current.view().get();
    let parent_id = current.predecessor_view().get().unwrap_or(current_id);
    let records = records.history();
    let risk = risk.history();
    let routes = routes.history();
    let governance = governance.history();
    let now = *clock.view().get();
    let previous = clock.predecessor_view().get().unwrap_or(now);
    let current_rows = risk.current().iter().map(|(key, row)| (key, row, false));
    let previous_rows = risk.iter_before_block().map(|(key, row)| (key, row, true));
    for (&encoded, row, before) in current_rows.chain(previous_rows) {
        let (network, revision) = deployment_key(encoded)?;
        let subject = SccpGovernanceSubjectV1::LightClient(network.source_chain());
        let (route, version, lc) = if before {
            (
                routes.get_before_block(&network),
                governance.get_before_block(&subject),
                previous,
            )
        } else {
            (
                routes.current().get(&network),
                governance.current().get(&subject),
                now,
            )
        };
        let deployment = route
            .and_then(|r| r.revisions.get(&revision))
            .ok_or_else(|| invalid("sccp_risk", "missing deployment for risk accounting"))?;
        let initial = deployment.initial_committee;
        let version = version.copied().unwrap_or(0);
        if let Some(pin) = row.proven_rotation {
            let (highest, retained) = if before {
                (parent_id, generations.get_before_block(&pin.generation))
            } else {
                (current_id, generations.current().get(&pin.generation))
            };
            // Old pins can outlive a pruned successor. A newly proven pin,
            // including one reauthenticated after replacement, must have
            // been available to original_handoff in the original parent.
            let fresh = !before
                && risk.get_before_block(&encoded).is_none_or(|old| {
                    old.proven_rotation != Some(pin)
                        || old.rotation_client_revision != row.rotation_client_revision
                });
            let outgoing = pin.generation.saturating_sub(1);
            let conflicts = |record: &RetainedSccpGeneration, prior: bool| {
                let previous = if prior {
                    generations.get_before_block(&outgoing)
                } else {
                    generations.current().get(&outgoing)
                };
                !record.matches_rotation_pin(&pin, previous)
            };
            if pin.generation > highest
                || (pin.generation == highest && retained.is_none())
                || retained.is_some_and(|record| conflicts(record, before))
                || (fresh
                    && (pin.generation > parent_id
                        || generations
                            .get_before_block(&pin.generation)
                            .is_none_or(|record| conflicts(record, true))))
            {
                return Err(invalid(
                    "sccp_risk",
                    "rotation pin differs from original native generation",
                )
                .into());
            }
        }
        if before
            && (row.rotation_client_revision != 0 || row.frozen_void_client_revision != 0)
            && routes
                .current()
                .get(&network)
                .is_some_and(|r| r.revisions.contains_key(&revision))
        {
            // Only removing an unused staged revision can discard its evidence.
            // A verifier change permits reproof, never a rollback of provenance.
            let next = risk.current().get(&encoded).copied().unwrap_or_default();
            if next.frozen_void_client_revision < row.frozen_void_client_revision
                || next.rotation_client_revision < row.rotation_client_revision
                || (next.rotation_client_revision == row.rotation_client_revision
                    && row
                        .proven_rotation
                        .zip(next.proven_rotation)
                        .is_some_and(|(old, new)| {
                            old != new
                                && (new.generation <= old.generation
                                    || new.start_height <= old.start_height)
                        }))
            {
                return Err(
                    invalid("sccp_risk", "deployment progress regressed across restore").into(),
                );
            }
        }
        if row.proven_rotation.is_some() != (row.rotation_client_revision != 0)
            || row.rotation_client_revision > version
            || row.frozen_void_client_revision > version
            || (row.frozen_void_client_revision != 0 && !deployment.destination_frozen)
            || row.proven_rotation.is_some_and(|pin| {
                !pin.is_well_formed()
                    || pin.generation < 2
                    || pin.start_height < 2
                    || pin.generation <= initial.generation
                    || pin.start_height <= initial.start_height
            })
            || row.proof_window.is_some_and(|w| {
                w.light_client_revision == 0 || w.light_client_revision > version || w.start_lc > lc
            })
        {
            return Err(invalid(
                "sccp_risk",
                "invalid deployment progress proof, clock or client revision",
            )
            .into());
        }
        if let Some(window) = row.proof_window {
            let key = (network, revision);
            let record = if before {
                records.get_before_block(&key)
            } else {
                records.current().get(&key)
            };
            if !before {
                // G2a observes the parent client. A G3 enactment or a later
                // transaction may replace it after the window starts or closes.
                let closing = record.is_some_and(|r| r.rho.is_some())
                    && records
                        .revert_map()
                        .get(&key)
                        .is_some_and(|old| old.as_ref().is_none_or(|r| r.rho.is_none()));
                let mut binding = false;
                if let Some(old) = risk.revert_map().get(&encoded) {
                    let prior = old.as_ref().and_then(|r| r.proof_window);
                    binding = prior
                        .is_none_or(|w| w.light_client_revision != window.light_client_revision);
                    // An unusable client can restart grace without rebinding.
                    if (binding || prior.is_some_and(|w| w.start_lc != window.start_lc))
                        && window.start_lc != lc
                    {
                        return Err(invalid("sccp_risk", "incorrect proof grace restart").into());
                    }
                }
                if (closing || binding)
                    && governance.get_before_block(&subject) != Some(&window.light_client_revision)
                {
                    return Err(invalid("sccp_risk", "stale reconciliation verifier").into());
                }
            }
            // An open window can wait for a usable client beyond its deadline.
            // A priced window must already have observed the full grace period.
            if record.is_some_and(|record| record.rho.is_some())
                && lc.saturating_sub(window.start_lc) < window.window_ms
            {
                return Err(invalid(
                    "sccp_risk",
                    "reconciliation priced before proof grace elapsed",
                )
                .into());
            }
        }
        if row.release_day > lc / DAY_MS
            || (row.release_day == 0 && row.released_previous != 0)
            || row
                .released_previous
                .checked_add(row.released_today)
                .is_none_or(|gross| gross > deployment.max_wrapped_supply)
        {
            return Err(
                invalid("sccp_risk", "invalid liability day or gross release amount").into(),
            );
        }
    }
    Ok(())
}

/// Borrow the original burn without allocating a decoded recipient or sender.
fn inbound_face(record: &iroha_data_model::sccp::inbound::SccpInboundRecordV1) -> Option<u128> {
    let burn = crate::smartcontracts::isi::sccp::inbound::decode_inbound_payload(
        record.network,
        record.revision,
        &record.payload,
    )
    .ok()?;
    (record.fee_due < burn.amount).then_some(burn.amount)
}

/// Return the ids of two ascending sequences in ascending order.
fn merged(
    first: impl Iterator<Item = [u8; 32]>,
    second: impl Iterator<Item = [u8; 32]>,
) -> impl Iterator<Item = [u8; 32]> {
    let (mut first, mut second) = (first.peekable(), second.peekable());
    std::iter::from_fn(move || match (first.peek(), second.peek()) {
        (Some(a), Some(b)) if b < a => second.next(),
        (Some(_), _) => first.next(),
        (None, _) => second.next(),
    })
}

/// Replay the latest block's gross releases from the touched inbound messages, and from the
/// refunds of networks with attested events, which count like claims.
/// Only deployments with a discharge need an admitted scratch row.
/// A block with no payout for a deployment must leave its buckets alone, even
/// when the liability clock has advanced by several days.
#[expect(
    clippy::too_many_arguments,
    reason = "each table keeps its own original undo image"
)]
fn validate_release_history(
    inbound: &mut Storage<[u8; 32], iroha_data_model::sccp::inbound::SccpInboundRecordV1>,
    outbound: &mut Storage<[u8; 32], iroha_data_model::sccp::outbound::SccpOutboundMessageRecordV1>,
    risk: &mut Storage<u64, iroha_data_model::sccp::risk::SccpRiskV1>,
    records: &mut crate::smartcontracts::isi::sccp::reconciliation_store::Records,
    routes: &mut Storage<SccpNetworkV1, SccpRouteV1>,
    unlocks: &mut Storage<String, u64>,
    lc: u64,
    budget: &AllocationBudget,
) -> Result<(), SccpRestoreError> {
    use crate::smartcontracts::isi::sccp::{
        reconciliation_store::{Key, Mode, ReleaseTotals},
        risk::{release_time, rotate},
        solana_limits::daily_limit,
    };
    use iroha_data_model::sccp::{
        inbound::SccpInboundStatusV1 as Status, outbound::SccpOutboundStatusV1, risk::risk_key,
    };

    let mismatch = || {
        SccpRestoreError::from(invalid(
            "sccp_risk",
            "gross release history differs from settled burns",
        ))
    };
    let inbound = inbound.history();
    let outbound = outbound.history();
    let risk = risk.history();
    let records = records.history();
    let routes = routes.history();
    let unlocks = unlocks.history();
    let sums = mv::storage::Storage::<Key, ReleaseTotals, Mode>::try_new_admitted(budget.clone())?;
    sums.try_with_admitted_block(|block| {
        for (id, before) in inbound.revert_map().iter() {
            // check_burn_changes already checked permanence and immutable fields.
            if before.as_ref().is_some_and(|old| !old.status.is_pending()) {
                continue;
            }
            let Some(after) = inbound.current().get(id) else {
                continue; // Inserted and removed in this block.
            };
            let amount = match &after.status {
                Status::Pending(_) => continue,
                Status::Released(value) | Status::Stranded(value) => value.payout,
                Status::Bounced(value) => value.payout,
            };
            let key = (after.network, after.revision);
            let mut total = block.get(&key).copied().unwrap_or_default();
            let face = inbound_face(after).ok_or_else(mismatch)?;
            // Pricing runs at block start. All discharges in the block see
            // the same rate, including burns whose payout rounds to zero.
            let due = match records.current().get(&key).and_then(|r| r.rho) {
                Some(rate) => {
                    total.priced_face = total.priced_face.checked_add(face).ok_or_else(mismatch)?;
                    iroha_sccp::v1::reconciliation::payout(
                        rate.backing,
                        rate.denominator,
                        face,
                        rate.backing,
                    )
                    .ok_or_else(mismatch)?
                }
                None => face,
            };
            if amount != due || (amount == 0 && !matches!(after.status, Status::Released(_))) {
                return Err(mismatch());
            }
            total.gross = total.gross.checked_add(amount).ok_or_else(mismatch)?;
            // A burn proven and settled in this block has a fresh, positive
            // grace period. Earlier enrollments retain their original unlock.
            let early = if before.is_some() {
                lc < release_time(id, |key| unlocks.get_before_block(key).copied())
                    .ok_or_else(mismatch)?
            } else {
                true
            };
            if early {
                total.before_unlock = total
                    .before_unlock
                    .checked_add(amount)
                    .ok_or_else(mismatch)?;
            }
            block
                .try_insert_admitted(key, total)
                .map_err(|(_, error)| SccpRestoreError::Storage(error))?;
        }
        let refunded =
            |status: &SccpOutboundStatusV1| matches!(status, SccpOutboundStatusV1::Refunded(_));
        for (id, before) in outbound.revert_map().iter() {
            let Some(after) = outbound.current().get(id).filter(|after| {
                after.network.is_attested()
                    && refunded(&after.status)
                    && !before.as_ref().is_some_and(|old| refunded(&old.status))
            }) else {
                continue;
            };
            // A refund waits for at least a day, so its void was proven in an earlier block.
            if release_time(id, |key| unlocks.get_before_block(key).copied())
                .is_none_or(|unlock| lc < unlock)
            {
                return Err(mismatch());
            }
            let key = (after.network, after.revision);
            let mut total = block.get(&key).copied().unwrap_or_default();
            total.gross = total.gross.checked_add(after.amount).ok_or_else(mismatch)?;
            block
                .try_insert_admitted(key, total)
                .map_err(|(_, error)| SccpRestoreError::Storage(error))?;
        }
        for (&key, total) in block.iter() {
            if (total.gross != 0 && risk.revert_map().get(&risk_key(key.0, key.1)).is_none())
                || (total.priced_face != 0 && records.revert_map().get(&key).is_none())
            {
                return Err(mismatch());
            }
        }
        for (key, old) in records.revert_map().iter() {
            let prior = old.as_ref().map_or(0, |r| r.settled_face);
            let face = block.get(key).map_or(0, |total| total.priced_face);
            if prior.checked_add(face).ok_or_else(mismatch)?
                != records.current().get(key).map_or(0, |r| r.settled_face)
            {
                return Err(mismatch());
            }
        }
        for (&encoded, old) in risk.revert_map().iter() {
            let key = deployment_key(encoded)?;
            let mut expected = old.unwrap_or_default();
            if let Some(total) = block.get(&key).filter(|total| total.gross != 0) {
                expected = rotate(expected, lc).ok_or_else(mismatch)?;
                // Within-block order is unavailable. Even if every early
                // payout went first, it must fit the reduced allowance. A
                // network with attested events never pays early, and all it
                // pays must fit that allowance.
                let attested = key.0.is_attested();
                if attested && total.before_unlock != 0 {
                    return Err(mismatch());
                }
                let limited = if attested {
                    total.gross
                } else {
                    total.before_unlock
                };
                if limited != 0 {
                    let cap = routes
                        .current()
                        .get(&key.0)
                        .and_then(|route| route.revisions.get(&key.1))
                        .ok_or_else(mismatch)?
                        .max_wrapped_supply;
                    if expected
                        .released_previous
                        .checked_add(expected.released_today)
                        .and_then(|used| used.checked_add(limited))
                        .is_none_or(|used| used > daily_limit(cap))
                    {
                        return Err(mismatch());
                    }
                }
                expected.released_today = expected
                    .released_today
                    .checked_add(total.gross)
                    .ok_or_else(mismatch)?;
            }
            // Removing a never-activated staged deployment may discard a pin.
            // `proof_sources::validate_heights` compares the verified heights.
            let actual = risk.current().get(&encoded).copied().unwrap_or_default();
            if (
                expected.release_day,
                expected.released_today,
                expected.released_previous,
            ) != (
                actual.release_day,
                actual.released_today,
                actual.released_previous,
            ) {
                return Err(mismatch());
            }
        }
        Ok(())
    })
    .map_err(|error| match error {
        mv::storage::AdmittedBlockError::Admission(original) => original.into(),
        mv::storage::AdmittedBlockError::Callback(original) => original,
    })
}

/// Recompute the governed scalar amounts and maximum deadlines in the original
/// State pool. Both cuts keep the original payloads and message graphs borrowed.
fn validate_pending_inbound(
    inbound: &mut Storage<[u8; 32], iroha_data_model::sccp::inbound::SccpInboundRecordV1>,
    outbound: &mut Storage<[u8; 32], iroha_data_model::sccp::outbound::SccpOutboundMessageRecordV1>,
    risk: &mut Storage<u64, iroha_data_model::sccp::risk::SccpRiskV1>,
    unlocks: &mut Storage<String, u64>,
    budget: &AllocationBudget,
) -> Result<(), SccpRestoreError> {
    use crate::smartcontracts::isi::sccp::reconciliation_store::{Key, Refunds};
    use iroha_data_model::sccp::risk::SccpRiskV1;

    fn mismatch() -> SccpRestoreError {
        invalid(
            "sccp_risk",
            "pending burns, unlocks or outbound deadlines differ from original records",
        )
        .into()
    }
    fn image<'a>(
        rows: impl Iterator<Item = (Key, Option<u128>)>,
        risks: impl Iterator<Item = (&'a u64, &'a SccpRiskV1)>,
        deadlines: bool,
        budget: &AllocationBudget,
    ) -> Result<(), SccpRestoreError> {
        let sums = Refunds::try_new_admitted(budget.clone())?;
        sums.try_with_admitted_block(|block| {
            for (key, value) in rows {
                let value = value.ok_or_else(mismatch)?;
                let prev = block.get(&key).copied().unwrap_or(0_u128);
                let next = if deadlines {
                    prev.max(value)
                } else {
                    prev.checked_add(value).ok_or_else(mismatch)?
                };
                if next != prev {
                    block
                        .try_insert_admitted(key, next)
                        .map_err(|(_, error)| SccpRestoreError::Storage(error))?;
                }
            }
            let mut found = 0;
            for (&encoded, risk) in risks {
                let (network, revision) = deployment_key(encoded)?;
                let actual = if deadlines {
                    u128::from(risk.latest_deadline_ms)
                } else {
                    risk.pending_inbound_amount
                };
                if block.get(&(network, revision)).copied().unwrap_or(0) != actual {
                    return Err(mismatch());
                }
                found += usize::from(actual > 0);
            }
            if found != block.iter().count() {
                return Err(mismatch());
            }
            Ok(())
        })
        .map_err(|error| match error {
            mv::storage::AdmittedBlockError::Admission(original) => original.into(),
            mv::storage::AdmittedBlockError::Callback(original) => original,
        })
    }
    let inbound = inbound.history();
    let outbound = outbound.history();
    let risk = risk.history();
    let unlocks = unlocks.history();
    let pending = |(id, record): (
        &[u8; 32],
        &iroha_data_model::sccp::inbound::SccpInboundRecordV1,
    )| { record.status.is_pending().then_some(*id) };
    // A refund of a network with attested events waits like a claim.
    let refund = |(id, record): (
        &[u8; 32],
        &iroha_data_model::sccp::outbound::SccpOutboundMessageRecordV1,
    )| {
        (record.network.is_attested() && record.status.is_refund_pending()).then_some(*id)
    };
    let unlock = |(encoded, time): (&String, &u64)| {
        let mut id = [0_u8; 32];
        if *time == 0
            || encoded.bytes().any(|byte| byte.is_ascii_uppercase())
            || hex::decode_to_slice(encoded, &mut id).is_err()
        {
            None
        } else {
            Some(id)
        }
    };
    // Enrollment sets the unlock once. A retry may change the hold reason but
    // cannot shorten or extend a surviving proof's evidence grace.
    if unlocks.revert_map().iter().any(|(key, old)| {
        old.as_ref()
            .zip(unlocks.current().get(key))
            .is_some_and(|(a, b)| a != b)
    }) || !merged(
        inbound.current().iter().filter_map(pending),
        outbound.current().iter().filter_map(refund),
    )
    .map(Some)
    .eq(unlocks.current().iter().map(unlock))
        || !merged(
            inbound.iter_before_block().filter_map(pending),
            outbound.iter_before_block().filter_map(refund),
        )
        .map(Some)
        .eq(unlocks.iter_before_block().map(unlock))
    {
        return Err(mismatch());
    }
    let face = |(_, record): (
        &[u8; 32],
        &iroha_data_model::sccp::inbound::SccpInboundRecordV1,
    )| {
        record
            .status
            .is_pending()
            .then(|| ((record.network, record.revision), inbound_face(record)))
    };
    let deadline = |(_, record): (
        &[u8; 32],
        &iroha_data_model::sccp::outbound::SccpOutboundMessageRecordV1,
    )| {
        (
            (record.network, record.revision),
            Some(u128::from(record.deadline_ms)),
        )
    };
    image(
        inbound.current().iter().filter_map(face),
        risk.current().iter(),
        false,
        budget,
    )?;
    image(
        inbound.iter_before_block().filter_map(face),
        risk.iter_before_block(),
        false,
        budget,
    )?;
    image(
        outbound.current().iter().map(deadline),
        risk.current().iter(),
        true,
        budget,
    )?;
    image(
        outbound.iter_before_block().map(deadline),
        risk.iter_before_block(),
        true,
        budget,
    )
}

/// A pool priced at B / D, with P face still pending, has paid at most
/// floor(B * (D - P) / D). Subtract that amount from B so the lower bound
/// rounds up, even for a single remaining unit. Individual payouts round down
/// and can leave additional dust. Use the same exact wide product as settlement.
fn minimum_reserve(
    rate: iroha_data_model::sccp::reconciliation::SccpReconciliationRatioV1,
    pending: u128,
) -> Option<u128> {
    let paid_face = rate.denominator.checked_sub(pending)?;
    let paid = iroha_sccp::v1::reconciliation::payout(
        rate.backing,
        rate.denominator,
        paid_face,
        rate.backing,
    )?;
    rate.backing.checked_sub(paid)
}

/// A closed population needs its original cutoff, and its paid plus remaining
/// face must still explain the denominator. Validate both directions so a stray
/// cutoff cannot disable a healthy route.
fn validate_risk_windows(
    records: &mut crate::smartcontracts::isi::sccp::reconciliation_store::Records,
    risk: &mut Storage<u64, iroha_data_model::sccp::risk::SccpRiskV1>,
    routes: &mut Storage<SccpNetworkV1, SccpRouteV1>,
    refunds: &mut crate::smartcontracts::isi::sccp::reconciliation_store::Refunds,
) -> Result<(), SccpRestoreError> {
    use iroha_data_model::sccp::{
        params::{SCCP_MAX_FORGERY_EVIDENCE_GRACE_MS_V1, SCCP_MIN_FORGERY_EVIDENCE_GRACE_MS_V1},
        risk::risk_key,
    };
    let records = records.history();
    let risk = risk.history();
    let mismatch = || {
        invalid(
            "sccp_risk",
            "cutoff or allocation differs from reconciliation",
        )
    };
    let routes = routes.history();
    let refunds = refunds.history();
    // Two individually plausible images can still describe different histories.
    // Reinitialization may restart an open grace period, but cannot rewrite its
    // duration. Its source prefix changes only with a later verifier revision that
    // contradicts it (`proof_sources`). Pricing fixes both rates permanently.
    for (key, before) in records.iter_before_block() {
        let after = records.current().get(key).ok_or_else(mismatch)?;
        let id = risk_key(key.0, key.1);
        let prior = risk.get_before_block(&id).and_then(|row| row.proof_window);
        let next = risk.current().get(&id).and_then(|row| row.proof_window);
        if before.opened_at_ms != after.opened_at_ms
            || before.forged_supply > after.forged_supply
            || before.settled_face > after.settled_face
            || prior.is_some_and(|old| {
                next.is_none_or(|new| {
                    (old.source != new.source
                        && old.light_client_revision >= new.light_client_revision)
                        || old.window_ms != new.window_ms
                        || old.start_lc > new.start_lc
                        || old.light_client_revision > new.light_client_revision
                })
            })
            || (before.rho.is_some()
                && (before.rho != after.rho
                    || before.forged_supply != after.forged_supply
                    || before.closes_at_ms != after.closes_at_ms
                    || prior != next))
        {
            return Err(mismatch().into());
        }
    }
    let current = records.current().iter().map(|(key, record)| {
        (
            record,
            risk.current().get(&risk_key(key.0, key.1)),
            routes
                .current()
                .get(&key.0)
                .and_then(|r| r.revisions.get(&key.1)),
            refunds.current().get(key).copied().unwrap_or(0),
        )
    });
    let previous = records.iter_before_block().map(|(key, record)| {
        (
            record,
            risk.get_before_block(&risk_key(key.0, key.1)),
            routes
                .get_before_block(&key.0)
                .and_then(|r| r.revisions.get(&key.1)),
            refunds.get_before_block(key).copied().unwrap_or(0),
        )
    });
    let mut matched = 0usize;
    for (record, row, revision, refund_face) in current.chain(previous) {
        let Some((row, window)) = row.and_then(|row| row.proof_window.map(|window| (row, window)))
        else {
            if record.rho.is_some() {
                return Err(mismatch().into());
            }
            continue;
        };
        matched += 1;
        let target = record
            .opened_at_ms
            .max(row.latest_deadline_ms)
            .checked_add(SCCP_MIN_FORGERY_EVIDENCE_GRACE_MS_V1)
            .ok_or_else(mismatch)?;
        if !(SCCP_MIN_FORGERY_EVIDENCE_GRACE_MS_V1..=SCCP_MAX_FORGERY_EVIDENCE_GRACE_MS_V1)
            .contains(&window.window_ms)
            || window.source.source_time_ms < target
            || window.source.source_height < row.latest_verified_height
            || window.refund_shortfall.is_some_and(|rate| {
                rate.backing >= rate.denominator
                    || record.rho.is_none_or(|burns| burns.backing != 0)
            })
        {
            return Err(mismatch().into());
        }
        if let Some(rate) = record.rho {
            let face = record
                .settled_face
                .checked_add(row.pending_inbound_amount)
                .ok_or_else(mismatch)?;
            let revision = revision.ok_or_else(mismatch)?;
            let liability = revision.liability;
            let refund_reserve = match window.refund_shortfall {
                Some(refund_rate) => {
                    // With a refund shortfall, the historical refund backing was
                    // the entire liability. Contributions end when the window closes.
                    if liability > refund_rate.backing
                        || refund_rate.backing > revision.max_wrapped_supply
                    {
                        return Err(mismatch().into());
                    }
                    minimum_reserve(refund_rate, refund_face).ok_or_else(mismatch)?
                }
                None => {
                    // At a burn haircut the entire remainder after priority refunds
                    // was assigned to burns. Paying refunds decreases both liability
                    // and the priority reserve by the same amount. Only a full-price
                    // burn pool can have surplus above its initial backing.
                    if rate.backing < face && liability.saturating_sub(refund_face) > rate.backing {
                        return Err(mismatch().into());
                    }
                    refund_face
                }
            };
            let burn_reserve =
                minimum_reserve(rate, row.pending_inbound_amount).ok_or_else(mismatch)?;
            if rate.denominator != face.max(1)
                || rate.backing > face
                || rate.backing > revision.max_wrapped_supply
                || refund_reserve
                    .checked_add(burn_reserve)
                    .is_none_or(|minimum| minimum > liability)
                || (row.pending_inbound_amount == 0 && refund_face == 0 && liability != 0)
            {
                return Err(mismatch().into());
            }
        }
    }
    if matched
        != risk
            .current()
            .iter()
            .chain(risk.iter_before_block())
            .filter(|(_, row)| row.proof_window.is_some())
            .count()
    {
        return Err(mismatch().into());
    }
    Ok(())
}

/// A restored cursor may bypass rows already swept. Check both images before
/// publishing either so a corrupt cursor cannot turn abandoned history into live state.
fn validate_light_client_recovery(
    clients: &mut Storage<SccpNetworkV1, SccpLightClientV1>,
    sets: &mut crate::smartcontracts::isi::sccp::light_client_set::Storage,
    checkpoints: &mut Storage<(SccpNetworkV1, u64), SccpLcCheckpointV1>,
    strides: &mut Storage<(SccpNetworkV1, u64), u64>,
    profiles: &mut Storage<(SccpNetworkV1, u32), SccpLcProfileActivationV1>,
    budget: &AllocationBudget,
) -> Result<(), SccpRestoreError> {
    use iroha_data_model::sccp::light_client::{
        SCCP_LC_BOOTSTRAP_MAX_BYTES_V1, SccpLcCheckpointOriginV1, SccpLcFreezeReasonV1,
    };
    use iroha_sccp::light_client::{
        profile::{SCCP_LC_PROFILE_NETWORKS_V1, SccpLcProfileCatalogV1, SccpLcProfileRefV1},
        recovery_deadline_ms_admitted,
        state::state_hash,
    };
    fn mismatch() -> SccpRestoreError {
        invalid(
            "sccp_light_client_stride_index",
            "invalid staged light-client recovery",
        )
        .into()
    }
    let clients = clients.history();
    let sets = sets.history();
    let checkpoints = checkpoints.history();
    let strides = strides.history();
    let profiles = profiles.history();
    let catalog = SccpLcProfileCatalogV1::compiled();
    for before in [false, true] {
        macro_rules! lookup {
            ($history:ident, $key:expr) => {
                if before {
                    $history.get_before_block(&$key)
                } else {
                    $history.current().get(&$key)
                }
            };
        }
        macro_rules! any {
            ($history:ident, $matches:expr) => {
                if before {
                    $history.iter_before_block().any($matches)
                } else {
                    $history.current().iter().any($matches)
                }
            };
        }
        for network in SCCP_LC_PROFILE_NETWORKS_V1 {
            let Some(&until) = lookup!(strides, store::recovery_key(network)) else {
                continue;
            };
            let client = lookup!(clients, network).ok_or_else(mismatch)?;
            let current = client.head.latest_set_id;
            let set = lookup!(sets, (network, current)).ok_or_else(mismatch)?;
            let point = client.head.latest_finalized;
            let cursor = lookup!(strides, store::prune_cursor_key(network, true)).copied();
            if !matches!(client.frozen, Some(SccpLcFreezeReasonV1::Parliament(_)))
                || client.params.network != network
                || client.params.validate().is_err()
                || client.state_hash
                    != state_hash(&client.params, &client.head, client.frozen.as_ref())
                || (until > 0 && client.head.last_progress_taira_ms >= until)
                || (until == 0 && cursor.is_some())
                || lookup!(strides, store::prune_cursor_key(network, false)).is_some()
                || set.set_id != current
                || set.superseded_at_source_ms.is_some()
            {
                return Err(mismatch());
            }
            if until != 0 {
                // Neither a pending profile switch nor a subsequent activation
                // may overlap unfinished cleanup. The newest recorded profile
                // in this cut therefore owns the original exclusive deadline.
                let latest = if before {
                    profiles
                        .iter_before_block()
                        .filter(|((chain, _), _)| *chain == network)
                        .max_by_key(|((_, version), _)| *version)
                } else {
                    profiles
                        .current()
                        .range((network, 0)..=(network, u32::MAX))
                        .next_back()
                };
                let mut active = catalog.genesis();
                if let Some(((_, version), activation)) = latest {
                    active = active.with(
                        network,
                        SccpLcProfileRefV1 {
                            version: *version,
                            profile_hash: activation.profile_hash,
                        },
                    );
                }
                let compiled = catalog.resolve(&active).map_err(|_| mismatch())?;
                if until
                    != recovery_deadline_ms_admitted(
                        &compiled,
                        client,
                        set.as_ref(),
                        budget,
                        SCCP_LC_BOOTSTRAP_MAX_BYTES_V1,
                    )?
                {
                    return Err(mismatch());
                }
            }
            // Neither TON nor Solana stores checkpoints.
            if network.is_evm()
                && lookup!(checkpoints, (network, point.source_height)).is_none_or(|pin| {
                    pin.origin != SccpLcCheckpointOriginV1::Parliament
                        || pin.data.source_height != point.source_height
                        || pin.data.block_hash != point.block_hash
                        || pin.data.source_time_ms != point.source_time_ms
                })
            {
                return Err(mismatch());
            }
            if until != 0 && cursor.is_none() {
                continue; // Still clearing the original sets and index.
            }
            let first = cursor.unwrap_or(0);
            if any!(sets, |((chain, id), _)| *chain == network && *id != current)
                || any!(checkpoints, |((chain, height), checkpoint)| {
                    if *chain != network || *height < first {
                        return false;
                    }
                    checkpoint.origin != SccpLcCheckpointOriginV1::Parliament
                        || checkpoint.data.source_height != *height
                        || height
                            .checked_div(client.params.checkpoint_stride)
                            .is_some_and(|bucket| {
                                lookup!(strides, (network, bucket))
                                    .is_none_or(|lowest| *lowest > *height)
                            })
                })
                || any!(strides, |((chain, bucket), lowest)| {
                    *chain == network
                        && (*lowest < first
                            || lowest.checked_div(client.params.checkpoint_stride) != Some(*bucket)
                            || lookup!(checkpoints, (network, *lowest)).is_none_or(|pin| {
                                pin.origin != SccpLcCheckpointOriginV1::Parliament
                            }))
                })
            {
                return Err(mismatch());
            }
        }
    }
    Ok(())
}

/// Rebuild the two settlement counts and refund face from the messages in each cut.
/// A missing count prevents the last debit. A surplus count prevents residual release
/// and retirement. Compare the complete ordered indexes, including absent zero rows.
fn validate_pending_settlements(
    inbound: &mut Storage<[u8; 32], iroha_data_model::sccp::inbound::SccpInboundRecordV1>,
    outbound: &mut Storage<[u8; 32], iroha_data_model::sccp::outbound::SccpOutboundMessageRecordV1>,
    counts: &mut Storage<(SccpNetworkV1, u32), (u64, u64)>,
    refunds: &mut crate::smartcontracts::isi::sccp::reconciliation_store::Refunds,
    budget: &AllocationBudget,
) -> Result<(), SccpRestoreError> {
    use crate::smartcontracts::isi::sccp::reconciliation_store::{Key, Mode, PendingTotals};
    use iroha_data_model::sccp::{
        inbound::SccpInboundRecordV1, outbound::SccpOutboundMessageRecordV1,
    };

    fn count_mismatch() -> SccpRestoreError {
        invalid(
            "sccp_pending_counts",
            "pending counts differ from the original claims and refunds",
        )
        .into()
    }
    fn refund_mismatch() -> SccpRestoreError {
        invalid(
            "sccp_pending_refund_amount",
            "refund amounts differ from the original pending refunds",
        )
        .into()
    }
    fn image<'a>(
        inbound: impl Iterator<Item = (&'a [u8; 32], &'a SccpInboundRecordV1)>,
        outbound: impl Iterator<Item = (&'a [u8; 32], &'a SccpOutboundMessageRecordV1)>,
        counts: impl Iterator<Item = (&'a Key, &'a (u64, u64))>,
        refunds: impl Iterator<Item = (&'a Key, &'a u128)>,
        budget: &AllocationBudget,
    ) -> Result<(), SccpRestoreError> {
        let sums =
            mv::storage::Storage::<Key, PendingTotals, Mode>::try_new_admitted(budget.clone())?;
        sums.try_with_admitted_block(|block| {
            let claims = inbound.filter_map(|(_, r)| {
                r.status
                    .is_pending()
                    .then_some(((r.network, r.revision), None))
            });
            let voids = outbound.filter_map(|(_, r)| {
                r.status
                    .is_refund_pending()
                    .then_some(((r.network, r.revision), Some(r.amount)))
            });
            for (key, refund) in claims.chain(voids) {
                let mut row = block.get(&key).copied().unwrap_or_default();
                if let Some(amount) = refund {
                    row.refunds = row.refunds.checked_add(1).ok_or_else(count_mismatch)?;
                    row.refund_face = row
                        .refund_face
                        .checked_add(amount)
                        .ok_or_else(refund_mismatch)?;
                } else {
                    row.inbound = row.inbound.checked_add(1).ok_or_else(count_mismatch)?;
                }
                block
                    .try_insert_admitted(key, row)
                    .map_err(|(_, error)| SccpRestoreError::Storage(error))?;
            }
            if !block
                .iter()
                .filter(|(_, row)| row.refunds != 0)
                .map(|(key, row)| (*key, row.refund_face))
                .eq(refunds.map(|(key, value)| (*key, *value)))
            {
                return Err(refund_mismatch());
            }
            if !block
                .iter()
                .map(|(key, row)| (*key, (row.inbound, row.refunds)))
                .eq(counts.map(|(key, value)| (*key, *value)))
            {
                return Err(count_mismatch());
            }
            Ok(())
        })
        .map_err(|error| match error {
            mv::storage::AdmittedBlockError::Admission(original) => original.into(),
            mv::storage::AdmittedBlockError::Callback(original) => original,
        })
    }
    let inbound = inbound.history();
    let outbound = outbound.history();
    let counts = counts.history();
    let refunds = refunds.history();
    image(
        inbound.current().iter(),
        outbound.current().iter(),
        counts.current().iter(),
        refunds.current().iter(),
        budget,
    )?;
    image(
        inbound.iter_before_block(),
        outbound.iter_before_block(),
        counts.iter_before_block(),
        refunds.iter_before_block(),
        budget,
    )
}

/// A retired revision cannot receive proofs or hold unsettled obligations.
/// Match the revision key, reviewed floor and cap in each image before trusting
/// its liabilities. Iterate deployments so a missing proof row cannot escape the join.
fn validate_revision_obligations(
    routes: &mut Storage<SccpNetworkV1, SccpRouteV1>,
    counts: &mut Storage<(SccpNetworkV1, u32), (u64, u64)>,
    risk: Option<&mut Storage<u64, iroha_data_model::sccp::risk::SccpRiskV1>>,
) -> Result<(), SccpRestoreError> {
    use iroha_data_model::sccp::{registry::SccpRouteActivationV1, risk::risk_key};
    let routes = routes.history();
    let counts = counts.history();
    let risk = risk.map(|table| table.history());
    let current = routes
        .current()
        .iter()
        .map(|(key, route)| (key, route, false));
    let previous = routes
        .iter_before_block()
        .map(|(key, route)| (key, route, true));
    let mut matched = 0;
    for (&network, route, before) in current.chain(previous) {
        if before
            && routes.current().get(&network).is_none_or(|current| {
                current.escrow != route.escrow || current.route_id != route.route_id
            })
        {
            return Err(invalid("sccp_routes", "missing or replaced route escrow").into());
        }
        let mut live = false;
        for (&id, revision) in &route.revisions {
            let key = (network, id);
            let pending = if before {
                counts.get_before_block(&key)
            } else {
                counts.current().get(&key)
            }
            .is_some();
            matched += usize::from(pending);
            if revision.activation.is_live() && std::mem::replace(&mut live, true) {
                return Err(invalid("sccp_routes", "multiple live revisions").into());
            }
            let initial = revision.initial_committee;
            let floor = revision.forgery_floor;
            // Only RemoveStaged may erase a revision. In particular, dropping
            // the whole row cannot erase a permanent quarantine or a liability.
            if before
                && routes
                    .current()
                    .get(&network)
                    .is_none_or(|r| !r.revisions.contains_key(&id))
                && (revision.activation != SccpRouteActivationV1::Staged
                    || revision.ever_activated
                    || revision.liability != 0
                    || revision.quarantine.is_some()
                    || pending)
            {
                return Err(invalid("sccp_routes", "removed non-disposable revision").into());
            }
            if !initial.is_well_formed()
                || revision.ever_activated != (revision.activation != SccpRouteActivationV1::Staged)
                || (revision.destination_frozen
                    && revision.activation == SccpRouteActivationV1::Bidirectional)
                || !revision.deployment.fits_network(network)
                || revision.destination_word != revision.deployment.destination_word()
                || iroha_sccp::v1::amount::check_lane_amount(
                    revision.max_wrapped_supply,
                    SccpNetworkV1::SoraTaira,
                    network,
                )
                .is_err()
                || floor < initial.generation
                || (!before
                    && routes
                        .get_before_block(&network)
                        .and_then(|prior| prior.revisions.get(&id))
                        .is_some_and(|prior| {
                            prior.initial_committee != initial
                                || prior.deployment != revision.deployment
                                || prior.max_wrapped_supply != revision.max_wrapped_supply
                                || prior.registered_at_height != revision.registered_at_height
                                || (prior.quarantine.is_some()
                                    && prior.quarantine != revision.quarantine)
                                || (prior.ever_activated && !revision.ever_activated)
                                || (prior.activation == SccpRouteActivationV1::InboundOnly
                                    && revision.activation.is_live())
                                || (prior.activation == SccpRouteActivationV1::Retired
                                    && revision.activation != prior.activation)
                                || prior.forgery_floor > floor
                                || (prior.destination_frozen && !revision.destination_frozen)
                        }))
            {
                return Err(
                    invalid("sccp_routes", "changed deployment or regressed review").into(),
                );
            }
            if floor > initial.generation
                && let Some(risk) = &risk
            {
                let encoded = risk_key(network, id);
                let evidence = if before {
                    risk.get_before_block(&encoded)
                } else {
                    risk.current().get(&encoded)
                };
                // Later client changes do not cancel a completed review. MAX can
                // also be a real installed successor of generation MAX - 1.
                if !evidence.is_some_and(|row| {
                    (row.rotation_client_revision != 0
                        && row
                            .proven_rotation
                            .is_some_and(|pin| pin.generation >= floor))
                        || (floor == u64::MAX
                            && revision.destination_frozen
                            && row.frozen_void_client_revision != 0)
                }) {
                    return Err(invalid("sccp_routes", "unbacked deployment review").into());
                }
            }
            if id == 0
                || id != revision.revision
                || revision.liability > revision.max_wrapped_supply
                || (revision.activation == SccpRouteActivationV1::Retired
                    && (pending || revision.liability != 0))
            {
                return Err(invalid(
                    "sccp_routes",
                    "invalid revision or outstanding retired obligation",
                )
                .into());
            }
        }
    }
    if matched
        != counts
            .current()
            .iter()
            .chain(counts.iter_before_block())
            .count()
    {
        return Err(invalid("sccp_pending_counts", "obligation lacks its deployment").into());
    }
    Ok(())
}

/// Authenticate each reconciliation's quarantine and open-window supply bound in both cuts.
/// A closed window's remaining liability is checked against the priced claims and
/// refunds in `validate_risk_windows`, separately from this open-window supply check.
fn validate_reconciliation_routes(
    records: &mut crate::smartcontracts::isi::sccp::reconciliation_store::Records,
    routes: &mut Storage<SccpNetworkV1, iroha_data_model::sccp::registry::SccpRouteV1>,
) -> Result<(), SccpRestoreError> {
    let records = records.history();
    let routes = routes.history();
    let current = records.current().iter().map(|(key, record)| {
        (
            record,
            routes
                .current()
                .get(&key.0)
                .and_then(|route| route.revisions.get(&key.1)),
        )
    });
    let previous = records.iter_before_block().map(|(key, record)| {
        (
            record,
            routes
                .get_before_block(&key.0)
                .and_then(|route| route.revisions.get(&key.1)),
        )
    });
    for (record, revision) in current.chain(previous) {
        if !revision.is_some_and(|revision| {
            revision.quarantine.is_some()
                && (record.rho.is_some()
                    || revision
                        .liability
                        .checked_add(record.forged_supply)
                        .is_some())
        }) {
            return Err(json::Error::InvalidField {
                field: "sccp_reconciliations".into(),
                message: "reconciliation lacks its exact quarantined revision or open supply bound"
                    .into(),
            }
            .into());
        }
    }
    Ok(())
}

/// Preserve both exact MV cuts in original-pool immutable anchor map nodes.
fn admit_anchor_chunks(
    decoded: &Storage<u64, [u8; 32]>,
    budget: &AllocationBudget,
) -> Result<AnchorStorage, SccpRestoreError> {
    let snapshot = decoded.snapshot();
    AnchorStorage::try_restore_admitted(budget.clone(), |current, undo| {
        for (key, value) in snapshot.current().iter() {
            current(*key, *value)?;
        }
        for (key, value) in snapshot.revert_map().iter() {
            undo(*key, *value)?;
        }
        Ok::<(), SccpRestoreError>(())
    })
    .map_err(|error| match error {
        mv::storage::AdmittedBlockError::Admission(original) => original.into(),
        mv::storage::AdmittedBlockError::Callback(original) => original,
    })
}

/// Admit the original scalar current/undo Cell owners before publishing any field.
#[expect(
    clippy::needless_pass_by_value,
    reason = "Restoration consumes and releases the decoded source cell after installing the original admitted owner"
)]
fn admit_scalar<T: mv::CellValue>(
    decoded: Cell<T>,
    budget: &AllocationBudget,
) -> Result<Cell<T, iroha_allocation::AllocationCharge>, SccpRestoreError> {
    mv::cell::CellInitialization::try_reserve(budget)
        .map(|owner| {
            owner.initialize(
                decoded.view().get().clone(),
                decoded.predecessor_view().get().clone(),
            )
        })
        .map_err(|error| scalar_cell_custody::admission_error(error).into())
}

/// Rebuild the destination-work index from the canonical current and exact undo records.
/// This index carries no independent authority and never requires a historical scan per block.
fn destination_pending_index(generations: &CommitteeStorage) -> Storage<u64, ()> {
    let snapshot = generations.snapshot();
    let pending =
        |record: &RetainedSccpGeneration| record.end.is_some() && record.dest_cleared_lc.is_none();
    let current = snapshot
        .current()
        .iter()
        .filter_map(|(id, record)| pending(record).then_some((*id, ())))
        .collect();
    let undo = snapshot
        .revert_map()
        .iter()
        .map(|(id, record)| {
            (
                *id,
                record.as_ref().filter(|record| pending(record)).map(|_| ()),
            )
        })
        .collect();
    Storage::from_snapshot_parts(current, undo)
}

/// Preserve exact predecessor presence while admitting both actual anchor allocations.
fn admit_anchors(
    decoded: &Cell<Vec<SccpAnchorV1>>,
    budget: &AllocationBudget,
    reservation: &mut AllocationReservation,
) -> Result<Cell<RetainedSccpAnchors, iroha_allocation::AllocationCharge>, SccpRestoreError> {
    let current = RetainedSccpAnchors::admit_prepaid(decoded.view().get(), budget, reservation)?;
    let undo = decoded
        .predecessor_view()
        .get()
        .as_ref()
        .map(|value| RetainedSccpAnchors::admit_prepaid(value, budget, reservation))
        .transpose()?;
    mv::cell::CellInitialization::try_reserve(budget)
        .map(|owner| owner.initialize(current, undo))
        .map_err(|error| scalar_cell_custody::admission_error(error).into())
}
use iroha_data_model::{
    bridge::SccpNetworkV1,
    sccp::{
        commitment::{SccpBlockCommitmentV1, SccpHistoryStateV1},
        control::{SccpControlRecordV1, SccpLeafRefV1},
        fast_pause::{SccpFastPauseRoundV1, SccpFastPauseV1, SccpPanelRoleV1, SccpPausePanelV1},
        generation::{SCCP_ANCHOR_CHUNK_SIZE_V1, SccpAnchorV1},
        governance::SccpGovernanceSubjectV1,
        inbound::SccpInboundRecordV1,
        light_client::{SccpLcCheckpointV1, SccpLcProfileActivationV1, SccpLightClientV1},
        outbound::SccpOutboundMessageRecordV1,
        params::SccpParametersV1,
        registry::SccpRouteV1,
    },
};
use norito::json::JsonSerialize as _;

/// Admit all current and exact predecessor pause records from the same aggregate credit.
/// TODO: fund the enclosing decoded map and MV map-node allocations at their owners.
fn admit_pause_map<K: mv::Key, V: mv::Value, R: mv::Value>(
    decoded: &Storage<K, V>,
    budget: &AllocationBudget,
    reservation: &mut AllocationReservation,
    admit: impl Fn(&V, &AllocationBudget, &mut AllocationReservation) -> Result<R, PauseRecordError>,
) -> Result<Storage<K, R>, SccpRestoreError> {
    let snapshot = decoded.snapshot();
    let mut current = BTreeMap::new();
    let mut undo = BTreeMap::new();
    for (key, value) in snapshot.current().iter() {
        current.insert(key.clone(), admit(value, budget, reservation)?);
    }
    for (key, value) in snapshot.revert_map().iter() {
        undo.insert(
            key.clone(),
            value
                .as_ref()
                .map(|value| admit(value, budget, reservation))
                .transpose()?,
        );
    }
    Ok(Storage::from_snapshot_parts(current, undo))
}

/// Preserve absent predecessors separately from a predecessor whose panel is absent.
fn admit_panel(
    decoded: &Cell<Option<SccpPausePanelV1>>,
    budget: &AllocationBudget,
    reservation: &mut AllocationReservation,
) -> Result<Cell<Option<RetainedSccpPausePanel>>, SccpRestoreError> {
    let mut admit = |value: &Option<SccpPausePanelV1>| {
        value
            .as_ref()
            .map(|panel| RetainedSccpPausePanel::admit_prepaid(panel, budget, reservation))
            .transpose()
    };
    let current = admit(decoded.view().get())?;
    let undo = decoded
        .predecessor_view()
        .get()
        .as_ref()
        .map(admit)
        .transpose()?;
    Ok(Cell::from_values_charged(
        current,
        undo,
        mv::cell::CellAllocationCharges::new(
            concread::ebrcell::Untracked,
            concread::ebrcell::Untracked,
        ),
    ))
}

/// Enumerate current and exact undo payloads; deleted undo entries carry no graph.
fn pause_map_demand<K: mv::Key, V: mv::Value>(
    decoded: &Storage<K, V>,
    demand: impl Fn(&V) -> Result<usize, PauseRecordError>,
    add: &mut impl FnMut(usize) -> Result<(), AllocationRefusal>,
) -> Result<(), SccpRestoreError> {
    let snapshot = decoded.snapshot();
    for (_, value) in snapshot.current().iter() {
        add(demand(value)?)?;
    }
    for (_, value) in snapshot.revert_map().iter() {
        if let Some(value) = value {
            add(demand(value)?)?;
        }
    }
    Ok(())
}

/// Compute all actual retained data/control allocations before requesting any credit.
fn snapshot_graph_demand(
    anchors: &Cell<Vec<SccpAnchorV1>>,
    fast_pauses: &Storage<SccpNetworkV1, SccpFastPauseV1>,
    rounds: &Storage<(SccpNetworkV1, SccpPanelRoleV1), SccpFastPauseRoundV1>,
    panel: &Cell<Option<SccpPausePanelV1>>,
) -> Result<usize, SccpRestoreError> {
    let mut bytes = 0usize;
    let mut add = |size: usize| -> Result<(), AllocationRefusal> {
        bytes = bytes
            .checked_add(size)
            .ok_or(AllocationRefusal::DemandOverflow)?;
        Ok(())
    };
    add(RetainedSccpAnchors::admission_demand(anchors.view().get())?)?;
    if let Some(prior) = anchors.predecessor_view().get() {
        add(RetainedSccpAnchors::admission_demand(prior)?)?;
    }
    pause_map_demand(
        fast_pauses,
        RetainedSccpFastPause::admission_demand,
        &mut add,
    )?;
    pause_map_demand(
        rounds,
        RetainedSccpFastPauseRound::admission_demand,
        &mut add,
    )?;
    if let Some(panel) = panel.view().get() {
        add(RetainedSccpPausePanel::admission_demand(panel)?)?;
    }
    if let Some(Some(panel)) = panel.predecessor_view().get() {
        add(RetainedSccpPausePanel::admission_demand(panel)?)?;
    }
    Ok(bytes)
}

/// Name of the State snapshot member that carries this envelope.
pub const SCCP_SNAPSHOT_MEMBER: &str = "sccp";

/// Required SCCP wire fields; every store includes both current and exact undo maps.
/// Unknown fields are rejected, including fields of the retired attestation transport.
#[derive(JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
#[expect(
    clippy::struct_field_names,
    reason = "Snapshot field names preserve the canonical SCCP storage identities"
)]
pub struct SnapshotSccpState {
    pub(super) sccp_parameters: Cell<Option<SccpParametersV1>>,
    pub(super) sccp_reset_nonce: Cell<Option<[u8; 32]>>,
    pub(super) sccp_committee_generations: snapshot_storage::SnapshotStorage,
    pub(super) sccp_committee_current: Cell<u64>,
    pub(super) sccp_forgery_offences: snapshot_storage::SnapshotStorage,
    pub(super) sccp_forgery_max_generation: Cell<Option<u64>>,
    pub(super) sccp_liability_clock: Cell<u64>,
    pub(super) sccp_degraded_run: Cell<u32>,
    pub(super) sccp_anchor_open: Cell<Vec<SccpAnchorV1>>,
    pub(super) sccp_anchor_chunks: snapshot_storage::SnapshotStorage,
    pub(super) sccp_block_leaves: snapshot_storage::SnapshotStorage,
    pub(super) sccp_block_commitments: snapshot_storage::SnapshotStorage,
    pub(super) sccp_history: Cell<SccpHistoryStateV1>,
    pub(super) sccp_history_leaves: snapshot_storage::SnapshotStorage,
    pub(super) sccp_outbound_messages: snapshot_storage::SnapshotStorage,
    pub(super) sccp_outbound_by_nonce: snapshot_storage::SnapshotStorage,
    pub(super) sccp_control_messages: snapshot_storage::SnapshotStorage,
    pub(super) sccp_fast_pauses: snapshot_storage::SnapshotStorage,
    pub(super) sccp_fast_pause_suspended_until_ms: snapshot_storage::SnapshotStorage,
    pub(super) sccp_fast_pause_rounds: snapshot_storage::SnapshotStorage,
    pub(super) sccp_pause_panel: Cell<Option<SccpPausePanelV1>>,
    pub(super) sccp_routes: snapshot_storage::SnapshotStorage,
    pub(super) sccp_destination_words: snapshot_storage::SnapshotStorage,
    pub(super) sccp_governance_revisions: snapshot_storage::SnapshotStorage,
    pub(super) sccp_inbound_messages: snapshot_storage::SnapshotStorage,
    pub(super) sccp_pending_counts: snapshot_storage::SnapshotStorage,
    pub(super) sccp_reconciliations: snapshot_storage::SnapshotStorage,
    pub(super) sccp_reconciliation_proven: snapshot_storage::SnapshotStorage,
    pub(super) sccp_pending_refund_amount: snapshot_storage::SnapshotStorage,
    pub(super) sccp_light_clients: snapshot_storage::SnapshotStorage,
    pub(super) sccp_light_client_sets: snapshot_storage::SnapshotStorage,
    pub(super) sccp_light_client_checkpoints: snapshot_storage::SnapshotStorage,
    pub(super) sccp_light_client_stride_index: snapshot_storage::SnapshotStorage,
    pub(super) sccp_light_client_profiles: snapshot_storage::SnapshotStorage,
}

/// Append the key of one envelope member, preceded by a comma after the first member.
fn member(out: &mut String, first: &mut bool, name: &str) {
    if !*first {
        out.push(',');
    }
    *first = false;
    json::write_json_string(name, out);
    out.push(':');
}

/// Serialize one member as a cell envelope or a storage envelope.
macro_rules! serialize_sccp_member {
    (cell, $world:expr, $out:expr, $serialize:ident, $field:ident) => {
        $world.$field.json_serialize($out)
    };
    (store, $world:expr, $out:expr, $serialize:ident, $field:ident) => {
        snapshot_storage::$serialize(&$world.$field, $out)
    };
}

/// Write the envelope members of `$world` in canonical field order.
macro_rules! serialize_sccp_fields {
    ($world:expr, $out:expr, $serialize:ident $(, $mode:ident)?) => {
        serialize_sccp_fields!(@members $world, $out, $serialize $(, $mode)?;
            cell sccp_parameters,
            cell sccp_reset_nonce,
            store sccp_committee_generations,
            cell sccp_committee_current,
            store sccp_forgery_offences,
            cell sccp_forgery_max_generation,
            cell sccp_liability_clock,
            cell sccp_degraded_run,
            cell sccp_anchor_open,
            store sccp_anchor_chunks,
            store sccp_block_leaves,
            store sccp_block_commitments,
            cell sccp_history,
            store sccp_history_leaves,
            store sccp_outbound_messages,
            store sccp_outbound_by_nonce,
            store sccp_control_messages,
            store sccp_fast_pauses,
            store sccp_fast_pause_suspended_until_ms,
            store sccp_fast_pause_rounds,
            cell sccp_pause_panel,
            store sccp_routes,
            store sccp_destination_words,
            store sccp_governance_revisions,
            store sccp_inbound_messages,
            store sccp_pending_counts,
            store sccp_reconciliations,
            store sccp_reconciliation_proven,
            store sccp_pending_refund_amount,
            store sccp_light_clients,
            store sccp_light_client_sets,
            store sccp_light_client_checkpoints,
            store sccp_light_client_stride_index,
            store sccp_light_client_profiles,
        )
    };
    (@members $world:expr, $out:expr, $serialize:ident, bounded; $($kind:ident $field:ident,)*) => {{
        use json::JsonWriteSink as _;
        $out.push_str(",\"sccp\":{")?;
        let mut first = true;
        $(
            if !first { $out.push(',')?; }
            first = false;
            $out.value(&stringify!($field))?;
            $out.push(':')?;
            serialize_sccp_fields!(@bounded $kind, $world, $out, $serialize, $field)?;
        )*
        let _ = first;
        $out.push('}')
    }};
    (@bounded cell, $world:expr, $out:expr, $serialize:ident, $field:ident) => {
        $out.value(&$world.$field)
    };
    (@bounded store, $world:expr, $out:expr, $serialize:ident, $field:ident) => {
        snapshot_storage::$serialize(&$world.$field, $out)
    };
    (@members $world:expr, $out:expr, $serialize:ident; $($kind:ident $field:ident,)*) => {{
        let mut first = true;
        $out.push('{');
        $(
            member($out, &mut first, stringify!($field));
            serialize_sccp_member!($kind, $world, $out, $serialize, $field);
        )*
        $out.push('}');
    }};
}

/// Append `,"sccp":{..}` for the committed World under the outer State capture fence.
pub fn serialize(world: &World, out: &mut String) {
    out.push(',');
    json::write_json_string(SCCP_SNAPSHOT_MEMBER, out);
    out.push(':');
    serialize_envelope(world, out);
}

/// Append `,"sccp":{..}` for the exact maps and cells that consuming this World overlay would
/// publish.
#[cfg(test)]
pub fn serialize_block(world: &WorldBlock<'_>, out: &mut String) {
    out.push(',');
    json::write_json_string(SCCP_SNAPSHOT_MEMBER, out);
    out.push(':');
    serialize_block_envelope(world, out);
}

/// Write the bare envelope object of the committed World.
pub fn serialize_envelope(world: &World, out: &mut String) {
    serialize_sccp_fields!(world, out, serialize);
}

/// Write the bare envelope object of a World overlay.
#[cfg(test)]
pub fn serialize_block_envelope(world: &WorldBlock<'_>, out: &mut String) {
    serialize_sccp_fields!(world, out, serialize_block);
}

/// Append the SCCP envelope through the bounded checkpoint destination.
pub(crate) fn serialize_block_bounded(
    world: &WorldBlock<'_>,
    out: &mut crate::snapshot::checkpoint_capture::encoding::Writer,
) -> Result<(), json::BoundedJsonError> {
    serialize_sccp_fields!(world, out, serialize_block_bounded, bounded)
}

/// Append the same bounded SCCP envelope from the committed State.
pub(crate) fn serialize_bounded(
    world: &World,
    out: &mut crate::snapshot::checkpoint_capture::encoding::Writer,
) -> Result<(), json::BoundedJsonError> {
    serialize_sccp_fields!(world, out, serialize_bounded, bounded)
}

fn invalid(field: &str, message: impl Into<String>) -> json::Error {
    json::Error::InvalidField {
        field: format!("state.{SCCP_SNAPSHOT_MEMBER}.{field}"),
        message: message.into(),
    }
}

/// Validate one SCCP cell's current and predecessor values with the same rule.
fn validate_cell<T: mv::CellValue>(
    cell: &Cell<T>,
    field: &str,
    rule: impl Fn(&T) -> Result<(), String>,
) -> Result<(), json::Error> {
    rule(cell.view().get()).map_err(|message| invalid(field, message))?;
    if let Some(prior) = cell.predecessor_view().get() {
        rule(prior).map_err(|message| invalid(field, format!("predecessor: {message}")))?;
    }
    Ok(())
}

fn valid_parameters(parameters: Option<&SccpParametersV1>) -> Result<(), String> {
    parameters.map_or(Ok(()), |parameters| {
        parameters.validate().map_err(|error| error.to_string())
    })
}

fn valid_reset_nonce(nonce: Option<&[u8; 32]>) -> Result<(), String> {
    if nonce.is_some_and(|nonce| *nonce == [0; 32]) {
        return Err("the reset nonce must be nonzero".to_owned());
    }
    Ok(())
}

fn valid_history(history: &SccpHistoryStateV1) -> Result<(), String> {
    if history.is_well_formed() {
        Ok(())
    } else {
        Err("history peaks do not match the accumulator size".to_owned())
    }
}

fn valid_anchor_open(anchors: &[SccpAnchorV1]) -> Result<(), String> {
    if anchors.len() < SCCP_ANCHOR_CHUNK_SIZE_V1 {
        Ok(())
    } else {
        Err("a completed anchor chunk must be closed, not retained in the open cell".to_owned())
    }
}

impl SnapshotSccpState {
    /// Decode and validate every current/predecessor envelope before publishing any field.
    pub(super) fn restore(
        self,
        world: &mut World,
        budget: &AllocationBudget,
        network_id: &iroha_data_model::NetworkId,
    ) -> Result<(), StateRestoreError> {
        validate_cell(&self.sccp_parameters, "sccp_parameters", |value| {
            valid_parameters(value.as_ref())
        })?;
        validate_cell(&self.sccp_reset_nonce, "sccp_reset_nonce", |value| {
            valid_reset_nonce(value.as_ref())
        })?;
        validate_cell(&self.sccp_history, "sccp_history", valid_history)?;
        validate_cell(&self.sccp_anchor_open, "sccp_anchor_open", |value| {
            valid_anchor_open(value)
        })?;
        validate_cell(&self.sccp_pause_panel, "sccp_pause_panel", |value| {
            if value.as_ref().is_none_or(SccpPausePanelV1::has_valid_shape) {
                Ok(())
            } else {
                Err("invalid panel structure".to_owned())
            }
        })?;
        let mut committee_generations =
            self.sccp_committee_generations.decode_generations(budget)?;
        let forgery_offences = self.sccp_forgery_offences.decode_forgery_offences(budget)?;
        let max_current = *self.sccp_forgery_max_generation.view().get();
        let max_previous = *self.sccp_forgery_max_generation.predecessor_view().get();
        let snapshot = forgery_offences.snapshot();
        for (key, previous) in snapshot.revert_map().iter() {
            if previous
                .as_ref()
                .is_some_and(|id| snapshot.current().get(key) != Some(id))
            {
                return Err(invalid(
                    "sccp_forgery_offences",
                    "permanent offence was removed or rebound",
                )
                .into());
            }
        }
        let evidence = world.consensus_evidence.snapshot();
        // SCCP bodies are permanent; only the independent penalty metadata may change.
        for (id, old) in evidence.revert_map().iter() {
            if let Some(old) = old
                && matches!(
                    old.evidence,
                    iroha_data_model::block::consensus::RecordedEvidenceV1::SccpForgery(_)
                )
                && evidence
                    .current()
                    .get(id)
                    .is_none_or(|current| **current != **old)
            {
                return Err(invalid(
                    "consensus_evidence",
                    "permanent SCCP evidence body was removed or rebound",
                )
                .into());
            }
        }
        // Reconstruct both exact cuts without a copied graph or an intermediate map.
        let offence_at = |key: &sccp_forgery_custody::OffenceKey, previous: bool| {
            if previous && let Some(old) = snapshot.revert_map().get(key) {
                return old.as_ref();
            }
            snapshot.current().get(key)
        };
        let evidence_at = |id: &Hash, previous: bool| {
            if previous && let Some(old) = evidence.revert_map().get(id) {
                return old.as_ref();
            }
            evidence.current().get(id)
        };
        for previous in [false, true] {
            for key in snapshot
                .current()
                .iter()
                .map(|(key, _)| key)
                .chain(snapshot.revert_map().iter().map(|(key, _)| key))
            {
                let Some(id) = offence_at(key, previous) else {
                    continue;
                };
                let record = evidence_at(&Hash::prehashed(*id), previous).ok_or_else(|| {
                    invalid(
                        "sccp_forgery_offences",
                        "offence lacks its permanent evidence record in current/undo cut",
                    )
                })?;
                let iroha_data_model::block::consensus::RecordedEvidenceV1::SccpForgery(material) =
                    &record.evidence
                else {
                    return Err(invalid(
                        "sccp_forgery_offences",
                        "native evidence cannot back an SCCP offence",
                    )
                    .into());
                };
                let (generation, lane, validator) = &**key;
                if record.sccp_evidence_id() != Some(*id)
                    || material.generation != *generation
                    || !material
                        .offenders
                        .iter()
                        .any(|o| o.lane_id == *lane && o.validator == *validator)
                {
                    return Err(invalid(
                        "sccp_forgery_offences",
                        "offence/evidence original tuple differs",
                    )
                    .into());
                }
            }
            for id in evidence
                .current()
                .iter()
                .map(|(id, _)| id)
                .chain(evidence.revert_map().iter().map(|(id, _)| id))
            {
                let Some(record) = evidence_at(id, previous) else {
                    continue;
                };
                if let iroha_data_model::block::consensus::RecordedEvidenceV1::SccpForgery(
                    material,
                ) = &record.evidence
                {
                    let exact = record
                        .sccp_evidence_id()
                        .ok_or_else(|| invalid("consensus_evidence", "invalid SCCP identity"))?;
                    if *id != Hash::prehashed(exact) {
                        return Err(invalid("consensus_evidence", "SCCP record key differs").into());
                    }
                    for offender in &material.offenders {
                        let key = sccp_forgery_custody::OffenceKey::try_copy(
                            material.generation,
                            offender.lane_id,
                            &offender.validator,
                            budget,
                        )?;
                        if offence_at(&key, previous) != Some(&exact) {
                            return Err(invalid(
                                "sccp_forgery_offences",
                                "SCCP record lacks its exact permanent offence in current/undo cut",
                            )
                            .into());
                        }
                    }
                }
            }
        }
        // Every permanent SCCP record names its generation, including a record without
        // offenders whose signers G6 left unresolved (§4.9 step 7); each offence's record
        // shares its generation, as checked above.
        let recorded_max = |previous: bool| {
            evidence
                .current()
                .iter()
                .map(|(id, _)| id)
                .chain(evidence.revert_map().iter().map(|(id, _)| id))
                .filter_map(|id| match &evidence_at(id, previous)?.evidence {
                    iroha_data_model::block::consensus::RecordedEvidenceV1::SccpForgery(
                        material,
                    ) => Some(material.generation),
                    iroha_data_model::block::consensus::RecordedEvidenceV1::Native(_) => None,
                })
                .max()
        };
        let (current_max, previous_max) = (recorded_max(false), recorded_max(true));
        drop(evidence);
        if max_current != current_max || max_previous.unwrap_or(max_current) != previous_max {
            return Err(invalid(
                "sccp_forgery_max_generation",
                "maximum does not match permanent current/undo SCCP evidence",
            )
            .into());
        }
        // Fund replacement scalar controls under the same original offence pool before publication.
        let forgery_max_generation = sccp_forgery_custody::initialize_max(
            max_current,
            max_previous.map_or(
                sccp_forgery_custody::MaxGenerationPredecessor::Unchanged,
                sccp_forgery_custody::MaxGenerationPredecessor::Value,
            ),
            budget,
        )?;
        drop(snapshot);
        let anchor_chunks = self
            .sccp_anchor_chunks
            .decode::<u64, [u8; 32]>("sccp_anchor_chunks", store::anchor_chunks::valid_entry)?;
        let block_leaves = self.sccp_block_leaves.decode::<(u64, u32), SccpLeafRefV1>(
            "sccp_block_leaves",
            store::block_leaves::valid_entry,
        )?;
        let block_commitments = self
            .sccp_block_commitments
            .decode::<u64, SccpBlockCommitmentV1>(
                "sccp_block_commitments",
                store::block_commitments::valid_entry,
            )?;
        let history_leaves = self
            .sccp_history_leaves
            .decode::<u64, (u64, [u8; 32])>("sccp_history_leaves", |_, _| true)?;
        let mut outbound_messages = self
            .sccp_outbound_messages
            .decode::<[u8; 32], SccpOutboundMessageRecordV1>("sccp_outbound_messages", |_, _| {
                true
            })?;
        let outbound_by_nonce = self
            .sccp_outbound_by_nonce
            .decode::<(SccpNetworkV1, u32, u64), [u8; 32]>("sccp_outbound_by_nonce", |_, _| true)?;
        let mut control_messages = self
            .sccp_control_messages
            .decode::<(SccpNetworkV1, u32, u64), SccpControlRecordV1>(
                "sccp_control_messages",
                store::control_messages::valid_entry,
            )?;
        let fast_pauses = self
            .sccp_fast_pauses
            .decode::<SccpNetworkV1, SccpFastPauseV1>("sccp_fast_pauses", |key, value| {
                key.is_external() && value.has_valid_shape()
            })?;
        let suspended = self
            .sccp_fast_pause_suspended_until_ms
            .decode::<SccpNetworkV1, u64>(
                "sccp_fast_pause_suspended_until_ms",
                store::fast_pause_suspended_until_ms::valid_entry,
            )?;
        let rounds = self
            .sccp_fast_pause_rounds
            .decode::<(SccpNetworkV1, SccpPanelRoleV1), SccpFastPauseRoundV1>(
                "sccp_fast_pause_rounds",
                |key, value| key.0.is_external() && value.has_valid_shape(),
            )?;
        let mut routes = self
            .sccp_routes
            .decode::<SccpNetworkV1, SccpRouteV1>("sccp_routes", store::routes::valid_entry)?;
        let mut destination_words = self
            .sccp_destination_words
            .decode::<[u8; 32], (SccpNetworkV1, u32)>("sccp_destination_words", |_, _| true)?;
        let mut governance_revisions = self
            .sccp_governance_revisions
            .decode::<SccpGovernanceSubjectV1, u64>(
                "sccp_governance_revisions",
                store::governance_revisions::valid_entry,
            )?;
        let mut inbound_messages = self
            .sccp_inbound_messages
            .decode::<[u8; 32], SccpInboundRecordV1>("sccp_inbound_messages", |_, _| true)?;
        let mut pending_counts = self
            .sccp_pending_counts
            .decode::<(SccpNetworkV1, u32), (u64, u64)>(
                "sccp_pending_counts",
                store::pending_counts::valid_entry,
            )?;
        use crate::smartcontracts::isi::sccp::reconciliation_store as reconciliation;
        let mut reconciliations = self.sccp_reconciliations.decode_reconciliation_fixed::<
            reconciliation::Key, iroha_data_model::sccp::reconciliation::SccpReconciliationStateV1,
        >("sccp_reconciliations", budget, reconciliation::valid_record)?;
        let mut reconciliation_proven = self
            .sccp_reconciliation_proven
            .decode_reconciliation_fixed::<reconciliation::ProofKey, u128>(
                "sccp_reconciliation_proven",
                budget,
                |key, amount| reconciliation::valid_key(&(key.0, key.1)) && *amount > 0,
            )?;
        let mut pending_refund_amount = self
            .sccp_pending_refund_amount
            .decode_reconciliation_fixed::<reconciliation::Key, u128>(
                "sccp_pending_refund_amount",
                budget,
                |key, amount| reconciliation::valid_key(key) && *amount > 0,
            )?;
        let reconciliation_due = reconciliation::rebuild_due(&reconciliations, budget)?;
        if !reconciliation::validate_proof_sums(&mut reconciliations, &mut reconciliation_proven) {
            return Err(json::Error::InvalidField {
                field: "sccp_reconciliation_proven".into(),
                message: "proof amounts differ from exact current or predecessor forged supply"
                    .into(),
            }
            .into());
        }
        transfers::check_burn_changes(&mut inbound_messages)?;
        let risk_selected = crate::smartcontracts::isi::sccp::risk::selection_status(
            world.runtime_selection.view().get(),
        )
        .ok_or_else(|| invalid("sccp_risk", "incomplete monetary selection"))?;
        if risk_selected {
            let world: &mut WorldData = world;
            validate_risk_windows(
                &mut reconciliations,
                &mut world.sccp_risk,
                &mut routes,
                &mut pending_refund_amount,
            )?;
            validate_risk_deployments(
                &mut world.sccp_risk,
                &mut routes,
                &mut governance_revisions,
                &mut reconciliations,
                &self.sccp_liability_clock,
                &mut committee_generations,
                &self.sccp_committee_current,
            )?;
            validate_release_history(
                &mut inbound_messages,
                &mut outbound_messages,
                &mut world.sccp_risk,
                &mut reconciliations,
                &mut routes,
                &mut world.sccp_release_at,
                *self.sccp_liability_clock.view().get(),
                budget,
            )?;
            validate_pending_inbound(
                &mut inbound_messages,
                &mut outbound_messages,
                &mut world.sccp_risk,
                &mut world.sccp_release_at,
                budget,
            )?;
            pricing::validate_pricing(
                &mut reconciliations,
                &mut world.sccp_risk,
                &mut routes,
                &mut pending_refund_amount,
                &mut inbound_messages,
                &mut outbound_messages,
                budget,
            )?;
        }
        validate_pending_settlements(
            &mut inbound_messages,
            &mut outbound_messages,
            &mut pending_counts,
            &mut pending_refund_amount,
            budget,
        )?;
        validate_reconciliation_routes(&mut reconciliations, &mut routes)?;
        validate_revision_obligations(
            &mut routes,
            &mut pending_counts,
            risk_selected.then_some(&mut world.sccp_risk),
        )?;
        destinations::validate(
            &mut routes,
            &mut destination_words,
            &mut control_messages,
            network_id,
            budget,
        )?;
        let mut light_clients = self
            .sccp_light_clients
            .decode::<SccpNetworkV1, SccpLightClientV1>("sccp_light_clients", |_, _| true)?;
        let mut light_client_sets = self
            .sccp_light_client_sets
            .decode_light_client_sets(budget)?;
        let mut light_client_checkpoints =
            self.sccp_light_client_checkpoints
                .decode::<(SccpNetworkV1, u64), SccpLcCheckpointV1>(
                    "sccp_light_client_checkpoints",
                    |_, _| true,
                )?;
        let mut light_client_stride_index =
            self.sccp_light_client_stride_index
                .decode::<(SccpNetworkV1, u64), u64>(
                    "sccp_light_client_stride_index",
                    store::light_client_stride_index::valid_entry,
                )?;
        let mut light_client_profiles = self
            .sccp_light_client_profiles
            .decode::<(SccpNetworkV1, u32), SccpLcProfileActivationV1>(
                "sccp_light_client_profiles",
                store::light_client_profiles::valid_entry,
            )?;
        validate_light_client_recovery(
            &mut light_clients,
            &mut light_client_sets,
            &mut light_client_checkpoints,
            &mut light_client_stride_index,
            &mut light_client_profiles,
            budget,
        )?;
        if risk_selected {
            proof_sources::validate(
                &mut reconciliations,
                &mut world.sccp_risk,
                &mut light_clients,
                &mut light_client_checkpoints,
                &self.sccp_parameters,
            )?;
            proof_sources::validate_heights(
                &mut world.sccp_risk,
                &mut light_clients,
                &mut light_client_stride_index,
                &mut governance_revisions,
            )?;
        }
        // Every structural check and graph admission precedes the first World publication.
        let bytes = snapshot_graph_demand(
            &self.sccp_anchor_open,
            &fast_pauses,
            &rounds,
            &self.sccp_pause_panel,
        )?;
        let mut reservation = budget
            .try_reserve_bytes(bytes)
            .map_err(SccpRestoreError::from)?;
        let anchor_open = admit_anchors(&self.sccp_anchor_open, budget, &mut reservation)?;
        let fast_pauses = admit_pause_map(
            &fast_pauses,
            budget,
            &mut reservation,
            RetainedSccpFastPause::admit_prepaid,
        )?;
        let rounds = admit_pause_map(
            &rounds,
            budget,
            &mut reservation,
            RetainedSccpFastPauseRound::admit_prepaid,
        )?;
        let panel = admit_panel(&self.sccp_pause_panel, budget, &mut reservation)?;
        debug_assert_eq!(reservation.remaining_bytes(), 0);
        let destination_pending_generations = destination_pending_index(&committee_generations);
        let anchor_chunks = admit_anchor_chunks(&anchor_chunks, budget)?;
        let committee_current = admit_scalar(self.sccp_committee_current, budget)?;
        let liability_clock = admit_scalar(self.sccp_liability_clock, budget)?;
        let degraded_run = admit_scalar(self.sccp_degraded_run, budget)?;
        world.sccp_destination_pending_generations = destination_pending_generations;
        world.sccp_parameters = self.sccp_parameters;
        world.sccp_reset_nonce = self.sccp_reset_nonce;
        world.sccp_committee_generations = committee_generations;
        world.sccp_committee_current = committee_current;
        world.sccp_liability_clock = liability_clock;
        world.sccp_degraded_run = degraded_run;
        world.sccp_anchor_open = anchor_open;
        world.sccp_forgery_offences = forgery_offences;
        world.sccp_forgery_max_generation = forgery_max_generation;
        world.sccp_anchor_chunks = anchor_chunks;
        world.sccp_block_leaves = block_leaves;
        world.sccp_block_commitments = block_commitments;
        world.sccp_history = self.sccp_history;
        world.sccp_history_leaves = history_leaves;
        world.sccp_outbound_messages = outbound_messages;
        world.sccp_outbound_by_nonce = outbound_by_nonce;
        world.sccp_control_messages = control_messages;
        world.sccp_fast_pauses = fast_pauses;
        world.sccp_fast_pause_suspended_until_ms = suspended;
        world.sccp_fast_pause_rounds = rounds;
        world.sccp_pause_panel = panel;
        world.sccp_routes = routes;
        world.sccp_destination_words = destination_words;
        world.sccp_governance_revisions = governance_revisions;
        world.sccp_inbound_messages = inbound_messages;
        world.sccp_pending_counts = pending_counts;
        world.sccp_reconciliations = reconciliations;
        world.sccp_reconciliation_proven = reconciliation_proven;
        world.sccp_pending_refund_amount = pending_refund_amount;
        world.sccp_reconciliation_due = reconciliation_due;
        world.sccp_light_clients = light_clients;
        world.sccp_light_client_sets = light_client_sets;
        world.sccp_light_client_checkpoints = light_client_checkpoints;
        world.sccp_light_client_stride_index = light_client_stride_index;
        world.sccp_light_client_profiles = light_client_profiles;
        Ok(())
    }
}

#[cfg(test)]
#[path = "sccp_snapshot_state_tests.rs"]
pub mod tests;
