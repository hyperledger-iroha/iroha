//! What the original network certified about every lane incarnation up to its last archived
//! global block, checked against one seat's own lane frames.
//!
//! The certified blocks hold only a commitment to the lane State, so each height's lane State
//! comes from the seat's native context archive and counts only if it matches that commitment.
//! Walking all heights is what finds an incarnation the last State has already forgotten.
//! Nothing here writes, locks or cleans up a file.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{self, Read as _},
    num::NonZeroUsize,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use iroha_allocation::AllocationBudget;
use iroha_crypto::{Hash, HashOf, MerkleTree};
use iroha_data_model::{
    NetworkId,
    block::{BlockExecutionContextBundle, BlockHeader},
    sumeragi_finality::{
        ExecutionResultCommitment, MAX_FINALITY_BLOCK_BYTES, SumeragiFinalityProof,
        pq::TAIRA_CHAIN_ID_V1,
        taira_history::{TairaOriginV1, TairaSourceAnchorV1},
    },
    sumeragi_lanes::{
        SumeragiLaneFrontier, SumeragiLaneMergeSection, SumeragiLaneRecord, SumeragiLaneState,
    },
};
use iroha_model_base::topology::{DataSpaceId, LaneId};
use iroha_sumeragi::types::{EpochId, Hash32};
use norito::{
    core as ncore,
    json::{self, KeyRef, MapVisitor, Parser},
};

use super::{
    OriginalBatch,
    cut::{CutLane, admit},
};
use crate::{
    query::{
        native_context_archive::NativeContextArchive,
        native_receipts::lane_payload::lane_context_fields,
    },
    sumeragi::{
        availability_schedule::AvailabilitySchedule,
        commitment::chain_hash,
        crypto::BlsCrypto,
        driver::SharedCrypto,
        durable_record_codec::field_range,
        lanes::{
            lane_genesis_hash, lane_genesis_result,
            store::{LaneFrameRead, frame_name},
        },
    },
};

const PROOF_LIMIT: usize = MAX_FINALITY_BLOCK_BYTES + 1024 * 1024;
const CONTEXT_LIMIT: NonZeroUsize = NonZeroUsize::new(64 * 1024 * 1024).unwrap();
const READ_BUDGET: usize = 512 * 1024 * 1024;
/// How long one frame may answer that its read is not finished.
const READ_PATIENCE: Duration = Duration::from_secs(60);

/// Decoded and checked values of one lane incarnation at the last archived global block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OriginalLaneRow {
    /// The lane.
    pub lane: LaneId,
    /// Its data space.
    pub dataspace: DataSpaceId,
    /// Its incarnation.
    pub incarnation: [u8; 32],
    /// Consensus instance of the incarnation, which also names its folder.
    pub instance: [u8; 32],
    /// Digest of the ordered committee.
    pub committee: [u8; 32],
    /// The epoch that every block of the incarnation names.
    pub epoch: EpochId,
    /// Global height at which the incarnation retired.
    pub retired_at: Option<u64>,
    /// Number of frames in this seat's store. Always the tip height.
    pub frames: u64,
    /// Height, block hash and result of the last lane block, or the lane genesis at height 0.
    pub tip: (u64, [u8; 32], [u8; 32]),
    /// The same three values as the last archived State keeps them, if it still does.
    pub cursor: Option<(u64, [u8; 32], [u8; 32])>,
    /// Last global height that merged a block of the incarnation, or 0.
    pub last_merge: u64,
    /// Entrypoint hashes of the incarnation's blocks that no archived global block executed.
    pub unexecuted: BTreeSet<[u8; 32]>,
}

/// Describe every lane incarnation that existed up to `anchor`, in the order of lane and
/// incarnation.
///
/// - `archive`: the folder of original finality proofs, one `<height>.norito` for each height;
/// - `contexts`: the store folder that contains `native-contexts`;
/// - `anchor`: the last archived block, authenticated by the caller;
/// - `state`: the State text at `anchor`, authenticated by the caller;
/// - `stores`: one seat's `lanes` folder.
///
/// # Errors
/// Anything missing, damaged, unknown or contradictory in one of these inputs: a walk that ends
/// on another block, a lane State that its block did not certify, a frame that is missing,
/// lies above the merge cursor or fails its certificate, or a folder of an unknown lane.
pub fn original_lane_rows(
    archive: &Path,
    contexts: &Path,
    anchor: &TairaSourceAnchorV1,
    state: &str,
    stores: &Path,
) -> Result<Vec<OriginalLaneRow>, String> {
    let (walk, last) = Walk::over(archive, contexts, anchor.height())?;
    if last.block_hash() != anchor.block_hash()
        || last.result() != anchor.result()
        || last.committee() != anchor.committee()
        || last.network_id() != anchor.network_id()
    {
        return Err("the original archive ends on another block than the anchor".into());
    }
    walk.rows(state, stores)
}

/// One incarnation as the certified lane States show it.
struct Incarnation {
    /// Its record. Only the merge cursor and its bookkeeping change after creation.
    record: SumeragiLaneRecord,
    frontier: SumeragiLaneFrontier,
    retired_at: Option<u64>,
    last_merge: u64,
}

/// The lane facts of a contiguous certified prefix.
struct Walk {
    network: NetworkId,
    lanes: BTreeMap<(LaneId, [u8; 32]), Incarnation>,
    executed: BTreeSet<[u8; 32]>,
    last: SumeragiLaneState,
}

impl Walk {
    fn new(network: NetworkId) -> Self {
        Self {
            network,
            lanes: BTreeMap::new(),
            executed: BTreeSet::new(),
            last: SumeragiLaneState::default(),
        }
    }

    /// Authenticate every original block through `end` and collect its lane facts.
    fn over(
        archive: &Path,
        contexts: &Path,
        end: u64,
    ) -> Result<(Self, TairaSourceAnchorV1), String> {
        let budget = AllocationBudget::new(READ_BUDGET);
        let contexts = NativeContextArchive::open_read_only(contexts, budget, CONTEXT_LIMIT)
            .map_err(|error| format!("native contexts: {error}"))?;
        let first = proof(archive, 1)?;
        let (origin, section) = TairaOriginV1::authenticate_with_lane_merge(&first)
            .map_err(|error| format!("global block 1: {error}"))?;
        let network = NetworkId::from_genesis_hash(origin.header().hash());
        let mut walk = Self::new(network);
        walk.block(
            &contexts,
            &first,
            origin.header(),
            origin.commitment(),
            section.as_ref(),
        )
        .map_err(|error| format!("global block 1: {error}"))?;
        let mut history = origin.into_history();
        let mut last = None;
        for height in 2..=end {
            let located = |error: String| format!("global block {height}: {error}");
            let proof = proof(archive, height).map_err(located)?;
            let (anchor, section) = history
                .advance_with_lane_merge(&proof)
                .map_err(|error| located(error.to_string()))?;
            walk.block(
                &contexts,
                &proof,
                anchor.header(),
                anchor.commitment(),
                section.as_ref(),
            )
            .map_err(located)?;
            last = Some(anchor);
        }
        let last = last.ok_or("the original archive needs a block after its genesis")?;
        Ok((walk, last))
    }

    /// Take the lane facts of one authenticated block.
    fn block(
        &mut self,
        contexts: &NativeContextArchive,
        proof: &SumeragiFinalityProof,
        header: BlockHeader,
        commitment: &ExecutionResultCommitment,
        section: Option<&SumeragiLaneMergeSection>,
    ) -> Result<(), String> {
        self.executed
            .extend(entrypoints(&proof.block_wire, &header)?);
        let lanes = certified_lanes(contexts, self.network, &header, commitment)?;
        self.observe(header.height().get(), lanes, section)
    }

    /// Join the lane State after global `height` to the one before it.
    fn observe(
        &mut self,
        height: u64,
        lanes: SumeragiLaneState,
        section: Option<&SumeragiLaneMergeSection>,
    ) -> Result<(), String> {
        for merge in section.into_iter().flat_map(|section| &section.merges) {
            let known = self
                .lanes
                .get_mut(&(merge.lane, merge.incarnation))
                .ok_or_else(|| format!("lane {} merges an unknown incarnation", merge.lane))?;
            if known.frontier.height.checked_add(1) != Some(merge.from) || merge.is_empty() {
                return Err(format!(
                    "lane {} merges blocks {} to {} after block {}",
                    merge.lane, merge.from, merge.to, known.frontier.height
                ));
            }
            known.frontier = SumeragiLaneFrontier {
                height: merge.to,
                block_hash: merge.tip_hash,
                result: merge.tip_result,
            };
            known.last_merge = height;
        }
        for record in &lanes.lanes {
            let known = self
                .lanes
                .entry((record.lane, record.incarnation))
                .or_insert_with(|| Incarnation {
                    record: record.clone(),
                    frontier: genesis(&self.network, record),
                    retired_at: None,
                    last_merge: 0,
                });
            // The genesis result is a hash over every field that is fixed at creation.
            if lane_genesis_result(record) != lane_genesis_result(&known.record) {
                return Err(format!("lane {} changed its pinned record", record.lane));
            }
            if record.merged != known.frontier {
                return Err(format!(
                    "lane {} moved its merge cursor without a merge",
                    record.lane
                ));
            }
        }
        for row in &lanes.custody {
            let known = self
                .lanes
                .get_mut(&(row.lane, row.incarnation))
                .ok_or_else(|| format!("lane {} keeps an unknown incarnation", row.lane))?;
            if row.merged != known.frontier {
                return Err(format!(
                    "lane {} custody names another merge cursor",
                    row.lane
                ));
            }
            if known.retired_at.is_some() && row.retired_at != known.retired_at {
                return Err(format!("lane {} changed its retirement height", row.lane));
            }
            known.retired_at = row.retired_at;
        }
        self.last = lanes;
        Ok(())
    }

    /// Check one seat's stores against the walk and the State text at its end.
    fn rows(&self, state: &str, stores: &Path) -> Result<Vec<OriginalLaneRow>, String> {
        if state_lanes(state)? != self.last {
            return Err("the State names other lanes than its certified block".into());
        }
        if u64::try_from(self.lanes.len()).ok() != Some(self.last.incarnations) {
            return Err(format!(
                "{} lane incarnations were certified, but the State counts {}",
                self.lanes.len(),
                self.last.incarnations
            ));
        }
        let crypto = BlsCrypto::new();
        for lane in self.lanes.values() {
            admit(&crypto, &lane.record)?;
        }
        let crypto: SharedCrypto = Arc::new(crypto);
        let rows = self
            .lanes
            .values()
            .map(|lane| self.row(lane, &crypto, stores))
            .collect::<Result<Vec<_>, _>>()?;
        let known = rows
            .iter()
            .map(|row| hex::encode(row.instance))
            .collect::<BTreeSet<_>>();
        for name in names(stores)? {
            if !known.contains(&name) {
                return Err(format!("{name} is no store of an original lane"));
            }
        }
        Ok(rows)
    }

    fn row(
        &self,
        lane: &Incarnation,
        crypto: &SharedCrypto,
        stores: &Path,
    ) -> Result<OriginalLaneRow, String> {
        let mut record = lane.record.clone();
        record.merged = lane.frontier;
        let authority = CutLane::new(&**crypto, &self.network, TAIRA_CHAIN_ID_V1, &record)?;
        let instance = authority.instance();
        let (committee, epoch) = (
            committee_digest(&authority),
            authority.config().epoch.id.clone(),
        );
        let hashes = verify_frames(&record, authority, &self.network, crypto, stores)
            .map_err(|error| format!("lane {}: {error}", record.lane))?;
        let kept = self
            .last
            .lanes
            .iter()
            .any(|kept| kept.incarnation == record.incarnation)
            || self
                .last
                .custody
                .iter()
                .any(|kept| kept.incarnation == record.incarnation);
        let tip = (
            lane.frontier.height,
            lane.frontier.block_hash,
            lane.frontier.result,
        );
        Ok(OriginalLaneRow {
            lane: record.lane,
            dataspace: record.dataspace,
            incarnation: record.incarnation,
            instance: instance.0,
            committee,
            epoch,
            retired_at: lane.retired_at,
            frames: tip.0,
            tip,
            cursor: kept.then_some(tip),
            last_merge: lane.last_merge,
            unexecuted: hashes.difference(&self.executed).copied().collect(),
        })
    }
}

fn genesis(network: &NetworkId, record: &SumeragiLaneRecord) -> SumeragiLaneFrontier {
    SumeragiLaneFrontier {
        height: 0,
        block_hash: lane_genesis_hash(network, record).0,
        result: lane_genesis_result(record).0,
    }
}

fn committee_digest(lane: &CutLane) -> [u8; 32] {
    chain_hash(&iroha_sumeragi::preimage::committee_digest_preimage(
        &lane.config().committee,
    ))
    .0
}

/// Authenticate every frame of one incarnation, from its genesis to `record.merged`, and
/// return the entrypoint hashes of all its blocks.
pub(in crate::sumeragi) fn verify_frames(
    record: &SumeragiLaneRecord,
    authority: CutLane,
    network: &NetworkId,
    crypto: &SharedCrypto,
    stores: &Path,
) -> Result<BTreeSet<[u8; 32]>, String> {
    let tip = record.merged;
    let instance = authority.instance();
    require_exact_heights(&stores.join(hex::encode(instance.0)), tip.height)?;
    let config = authority.config().clone();
    let schedule: Arc<dyn AvailabilitySchedule> = Arc::new(authority);
    let budget = AllocationBudget::new(READ_BUDGET);
    let mut parent = genesis(network, record);
    let mut hashes = BTreeSet::new();
    for height in 1..=tip.height {
        let located = |error: String| format!("lane block {height}: {error}");
        let mut read = LaneFrameRead::open(
            &LaneFrameRead::path(stores, instance, height),
            height,
            Arc::clone(crypto),
            budget.clone(),
            Arc::clone(&schedule),
        )
        .map_err(|error| located(error.to_string()))?;
        let until = Instant::now() + READ_PATIENCE;
        let (body, qc) = loop {
            match read.poll() {
                // The read keeps its place. This says nothing about the frame.
                Err(error) if error.io_kind() == io::ErrorKind::WouldBlock => {
                    if Instant::now() > until {
                        return Err(located(format!("no answer yet, not refused: {error}")));
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
                answer => break answer.map_err(|error| located(error.to_string()))?,
            }
        };
        let header = body.header();
        if (header.parent_hash, header.parent_result)
            != (Hash32(parent.block_hash), Hash32(parent.result))
        {
            return Err(located("does not extend the block before it".into()));
        }
        let batch = OriginalBatch::read(body.payload().as_slice(), &config, qc.result)
            .map_err(|error| located(error.to_string()))?;
        hashes.extend(
            batch
                .tx_hashes
                .into_iter()
                .map(|hash| <[u8; 32]>::from(Hash::from(hash))),
        );
        parent = SumeragiLaneFrontier {
            height,
            block_hash: qc.block_hash.0,
            result: qc.result.0,
        };
    }
    if parent == tip {
        Ok(hashes)
    } else {
        Err("the last lane block is not the merge cursor".into())
    }
}

/// Require exactly the frames 1 to `tip` in a store folder. A lane without blocks may have no
/// folder.
fn require_exact_heights(folder: &Path, tip: u64) -> Result<(), String> {
    if tip == 0 && !folder.exists() {
        return Ok(());
    }
    let mut heights = BTreeSet::new();
    for name in names(folder)? {
        // The store's own lock and an unfinished write that the original release left behind.
        // The archive suffix is case-sensitive even on a case-insensitive file system.
        if name == ".custody.lock" || name.as_bytes().ends_with(b".tmp") {
            continue;
        }
        let height = name
            .split_once('.')
            .and_then(|(digits, _)| digits.parse::<u64>().ok())
            .filter(|height| *height != 0 && frame_name(*height) == name)
            .ok_or_else(|| format!("{name} is no lane block"))?;
        if height > tip {
            return Err(format!(
                "lane block {height} lies above the merge cursor {tip}"
            ));
        }
        heights.insert(height);
    }
    match (1..=tip).find(|height| !heights.contains(height)) {
        Some(missing) => Err(format!("lane block {missing} is missing")),
        None => Ok(()),
    }
}

fn names(folder: &Path) -> Result<Vec<String>, String> {
    let located = |error: io::Error| format!("{}: {error}", folder.display());
    std::fs::read_dir(folder)
        .map_err(located)?
        .map(|entry| {
            entry
                .map_err(located)?
                .file_name()
                .into_string()
                .map_err(|_| "a file name is not text".to_owned())
        })
        .collect()
}

fn proof(archive: &Path, height: u64) -> Result<SumeragiFinalityProof, String> {
    let path = archive.join(format!("{height}.norito"));
    let located = |error: io::Error| format!("{}: {error}", path.display());
    if !path.symlink_metadata().map_err(located)?.is_file() {
        return Err(format!("{} is no regular file", path.display()));
    }
    let mut bytes = Vec::new();
    File::open(&path)
        .map_err(located)?
        .take(PROOF_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(located)?;
    if bytes.len() > PROOF_LIMIT {
        return Err(format!("{} is too large", path.display()));
    }
    let proof: SumeragiFinalityProof =
        norito::decode_canonical_with_limits(&bytes, norito::canonical_decode_limits(bytes.len()))
            .map_err(|error| format!("{}: {error}", path.display()))?;
    if proof.height() == height {
        Ok(proof)
    } else {
        Err(format!("{} holds another height", path.display()))
    }
}

/// The lane State that the certified block of `header` committed to.
fn certified_lanes(
    contexts: &NativeContextArchive,
    network: NetworkId,
    header: &BlockHeader,
    commitment: &ExecutionResultCommitment,
) -> Result<SumeragiLaneState, String> {
    let (height, hash) = (header.height().get(), header.hash());
    let bytes = contexts
        .read_exact(height, hash)
        .map_err(|error| format!("native context: {error}"))?;
    let malformed = |error: norito::Error| format!("native context: {error}");
    let (at, carrier, payload) = lane_context_fields(bytes.as_slice()).map_err(malformed)?;
    let root = commitment.execution.ordinary_writes_root;
    if (at, carrier) != (height, hash)
        || commitment.height != height
        || commitment.schedule.current.network_id != network
        || !commitment.native_lanes.verify(network, height, root)
        || !commitment
            .native_lanes
            .matches_state_payload(network, height, payload)
            .map_err(malformed)?
    {
        return Err("the native context is not the one its block certified".into());
    }
    decode(payload).map_err(malformed)
}

/// Decode one complete canonical field.
fn decode<T>(bytes: &[u8]) -> Result<T, norito::Error>
where
    T: for<'de> ncore::DeserializePayload<'de> + ncore::SerializePayload,
{
    ncore::with_decode_limits_scope(norito::canonical_decode_limits(bytes.len()), || {
        let _flags = ncore::DecodeFlagsGuard::enter(ncore::default_encode_flags());
        super::exact(bytes)
    })
}

/// The entrypoint hashes of one authenticated global block, merged lane transactions included.
/// The header commits to the list. The signed genesis carries no routing context; it precedes
/// every lane.
fn entrypoints(wire: &[u8], header: &BlockHeader) -> Result<Vec<[u8; 32]>, String> {
    let malformed = |error: norito::Error| format!("block entries: {error}");
    let context = context_field(wire).map_err(malformed)?;
    let context = decode::<Option<BlockExecutionContextBundle>>(context).map_err(malformed)?;
    let hashes = context
        .iter()
        .flat_map(|context| &context.external)
        .map(|entry| entry.entrypoint_hash)
        .collect::<Vec<_>>();
    let root = MerkleTree::root_from_typed_leaves(hashes.iter().copied());
    if root != header.merkle_root() && !(context.is_none() && header.height().get() == 1) {
        return Err("block entries differ from the header".into());
    }
    Ok(hashes
        .into_iter()
        .map(|hash: HashOf<_>| Hash::from(hash).into())
        .collect())
}

/// The bytes of the execution context: the last field of the block's payload.
fn context_field(wire: &[u8]) -> Result<&[u8], norito::Error> {
    let block = wire
        .get(1 + ncore::Header::SIZE..)
        .ok_or(norito::Error::LengthMismatch)?;
    let _flags = ncore::DecodeFlagsGuard::enter(ncore::default_encode_flags());
    let mut offset = 0;
    field_range(block, &mut offset)?;
    let payload = &block[field_range(block, &mut offset)?];
    let mut offset = 0;
    let mut last = 0..0;
    for _ in 0..PAYLOAD_FIELDS {
        last = field_range(payload, &mut offset)?;
    }
    if offset == payload.len() {
        Ok(&payload[last])
    } else {
        Err(norito::Error::LengthMismatch)
    }
}

/// Header, entries, five fields that lanes do not read, execution context.
const PAYLOAD_FIELDS: usize = 8;

/// The current lane State inside a State text, without reading its other members.
fn state_lanes(state: &str) -> Result<SumeragiLaneState, String> {
    let lanes = ["world", "sumeragi_lanes", "blocks"]
        .iter()
        .try_fold(state, |text, name| member(text, name))?;
    json::from_str(lanes).map_err(|error| format!("State lanes: {error}"))
}

/// The unchanged text of one member of a JSON object.
fn member<'a>(text: &'a str, name: &str) -> Result<&'a str, String> {
    let read = || -> Result<Option<&'a str>, json::Error> {
        let mut parser = Parser::new(text);
        let mut map = MapVisitor::new(&mut parser)?;
        let mut found = None;
        while let Some(key) = map.next_key()? {
            let wanted = matches!(key, KeyRef::Borrowed(key) if key == name);
            let value = map.parse_value_with_parser(|parser| {
                parser.skip_ws();
                let start = parser.position();
                parser.skip_value_lexical()?;
                Ok(&text[start..parser.position()])
            })?;
            if wanted && found.replace(value).is_some() {
                return Ok(None);
            }
        }
        map.finish()?;
        Ok(found)
    };
    read()
        .map_err(|error| format!("State text: {error}"))?
        .ok_or_else(|| format!("the State needs exactly one member {name}"))
}

#[cfg(test)]
#[path = "table_tests.rs"]
mod tests;
