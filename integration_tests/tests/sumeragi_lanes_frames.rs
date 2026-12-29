//! Certified lane frames on the disks of stopped validators (`specs/sumeragi_lanes.md` §4.5).
//!
//! A lane store keeps one immutable file per lane height. The production reader authenticates
//! every file here, under authority taken from the signed genesis and the globally certified
//! lane record, never from the file. Only byte and file identity across a restart are compared
//! directly.

use super::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Read as _},
    path::Path,
    sync::Arc,
};

use eyre::{WrapErr as _, ensure, eyre};
use iroha::data_model::{sumeragi_lanes::SumeragiLaneFrontier, transaction::TransactionEntrypoint};
use iroha_allocation::AllocationBudget;
use iroha_core::{
    execution_attempt::ExecutionAttemptError,
    sumeragi::{
        availability_schedule::AvailabilitySchedule,
        crypto::BlsCrypto,
        lanes::{
            LaneBatch, evidence::verify_lane_certificate, lane_genesis_hash, lane_genesis_result,
            lane_height_config, lane_instance, store::LaneFrameRead,
        },
    },
};
use iroha_fs::FileIdentity;
use iroha_sumeragi::{
    availability::SourceConfig,
    types::{Hash32, HeightConfig},
};

/// Memory for reading back one small fixture frame at a time.
const READ_BUDGET_BYTES: usize = 64 * 1024 * 1024;

/// One frame file as a stopped validator holds it. A copy with equal bytes is another file.
#[derive(Clone, Debug, PartialEq, Eq)]
struct FrameFile {
    identity: FileIdentity,
    bytes: Vec<u8>,
}

/// The decision one authenticated frame certifies, and the external inputs it carries.
#[derive(PartialEq, Eq)]
struct CertifiedFrame {
    block_hash: Hash32,
    result: Hash32,
    inputs: Vec<InputHash>,
}

/// The complete lane history of one stopped validator; entry `i` belongs to lane height `i + 1`.
pub(super) struct StoppedLane {
    files: Vec<FrameFile>,
    frames: Vec<CertifiedFrame>,
}

/// The pinned committee and parameters of the whole incarnation, for the production reader.
struct PinnedLane {
    instance: Hash32,
    config: HeightConfig,
}

impl AvailabilitySchedule for PinnedLane {
    fn instance(&self) -> Hash32 {
        self.instance
    }

    fn lane_cut_tip(&self) -> Option<iroha_core::sumeragi::lanes::original::LaneCutTip> {
        // This test creates the whole incarnation from fresh genesis. Frame one
        // already uses the current encoding and has no archived Taira predecessor.
        None
    }

    fn height_config(
        &self,
        _height: u64,
    ) -> Result<Option<SourceConfig>, ExecutionAttemptError<io::Error>> {
        Ok(Some(self.config.clone().into()))
    }
}

/// `q = n - f` for `n = 3f + 1` (`specs/sumeragi.md` §1), computed apart from the code under test.
fn exact_quorum(committee: usize) -> usize {
    committee - (committee - 1) / 3
}

fn frame_name(height: u64) -> String {
    format!("{height:020}.frame")
}

/// Read every frame file of one lane instance; the heights must run from one without a gap.
fn read_frame_files(directory: &Path) -> Result<Vec<FrameFile>> {
    let mut paths = BTreeSet::new();
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if path.extension().is_some_and(|suffix| suffix == "frame") {
            paths.insert(path);
        }
    }
    paths
        .into_iter()
        .zip(1_u64..)
        .map(|(path, height)| {
            ensure!(
                path == directory.join(frame_name(height)),
                "lane store holds {} where height {height} belongs",
                path.display()
            );
            let mut file = File::open(path)?;
            let identity = FileIdentity::of(&file)?;
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)?;
            Ok(FrameFile { identity, bytes })
        })
        .collect()
}

/// A restart keeps every earlier frame file as it was, and new work only adds files.
fn require_appended(before: &[FrameFile], after: &[FrameFile]) -> Result<()> {
    for (index, original) in before.iter().enumerate() {
        let height = index + 1;
        let current = after
            .get(index)
            .ok_or_else(|| eyre!("the restart lost lane frame {height}"))?;
        ensure!(
            current.bytes == original.bytes,
            "the restart changed the bytes of lane frame {height}"
        );
        ensure!(
            current.identity == original.identity,
            "the restart replaced the file of lane frame {height}"
        );
    }
    ensure!(
        after.len() > before.len(),
        "new lane work added no frame after height {}",
        before.len()
    );
    Ok(())
}

/// Authenticate every lane frame `peer` holds and find `input` within its merged prefix.
fn inspect(
    network: &Network,
    peer: &NetworkPeer,
    record: &SumeragiLaneRecord,
    input: InputHash,
) -> Result<StoppedLane> {
    ensure!(
        !peer.is_running(),
        "frames are read from stopped peers only"
    );
    let genesis = network.genesis();
    let committee: BTreeMap<_, _> = record
        .committee
        .iter()
        .map(|member| (member.peer.public_key().clone(), member.pop.clone()))
        .collect();
    ensure!(
        committee == iroha_genesis::signed_genesis_validator_pops(&genesis.0)?
            && committee.len() == network.peers().len()
            && committee.len() == record.committee.len(),
        "the lane committee differs from the signed genesis validators"
    );
    let quorum = exact_quorum(committee.len());

    let crypto = Arc::new(BlsCrypto::new());
    crypto
        .admit_committee(
            record
                .committee
                .iter()
                .map(|member| (member.peer.public_key(), member.pop.as_slice())),
        )
        .map_err(|(index, error)| eyre!("lane member {index}: {error}"))?;
    let (network_id, chain_id) = (network.network_id(), network.chain_id());
    let instance = lane_instance(&*crypto, &network_id, chain_id.as_ref(), record);
    let schedule: Arc<dyn AvailabilitySchedule> = Arc::new(PinnedLane {
        instance,
        config: lane_height_config(record)?,
    });
    ensure!(
        schedule.lane_cut_tip().is_none(),
        "unexpected archived lane prefix"
    );
    let directory = peer
        .kura_store_dir()
        .join("lanes")
        .join(hex::encode(instance.0));
    let files = read_frame_files(&directory)?;

    let budget = AllocationBudget::new(READ_BUDGET_BYTES);
    let mut predecessor = SumeragiLaneFrontier {
        height: 0,
        block_hash: lane_genesis_hash(&network_id, record).0,
        result: lane_genesis_result(record).0,
    };
    let mut frames = Vec::with_capacity(files.len());
    for height in (1_u64..).take(files.len()) {
        let (body, certificate) = LaneFrameRead::open(
            &directory.join(frame_name(height)),
            height,
            crypto.clone(),
            budget.clone(),
            Arc::clone(&schedule),
        )?
        .poll()
        .wrap_err_with(|| format!("lane frame {height}"))?;
        verify_lane_certificate(
            record,
            &network_id,
            chain_id.as_ref(),
            &predecessor,
            &body,
            &certificate,
        )
        .wrap_err_with(|| format!("lane frame {height}"))?;
        let signers: Vec<_> = certificate.signers.ones().collect();
        ensure!(
            signers.len() == quorum,
            "lane frame {height} is certified by {signers:?}, not by exactly {quorum}"
        );
        eprintln!(
            "seat {} holds lane {LANE} frame {height}, certified by {signers:?}",
            peer.id()
        );
        let inputs = LaneBatch::from_payload(body.payload().as_slice())?
            .transactions
            .iter()
            .filter_map(|input| match input {
                TransactionEntrypoint::External(signed) => Some(signed.hash()),
                _ => None,
            })
            .collect();
        predecessor = SumeragiLaneFrontier {
            height,
            block_hash: certificate.block_hash.0,
            result: certificate.result.0,
        };
        frames.push(CertifiedFrame {
            block_hash: certificate.block_hash,
            result: certificate.result,
            inputs,
        });
    }

    // A global block commits only after the lane frames it merges are durable on that peer.
    let merged = usize::try_from(record.merged.height)?;
    let tip = merged
        .checked_sub(1)
        .and_then(|index| frames.get(index))
        .ok_or_else(|| eyre!("{} frames under merged height {merged}", frames.len()))?;
    ensure!(
        (tip.block_hash.0, tip.result.0) == (record.merged.block_hash, record.merged.result),
        "lane frame {merged} is not the frame the global chain merged"
    );
    ensure!(
        frames[..merged]
            .iter()
            .any(|frame| frame.inputs.contains(&input)),
        "no merged lane frame carries input {input}"
    );
    Ok(StoppedLane { files, frames })
}

/// Stop every validator cleanly and authenticate all lane frames each of them holds.
pub(super) fn stop_and_inspect(
    network: &Network,
    rt: &Runtime,
    work: &LaneWork,
) -> Result<Vec<StoppedLane>> {
    for peer in network.peers() {
        rt.block_on(stop_lane_peer(peer))?;
    }
    ensure!(
        work.records.len() == network.peers().len(),
        "a validator has no lane record"
    );
    let lanes = network
        .peers()
        .iter()
        .zip(&work.records)
        .map(|(peer, record)| {
            inspect(network, peer, record, work.input)
                .wrap_err_with(|| format!("lane {LANE} on seat {}", peer.id()))
        })
        .collect::<Result<Vec<_>>>()?;
    // Seats may hold different exact quorums for one height, but never different decisions.
    for pair in lanes.windows(2) {
        ensure!(
            pair[0]
                .frames
                .iter()
                .zip(&pair[1].frames)
                .all(|(left, right)| left == right),
            "validators hold different certified lane blocks at one height"
        );
    }
    Ok(lanes)
}

/// Compare two stops of the same validators: the restart between them kept every frame file, and
/// `input`, submitted after it, is certified by a frame that was not there before.
pub(super) fn require_restart_appended(
    before: &[StoppedLane],
    after: &[StoppedLane],
    input: InputHash,
) -> Result<()> {
    ensure!(
        !before.is_empty() && before.len() == after.len(),
        "the two stops cover different validators"
    );
    for (seat, (before, after)) in before.iter().zip(after).enumerate() {
        require_appended(&before.files, &after.files)
            .wrap_err_with(|| format!("lane {LANE} on validator {seat}"))?;
        ensure!(
            after.frames[before.frames.len()..]
                .iter()
                .any(|frame| frame.inputs.contains(&input)),
            "validator {seat} has no new lane frame for input {input}"
        );
    }
    Ok(())
}

#[test]
fn restarted_lane_files_must_be_the_original_files_plus_new_ones() -> Result<()> {
    assert_eq!([4, 7, 31].map(exact_quorum), [3, 5, 21]);

    let store = tempfile::tempdir()?;
    let path = |height| store.path().join(frame_name(height));
    fs::write(store.path().join(".custody.lock"), b"")?;
    fs::write(path(1), b"first certified frame")?;
    fs::write(path(2), b"second certified frame")?;
    let before = read_frame_files(store.path())?;
    assert_eq!(before.len(), 2);
    let refusal = |after: &[FrameFile]| require_appended(&before, after).unwrap_err().to_string();

    assert!(refusal(&before).contains("added no frame"));
    fs::write(path(3), b"new certified frame")?;
    let after = read_frame_files(store.path())?;
    require_appended(&before, &after)?;

    // One changed byte in the same file, whichever retained frame it hits.
    for height in [1_usize, 2] {
        let mut changed = after.clone();
        changed[height - 1].bytes[0] ^= 1;
        assert!(refusal(&changed).contains(&format!("changed the bytes of lane frame {height}")));
    }
    assert!(refusal(&after[..1]).contains("lost lane frame 2"));

    // Equal bytes written again are a rewrite, not custody of the original.
    let rewritten = store.path().join("rewritten");
    fs::write(&rewritten, &before[0].bytes)?;
    fs::rename(&rewritten, path(1))?;
    let replaced = read_frame_files(store.path())?;
    assert_eq!(replaced[0].bytes, before[0].bytes);
    assert!(refusal(&replaced).contains("replaced the file of lane frame 1"));

    fs::remove_file(path(2))?;
    assert!(read_frame_files(store.path()).is_err(), "a gap is refused");
    Ok(())
}
