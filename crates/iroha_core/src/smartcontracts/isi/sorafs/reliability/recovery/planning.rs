//! Read-only supplemental replication planning on one certified ledger view.
use super::*;
use iroha_data_model::isi::sorafs::IssueReplicationOrder;

/// Prepare an unsigned, single-copy order for a failed or escalated repair.
///
/// Pass the world and finalized ledger timestamp from the same certified view.
/// The planner requires a currently authorized issuer, at least one eligible
/// surviving source and an independent spare. Original providers whose loss
/// was established by an issued recovery remain excluded after its expiry.
/// The order uses the original SLA with the ingest window shortened if needed
/// to end before retention.
///
/// This neither reserves capacity nor signs or submits a transaction. Issuance
/// rechecks the ledger conditions. Native source reads separately authenticate
/// provider admissions, endpoints and authority on their current certified cut.
///
/// # Errors
/// Returns an error if the selection, grant, ticket, placement, remaining
/// lifetime or available providers cannot support this recovery.
pub fn plan_replication_recovery(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    ticket_id: &str,
    now_unix_ms: u64,
) -> Result<IssueReplicationOrder, InstructionExecutionError> {
    let target = recovery_target(world, authority, ticket_id, now_unix_ms)?;
    plan_for_target(world, authority, target, now_unix_ms)
}

/// Prepare an unsigned first replacement for the exact loss discovered by the daemon.
///
/// Pass the world and time from one certified view. Only the original failure
/// or escalation time counts toward the operator's inclusive start. An appeal
/// cannot make an older failure eligible. The caller separately enforces the
/// authorization deadline and journals the signed operation before submission.
///
/// # Errors
/// Rejects a zero start, a mismatched or older loss, and every original slot
/// with an issued replacement, including an expired one. All checks from
/// [`plan_replication_recovery`] also apply.
pub fn plan_automatic_replication_recovery(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    ticket_id: &str,
    manifest: [u8; 32],
    original_provider: [u8; 32],
    valid_from_unix_ms: u64,
    now_unix_ms: u64,
) -> Result<IssueReplicationOrder, InstructionExecutionError> {
    if valid_from_unix_ms == 0 || valid_from_unix_ms > now_unix_ms {
        return Err(invalid_parameter(
            "inactive automatic recovery authorization",
        ));
    }
    let target = recovery_target(world, authority, ticket_id, now_unix_ms)?;
    if target.digest.as_bytes() != &manifest
        || target.original_provider.as_bytes() != &original_provider
        || target.terminal_unix_ms < valid_from_unix_ms
    {
        return Err(invalid_parameter(
            "automatic recovery requires the exact authorized loss and terminal time",
        ));
    }
    if recorded_loss(world, &target.digest, original_provider)? {
        return Err(invalid_parameter(
            "automatic recovery cannot retry a previously replaced original copy",
        ));
    }
    plan_for_target(world, authority, target, now_unix_ms)
}

struct RecoveryTarget {
    ticket_id: String,
    digest: ManifestDigest,
    original_provider: ProviderId,
    terminal_unix_ms: u64,
}

fn recovery_target(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    ticket_id: &str,
    now_unix_ms: u64,
) -> ResultOf<RecoveryTarget> {
    if !enabled(world)?
        || !has_sorafs_permission(world, authority, "CanIssueSorafsReplicationOrder")
    {
        return Err(invalid_parameter(
            "recovery planning requires the selected reliability rules and CanIssueSorafsReplicationOrder",
        ));
    }
    let task = read_repair_task(world, ticket_id)?
        .ok_or_else(|| invalid_parameter("recovery requires a finalized repair ticket"))?;
    let terminal = task
        .terminal_outcome
        .filter(|outcome| {
            task.updated_at_unix_ms <= now_unix_ms
                && matches!(
                    outcome.kind,
                    RepairLedgerTerminalKindV1::Failed(_)
                        | RepairLedgerTerminalKindV1::Escalated(_)
                )
        })
        .ok_or_else(|| invalid_parameter("recovery requires a finalized failure or escalation"))?;
    Ok(RecoveryTarget {
        ticket_id: task.ticket_id,
        digest: ManifestDigest::new(task.manifest_digest),
        original_provider: ProviderId::new(task.provider_id),
        terminal_unix_ms: terminal.finalized_at_unix_ms,
    })
}

fn plan_for_target(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    target: RecoveryTarget,
    now_unix_ms: u64,
) -> ResultOf<IssueReplicationOrder> {
    let digest = target.digest;
    let pin = world
        .pin_manifests()
        .get(&digest)
        .ok_or_else(|| invalid_parameter("recovery requires a retained pin"))?;
    let issued = now_unix_ms / 1_000;
    if pin.digest != digest
        || pin.policy.min_replicas <= 1
        || !matches!(pin.status, PinStatus::Approved(epoch) if epoch <= issued)
    {
        return Err(invalid_parameter(
            "recovery requires an approved replicated pin",
        ));
    }
    let id = ReplicationOrderId::new(ReplicationOrderV1::recovery_id(
        digest.as_bytes(),
        &target.ticket_id,
    ));
    if world.replication_orders().get(&id).is_some()
        || world
            .musubi_locations_by_replication_order()
            .get(&id)
            .is_some()
    {
        return Err(invalid_parameter(
            "the recovery order identity is already in use",
        ));
    }
    let original_id = derive_sorafs_auto_replication_order_id_v1(&digest);
    let original = world
        .replication_orders()
        .get(&original_id)
        .ok_or_else(|| invalid_parameter("recovery requires the original placement"))?;
    let mut order =
        validate_stored_automatic_replication_order(pin, original, &order_hex(&original_id))?;
    if !matches!(original.status, ReplicationOrderStatus::Completed(_))
        || original
            .provider_completion(target.original_provider)
            .is_none()
    {
        return Err(invalid_parameter(
            "recovery requires a previously completed original copy",
        ));
    }
    set_recovery_window(&mut order, issued, pin.policy.retention_epoch)?;
    let existing = live(world, pin)?;
    if existing.len() >= usize::from(pin.policy.min_replicas) {
        return Err(invalid_parameter(
            "all supplemental recovery slots are in use",
        ));
    }
    let spare = select_spare(world, pin, original, &order, &existing)?;
    order.order_id = *id.as_bytes();
    order.target_replicas = 1;
    order.assignments = vec![ReplicationAssignmentV1 {
        provider_id: *spare.as_bytes(),
        slice_gib: automatic_replication_slice_gib(pin.content_length)?,
        lane: None,
    }];
    order.metadata = vec![CapacityMetadataEntry {
        key: "sorafs.repair_ticket".into(),
        value: target.ticket_id,
    }];
    order
        .validate()
        .map_err(|err| invalid_parameter(format!("invalid recovery order: {err}")))?;
    // Rerun the exact issuance checks for the winner, including immutable
    // original receipts, overlapping recoveries and retained identities.
    let sources = surviving_sources(world, pin, &order, existing, false)?;
    require_survivor(world, pin, issued, sources)?;
    prepare_instruction(world, pin, authority, &order)
}

fn set_recovery_window(
    order: &mut ReplicationOrderV1,
    issued: u64,
    retention: u64,
) -> ResultOf<()> {
    order.issued_at = issued;
    order.deadline_at = issued
        .saturating_add(u64::from(order.sla.ingest_deadline_secs))
        .min(retention.saturating_sub(1));
    if order.deadline_at <= issued {
        return Err(invalid_parameter("recovery has no remaining ingest window"));
    }
    order.sla.ingest_deadline_secs = u32::try_from(order.deadline_at - issued)
        .map_err(|_| invalid_parameter("invalid recovery ingest window"))?;
    Ok(())
}

// One streaming pass over providers. The only retained comparisons are the
// original slots and at most one live supplemental slot per original.
fn select_spare(
    world: &impl WorldReadOnly,
    pin: &PinManifestRecord,
    original: &ReplicationOrderRecord,
    order: &ReplicationOrderV1,
    existing: &[&ReplicationOrderRecord],
) -> ResultOf<ProviderId> {
    let mut excluded = Vec::new();
    for slot in &order.assignments {
        excluded.push(retained_candidate(
            world,
            ProviderId::new(slot.provider_id),
        )?);
    }
    for other in existing {
        let payload = payload(pin, other)?
            .ok_or_else(|| pin_accounting_corruption("missing recovery payload"))?;
        excluded.push(retained_candidate(
            world,
            ProviderId::new(payload.assignments[0].provider_id),
        )?);
    }
    let mut best: Option<Candidate> = None;
    for (id, declaration) in world.capacity_declarations().iter() {
        if excluded.iter().any(|slot| slot.id == *id) {
            continue;
        }
        let Some(item) = candidate(world, pin, order.issued_at, *id, declaration, false)? else {
            continue;
        };
        if best.as_ref().is_none_or(|prior| &item < prior)
            && independent(&excluded, &item)
            && independent_of_completions(&item, original)
            && existing
                .iter()
                .all(|other| independent_of_completions(&item, other))
        {
            best = Some(item);
        }
    }
    best.map(|item| item.id)
        .ok_or_else(|| invalid_parameter("no eligible independent recovery spare"))
}

fn require_survivor(
    world: &impl WorldReadOnly,
    pin: &PinManifestRecord,
    issued: u64,
    sources: BTreeSet<[u8; 32]>,
) -> ResultOf<()> {
    for source in sources {
        let id = ProviderId::new(source);
        if let Some(declaration) = world.capacity_declarations().get(&id)
            && candidate(world, pin, issued, id, declaration, true)?.is_some()
        {
            return Ok(());
        }
    }
    Err(invalid_parameter(
        "no eligible completed recovery source remains",
    ))
}

fn prepare_instruction(
    world: &impl WorldReadOnly,
    pin: &PinManifestRecord,
    authority: &AccountId,
    order: &ReplicationOrderV1,
) -> ResultOf<IssueReplicationOrder> {
    let record = ReplicationOrderRecord {
        order_id: ReplicationOrderId::new(order.order_id),
        manifest_digest: pin.digest,
        manifest_root_cid: pin.root_cid,
        musubi_archive: None,
        issued_by: authority.clone(),
        issued_epoch: order.issued_at,
        deadline_epoch: order.deadline_at,
        canonical_order: norito::encode_canonical(order)
            .map_err(|err| invalid_parameter(format!("failed to encode recovery order: {err}")))?,
        assignment_revision: 1,
        provider_completions: Vec::new(),
        status: ReplicationOrderStatus::Pending,
    };
    // Stage the same checked counters and identity markers as issuance, then
    // discard the mutation. The chosen spare remains unreserved until commit.
    update(world, pin, None, Some(&record))?;
    Ok(IssueReplicationOrder::new(
        record.order_id,
        record.canonical_order,
        record.issued_epoch,
        record.deadline_epoch,
    ))
}
