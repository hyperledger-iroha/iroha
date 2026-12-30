//! Exact private candidate serialization with a hard limit during encoding.
use super::super::{
    CapturedStateSnapshot, SnapshotCaptureError, State, checkpoint_capture::encoding::Writer,
    snapshot_storage,
};
use crate::state::{
    StateView, StateViewReleases, WorldReadOnly, native_execution_tip::NativeExecutionTipSnapshot,
};
use norito::json::{self, BoundedJsonError, JsonWriteSink};

pub(super) fn bounded(
    state: &State,
    maximum: usize,
) -> Result<CapturedStateSnapshot, SnapshotCaptureError> {
    let mut releases = StateViewReleases::new(state);
    CapturedStateSnapshot::capture_with_encoder(
        &mut releases,
        || {},
        |state, view| encode(state, view, maximum).map_err(SnapshotCaptureError::BoundedEncoding),
    )
}

fn encode(state: &State, view: &StateView<'_>, maximum: usize) -> Result<String, BoundedJsonError> {
    let mut out = Writer::new(maximum);
    out.push_str("{\"chain_id\":")?;
    out.value(&state.chain_id)?;
    out.push_str(",\"network_id\":")?;
    out.value(&state.network_id)?;
    out.push_str(",\"world\":")?;
    let omitted = crate::runtime::uninstalled_world_members(view.world.runtime_selection())
        .map_err(|_| BoundedJsonError::Unsupported)?;
    // The same selection filter used by the snapshot writer, applied only to
    // the typed World. No user-supplied JSON or replacement member is accepted.
    {
        let full = json::to_json_bounded(&state.world, out.remaining())?;
        let members = crate::state::deserialize::json_object_members(&full)
            .map_err(|_| BoundedJsonError::Unsupported)?;
        out.push('{')?;
        let mut first = true;
        for (key, raw) in members {
            if omitted.members.contains(&key) {
                continue;
            }
            if !first {
                out.push(',')?;
            }
            first = false;
            out.value(&key)?;
            out.push(':')?;
            if omitted.nested_in(key).is_empty() {
                out.push_str(raw)?;
            } else {
                let nested = crate::state::deserialize::json_object_members(raw)
                    .map_err(|_| BoundedJsonError::Unsupported)?;
                out.push('{')?;
                let mut first = true;
                for (child, value) in nested {
                    if omitted.nested_in(key).contains(&child) {
                        continue;
                    }
                    if !first {
                        out.push(',')?;
                    }
                    first = false;
                    out.value(&child)?;
                    out.push(':')?;
                    out.push_str(value)?;
                }
                out.push('}')?;
            }
        }
        out.push('}')?;
    }
    out.push_str(",\"nexus_runtime\":")?;
    out.value(&state.canonical_runtime)?;
    out.push_str(",\"native_execution_tip\":")?;
    out.value(&NativeExecutionTipSnapshot::from_original(
        *view.native_execution_tip.get(),
        *view.native_execution_tip_predecessor.get(),
    ))?;
    out.push_str(",\"block_hashes\":[")?;
    for (index, hash) in view.block_hashes.iter().enumerate() {
        if index != 0 {
            out.push(',')?;
        }
        out.value(hash)?;
    }
    out.push_str("],\"transactions\":")?;
    out.value(&state.transactions)?;
    let world = &state.world;
    macro_rules! storage {
        ($($field:ident),*) => {$(
            out.push_str(concat!(",\"", stringify!($field), "\":"))?;
            snapshot_storage::serialize_bounded(&world.$field, &mut out)?;
        )*};
    }
    storage!(
        public_lane_validators,
        public_lane_stake_shares,
        public_lane_stake_custody,
        public_lane_stake_reserves,
        space_directory_manifests
    );
    crate::state::snapshot_service_state::serialize_bounded(world, &mut out)?;
    crate::state::sccp_snapshot_state::serialize_bounded(world, &mut out)?;
    out.push_str(",\"commit_topology\":")?;
    out.value(&state.commit_topology)?;
    out.push_str(",\"prev_commit_topology\":")?;
    out.value(&state.prev_commit_topology)?;
    out.push('}')?;
    Ok(out.finish())
}
