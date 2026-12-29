//! A+1's native-context record in a seat's stopped store, and a check of the archived records.
//!
//! A record holds the lane state, the ordinary writes, the casting contexts and the SCCP changes
//! of one block. A restore reads the record of every height from 1 to the State's tip, so no
//! node can start from the snapshot at A+1 without A+1's record. The run executes A+1 only in
//! its private copy, and no node executes it in the seat's own store.
//!
//! The certified result of a block names a root over the ordinary writes, and the other three
//! parts are each bound by one of these writes. The root covers the last write of every key. It
//! covers neither the order of the writes nor an earlier write of the same key, so more than one
//! record fits a block. For A+1 the four validators sign the SHA-256 of the one record that the
//! run produced, and every step here and after it requires exactly these bytes.

use super::{
    ArchivedHistory, Kura, Result, StoppedStore, TairaAppendError, TairaArchiveInputs,
    TairaCutStep, VerifiedTairaCut,
};
use crate::{
    query::{
        native_context_archive::{NativeContextArchive, NativeContextArchiveError},
        native_receipts::lane_payload::{LanePayloadError, lane_context_fields},
    },
    smartcontracts::isi::sccp::witness::require_exact_delta,
    state::{NativeExecutionProjectionV1, validate_sumeragi_lane_state},
};
use iroha_allocation::{AllocationBudget, ChargedBuffer};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    NetworkId,
    block::{BlockHeader, consensus::ExecWitness},
    parliament_casting::{
        PARLIAMENT_TIMED_OVN_CASTING_WITNESS_KEY_V1, ParliamentTimedOvnCastingSnapshotCommitmentV1,
    },
    sumeragi_finality::{ExecutionResultCommitment, NativeLaneStateProof},
};
use iroha_fs::{OwnerDirectory, PrivateDirectory, PublishMode};
use sha2::{Digest as _, Sha256};
use std::{io::ErrorKind, num::NonZeroUsize, path::Path};

/// Folder that `NativeContextArchive` reads. Every written record is read back through it.
const CONTEXTS: &str = "native-contexts";

fn contexts_folder(store_root: &Path) -> std::io::Result<PrivateDirectory> {
    OwnerDirectory::open(store_root)?.open_private_child(CONTEXTS)
}

/// What the certified result of one block fixes for its record.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CertifiedContext {
    pub(crate) network: NetworkId,
    pub(crate) height: u64,
    pub(crate) block: HashOf<BlockHeader>,
    /// Certified root over the ordinary writes.
    pub(crate) writes: Hash,
}

impl CertifiedContext {
    pub(super) fn of(
        network: NetworkId,
        height: u64,
        block: HashOf<BlockHeader>,
        result: &ExecutionResultCommitment,
    ) -> Self {
        Self {
            network,
            height,
            block,
            writes: result.execution.ordinary_writes_root,
        }
    }

    fn refuse(&self, reason: &dyn core::fmt::Display) -> TairaAppendError {
        TairaAppendError::Context {
            height: self.height,
            reason: reason.to_string(),
        }
    }

    fn local(&self, reason: &dyn core::fmt::Display) -> TairaAppendError {
        TairaAppendError::Local {
            height: self.height,
            reason: reason.to_string(),
        }
    }

    fn name(&self) -> String {
        format!(
            "{:020}-{}.nrt",
            self.height,
            hex::encode(self.block.as_ref())
        )
    }

    /// Compare canonical record bytes with the certified result.
    pub(crate) fn check(&self, record: &[u8], budget: &AllocationBudget) -> Result<()> {
        self.compare(record, budget).map_err(|error| {
            if error.is_local_refusal() {
                self.local(&error)
            } else {
                self.refuse(&error)
            }
        })
    }

    fn compare(&self, record: &[u8], budget: &AllocationBudget) -> Result<(), LanePayloadError> {
        let (height, block, lanes) = lane_context_fields(record)?;
        if (height, block) != (self.height, self.block) {
            return Err(LanePayloadError::Source);
        }
        let values: NativeExecutionProjectionV1 = norito::decode_canonical_with_limits(
            record,
            norito::canonical_decode_limits(record.len()),
        )?;
        require_exact_delta(height, &values.sccp_delta, &values.ordinary_writes)?;
        let casting = self.casting_matches(&values)?;
        let witness = ExecWitness {
            writes: values.ordinary_writes,
            ..ExecWitness::default()
        };
        // The path is rebuilt from all writes, so its root covers the last one of every key.
        let proof = NativeLaneStateProof::from_witness(&witness, budget)?;
        if !casting
            || !proof.verify(self.network, height, self.writes)
            || !proof.matches_state_payload(self.network, height, lanes)?
        {
            return Err(LanePayloadError::Commitment);
        }
        // The predecessor wrote the archived records under its own rules. A restore applies ours.
        validate_sumeragi_lane_state(self.network, height, &values.lanes).map_err(|_| {
            norito::Error::InvalidValue {
                context: "Taira lane state",
            }
        })?;
        Ok(())
    }

    /// Compare the casting contexts with the write that commits to them. The lane state does not
    /// cover them. A block without this write certifies that it has none.
    fn casting_matches(&self, values: &NativeExecutionProjectionV1) -> Result<bool, norito::Error> {
        let bindings = values.casting_bindings.as_slice();
        let mut writes = values
            .ordinary_writes
            .iter()
            .filter(|write| write.key == PARLIAMENT_TIMED_OVN_CASTING_WITNESS_KEY_V1);
        let Some(write) = writes.next() else {
            return Ok(bindings.is_empty());
        };
        let certified: ParliamentTimedOvnCastingSnapshotCommitmentV1 =
            norito::decode_canonical_with_limits(
                &write.value,
                norito::canonical_decode_limits(write.value.len()),
            )?;
        Ok(writes.next().is_none()
            && bindings
                .iter()
                .all(|binding| binding.network_id == *self.network.as_bytes())
            && ParliamentTimedOvnCastingSnapshotCommitmentV1::from_ordered_bindings(
                self.height,
                bindings,
            ) == Ok(certified))
    }

    /// Read the stored record. `None` means that the folder has no file of this name.
    fn read(&self, archive: &NativeContextArchive) -> Result<Option<ChargedBuffer<u8>>> {
        match archive.read_exact(self.height, self.block) {
            Ok(record) => Ok(Some(record)),
            Err(NativeContextArchiveError::Io(error)) if error.kind() == ErrorKind::NotFound => {
                Ok(None)
            }
            Err(error) if error.is_local_refusal() => Err(self.local(&error)),
            Err(error) => Err(self.refuse(&error)),
        }
    }

    fn require(&self, archive: &NativeContextArchive) -> Result<ChargedBuffer<u8>> {
        self.read(archive)?
            .ok_or_else(|| self.refuse(&"the record is missing"))
    }

    /// Compare the bytes with the certified result and then write them into the store at
    /// `store_root`, which the caller has locked. An existing record is compared and never
    /// replaced.
    pub(crate) fn store(
        &self,
        store_root: &Path,
        record: &[u8],
        maximum: NonZeroUsize,
        budget: &AllocationBudget,
    ) -> Result<TairaCutStep> {
        if record.len() > maximum.get() {
            return Err(self.refuse(&"larger than the configured maximum"));
        }
        self.check(record, budget)?;
        let folder = contexts_folder(store_root).map_err(|error| self.refuse(&error))?;
        let archive = NativeContextArchive::open_read_only(store_root, budget.clone(), maximum)
            .map_err(|error| self.refuse(&error))?;
        let step = match self.read(&archive)? {
            Some(found) if found.as_slice() == record => TairaCutStep::AlreadyPresent,
            Some(_) => return Err(self.refuse(&"the store holds another record")),
            None => {
                folder
                    .write_atomic(self.name(), record, PublishMode::CreateNew)
                    .map_err(|error| self.refuse(&error))?;
                TairaCutStep::Written
            }
        };
        // A crash can follow the publication of the file and precede this.
        folder.sync().map_err(|error| self.refuse(&error))?;
        // The reader of a start must find the file under this name and rebuild the same bytes.
        if self
            .read(&archive)?
            .is_none_or(|found| found.as_slice() != record)
        {
            return Err(self.refuse(&"the written record reads back differently"));
        }
        Ok(step)
    }
}

impl VerifiedTairaCut {
    /// Require the one record that the four validators signed.
    fn require_signed(&self, record: &[u8]) -> Result<()> {
        if <[u8; 32]>::from(Sha256::digest(record)) != self.record_sha256 {
            return Err(self
                .first_context
                .refuse(&"this is not the record that operation 4 names"));
        }
        Ok(())
    }

    fn check_first(&self, archive: &NativeContextArchive, budget: &AllocationBudget) -> Result<()> {
        let record = self.first_context.require(archive)?;
        self.require_signed(record.as_slice())?;
        self.first_context.check(record.as_slice(), budget)
    }

    /// Require A+1's signed record in the opened store.
    pub(crate) fn check_context(&self, kura: &Kura, budget: &AllocationBudget) -> Result<()> {
        let maximum = kura.native_context_archive_max_bytes();
        let archive = NativeContextArchive::open_existing(kura, budget.clone(), maximum)
            .map_err(|error| self.first_context.refuse(&error))?;
        self.check_first(&archive, budget)
    }

    /// Require A+1's signed record in a stopped store, and make its name durable.
    pub(super) fn confirm_context(
        &self,
        store_root: &Path,
        maximum: NonZeroUsize,
        budget: &AllocationBudget,
    ) -> Result<()> {
        let archive = NativeContextArchive::open_read_only(store_root, budget.clone(), maximum)
            .map_err(|error| self.first_context.refuse(&error))?;
        self.check_first(&archive, budget)?;
        contexts_folder(store_root)
            .and_then(|folder| folder.sync())
            .map_err(|error| self.first_context.refuse(&error))
    }
}

/// Step 1b: write A+1's native-context record into a stopped store that holds A+1 and A+2.
///
/// `record` is the canonical record that the run's own execution of A+1 produced, not a stored
/// file, which can be packed. Its SHA-256 must be the one that the four validators signed in
/// operation 4. The caller cannot name another one, because `cut` carries the signed value.
/// `maximum` is the seat's `kura.native_context_archive_max_bytes`. A file that this step writes
/// is durable afterwards, and a repeated call completes an interrupted one. Nothing else may write
/// this file: one that somebody copied there is compared, but its bytes are not synced.
///
/// # Errors
/// Refuses a running node, a store without the verified A+1 and A+2, a store without a
/// `native-contexts` folder, bytes that operation 4 does not name or that A+1's certified result
/// does not allow, and a store that already has another record of A+1. All bytes are checked
/// before the first one is written.
pub fn write_cut_context(
    store_root: &Path,
    cut: &VerifiedTairaCut,
    record: &[u8],
    maximum: NonZeroUsize,
    budget: &AllocationBudget,
) -> Result<TairaCutStep> {
    // The lock is held until the record is durable.
    let mut seat = StoppedStore::open(store_root)?;
    if !seat.confirm_complete(cut)? {
        return Err(cut
            .first_context
            .refuse(&"the store does not hold A+1 and A+2 yet"));
    }
    cut.require_signed(record)?;
    cut.first_context.store(store_root, record, maximum, budget)
}

/// Check the native-context record of every archived height. This changes nothing on disk.
///
/// The predecessor release wrote these records. A restore reads all of them again, so a seat
/// with a missing or damaged one does not start after the cut. This needs no State, no A+1 and
/// no signature. Call it on a private copy of each seat's store while the old release still
/// runs, with any archived height as `last_archived`, and again before step 1.
///
/// For every height it shows that the record is there and decodes with this release, that its
/// lane state, its casting contexts, the hash of its SCCP changes and the last write of every
/// key are the certified ones, and that this release accepts the lane state.
///
/// **A pass does not show that a restore accepts the records.** This leaves out:
///
/// - the rows inside the SCCP changes. Only their hash is compared, and no row is decoded.
/// - every comparison with a State. A restore compares its SCCP tables with all records, at its
///   last block and at the block before it.
/// - every rule that joins the records of several heights, such as the history of one lane.
/// - the order of the writes and earlier writes of a repeated key, which no block certifies.
/// - the block files of the store. Step 1 compares them.
///
/// `SccpHistoryRead::replay_taira_source` covers the first two for A-1 and A with the reader of a
/// restore. `state::taira_successor::source::open` calls it on a private copy of the seat's
/// store, so `taira-cut-run` passes it on every seat before a vote and before operation 4. Only
/// a complete restore at A+1 covers the first three.
///
/// # Errors
/// Refuses a running node, a history that does not verify, and the first record that is absent,
/// does not decode, or differs from the certified result of its block.
pub fn check_archived_contexts(
    store_root: &Path,
    inputs: &TairaArchiveInputs<'_>,
    maximum: NonZeroUsize,
    budget: &AllocationBudget,
) -> Result<()> {
    let _seat = StoppedStore::open_read_only(store_root)?;
    let history = ArchivedHistory::walk(inputs)?;
    check_records(store_root, &history.contexts, maximum, budget)
}

pub(super) fn check_records(
    store_root: &Path,
    contexts: &[CertifiedContext],
    maximum: NonZeroUsize,
    budget: &AllocationBudget,
) -> Result<()> {
    let archive = NativeContextArchive::open_read_only(store_root, budget.clone(), maximum)
        .map_err(|error| TairaAppendError::Input(format!("{CONTEXTS}: {error}")))?;
    contexts.iter().try_for_each(|context| {
        let record = context.require(&archive)?;
        context.check(record.as_slice(), budget)
    })
}
