//! Cross-check permanent transfer records against the enclosing State network and
//! both versions of the nonce, deployment and block-leaf indexes (§4.4 and §4.16).

use super::*;
use iroha_data_model::{
    NetworkId,
    account::AccountAddress,
    sccp::{
        escrow::sccp_xor_route_escrow_account_id_v1,
        inbound::{SccpInboundStatusV1 as Inbound, SccpPendingReasonV1 as Reason},
        outbound::SccpOutboundStatusV1 as Outbound,
        params::{SCCP_MAX_FORGERY_EVIDENCE_GRACE_MS_V1, SCCP_MIN_FORGERY_EVIDENCE_GRACE_MS_V1},
        registry::{SccpRouteActivationV1 as Activation, route_id_for},
    },
};
use iroha_sccp::v1::{hashes, payload::SccpTransferPayloadRefV1};

/// Decode by borrowing the stored bytes. Re-encoding an untrusted account graph
/// is unnecessary, and the original bytes are what the signer committed to.
fn payload<'a>(
    network_id: &NetworkId,
    id: &[u8; 32],
    bytes: &'a [u8],
) -> Option<SccpTransferPayloadRefV1<'a>> {
    let value = SccpTransferPayloadRefV1::decode(bytes).ok()?;
    let lane = value.lane_bytes(network_id.as_bytes()).ok()?;
    (hashes::message_id(&lane, &hashes::payload_hash(bytes)) == *id).then_some(value)
}

fn valid_status(record: &SccpOutboundMessageRecordV1) -> bool {
    match record.status {
        Outbound::Recorded => true,
        Outbound::Voided(v) => {
            v.proven_at_height >= record.height
                && matches!(
                    v.refund_pending,
                    Some(
                        Reason::RefundDeferred
                            | Reason::Disabled
                            | Reason::Held
                            | Reason::RevisionNotSettleable
                            | Reason::LiabilityShortfall
                            | Reason::CreditRefused
                    )
                )
        }
        Outbound::Refunded(v) | Outbound::Stranded(v) => v.height >= record.height,
    }
}

/// A retry can update a hold reason, never the original void or its beneficiary.
/// A void processed inline can go directly from Recorded to a terminal state.
fn valid_transition(old: &SccpOutboundMessageRecordV1, new: &SccpOutboundMessageRecordV1) -> bool {
    if old.network != new.network
        || old.revision != new.revision
        || old.nonce != new.nonce
        || old.height != new.height
        || old.commitment_index != new.commitment_index
        || old.deadline_ms != new.deadline_ms
        || old.sender != new.sender
        || old.amount != new.amount
        || old.payload != new.payload
        || old.leaf != new.leaf
        || !valid_status(old)
    {
        return false;
    }
    match old.status {
        Outbound::Recorded => true,
        Outbound::Voided(prior) => match new.status {
            Outbound::Recorded => false,
            Outbound::Voided(now) => {
                now.kind == prior.kind && now.proven_at_height == prior.proven_at_height
            }
            Outbound::Refunded(now) | Outbound::Stranded(now) => {
                now.height >= prior.proven_at_height
            }
        },
        Outbound::Refunded(_) | Outbound::Stranded(_) => new.status == old.status,
    }
}

type Routes<'a> = mv::storage::History<'a, SccpNetworkV1, SccpRouteV1>;
type Outbox<'a> = mv::storage::History<'a, [u8; 32], SccpOutboundMessageRecordV1>;

fn mismatch() -> SccpRestoreError {
    invalid(
        "sccp_outbound_messages",
        "outbound transfer, nonce, commitment or refund history differs",
    )
    .into()
}

fn bad_burn() -> SccpRestoreError {
    invalid(
        "sccp_inbound_messages",
        "burn identity, deployment or bounce differs",
    )
    .into()
}

/// Dense nonces follow from the per-message bijection below and the sum of
/// the next nonces. Never traverse a nonce range supplied by the snapshot.
fn check_counts<'a>(
    routes: impl Iterator<Item = (&'a SccpNetworkV1, &'a SccpRouteV1)>,
    messages: usize,
    nonces: usize,
    leaves: impl Iterator<Item = (&'a (u64, u32), &'a SccpLeafRefV1)>,
) -> Result<(), SccpRestoreError> {
    let total = routes
        .flat_map(|(_, r)| r.revisions.values())
        .try_fold(0_usize, |n, r| {
            n.checked_add(usize::try_from(r.next_outbound_nonce).ok()?)
        });
    if total != Some(messages)
        || nonces != messages
        || leaves
            .filter(|(_, l)| matches!(l, SccpLeafRefV1::Transfer(_)))
            .count()
            != messages
    {
        return Err(mismatch());
    }
    Ok(())
}

/// Prior membership is checked independently of the current indexes. Since
/// transfers are permanent, every prior payload must still exist unchanged.
fn check_outbox(
    network_id: &NetworkId,
    routes: &Routes<'_>,
    outbound: &Outbox<'_>,
    nonces: &mv::storage::History<'_, (SccpNetworkV1, u32, u64), [u8; 32]>,
    leaves: &mv::storage::History<'_, (u64, u32), SccpLeafRefV1>,
    priced: impl Fn(SccpNetworkV1, u32) -> bool,
) -> Result<usize, SccpRestoreError> {
    for (id, old) in outbound.revert_map().iter() {
        let Some(now) = outbound.current().get(id) else {
            if old.is_some() {
                return Err(mismatch());
            }
            continue;
        };
        let prior = routes
            .get_before_block(&now.network)
            .and_then(|r| r.revisions.get(&now.revision));
        let closed = priced(now.network, now.revision)
            || prior.is_some_and(|r| r.activation == Activation::Retired);
        match old {
            Some(old)
                if !valid_transition(old, now)
                    || (closed && old.status.is_recorded() && !now.status.is_recorded()) =>
            {
                return Err(mismatch());
            }
            None if closed || prior.is_some_and(|r| r.quarantine.is_some()) => {
                return Err(mismatch());
            }
            _ => {}
        }
    }
    let mut bounces = 0;
    let mut previous = 0;
    for (id, record) in outbound.current().iter() {
        let key = (record.network, record.revision, record.nonce);
        let position = (record.height, record.commitment_index);
        let leaf = SccpLeafRefV1::transfer(*id);
        let route = routes.current().get(&record.network).ok_or_else(mismatch)?;
        let revision = route.revisions.get(&record.revision).ok_or_else(mismatch)?;
        let p = payload(network_id, id, &record.payload).ok_or_else(mismatch)?;
        if record.height == 0
            || !valid_status(record)
            || !p.is_outbound()
            || p.target() != Some(record.network)
            || p.route_revision != record.revision
            || p.nonce != record.nonce
            || p.deadline_ms != record.deadline_ms
            || p.amount != record.amount
            || !AccountAddress::matches_account_id_bytes(&record.sender, p.sender.bytes)
            || record.leaf != hashes::transfer_leaf(id, &revision.destination_word)
            || !revision.ever_activated
            || record.nonce >= revision.next_outbound_nonce
            || nonces.current().get(&key) != Some(id)
            || leaves.current().get(&position) != Some(&leaf)
        {
            return Err(mismatch());
        }
        if record.sender == route.escrow {
            if matches!(record.status, Outbound::Refunded(_)) {
                return Err(mismatch());
            }
            bounces += 1;
        }
        if outbound.revert_map().get(id).is_some_and(Option::is_none) {
            continue;
        }
        previous += 1;
        let old = routes
            .get_before_block(&record.network)
            .and_then(|r| r.revisions.get(&record.revision))
            .ok_or_else(mismatch)?;
        if !old.ever_activated
            || record.nonce >= old.next_outbound_nonce
            || nonces.get_before_block(&key) != Some(id)
            || leaves.get_before_block(&position) != Some(&leaf)
        {
            return Err(mismatch());
        }
    }
    check_counts(
        routes.current().iter(),
        outbound.current().len(),
        nonces.current().len(),
        leaves.current().iter(),
    )?;
    check_counts(
        routes.iter_before_block(),
        previous,
        nonces.iter_before_block().count(),
        leaves.iter_before_block(),
    )?;
    Ok(bounces)
}

/// A proof may accumulate a larger self-claim fee while held. The authenticated
/// event and every completed discharge remain immutable across the undo boundary.
pub(super) fn check_burn_changes(
    inbound: &mut Storage<[u8; 32], SccpInboundRecordV1>,
) -> Result<(), SccpRestoreError> {
    let inbound = inbound.history();
    for (id, old) in inbound.revert_map().iter() {
        let Some(old) = old else { continue };
        let now = inbound.current().get(id).ok_or_else(bad_burn)?;
        if old.network != now.network
            || old.revision != now.revision
            || old.payload != now.payload
            || old.source_locator != now.source_locator
            || old.proven_at_height != now.proven_at_height
            || old.fee_due > now.fee_due
            || (!old.status.is_pending()
                && (old.status != now.status || old.fee_due != now.fee_due))
        {
            return Err(bad_burn());
        }
    }
    Ok(())
}

fn check_burns(
    network_id: &NetworkId,
    routes: &Routes<'_>,
    outbound: &Outbox<'_>,
    inbound: &mv::storage::History<'_, [u8; 32], SccpInboundRecordV1>,
    rate: impl Fn(
        SccpNetworkV1,
        u32,
    ) -> Option<iroha_data_model::sccp::reconciliation::SccpReconciliationRatioV1>,
    bounces: usize,
    budget: &AllocationBudget,
) -> Result<(), SccpRestoreError> {
    // Escrow transfers give an exact upper bound for the scratch set. A second
    // burn referring to one transfer cannot consume another transfer's slot.
    let mut targets = index_buffer::<[u8; 32]>(bounces, budget)?;
    for (id, burn) in inbound.current().iter() {
        let p = payload(network_id, id, &burn.payload).ok_or_else(bad_burn)?;
        let key = (burn.network, burn.revision);
        let route = routes.current().get(&key.0).ok_or_else(bad_burn)?;
        let revision = route.revisions.get(&key.1).ok_or_else(bad_burn)?;
        let old = routes
            .get_before_block(&key.0)
            .and_then(|r| r.revisions.get(&key.1));
        let fresh = inbound.revert_map().get(id).is_some_and(Option::is_none);
        if p.is_outbound()
            || p.source() != Some(key.0)
            || p.route_revision != key.1
            || burn.fee_due >= p.amount
            || burn.proven_at_height == 0
            || !revision.ever_activated
            || (!fresh && old.is_none_or(|r| !r.ever_activated))
            || (fresh
                && (rate(key.0, key.1).is_some()
                    || old.is_some_and(|r| r.activation == Activation::Retired)))
        {
            return Err(bad_burn());
        }
        // Before pricing every paid claim received face. After pricing every
        // discharge uses the fixed rate. A historical row can belong to either.
        let valid_payout = |amount| {
            amount == p.amount
                || rate(key.0, key.1).is_some_and(|r| {
                    iroha_sccp::v1::reconciliation::payout(
                        r.backing,
                        r.denominator,
                        p.amount,
                        r.backing,
                    ) == Some(amount)
                })
        };
        match &burn.status {
            Inbound::Pending(v) if v.reason == Reason::RefundDeferred => return Err(bad_burn()),
            Inbound::Pending(_) => {}
            Inbound::Released(v) | Inbound::Stranded(v) => {
                if v.height < burn.proven_at_height
                    || !valid_payout(v.payout)
                    || (v.payout == 0 && !matches!(burn.status, Inbound::Released(_)))
                {
                    return Err(bad_burn());
                }
            }
            Inbound::Bounced(v) => {
                targets
                    .try_push(v.bounce_message_id)
                    .map_err(|_| bad_burn())?;
                let target = outbound
                    .current()
                    .get(&v.bounce_message_id)
                    .ok_or_else(bad_burn)?;
                let emitted =
                    SccpTransferPayloadRefV1::decode(&target.payload).map_err(|_| bad_burn())?;
                let new_bounce = inbound
                    .revert_map()
                    .get(id)
                    .is_some_and(|old| old.as_ref().is_none_or(|b| b.status.is_pending()));
                if (target.network, &target.sender) != (burn.network, &route.escrow)
                    || target.amount != v.payout
                    || !valid_payout(v.payout)
                    || emitted.recipient.bytes != p.sender.bytes
                    || target.height < burn.proven_at_height
                    || new_bounce
                        != outbound
                            .revert_map()
                            .get(&v.bounce_message_id)
                            .is_some_and(Option::is_none)
                {
                    return Err(bad_burn());
                }
            }
        }
    }
    let ids = targets.as_mut_slice();
    ids.sort_unstable();
    if ids.len() != bounces || ids.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(bad_burn());
    }
    Ok(())
}

/// Validate before the State reader publishes either image. Only the enclosing
/// State knows the network id used for the message lanes and route escrows.
pub(in crate::state) fn validate(
    world: &mut WorldData,
    network_id: &NetworkId,
) -> Result<(), SccpRestoreError> {
    let routes = world.sccp_routes.history();
    for (&network, route) in routes.current().iter() {
        if route_id_for(network) != Some(route.route_id.as_str())
            || sccp_xor_route_escrow_account_id_v1(network_id, network).as_ref()
                != Some(&route.escrow)
        {
            return Err(invalid("sccp_routes", "route id or network escrow differs").into());
        }
    }
    let records = world.sccp_reconciliations.history();
    let rate = |network, revision| {
        records
            .current()
            .get(&(network, revision))
            .and_then(|r| r.rho)
    };
    let outbound = world.sccp_outbound_messages.history();
    let bounces = check_outbox(
        network_id,
        &routes,
        &outbound,
        &world.sccp_outbound_by_nonce.history(),
        &world.sccp_block_leaves.history(),
        |network, revision| rate(network, revision).is_some(),
    )?;
    check_burns(
        network_id,
        &routes,
        &outbound,
        &world.sccp_inbound_messages.history(),
        rate,
        bounces,
        world.sccp_committee_generations.allocation_budget(),
    )?;
    // Parameter governance may run after enrollment in the same block.
    let lc = *world.sccp_liability_clock.view().get();
    let unlocks = world.sccp_release_at.history();
    for (key, prior) in unlocks.revert_map().iter() {
        if prior.is_none()
            && let Some(unlock) = unlocks.current().get(key)
            && unlock.checked_sub(lc).is_none_or(|delta| {
                !(SCCP_MIN_FORGERY_EVIDENCE_GRACE_MS_V1..=SCCP_MAX_FORGERY_EVIDENCE_GRACE_MS_V1)
                    .contains(&delta)
            })
        {
            return Err(invalid(
                "sccp_release_at",
                "new enrollment outside the proof grace bounds",
            )
            .into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
