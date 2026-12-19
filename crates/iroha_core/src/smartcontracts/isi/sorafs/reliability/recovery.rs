//! A failed provider-local repair can authorize a fresh, single-copy order.
//! The finalized original order and failed provider's evidence stay immutable.
mod planning;
#[cfg(test)]
pub(in super::super) use planning::plan_for_authorized_loss;
pub use planning::{plan_automatic_replication_recovery, plan_replication_recovery};

use super::*;

fn prefix(digest: &ManifestDigest) -> String {
    format!("{ROOT}recovery/{}/", manifest_hex(digest))
}

pub(super) fn key(order: &ReplicationOrderRecord) -> StatePath {
    format!(
        "{}{}",
        prefix(&order.manifest_digest),
        order_hex(&order.order_id)
    )
    .parse()
    .expect("fixed recovery index key")
}

// The active marker is per order and is released when a replacement expires.
// Loss is per original slot and survives every retry, bounded by min_replicas
// even when several issued orders for the same original have expired.
pub(in super::super) fn loss_key(digest: &ManifestDigest, lost: [u8; 32]) -> StatePath {
    format!("{ROOT}loss/{}/{}", manifest_hex(digest), hex::encode(lost))
        .parse()
        .expect("fixed recovery loss key")
}

pub(super) fn recorded_loss(
    world: &impl WorldReadOnly,
    digest: &ManifestDigest,
    lost: [u8; 32],
) -> ResultOf<bool> {
    match world.smart_contract_state().get(&loss_key(digest, lost)) {
        None => Ok(false),
        Some(marker) if marker.is_empty() => Ok(true),
        Some(_) => Err(pin_accounting_corruption("invalid recovery loss marker")),
    }
}

pub(super) fn stage_loss(
    world: &impl WorldReadOnly,
    pin: &PinManifestRecord,
    record: &ReplicationOrderRecord,
    change: &mut PinAccountingMutation,
) -> ResultOf<()> {
    let Some(order) = payload(pin, record)? else {
        return Ok(());
    };
    let (_, lost) = validate_ticket(world, pin, &order)?;
    if !recorded_loss(world, &pin.digest, lost)? {
        change
            .writes
            .push((loss_key(&pin.digest, lost), Vec::new()));
    }
    Ok(())
}

// The predecessor required every manual order to meet the pin minimum.
// Only a below-minimum order can be supplemental. A pre-existing single-copy
// manual order may already have exactly these metadata bytes.
pub(crate) fn payload(
    pin: &PinManifestRecord,
    order: &ReplicationOrderRecord,
) -> ResultOf<Option<ReplicationOrderV1>> {
    if order.order_id.is_auto() || pin.policy.min_replicas <= 1 {
        return Ok(None);
    }
    let payload = validate_stored_replication_order(order, &order_hex(&order.order_id))?;
    Ok(payload.recovery_ticket().is_some().then_some(payload))
}

/// Recheck immutable receipt and ticket bindings at restore as well as issue.
pub(in super::super) fn validate_ticket(
    world: &impl WorldReadOnly,
    pin: &PinManifestRecord,
    order: &ReplicationOrderV1,
) -> ResultOf<(ReplicationOrderV1, [u8; 32])> {
    let ticket = order
        .recovery_ticket()
        .ok_or_else(|| invalid_parameter("invalid recovery shape"))?;
    let task = read_repair_task(world, ticket)?
        .ok_or_else(|| invalid_parameter("recovery requires a finalized repair ticket"))?;
    let Some(outcome) = &task.terminal_outcome else {
        return Err(invalid_parameter(
            "recovery requires terminal repair evidence",
        ));
    };
    if task.manifest_digest != *pin.digest.as_bytes()
        || outcome.finalized_at_unix_ms / 1000 > order.issued_at
        || !matches!(
            outcome.kind,
            RepairLedgerTerminalKindV1::Failed(_) | RepairLedgerTerminalKindV1::Escalated(_)
        )
        || order.assignments[0].slice_gib != automatic_replication_slice_gib(pin.content_length)?
    {
        return Err(invalid_parameter(
            "recovery ticket does not establish a failed copy of this manifest",
        ));
    }
    let id = derive_sorafs_auto_replication_order_id_v1(&pin.digest);
    let original = world
        .replication_orders()
        .get(&id)
        .ok_or_else(|| invalid_parameter("recovery requires the original placement"))?;
    let original_payload =
        validate_stored_automatic_replication_order(pin, original, &order_hex(&id))?;
    // An issuer may construct an order without the planner. Keep the original
    // service floors and enforce the advertised ingest limit on the ledger.
    let original_sla = &original_payload.sla;
    if order.sla.min_availability_percent_milli < original_sla.min_availability_percent_milli
        || order.sla.min_por_success_percent_milli < original_sla.min_por_success_percent_milli
        || order.sla.ingest_deadline_secs > original_sla.ingest_deadline_secs
        || order.deadline_at.checked_sub(order.issued_at)
            != Some(u64::from(order.sla.ingest_deadline_secs))
    {
        return Err(invalid_parameter(
            "recovery cannot weaken the original service levels or extend the ingest window",
        ));
    }
    if !matches!(original.status, ReplicationOrderStatus::Completed(at) if at <= outcome.finalized_at_unix_ms / 1000)
        || original
            .provider_completion(ProviderId::new(task.provider_id))
            .is_none()
        || original
            .provider_completion(ProviderId::new(order.assignments[0].provider_id))
            .is_some()
    {
        return Err(invalid_parameter(
            "recovery must replace a previously completed copy on a different provider",
        ));
    }
    Ok((original_payload, task.provider_id))
}

pub(in super::super) fn live<'a>(
    world: &'a impl WorldReadOnly,
    pin: &PinManifestRecord,
) -> ResultOf<Vec<&'a ReplicationOrderRecord>> {
    let prefix = prefix(&pin.digest);
    let start: StatePath = prefix.parse().expect("fixed recovery prefix");
    let mut result = Vec::new();
    for (path, marker) in world.smart_contract_state().range(start..) {
        let Some(suffix) = path.as_ref().strip_prefix(&prefix) else {
            break;
        };
        let mut bytes = [0; 32];
        hex::decode_to_slice(suffix, &mut bytes)
            .map_err(|_| pin_accounting_corruption("invalid recovery key"))?;
        let order = world
            .replication_orders()
            .get(&ReplicationOrderId::new(bytes))
            .ok_or_else(|| pin_accounting_corruption("missing recovery order"))?;
        if result.len() >= usize::from(pin.policy.min_replicas)
            || !marker.is_empty()
            || order.manifest_digest != pin.digest
            || key(order) != *path
            || !active(pin, order)
            || payload(pin, order)?.is_none()
        {
            return Err(pin_accounting_corruption("inconsistent recovery index"));
        }
        result.push(order);
    }
    Ok(result)
}

pub(in super::super) fn authorize(
    tx: &StateTransaction<'_, '_>,
    pin: &PinManifestRecord,
    order: &ReplicationOrderV1,
) -> ResultOf<()> {
    let world = tx.world();
    let now = pin_consensus_epoch(tx);
    if order.issued_at > now || now >= order.deadline_at {
        return Err(invalid_parameter(
            "recovery requires a current ingest window",
        ));
    }
    let existing = live(world, pin)?;
    if existing.len() >= usize::from(pin.policy.min_replicas) {
        return Err(invalid_parameter(
            "all supplemental recovery slots are in use",
        ));
    }
    validated_sources(world, pin, order, existing, false).map(|_| ())
}

/// Return only completed copies that are not being replaced. This check also
/// runs on the serving peer, before and after each authenticated chunk read.
pub(crate) fn source_candidates(
    world: &impl WorldReadOnly,
    pin: &PinManifestRecord,
    record: &ReplicationOrderRecord,
    target: ProviderId,
    now: u64,
) -> ResultOf<BTreeSet<[u8; 32]>> {
    if !enabled(world)?
        || !matches!(pin.status, PinStatus::Approved(_))
        || !record.status.is_pending()
        || record.assignment_revision != 1
        || record.musubi_archive.is_some()
        || record.manifest_digest != pin.digest
        || record.manifest_root_cid != pin.root_cid
        || record.issued_epoch > now
        || now > record.deadline_epoch
        || record.deadline_epoch >= pin.policy.retention_epoch
    {
        return Err(invalid_parameter("inactive supplemental recovery"));
    }
    let order =
        payload(pin, record)?.ok_or_else(|| invalid_parameter("invalid supplemental order"))?;
    let mut existing = live(world, pin)?;
    let Some(index) = existing.iter().position(|row| *row == record) else {
        return Err(invalid_parameter("missing active recovery assignment"));
    };
    existing.remove(index);
    if order.assignments[0].provider_id != *target.as_bytes()
        || order.chunking_profile != pin.chunker.to_handle()
    {
        return Err(invalid_parameter("wrong recovery target or profile"));
    }
    surviving_sources(world, pin, &order, existing, true)
}

// Off-chain planning and peer pulls need a live source. Issuance can also
// use a publisher or a locally staged copy, so its admission remains separate.
fn surviving_sources(
    world: &impl WorldReadOnly,
    pin: &PinManifestRecord,
    order: &ReplicationOrderV1,
    existing: Vec<&ReplicationOrderRecord>,
    already_charged: bool,
) -> ResultOf<BTreeSet<[u8; 32]>> {
    let candidates = validated_sources(world, pin, order, existing, already_charged)?;
    let mut survivors = BTreeSet::new();
    for provider in candidates {
        if !recorded_loss(world, &pin.digest, provider)? {
            survivors.insert(provider);
        }
    }
    Ok(survivors)
}

fn validated_sources(
    world: &impl WorldReadOnly,
    pin: &PinManifestRecord,
    order: &ReplicationOrderV1,
    existing: Vec<&ReplicationOrderRecord>,
    already_charged: bool,
) -> ResultOf<BTreeSet<[u8; 32]>> {
    let (original, lost) = validate_ticket(world, pin, order)?;
    if already_charged && !recorded_loss(world, &pin.digest, lost)? {
        return Err(pin_accounting_corruption("missing recovery loss marker"));
    }
    let id = ProviderId::new(order.assignments[0].provider_id);
    let declaration = world
        .capacity_declarations()
        .get(&id)
        .ok_or_else(|| invalid_parameter("recovery provider missing capacity"))?;
    let spare = candidate(
        world,
        pin,
        order.issued_at,
        id,
        declaration,
        already_charged,
    )?
    .ok_or_else(|| invalid_parameter("recovery provider lacks capacity through retention"))?;
    let initial = world
        .replication_orders()
        .get(&derive_sorafs_auto_replication_order_id_v1(&pin.digest))
        .ok_or_else(|| pin_accounting_corruption("lost original order"))?;
    if !independent_of_completions(&spare, initial) {
        return Err(invalid_parameter(
            "recovery overlaps retained completion authority",
        ));
    }
    let mut others: Vec<_> = original
        .assignments
        .into_iter()
        .map(|slot| ProviderId::new(slot.provider_id))
        .collect();
    // Exact automatic validation and Completed require a receipt from every
    // original provider. Exclude failed providers even if their admission lives.
    let mut sources: BTreeSet<_> = others.iter().map(|id| *id.as_bytes()).collect();
    sources.remove(&lost);
    for other in existing {
        let payload = payload(pin, other)?
            .ok_or_else(|| pin_accounting_corruption("missing recovery payload"))?;
        if !independent_of_completions(&spare, other) {
            return Err(invalid_parameter(
                "recovery overlaps an earlier spare authority",
            ));
        }
        let other_lost = validate_ticket(world, pin, &payload)?.1;
        if other_lost == lost {
            return Err(invalid_parameter(
                "a recovery already covers this original provider",
            ));
        }
        sources.remove(&other_lost);
        if matches!(other.status, ReplicationOrderStatus::Completed(_)) {
            sources.insert(payload.assignments[0].provider_id);
        }
        others.push(ProviderId::new(payload.assignments[0].provider_id));
    }
    for other in others {
        let other = retained_candidate(world, other)?;
        if other.id == id || !independent(&[other], &spare) {
            return Err(invalid_parameter(
                "recovery must use an independent provider",
            ));
        }
    }
    Ok(sources)
}

// A lost provider may no longer have a live completion key. Its retained owner,
// stake and domain are still excluded from the recovery placement.
fn retained_candidate(world: &impl WorldReadOnly, id: ProviderId) -> ResultOf<Candidate> {
    let declaration = world
        .capacity_declarations()
        .get(&id)
        .ok_or_else(|| pin_accounting_corruption("missing original provider capacity"))?;
    let owner = world
        .provider_owners()
        .get(&id)
        .ok_or_else(|| pin_accounting_corruption("missing original provider owner"))?;
    let signer = world
        .provider_ingest_completion_authorities()
        .get(&id)
        .map_or(owner, |a| &a.completion_signer);
    let declared = validate_stored_capacity_declaration(declaration, &hex::encode(id.as_bytes()))?;
    Ok(Candidate {
        rank: [0; 32],
        id,
        owner: owner.clone(),
        signer: signer.clone(),
        pool: declared.stake.pool_id,
        domain: failure_domain(&declared),
    })
}
