//! Recover the exact append-only block and history indexes (§3.4–§3.5, §4.5).
//! The current stream contains the parent as a prefix. Hash it once, checking
//! the parent's peaks before consuming the optional final block.

use super::*;
use iroha_sccp::v1::{hashes::history_leaf, history::HistoryAccumulatorV1};

fn mismatch() -> SccpRestoreError {
    invalid(
        "sccp_history",
        "block leaves, commitments or history peaks differ from the retained prefix",
    )
    .into()
}

/// Permanent indexes may gain entries, never lose or rewrite an old value.
/// A touched-but-identical entry and an untouched entry have the same meaning.
pub(super) fn retained<K: mv::Key, V: mv::Value + PartialEq>(
    rows: &mv::storage::History<'_, K, V>,
) -> bool {
    rows.revert_map().iter().all(|(key, old)| {
        old.as_ref()
            .is_none_or(|old| rows.current().get(key) == Some(old))
    })
}

/// For a row just read from the current map, a prior-absence entry is
/// the only way it can be new. Avoid a second lookup in the full index
/// for every unchanged leaf in the prefix.
pub(super) fn existed<K: mv::Key, V: mv::Value>(
    rows: &mv::storage::History<'_, K, V>,
    key: &K,
) -> bool {
    !matches!(rows.revert_map().get(key), Some(None))
}

/// A new event belongs to the tip. A retained event must be strictly
/// older. Neither is possible before genesis, when the tip is zero.
pub(super) fn event_height(height: u64, tip: u64, prior: bool) -> bool {
    height != 0 && if prior { height < tip } else { height == tip }
}

/// The State reader has already authenticated message payloads and control
/// preimages. Resolve each reference at its original position. Counting the
/// records rules out unreferenced controls as well as duplicated references.
pub(in crate::state) fn validate(
    world: &mut WorldData,
    committed_height: u64,
) -> Result<(), SccpRestoreError> {
    // The genesis-fixed test-network operator can enact track 1 inside a
    // transaction (§4.14.8). Scheduled controls always precede transfers.
    let operator = world
        .parameters
        .view()
        .get()
        .custom()
        .contains_key(iroha_data_model::parameter::sccp_operator::parameter_id());
    let current = world.sccp_history.view();
    let current = current.get();
    let undo = world.sccp_history.predecessor_view();
    let parent = undo.get().as_ref().unwrap_or(current);
    let blocks = world.sccp_block_commitments.history();
    let history = world.sccp_history_leaves.history();
    let leaves = world.sccp_block_leaves.history();
    let controls = world.sccp_control_messages.history();
    let messages = world.sccp_outbound_messages.history();
    if !matches!(current.size.checked_sub(parent.size), Some(0 | 1))
        || usize::try_from(current.size).ok() != Some(blocks.current().len())
        || history.current().len() != blocks.current().len()
        || messages
            .current()
            .len()
            .checked_add(controls.current().len())
            != Some(leaves.current().len())
        || !retained(&blocks)
        || !retained(&history)
        || !retained(&leaves)
    {
        return Err(mismatch());
    }

    let mut stream = leaves.current().iter();
    let mut tree = HistoryAccumulatorV1::new();
    for (&height, block) in blocks.current().iter() {
        let index = tree.size();
        let prior = index < parent.size;
        if !event_height(height, committed_height, prior)
            || index != block.history_index
            || existed(&blocks, &height) != prior
            || existed(&history, &index) != prior
            || (!prior && tree.peaks() != parent.peaks)
        {
            return Err(mismatch());
        }
        // The envelope decoder has already bounded the count to 1..=512.
        let mut block_tree = HistoryAccumulatorV1::new();
        let mut saw_transfer = false;
        for offset in 0..block.message_count {
            let (position, reference) = stream.next().ok_or_else(mismatch)?;
            if *position != (height, offset) || existed(&leaves, position) != prior {
                return Err(mismatch());
            }
            let (stored_position, leaf, was_present) = match reference {
                SccpLeafRefV1::Transfer(t) => {
                    saw_transfer = true;
                    let row = messages.current().get(&t.message_id).ok_or_else(mismatch)?;
                    (
                        (row.height, row.commitment_index),
                        row.leaf,
                        existed(&messages, &t.message_id),
                    )
                }
                SccpLeafRefV1::Control(c) => {
                    let key = (c.network, c.revision, c.control_nonce);
                    let row = controls.current().get(&key).ok_or_else(mismatch)?;
                    if saw_transfer
                        && !(operator && row.track == iroha_sccp::v1::control::TRACK_PARLIAMENT)
                    {
                        return Err(mismatch());
                    }
                    (
                        (row.height, row.commitment_index),
                        row.leaf,
                        existed(&controls, &key),
                    )
                }
            };
            if stored_position != *position || was_present != prior {
                return Err(mismatch());
            }
            block_tree.append(&leaf).map_err(|_| mismatch())?;
        }
        let leaf = history_leaf(height, &block.root, block.message_count);
        if block_tree.root() != block.root || history.current().get(&index) != Some(&(height, leaf))
        {
            return Err(mismatch());
        }
        tree.append(&leaf).map_err(|_| mismatch())?;
    }
    if stream.next().is_some()
        || tree.peaks() != current.peaks
        || (parent.size == current.size && parent.peaks != current.peaks)
    {
        return Err(mismatch());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::smartcontracts::isi::sccp::test_support::sample_route;
    use iroha_sccp::v1::{
        control::{ControlLeafV1, TRACK_FAST_PAUSE, TRACK_PARLIAMENT, control_leaf},
        merkle::promote_odd_root,
    };

    const NET: SccpNetworkV1 = SccpNetworkV1::EthereumMainnet;

    /// Populate a height using the separate promote-odd tree implementation.
    /// Retain the original undo entries for each index just as a block does.
    fn append(world: &mut WorldData, height: u64, flags: &[bool], remove: bool) {
        let mut route = world
            .sccp_routes
            .view()
            .get(&NET)
            .cloned()
            .unwrap_or_else(|| sample_route(NET));
        let r = route.revisions.get_mut(&1).unwrap();
        let mut leaves = world.sccp_block_leaves.block();
        let mut controls = world.sccp_control_messages.block();
        let mut hashes = Vec::new();
        for (index, &flag) in flags.iter().enumerate() {
            let nonce = r.next_control_nonce;
            let fields = ControlLeafV1 {
                route_revision: 1,
                control_nonce: nonce,
                track: TRACK_PARLIAMENT,
                parliament_paused: u8::from(flag),
                fast_pause_until_ms: 0,
                certificate_id: [4; 32],
                effect_hash: [5; 32],
            };
            let leaf = control_leaf(
                DEFAULT_TEST_NETWORK_ID.as_bytes(),
                NET,
                &r.destination_word,
                &fields,
            )
            .unwrap();
            let index = u32::try_from(index).unwrap();
            controls.insert(
                (NET, 1, nonce),
                SccpControlRecordV1 {
                    height,
                    commitment_index: index,
                    leaf,
                    track: fields.track,
                    parliament_paused: flag,
                    fast_pause_until_ms: 0,
                    certificate_id: fields.certificate_id,
                    effect_hash: fields.effect_hash,
                },
            );
            leaves.insert((height, index), SccpLeafRefV1::control(NET, 1, nonce));
            hashes.push(leaf);
            r.next_control_nonce += 1;
            r.destination_paused = flag;
        }
        leaves.commit();
        controls.commit();
        let mut words = world.sccp_destination_words.block();
        words.insert(r.destination_word, (NET, 1));
        words.commit();
        if remove {
            route.revisions.remove(&1);
        }
        let mut routes = world.sccp_routes.block();
        routes.insert(NET, route);
        routes.commit();
        let mut blocks = world.sccp_block_commitments.block();
        let mut rows = world.sccp_history_leaves.block();
        let mut history = world.sccp_history.block();
        let root = promote_odd_root(&hashes).unwrap();
        let message_count = u32::try_from(hashes.len()).unwrap();
        let index = history.get().size;
        let leaf = history_leaf(height, &root, message_count);
        rows.insert(index, (height, leaf));
        blocks.insert(
            height,
            SccpBlockCommitmentV1 {
                root,
                message_count,
                history_index: index,
            },
        );
        let peaks =
            HistoryAccumulatorV1::appended_peaks(index, &history.get().peaks, &leaf).unwrap();
        *history.get_mut() = SccpHistoryStateV1 {
            size: index + 1,
            peaks,
        };
        blocks.commit();
        rows.commit();
        history.commit();
    }

    fn check_controls(world: &mut WorldData) -> Result<(), SccpRestoreError> {
        destinations::validate(
            &mut world.sccp_routes,
            &mut world.sccp_destination_words,
            &mut world.sccp_control_messages,
            &DEFAULT_TEST_NETWORK_ID,
            &AllocationBudget::new(4096),
        )
    }

    #[test]
    fn odd_blocks_sparse_heights_and_removed_staged_controls_replay() {
        let mut world = World::default();
        validate(&mut world, 0).expect("no history before genesis");
        append(&mut world, 4, &[true, true, false], false);
        check_controls(&mut world).unwrap();
        assert!(validate(&mut world, 0).is_err());
        validate(&mut world, 4).unwrap();
        append(&mut world, 11, &[true], true);
        check_controls(&mut world).expect("removed revision still owns its original word");
        validate(&mut world, 11).unwrap();
        assert!(validate(&mut world, 10).is_err());
        assert!(validate(&mut world, 12).is_err());
        let mut control = *world
            .sccp_control_messages
            .view()
            .get(&(NET, 1, 4))
            .unwrap();
        control.effect_hash[0] ^= 1;
        world.sccp_control_messages.insert((NET, 1, 4), control);
        assert!(
            check_controls(&mut world).is_err(),
            "wrong cause under the reserved word"
        );
    }

    #[test]
    fn rollback_cannot_rewrite_an_old_index_or_claim_an_append_on_an_idle_block() {
        let mut world = World::default();
        append(&mut world, 4, &[true, false, true], false);
        let mut old = *world.sccp_history_leaves.view().get(&0).unwrap();
        old.1[0] ^= 1;
        world.sccp_history_leaves.insert(0, old);
        append(&mut world, 9, &[false], false);
        old.1[0] ^= 1;
        let mut repair = world.sccp_history_leaves.block();
        repair.insert(0, old);
        repair.commit();
        assert!(
            validate(&mut world, 9).is_err(),
            "the current row hides a different undo image"
        );
        world.sccp_history_leaves.block().commit();
        world.sccp_block_commitments.block().commit();
        world.sccp_control_messages.block().commit();
        world.sccp_block_leaves.block().commit();
        assert!(
            validate(&mut world, 10).is_err(),
            "only the accumulator claims an append"
        );
        world.sccp_history.block().commit();
        validate(&mut world, 10).expect("the complete prior prefix survived an idle block");
    }

    #[test]
    fn a_well_shaped_current_and_undo_history_must_match_its_records() {
        let mut world = World::default();
        append(&mut world, 4, &[false], false);
        let mut wrong = world.sccp_history.view().get().clone();
        wrong.peaks[0][0] ^= 1;
        world
            .sccp_history
            .replace_current_preserving_predecessor(wrong.clone());
        assert!(validate(&mut world, 4).is_err(), "right count, wrong peak");
        append(&mut world, 9, &[true], false);
        wrong.peaks[0][0] ^= 1;
        let leaf = world.sccp_history_leaves.view().get(&1).unwrap().1;
        let peaks = HistoryAccumulatorV1::appended_peaks(1, &wrong.peaks, &leaf).unwrap();
        world
            .sccp_history
            .replace_current_preserving_predecessor(SccpHistoryStateV1 { size: 2, peaks });
        assert!(
            validate(&mut world, 9).is_err(),
            "bad parent peak despite correct tip"
        );
    }

    #[test]
    fn reordered_references_bad_roots_and_invented_pause_state_are_rejected() {
        let mut world = World::default();
        append(&mut world, 8, &[true, false], false);
        let valid = *world.sccp_block_commitments.view().get(&8).unwrap();
        for wrong in [
            SccpBlockCommitmentV1 {
                root: [0; 32],
                ..valid
            },
            SccpBlockCommitmentV1 {
                message_count: 1,
                ..valid
            },
            SccpBlockCommitmentV1 {
                history_index: 1,
                ..valid
            },
        ] {
            world.sccp_block_commitments.insert(8, wrong);
            assert!(validate(&mut world, 8).is_err());
        }
        world.sccp_block_commitments.insert(8, valid);
        world
            .sccp_block_leaves
            .insert((8, 0), SccpLeafRefV1::control(NET, 1, 2));
        assert!(validate(&mut world, 8).is_err());
        world
            .sccp_block_leaves
            .insert((8, 0), SccpLeafRefV1::control(NET, 1, 1));
        validate(&mut world, 8).unwrap();
        let route = world.sccp_routes.view().get(&NET).unwrap().clone();
        let mut unregistered = route.clone();
        unregistered
            .revisions
            .get_mut(&1)
            .unwrap()
            .registered_at_height = 9;
        world.sccp_routes.insert(NET, unregistered);
        assert!(
            check_controls(&mut world).is_err(),
            "control predates registration"
        );
        let mut wrong = route.clone();
        wrong.revisions.get_mut(&1).unwrap().next_control_nonce += 1;
        world.sccp_routes.insert(NET, wrong);
        assert!(check_controls(&mut world).is_err());
        let mut wrong = route.clone();
        wrong.revisions.get_mut(&1).unwrap().destination_paused = true;
        world.sccp_routes.insert(NET, wrong);
        assert!(check_controls(&mut world).is_err());
        let mut route = route;
        let deployment = route.revisions.get_mut(&1).unwrap();
        let word = deployment.destination_word;
        deployment.activation =
            iroha_data_model::sccp::registry::SccpRouteActivationV1::Bidirectional;
        deployment.ever_activated = true;
        world.sccp_routes.insert(NET, route.clone());
        check_controls(&mut world).unwrap();
        let mut row = *world
            .sccp_control_messages
            .view()
            .get(&(NET, 1, 2))
            .unwrap();
        row.track = TRACK_FAST_PAUSE;
        row.fast_pause_until_ms = 123;
        for paused in [false, true] {
            route.revisions.get_mut(&1).unwrap().destination_paused = paused;
            world.sccp_routes.insert(NET, route.clone());
            row.parliament_paused = paused;
            row.leaf = control_leaf(
                DEFAULT_TEST_NETWORK_ID.as_bytes(),
                NET,
                &word,
                &ControlLeafV1 {
                    route_revision: 1,
                    control_nonce: 2,
                    track: row.track,
                    parliament_paused: u8::from(paused),
                    fast_pause_until_ms: row.fast_pause_until_ms,
                    certificate_id: row.certificate_id,
                    effect_hash: row.effect_hash,
                },
            )
            .unwrap();
            world.sccp_control_messages.insert((NET, 1, 2), row);
            assert_eq!(
                check_controls(&mut world).is_ok(),
                paused,
                "a fast pause must preserve the preceding Parliament bit"
            );
        }
        let deployment = route.revisions.get_mut(&1).unwrap();
        deployment.activation = iroha_data_model::sccp::registry::SccpRouteActivationV1::Staged;
        deployment.ever_activated = false;
        world.sccp_routes.insert(NET, route);
        assert!(
            check_controls(&mut world).is_err(),
            "a staged revision cannot receive fast pause"
        );
    }
}
