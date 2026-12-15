//! Permanent deployment reservations in the current and predecessor images (§4.14).

use super::*;

/// Registration allocates the next revision even after RemoveStaged. A route
/// may have holes, but its permanent index must still contain the whole prefix.
/// Validate in work bounded by the number of rows, never by the supplied ids.
pub(super) fn validate(
    routes: &mut Storage<SccpNetworkV1, SccpRouteV1>,
    words: &mut Storage<[u8; 32], (SccpNetworkV1, u32)>,
    budget: &AllocationBudget,
) -> Result<(), SccpRestoreError> {
    type Reservation = (SccpNetworkV1, u32, bool);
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
        entries.push_reserved((network, id, words.get_before_block(word).is_some()));
    }
    entries.as_mut_slice().sort_unstable();
    let mut last = None;
    for &(network, id, prior) in entries.as_slice() {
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
    Ok(())
}
