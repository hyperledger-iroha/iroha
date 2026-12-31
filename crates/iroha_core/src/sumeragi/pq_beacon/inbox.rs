//! Durable handoff of untrusted, public ceremony frames to native execution.
//! File delivery provides availability only. Genesis selects the protocol,
//! the original application tip selects the slot, and the native QC selects
//! which of the proposals is allowed to become immutable public evidence.
use super::ceremony::storage::remove_present;
use super::*;
use crate::{
    state::{State, StateReadOnly, WorldReadOnly},
    sumeragi::finality::{
        NativeFinalityAtHeightV1, NativeFinalityCursorV1, pq::archive::beacon_name,
    },
};
use iroha_data_model::{
    block::consensus::SumeragiRootScope, sumeragi::epoch::BeaconEpochBindingV1,
};
use iroha_fs::{CustodyEntryKind, PrivateDirectory, PublishMode};
use parking_lot::Mutex;
use std::{
    io,
    num::{NonZeroU16, NonZeroU64},
    time::{Duration, Instant},
};

// The worker removes staged frames after each round. This only bounds one scan
// of a directory that accumulated frames before the first removal.
const MAX_INPUT_ENTRIES: usize = 64 * 1024;

pub(super) struct Inbox {
    pub(super) input: PrivateDirectory,
    pub(super) archive: PrivateDirectory,
    pub(super) read_only: bool,
    // One replaceable lookup hint. This never authorizes a vote or disclosure.
    wanted: Mutex<Option<(u64, ControlWitness)>>,
    progress: Mutex<Progress>,
}

struct Progress {
    cursor: NativeFinalityCursorV1,
    through: u64,
    freeze: Option<NativeFinalityAtHeightV1>,
    pulse: Option<NativeFinalityAtHeightV1>,
}

/// Original public directory owners for isolated native replay. Never share
/// the live inbox's mutable cursor, request hints, staged proposals or custody.
pub(in crate::sumeragi) struct ReplaySources {
    input: PrivateDirectory,
    archive: PrivateDirectory,
}

impl ReplaySources {
    pub(in crate::sumeragi) fn capture(state: &State) -> io::Result<Option<Self>> {
        let Some(inbox) = state.pq_beacon_staging.inbox.get() else {
            return Ok(None);
        };
        Ok(Some(Self {
            input: inbox.input.retain()?,
            archive: inbox.archive.retain()?,
        }))
    }

    pub(in crate::sumeragi) fn attach(&self, destination: &State) -> io::Result<()> {
        destination.attach_pq_beacon_replay(self.input.retain()?, self.archive.retain()?)
    }
}

fn unavailable() -> io::Error {
    io::Error::new(
        io::ErrorKind::WouldBlock,
        "pending original PQ beacon evidence",
    )
}
fn refused(_: impl std::fmt::Display) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid PQ beacon evidence or source",
    )
}

impl Progress {
    fn new() -> Self {
        Self {
            cursor: NativeFinalityCursorV1::new(SumeragiRootScope::Global),
            through: 0,
            freeze: None,
            pulse: None,
        }
    }

    fn advance(
        &mut self,
        view: &impl StateReadOnly,
        target: u64,
        read_only: bool,
    ) -> io::Result<Option<NativeFinalityAtHeightV1>> {
        self.advance_in_batches(
            view,
            target,
            read_only,
            NonZeroU16::new(64).expect("nonzero"),
        )
    }

    /// Return the cursor step limit and maximum number of batches for this drive.
    fn batch_limits(
        view: &impl StateReadOnly,
        pending: u64,
        read_only: bool,
        live_steps: NonZeroU16,
    ) -> io::Result<(NonZeroU16, u64)> {
        // A snapshot just before an opening can have no authenticated cursor
        // prefix. Strict replay has no live retry loop. Give each original
        // height its own bounded verification deadline, even for short prefixes.
        if pending > 1
            && (read_only
                || view.kura().exact_durable_blocks_count().map_err(refused)?
                    > view.block_hashes().len())
        {
            Ok((NonZeroU16::MIN, pending))
        } else {
            Ok((live_steps, 1))
        }
    }

    fn advance_in_batches(
        &mut self,
        view: &impl StateReadOnly,
        target: u64,
        read_only: bool,
        live_steps: NonZeroU16,
    ) -> io::Result<Option<NativeFinalityAtHeightV1>> {
        if self.through >= target || target < 2 {
            return Ok(None);
        }
        // Only the applied target bounds the work. Never adopt a durable suffix.
        let (steps, limit) =
            Self::batch_limits(view, target - self.through, read_only, live_steps)?;
        let budget = view.execution_budget();
        let height = NonZeroU64::new(target).ok_or_else(unavailable)?;
        // For a non-genesis target Ok(None) consumes a full batch, including
        // genesis on first use. Never retry a refusal, deadline or missing file.
        for _ in 0..limit {
            if let Some(result) = self
                .cursor
                .advance_pq_replay(
                    view,
                    height,
                    &budget,
                    Instant::now() + Duration::from_secs(10),
                    steps,
                )
                .map_err(refused)?
            {
                self.through = target;
                return Ok(Some(result));
            }
        }
        Err(unavailable())
    }
}

impl State {
    /// Bind deployment-owned private directories once, before native recovery.
    /// The inbox contains public proposals only. The second directory is
    /// private committed evidence, separate from the execution voter's
    /// public output. No secrets, eligibility data or votes enter
    /// through this channel. The signed epoch still selects every duty.
    ///
    /// # Errors
    /// Refuses stale, overlapping or replacement directory owners.
    pub fn attach_pq_beacon_inbox(
        &self,
        inbox: PrivateDirectory,
        archive: PrivateDirectory,
    ) -> io::Result<()> {
        self.bind_pq_beacon_sources(inbox, archive, false)
    }

    /// Reproduce certified controls on an isolated offline replay. Read only the
    /// bounded public frames of the stopped validator. Never republish a frame,
    /// reserve a live proposal, or acquire any of its private signing material.
    ///
    /// # Errors
    /// Refuses a live store, stale or overlapping directory owners, or a second attachment.
    pub fn attach_pq_beacon_replay(
        &self,
        inbox: PrivateDirectory,
        archive: PrivateDirectory,
    ) -> io::Result<()> {
        if !self.kura_handle().is_temporary_staging() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "PQ replay requires an isolated Kura copy",
            ));
        }
        self.bind_pq_beacon_sources(inbox, archive, true)
    }

    fn bind_pq_beacon_sources(
        &self,
        inbox: PrivateDirectory,
        archive: PrivateDirectory,
        read_only: bool,
    ) -> io::Result<()> {
        inbox.revalidate()?;
        archive.revalidate()?;
        if inbox.identity()? == archive.identity()?
            || inbox.path().starts_with(archive.path())
            || archive.path().starts_with(inbox.path())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "overlapping PQ directories",
            ));
        }
        self.pq_beacon_staging
            .inbox
            .set(Box::new(Inbox::new(inbox, archive, read_only)))
            .map_err(|_| io::Error::new(io::ErrorKind::AlreadyExists, "PQ inbox already attached"))
    }

    /// Called before building a control, by the live worker after an applied
    /// opening, and independently for authenticated proposals during replay.
    pub(crate) fn drive_pq_inbox(
        &self,
        instance: [u8; 32],
        height: u64,
        requested: Option<&ControlWitness>,
    ) {
        let Some(inbox) = self.pq_beacon_staging.inbox.get() else {
            return;
        };
        if let Err(error) = inbox.drive(self, instance, height, requested) {
            if !inbox.read_only
                && let Some(control) = requested
                && control.as_slice().len() == 48
            {
                *inbox.wanted.lock() = Some((height, *control));
            }
            // Storage and local pressure can only defer. Header authentication
            // still checks the staged evidence and exact generation independently.
            iroha_logger::debug!(height, kind = ?error.kind(), "PQ beacon input pending");
        }
    }
}

fn checked_prefix(height: u64) -> String {
    format!("checked-{height:020}-")
}

pub(super) fn pinned_name(height: u64, control: &ControlWitness) -> String {
    format!(
        "{}{}.norito",
        checked_prefix(height),
        hex::encode(iroha_crypto::Hash::new(control.as_slice()).as_ref())
    )
}

impl Inbox {
    pub(super) fn new(input: PrivateDirectory, archive: PrivateDirectory, read_only: bool) -> Self {
        Self {
            input,
            archive,
            read_only,
            wanted: Mutex::new(None),
            progress: Mutex::new(Progress::new()),
        }
    }

    pub(super) fn wanted(&self, height: u64) -> Option<ControlWitness> {
        self.wanted
            .lock()
            .as_ref()
            .filter(|(h, _)| *h == height)
            .map(|(_, c)| *c)
    }

    // Preserve each verified original across view changes. A new proposal
    // must not evict an earlier lock. Only a certified decision may occupy
    // the public archive. Do not copy rejected candidate bytes. A restart replays
    // finished rounds from the archive. Do not stage those originals again:
    // their round is already retired, so nothing would remove the copies.
    pub(super) fn retain(
        &self,
        height: u64,
        control: &ControlWitness,
        bytes: &[u8],
    ) -> io::Result<()> {
        if self.read_only {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "cannot retain PQ proposals during offline replay",
            ));
        }
        let archived = self
            .archive
            .read_optional(beacon_name(height), MAX_FREEZE_BYTES)?
            .is_some_and(|original| original.as_slice() == bytes);
        if !archived {
            let name = pinned_name(height, control);
            match self.input.read_optional(&name, MAX_FREEZE_BYTES)? {
                Some(original) if original.as_slice() != bytes => {
                    return Err(refused("conflicting original"));
                }
                Some(_) => {}
                None => self
                    .input
                    .write_atomic(name, bytes, PublishMode::CreateNew)?,
            }
            self.input.sync()?;
            self.input.revalidate()?;
        }
        let _ = self
            .wanted
            .lock()
            .take_if(|(h, c)| *h == height && c == control);
        Ok(())
    }

    /// Drop the staged frames of a finished round. The archive keeps the two
    /// certified originals. If either is missing there, a staged copy may be
    /// the only one left, so nothing is removed. The scan reads names only:
    /// an unsafe file blocks its own round, never the removal of the others.
    pub(super) fn retire(&self, boundary: u64) -> io::Result<()> {
        if self.read_only {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let heights = [
            boundary.checked_sub(2).ok_or(io::ErrorKind::InvalidInput)?,
            boundary.checked_sub(1).ok_or(io::ErrorKind::InvalidInput)?,
        ];
        for height in heights {
            match self.archive.custody_entry_kind(beacon_name(height)) {
                Ok(CustodyEntryKind::File) => {}
                Ok(_) => return Err(refused("archive")),
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
                Err(error) => return Err(error),
            }
        }
        let originals = heights.map(beacon_name);
        let checked = heights.map(checked_prefix);
        for name in self.input.entries(MAX_INPUT_ENTRIES)? {
            if let Some(name) = name.to_str()
                && (originals.iter().any(|original| original == name)
                    || checked.iter().any(|prefix| name.starts_with(prefix)))
            {
                remove_present(&self.input, name)?;
            }
        }
        self.input.sync()
    }

    pub(super) fn read(
        &self,
        height: u64,
        requested: Option<&ControlWitness>,
        bound: usize,
    ) -> io::Result<zeroize::Zeroizing<Vec<u8>>> {
        self.input.revalidate()?;
        self.archive.revalidate()?;
        if self.read_only {
            // An offline replay can end just after the certified freeze or
            // opening, before its successor publishes the committed file.
            // Recover that tip only by the exact original header control.
            let control = requested.ok_or_else(unavailable)?;
            if let Some(bytes) = self.archive.read_optional(beacon_name(height), bound)? {
                return Ok(bytes);
            }
            return self.input.read(pinned_name(height, control), bound);
        }
        if let Some(control) = requested {
            if let Some(bytes) = self
                .input
                .read_optional(pinned_name(height, control), bound)?
            {
                return Ok(bytes);
            }
            if let Some(bytes) = self.archive.read_optional(beacon_name(height), bound)? {
                return Ok(bytes);
            }
        }
        self.input
            .read_optional(beacon_name(height), bound)?
            .ok_or_else(unavailable)
    }

    fn drive(
        &self,
        state: &State,
        instance: [u8; 32],
        height: u64,
        requested: Option<&ControlWitness>,
    ) -> io::Result<()> {
        let generation = state.state_view_generation();
        let view = state.try_view_once().map_err(refused)?;
        let tip = view.native_execution_tip().ok_or_else(unavailable)?;
        if tip.height().checked_add(1) != Some(height)
            || tip.root_scope() != SumeragiRootScope::Global
        {
            return Ok(());
        }
        let current = &view
            .world()
            .consensus_schedule()
            .ready(height)
            .map_err(refused)?
            .epoch;
        if current.authorization.beacon != BeaconEpochBindingV1::PqV1 {
            return Ok(());
        }
        let boundary = current.authorization.last_height;
        let remaining = boundary.checked_sub(height).ok_or_else(unavailable)?;
        let staged = &state.pq_beacon_staging;
        let mut progress = self.progress.try_lock().ok_or_else(unavailable)?;
        if remaining > 2 {
            // Advance opportunistically over ordinary decisions, including
            // the last boundary. This avoids an epoch-length jump at B−1.
            progress.freeze = None;
            progress.pulse = None;
            progress.advance(&view, tip.height(), self.read_only)?;
            return Ok(());
        }
        if remaining == 0 && staged.has_election(tip, generation) {
            return Ok(());
        }
        if remaining != 0
            && staged
                .candidate(tip, instance)
                .is_some_and(|c| requested.is_none_or(|control| c.control() == *control))
        {
            return Ok(());
        }
        if remaining == 2 {
            let round = RoundV1::new(instance, current).map_err(refused)?;
            let bytes = self.read(height, requested, MAX_FREEZE_BYTES)?;
            let control = match requested {
                Some(control) => *control,
                None => {
                    ControlWitness::try_from_slice(&round.freeze_marker(&bytes).map_err(refused)?)
                        .map_err(|_| refused("marker"))?
                }
            };
            let freeze = ProposalV1::check(&round, &control, &bytes).map_err(refused)?;
            if !self.read_only {
                self.retain(height, &control, freeze.evidence())?;
            }
            return state.stage_pq_freeze(instance, &freeze).map_err(refused);
        }
        let freeze_height = boundary - 2;
        if progress
            .freeze
            .as_ref()
            .is_none_or(|p| p.block().height() != freeze_height)
        {
            progress.pulse = None;
            progress.freeze = progress.advance(&view, freeze_height, self.read_only)?;
        }
        if remaining == 0 && progress.pulse.is_none() {
            progress.pulse = progress.advance(&view, boundary - 1, self.read_only)?;
        }
        let receipt = progress.freeze.as_ref().ok_or_else(unavailable)?;
        let parent = receipt.block();
        let control = &receipt
            .native_block()
            .header()
            .ok_or_else(unavailable)?
            .control_witness;
        let bytes = self.read(freeze_height, Some(control), MAX_FREEZE_BYTES)?;
        let round = RoundV1::new(instance, current).map_err(refused)?;
        let freeze = ProposalV1::check(&round, control, &bytes).map_err(refused)?;
        let reducer = if self.read_only {
            ProducerV1::from_parent(&round, parent, freeze.evidence()).map_err(refused)?
        } else {
            freeze.commit(parent, &self.archive).map_err(refused)?
        };
        let frozen = reducer.frozen();
        let pulse_height = boundary - 1;
        if remaining == 1 {
            let bytes = self.read(height, requested, MAX_OPENING_BYTES)?;
            let draw = frozen.verify_opening(&bytes).map_err(refused)?;
            let control =
                ControlWitness::try_from_slice(&draw.control()).map_err(|_| refused("draw"))?;
            if requested.is_some_and(|expected| expected != &control) {
                return Err(refused("mismatched pulse"));
            }
            let opening = PulseProposalV1::check(frozen, &control, &bytes).map_err(refused)?;
            if !self.read_only {
                self.retain(height, &control, opening.evidence())?;
            }
            return state
                .stage_pq_opening(instance, parent, freeze.evidence(), &opening)
                .map_err(refused);
        }
        let signed = progress.pulse.as_ref().ok_or_else(unavailable)?;
        let control = &signed
            .native_block()
            .header()
            .ok_or_else(unavailable)?
            .control_witness;
        let bytes = self.read(pulse_height, Some(control), MAX_OPENING_BYTES)?;
        let opening = PulseProposalV1::check(frozen, control, &bytes).map_err(refused)?;
        if self.read_only {
            frozen
                .verify_pulse(signed.block(), opening.evidence())
                .map_err(refused)?;
        } else {
            opening
                .commit(frozen, signed.block(), &self.archive)
                .map_err(refused)?;
        }
        drop(view);
        state
            .stage_retained_pq_election(
                parent,
                signed.block(),
                freeze.evidence(),
                opening.evidence(),
            )
            .map_err(refused)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        state::World,
        sumeragi::test_chain::{CertifiedTestChain, Signers, TestChainConfig},
    };
    use std::sync::Arc;

    #[test]
    fn cold_replay_completes_multiple_batches_without_promoting_the_durable_suffix() {
        let mut chain =
            CertifiedTestChain::start(TestChainConfig::new(World::default(), 10_000)).unwrap();
        chain.commit_at(20_000, Vec::new());
        chain.commit_at(30_000, Vec::new());
        let state = Arc::clone(chain.state());
        let proposal = chain.proposal(Some(40_000), Vec::new());
        let mut pending = chain.begin_proposal(proposal, Default::default()).unwrap();
        pending.prepare(Signers::Quorum).unwrap();
        pending.append_prepared().unwrap();
        let mut cursor = Progress::new();
        {
            let view = state.view();
            assert_eq!(view.block_hashes().len(), 3);
            assert_eq!(view.kura().exact_durable_blocks_count().unwrap(), 4);
            // Even a prefix shorter than the live batch gets a deadline per
            // height. The fourth (durable but unapplied) block stays unavailable.
            assert_eq!(
                Progress::batch_limits(&view, 3, false, NonZeroU16::new(64).unwrap()).unwrap(),
                (NonZeroU16::MIN, 3)
            );
            assert!(cursor.advance(&view, 4, false).is_err());
            assert_eq!(cursor.through, 0);
            let receipt = cursor.advance(&view, 3, false).unwrap().unwrap();
            assert_eq!(receipt.block().height(), 3);
            assert_eq!(
                receipt.native_block().block_hash(),
                *view.block_hashes().last().unwrap()
            );
            assert_eq!(cursor.through, 3);
            assert!(cursor.advance(&view, 3, false).unwrap().is_none());
        }
        pending.publish(Signers::Quorum).unwrap();
        drop(pending);
        let next = cursor.advance(&state.view(), 4, false).unwrap().unwrap();
        assert_eq!(next.block().height(), 4);
    }

    #[test]
    fn live_tip_yields_after_one_batch_while_offline_replay_finishes_the_same_prefix() {
        let mut chain =
            CertifiedTestChain::start(TestChainConfig::new(World::default(), 10_000)).unwrap();
        chain.commit_at(20_000, Vec::new());
        let view = chain.state().view();
        let steps = NonZeroU16::new(64).unwrap();
        assert_eq!(
            Progress::batch_limits(&view, 2, false, steps).unwrap(),
            (steps, 1)
        );
        assert_eq!(
            Progress::batch_limits(&view, 2, true, steps).unwrap(),
            (NonZeroU16::MIN, 2)
        );
        let mut live = Progress::new();
        assert!(matches!(
            live.advance_in_batches(&view, 2, false, NonZeroU16::MIN),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock
        ));
        assert_eq!(live.through, 0);
        let current = live
            .advance_in_batches(&view, 2, false, NonZeroU16::MIN)
            .unwrap()
            .unwrap();
        let expected = current.native_block().block_hash();
        drop((current, live));
        let offline = Progress::new()
            .advance_in_batches(&view, 2, true, NonZeroU16::MIN)
            .unwrap()
            .unwrap();
        assert_eq!(offline.native_block().block_hash(), expected);
    }

    #[test]
    fn replay_reads_only_bounded_committed_or_control_pinned_frames() {
        let root = tempfile::tempdir().unwrap();
        let replay = Inbox::new(
            PrivateDirectory::open_or_create(root.path().join("input")).unwrap(),
            PrivateDirectory::open_or_create(root.path().join("archive")).unwrap(),
            true,
        );
        let expected = ControlWitness::try_from_slice(&[1]).unwrap();
        let other = ControlWitness::try_from_slice(&[2]).unwrap();
        let height = 6;
        replay
            .input
            .write_atomic(beacon_name(height), b"proposal", PublishMode::CreateNew)
            .unwrap();
        replay
            .input
            .write_atomic(
                pinned_name(height, &other),
                b"other",
                PublishMode::CreateNew,
            )
            .unwrap();
        assert!(replay.read(height, None, 8).is_err());
        assert!(replay.read(height, Some(&expected), 8).is_err());
        assert_eq!(
            replay.retain(height, &expected, b"tip").unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        replay
            .input
            .write_atomic(
                pinned_name(height, &expected),
                b"tip",
                PublishMode::CreateNew,
            )
            .unwrap();
        assert_eq!(
            replay.read(height, Some(&expected), 8).unwrap().as_slice(),
            b"tip"
        );
        replay
            .archive
            .write_atomic(beacon_name(height), b"final", PublishMode::CreateNew)
            .unwrap();
        assert_eq!(
            replay.read(height, Some(&expected), 8).unwrap().as_slice(),
            b"final"
        );
        // Never hide a broken or oversized committed original behind a tip.
        assert!(replay.read(height, Some(&expected), 4).is_err());
        assert!(replay.read(height, None, 8).is_err());
    }
}
