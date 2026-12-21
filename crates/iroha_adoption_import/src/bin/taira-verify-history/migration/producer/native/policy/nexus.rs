//! The release documents this as a correction of the name of binary tag 0,
//! including the lane spelling on Taira (specs/da/commitments_plan.md).
//! No commitment, chunk root, pin intent, signature or binary frame is edited.

use super::{Checked, fields, member, replace, write};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    block::BlockHeader,
    nexus::{LaneCatalog, LaneConfig},
};
use iroha_model_base::topology::{DataSpaceId, LaneId};
use norito::{
    derive::{JsonDeserialize, JsonSerialize},
    json,
};
use std::num::NonZeroU32;

const ORIGINAL: &str = r#""merkle_sha256""#;
const CURRENT: &str = r#""sorafs_por_blake3""#;

// Match the private SnapshotNexusRuntime v6 writer. Native restoration still
// checks the lineage, owner policy and retained suffix against committed history.
#[derive(JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
struct Runtime {
    version: u8,
    owner_policy: OwnerPolicy,
    lane_count: u32,
    lanes: Vec<LaneConfig>,
    lane_incarnation_lineage: Vec<Lineage>,
    autoscale_last_transition_height: u64,
    autoscale_scale_out_window_blocks: u16,
    autoscale_scale_in_window_blocks: u16,
    autoscale_sample_history_cap: u32,
    autoscale_sample_history: Vec<Sample>,
}

#[derive(JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
struct OwnerPolicy {
    dataspaces: Vec<Space>,
    public_validator_mode: Mode,
    restricted_validator_mode: Mode,
    max_validators: u32,
    routing_default_lane: LaneId,
    routing_default_dataspace: DataSpaceId,
    autoscale_enabled: bool,
    autoscale_min_lane_id: u32,
    autoscale_max_lane_id_exclusive: u32,
}

#[derive(JsonDeserialize, JsonSerialize)]
#[norito(tag = "mode", content = "value")]
enum Mode {
    StakeElected,
    AdminManaged,
}

#[derive(JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
struct Space {
    id: DataSpaceId,
    alias: String,
    fault_tolerance: u32,
}

#[derive(JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
struct Lineage {
    lane_id: LaneId,
    generation: u64,
    incarnation: Hash,
    activation_height: u64,
}

#[derive(JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
struct Sample {
    block_height: u64,
    block_hash: HashOf<BlockHeader>,
    creation_time_ms: u64,
    work_count: u64,
}

// Collect only direct lane fields, never occurrences in descriptions,
// operator metadata or another object. Require one original label per lane.
fn lanes(raw: &str) -> Checked<String> {
    let mut parser = json::Parser::new(raw);
    parser.expect(b'[').map_err(|_| 1020u32)?;
    let mut edits = Vec::new();
    while parser.peek() != Some(b']') {
        let start = parser.position();
        parser.skip_value_lexical().map_err(|_| 1021u32)?;
        let lane = &raw[start..parser.position()];
        let row = fields(lane)?;
        let proof = row.get("proof_scheme").ok_or(1022u32)?;
        if &lane[proof.clone()] != ORIGINAL {
            return Err(1023);
        }
        edits.push((start + proof.start..start + proof.end, CURRENT.to_owned()));
        match parser.peek() {
            Some(b',') => {
                parser.bump();
            }
            Some(b']') => break,
            _ => return Err(1024),
        }
    }
    if edits.is_empty() || parser.bump() != Some(b']') || !parser.eof() {
        return Err(1025);
    }
    replace(raw, edits)
}

pub(super) fn project(raw: &str) -> Checked<String> {
    let row = fields(raw)?;
    let original = member(raw, &row, "lanes")?;
    let candidate = replace(raw, vec![(row["lanes"].clone(), lanes(original)?)])?;
    let image: Runtime = json::from_str(&candidate).map_err(|_| 1026u32)?;
    if image.version != 6 || write(&image)? != candidate {
        return Err(1027);
    }
    let count = NonZeroU32::new(image.lane_count).ok_or(1028u32)?;
    LaneCatalog::validate_borrowed(count, &image.lanes).map_err(|_| 1029u32)?;
    let lineage = &image.lane_incarnation_lineage;
    if image
        .lanes
        .first()
        .is_none_or(|lane| lane.id != LaneId::SINGLE)
        || image.lanes.windows(2).any(|p| p[0].id >= p[1].id)
        || lineage.windows(2).any(|p| p[0].lane_id >= p[1].lane_id)
        || image.lanes.iter().any(|lane| {
            lineage
                .binary_search_by_key(&lane.id, |e| e.lane_id)
                .is_err()
        })
    {
        return Err(1030);
    }
    let (out, incoming) = (
        image.autoscale_scale_out_window_blocks,
        image.autoscale_scale_in_window_blocks,
    );
    if out == 0
        || incoming == 0
        || image.autoscale_sample_history_cap != u32::from(out.max(incoming)) + 1
        || image.autoscale_sample_history.len() > image.autoscale_sample_history_cap as usize
        || image.autoscale_sample_history.windows(2).any(|pair| {
            pair[0].block_height.checked_add(1) != Some(pair[1].block_height)
                || pair[0].creation_time_ms > pair[1].creation_time_ms
        })
    {
        return Err(1031);
    }
    Ok(candidate)
}

#[cfg(test)]
pub(super) fn test_image() -> String {
    let image = Runtime {
        version: 6,
        owner_policy: OwnerPolicy {
            dataspaces: vec![Space {
                id: DataSpaceId::UNIVERSAL,
                alias: "universal".to_owned(),
                fault_tolerance: 1,
            }],
            public_validator_mode: Mode::StakeElected,
            restricted_validator_mode: Mode::AdminManaged,
            max_validators: 4,
            routing_default_lane: LaneId::SINGLE,
            routing_default_dataspace: DataSpaceId::UNIVERSAL,
            autoscale_enabled: false,
            autoscale_min_lane_id: 1,
            autoscale_max_lane_id_exclusive: 8,
        },
        lane_count: 1,
        lanes: vec![LaneConfig {
            description: Some("merkle_sha256".to_owned()),
            ..LaneConfig::default()
        }],
        lane_incarnation_lineage: vec![Lineage {
            lane_id: LaneId::SINGLE,
            generation: 0,
            incarnation: Hash::prehashed([1; 32]),
            activation_height: 0,
        }],
        autoscale_last_transition_height: 0,
        autoscale_scale_out_window_blocks: 2,
        autoscale_scale_in_window_blocks: 1,
        autoscale_sample_history_cap: 3,
        autoscale_sample_history: Vec::new(),
    };
    write(&image).unwrap()
}
