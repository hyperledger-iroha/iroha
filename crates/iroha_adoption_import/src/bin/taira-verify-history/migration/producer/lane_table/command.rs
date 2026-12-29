//! `lane-table`: one seat's rows from the original archive, the State and its own stores.

use super::{Digest, Life, Row, Source, derive, encoding, frames::Frame};
use crate::{
    Path, Result, digest,
    migration::{destination, directory, read},
    proof,
};
use iroha_adoption_import::OLD_SNAPSHOT_LIMIT;
use iroha_crypto::Hash;
use iroha_data_model::{
    sumeragi_finality::taira_history::TairaOriginV1,
    sumeragi_lanes::{
        SumeragiLaneMerge, SumeragiLaneMergeSection, SumeragiLanePolicy, SumeragiLaneState,
    },
};
use norito::json::{self, KeyRef, MapVisitor, Parser};
use sha2::{Digest as _, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
};

const USAGE: &str = "usage: taira-verify-history --migration lane-table ARCHIVE A A_BLOCK \
    A_RESULT SNAPSHOT SNAPSHOT_SHA256 LANE_STORES NEW_DIR";

/// Members of a JSON object with their unchanged text.
fn members(input: &str) -> Result<BTreeMap<&str, &str>> {
    let mut parser = Parser::new(input);
    let mut map = MapVisitor::new(&mut parser)?;
    let mut found = BTreeMap::new();
    while let Some(key) = map.next_key()? {
        let KeyRef::Borrowed(name) = key else {
            return Err("a State member has an escaped name".into());
        };
        let raw = map.parse_value_with_parser(|parser| {
            parser.skip_ws();
            let start = parser.position();
            parser.skip_value_lexical()?;
            Ok(&input[start..parser.position()])
        })?;
        if found.insert(name, raw).is_some() {
            return Err("a State member occurs twice".into());
        }
    }
    map.finish()?;
    Ok(found)
}

fn member<'a>(input: &'a str, path: &[&str]) -> Result<&'a str> {
    path.iter().try_fold(input, |text, name| {
        members(text)?
            .remove(name)
            .ok_or_else(|| format!("the State has no {name}").into())
    })
}

/// What the lane table needs from the State at the cut.
struct Facts {
    chain: String,
    network: Digest,
    blocks: Vec<Digest>,
    lanes: SumeragiLaneState,
    policy: SumeragiLanePolicy,
    executed: BTreeSet<Digest>,
}

impl Facts {
    fn read(snapshot: &str) -> Result<Self> {
        let state = members(snapshot)?;
        let top = |name| {
            state
                .get(name)
                .copied()
                .ok_or_else(|| format!("the State has no {name}"))
        };
        let world = members(top("world")?)?;
        let table = |name| {
            world
                .get(name)
                .copied()
                .ok_or_else(|| format!("the State has no {name}"))
        };
        let hashes = |text| -> Result<Vec<Digest>> {
            let hashes: Vec<Hash> = json::from_str(text)?;
            Ok(hashes.into_iter().map(Into::into).collect())
        };
        let policy = [
            "blocks",
            "custom",
            SumeragiLanePolicy::PARAMETER_ID_STR,
            "payload",
        ];
        // The index keeps the transactions of the newest block apart from all earlier ones.
        let index = members(top("transactions")?)?;
        let part = |name| {
            index
                .get(name)
                .copied()
                .ok_or("the transaction index is incomplete")
        };
        let mut executed: BTreeSet<_> = hashes(member(part("latest_block")?, &["transactions"])?)?
            .into_iter()
            .collect();
        for name in members(part("blocks")?)?.into_keys() {
            executed.insert(json::from_str::<Hash>(&format!("\"{name}\""))?.into());
        }
        Ok(Self {
            chain: json::from_str(top("chain_id")?)?,
            network: json::from_str::<Hash>(top("network_id")?)?.into(),
            blocks: hashes(top("block_hashes")?)?,
            lanes: json::from_str(member(table("sumeragi_lanes")?, &["blocks", "value"])?)?,
            policy: json::from_str(member(table("parameters")?, &policy)?)?,
            executed,
        })
    }
}

/// What the lane table needs from the authenticated archive.
struct Archive {
    blocks: Vec<Digest>,
    policy: SumeragiLanePolicy,
    merges: Vec<(u64, SumeragiLaneMerge)>,
}

impl Archive {
    /// Authenticate every original block through `last`, which must have this hash and result.
    fn walk(root: &Path, last: u64, tip: (Digest, Digest)) -> Result<Self> {
        directory(root)?;
        let (origin, first) = TairaOriginV1::authenticate_with_lane_merge(&proof(root, 1)?)?;
        let mut selected = origin.genesis_decision();
        let mut blocks = vec![selected.0];
        let policy = origin.lane_policy()?;
        let mut merges = Vec::new();
        let mut keep = |height, section: Option<SumeragiLaneMergeSection>| {
            merges.extend(
                section
                    .into_iter()
                    .flat_map(|section| section.merges)
                    .map(|merge| (height, merge)),
            );
        };
        keep(1, first);
        let mut history = origin.into_history();
        for height in 2..=last {
            let (anchor, section) = history
                .advance_with_lane_merge(&proof(root, height)?)
                .map_err(|error| format!("height {height}: {error}"))?;
            selected = (Hash::from(anchor.block_hash()).into(), anchor.result());
            blocks.push(selected.0);
            keep(height, section);
        }
        directory(root)?;
        if selected != tip {
            return Err("the archive ends at another block or result".into());
        }
        Ok(Self {
            blocks,
            policy,
            merges,
        })
    }
}

fn row_line(row: &Row) -> String {
    let (state, retired) = match row.life {
        Life::Active => ("active", None),
        Life::Retired(height) => ("retired", height),
    };
    let optional = |height: Option<u64>| height.map_or_else(|| "-".to_owned(), |h| h.to_string());
    [
        row.lane.to_string(),
        row.dataspace.to_string(),
        hex::encode(row.incarnation),
        hex::encode(row.instance),
        hex::encode(row.committee),
        "0".to_owned(),
        hex::encode(row.epoch_context),
        row.created_at.to_string(),
        state.to_owned(),
        optional(retired),
        row.frames.to_string(),
        row.tip.height.to_string(),
        hex::encode(row.tip.hash),
        hex::encode(row.tip.result),
        optional(row.cursor.map(|tip| tip.height)),
        row.cursor
            .map_or_else(|| "-".to_owned(), |tip| hex::encode(tip.hash)),
        row.cursor
            .map_or_else(|| "-".to_owned(), |tip| hex::encode(tip.result)),
        optional(row.last_merge),
        row.never_executed.0.to_string(),
        hex::encode(row.never_executed.1),
    ]
    .join("\t")
        + "\n"
}

const ROWS: &str = "lane\tdataspace\tincarnation\tinstance\tcommittee\tepoch\tepoch_context\t\
    created_at\tstate\tretired_at\tframes\ttip_height\ttip_hash\ttip_result\tcursor_height\t\
    cursor_hash\tcursor_result\tlast_merge\tnever_executed\tnever_executed_sha256\n";
const FRAMES: &str = "lane\tinstance\theight\tblock_hash\tresult\tview\tsigners\ttransactions\n";

/// Both files, and the number of frames.
fn text(table: &[(Row, Vec<Frame>)]) -> Result<(String, String, usize)> {
    let mut rows = ROWS.to_owned();
    let mut frames = FRAMES.to_owned();
    let mut count = 0;
    for (row, verified) in table {
        rows.push_str(&row_line(row));
        count += verified.len();
        for frame in verified {
            writeln!(
                frames,
                "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                row.lane,
                hex::encode(row.instance),
                frame.height,
                hex::encode(frame.hash),
                hex::encode(frame.result),
                frame.view,
                frame.signers,
                frame.transactions.len(),
            )?;
        }
    }
    Ok((rows, frames, count))
}

/// Verify one seat's stores against the archive and a pinned State, then publish the table,
/// the same rows as text and the per-frame values in a new private directory. This signs and installs nothing.
pub(in crate::migration) fn run(args: &[String]) -> Result<()> {
    let [
        archive,
        height,
        block,
        result,
        snapshot,
        pin,
        stores,
        output,
    ] = args
    else {
        return Err(USAGE.into());
    };
    let last = height.parse::<u64>()?;
    let tip = (digest(block)?, digest(result)?);
    let [archive, snapshot, stores, output] = [archive, snapshot, stores, output].map(Path::new);
    let sources = [archive, stores, snapshot.parent().ok_or(USAGE)?];
    let (parent, name) = destination(output, &sources)?;
    if output.try_exists()? {
        return Err("expected a new output".into());
    }
    let bytes = read(snapshot, OLD_SNAPSHOT_LIMIT)?;
    if <Digest>::from(Sha256::digest(&bytes)) != digest(pin)? {
        return Err("the State snapshot differs from its independent pin".into());
    }
    let facts = Facts::read(std::str::from_utf8(&bytes)?)?;
    let source = Archive::walk(archive, last, tip)?;
    if facts.blocks != source.blocks || facts.network != source.blocks[0] {
        return Err("the State is not the one at the last archived block".into());
    }
    let table = derive(
        &Source {
            network: facts.network,
            chain: &facts.chain,
            state: &facts.lanes,
            policies: [&source.policy, &facts.policy],
            merges: &source.merges,
            global: &|height| {
                let index = usize::try_from(height.checked_sub(1)?).ok()?;
                source.blocks.get(index).copied()
            },
            executed: &|hash| facts.executed.contains(hash),
        },
        stores,
    )?;
    let encoded = encoding::encode(table.iter().map(|(row, _)| row))?;
    let (rows, frames, count) = text(&table)?;
    parent.publish_private_child(
        name,
        &[
            ("continuing-lanes-verified.norito", encoded.as_slice()),
            ("rows.tsv", rows.as_bytes()),
            ("frames.tsv", frames.as_bytes()),
        ],
    )?;
    parent.revalidate()?;
    println!(
        "verified_lanes={} verified_frames={count} height={last} lanes_sha256={} signed=false",
        table.len(),
        hex::encode(Sha256::digest(&encoded))
    );
    Ok(())
}
