//! Keep provider-local capacity failures out of block acknowledgement.
//!
//! The archive's durable authenticated tip and Kura's certified suffix are the replay
//! journal. The atomic stores no authority. It fences all three assignment readers while
//! a single supervised worker restores the prefix, including after a process restart.

use super::*;
use crate::{
    state::State,
    sumeragi::{
        certified_chain::AuthenticatedExecutionBlock,
        node::{IsolatedNativeReplay, IsolatedReplayError, NativeReplaySeed},
    },
};
use std::{
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

type Error = ProviderIngestFinalizedArchiveErrorV1;

impl ProviderIngestFinalizedArchiveV1 {
    /// Whether provider assignment reads and new work must wait for certified recovery.
    #[must_use]
    pub fn capture_suspended(&self) -> bool {
        self.recovery_through.load(Ordering::Acquire) != 0
    }

    pub(super) fn require_live_capture(&self) -> Result<(), Error> {
        if self.capture_suspended() {
            return Err(Error::ArchiveUnavailable {
                reason: "provider ingest awaits certified archive recovery",
            });
        }
        Ok(())
    }

    /// A healthy executor still authenticates each published cut. When recovery owns
    /// insertion, extend its target without taking its writer or retaining State views.
    pub(crate) fn capture_for_executor(&self, view: &impl StateReadOnly) -> Result<(), Error> {
        if self.capture_suspended() {
            let key = self.authenticate_capture_tip(view, view.kura())?;
            if self
                .recovery_through
                .try_update(Ordering::AcqRel, Ordering::Acquire, |pending| {
                    (pending != 0).then_some(pending.max(key.height))
                })
                .is_ok()
            {
                return Ok(());
            }
            // Recovery completed concurrently. Capture this height normally.
        }
        match self.capture_certified_view(view, view.kura()) {
            Ok(_) => Ok(()),
            Err(error) if error.is_provider_backpressure() => {
                // These errors can arise only after the certified anchor authenticated.
                // Recheck the boundary before transferring ownership to the worker.
                let key = self.authenticate_capture_tip(view, view.kura())?;
                self.recovery_through
                    .fetch_max(key.height, Ordering::AcqRel);
                iroha_logger::error!(
                    height = key.height, %error,
                    "provider ingest suspended until its certified archive catches up"
                );
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    /// Transfer a startup capacity refusal or an uncaptured suffix to the recovery worker.
    /// Pending job anchors must already have been resolved by the daemon.
    ///
    /// # Errors
    /// Fails on structural damage, a foreign source, or a gap inside the retained prefix.
    pub fn suspend_incomplete_capture(
        &self,
        view: &impl StateReadOnly,
        kura: &Kura,
        refusal: Error,
    ) -> Result<(), Error> {
        if !refusal.is_provider_backpressure()
            && !matches!(refusal, Error::ArchiveCoverageGap { .. })
        {
            return Err(refusal);
        }
        let expected = self.authenticate_capture_tip(view, kura)?;
        if !self.is_empty()? {
            let qualification = self.qualify_against_certified_tip(view, kura, u64::MAX)?;
            if qualification.archive_tip().height >= expected.height {
                return Err(refusal);
            }
        } else if !refusal.is_provider_backpressure() {
            return Err(refusal);
        }
        self.recovery_through
            .fetch_max(expected.height, Ordering::AcqRel);
        iroha_logger::error!(height = expected.height, error = %refusal,
            "provider ingest starting suspended pending certified archive recovery");
        Ok(())
    }
}

impl ProviderIngestFinalizedArchiveErrorV1 {
    fn is_provider_backpressure(&self) -> bool {
        matches!(
            self,
            Self::ArchiveCapacityExceeded { .. }
                | Self::ArchiveBytesExceeded { .. }
                | Self::ProjectionBoundsExceeded { .. }
                | Self::ProjectionAllocation { .. }
                | Self::RecordTooLarge { .. }
                | Self::Read { .. }
                | Self::Write { .. }
                | Self::NamespaceSync { .. }
        )
    }
}

/// Single-worker recovery for one daemon's provider archive. No block, certificate,
/// projection or execution result can be supplied by the operator.
#[derive(Default)]
pub struct ProviderIngestArchiveRecoveryV1 {
    seed: Option<NativeReplaySeed>,
    pub(super) replay: Option<Box<(IsolatedNativeReplay, AuthenticatedExecutionBlock)>>,
}

impl ProviderIngestArchiveRecoveryV1 {
    /// Use a separately captured native replay seed from this node's original startup.
    /// Without a seed only an exact current cut or a single successor can be restored.
    #[must_use]
    pub fn new(seed: NativeReplaySeed) -> Self {
        Self {
            seed: Some(seed),
            replay: None,
        }
    }

    /// Restore a bounded slice of missing certified heights. Retention must run first
    /// so this worker never makes room by discarding a job's admission anchor.
    ///
    /// # Errors
    /// Missing source material, an unavailable replay boundary or any failed insertion
    /// leaves the archive suspended. A later call resumes from the durable prefix.
    pub fn retry(
        &mut self,
        archive: &ProviderIngestFinalizedArchiveV1,
        state: &State,
    ) -> Result<(), Error> {
        let through = archive.recovery_through.load(Ordering::Acquire);
        if through == 0 {
            self.replay = None;
            return Ok(());
        }
        if self
            .seed
            .as_ref()
            .is_some_and(|seed| !seed.belongs_to(state))
        {
            return Err(Error::ArchiveUnavailable {
                reason: "provider replay startup source has changed",
            });
        }
        let last = archive.read_index()?.tip_height(state.network_id_ref());
        if last.is_none() && !archive.is_empty()? {
            return Err(Error::ArchiveUnavailable {
                reason: "provider archive has no authenticated tip for this network",
            });
        }
        // A full manual archive or a pinned floor needs an operator or
        // authorized retention first. Do not start native replay just to stall
        // at its first append while retaining a second execution State.
        if last.is_none_or(|height| height < through) {
            let capacity = archive.capacity()?;
            if capacity.retained_entries() >= capacity.maximum_entries() {
                return Err(Error::ArchiveCapacityExceeded {
                    observed: capacity.retained_entries().saturating_add(1),
                    maximum: capacity.maximum_entries(),
                });
            }
        }
        if let Some(last) = last
            && last.saturating_add(1) < through
        {
            let deadline = Instant::now() + Duration::from_secs(3);
            self.restore_suffix(archive, state, last, through, deadline)?;
            if archive.read_index()?.tip_height(state.network_id_ref()) != through.checked_sub(1) {
                return Ok(());
            }
        }
        // This is the ordinary exact-tip recovery, also used for a first activation.
        // Never reopen based on replay alone. Compare the live State projection, re-check
        // Kura at zero lag and ensure no intervening executor handoff was missed.
        let view = state.query_view();
        if u64::try_from(view.height()).ok() != Some(through) {
            return Ok(());
        }
        let reconciled = archive.reconcile_certified_state_tip(&view, view.kura())?;
        if archive
            .recovery_through
            .compare_exchange(through, 0, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            self.replay = None;
            iroha_logger::info!(
                height = reconciled.qualification().kura_tip_height(),
                "provider ingest resumed at the certified archive tip"
            );
        }
        Ok(())
    }

    /// Continue the retained replay until `deadline`. A spent budget is an ordinary unfinished
    /// call: the replay keeps its exact position, so the next call never repeats a finished step.
    pub(super) fn restore_suffix(
        &mut self,
        archive: &ProviderIngestFinalizedArchiveV1,
        state: &State,
        last: u64,
        through: u64,
        deadline: Instant,
    ) -> Result<(), Error> {
        let seed = self
            .seed
            .as_ref()
            .filter(|seed| seed.belongs_to(state))
            .ok_or(Error::ArchiveUnavailable {
                reason: "missing original provider archive replay source",
            })?;
        if self
            .replay
            .as_ref()
            .is_none_or(|replay| replay.1.committed().height() < through)
        {
            let view = state.query_view();
            let certified =
                CertifiedArchiveView::resuming(&view, view.kura(), &archive.authentication)
                    .map_err(certified_authentication_error)?;
            let target = certified
                .block(through)
                .map_err(certified_authentication_error)?
                .into_authenticated_execution()
                .map_err(|error| {
                    certified_authentication_error(ArchiveFinalityError::Chain(error))
                })?;
            certified
                .verify_unchanged_through(through)
                .map_err(certified_authentication_error)?;
            drop(certified);
            drop(view);
            if let Some((replay, previous)) = self.replay.as_deref_mut() {
                replay
                    .extend_provider_archive(&target)
                    .map_err(replay_error)?;
                *previous = target;
            } else {
                let replay = seed.begin_provider_archive(&target).map_err(replay_error)?;
                self.replay = Some(Box::new((replay, target)));
            }
        }
        let Some((replay, target)) = self.replay.as_deref_mut() else {
            return Err(Error::ArchiveUnavailable {
                reason: "provider replay initialization failed",
            });
        };
        let mut cursor = last;
        for _ in 0..64 {
            let replayed = replay.provider_archive_view();
            let height =
                u64::try_from(replayed.height()).map_err(|_| Error::ArchiveUnavailable {
                    reason: "provider archive replay height is unrepresentable",
                })?;
            if height > cursor {
                // A persistence refusal retains exactly this replay cut for the next tick.
                // The original State/Kura boundary must still authenticate the same key.
                let key = committed_capture_key(&replayed, replayed.kura())?;
                let projection = capture_projection(&replayed, key, archive.bounds)?;
                let original = state.query_view();
                let certified = CertifiedArchiveView::resuming(
                    &original,
                    original.kura(),
                    &archive.authentication,
                )
                .map_err(certified_authentication_error)?;
                let source = authenticate_archive_anchor(&key, original.network_id(), &certified)?;
                if !replayed.native_execution_tip().is_some_and(|tip| {
                    tip.height() == height
                        && tip.iroha_hash() == source.block_hash()
                        && tip.core_hash() == source.core_hash()
                        && tip.result() == source.result()
                        && tip.root_scope() == source.root_scope()
                }) {
                    return Err(Error::FinalityAuthentication {
                        reason: "isolated provider replay differs from the original certified result",
                    });
                }
                certified
                    .verify_unchanged_through(height)
                    .map_err(certified_authentication_error)?;
                certified.retain_verified_prefix();
                // Keep the live State reader out of both projection construction and file I/O.
                drop(certified);
                drop(original);
                archive.publish_authenticated_projection(&projection)?;
                cursor = height;
            }
            drop(replayed);
            if height >= target.committed().height() {
                self.replay = None;
                return Ok(());
            }
            // Leave the tip to the live State owner. A target that has since become
            // historical can be inserted from this exact replay on a later tick.
            if cursor.saturating_add(1) >= through {
                return Ok(());
            }
            match replay.advance(target, deadline, 1) {
                Ok(_) => {}
                Err(IsolatedReplayError::Deadline) => return Ok(()),
                Err(error) => return Err(replay_error(error)),
            }
        }
        Ok(())
    }
}

fn replay_error(error: IsolatedReplayError) -> Error {
    Error::KuraAuthentication {
        operation: "restore provider archive from isolated certified replay",
        detail: error.to_string(),
    }
}
