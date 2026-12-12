//! Destructive reinitialization is authorized by a verified replacement, never a freeze.
//! Only a frozen replacement with an activation deadline can run this bounded worker.

use super::*;

pub(super) fn deadline(
    world: &(impl WorldReadOnly + ?Sized),
    network: SccpNetworkV1,
) -> Option<u64> {
    store::light_client_stride_index::get(world, &store::recovery_key(network)).copied()
}

pub(super) fn cancel(stx: &mut StateTransaction<'_, '_>, network: SccpNetworkV1) {
    store::light_client_stride_index::remove(stx, store::recovery_key(network));
    for checkpoints in [false, true] {
        store::light_client_stride_index::remove(
            stx,
            store::prune_cursor_key(network, checkpoints),
        );
    }
}

/// Decide whether to stage the replacement. No history is traversed in the governance action.
pub(super) fn prepare(
    stx: &mut StateTransaction<'_, '_>,
    replacement: &SccpLightClientV1,
    purge: SccpLcPurgeV1,
) -> Result<bool, Error> {
    let network = replacement.params.network;
    let world = &*stx.world;
    let previous = store::light_clients::get(world, &network);
    let marker = deadline(world, network);
    if marker.is_some_and(|until| until != 0) {
        return Err(refuse("light-client recovery already in progress"));
    }
    if purge == SccpLcPurgeV1::KeepStored {
        if previous.is_none_or(|old| {
            old.is_frozen() || old.params.checkpoint_stride != replacement.params.checkpoint_stride
        }) {
            return Err(refuse("a new checkpoint stride requires frozen recovery"));
        }
        return Ok(false);
    }
    let Some(previous) = previous else {
        let bounds = (network, 0)..=(network, u64::MAX);
        if marker.is_some()
            || [false, true].into_iter().any(|checkpoints| {
                store::light_client_stride_index::contains(
                    world,
                    &store::prune_cursor_key(network, checkpoints),
                )
            })
            || store::light_client_sets::range(world, bounds.clone())
                .next()
                .is_some()
            || store::light_client_checkpoints::range(world, bounds.clone())
                .next()
                .is_some()
            || store::light_client_stride_index::range(world, bounds)
                .next()
                .is_some()
        {
            return Err(refuse("orphaned light-client history"));
        }
        return Ok(false);
    };
    if !previous.is_frozen() {
        return Err(refuse("destructive replacement requires a frozen client"));
    }
    // Check before consuming even a completed cleanup authorization. Otherwise
    // the outgoing profile could immediately activate a same-stride replacement.
    if profile_pending(stx, network) {
        return Err(refuse(
            "wait for the pending light-client profile activation",
        ));
    }
    if marker == Some(0)
        && previous.params.checkpoint_stride == replacement.params.checkpoint_stride
    {
        // A previous authorized purge finished, but its replacement aged before release.
        // Its single remaining set can now be replaced in constant work. Pins and their
        // already rebuilt minima remain valid under this stride.
        let old = previous.head.latest_set_id;
        if store::light_client_sets::remove(stx, (network, old)).is_none() {
            return Err(refuse("missing expired replacement set"));
        }
        cancel(stx, network);
        return Ok(false);
    }
    cancel(stx, network);
    Ok(true)
}

/// Keep the verified replacement unusable until every old row is unreachable.
pub(super) fn stage(
    stx: &mut StateTransaction<'_, '_>,
    mut client: SccpLightClientV1,
    proposal_id: [u8; 32],
    until: u64,
) -> Result<(), Error> {
    if until <= stx.block_unix_timestamp_ms() {
        return Err(refuse(
            "replacement is outside its support or freshness window",
        ));
    }
    let network = client.params.network;
    let reason = SccpLcFreezeReasonV1::Parliament(SccpLcParliamentFreezeV1 { proposal_id });
    client.frozen = Some(reason);
    client.state_hash = state_hash(&client.params, &client.head, Some(&reason));
    store::light_clients::insert(stx, network, client)?;
    store::light_client_stride_index::insert(stx, store::recovery_key(network), until)?;
    stx.world.emit_events(Some(SccpEvent::LightClientFrozen(
        SccpLightClientFrozenV1 { network, reason },
    )));
    Ok(())
}

pub(super) fn activate(
    stx: &mut StateTransaction<'_, '_>,
    mut client: SccpLightClientV1,
    proposal_id: [u8; 32],
) {
    let network = client.params.network;
    client.frozen = None;
    client.state_hash = state_hash(&client.params, &client.head, None);
    store::light_clients::insert(stx, network, client)
        .expect("a verified replacement is canonical");
    stx.world
        .emit_events(Some(SccpEvent::LightClientInitialized(
            SccpLightClientInitializedV1 {
                network,
                latest_set_id: client.head.latest_set_id,
                latest_finalized: client.head.latest_finalized,
                state_hash: client.state_hash,
                proposal_id,
            },
        )));
}

enum Discard {
    Set(u64),
    Stride(u64),
}

/// Exclude the one authenticated replacement set, including at zero and u64::MAX.
fn next_discard(
    world: &impl WorldReadOnly,
    network: SccpNetworkV1,
    protected: u64,
) -> Option<Discard> {
    use std::ops::Bound::{Excluded, Included};
    let key = (network, protected);
    store::light_client_sets::range(world, (network, 0)..key)
        .next()
        .or_else(|| {
            store::light_client_sets::range(world, (Excluded(key), Included((network, u64::MAX))))
                .next()
        })
        .map(|((_, id), _)| Discard::Set(*id))
        .or_else(|| {
            store::light_client_stride_index::range(world, (network, 0)..=(network, u64::MAX))
                .next()
                .map(|((_, id), _)| Discard::Stride(*id))
        })
}

/// A nonempty checkpoint cursor means all old sets and stride rows have already
/// been discarded. Rebuild each surviving bucket in the same pass over the pins.
pub(super) fn step(
    stx: &mut StateTransaction<'_, '_>,
    network: SccpNetworkV1,
    client: SccpLightClientV1,
    until: u64,
    visits: usize,
) -> usize {
    use std::ops::Bound::{Excluded, Included};
    if visits == 0 {
        return 0;
    }
    let Some(SccpLcFreezeReasonV1::Parliament(approval)) = client.frozen else {
        return 0;
    };
    let key = store::prune_cursor_key(network, true);
    let mut cursor = store::light_client_stride_index::get(&*stx.world, &key).copied();
    let mut deleted = 0;
    for _ in 0..visits {
        if cursor.is_none()
            && let Some(old) = next_discard(&*stx.world, network, client.head.latest_set_id)
        {
            let removed = match old {
                Discard::Set(id) => store::light_client_sets::remove(stx, (network, id)).is_some(),
                Discard::Stride(id) => {
                    store::light_client_stride_index::remove(stx, (network, id)).is_some()
                }
            };
            if !removed {
                // The enclosing block hook propagates the original storage refusal.
                return deleted;
            }
            deleted += 1;
            continue;
        }
        let end = cursor.map_or(Included((network, u64::MAX)), |id| Excluded((network, id)));
        let next =
            store::light_client_checkpoints::range(&*stx.world, (Included((network, 0)), end))
                .next_back()
                .map(|((_, id), checkpoint)| (*id, checkpoint.origin));
        if let Some((height, origin)) = next {
            if origin == SccpLcCheckpointOriginV1::Parliament {
                index_checkpoint(stx, network, height, client.params.checkpoint_stride)
                    .expect("an external checkpoint stride is canonical");
            } else {
                store::light_client_checkpoints::remove(stx, (network, height));
                deleted += 1;
            }
            if height != 0 {
                cursor = Some(height);
                continue;
            }
        }
        cancel(stx, network);
        if stx.block_unix_timestamp_ms() < until {
            activate(stx, client, approval.proposal_id);
        } else {
            store::light_client_stride_index::insert(stx, store::recovery_key(network), 0)
                .expect("finished, expired recovery marker is canonical");
        }
        return deleted;
    }
    if let Some(id) = cursor {
        store::light_client_stride_index::insert(stx, key, id)
            .expect("a nonzero checkpoint cursor is canonical");
    }
    deleted
}
