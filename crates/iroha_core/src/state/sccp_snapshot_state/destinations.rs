//! Permanent deployment reservations in the current and predecessor images (§4.14).

use super::*;
use iroha_data_model::{
    NetworkId,
    sccp::{control::SCCP_FIRST_CONTROL_NONCE_V1, registry::SccpRouteActivationV1},
};
use iroha_sccp::v1::control::{ControlLeafV1, TRACK_FAST_PAUSE, control_leaf};

type Reservation<'a> = (SccpNetworkV1, u32, bool, &'a [u8; 32]);
type ControlKey = (SccpNetworkV1, u32, u64);

/// Registration allocates the next revision even after RemoveStaged. A route
/// may have holes, but its permanent index must still contain the whole prefix.
/// Validate in work bounded by the number of rows, never by the supplied ids.
pub(super) fn validate(
    routes: &mut Storage<SccpNetworkV1, SccpRouteV1>,
    words: &mut Storage<[u8; 32], (SccpNetworkV1, u32)>,
    controls: &mut Storage<ControlKey, SccpControlRecordV1>,
    network_id: &NetworkId,
    budget: &AllocationBudget,
) -> Result<(), SccpRestoreError> {
    let mismatch = || {
        invalid(
            "sccp_destination_words",
            "inconsistent permanent deployment reservation",
        )
    };
    let routes = routes.history();
    let words = words.history();
    let current = words.current();
    for (word, old) in words.iter_before_block() {
        if current.get(word) != Some(old) || routes.get_before_block(&old.0).is_none() {
            return Err(mismatch().into());
        }
    }
    let mut entries = index_buffer::<Reservation>(current.len(), budget)?;
    for (word, &(network, id)) in current.iter() {
        if !network.is_external()
            || *word == [0; 32]
            || (!network.is_ton() && word[..12] != [0; 12])
            || routes.current().get(&network).is_none()
        {
            return Err(mismatch().into());
        }
        entries.push_reserved((network, id, words.get_before_block(word).is_some(), word));
    }
    entries.as_mut_slice().sort_unstable();
    let mut last = None;
    for &(network, id, prior, _) in entries.as_slice() {
        // The old reservations must themselves be a prefix. A new entry
        // cannot fill a hole in the original sequence.
        let (previous, old) = last
            .filter(|(n, _, _)| *n == network)
            .map_or((0_u32, true), |(_, id, old)| (id, old));
        if previous.checked_add(1) != Some(id) || (prior && !old) {
            return Err(mismatch().into());
        }
        last = Some((network, id, prior));
    }
    for (&network, route) in routes.iter_before_block() {
        for (&id, revision) in &route.revisions {
            if words.get_before_block(&revision.destination_word) != Some(&(network, id)) {
                return Err(mismatch().into());
            }
        }
    }
    for (&network, route) in routes.current().iter() {
        let previous = routes.get_before_block(&network);
        for (&id, revision) in &route.revisions {
            let word = &revision.destination_word;
            if current.get(word) != Some(&(network, id))
                || (words.get_before_block(word).is_some()
                    && previous.is_none_or(|r| !r.revisions.contains_key(&id)))
            {
                return Err(mismatch().into());
            }
        }
    }
    validate_controls(&routes, entries.as_slice(), controls, network_id)
}

/// Merge the permanent reservations with controls in nonce order. A staged
/// revision can receive Parliament controls and then be removed. Its word
/// remains authoritative even though its deployment record is gone.
fn validate_controls(
    routes: &mv::storage::History<'_, SccpNetworkV1, SccpRouteV1>,
    reservations: &[Reservation<'_>],
    controls: &mut Storage<ControlKey, SccpControlRecordV1>,
    network_id: &NetworkId,
) -> Result<(), SccpRestoreError> {
    let mismatch = || {
        invalid(
            "sccp_control_messages",
            "control history differs from the deployment, nonce or pause state",
        )
    };
    let controls = controls.history();
    if !history::retained(&controls) {
        return Err(mismatch().into());
    }
    let mut rows = controls.current().iter().peekable();
    for &(network, id, reserved_before, word) in reservations {
        let prior = routes
            .get_before_block(&network)
            .and_then(|r| r.revisions.get(&id));
        let current = routes
            .current()
            .get(&network)
            .and_then(|r| r.revisions.get(&id));
        let mut previous_position = None;
        let mut next = SCCP_FIRST_CONTROL_NONCE_V1;
        let mut paused = false;
        let mut parent = (next, paused);
        while let Some((key, row)) = rows.next_if(|(key, _)| (key.0, key.1) == (network, id)) {
            let position = (row.height, row.commitment_index);
            let existed = history::existed(&controls, key);
            let fields = ControlLeafV1 {
                route_revision: id,
                control_nonce: key.2,
                track: row.track,
                parliament_paused: u8::from(row.parliament_paused),
                fast_pause_until_ms: row.fast_pause_until_ms,
                certificate_id: row.certificate_id,
                effect_hash: row.effect_hash,
            };
            if key.2 != next
                || current
                    .or(prior)
                    .is_some_and(|r| row.height < r.registered_at_height)
                || previous_position.is_some_and(|earlier| earlier >= position)
                || (existed && (!reserved_before || parent.0 != next))
                || (!existed
                    && reserved_before
                    && prior.is_none_or(|r| r.activation == SccpRouteActivationV1::Retired))
                || (row.track == TRACK_FAST_PAUSE
                    && (row.parliament_paused != paused
                        || current.is_none_or(|r| !r.ever_activated)
                        || (existed && prior.is_none_or(|r| !r.ever_activated))))
                || control_leaf(network_id.as_bytes(), network, word, &fields).ok()
                    != Some(row.leaf)
            {
                return Err(mismatch().into());
            }
            previous_position = Some(position);
            next = next.checked_add(1).ok_or_else(mismatch)?;
            paused = row.parliament_paused;
            if existed {
                parent = (next, paused);
            }
        }
        if prior.is_some_and(|r| (r.next_control_nonce, r.destination_paused) != parent)
            || current
                .is_some_and(|r| (r.next_control_nonce, r.destination_paused) != (next, paused))
        {
            return Err(mismatch().into());
        }
    }
    if rows.next().is_some() {
        return Err(mismatch().into());
    }
    Ok(())
}
