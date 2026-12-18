//! Durable handoff of untrusted, public ceremony frames to native execution.
//! File delivery provides availability only. Genesis selects the protocol,
//! the original application tip selects the slot, and the native QC selects
//! which of the proposals is allowed to become immutable public evidence.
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
use iroha_fs::{PrivateDirectory, PublishMode};
use parking_lot::Mutex;
use std::{
    io,
    num::{NonZeroU16, NonZeroU64},
    time::{Duration, Instant},
};

pub(super) struct Inbox {
    input: PrivateDirectory,
    archive: PrivateDirectory,
    progress: Mutex<Progress>,
}

struct Progress {
    cursor: NativeFinalityCursorV1,
    through: u64,
    freeze: Option<NativeFinalityAtHeightV1>,
    pulse: Option<NativeFinalityAtHeightV1>,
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
    // One bounded step per invocation. Reuse the authenticated prefix rather
    // than replaying from genesis at each freeze. Never import a peer cursor.
    fn advance(
        &mut self,
        view: &impl StateReadOnly,
        target: u64,
    ) -> io::Result<Option<NativeFinalityAtHeightV1>> {
        if self.through >= target || target < 2 {
            return Ok(None);
        }
        let result = self
            .cursor
            .advance_pq_replay(
                view,
                NonZeroU64::new(target).ok_or_else(unavailable)?,
                &view.execution_budget(),
                Instant::now() + Duration::from_secs(10),
                NonZeroU16::new(64).expect("nonzero"),
            )
            .map_err(refused)?
            .ok_or_else(unavailable)?;
        self.through = target;
        Ok(Some(result))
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
            .set(Box::new(Inbox {
                input: inbox,
                archive,
                progress: Mutex::new(Progress {
                    cursor: NativeFinalityCursorV1::new(SumeragiRootScope::Global),
                    through: 0,
                    freeze: None,
                    pulse: None,
                }),
            }))
            .map_err(|_| io::Error::new(io::ErrorKind::AlreadyExists, "PQ inbox already attached"))
    }

    /// Called before building a control and independently for an authenticated
    /// proposal, including cold replay where no local proposer is running.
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
            // Storage and local pressure can only defer. Header authentication
            // still checks the staged evidence and exact generation independently.
            iroha_logger::debug!(height, kind = ?error.kind(), "PQ beacon input pending");
        }
    }
}

fn pinned_name(height: u64, control: &ControlWitness) -> String {
    format!(
        "checked-{height:020}-{}.norito",
        hex::encode(iroha_crypto::Hash::new(control.as_slice()).as_ref())
    )
}

impl Inbox {
    // Preserve each verified original across view changes. A new proposal
    // must not evict an earlier lock. Only a certified decision may occupy
    // the public archive. Do not copy rejected candidate bytes.
    fn retain(&self, height: u64, control: &ControlWitness, bytes: &[u8]) -> io::Result<()> {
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
        self.input.revalidate()
    }

    fn read(
        &self,
        height: u64,
        requested: Option<&ControlWitness>,
        bound: usize,
    ) -> io::Result<zeroize::Zeroizing<Vec<u8>>> {
        self.input.revalidate()?;
        self.archive.revalidate()?;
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
            progress.advance(&view, tip.height())?;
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
            self.retain(height, &control, freeze.evidence())?;
            return state.stage_pq_freeze(instance, &freeze).map_err(refused);
        }
        let freeze_height = boundary - 2;
        if progress
            .freeze
            .as_ref()
            .is_none_or(|p| p.block().height() != freeze_height)
        {
            progress.pulse = None;
            progress.freeze = progress.advance(&view, freeze_height)?;
        }
        if remaining == 0 && progress.pulse.is_none() {
            progress.pulse = progress.advance(&view, boundary - 1)?;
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
        let reducer = freeze.commit(parent, &self.archive).map_err(refused)?;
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
            self.retain(height, &control, opening.evidence())?;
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
        opening
            .commit(frozen, signed.block(), &self.archive)
            .map_err(refused)?;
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
