//! Cross-check permanent transfer records against the enclosing State network and
//! both versions of the nonce, deployment and block-leaf indexes (§4.4 and §4.16).

use super::*;
use iroha_data_model::{
    NetworkId,
    account::AccountAddress,
    sccp::{
        escrow::sccp_xor_route_escrow_account_id_v1,
        inbound::{SccpInboundStatusV1 as Inbound, SccpPendingReasonV1 as Reason},
        outbound::{SccpOutboundStatusV1 as Outbound, SccpVoidKindV1},
        params::{SCCP_MAX_FORGERY_EVIDENCE_GRACE_MS_V1, SCCP_MIN_FORGERY_EVIDENCE_GRACE_MS_V1},
        registry::{SccpRouteActivationV1 as Activation, SccpRouteRevisionV1, route_id_for},
    },
};
use iroha_sccp::v1::{hashes, payload::SccpTransferPayloadRefV1};

pub(in crate::state) mod taira;

#[derive(Clone, Copy)]
struct ChainTip<'a> {
    network_id: &'a NetworkId,
    height: u64,
}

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

fn valid_status(
    record: &SccpOutboundMessageRecordV1,
    revision: &SccpRouteRevisionV1,
    tip: u64,
    prior: bool,
) -> bool {
    match record.status {
        Outbound::Recorded => true,
        Outbound::Voided(v) => {
            v.proven_at_height >= record.height
                && history::event_height(v.proven_at_height, tip, prior)
                && (v.kind != SccpVoidKindV1::Frozen || revision.destination_frozen)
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
        Outbound::Refunded(v) | Outbound::Stranded(v) => {
            v.height >= record.height && history::event_height(v.height, tip, prior)
        }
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
    tip: ChainTip<'_>,
    historical: Option<taira::Owner>,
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
        let prior_route = routes.get_before_block(&now.network);
        let prior = prior_route.and_then(|r| r.revisions.get(&now.revision));
        let closed = priced(now.network, now.revision)
            || prior.is_some_and(|r| r.activation == Activation::Retired);
        match old {
            Some(old)
                if !valid_transition(old, now)
                    || (closed && old.status.is_recorded() && !now.status.is_recorded()) =>
            {
                return Err(mismatch());
            }
            // A drained revision can still bounce its own burns. The burn
            // join below proves the escrow transfer belongs to that revision.
            None if closed
                || prior.is_some_and(|r| r.quarantine.is_some())
                || (prior.is_some_and(|r| r.activation == Activation::InboundOnly)
                    && prior_route.is_some_and(|r| now.sender != r.escrow)) =>
            {
                return Err(mismatch());
            }
            _ => {}
        }
    }
    let mut bounces = 0;
    let mut previous = 0;
    // Walk in deployment and nonce order. Checking the reverse mapping
    // and cardinality still proves a bijection. This also ties the order
    // of each deployment's nonces to its serial execution positions.
    let mut last = None;
    for (&key, id) in nonces.current().iter() {
        let record = outbound.current().get(id).ok_or_else(mismatch)?;
        let position = (record.height, record.commitment_index);
        let leaf = SccpLeafRefV1::transfer(*id);
        let route = routes.current().get(&record.network).ok_or_else(mismatch)?;
        let revision = route.revisions.get(&record.revision).ok_or_else(mismatch)?;
        let p = payload(tip.network_id, id, &record.payload).ok_or_else(mismatch)?;
        let undo = outbound.revert_map().get(id);
        let existed = !matches!(undo, Some(None));
        // A retry can change the hold reason without proving a new void.
        let prior_status = undo.is_none_or(|old| {
            old.as_ref().is_some_and(|old| {
                old.status == record.status
                    || (old.status.is_refund_pending() && record.status.is_refund_pending())
            })
        });
        if !history::event_height(record.height, tip.height, existed)
            || record.height < revision.registered_at_height
            || !valid_status(record, revision, tip.height, prior_status)
            || !p.is_outbound()
            || p.target() != Some(record.network)
            || p.route_revision != record.revision
            || p.nonce != record.nonce
            || p.deadline_ms != record.deadline_ms
            || p.amount != record.amount
            || !match historical {
                // The archived position is immutable in both images. No
                // other transfer may use an archived account encoding.
                Some(owner) if record.height <= taira::ANCHOR => owner.matches(id),
                _ => AccountAddress::matches_account_id_bytes(&record.sender, p.sender.bytes),
            }
            || record.leaf != hashes::transfer_leaf(id, &revision.destination_word)
            || !revision.ever_activated
            || record.nonce >= revision.next_outbound_nonce
            || key != (record.network, record.revision, record.nonce)
            || last.is_some_and(|(deployment, earlier)| {
                deployment == (key.0, key.1) && earlier >= position
            })
            || leaves.current().get(&position) != Some(&leaf)
        {
            return Err(mismatch());
        }
        last = Some(((key.0, key.1), position));
        if record.sender == route.escrow {
            if matches!(record.status, Outbound::Refunded(_)) {
                return Err(mismatch());
            }
            bounces += 1;
        }
        if !existed {
            continue;
        }
        previous += 1;
        let old = routes
            .get_before_block(&record.network)
            .and_then(|r| r.revisions.get(&record.revision))
            .ok_or_else(mismatch)?;
        // Even an untouched Frozen void needs a frozen deployment in the
        // parent. A later freeze cannot supply that evidence retroactively.
        let previous_record = undo.and_then(Option::as_ref).unwrap_or(record);
        if !valid_status(previous_record, old, tip.height, true)
            || !old.ever_activated
            || record.height < old.registered_at_height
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
            || matches!(&old.status, Inbound::Pending(v) if v.reason == Reason::RefundDeferred)
            || (!old.status.is_pending()
                && (old.status != now.status || old.fee_due != now.fee_due))
        {
            return Err(bad_burn());
        }
    }
    Ok(())
}

fn check_burns(
    tip: ChainTip<'_>,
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
        let p = payload(tip.network_id, id, &burn.payload).ok_or_else(bad_burn)?;
        let key = (burn.network, burn.revision);
        let route = routes.current().get(&key.0).ok_or_else(bad_burn)?;
        let revision = route.revisions.get(&key.1).ok_or_else(bad_burn)?;
        let prior_route = routes.get_before_block(&key.0);
        let old = prior_route.and_then(|r| r.revisions.get(&key.1));
        let undo = inbound.revert_map().get(id);
        let fresh = matches!(undo, Some(None));
        let settled_now =
            undo.is_some_and(|old| old.as_ref().is_none_or(|b| b.status.is_pending()));
        if p.is_outbound()
            || p.source() != Some(key.0)
            || p.route_revision != key.1
            || burn.fee_due >= p.amount
            || !history::event_height(burn.proven_at_height, tip.height, !fresh)
            || burn.proven_at_height < revision.registered_at_height
            || !revision.ever_activated
            || (!fresh
                && old.is_none_or(|r| {
                    !r.ever_activated || burn.proven_at_height < r.registered_at_height
                }))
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
                    || !history::event_height(v.height, tip.height, !settled_now)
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
                if (target.network, &target.sender) != (burn.network, &route.escrow)
                    || (settled_now
                        && target.revision != burn.revision
                        && prior_route
                            .and_then(|r| r.revisions.get(&target.revision))
                            .is_some_and(|r| r.activation == Activation::InboundOnly))
                    || target.amount != v.payout
                    || !valid_payout(v.payout)
                    || emitted.recipient.bytes != p.sender.bytes
                    || target.height < burn.proven_at_height
                    || settled_now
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
    committed_height: u64,
    taira_anchor: Option<&[u8; 32]>,
) -> Result<(), SccpRestoreError> {
    let tip = ChainTip {
        network_id,
        height: committed_height,
    };
    let routes = world.sccp_routes.history();
    for (&network, route) in routes.current().iter() {
        if route_id_for(network) != Some(route.route_id.as_str())
            || sccp_xor_route_escrow_account_id_v1(network_id, network).as_ref()
                != Some(&route.escrow)
        {
            return Err(invalid("sccp_routes", "route id or network escrow differs").into());
        }
        // A staged deployment need never send. Check its registration even
        // when the last block removed it and only its undo image remains.
        let prior = routes.get_before_block(&network);
        // Registration consumes increasing ids. Multiple registrations may
        // share a block and RemoveStaged can leave holes in either image.
        for (image, before) in std::iter::once((route, false)).chain(prior.map(|r| (r, true))) {
            let mut last = 0;
            for (id, revision) in &image.revisions {
                let existed = before || prior.is_some_and(|r| r.revisions.contains_key(id));
                let height = revision.registered_at_height;
                if height < last || !history::event_height(height, committed_height, existed) {
                    return Err(invalid(
                        "sccp_routes",
                        "registration height differs from execution history",
                    )
                    .into());
                }
                last = height;
            }
        }
    }
    // Even a deployment registered and removed in one block permanently
    // reserves its word. Neither image can contain one before genesis.
    if committed_height <= 1 {
        let words = world.sccp_destination_words.history();
        if (committed_height == 0 && !words.current().is_empty())
            || words.iter_before_block().next().is_some()
        {
            return Err(invalid("sccp_destination_words", "reservation before genesis").into());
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
    let nonces = world.sccp_outbound_by_nonce.history();
    let historical = taira_anchor
        .map(|anchor| taira::Owner::verify(network_id, anchor, &outbound, &nonces))
        .transpose()?;
    let bounces = check_outbox(
        tip,
        historical,
        &routes,
        &outbound,
        &nonces,
        &world.sccp_block_leaves.history(),
        |network, revision| rate(network, revision).is_some(),
    )?;
    check_burns(
        tip,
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
