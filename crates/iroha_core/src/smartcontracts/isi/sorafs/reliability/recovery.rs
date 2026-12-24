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

/// Pending and completed replacement orders that a pin may hold at one time, for each of
/// its paid replicas. All its copies share the total, which bounds every per-pin recovery
/// scan. An expired order no longer counts.
const MAX_REPLACEMENTS_PER_COPY: usize = 16;

fn order_limit(replicas: u16) -> usize {
    usize::from(replicas) * MAX_REPLACEMENTS_PER_COPY
}

fn require_vacancy(replicas: u16, orders: usize) -> ResultOf<()> {
    if orders >= order_limit(replicas) {
        return Err(invalid_parameter(
            "this pin reached its replacement limit; register its content under a fresh pin",
        ));
    }
    Ok(())
}

/// What an issued replacement records about the copy it replaces. The marker is
/// per failed provider. It survives every retry, a later loss of the replacement
/// itself and the pin's retirement, so a failed copy never regains its route.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    norito::NoritoSerialize,
    norito::NoritoDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_core::smartcontracts::isi::sorafs::LostCopyV1")]
pub(in super::super) struct LostCopy {
    /// Completed order holding the failed provider's receipt: the original
    /// placement, or the replacement that provider once supplied.
    source: [u8; 32],
    /// Latest order issued to replace this copy.
    replacement: [u8; 32],
}

impl LostCopy {
    const LABEL: &'static str = "lost copy";

    fn encode(&self) -> ResultOf<Vec<u8>> {
        encode_pin_accounting_state(self, Self::LABEL)
    }
}

pub(in super::super) fn loss_key(digest: &ManifestDigest, lost: [u8; 32]) -> StatePath {
    format!("{ROOT}loss/{}/{}", manifest_hex(digest), hex::encode(lost))
        .parse()
        .expect("fixed recovery loss key")
}

pub(super) fn recorded_loss(
    world: &impl WorldReadOnly,
    digest: &ManifestDigest,
    lost: [u8; 32],
) -> ResultOf<Option<LostCopy>> {
    world
        .smart_contract_state()
        .get(&loss_key(digest, lost))
        .map(|marker| decode_pin_accounting_state(marker, LostCopy::LABEL))
        .transpose()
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
    let marker = LostCopy {
        source: *source_order(world, pin, lost)?.order_id.as_bytes(),
        replacement: *record.order_id.as_bytes(),
    };
    change
        .writes
        .push((loss_key(&pin.digest, lost), marker.encode()?));
    Ok(())
}

fn retained_order<'a>(
    world: &'a impl WorldReadOnly,
    id: [u8; 32],
) -> ResultOf<&'a ReplicationOrderRecord> {
    world
        .replication_orders()
        .get(&ReplicationOrderId::new(id))
        .ok_or_else(|| pin_accounting_corruption("missing order of a lost copy"))
}

/// The completed order whose receipt shows that `provider` held a copy. A
/// recorded loss names it. Otherwise that copy is an original or a current spare.
fn source_order<'a>(
    world: &'a impl WorldReadOnly,
    pin: &PinManifestRecord,
    provider: [u8; 32],
) -> ResultOf<&'a ReplicationOrderRecord> {
    if let Some(loss) = recorded_loss(world, &pin.digest, provider)? {
        return retained_order(world, loss.source);
    }
    let provider = ProviderId::new(provider);
    std::iter::once(original_placement(world, pin)?)
        .chain(live(world, pin)?)
        .find(|order| order.provider_completion(provider).is_some())
        .ok_or_else(not_a_completed_copy)
}

fn original_placement<'a>(
    world: &'a impl WorldReadOnly,
    pin: &PinManifestRecord,
) -> ResultOf<&'a ReplicationOrderRecord> {
    world
        .replication_orders()
        .get(&derive_sorafs_auto_replication_order_id_v1(&pin.digest))
        .ok_or_else(|| invalid_parameter("recovery requires the original placement"))
}

fn not_a_completed_copy() -> InstructionExecutionError {
    invalid_parameter("recovery must replace a previously completed copy on a different provider")
}

/// When an attempt stopped being able to supply its copy.
fn ended_at(order: &ReplicationOrderRecord) -> Option<u64> {
    match order.status {
        ReplicationOrderStatus::Pending => None,
        ReplicationOrderStatus::Completed(at)
        | ReplicationOrderStatus::Expired(at)
        | ReplicationOrderStatus::Cancelled(at) => Some(at),
    }
}

/// Follow the recorded losses from `lost` to the replacement that now stands in for it.
pub(super) fn covered(
    world: &impl WorldReadOnly,
    pin: &PinManifestRecord,
    mut lost: [u8; 32],
) -> ResultOf<bool> {
    for _ in 0..=order_limit(pin.policy.min_replicas) {
        let Some(loss) = recorded_loss(world, &pin.digest, lost)? else {
            return Ok(false);
        };
        let replacement = retained_order(world, loss.replacement)?;
        match replacement.status {
            ReplicationOrderStatus::Pending => return Ok(true),
            ReplicationOrderStatus::Completed(_) => {}
            ReplicationOrderStatus::Expired(_) | ReplicationOrderStatus::Cancelled(_) => {
                return Ok(false);
            }
        }
        let payload = payload(pin, replacement)?
            .ok_or_else(|| pin_accounting_corruption("missing recovery payload"))?;
        let spare = payload.assignments[0].provider_id;
        if recorded_loss(world, &pin.digest, spare)?.is_none() {
            return Ok(true);
        }
        lost = spare;
    }
    Err(pin_accounting_corruption("cyclic recovery history"))
}

/// Follow completed replacements from a failed provider back to the original
/// provider whose slot it filled. `supplied` maps each spare to the copy it replaced.
fn original_slot(
    supplied: &BTreeMap<[u8; 32], [u8; 32]>,
    mut provider: [u8; 32],
) -> ResultOf<[u8; 32]> {
    for _ in 0..=supplied.len() {
        match supplied.get(&provider) {
            Some(replaced) => provider = *replaced,
            None => return Ok(provider),
        }
    }
    Err(pin_accounting_corruption("cyclic recovery history"))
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

/// The finalized failure a recovery order is bound to.
struct FailedCopy {
    provider: [u8; 32],
    failed_at: u64,
}

fn failed_copy(
    world: &impl WorldReadOnly,
    pin: &PinManifestRecord,
    order: &ReplicationOrderV1,
) -> ResultOf<FailedCopy> {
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
    let failed_at = outcome.finalized_at_unix_ms / 1000;
    if task.manifest_digest != *pin.digest.as_bytes()
        || failed_at > order.issued_at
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
    Ok(FailedCopy {
        provider: task.provider_id,
        failed_at,
    })
}

/// Recheck immutable receipt and ticket bindings at restore as well as issue.
/// Return the original placement and the provider whose copy is being replaced.
pub(in super::super) fn validate_ticket(
    world: &impl WorldReadOnly,
    pin: &PinManifestRecord,
    order: &ReplicationOrderV1,
) -> ResultOf<(ReplicationOrderV1, [u8; 32])> {
    let failed = failed_copy(world, pin, order)?;
    let source = source_order(world, pin, failed.provider)?;
    let original = validate_source(world, pin, order, &failed, source)?;
    Ok((original, failed.provider))
}

/// Bind a recovery to the exact completed copy that failed. `source` is the
/// original placement or the earlier replacement that supplied that copy.
fn validate_source(
    world: &impl WorldReadOnly,
    pin: &PinManifestRecord,
    order: &ReplicationOrderV1,
    failed: &FailedCopy,
    source: &ReplicationOrderRecord,
) -> ResultOf<ReplicationOrderV1> {
    let original = original_placement(world, pin)?;
    let original_payload =
        validate_stored_automatic_replication_order(pin, original, &order_hex(&original.order_id))?;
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
    let spare = order.assignments[0].provider_id;
    if source.manifest_digest != pin.digest
        || !matches!(original.status, ReplicationOrderStatus::Completed(_))
        || !matches!(source.status, ReplicationOrderStatus::Completed(at) if at <= failed.failed_at)
        || source
            .provider_completion(ProviderId::new(failed.provider))
            .is_none()
        || spare == failed.provider
        || original
            .provider_completion(ProviderId::new(spare))
            .is_some()
    {
        return Err(not_a_completed_copy());
    }
    Ok(original_payload)
}

/// Every supplemental order that still charges its provider, including a
/// replacement whose own copy was lost later. Such an order keeps its receipt
/// and reservation like a lost original, but no longer serves or covers a slot.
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
        if result.len() >= order_limit(pin.policy.min_replicas)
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
    require_vacancy(pin.policy.min_replicas, existing.len())?;
    let mut admitted = executed_admission(tx);
    validated_sources(world, pin, order, existing, Some(&mut admitted)).map(|_| ())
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
    surviving_sources(world, pin, &order, existing, None)
}

// Off-chain planning and peer pulls need a live source. Issuance can also
// use a publisher or a locally staged copy, so its admission remains separate.
fn surviving_sources(
    world: &impl WorldReadOnly,
    pin: &PinManifestRecord,
    order: &ReplicationOrderV1,
    existing: Vec<&ReplicationOrderRecord>,
    new_spare: Option<Admission<'_>>,
) -> ResultOf<BTreeSet<[u8; 32]>> {
    let candidates = validated_sources(world, pin, order, existing, new_spare)?;
    let mut survivors = BTreeSet::new();
    for provider in candidates {
        if recorded_loss(world, &pin.digest, provider)?.is_none() {
            survivors.insert(provider);
        }
    }
    Ok(survivors)
}

/// `new_spare` checks the admission of a spare that this order would charge for the first time.
/// Pass `None` for an order the ledger already charges: a later revocation or expiry must not
/// make its retained rows invalid.
fn validated_sources(
    world: &impl WorldReadOnly,
    pin: &PinManifestRecord,
    order: &ReplicationOrderV1,
    existing: Vec<&ReplicationOrderRecord>,
    new_spare: Option<Admission<'_>>,
) -> ResultOf<BTreeSet<[u8; 32]>> {
    let already_charged = new_spare.is_none();
    let (original, lost) = validate_ticket(world, pin, order)?;
    let recorded = recorded_loss(world, &pin.digest, lost)?;
    if already_charged && recorded.is_none_or(|loss| loss.replacement != order.order_id) {
        return Err(pin_accounting_corruption("missing recovery loss marker"));
    }
    let id = ProviderId::new(order.assignments[0].provider_id);
    let declaration = world
        .capacity_declarations()
        .get(&id)
        .ok_or_else(|| invalid_parameter("recovery provider missing capacity"))?;
    let spare = if already_charged {
        candidate(world, pin, order.issued_at, id, declaration, true)?
    } else {
        new_candidate(world, pin, order.issued_at, id, declaration)?
    }
    .ok_or_else(|| invalid_parameter("recovery provider lacks capacity through retention"))?;
    if !independent_of_completions(&spare, original_placement(world, pin)?) {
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
    // original provider. Callers drop providers with a recorded loss.
    let mut sources: BTreeSet<_> = others.iter().map(|id| *id.as_bytes()).collect();
    let mut supplied = BTreeMap::new();
    let mut covering = Vec::new();
    for other in existing {
        let payload = payload(pin, other)?
            .ok_or_else(|| pin_accounting_corruption("missing recovery payload"))?;
        if !independent_of_completions(&spare, other) {
            return Err(invalid_parameter(
                "recovery overlaps an earlier spare authority",
            ));
        }
        let replaced = validate_ticket(world, pin, &payload)?.1;
        let provider = payload.assignments[0].provider_id;
        if matches!(other.status, ReplicationOrderStatus::Completed(_)) {
            supplied.insert(provider, replaced);
            sources.insert(provider);
        }
        if provider != lost && recorded_loss(world, &pin.digest, provider)?.is_none() {
            covering.push(replaced);
        }
        others.push(ProviderId::new(provider));
    }
    sources.remove(&lost);
    let slot = original_slot(&supplied, lost)?;
    for replaced in covering {
        if original_slot(&supplied, replaced)? == slot {
            return Err(invalid_parameter(
                "a recovery already covers this original provider",
            ));
        }
    }
    // Strictly ordered attempts keep the latest one derivable from the orders.
    if !already_charged
        && let Some(loss) = recorded
        && ended_at(retained_order(world, loss.replacement)?).is_none_or(|at| at >= order.issued_at)
    {
        return Err(invalid_parameter(
            "a replacement retry must be issued after the previous attempt ended",
        ));
    }
    for other in others {
        let other = retained_candidate(world, other)?;
        if other.id == id || !independent(&[other], &spare) {
            return Err(invalid_parameter(
                "recovery must use an independent provider",
            ));
        }
    }
    if let Some(admitted) = new_spare
        && !admitted(id)?
    {
        return Err(invalid_parameter(
            "recovery provider has no current native admission",
        ));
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

/// Reconstruct every pin's recovery markers from retained orders alone. Never
/// consult the stored markers here: restore compares them with this result.
pub(super) fn rebuild(
    world: &impl WorldReadOnly,
    selected: bool,
    index: &mut Index,
) -> ResultOf<()> {
    let mut histories = BTreeMap::<ManifestDigest, Vec<_>>::new();
    for (id, order) in world.replication_orders().iter() {
        if id.is_auto() {
            continue;
        }
        let pin = world
            .pin_manifests()
            .get(&order.manifest_digest)
            .ok_or_else(|| pin_accounting_corruption("missing manual pin"))?;
        let Some(payload) = payload(pin, order)? else {
            continue;
        };
        if !selected || order.musubi_archive.is_some() || order.assignment_revision != 1 {
            return Err(pin_accounting_corruption(
                "invalid supplemental recovery binding",
            ));
        }
        histories
            .entry(pin.digest)
            .or_default()
            .push((order, payload));
    }
    for (digest, mut history) in histories {
        let pin = world
            .pin_manifests()
            .get(&digest)
            .ok_or_else(|| pin_accounting_corruption("missing recovery pin"))?;
        history.sort_by_key(|(order, _)| (order.issued_epoch, order.order_id));
        rebuild_pin(world, pin, &history, index)?;
    }
    Ok(())
}

fn rebuild_pin(
    world: &impl WorldReadOnly,
    pin: &PinManifestRecord,
    history: &[(&ReplicationOrderRecord, ReplicationOrderV1)],
    index: &mut Index,
) -> ResultOf<()> {
    let original = original_placement(world, pin)?;
    let mut completed = BTreeMap::new();
    for (order, payload) in history {
        if matches!(order.status, ReplicationOrderStatus::Completed(_))
            && completed
                .insert(payload.assignments[0].provider_id, *order)
                .is_some()
        {
            return Err(pin_accounting_corruption("recovery spare supplied twice"));
        }
    }
    let mut losses = BTreeMap::<[u8; 32], (LostCopy, Option<u64>)>::new();
    let mut supplied = BTreeMap::new();
    for (order, payload) in history {
        let failed = failed_copy(world, pin, payload)?;
        let source = if original
            .provider_completion(ProviderId::new(failed.provider))
            .is_some()
        {
            original
        } else {
            completed
                .get(&failed.provider)
                .copied()
                .ok_or_else(not_a_completed_copy)?
        };
        validate_source(world, pin, payload, &failed, source)?;
        let loss = LostCopy {
            source: *source.order_id.as_bytes(),
            replacement: *order.order_id.as_bytes(),
        };
        if losses
            .insert(failed.provider, (loss, ended_at(order)))
            .is_some_and(|(_, ended)| ended.is_none_or(|at| at >= order.issued_epoch))
        {
            return Err(pin_accounting_corruption("overlapping recovery attempts"));
        }
        if matches!(order.status, ReplicationOrderStatus::Completed(_)) {
            supplied.insert(payload.assignments[0].provider_id, failed.provider);
        }
    }
    let mut spares = BTreeSet::new();
    let mut slots = BTreeSet::new();
    let mut evidence = vec![original];
    for (order, payload) in history.iter().filter(|(order, _)| active(pin, order)) {
        let spare = payload.assignments[0].provider_id;
        let covers = !losses.contains_key(&spare);
        let replaced = failed_copy(world, pin, payload)?.provider;
        if !spares.insert(spare)
            || spares.len() > order_limit(pin.policy.min_replicas)
            || covers && !slots.insert(original_slot(&supplied, replaced)?)
        {
            return Err(pin_accounting_corruption("recovery slot reuse or overflow"));
        }
        index.insert(key(order), Vec::new());
        evidence.push(*order);
    }
    if evidence.len() > 1 {
        validate_evidence(evidence)?;
    }
    for (provider, (loss, _)) in losses {
        index.insert(loss_key(&pin.digest, provider), loss.encode()?);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacement_chains_resolve_to_one_original_slot() {
        let [a, b, c, d] = [1, 2, 3, 4].map(|id| [id; 32]);
        let mut supplied = BTreeMap::from([(b, a), (c, b)]);
        for provider in [a, b, c] {
            assert_eq!(original_slot(&supplied, provider).unwrap(), a);
        }
        assert_eq!(original_slot(&supplied, d).unwrap(), d);
        supplied.insert(a, c);
        assert!(original_slot(&supplied, b).is_err());
    }

    #[test]
    fn a_pin_has_a_finite_number_of_replacements() {
        let limit = 2 * MAX_REPLACEMENTS_PER_COPY;
        require_vacancy(2, limit - 1).unwrap();
        let error = require_vacancy(2, limit).unwrap_err();
        assert!(format!("{error:?}").contains("replacement limit"));
    }
}
