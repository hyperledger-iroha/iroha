//! `records`: show before the freeze that the old records of one seat decode with this release.
//!
//! A restore after the cut reads the record of every old block. `check` compares them all, but
//! it needs the signed choices, so it runs when the network has already stopped. This step needs
//! no choices. Every seat runs it days before, on a private copy of its own store. It writes
//! nothing, also not into the copy. It uses no key: the key in SEAT_CONFIG is replaced.
//!
//! It also names what must be settled before the freeze: the old SoraFS folder in the store, and
//! the end of the epoch, close to which the old network must not stop.
//!
//! It replaces neither `check` nor a complete restore. `check_archived_contexts` says what it
//! leaves out. The stronger replay of the SCCP records starts from the converted State at the
//! last block of the store, and this step has no State.

use super::{
    Path, Result, block_hash, leftovers,
    limits::{copy_limit, old_archive_name},
    network_id, proof, signed,
    source::{HISTORY, node_directory, settings},
};
use iroha_core::{
    kura::taira_append::{TairaArchiveInputs, check_archived_contexts},
    state::{AllocationBudget, upgrade_checkpoint::UpgradeCheckpointV1},
};
use iroha_data_model::sumeragi_finality::{
    pq::{TAIRA_CHAIN_ID_V1, TAIRA_NETWORK_ID_V1},
    taira_history::{
        TairaOriginV1,
        migration::{FOUNDATION_BLOCK, FOUNDATION_HEIGHT},
    },
};
use iroha_fs::PrivateDirectory;
use std::{io::Write as _, num::NonZeroUsize};

/// What the operator names for this step.
pub(super) struct RecordsStep<'a> {
    pub(super) archive: &'a Path,
    /// A private copy of the seat's store, never the store itself.
    pub(super) copy: &'a Path,
    pub(super) config: &'a Path,
    pub(super) node: &'a Path,
    /// The last height to read. ARCHIVE and the copy must reach it.
    pub(super) height: &'a str,
}

pub(super) fn run(step: &RecordsStep<'_>) -> Result<()> {
    node_directory(step.node, step.archive)?;
    let height = last_height(step.height)?;
    let maximum = copy_limit(step.config, step.copy)?;
    writeln!(
        std::io::stdout().lock(),
        "STORE_COPY is another folder than the store that SEAT_CONFIG names."
    )?;
    leftovers::refuse_old_archive(
        step.copy,
        old_archive_name(step.config)?.as_deref(),
        "Leave this folder out of STORE_COPY. After the freeze and before `check`, move it out \
         of STORE too and keep it. If the seats return to the old release, put it back first",
    )?;
    let settings = settings(step.config, step.node)?;
    let budget = AllocationBudget::new(settings.pipeline.ivm_execution_max_bytes);
    let foundation = UpgradeCheckpointV1 {
        height: FOUNDATION_HEIGHT,
        block_hash: block_hash(FOUNDATION_BLOCK),
    };
    let [first, second, third, result] = decode(
        step.archive,
        step.copy,
        height,
        foundation,
        (maximum, &budget),
    )?;
    let last = signed::walk(&step.archive.join(HISTORY), height, |_, _| Ok(()))?;
    let epoch = &last.commitment().schedule.current.authorization;
    let ends = epoch_line(epoch.first_height, epoch.last_height);
    for line in [first, second, third, ends, result] {
        writeln!(std::io::stdout().lock(), "{line}")?;
    }
    Ok(())
}

/// Where the epoch of the last block ends. One committee serves from `first` to `last`.
///
/// `check` refuses the last heights of every epoch and names the next allowed one, but it runs
/// after the freeze. The exact rule belongs to `prepare_at_taira_cut` and is not repeated here.
pub(super) fn epoch_line(first: u64, last: u64) -> String {
    format!(
        "Blocks {first} to {last} are one epoch. Do not stop the old network close to block \
         {last}, or to the last block of a later epoch: the two new blocks would need a beacon \
         pulse or an election there, which this run cannot make. `check` refuses such a stop and \
         names the next allowed block."
    )
}

fn last_height(text: &str) -> Result<u64> {
    text.parse()
        .ok()
        .filter(|height: &u64| *height > FOUNDATION_HEIGHT && height.to_string() == text)
        .ok_or_else(|| format!("HEIGHT must be a plain number above {FOUNDATION_HEIGHT}").into())
}

/// Compare the records of blocks 1 to `height` with the certified results of these blocks.
///
/// The first refusal names its height. The last line is the result that the operator keeps.
pub(super) fn decode(
    archive: &Path,
    copy: &Path,
    height: u64,
    foundation: UpgradeCheckpointV1,
    (maximum, budget): (NonZeroUsize, &AllocationBudget),
) -> Result<[String; 4]> {
    diagnostic!("Reading ARCHIVE and the records of STORE_COPY from block 1 to block {height}.");
    let origin = proof(&archive.join(HISTORY), 1)
        .and_then(|genesis| Ok(TairaOriginV1::authenticate(&genesis)?))
        .map_err(|error| format!("ARCHIVE is not usable at block 1: {error}"))?;
    let archive = PrivateDirectory::open(archive)
        .map_err(|error| format!("cannot open ARCHIVE as a private folder: {error}"))?;
    let inputs = TairaArchiveInputs {
        network: network_id(TAIRA_NETWORK_ID_V1),
        chain: TAIRA_CHAIN_ID_V1,
        authority: origin.authority(),
        checkpoint: foundation,
        last_archived: height,
        archive: &archive,
    };
    check_archived_contexts(copy, &inputs, maximum, budget).map_err(|error| {
        format!(
            "{error}. Nothing was changed. Do not freeze the network before this is explained. \
             If the text names a native-context record, compare the folder `native-contexts` of \
             this seat's store with the other seats"
        )
    })?;
    Ok([
        "No running node uses STORE_COPY.".to_owned(),
        format!("The proofs of blocks 1 to {height} follow from the signed genesis."),
        "Each record fits the certified result of its block. SCCP rows are compared by hash only."
            .to_owned(),
        format!("records: all {height} records of heights 1 to {height} decode"),
    ])
}
