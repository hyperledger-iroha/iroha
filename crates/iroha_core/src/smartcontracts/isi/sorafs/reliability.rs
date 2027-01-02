//! Derived active reservations and deterministic placement under the reliability binding.
//!
//! The canonical order retains its integral GiB transfer ceiling. Actual capacity is
//! debited in payload bytes by provider and chunker. Rebuild only at activation/restore.
pub(crate) mod recovery;
use super::*;
use crate::{
    query::provider_admission::{ExecutedAdmissionsV1, ProviderAdmissionErrorV1},
    state::WorldReadOnly,
};

const ROOT: &str = "sorafs_pin_accounting_v1/replication/";
type ResultOf<T> = Result<T, InstructionExecutionError>;
pub(crate) type Index = BTreeMap<StatePath, Vec<u8>>;

pub(in crate::smartcontracts::isi) fn enabled(world: &impl WorldReadOnly) -> ResultOf<bool> {
    crate::runtime::sorafs_reliability_enabled(world.runtime_selection())
        .map_err(|e| pin_accounting_corruption(e.to_string()))
}

/// Identify the provider whose completed copy an independently authorized
/// supplemental order replaces. It held an original slot or an earlier
/// replacement of one. Resolve all rows from the same committed view.
/// The durable loss remains verifiable after the pin retires so an issuer
/// restarting after execution can reconcile the signed order. This identifies
/// a lost provider only. A route still requires an approved, unexpired pin.
///
/// # Errors
/// Rejects an unselected, substituted or unproven recovery. An expired
/// replacement cannot restore a failed copy's routing authority.
pub fn routing_loss(
    world: &impl WorldReadOnly,
    pin: &PinManifestRecord,
    order: &ReplicationOrderRecord,
) -> Result<[u8; 32], InstructionExecutionError> {
    // The original placement completed. Its pin cannot retire before
    // retention, which strictly exceeds every supplemental order deadline.
    let lifecycle_matches = match (pin.status, order.status) {
        (PinStatus::Approved(_), ReplicationOrderStatus::Cancelled(_)) => false,
        (PinStatus::Approved(_), _) => true,
        (
            PinStatus::Retired(retired),
            ReplicationOrderStatus::Expired(at) | ReplicationOrderStatus::Completed(at),
        ) => retired >= pin.policy.retention_epoch && at <= retired,
        _ => false,
    };
    if !enabled(world)?
        || world.pin_manifests().get(&pin.digest) != Some(pin)
        || world.replication_orders().get(&order.order_id) != Some(order)
        || !lifecycle_matches
        || order.manifest_digest != pin.digest
        || order.manifest_root_cid != pin.root_cid
        || order.musubi_archive.is_some()
        || order.assignment_revision != 1
    {
        return Err(invalid_parameter("unbound routing recovery"));
    }
    let payload = recovery::payload(pin, order)?
        .ok_or_else(|| invalid_parameter("missing supplemental recovery binding"))?;
    if active(pin, order)
        && !world
            .smart_contract_state()
            .get(&recovery::key(order))
            .is_some_and(Vec::is_empty)
    {
        return Err(pin_accounting_corruption("missing recovery routing marker"));
    }
    let (_, lost) = recovery::validate_ticket(world, pin, &payload)?;
    if recovery::recorded_loss(world, &pin.digest, lost)?.is_none() {
        return Err(pin_accounting_corruption("missing recovery loss marker"));
    }
    Ok(lost)
}

/// Whether another provider already replaces the copy that `lost` held: a pending
/// replacement, or a completed one that was not lost in turn. An issuer that finds a
/// covered copy has nothing left to do. No copy is covered before the reliability rules
/// are selected.
///
/// # Errors
/// Rejects a malformed record and a cyclic recovery history.
pub fn lost_copy_is_covered(
    world: &impl WorldReadOnly,
    pin: &PinManifestRecord,
    lost: [u8; 32],
) -> Result<bool, InstructionExecutionError> {
    Ok(enabled(world)? && recovery::covered(world, pin, lost)?)
}

/// Apply the early-retirement release quorum before the paid deadline.
/// The deadline itself ends the retention under every rule set.
pub(crate) fn check_location_retirement(
    world: &impl WorldReadOnly,
    location: MusubiArchiveLocationKeyV1,
    now: u64,
    expires: u64,
) -> ResultOf<()> {
    if now >= expires {
        return Ok(());
    }
    super::super::musubi::ensure_locations_may_be_invalidated(&[location], world)
}

fn bytes_key(id: ProviderId, profile: &str) -> StatePath {
    let profile = blake3_hash(profile.as_bytes());
    format!(
        "{ROOT}bytes/{}/{}",
        hex::encode(id.as_bytes()),
        profile.to_hex()
    )
    .parse()
    .expect("fixed-size allocation key")
}

fn manual_key(digest: &ManifestDigest) -> StatePath {
    format!("{ROOT}manual/{}", manifest_hex(digest))
        .parse()
        .expect("fixed manual order key")
}

// Manual orders retain their evidence independently of automatic order retirement.
pub(super) fn has_manual_order(world: &impl WorldReadOnly, digest: &ManifestDigest) -> bool {
    world
        .smart_contract_state()
        .get(&manual_key(digest))
        .is_some()
}

fn pending_prefix(digest: &ManifestDigest) -> String {
    format!("{ROOT}pending/{}/", manifest_hex(digest))
}

fn pending_key(record: &ReplicationOrderRecord) -> StatePath {
    format!(
        "{}{}",
        pending_prefix(&record.manifest_digest),
        order_hex(&record.order_id)
    )
    .parse()
    .expect("fixed-size pending order key")
}

fn deadline_root() -> String {
    format!("{ROOT}deadline/")
}

fn deadline_key(record: &ReplicationOrderRecord) -> StatePath {
    format!(
        "{}{:016x}/{}",
        deadline_root(),
        record.deadline_epoch,
        order_hex(&record.order_id)
    )
    .parse()
    .expect("fixed-size order deadline key")
}

/// Empty markers one retained order contributes to the per-pin indexes. A
/// Musubi-bound order has no deadline marker: closing it can degrade a release
/// location, so it keeps its explicit, quorum-checked expiry instruction.
fn markers(
    pin: &PinManifestRecord,
    record: &ReplicationOrderRecord,
) -> ResultOf<BTreeSet<StatePath>> {
    let mut result = BTreeSet::new();
    if record.status.is_pending() {
        result.insert(pending_key(record));
        if record.musubi_archive.is_none() {
            result.insert(deadline_key(record));
        }
    }
    if active(pin, record) && recovery::payload(pin, record)?.is_some() {
        result.insert(recovery::key(record));
    }
    Ok(result)
}

fn read_bytes(raw: Option<&Vec<u8>>) -> ResultOf<u64> {
    match raw {
        None => Ok(0),
        Some(bytes) => {
            let value = decode_pin_accounting_state::<u64>(bytes, "active replica bytes")?;
            if value == 0 {
                return Err(pin_accounting_corruption("zero active replica bytes"));
            }
            Ok(value)
        }
    }
}

fn active(pin: &PinManifestRecord, record: &ReplicationOrderRecord) -> bool {
    matches!(pin.status, PinStatus::Approved(_))
        && matches!(
            record.status,
            ReplicationOrderStatus::Pending | ReplicationOrderStatus::Completed(_)
        )
}

fn provider_prefix(id: ProviderId) -> String {
    format!("{ROOT}provider/{}/", hex::encode(id.as_bytes()))
}

fn provider_key(id: ProviderId, order: &ReplicationOrderId) -> StatePath {
    format!("{}{}", provider_prefix(id), order_hex(order))
        .parse()
        .expect("fixed provider assignment key")
}

// One marker per provider/order, also for a zero-byte pin. The second key
// aggregates the charged bytes across all orders for this provider/profile.
fn allocations(
    pin: &PinManifestRecord,
    record: &ReplicationOrderRecord,
) -> ResultOf<BTreeSet<(StatePath, StatePath)>> {
    if !active(pin, record) {
        return Ok(BTreeSet::new());
    }
    let payload = if record.order_id.is_auto() {
        validate_stored_automatic_replication_order(pin, record, &order_hex(&record.order_id))?
    } else if let Some(order) = recovery::payload(pin, record)? {
        order
    } else {
        return Ok(BTreeSet::new());
    };
    Ok(payload
        .assignments
        .iter()
        .map(|a| {
            let id = ProviderId::new(a.provider_id);
            (
                provider_key(id, &record.order_id),
                bytes_key(id, &payload.chunking_profile),
            )
        })
        .collect())
}

/// Predecessor admission allowed shorter terms and common owners. Lapse the
/// change instead of silently weakening the successor rules.
fn validate_predecessor_placement(
    world: &impl WorldReadOnly,
    pin: &PinManifestRecord,
    order: &ReplicationOrderRecord,
) -> ResultOf<()> {
    let label = order_hex(&order.order_id);
    let mut members = Vec::new();
    for slot in validate_stored_automatic_replication_order(pin, order, &label)?.assignments {
        let provider = ProviderId::new(slot.provider_id);
        let declaration = world
            .capacity_declarations()
            .get(&provider)
            .ok_or_else(|| invalid_parameter("missing active capacity at activation"))?;
        let member = candidate(world, pin, order.issued_epoch, provider, declaration, false)?
            .ok_or_else(|| {
                invalid_parameter(
                    "active placement lacks full-term capacity or current signing permission",
                )
            })?;
        if !independent(&members, &member) {
            return Err(invalid_parameter(
                "active placement lacks independent providers",
            ));
        }
        members.push(member);
    }
    Ok(())
}

/// Compute only from authoritative records. This is also the activation migration.
pub(crate) fn rebuild(world: &impl WorldReadOnly) -> ResultOf<Index> {
    super::pin_history::validate_history(world)?;
    let mut result = Index::new();
    let selected = enabled(world)?;
    recovery::rebuild(world, selected, &mut result)?;
    for (id, order) in world.replication_orders().iter() {
        if id != &order.order_id {
            return Err(pin_accounting_corruption("order identity"));
        }
        if !id.is_auto() {
            result.insert(manual_key(&order.manifest_digest), Vec::new());
        }
        let pin = world
            .pin_manifests()
            .get(&order.manifest_digest)
            .ok_or_else(|| pin_accounting_corruption("order has no manifest"))?;
        for marker in markers(pin, order)? {
            result.insert(marker, Vec::new());
        }
        if id.is_auto() && active(pin, order) {
            validate_evidence([order])?;
            if !selected {
                validate_predecessor_placement(world, pin, order)?;
            }
        }
        for (marker, key) in allocations(pin, order)? {
            result.insert(marker, Vec::new());
            if pin.content_length == 0 {
                continue;
            }
            let bytes = read_bytes(result.get(&key))?
                .checked_add(pin.content_length)
                .ok_or_else(|| pin_accounting_corruption("allocation overflow"))?;
            result.insert(
                key,
                encode_pin_accounting_state(&bytes, "active replica bytes")?,
            );
        }
    }
    Ok(result)
}

pub(crate) fn validate_index(world: &impl WorldReadOnly) -> Result<(), String> {
    super::pin_history::validate_cursor(world)?;
    if !enabled(world).map_err(|e| e.to_string())? {
        // Reverse-index validation admits the supplemental payload shape.
        // A cut executing its predecessor must still enforce the original floor.
        for (id, order) in world
            .replication_orders()
            .iter()
            .filter(|(id, _)| !id.is_auto())
        {
            let pin = world
                .pin_manifests()
                .get(&order.manifest_digest)
                .ok_or_else(|| "manual order without a pin".to_string())?;
            let payload = validate_stored_replication_order(order, &order_hex(id))
                .map_err(|e| e.to_string())?;
            if payload.target_replicas < pin.policy.min_replicas {
                return Err("supplemental order before SoraFS reliability activation".into());
            }
        }
        return Ok(());
    }
    let expected = rebuild(world).map_err(|e| e.to_string())?;
    let start = StatePath::from_str(ROOT).expect("fixed index prefix");
    let actual = world
        .smart_contract_state()
        .range(start..)
        .take_while(|(key, _)| key.as_ref().starts_with(ROOT));
    if !actual.eq(expected.iter()) {
        return Err("active SoraFS replication index does not match retained orders".into());
    }
    Ok(())
}

pub(crate) fn prepare_activation(world: &impl WorldReadOnly) -> Result<Index, String> {
    super::pin_history::validate_cursor(world)?;
    let start = StatePath::from_str(ROOT).expect("fixed index prefix");
    if world
        .smart_contract_state()
        .range(start..)
        .next()
        .is_some_and(|(key, _)| key.as_ref().starts_with(ROOT))
    {
        return Err("SoraFS replication index namespace already occupied".into());
    }
    rebuild(world).map_err(|e| e.to_string())
}

/// Stage the complete change before touching custody, counters or order state.
pub(super) fn update(
    world: &impl WorldReadOnly,
    pin: &PinManifestRecord,
    before: Option<&ReplicationOrderRecord>,
    after: Option<&ReplicationOrderRecord>,
) -> ResultOf<PinAccountingMutation> {
    let mut change = PinAccountingMutation {
        writes: Vec::new(),
        removals: Vec::new(),
    };
    if !enabled(world)? {
        return Ok(change);
    }
    if before.is_none()
        && after.is_some_and(|order| !order.order_id.is_auto())
        && !has_manual_order(world, &pin.digest)
    {
        change.writes.push((manual_key(&pin.digest), Vec::new()));
    }
    let old = before
        .map(|record| markers(pin, record))
        .transpose()?
        .unwrap_or_default();
    let new = after
        .map(|record| markers(pin, record))
        .transpose()?
        .unwrap_or_default();
    for key in &old {
        if !world
            .smart_contract_state()
            .get(key)
            .is_some_and(Vec::is_empty)
        {
            return Err(pin_accounting_corruption(format!(
                "missing replication order marker `{key}`"
            )));
        }
    }
    change.removals.extend(old.difference(&new).cloned());
    for key in new.difference(&old) {
        if world.smart_contract_state().get(key).is_some() {
            return Err(pin_accounting_corruption(format!(
                "duplicate replication order marker `{key}`"
            )));
        }
        change.writes.push((key.clone(), Vec::new()));
    }
    // Only issuance establishes a loss. Completion and expiry keep its marker.
    if before.is_none()
        && let Some(record) = after
    {
        recovery::stage_loss(world, pin, record, &mut change)?;
    }
    let old = before
        .map(|r| allocations(pin, r))
        .transpose()?
        .unwrap_or_default();
    let new = after
        .map(|r| allocations(pin, r))
        .transpose()?
        .unwrap_or_default();
    for allocation in old.symmetric_difference(&new) {
        let (marker, key) = allocation;
        let adding = new.contains(allocation);
        let existing = world.smart_contract_state().get(marker);
        if adding {
            if existing.is_some() {
                return Err(pin_accounting_corruption("duplicate provider assignment"));
            }
            change.writes.push((marker.clone(), Vec::new()));
        } else {
            if !existing.is_some_and(Vec::is_empty) {
                return Err(pin_accounting_corruption("missing provider assignment"));
            }
            change.removals.push(marker.clone());
        }
        if pin.content_length == 0 {
            continue;
        }
        let used = read_bytes(world.smart_contract_state().get(key))?;
        let next = if adding {
            used.checked_add(pin.content_length)
        } else {
            used.checked_sub(pin.content_length)
        }
        .ok_or_else(|| pin_accounting_corruption("replication reservation arithmetic"))?;
        if next == 0 {
            change.removals.push(key.clone());
        } else {
            change.writes.push((
                key.clone(),
                encode_pin_accounting_state(&next, "active replica bytes")?,
            ));
        }
    }
    Ok(change)
}

pub(super) fn pending_orders(
    world: &impl WorldReadOnly,
    digest: &ManifestDigest,
) -> ResultOf<Vec<ReplicationOrderId>> {
    let prefix = pending_prefix(digest);
    let start: StatePath = prefix.parse().expect("fixed pending prefix");
    let mut result = Vec::new();
    for (key, value) in world.smart_contract_state().range(start..) {
        let Some(suffix) = key.as_ref().strip_prefix(&prefix) else {
            break;
        };
        let mut id = [0; 32];
        hex::decode_to_slice(suffix, &mut id)
            .map_err(|_| pin_accounting_corruption("invalid pending order key"))?;
        let id = ReplicationOrderId::new(id);
        let record = world
            .replication_orders()
            .get(&id)
            .ok_or_else(|| pin_accounting_corruption("orphan pending order index"))?;
        if record.manifest_digest != *digest
            || !matches!(record.status, ReplicationOrderStatus::Pending)
            || !value.is_empty()
            || pending_key(record) != *key
        {
            return Err(pin_accounting_corruption(
                "inconsistent pending order index",
            ));
        }
        result.push(id);
    }
    Ok(result)
}

/// Close overdue orders in deadline order at the start of a block. Completion and
/// reassignment are already refused after the deadline, so an overdue order can only
/// hold its providers' capacity and block a further replacement of a lost copy.
/// At most `limit` close now. A longer backlog drains over later blocks.
pub(super) fn expire_overdue(
    tx: &mut StateTransaction<'_, '_>,
    now: u64,
    limit: usize,
) -> ResultOf<bool> {
    let prefix = deadline_root();
    let start: StatePath = prefix.parse().expect("fixed order deadline prefix");
    let mut due = Vec::new();
    for (key, marker) in tx.world.smart_contract_state.range(start..) {
        let Some(suffix) = key.as_ref().strip_prefix(&prefix) else {
            break;
        };
        let invalid = || pin_accounting_corruption("invalid order deadline key");
        let (deadline, order) = suffix.split_once('/').ok_or_else(invalid)?;
        if u64::from_str_radix(deadline, 16).map_err(|_| invalid())? >= now || due.len() == limit {
            break;
        }
        let mut id = [0; 32];
        hex::decode_to_slice(order, &mut id).map_err(|_| invalid())?;
        let order = tx
            .world
            .replication_orders
            .get(&ReplicationOrderId::new(id))
            .filter(|order| order.status.is_pending() && order.musubi_archive.is_none())
            .ok_or_else(|| pin_accounting_corruption("orphan order deadline marker"))?;
        if !marker.is_empty() || deadline_key(order) != *key {
            return Err(pin_accounting_corruption(
                "inconsistent order deadline index",
            ));
        }
        due.push(order.clone());
    }
    let changed = !due.is_empty();
    for mut order in due {
        let pin = tx
            .world
            .pin_manifests
            .get(&order.manifest_digest)
            .ok_or_else(|| pin_accounting_corruption("overdue order has no manifest"))?;
        update(tx.world(), pin, Some(&order), None)?.apply(tx);
        order.expire(now);
        tx.world.replication_orders.insert(order.order_id, order);
    }
    Ok(changed)
}

/// A renewal inspects this provider's active assignments only. Never let a
/// declaration rotate placement identities out from under a paid copy.
pub(super) fn validate_renewal(
    world: &impl WorldReadOnly,
    record: &CapacityDeclarationRecord,
    declaration: &CapacityDeclarationV1,
) -> ResultOf<()> {
    let id = record.provider_id;
    let prefix = provider_prefix(id);
    let start: StatePath = prefix.parse().expect("fixed provider assignment prefix");
    let mut checked_identity = false;
    for (path, marker) in world.smart_contract_state().range(start..) {
        let Some(suffix) = path.as_ref().strip_prefix(&prefix) else {
            break;
        };
        if !checked_identity {
            let previous = world
                .capacity_declarations()
                .get(&id)
                .ok_or_else(|| pin_accounting_corruption("assignment has no declaration"))?;
            let previous =
                validate_stored_capacity_declaration(previous, &hex::encode(id.as_bytes()))?;
            if previous.stake.pool_id != declaration.stake.pool_id
                || failure_domain(&previous) != failure_domain(declaration)
            {
                return Err(invalid_parameter(
                    "active replicas require an unchanged stake pool and failure domain",
                ));
            }
            checked_identity = true;
        }
        let mut bytes = [0; 32];
        hex::decode_to_slice(suffix, &mut bytes)
            .map_err(|_| pin_accounting_corruption("invalid provider assignment key"))?;
        let order_id = ReplicationOrderId::new(bytes);
        let order = world
            .replication_orders()
            .get(&order_id)
            .ok_or_else(|| pin_accounting_corruption("missing provider assignment"))?;
        let pin = world
            .pin_manifests()
            .get(&order.manifest_digest)
            .ok_or_else(|| pin_accounting_corruption("missing assigned pin"))?;
        if !marker.is_empty()
            || order_id != order.order_id
            || !allocations(pin, order)?
                .contains(&(path.clone(), bytes_key(id, &pin.chunker.to_handle())))
        {
            return Err(pin_accounting_corruption("invalid provider assignment"));
        }
        if automatic_replication_profile_capacity_gib(
            record,
            pin,
            order.issued_epoch,
            pin.policy.retention_epoch,
        )?
        .is_none()
        {
            return Err(invalid_parameter(
                "renewal drops a required profile, class or retention interval",
            ));
        }
    }
    for commitment in &declaration.chunker_commitments {
        let used = reserved(world, id, &commitment.profile_id)?;
        if !fits(used, 0, commitment.committed_gib) {
            return Err(invalid_parameter(
                "capacity declaration is below active replica bytes",
            ));
        }
    }
    Ok(())
}

pub(super) fn fits(used: u64, additional: u64, committed_gib: u64) -> bool {
    u128::from(used) + u128::from(additional)
        <= u128::from(committed_gib) * u128::from(BYTES_PER_GIB)
}

pub(super) fn reserved(
    world: &impl WorldReadOnly,
    provider: ProviderId,
    profile: &str,
) -> ResultOf<u64> {
    read_bytes(
        world
            .smart_contract_state()
            .get(&bytes_key(provider, profile)),
    )
}

#[derive(Eq, PartialEq, Ord, PartialOrd)]
struct Candidate {
    rank: [u8; 32],
    id: ProviderId,
    owner: AccountId,
    signer: AccountId,
    pool: [u8; 32],
    domain: Option<String>,
}

/// Rotation must not let a single operator acknowledge two copies. Compare the
/// recorded identities, even if their current registry keys have been revoked.
fn validate_evidence<'a>(
    orders: impl IntoIterator<Item = &'a ReplicationOrderRecord>,
) -> ResultOf<()> {
    let mut identities = BTreeSet::new();
    for order in orders {
        let mut revision = 0;
        for completion in &order.provider_completions {
            let signed = &completion.completion_authority;
            if completion.assignment_revision < revision
                || !identities.insert(&signed.provider_owner)
                || (signed.completion_signer != signed.provider_owner
                    && !identities.insert(&signed.completion_signer))
            {
                return Err(invalid_parameter(
                    "replica evidence reuses an identity or regresses a revision",
                ));
            }
            revision = completion.assignment_revision;
        }
    }
    Ok(())
}

pub(super) fn validate_completion(
    world: &impl WorldReadOnly,
    pin: &PinManifestRecord,
    next: &ReplicationOrderRecord,
    payload: &ReplicationOrderV1,
) -> ResultOf<()> {
    if !enabled(world)? {
        return Ok(());
    }
    if next.order_id.is_auto() {
        return validate_evidence([next]);
    }
    if payload.target_replicas >= pin.policy.min_replicas || payload.recovery_ticket().is_none() {
        return Ok(());
    }
    let original = world
        .replication_orders()
        .get(&derive_sorafs_auto_replication_order_id_v1(&pin.digest))
        .ok_or_else(|| pin_accounting_corruption("recovery lost original placement"))?;
    let others = recovery::live(world, pin)?;
    validate_evidence(
        [original, next].into_iter().chain(
            others
                .into_iter()
                .filter(|order| order.order_id != next.order_id),
        ),
    )
}

fn independent_of_completions(item: &Candidate, order: &ReplicationOrderRecord) -> bool {
    order.provider_completions.iter().all(|evidence| {
        let prior = &evidence.completion_authority;
        evidence.provider_id == item.id
            || (item.owner != prior.provider_owner
                && item.signer != prior.provider_owner
                && item.owner != prior.completion_signer
                && item.signer != prior.completion_signer)
    })
}

fn independent(existing: &[Candidate], candidate: &Candidate) -> bool {
    existing.iter().all(|other| {
        [&other.owner, &other.signer]
            .into_iter()
            .all(|identity| identity != &candidate.owner && identity != &candidate.signer)
            && other.pool != candidate.pool
            && (candidate.domain.is_none() || candidate.domain != other.domain)
    })
}

fn failure_domain(payload: &CapacityDeclarationV1) -> Option<String> {
    payload
        .metadata
        .iter()
        .find(|entry| entry.key == "sorafs.failure_domain")
        .map(|entry| entry.value.trim().to_ascii_lowercase())
}

/// May this provider take on another paid copy? One in reserve default, or whose bond is
/// below its governed requirement, keeps the copies it holds and gets no new ones.
fn in_good_standing(world: &impl WorldReadOnly, id: ProviderId) -> ResultOf<bool> {
    if world
        .provider_credit_ledger()
        .get(&id)
        .is_some_and(|credit| credit.bonded < credit.required_bond)
    {
        return Ok(false);
    }
    Ok(
        super::super::sorafs_reserve::read_provider(world, id)?.is_none_or(|account| {
            account.lifecycle_stage
                != iroha_data_model::sorafs::reserve::ReserveLifecycleStage::Default
        }),
    )
}

/// Decides whether a provider's native admission is current. Every route a copy can arrive or be
/// served by refuses an unadmitted provider, so a slot given to one is paid for and never filled.
type Admission<'a> = &'a mut dyn FnMut(ProviderId) -> ResultOf<bool>;

/// Read admissions at the consensus time of the executing block. A node that cannot finish the
/// read defers its own attempt: rejecting the instruction would record a local shortage as a
/// ledger outcome that no other node reaches.
pub(super) fn executed_admission<'a>(
    tx: &'a StateTransaction<'_, '_>,
) -> impl FnMut(ProviderId) -> ResultOf<bool> + 'a {
    let mut admissions = ExecutedAdmissionsV1::new(tx.world(), pin_consensus_epoch(tx));
    move |id| {
        admissions.admits(id).map_err(|error| {
            if matches!(error, ProviderAdmissionErrorV1::Deferred) {
                tx.world
                    .record_execution_deferral(ivm::ExecutionDeferral::CanonicalHistoryCapacity);
            }
            unreadable_admission(id)
        })
    }
}

fn unreadable_admission(id: ProviderId) -> InstructionExecutionError {
    InstructionExecutionError::InvariantViolation(
        format!(
            "cannot read the native admission of provider {}",
            hex::encode(id.as_bytes())
        )
        .into(),
    )
}

/// A provider with the standing, authority and room for a copy it does not hold yet. The caller
/// also checks its admission, once it knows that this candidate would otherwise be chosen.
fn new_candidate(
    world: &impl WorldReadOnly,
    pin: &PinManifestRecord,
    issued: u64,
    id: ProviderId,
    declaration: &CapacityDeclarationRecord,
) -> ResultOf<Option<Candidate>> {
    if !in_good_standing(world, id)? {
        return Ok(None);
    }
    candidate(world, pin, issued, id, declaration, false)
}

fn candidate(
    world: &impl WorldReadOnly,
    pin: &PinManifestRecord,
    issued: u64,
    id: ProviderId,
    declaration: &CapacityDeclarationRecord,
    already_charged: bool,
) -> ResultOf<Option<Candidate>> {
    if declaration.provider_id != id {
        return Err(pin_accounting_corruption(
            "capacity declaration key mismatch",
        ));
    }
    let Some(owner) = world.provider_owners().get(&id) else {
        return Ok(None);
    };
    let Some(authority) = world.provider_ingest_completion_authorities().get(&id) else {
        return Ok(None);
    };
    if !authority.is_valid()
        || &authority.provider_owner != owner
        || !crate::query::provider_ingest_source::has_provider_completion_permission_v1(
            world,
            &authority.completion_signer,
            id,
        )
    {
        return Ok(None);
    }
    let Some(capacity) = automatic_replication_profile_capacity_gib(
        declaration,
        pin,
        issued,
        pin.policy.retention_epoch,
    )?
    else {
        return Ok(None);
    };
    let used = reserved(world, id, &pin.chunker.to_handle())?;
    if !fits(
        used,
        if already_charged {
            0
        } else {
            pin.content_length
        },
        capacity,
    ) {
        return Ok(None);
    }
    let payload = validate_stored_capacity_declaration(declaration, &hex::encode(id.as_bytes()))?;
    let domain = failure_domain(&payload);
    if domain.as_ref().is_some_and(String::is_empty) {
        return Ok(None);
    }
    let mut hash = blake3::Hasher::new_derive_key("iroha.sorafs.placement.v1");
    hash.update(pin.digest.as_bytes());
    hash.update(id.as_bytes());
    Ok(Some(Candidate {
        rank: *hash.finalize().as_bytes(),
        id,
        owner: owner.clone(),
        signer: authority.completion_signer.clone(),
        pool: payload.stake.pool_id,
        domain,
    }))
}

pub(super) fn select(
    tx: &StateTransaction<'_, '_>,
    pin: &PinManifestRecord,
    issued: u64,
) -> ResultOf<Vec<ProviderId>> {
    let world = tx.world();
    let mut admitted = executed_admission(tx);
    let mut candidates = Vec::new();
    for (id, declaration) in world.capacity_declarations().iter() {
        if let Some(candidate) = new_candidate(world, pin, issued, *id, declaration)? {
            candidates.push(candidate);
        }
    }
    candidates.sort_unstable();
    let required = usize::from(pin.policy.min_replicas);
    let mut selected = Vec::new();
    for item in candidates {
        if selected.len() == required {
            break;
        }
        // The rank order makes this the only point where an admission has to be decoded.
        if independent(&selected, &item) && admitted(item.id)? {
            selected.push(item);
        }
    }
    if selected.len() != required {
        return Err(invalid_parameter(format!(
            "automatic placement requires {required} admitted, independent providers covering full retention, found {}",
            selected.len()
        )));
    }
    let mut ids: Vec<_> = selected.into_iter().map(|candidate| candidate.id).collect();
    ids.sort_unstable();
    Ok(ids)
}

pub(super) fn revision_metadata(revision: u64) -> Vec<CapacityMetadataEntry> {
    if revision == 1 {
        return Vec::new();
    }
    vec![CapacityMetadataEntry {
        key: "sorafs.replacement_revision".into(),
        value: revision.to_string(),
    }]
}

/// Only outstanding slots may move. Retained evidence, the ingest deadline, and
/// the pinned content stay byte-for-byte unchanged across a replacement.
pub(super) fn replace(
    tx: &mut StateTransaction<'_, '_>,
    record: ReplicationOrderRecord,
    assignments: Vec<ReplicationAssignmentV1>,
    next_revision: u64,
) -> ResultOf<()> {
    // The certified archive observes one cut per block. A second revision
    // within this block would erase the intermediate assignment history.
    let initial = tx
        .world
        .replication_orders
        .get_before_block(&record.order_id)
        .map_or(1, |start| start.assignment_revision);
    if initial != record.assignment_revision {
        return Err(invalid_parameter(
            "only one automatic replacement per finalized block",
        ));
    }
    let world = tx.world();
    let now = pin_consensus_epoch(tx);
    if !record.status.is_pending() || now < record.issued_epoch || now > record.deadline_epoch {
        return Err(invalid_parameter(
            "automatic replacement requires an open ingest window",
        ));
    }
    let pin = world
        .pin_manifests()
        .get(&record.manifest_digest)
        .ok_or_else(|| pin_accounting_corruption("missing automatic pin"))?;
    let label = order_hex(&record.order_id);
    let mut payload = validate_stored_automatic_replication_order(pin, &record, &label)?;
    if assignments == payload.assignments
        || assignments.len() != payload.assignments.len()
        || !assignments
            .windows(2)
            .all(|pair| pair[0].provider_id < pair[1].provider_id)
    {
        return Err(invalid_parameter(
            "replacement must change the sorted, distinct automatic provider set without changing its size",
        ));
    }
    let previous: BTreeSet<_> = payload.assignments.iter().map(|a| a.provider_id).collect();
    payload.assignments = assignments;
    payload.metadata = revision_metadata(next_revision);
    payload
        .validate()
        .map_err(|e| invalid_parameter(format!("invalid automatic replacement: {e}")))?;
    let mut next = record.clone();
    next.assignment_revision = next_revision;
    next.canonical_order = norito::encode_canonical(&payload)
        .map_err(|e| invalid_parameter(format!("automatic replacement encoding failed: {e}")))?;
    // Validation also requires each already-completed provider to remain assigned.
    validate_stored_automatic_replication_order(pin, &next, &label)?;
    let mut selected = Vec::new();
    for slot in &payload.assignments {
        let id = ProviderId::new(slot.provider_id);
        let declaration = world
            .capacity_declarations()
            .get(&id)
            .ok_or_else(|| invalid_parameter("replacement provider has no declared capacity"))?;
        let retained = previous.contains(&slot.provider_id);
        let item = if let Some(ack) = record.provider_completion(id) {
            let payload =
                validate_stored_capacity_declaration(declaration, &hex::encode(id.as_bytes()))?;
            let owner = world
                .provider_owners()
                .get(&id)
                .ok_or_else(|| invalid_parameter("completed provider has no owner"))?;
            Candidate {
                rank: [0; 32],
                id,
                owner: owner.clone(),
                signer: ack.completed_by.clone(),
                pool: payload.stake.pool_id,
                domain: failure_domain(&payload),
            }
        } else {
            let item = if retained {
                candidate(world, pin, record.issued_epoch, id, declaration, true)?
            } else {
                new_candidate(world, pin, record.issued_epoch, id, declaration)?
            };
            let item = item.ok_or_else(|| {
                invalid_parameter("replacement lacks authorized capacity through retention")
            })?;
            if !retained && !executed_admission(tx)(id)? {
                return Err(invalid_parameter(
                    "replacement provider has no current native admission",
                ));
            }
            item
        };
        if !independent(&selected, &item) || !independent_of_completions(&item, &record) {
            return Err(invalid_parameter(
                "replacement violates replica independence",
            ));
        }
        selected.push(item);
    }
    let change = update(world, pin, Some(&record), Some(&next))?;
    change.apply(tx);
    tx.world.replication_orders.insert(record.order_id, next);
    Ok(())
}

#[test]
fn replica_independence_rejects_cross_role_identity_reuse() {
    use iroha_test_samples::{ALICE_ID, BOB_ID, CARPENTER_ID, SAMPLE_GENESIS_ACCOUNT_ID};

    let replica = |seed, owner, signer| Candidate {
        rank: [seed; 32],
        id: ProviderId::new([seed; 32]),
        owner,
        signer,
        pool: [seed; 32],
        domain: None,
    };
    let existing = [replica(1, ALICE_ID.clone(), BOB_ID.clone())];
    let disjoint = |owner, signer| independent(&existing, &replica(2, owner, signer));
    assert!(disjoint(
        CARPENTER_ID.clone(),
        SAMPLE_GENESIS_ACCOUNT_ID.clone()
    ));
    assert!(!disjoint(
        ALICE_ID.clone(),
        SAMPLE_GENESIS_ACCOUNT_ID.clone()
    ));
    assert!(!disjoint(BOB_ID.clone(), SAMPLE_GENESIS_ACCOUNT_ID.clone()));
    assert!(!disjoint(CARPENTER_ID.clone(), ALICE_ID.clone()));
    assert!(!disjoint(CARPENTER_ID.clone(), BOB_ID.clone()));
}
