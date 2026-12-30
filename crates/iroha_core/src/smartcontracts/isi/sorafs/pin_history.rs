//! Recycle retired pin leaves only after their digest-bound prepaid deadline.
//!
//! Under the reliability selection, each block visits a bounded slice of the
//! existing retired-status index. Deleting a terminal automatic order is safe
//! only after the archive could have observed it in a previous committed cut.
//! An old digest cannot be admitted again because its retention epoch is part
//! of the canonical manifest and admission requires a strictly future expiry.

use super::*;
use crate::state::WorldReadOnly;

const CURSOR: &str = "sorafs_pin_accounting_v1/recycle_cursor";
pub(super) const VISITS_PER_BLOCK: usize = 16;

fn cursor_key() -> StatePath {
    StatePath::from_str(CURSOR).expect("fixed pin recycling cursor key")
}

fn read_cursor(
    world: &impl WorldReadOnly,
) -> Result<Option<ManifestDigest>, InstructionExecutionError> {
    let Some(bytes) = world.smart_contract_state().get(&cursor_key()) else {
        return Ok(None);
    };
    let digest = decode_pin_accounting_state::<ManifestDigest>(bytes, "recycling cursor")?;
    if digest.as_bytes() == &[0; 32]
        || !world
            .pin_manifests()
            .get(&digest)
            .is_some_and(|pin| pin.digest == digest && matches!(pin.status, PinStatus::Retired(_)))
        || !world
            .smart_contract_state()
            .get(&pin_status_index_key(&PinStatus::Retired(0), &digest))
            .is_some_and(Vec::is_empty)
    {
        return Err(pin_accounting_corruption(
            "invalid retired pin recycling cursor",
        ));
    }
    Ok(Some(digest))
}

/// The cursor names the first unvisited retired pin, never a removed row.
pub(super) fn validate_cursor(world: &impl WorldReadOnly) -> Result<(), String> {
    if read_cursor(world)
        .map_err(|error| error.to_string())?
        .is_some()
        && !reliability::enabled(world).map_err(|error| error.to_string())?
    {
        return Err("pin recycling cursor predates the reliability selection".into());
    }
    Ok(())
}

/// Verify counts and parent edges once on activation or restore. During normal
/// execution each change maintains these indices in the same transaction.
pub(super) fn validate_history(
    world: &impl WorldReadOnly,
) -> Result<(), InstructionExecutionError> {
    let mut children = std::collections::BTreeMap::<ManifestDigest, u32>::new();
    let mut usage = std::collections::BTreeMap::<StatePath, PinResourceUsage>::new();
    let mut total = PinResourceUsage::default();
    let mut live = 0usize;
    for (digest, pin) in world.pin_manifests().iter() {
        let lineage = read_pin_lineage(world, digest)?
            .ok_or_else(|| pin_accounting_corruption("missing retained pin lineage"))?;
        let expected_depth = match pin.successor_of {
            Some(parent) => {
                let count = children.entry(parent).or_default();
                *count = count
                    .checked_add(1)
                    .ok_or_else(|| pin_accounting_corruption("retained child count overflow"))?;
                let predecessor = world
                    .pin_manifests()
                    .get(&parent)
                    .ok_or_else(|| pin_accounting_corruption("missing retained predecessor"))?;
                if predecessor.approved_epoch.is_none() {
                    return Err(pin_accounting_corruption("unapproved retained predecessor"));
                }
                read_pin_lineage(world, &parent)?
                    .and_then(|summary| summary.checked_child())
                    .ok_or_else(|| pin_accounting_corruption("invalid predecessor depth"))?
                    .depth
            }
            None => 0,
        };
        if pin.digest != *digest || digest.as_bytes() == &[0; 32] || lineage.depth != expected_depth
        {
            return Err(pin_accounting_corruption(
                "retained pin identity or lineage mismatch",
            ));
        }
        validate_pin_status_index_marker(world, digest, &pin.status)
            .map_err(|error| pin_accounting_corruption(error.to_string()))?;
        let bytes = if pin_record_has_live_content_charge(pin) {
            let expiry = pin_expiry_key(pin.policy.retention_epoch, digest);
            if !world
                .smart_contract_state()
                .get(&expiry)
                .is_some_and(Vec::is_empty)
            {
                return Err(pin_accounting_corruption(
                    "missing or malformed live pin expiry",
                ));
            }
            live += 1;
            pin.content_length
        } else {
            0
        };
        total = total
            .checked_charge(bytes)
            .ok_or_else(|| pin_accounting_corruption("retained global usage overflow"))?;
        let authority = usage
            .entry(pin_authority_usage_key(&pin.submitted_by)?)
            .or_default();
        *authority = authority
            .checked_charge(bytes)
            .ok_or_else(|| pin_accounting_corruption("retained authority usage overflow"))?;
    }
    for (digest, _) in world.pin_manifests().iter() {
        let count = children.get(digest).copied().unwrap_or_default();
        if !read_pin_lineage(world, digest)?
            .is_some_and(|lineage| lineage.direct_successor_count == count)
        {
            return Err(pin_accounting_corruption(
                "retained successor charge mismatch",
            ));
        }
    }
    if read_pin_usage(world, pin_global_usage_key(), "global usage")?.unwrap_or_default() != total {
        return Err(pin_accounting_corruption(
            "retained global pin usage mismatch",
        ));
    }
    // Proving every expected row alone would allow a dangling marker to halt
    // a later block when the bounded cursor eventually encounters that row.
    let retained = usize::try_from(total.manifest_count)
        .map_err(|_| pin_accounting_corruption("retained manifest count is unrepresentable"))?;
    for (prefix, expected) in [
        (PIN_AUTHORITY_USAGE_STATE_KEY_PREFIX_V1, usage.len()),
        (PIN_LINEAGE_STATE_KEY_PREFIX_V1, retained),
        (PIN_STATUS_INDEX_STATE_KEY_PREFIX_V1, retained),
        (PIN_EXPIRY_STATE_KEY_PREFIX_V1, live),
    ] {
        let start = StatePath::from_str(prefix).expect("fixed pin accounting prefix");
        let actual = world
            .smart_contract_state()
            .range(start..)
            .take_while(|(key, _)| key.as_ref().starts_with(prefix))
            .take(expected.saturating_add(1))
            .count();
        if actual != expected {
            return Err(pin_accounting_corruption(
                "unexpected pin accounting row count",
            ));
        }
    }
    for (key, expected) in usage {
        if read_pin_usage(world, &key, "authority usage")? != Some(expected) {
            return Err(pin_accounting_corruption(
                "retained authority pin usage mismatch",
            ));
        }
    }
    Ok(())
}

/// Advance the cursor even across blocked rows. Run before the current block's
/// expiry transitions so the previous certified cut always contains a terminal order.
pub(super) fn recycle(
    tx: &mut StateTransaction<'_, '_>,
    now: u64,
) -> Result<bool, InstructionExecutionError> {
    if !reliability::enabled(tx.world())? {
        return Ok(false);
    }
    let prefix = pin_status_index_prefix("retired")?;
    let cursor = read_cursor(tx.world())?;
    let start = cursor.map_or_else(
        || prefix.clone(),
        |digest| pin_status_index_key(&PinStatus::Retired(0), &digest),
    );
    let mut batch = Vec::with_capacity(VISITS_PER_BLOCK);
    let mut next = None;
    for (key, marker) in tx.world.smart_contract_state.range(start..) {
        if !key.as_ref().starts_with(prefix.as_ref()) {
            break;
        }
        if !marker.is_empty() {
            return Err(pin_accounting_corruption("nonempty retired pin marker"));
        }
        let digest = parse_pin_status_index_digest(key, PinStatusKindV1::Retired)
            .map_err(|error| pin_accounting_corruption(error.to_string()))?;
        if batch.len() == VISITS_PER_BLOCK {
            next = Some(digest);
            break;
        }
        batch.push(digest);
    }
    let mut changed = cursor != next;
    for digest in batch {
        changed |= reclaim_leaf(tx, digest, now)?;
    }
    if let Some(digest) = next {
        let bytes = encode_pin_accounting_state(&digest, "recycling cursor")?;
        tx.world.smart_contract_state.insert(cursor_key(), bytes);
    } else if cursor.is_some() {
        tx.world.smart_contract_state.remove(cursor_key());
    }
    Ok(changed)
}

fn released_usage(
    world: &impl WorldReadOnly,
    key: &StatePath,
) -> Result<PinResourceUsage, InstructionExecutionError> {
    let mut usage = read_pin_usage(world, key, "retained pin usage")?
        .ok_or_else(|| pin_accounting_corruption("missing retained pin usage"))?;
    usage.manifest_count = usage
        .manifest_count
        .checked_sub(1)
        .ok_or_else(|| pin_accounting_corruption("retained pin count underflow"))?;
    if usage.manifest_count == 0 && usage.content_bytes != 0 {
        return Err(pin_accounting_corruption(
            "last retired pin still charges live bytes",
        ));
    }
    Ok(usage)
}

fn reclaim_leaf(
    tx: &mut StateTransaction<'_, '_>,
    digest: ManifestDigest,
    now: u64,
) -> Result<bool, InstructionExecutionError> {
    let world = tx.world();
    let pin = world
        .pin_manifests()
        .get(&digest)
        .ok_or_else(|| pin_accounting_corruption("retired pin marker has no manifest"))?;
    if pin.digest != digest || !matches!(pin.status, PinStatus::Retired(epoch) if epoch <= now) {
        return Err(pin_accounting_corruption(
            "retired pin marker disagrees with manifest",
        ));
    }
    let lineage = read_pin_lineage(world, &digest)?
        .ok_or_else(|| pin_accounting_corruption("missing retired pin lineage"))?;
    if now < pin.policy.retention_epoch
        || lineage.direct_successor_count != 0
        || reliability::has_manual_order(world, &digest)
        || world.musubi_locations_by_pin().get(&digest).is_some()
        || pin.alias.as_ref().is_some_and(|alias| {
            world
                .manifest_aliases()
                .get(&ManifestAliasId::from(alias))
                .is_some_and(|binding| binding.targets_manifest(&digest))
        })
    {
        return Ok(false);
    }
    let order_id = derive_sorafs_auto_replication_order_id_v1(&digest);
    if world
        .musubi_locations_by_replication_order()
        .get(&order_id)
        .is_some()
    {
        return Ok(false);
    }
    let approval = validate_stored_pin_approval_history(pin, &manifest_hex(&digest))?;
    let order = world.replication_orders().get(&order_id);
    match (approval, order) {
        (None, None) => {}
        (Some(_), Some(record)) if !record.status.is_pending() => {
            validate_stored_automatic_replication_order(pin, record, &order_hex(&order_id))?;
        }
        _ => {
            return Err(pin_accounting_corruption(
                "retired pin has inconsistent automatic order",
            ));
        }
    }
    let mut change = PinAccountingMutation {
        writes: Vec::new(),
        removals: vec![
            pin_lineage_key(&digest),
            pin_status_index_key(&pin.status, &digest),
        ],
    };
    if let Some(parent) = pin.successor_of {
        let mut summary = read_pin_lineage(world, &parent)?
            .ok_or_else(|| pin_accounting_corruption("missing retained predecessor"))?;
        summary.direct_successor_count = summary
            .direct_successor_count
            .checked_sub(1)
            .ok_or_else(|| pin_accounting_corruption("predecessor child count underflow"))?;
        change.writes.push((
            pin_lineage_key(&parent),
            encode_pin_accounting_state(&summary, "pin lineage")?,
        ));
    }
    let global = released_usage(world, pin_global_usage_key())?;
    change.writes.push((
        pin_global_usage_key().clone(),
        encode_pin_accounting_state(&global, "global pin usage")?,
    ));
    let key = pin_authority_usage_key(&pin.submitted_by)?;
    let authority = released_usage(world, &key)?;
    if authority.manifest_count == 0 {
        change.removals.push(key);
    } else {
        change.writes.push((
            key,
            encode_pin_accounting_state(&authority, "authority pin usage")?,
        ));
    }
    if order.is_some() {
        tx.world.replication_orders.remove(order_id);
    }
    tx.world.pin_manifests.remove(digest);
    change.apply(tx);
    Ok(true)
}
