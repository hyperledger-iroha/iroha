//! Physical release runs only during private startup after authenticated restore and replay,
//! before the node exposes drivers. Runtime retirement only releases owners.

use super::{File, LOCK_NAME, OwnerDirectory, frame_name, invalid, io};
use crate::sumeragi::{
    crypto::BlsCrypto,
    driver::SharedCrypto,
    lanes::registry::{LaneStoreAuthorities, LaneStoreAuthority},
    runtime_availability::NativeLaneStoreAuthorities,
};
use crate::{
    kura::Kura,
    state::{State, StateReadOnly, WorldReadOnly, upgrade_checkpoint::UpgradeCheckpointV1},
    sumeragi::lanes::registry::LaneStores,
};
use iroha_allocation::{AllocationBudget, ChargedBuffer};
use iroha_data_model::sumeragi_lanes::{SumeragiLaneMergeSection, SumeragiLaneState};
use iroha_model_base::topology::LaneId;
use std::sync::Arc;

/// Independent readers share a lock on the first immutable frame for the entire branch.
/// This frame is present in every nonempty contiguous store and is removed last.
/// The lock never competes with ordinary writer custody or requires a writable reader.
pub(in crate::sumeragi) fn pin_history(directory: &OwnerDirectory) -> io::Result<File> {
    let name = frame_name(1);
    let first = directory
        .open_regular_optional(&name)?
        .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    first.try_lock_shared().map_err(io::Error::from)?;
    directory.require_same_regular_file(name, &first)?;
    Ok(first)
}

struct Candidate {
    lane: LaneId,
    incarnation: [u8; 32],
    retained: bool,
}

// Replay needs explicit merges and the transitive evidence closure. Custody survives
// even terminal evidence until its last record is pruned. Check the floor predecessor
// too because the restored undo generation is a real reader.
struct Dependencies {
    floor: u64,
    candidates: ChargedBuffer<Candidate>,
}

impl Dependencies {
    fn observe(
        &mut self,
        height: u64,
        lanes: &SumeragiLaneState,
        section: Option<&SumeragiLaneMergeSection>,
    ) -> Result<(), String> {
        let first = self.floor.saturating_sub(1);
        let before_undo = first.saturating_sub(1);
        if height < before_undo {
            for record in &lanes.lanes {
                // Nominate each closing incarnation once, just before its earliest removal.
                if record.retirement_height() == Some(height + 1) {
                    self.candidates
                        .try_push(Candidate {
                            lane: record.lane,
                            incarnation: record.incarnation,
                            retained: false,
                        })
                        .map_err(|_| "lane retirements exceed the original creation count")?;
                }
            }
            return Ok(());
        }
        let candidates = self.candidates.as_mut_slice();
        if height == before_undo {
            candidates.sort_unstable_by_key(|candidate| candidate.incarnation);
            if candidates
                .windows(2)
                .any(|pair| pair[0].incarnation == pair[1].incarnation)
            {
                return Err("repeated lane retirement identity".into());
            }
        }
        let mut hold = |incarnation: &[u8; 32]| {
            if let Ok(index) = candidates.binary_search_by_key(incarnation, |row| row.incarnation) {
                candidates[index].retained = true;
            }
        };
        // A registered bundle can delay removal past the nominal deadline. The original
        // record must already be absent *before* the undo block, even if that block
        // releases the bundle and recreates the same lane number.
        if height >= first || !cfg!(all(test, sumeragi_core_mutation = "HC893")) {
            for record in &lanes.lanes {
                hold(&record.incarnation);
            }
        }
        if height < first {
            return Ok(());
        }
        if !cfg!(all(test, sumeragi_core_mutation = "HC860")) {
            for obligation in &lanes.custody {
                hold(&obligation.incarnation);
            }
        }
        if !cfg!(all(test, sumeragi_core_mutation = "HC861"))
            && let Some(section) = section
        {
            for merge in &section.merges {
                hold(&merge.incarnation);
            }
        }
        Ok(())
    }
}

/// Called only after H+1 complete-State authentication, suffix replay, cold check and
/// archive barrier. A floor learned during replay waits for a later restored boot.
/// Failure or unavailability leaves the frames for the next certified startup.
pub(in crate::sumeragi) fn reclaim_after_restore(
    state: &Arc<State>,
    stores: &LaneStores,
    authenticated_floor: UpgradeCheckpointV1,
) -> io::Result<()> {
    let kura = state.kura();
    if kura.is_temporary_staging() || kura.emergency_fast_startup_enabled() {
        return Ok(());
    }
    let generation = state.state_view_generation();
    let (floor, created, tip) = {
        let view = state.try_view_once().map_err(io::Error::other)?;
        let Some(tip) = view.native_execution_tip() else {
            return Ok(());
        };
        let Some(floor) =
            crate::runtime::checkpoint::history_boundary(view.world(), tip.creation_time_ms())
        else {
            return Ok(());
        };
        if floor != authenticated_floor || tip.height() <= floor.height {
            return Ok(());
        }
        (floor, view.world().sumeragi_lanes().incarnations, tip)
    };
    reclaim_verified_interval(state, stores, floor, created, tip, generation)
}

fn reclaim_verified_interval(
    state: &Arc<State>,
    stores: &LaneStores,
    floor: UpgradeCheckpointV1,
    created: u64,
    tip: crate::state::NativeExecutionTip,
    generation: u64,
) -> io::Result<()> {
    let kura = state.kura();
    let root = kura
        .lane_retirement_root(&floor)
        .map_err(io::Error::other)?;
    if stores.root() != root.path().join("lanes") {
        return Err(invalid("foreign lane retirement registry"));
    }
    let Some(lanes) = root.open_child_optional("lanes")? else {
        return Ok(());
    };
    if created == 0 {
        return Ok(());
    }
    let budget = state.ivm_execution_budget();
    let mut dependencies = Dependencies {
        floor: floor.height,
        candidates: ChargedBuffer::new(
            usize::try_from(created).map_err(io::Error::other)?,
            &budget,
        )
        .map_err(io::Error::other)?,
    };
    let verified = state
        .inspect_sumeragi_lane_history(|receipt| {
            let block = receipt.block();
            let height = block.header().height().get();
            let index = usize::try_from(height)
                .ok()
                .and_then(std::num::NonZeroUsize::new)
                .ok_or("invalid lane retirement carrier index")?;
            if kura.get_durable_block_hash(index) != Some(block.hash()) {
                return Err("lane retirement carrier differs from durable history".into());
            }
            if height == floor.height && block.hash() != floor.block_hash {
                return Err("lane retirement checkpoint differs from certified history".into());
            }
            dependencies.observe(height, receipt.lanes(), block.lane_merge())
        })
        .map_err(io::Error::other)?;
    let Some(verified) = verified else {
        return Ok(());
    };
    if !verified.is_current(state)
        || verified.height() != tip.height()
        || verified.carrier() != tip.iroha_hash()
        || !crate::state::is_stable_state_view_generation(generation, state.state_view_generation())
        || kura
            .exact_durable_blocks_count()
            .map_err(io::Error::other)? as u64
            != tip.height()
    {
        return Err(invalid("changed global retirement cut"));
    }
    // A deferred maintenance lookup must never occupy the live driver's pending scan.
    let crypto = Arc::new(BlsCrypto::new());
    let authorities = NativeLaneStoreAuthorities::new(Arc::clone(state), Arc::clone(&crypto));
    let crypto: SharedCrypto = crypto;
    for candidate in dependencies
        .candidates
        .as_slice()
        .iter()
        .filter(|c| !c.retained)
    {
        let instance = stores.instance(candidate.lane, &candidate.incarnation);
        let Some(directory) = lanes.open_child_optional(hex::encode(instance.0))? else {
            continue;
        };
        if !verified.is_current(state)
            || !stores.unowned_at_startup(candidate.lane, &candidate.incarnation)
        {
            continue;
        }
        if directory.open_regular_optional(frame_name(1))?.is_none() {
            continue;
        }
        let Some(authority) = authorities
            .authority(candidate.lane, &candidate.incarnation, instance)
            .map_err(io::Error::other)?
        else {
            continue;
        };
        if authority.schedule.instance() != instance {
            return Err(invalid("foreign retirement authority"));
        }
        if !verified.is_current(state)
            || !stores.unowned_at_startup(candidate.lane, &candidate.incarnation)
        {
            continue;
        }
        if let Err(error) = budget.with_deferred_refund_notifications(|_| {
            remove_released_frames(kura, &floor, &directory, &authority, &crypto, &budget)
        }) {
            iroha_logger::warn!(lane = %candidate.lane, %error, "retaining remaining lane frames until the next verified restore");
        }
    }
    Ok(())
}

fn remove_released_frames(
    kura: &Kura,
    floor: &UpgradeCheckpointV1,
    directory: &OwnerDirectory,
    authority: &LaneStoreAuthority,
    crypto: &SharedCrypto,
    budget: &AllocationBudget,
) -> io::Result<()> {
    if directory.path()
        != kura
            .store_root()
            .join("lanes")
            .join(hex::encode(authority.schedule.instance().0))
    {
        return Err(invalid("foreign lane instance directory"));
    }
    // SPEC: §13.4 HC1105 — archived lane frames are kept for the life of the network.
    if authority.schedule.lane_cut_tip().is_some()
        && !cfg!(all(test, sumeragi_core_mutation = "HC1105"))
    {
        return Ok(());
    }
    // Never establish missing paths or locks on a deletion path. A delayed body reader
    // holds a duplicate of the actual writer lock even after its registry Arc is gone.
    let owner = directory.open_existing_lock(LOCK_NAME)?;
    owner.try_lock().map_err(io::Error::from)?;
    directory.require_same_lock(LOCK_NAME, &owner)?;
    let first_name = frame_name(1);
    let Some(first) = directory.open_regular_optional(&first_name)? else {
        return Ok(());
    };
    directory.require_same_regular_file(&first_name, &first)?;
    let mut count = 0u64;
    let mut tip = 0;
    directory.visit_entries(|name| {
        if name == LOCK_NAME {
            return Ok(());
        }
        let name = name
            .to_str()
            .ok_or_else(|| invalid("invalid lane history name"))?;
        let height = name
            .strip_suffix(".frame")
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|height| *height != 0 && frame_name(*height) == name)
            .ok_or_else(|| invalid("unexpected lane history artifact"))?;
        let original = directory
            .open_regular_optional(name)?
            .ok_or_else(|| invalid("lane history changed during inspection"))?;
        iroha_fs::FileSnapshot::of(&original, true)?;
        count = count
            .checked_add(1)
            .ok_or_else(|| invalid("lane history count overflow"))?;
        tip = tip.max(height);
        Ok(())
    })?;
    if count != tip {
        return Err(invalid("noncontiguous retired lane history"));
    }
    // A directory name cannot authenticate its contents. Rejoin each immutable
    // artifact to the original committee, exact QC, signed rows and height.
    let authenticate = |name: &str, height: u64| -> io::Result<()> {
        let mut frame = super::RestoreFrame::open_in(
            super::LaneReadCustody {
                directory: directory.retain()?,
                ownership: owner.try_clone()?,
            },
            name,
            height,
            budget.clone(),
            authority.schedule.clone(),
            crypto.clone(),
        )?;
        frame.poll(budget).map_err(io::Error::other)?;
        Ok(())
    };
    // An exclusive Windows file lock also excludes reads on another handle.
    // Authenticate the first frame under writer custody, then acquire branch
    // exclusion and rejoin the same snapshot before removing any child.
    let original = iroha_fs::FileSnapshot::of(&first, true)?;
    authenticate(&first_name, 1)?;
    #[cfg(not(all(test, sumeragi_core_mutation = "HC862")))]
    first.try_lock().map_err(io::Error::from)?;
    if iroha_fs::FileSnapshot::of(&first, true)? != original {
        return Err(invalid("lane history changed during reader exclusion"));
    }
    // Every synchronized deletion leaves a prefix. On restart the same certified
    // interval is checked from scratch. The lock and safety records stay put.
    for height in (1..=tip).rev() {
        let name = frame_name(height);
        let file = directory
            .open_regular_optional(&name)?
            .ok_or_else(|| invalid("retired frame disappeared"))?;
        let snapshot = if height == 1 {
            original
        } else {
            let snapshot = iroha_fs::FileSnapshot::of(&file, true)?;
            authenticate(&name, height)?;
            snapshot
        };
        directory.require_same_regular_file(&name, &file)?;
        drop(file);
        kura.lane_retirement_root(floor).map_err(io::Error::other)?;
        directory.require_same_lock(LOCK_NAME, &owner)?;
        directory.require_same_regular_file(&first_name, &first)?;
        let usage = kura
            .begin_total_disk_usage_mutation()
            .with_resource_paths(vec![directory.path().join(&name)]);
        if !directory.remove_private_if_snapshot(name, &snapshot)? {
            return Err(invalid("retired frame changed before removal"));
        }
        usage.finish_resources_before_disk_rescan();
    }
    Ok(())
}

#[cfg(test)]
mod tests;
