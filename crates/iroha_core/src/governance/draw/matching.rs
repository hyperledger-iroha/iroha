//! Capacity-constrained matching of Parliament invitations in beacon rank order.

use std::collections::{BTreeSet, VecDeque};

/// Add one invitation along the first shortest alternating path. A citizen's load
/// counts all of their primary seats and reservations across the simultaneous draw.
pub(super) fn augment_alternate_matching(
    root_body: usize,
    ranked_indices: &[Vec<usize>],
    primary_indices: &[BTreeSet<usize>],
    assignment_cap: usize,
    total_loads: &mut [usize],
    matching: &mut [BTreeSet<usize>],
) -> bool {
    let mut body = root_body;
    let mut queue = VecDeque::new();
    // For each reached body, remember which earlier body can take which reservation.
    let mut parents: Vec<Option<(usize, usize)>> = Vec::new();
    loop {
        // Among free neighbors minimize (load, rank). Visiting in rank order makes
        // the first zero-load neighbor optimal even if the rest have not been read.
        let mut best_load = assignment_cap;
        let mut terminal = None;
        for &candidate in &ranked_indices[body] {
            let load = total_loads[candidate];
            if load < best_load
                && !primary_indices[body].contains(&candidate)
                && !matching[body].contains(&candidate)
            {
                terminal = Some(candidate);
                best_load = load;
                if load == 0 {
                    break;
                }
            }
        }
        if let Some(mut candidate) = terminal {
            // Each intermediate citizen trades one invitation for another. Only
            // the terminal citizen gains load, and it was strictly below the cap.
            total_loads[candidate] += 1;
            loop {
                assert!(matching[body].insert(candidate));
                if body == root_body {
                    return true;
                }
                let (parent, displaced) = parents[body].expect("reached body has a parent");
                assert!(matching[body].remove(&displaced));
                body = parent;
                candidate = displaced;
            }
        }

        // All eligible neighbors are saturated at the same cap, so (load, rank)
        // orders them by rank alone. Contract candidate -> owner steps in the
        // residual graph. The first visit to a candidate queues all its owners in
        // body order, so later visits cannot discover another owner through it.
        // Only bodies need queue entries and predecessor records.
        if body == root_body {
            parents.resize(matching.len(), None);
        }
        for &candidate in &ranked_indices[body] {
            if primary_indices[body].contains(&candidate) || matching[body].contains(&candidate) {
                continue;
            }
            for (owner, reservations) in matching.iter().enumerate() {
                if owner != root_body
                    && parents[owner].is_none()
                    && reservations.contains(&candidate)
                {
                    parents[owner] = Some((body, candidate));
                    queue.push_back(owner);
                }
            }
        }
        let Some(next) = queue.pop_front() else {
            return false;
        };
        body = next;
    }
}

#[cfg(test)]
mod tests;
