//! Send signed fragments to every Torii operator, independently and in DA order.
//!
//! One worker per operator repeats the exact signed request until the operator acknowledges
//! it. Workers in several watcher processes share the outbox. A private lock elects one sender
//! per operator, and any of them can finish what a stopped process began.

use super::{
    publication::{Fragment, PublisherJournal, ReservedSummary, write_output},
    *,
};
use crate::commands::da_common::DaIngestFailure;
use iroha_crypto::PublicKey;
use iroha_data_model::da::ingest::{
    DaIngestReceipt, DaIngestRequest, DaPinScopeAuthorizationV1, DaPinScopeProposalV1,
    DaPinScopeSignatureV1,
};
use norito::codec::{Decode, Encode};
use std::{
    sync::{Condvar, Mutex, MutexGuard, PoisonError, mpsc::Sender},
    time::Instant,
};

const RETRY_MIN: Duration = Duration::from_millis(250);
const RETRY_MAX: Duration = Duration::from_secs(5);
/// How often a worker repeats why its operator does not accept fragments, if the wording has
/// changed. Some reasons contain a number that is new at every attempt.
const REMIND: Duration = Duration::from_secs(60);
/// How far in its future Torii accepts the time at which a fragment was signed.
const MAX_ISSUANCE_LEAD_SECS: u64 = 300;

/// Delivery state of one signed fragment.
#[derive(Debug, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_cli::taikai::delivery::Progress")]
pub(super) struct Progress {
    pub(super) rendition: String,
    pub(super) media_sequence: u64,
    issued_at: u64,
    pub(super) summary: Option<ReservedSummary>,
    /// Enough operators hold the fragment and its own watcher has reported it.
    pub(super) recorded: bool,
    /// Sorted by operator. A decoded map would charge eleven slots of the largest pin for one
    /// short entry. One lagging operator would then exhaust the cursor's decode budget.
    pins: Vec<(u32, Pin)>,
}

/// How far one operator has come. Every step is durable before the next one begins.
#[derive(Clone, Debug, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_cli::taikai::delivery::Pin")]
pub(super) enum Pin {
    /// The publisher signed the operator's pin scope. The reply may have been lost.
    Witnessed(DaPinScopeSignatureV1),
    /// The operator published the fragment. Its evidence is not in the artifact directory yet.
    Acknowledged(CompletedPin),
    /// Receipt and pin authorization are saved beside the other artifacts.
    Captured(CapturedPin),
}

/// Only a verified final response from Torii produces this. The initial
/// proposal carries a receipt too, but does not acknowledge the pin.
#[derive(Clone, Debug, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_cli::taikai::delivery::PublishedPin")]
pub(super) struct PublishedPin {
    pub(super) receipt: DaIngestReceipt,
    pub(super) scope: DaPinScopeProposalV1,
}

impl PublishedPin {
    // Match Torii's source_quota::Reservation::new. Finalized time governs
    // reclamation, so this deadline alone never asserts current availability.
    pub(super) fn source_deadline(&self, issued_at: u64) -> Result<u64> {
        let policy = &self.receipt.retention_policy;
        issued_at
            .max(self.receipt.queued_at_unix)
            .checked_add(
                policy
                    .hot_retention_secs
                    .max(policy.cold_retention_secs)
                    .max(1),
            )
            .ok_or_else(|| eyre!("Taikai source retention deadline overflow"))
    }
}

#[derive(Clone, Debug, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_cli::taikai::delivery::CompletedPin")]
pub(super) struct CompletedPin {
    witness: DaPinScopeSignatureV1,
    pin: PublishedPin,
    acknowledged_unix_ms: u64,
}

#[derive(Clone, Copy, Debug, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_cli::taikai::delivery::CapturedPin")]
pub(super) struct CapturedPin {
    pub(super) source_expires_at_unix: u64,
    pub(super) acknowledged_unix_ms: u64,
}

impl Progress {
    pub(super) fn new(rendition: &str, media_sequence: u64, issued_at: u64) -> Self {
        Self {
            rendition: rendition.to_owned(),
            media_sequence,
            issued_at,
            summary: None,
            recorded: false,
            pins: Vec::new(),
        }
    }

    /// Each stored operator may contribute at most one pin. Lookup relies on this order.
    pub(super) fn valid_pin_indices(&self, operators: u32) -> bool {
        self.pins.is_sorted_by(|a, b| a.0 < b.0)
            && self.pins.last().is_none_or(|(index, _)| *index < operators)
    }

    fn pin(&self, index: u32) -> Option<&Pin> {
        let position = self
            .pins
            .binary_search_by_key(&index, |(operator, _)| *operator);
        position.ok().map(|position| &self.pins[position].1)
    }

    fn set_pin(&mut self, index: u32, pin: Pin) {
        match self
            .pins
            .binary_search_by_key(&index, |(operator, _)| *operator)
        {
            Ok(position) => self.pins[position].1 = pin,
            Err(position) => self.pins.insert(position, (index, pin)),
        }
    }

    pub(super) fn captured(&self, index: u32) -> Option<CapturedPin> {
        match self.pin(index) {
            Some(Pin::Captured(pin)) => Some(*pin),
            _ => None,
        }
    }

    /// Whether this operator has at least proposed a pin for the fragment.
    pub(super) fn answered(&self, index: u32) -> bool {
        self.pin(index).is_some()
    }

    /// A fragment whose evidence from each of `operators` is on disk.
    #[cfg(test)]
    pub(super) fn held_by(mut self, operators: std::ops::Range<u32>) -> Self {
        let pin = CapturedPin {
            source_expires_at_unix: self.issued_at,
            acknowledged_unix_ms: self.issued_at,
        };
        for index in operators.rev() {
            self.set_pin(index, Pin::Captured(pin));
        }
        self
    }

    /// Model a malformed saved sequence without sorting or deduplicating it on insertion.
    #[cfg(test)]
    pub(super) fn overwrite_stored_indices(&mut self, indices: &[u32]) {
        assert_eq!(self.pins.len(), indices.len());
        for ((operator, _), index) in self.pins.iter_mut().zip(indices) {
            *operator = *index;
        }
    }

    /// Operators whose verified evidence is on disk.
    pub(super) fn held(&self) -> impl Iterator<Item = (u32, CapturedPin)> + '_ {
        self.pins.iter().filter_map(|(index, pin)| match pin {
            Pin::Captured(pin) => Some((*index, *pin)),
            _ => None,
        })
    }
}

/// One operator's publication endpoint.
pub(super) trait PublicationSink: Sync {
    fn publish(
        &self,
        request: DaIngestRequest,
        before_send: &mut dyn FnMut(&DaIngestRequest) -> Result<()>,
    ) -> Result<PublishedPin>;
}

impl PublicationSink for DaPublisher {
    fn publish(
        &self,
        request: DaIngestRequest,
        before_send: &mut dyn FnMut(&DaIngestRequest) -> Result<()>,
    ) -> Result<PublishedPin> {
        let response = self.publish_with_witness(request, before_send)?;
        Ok(PublishedPin {
            receipt: response.receipt,
            scope: response
                .pin_scope
                .ok_or_else(|| eyre!("missing published pin scope"))?,
        })
    }
}

/// What one delivery attempt found.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Step {
    /// The operator holds every signed fragment.
    Idle,
    /// Another watcher process is sending to this operator.
    Leased,
    /// The operator acknowledged this DA sequence and its evidence is saved.
    Delivered(u64),
    /// The publisher gave up on this operator for the rest of the stream.
    Detached(u64),
}

impl PublisherJournal {
    /// Finish the oldest fragment this operator does not hold yet.
    pub(super) fn deliver_next(&self, index: u32, sink: &dyn PublicationSink) -> Result<Step> {
        let Some(_lease) = self.try_operator_lease(index)? else {
            return Ok(Step::Leased);
        };
        let (detached, next) = self.read(|cursor| {
            let next = cursor.backlog.iter().find_map(|(sequence, progress)| {
                progress.captured(index).is_none().then(|| {
                    (
                        *sequence,
                        progress.media_sequence,
                        progress.issued_at,
                        progress.pin(index).cloned(),
                    )
                })
            });
            (cursor.detached.get(&index).copied(), next)
        })?;
        if let Some(sequence) = detached {
            return Ok(Step::Detached(sequence));
        }
        let Some((sequence, media_sequence, issued_at, pin)) = next else {
            return Ok(Step::Idle);
        };
        let result = self.deliver(index, sink, (sequence, media_sequence, issued_at), pin);
        // Another watcher can detach this operator during the exchange and forget the fragment.
        if result.is_err()
            && let Some(sequence) = self.read(|cursor| cursor.detached.get(&index).copied())?
        {
            return Ok(Step::Detached(sequence));
        }
        match result {
            Ok(()) => Ok(Step::Delivered(sequence)),
            Err(error) => {
                let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
                Err(explain_early(error, issued_at, now))
            }
        }
    }

    fn deliver(
        &self,
        index: u32,
        sink: &dyn PublicationSink,
        (sequence, media_sequence, issued_at): (u64, u64, u64),
        pin: Option<Pin>,
    ) -> Result<()> {
        let fragment = self.fragment(sequence)?;
        let completed = self.acknowledge(index, sink, &fragment.request, pin)?;
        let expires = completed.pin.source_deadline(issued_at)?;
        Self::write_evidence(index, &fragment, media_sequence, &completed)?;
        // If this operator was detached in between, its evidence stays and changes nothing.
        self.update(|cursor| {
            if let Ok(progress) = cursor.progress(sequence) {
                progress.set_pin(
                    index,
                    Pin::Captured(CapturedPin {
                        source_expires_at_unix: expires,
                        acknowledged_unix_ms: completed.acknowledged_unix_ms,
                    }),
                );
            }
            Ok(())
        })
    }

    /// A response can be lost on either side of the pin exchange. The outbox holds the original
    /// signature, the first durable step adds the exact producer witness and the second the
    /// final acknowledgement. An operator never sees a second version of either.
    fn acknowledge(
        &self,
        index: u32,
        sink: &dyn PublicationSink,
        original: &DaIngestRequest,
        saved: Option<Pin>,
    ) -> Result<CompletedPin> {
        let sequence = original.sequence;
        let operator = &self.targets[index as usize].0;
        let publisher = &original.signatures[0].signer;
        let mut witness = match saved {
            Some(Pin::Acknowledged(completed)) => {
                self.verify(operator, original, &completed.witness, &completed.pin)?;
                return Ok(completed);
            }
            Some(Pin::Witnessed(witness)) => Some(witness),
            Some(Pin::Captured(_)) => eyre::bail!("DA sequence {sequence} is already delivered"),
            None => None,
        };
        let mut request = original.clone();
        request.pin_scope_signatures.extend(witness.clone());
        let pin = sink.publish(request, &mut |authorized| {
            eyre::ensure!(
                original.signing_digest() == authorized.signing_digest()
                    && original.signatures == authorized.signatures
                    && witness.is_none()
                    && authorized.pin_scope_signatures.len() == 1
                    && &authorized.pin_scope_signatures[0].signer == publisher,
                "pin negotiation changed the original signed publication"
            );
            let signed = authorized.pin_scope_signatures[0].clone();
            self.update(|cursor| {
                let progress = cursor.progress(sequence)?;
                progress.set_pin(index, Pin::Witnessed(signed.clone()));
                Ok(())
            })?;
            witness = Some(signed);
            Ok(())
        })?;
        let witness = witness
            .ok_or_else(|| eyre!("operator acknowledged a pin without a saved producer witness"))?;
        self.verify(operator, original, &witness, &pin)?;
        let completed = CompletedPin {
            witness,
            pin,
            acknowledged_unix_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)?
                .as_millis()
                .try_into()?,
        };
        self.update(|cursor| {
            let progress = cursor.progress(sequence)?;
            progress.set_pin(index, Pin::Acknowledged(completed.clone()));
            Ok(())
        })?;
        Ok(completed)
    }

    fn verify(
        &self,
        operator: &PublicKey,
        original: &DaIngestRequest,
        witness: &DaPinScopeSignatureV1,
        pin: &PublishedPin,
    ) -> Result<()> {
        eyre::ensure!(
            witness.signer == original.signatures[0].signer,
            "pin witness differs from publisher"
        );
        let mut request = original.clone();
        request.pin_scope_signatures = vec![witness.clone()];
        da::verify_da_pin_receipt(&request, &pin.scope, &pin.receipt, operator)
    }

    fn write_evidence(
        index: u32,
        fragment: &Fragment,
        media_sequence: u64,
        completed: &CompletedPin,
    ) -> Result<()> {
        let layout = IngestOutputLayout::at(PathBuf::from(&fragment.artifact_root));
        let slug = layout
            .allocate_paths(
                &fragment.source(),
                media_sequence,
                fragment.request.sequence,
            )
            .slug;
        let (receipt, authorization) = layout.operator_paths(&slug, index);
        write_output(&receipt, &norito::to_bytes(&completed.pin.receipt)?)?;
        write_output(
            &authorization,
            &norito::to_bytes(&DaPinScopeAuthorizationV1 {
                scope: completed.pin.scope.scope(),
                signatures: vec![completed.witness.clone()],
            })?,
        )
    }
}

/// Something the operator of the publisher should know. The watcher prints these in order.
#[derive(Debug)]
pub(super) enum Notice {
    /// The operator is unreachable or busy, or its reason has changed. The worker keeps retrying.
    Retrying(u32, String),
    /// The operator answered again.
    Recovered(u32, u64),
    /// The operator refused the exact request or answered with an invalid receipt.
    Stopped(u32, eyre::Report),
    /// The journal or an artifact cannot be written here. No operator is at fault.
    Local(eyre::Report),
}

/// Wakes the signer and the workers of one process. Sibling processes are noticed by polling.
#[derive(Default)]
pub(super) struct Bell {
    state: Mutex<BellState>,
    changed: Condvar,
}

#[derive(Clone, Copy, Default)]
struct BellState {
    rings: u64,
    stopped: bool,
}

impl Bell {
    fn state(&self) -> MutexGuard<'_, BellState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn ring(&self) {
        self.state().rings += 1;
        self.changed.notify_all();
    }

    pub(super) fn stop(&self) {
        self.state().stopped = true;
        self.changed.notify_all();
    }

    pub(super) fn stopped(&self) -> bool {
        self.state().stopped
    }

    /// Wait for a ring the caller has not seen yet, for a stop, or for `limit`.
    pub(super) fn wait(&self, seen: &mut u64, limit: Duration) {
        let state = self.state();
        let (state, _) = self
            .changed
            .wait_timeout_while(state, limit, |state| state.rings == *seen && !state.stopped)
            .unwrap_or_else(PoisonError::into_inner);
        *seen = state.rings;
    }

    /// Back off for `limit`, whatever the other workers achieve in the meantime.
    fn pause(&self, limit: Duration) {
        let state = self.state();
        drop(
            self.changed
                .wait_timeout_while(state, limit, |state| !state.stopped),
        );
    }
}

/// A fragment keeps the time at which it was signed, also after a wrong clock was corrected. Say
/// how long Torii will go on refusing it.
pub(super) fn explain_early(error: eyre::Report, issued_at: u64, now: u64) -> eyre::Report {
    let wait = issued_at.saturating_sub(now.saturating_add(MAX_ISSUANCE_LEAD_SECS));
    if wait == 0 || DaIngestFailure::status(&error) != Some(reqwest::StatusCode::TOO_EARLY) {
        return error;
    }
    error.wrap_err(format!(
        "the clock of this computer was ahead when the oldest waiting fragment was signed. Operators accept it in {wait} s. Run the same command then, or open a new stream"
    ))
}

/// Why an operator does not accept fragments, and since when.
struct Failing {
    since: Instant,
    kind: Option<(
        std::mem::Discriminant<DaIngestFailure>,
        Option<reqwest::StatusCode>,
    )>,
    reason: String,
    told: Instant,
}

/// Deliver to one operator until the watcher stops or the operator refuses a fragment.
pub(super) fn run_worker(
    journal: &PublisherJournal,
    index: u32,
    sink: &dyn PublicationSink,
    poll: Duration,
    bell: &Bell,
    notices: &Sender<Notice>,
) {
    let mut seen = 0;
    let mut failing: Option<Failing> = None;
    let mut delay = RETRY_MIN;
    while !bell.stopped() {
        match journal.deliver_next(index, sink) {
            Ok(Step::Delivered(_)) => {
                if let Some(Failing { since, .. }) = failing.take() {
                    let _ = notices.send(Notice::Recovered(index, since.elapsed().as_secs()));
                }
                delay = RETRY_MIN;
                bell.ring();
            }
            Ok(step @ (Step::Idle | Step::Leased)) => {
                // The worker of a sibling rendition may have delivered what failed here.
                if matches!(step, Step::Idle)
                    && let Some(Failing { since, .. }) = failing.take()
                {
                    let _ = notices.send(Notice::Recovered(index, since.elapsed().as_secs()));
                    delay = RETRY_MIN;
                }
                bell.wait(&mut seen, poll);
            }
            Ok(Step::Detached(sequence)) => {
                let _ = notices.send(Notice::Stopped(
                    index,
                    eyre!(
                        "detached from this stream after missing DA sequence {sequence}. It cannot rejoin, because operators accept only contiguous sequences"
                    ),
                ));
                bell.ring();
                return;
            }
            // An operator that has signed an answer has the right address, so it may only be away.
            Err(error)
                if DaIngestFailure::may_retry(&error)
                    || DaIngestFailure::may_come_from_a_proxy(&error)
                        && journal.has_accepted(index).unwrap_or(false) =>
            {
                let reason = format!("{error:#}");
                let kind = DaIngestFailure::kind(&error);
                let told = failing.as_ref().is_some_and(|known| {
                    known.kind == kind && (known.reason == reason || known.told.elapsed() < REMIND)
                });
                if !told {
                    let _ = notices.send(Notice::Retrying(index, reason.clone()));
                    let now = Instant::now();
                    failing = Some(Failing {
                        since: failing.map_or(now, |known| known.since),
                        kind,
                        reason,
                        told: now,
                    });
                    bell.ring();
                }
                bell.pause(delay);
                delay = (delay * 2).min(RETRY_MAX);
            }
            Err(error) => {
                let local = error.chain().any(|cause| cause.is::<std::io::Error>());
                let _ = notices.send(if local {
                    Notice::Local(error)
                } else {
                    Notice::Stopped(index, error)
                });
                bell.ring();
                return;
            }
        }
    }
}
