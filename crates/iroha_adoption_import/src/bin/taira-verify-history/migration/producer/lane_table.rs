//! Derive the table of original lanes that the validators approve with the cut.
//!
//! There is one row for every lane incarnation that ever existed up to the cut: active,
//! retired or empty. A lane may have several. The rows hold decoded values only. Seats
//! keep different valid certificates for the same block, so a file digest would differ
//! between them without any difference in content.
//!
//! The merge references come from the authenticated archive. The State adds incarnations
//! without blocks. It forgets a retired lane some time after its retirement, so the number
//! of rows must equal the State's own count of all incarnations ever created.

use iroha_data_model::sumeragi_lanes::{
    SumeragiLaneCustody, SumeragiLaneFrontier, SumeragiLaneMerge, SumeragiLanePolicy,
    SumeragiLaneRecord, SumeragiLaneState,
};
use iroha_model_base::topology::LaneId;
use sha2::{Digest as _, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

#[path = "lane_table/command.rs"]
mod command;
#[path = "lane_table/encoding.rs"]
mod encoding;
#[path = "lane_table/frames.rs"]
mod frames;
pub(in crate::migration) use command::run;
use frames::{Checked, Created, Digest, Frame, Identity};

const LOCK: &str = ".custody.lock";
const EXTENSION: &str = ".frame";

/// A block of a lane, or its genesis at height 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Tip {
    pub(super) height: u64,
    pub(super) hash: Digest,
    pub(super) result: Digest,
}

impl From<&SumeragiLaneFrontier> for Tip {
    fn from(frontier: &SumeragiLaneFrontier) -> Self {
        Self {
            height: frontier.height,
            hash: frontier.block_hash,
            result: frontier.result,
        }
    }
}

/// Whether an incarnation still takes blocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Life {
    Active,
    /// Retired at this global height. `None` once the State has forgotten the height.
    Retired(Option<u64>),
}

/// One lane incarnation at the cut.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Row {
    pub(super) lane: u32,
    pub(super) dataspace: u64,
    pub(super) incarnation: Digest,
    pub(super) instance: Digest,
    pub(super) committee: Digest,
    /// The incarnation's only epoch is number 0. This is its context.
    pub(super) epoch_context: Digest,
    pub(super) created_at: u64,
    pub(super) life: Life,
    pub(super) frames: u64,
    pub(super) tip: Tip,
    /// Where the State stands, always equal to `tip`. `None` exactly when the State holds
    /// neither a record nor an obligation of this incarnation any more.
    pub(super) cursor: Option<Tip>,
    /// Global height of the last block that merged this incarnation.
    pub(super) last_merge: Option<u64>,
    /// Certified transactions that the global chain never executed: their number and the
    /// SHA-256 of their sorted hashes.
    pub(super) never_executed: (u64, Digest),
}

/// The authenticated facts of the original global chain at the cut.
pub(super) struct Source<'a> {
    pub(super) network: Digest,
    pub(super) chain: &'a str,
    pub(super) state: &'a SumeragiLaneState,
    /// The policy in the signed genesis, then the one in the State. A retired incarnation
    /// has no record any more, so one of these must give its fixed fields.
    pub(super) policies: [&'a SumeragiLanePolicy; 2],
    /// Every merge in the archive with the height of its global block, ascending.
    pub(super) merges: &'a [(u64, SumeragiLaneMerge)],
    /// Hash of an archived global block. `None` above the cut.
    pub(super) global: &'a dyn Fn(u64) -> Option<Digest>,
    /// Whether the State's transaction index holds this entrypoint hash.
    pub(super) executed: &'a dyn Fn(&Digest) -> bool,
}

#[derive(Default)]
struct Known<'a> {
    record: Option<&'a SumeragiLaneRecord>,
    custody: Option<&'a SumeragiLaneCustody>,
    merges: Vec<(u64, &'a SumeragiLaneMerge)>,
}

fn known<'a>(source: &Source<'a>) -> Checked<BTreeMap<(LaneId, Digest), Known<'a>>> {
    let mut all = BTreeMap::<_, Known<'_>>::new();
    for record in source.state.lanes.iter() {
        let slot = all.entry((record.lane, record.incarnation)).or_default();
        if slot.record.replace(record).is_some() {
            return Err(format!(
                "lane {}: two records of one incarnation",
                record.lane
            ));
        }
    }
    for custody in source.state.custody.iter() {
        let slot = all.entry((custody.lane, custody.incarnation)).or_default();
        if slot.custody.replace(custody).is_some() {
            return Err(format!(
                "lane {}: two obligations of one incarnation",
                custody.lane
            ));
        }
    }
    for (height, merge) in source.merges {
        all.entry((merge.lane, merge.incarnation))
            .or_default()
            .merges
            .push((*height, merge));
    }
    let owners: BTreeSet<_> = all.keys().map(|(_, incarnation)| incarnation).collect();
    if owners.len() != all.len() {
        return Err("one incarnation names two lanes".into());
    }
    if all.len() as u64 != source.state.incarnations {
        return Err(format!(
            "{} lane incarnations are known, but the State counts {}. One without blocks was \
             forgotten after its retirement and cannot be described",
            all.len(),
            source.state.incarnations
        ));
    }
    Ok(all)
}

fn hex_name(instance: &Digest) -> String {
    instance.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Names of a store's frames. They must run from 1 without a gap or another file.
fn names(store: &Path) -> Checked<Vec<String>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(store).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| "a file name is not text")?;
        if name == LOCK {
            continue;
        }
        if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            return Err(format!("{name} is no regular file"));
        }
        found.push(name);
    }
    found.sort_unstable();
    for (index, name) in found.iter().enumerate() {
        if *name != format!("{:020}{EXTENSION}", index + 1) {
            return Err(format!("{name} is not frame {}", index + 1));
        }
    }
    Ok(found)
}

/// Verify a complete store. A missing folder is a store without frames. The caller compares
/// the tip with the cursor, so this cannot hide a lost store.
fn read(
    identity: &Identity,
    store: &Path,
    global: &dyn Fn(u64) -> Option<Digest>,
) -> Checked<Vec<Frame>> {
    if !store.try_exists().map_err(|error| error.to_string())? {
        return Ok(Vec::new());
    }
    let mut verified = Vec::<Frame>::new();
    for name in names(store)? {
        let bytes = fs::read(store.join(&name)).map_err(|error| format!("{name}: {error}"))?;
        let frame = frames::verify(identity, verified.last(), &bytes, global)
            .map_err(|error| format!("{name}: {error}"))?;
        verified.push(frame);
    }
    Ok(verified)
}

/// Follow the merge references of one incarnation and return the last one.
fn merged(known: &Known<'_>, frames: &[Frame]) -> Checked<Option<(u64, Tip)>> {
    let mut last = None::<(u64, Tip)>;
    for (height, merge) in &known.merges {
        let (before, from) = last.map_or((0, 1), |(before, tip)| (before, tip.height + 1));
        let frame = usize::try_from(merge.to)
            .ok()
            .and_then(|to| to.checked_sub(1))
            .and_then(|index| frames.get(index));
        let tip = Tip {
            height: merge.to,
            hash: merge.tip_hash,
            result: merge.tip_result,
        };
        if *height <= before
            || merge.from != from
            || merge.to < merge.from
            || frame.is_none_or(|frame| tip_of(frame) != tip || frame.anchor >= *height)
        {
            return Err(format!(
                "the merge of blocks {} to {} at global height {height} does not match the frames",
                merge.from, merge.to
            ));
        }
        last = Some((*height, tip));
    }
    Ok(last)
}

fn tip_of(frame: &Frame) -> Tip {
    Tip {
        height: frame.height,
        hash: frame.hash,
        result: frame.result,
    }
}

fn unexecuted(frames: &[Frame], executed: &dyn Fn(&Digest) -> bool) -> (u64, Digest) {
    let hashes: BTreeSet<_> = frames
        .iter()
        .flat_map(|frame| &frame.transactions)
        .filter(|hash| !executed(hash))
        .collect();
    let mut digest = Sha256::new();
    for hash in &hashes {
        digest.update(hash);
    }
    (hashes.len() as u64, digest.finalize().into())
}

/// The possible fixed fields of an incarnation. Only its record is certain.
fn candidates(
    source: &Source<'_>,
    lane: LaneId,
    incarnation: Digest,
    known: &Known<'_>,
) -> Checked<Vec<Created>> {
    let counters = source.state.incarnations;
    let is_own = |created: &Created| {
        let id = (created.0, created.1, created.2);
        frames::created_at(&source.network, id, created.6..=created.6, counters).is_some()
    };
    let mut found = Vec::new();
    if let Some(record) = known.record {
        found.push(frames::recorded(record));
    } else {
        let first_merge = known.merges.first().map_or(0, |(height, _)| *height);
        let heights = known.custody.map_or(1..=first_merge, |custody| {
            custody.created_at..=custody.created_at
        });
        for policy in source.policies {
            let Some(fixed) = policy.fixed.iter().find(|fixed| fixed.lane == lane) else {
                continue;
            };
            let id = (lane, fixed.dataspace, incarnation);
            let created = frames::created_at(&source.network, id, heights.clone(), counters)
                .and_then(|height| frames::listed(policy, lane, incarnation, height));
            if let Some(created) = created
                && !found.contains(&created)
            {
                found.push(created);
            }
        }
    }
    found.retain(is_own);
    if found.is_empty() {
        return Err("neither its record nor a known policy gives its identity".into());
    }
    Ok(found)
}

/// Verify the store of `created`, which names the store as well.
fn open(
    source: &Source<'_>,
    known: &Known<'_>,
    created: &Created,
    stores: &Path,
) -> Checked<(Identity, String, Vec<Frame>)> {
    let identity = Identity::new(&source.network, source.chain, created)?;
    if known
        .custody
        .is_some_and(|custody| custody.instance != identity.instance)
    {
        return Err("its obligation names another instance".into());
    }
    let folder = hex_name(&identity.instance);
    let frames = read(&identity, &stores.join(&folder), source.global)?;
    Ok((identity, folder, frames))
}

fn row(
    source: &Source<'_>,
    lane: LaneId,
    incarnation: Digest,
    known: &Known<'_>,
    stores: &Path,
) -> Checked<(Row, String, Vec<Frame>)> {
    if let Some(height) = known.record.and_then(|record| record.closing) {
        return Err(format!(
            "it is closing since global height {height}. The cut must wait until it retires"
        ));
    }
    let candidates = candidates(source, lane, incarnation, known)?;
    let [created] = candidates.as_slice() else {
        // The committee's own signatures would have to choose. No original lane needs this.
        return Err("the known policies give it more than one identity".into());
    };
    let (identity, folder, verified) = open(source, known, created, stores)?;
    let life = match (known.record, known.custody) {
        (Some(_), _) => Life::Active,
        (None, Some(custody)) => Life::Retired(Some(
            custody
                .retired_at
                .ok_or("it has no record, but the State does not call it retired")?,
        )),
        (None, None) => Life::Retired(None),
    };
    let genesis = Tip {
        height: 0,
        hash: identity.genesis,
        result: identity.context,
    };
    let tip = verified.last().map_or(genesis, tip_of);
    let last = merged(known, &verified)?;
    let cursor = last.map_or(genesis, |(_, tip)| tip);
    let recorded = known.record.map(|record| Tip::from(&record.merged));
    let kept = known.custody.map(|custody| Tip::from(&custody.merged));
    if recorded.into_iter().chain(kept).any(|tip| tip != cursor) {
        return Err("the State's cursor differs from the archived merges".into());
    }
    if let (Some(record), Some((height, _))) = (known.record, last)
        && record.merged_at != height
    {
        return Err("the State names another last merge".into());
    }
    if tip != cursor {
        return Err(format!(
            "its store ends at block {}, but the global chain merged up to {}",
            tip.height, cursor.height
        ));
    }
    let row = Row {
        lane: lane.as_u32(),
        dataspace: created.1.as_u64(),
        incarnation,
        instance: identity.instance,
        committee: identity.committee,
        epoch_context: identity.context,
        created_at: created.6,
        life,
        frames: verified.len() as u64,
        tip,
        cursor: recorded.or(kept),
        last_merge: last.map(|(height, _)| height),
        never_executed: unexecuted(&verified, source.executed),
    };
    Ok((row, folder, verified))
}

/// Refuse a cut at which a lane of the current policy takes no blocks.
fn all_open(source: &Source<'_>) -> Checked<()> {
    let [_, current] = source.policies;
    for fixed in &current.fixed {
        let records = source.state.lanes.iter().filter(|r| r.lane == fixed.lane);
        if records.count() != 1 {
            return Err(format!("lane {} is not open at the cut", fixed.lane));
        }
    }
    Ok(())
}

/// Verify one seat's complete lane stores and derive the rows, ordered by lane and incarnation.
/// Each row comes with its verified frames.
///
/// Every seat runs this over its own frames. The rows of all seats must be equal.
///
/// # Errors
///
/// Names the lane, and the frame if there is one, for: a frame that does not verify, a gap or
/// an additional file, a store tip that differs from the State's cursor, a merge that does not
/// match, a closing lane, a store of an unknown lane, and an incarnation that cannot be
/// described.
pub(super) fn derive(source: &Source<'_>, stores: &Path) -> Checked<Vec<(Row, Vec<Frame>)>> {
    all_open(source)?;
    let mut rows = Vec::new();
    let mut expected = BTreeSet::new();
    for ((lane, incarnation), known) in known(source)? {
        let name = hex_name(&incarnation);
        let (row, folder, frames) = row(source, lane, incarnation, &known, stores)
            .map_err(|error| format!("lane {lane}, incarnation {}: {error}", &name[..16]))?;
        expected.insert(folder);
        rows.push((row, frames));
    }
    for entry in fs::read_dir(stores).map_err(|error| error.to_string())? {
        let name = entry.map_err(|error| error.to_string())?.file_name();
        if name.to_str().is_none_or(|name| !expected.contains(name)) {
            return Err(format!("{}: no known lane owns this store", name.display()));
        }
    }
    Ok(rows)
}

#[cfg(test)]
#[path = "lane_table/tests.rs"]
mod tests;
