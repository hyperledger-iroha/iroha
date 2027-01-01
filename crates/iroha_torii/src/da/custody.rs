//! Finalized-time reclamation of paid media and its evidence.
//!
//! A fragment leaves in three durable steps. Its shards go when finalized chain
//! time passes the deadline that was frozen at admission. Its signed evidence
//! follows in DA order, after the stream floor has moved past it. The evidence of
//! an open routing window stays, so that a publisher can close the window after a
//! pause. The replay window goes last, when the stream has been idle for the
//! configured period. Torii refuses an older opening without a window, so no
//! tombstone is needed.
//!
//! Nothing here reads the wall clock.

use std::{io, path::PathBuf, sync::Arc, time::Duration};

use axum::http::StatusCode;
use iroha_core::da::ReplayCache;
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    NetworkId,
    da::types::StorageTicketId,
    taikai::{TaikaiSegmentEnvelopeV1, TaikaiStreamBindingV1},
    transaction::SignedTransaction,
};

use super::{
    DaReceiptLog,
    floors::{self, StreamFloor},
    persistence,
    source::{self, Budget},
    taikai::{published, stream::PaidStream, taikai_ingest},
};

/// Tickets retired between two checks for newly finalized time.
const RETIRE_BATCH: usize = 64;
/// How long one run removes evidence before it lets the publisher of the stream continue.
const REMOVAL_TIME: Duration = Duration::from_millis(100);
/// How often the worker looks for a later finalized block.
const POLL: Duration = Duration::from_secs(2);
/// When work that was busy, damaged or not yet anchored is tried again.
const POSTPONED: Duration = Duration::from_secs(30);

/// The state and services that bound retained media on one node.
#[derive(Clone)]
pub(crate) struct MediaCustody {
    pub(crate) spool: PathBuf,
    pub(crate) network_id: NetworkId,
    pub(crate) receipt_log: Arc<DaReceiptLog>,
    pub(crate) replay_cache: Arc<ReplayCache>,
    pub(crate) lifecycle: Arc<parking_lot::Mutex<()>>,
    /// Finalized seconds without retained media before a replay window is released.
    pub(crate) stream_idle_secs: u64,
    /// An anchor service must acknowledge published evidence before its removal.
    pub(crate) anchored: bool,
    /// Ends a sweep between two of its steps.
    pub(crate) shutdown: iroha_futures::supervisor::ShutdownSignal,
}

/// Work completed by one sweep.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Reclaimed {
    /// Tickets whose shards were removed.
    pub(crate) sources: usize,
    /// Fragments whose signed evidence was removed.
    pub(crate) fragments: usize,
    /// Streams whose replay window was released.
    pub(crate) streams: usize,
    /// Work that was due but is still busy, damaged or waiting for its anchor.
    pub(crate) postponed: usize,
}

/// One bounded run through the expired fragments of a stream.
#[derive(Clone, Copy, Debug, Default)]
struct Run {
    removed: usize,
    /// A fragment waits for its anchor. A longer retention needs no other look,
    /// because it ends with a later finalized block.
    waits: bool,
}

fn invalid(message: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

fn stream_binding(transaction: [u8; 32]) -> io::Result<TaikaiStreamBindingV1> {
    let binding =
        TaikaiStreamBindingV1::new(HashOf::from_untyped_unchecked(Hash::prehashed(transaction)));
    if binding.transaction_hash.as_ref() != transaction.as_slice() {
        return Err(invalid("noncanonical Taikai stream transaction"));
    }
    Ok(binding)
}

/// The replay window that one paid request will use.
///
/// This check mirrors [`MediaCustody::retire_stream`]. Callers that publish hold the replay
/// lifecycle lock, so a window cannot be released between check and use. An upload session
/// checks early without it.
pub(super) struct StreamWindow {
    spool: PathBuf,
    receipt_log: Arc<DaReceiptLog>,
    openings: super::Openings,
    lane_epoch: iroha_core::da::LaneEpoch,
    transaction: HashOf<SignedTransaction>,
    sequence: u64,
    opened_secs: u64,
    idle_secs: u64,
}

impl StreamWindow {
    pub(super) fn new(
        app: &crate::AppState,
        paid: PaidStream,
        lane_epoch: iroha_core::da::LaneEpoch,
        sequence: u64,
    ) -> Self {
        Self {
            spool: app.da_ingest.manifest_store_dir.clone(),
            receipt_log: Arc::clone(&app.da_receipt_log),
            openings: app.taikai_openings.clone(),
            lane_epoch,
            transaction: paid.binding.transaction_hash,
            sequence,
            opened_secs: paid.opened_secs,
            idle_secs: app.da_ingest.stream_idle_secs.get(),
        }
    }

    /// Refuse a reclaimed sequence, a closed stream, and a new stream that
    /// would take the capacity reserved for other DA lanes.
    pub(super) fn require_open(&self, finalized: u64) -> Result<(), (StatusCode, String)> {
        let floor = floors::load(&self.spool, self.lane_epoch).map_err(|error| {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                format!("cannot read the retained range of this stream: {error}"),
            )
        })?;
        if let Some(floor) = floor {
            if floor.transaction.as_slice() != self.transaction.as_ref() {
                return Err((
                    StatusCode::CONFLICT,
                    "another paid stream uses this lane and epoch; open a new stream".to_owned(),
                ));
            }
            if self.sequence < floor.sequence {
                return Err((
                    StatusCode::CONFLICT,
                    format!(
                        "DA sequence {} of this stream has expired; this node retains sequences from {}",
                        self.sequence, floor.sequence
                    ),
                ));
            }
        }
        if self.receipt_log.window_head(self.lane_epoch).is_some() {
            return Ok(());
        }
        if finalized >= self.opened_secs.saturating_add(self.idle_secs) {
            return Err((
                StatusCode::GONE,
                format!(
                    "this stream was opened more than {} s ago and has no retained media on this node; open a new stream",
                    self.idle_secs
                ),
            ));
        }
        let (paid, limit) = self.receipt_log.paid_window_usage();
        if paid >= paid_window_limit(limit) {
            return Err((
                StatusCode::SERVICE_UNAVAILABLE,
                format!(
                    "this node already serves {paid} streams; retry when one closes, use another operator, or raise torii.da_ingest.replay_cache_max_lane_epochs"
                ),
            ));
        }
        let own = self
            .openings
            .other_streams(&self.transaction)
            .into_iter()
            .filter(|(_, window)| self.receipt_log.window_head(*window).is_some())
            .count();
        if own >= account_window_limit(limit) {
            return Err((
                StatusCode::SERVICE_UNAVAILABLE,
                format!(
                    "this node already serves {own} streams of this account; retry when one closes, use another operator, or raise torii.da_ingest.replay_cache_max_lane_epochs"
                ),
            ));
        }
        Ok(())
    }
}

/// Paid streams are permissionless, so they leave a quarter of all replay
/// windows to ordinary DA producers.
const fn paid_window_limit(limit: usize) -> usize {
    let reserved = limit.div_ceil(4);
    if limit > reserved {
        limit - reserved
    } else {
        1
    }
}

/// One account can hold a quarter of the paid windows, and at least four. A window costs one
/// opening fee and one small fragment a day, so without this limit one account could close
/// a node to new streams. Streams that nobody has used since the node started do not count.
const fn account_window_limit(limit: usize) -> usize {
    let paid = paid_window_limit(limit);
    if paid / 4 > 4 {
        paid / 4
    } else if paid > 4 {
        4
    } else {
        paid
    }
}

impl MediaCustody {
    /// Reclaim everything that `finalized` permits.
    ///
    /// One damaged stream, ticket or stray file is reported and stays charged. It cannot
    /// hold back the others. A shutdown ends the sweep early, and the next one continues.
    ///
    /// # Errors
    /// Returns only failures that affect the whole spool.
    pub(crate) fn sweep(&self, finalized: u64) -> io::Result<Reclaimed> {
        let mut total = Reclaimed::default();
        if self.spool.as_os_str().is_empty() {
            return Ok(total);
        }
        loop {
            if self.shutdown.is_sent() {
                return Ok(total);
            }
            let (retired, postponed) =
                source::retire_expired(&self.spool, finalized, RETIRE_BATCH)?;
            total.sources += retired;
            if retired < RETIRE_BATCH {
                total.postponed += postponed;
                break;
            }
        }
        for transaction in source::streams_with_evidence(&self.spool)? {
            loop {
                if self.shutdown.is_sent() {
                    return Ok(total);
                }
                match self.reclaim_fragments(transaction, finalized) {
                    Ok(run) => {
                        total.fragments += run.removed;
                        if run.removed == 0 {
                            total.postponed += usize::from(run.waits);
                            break;
                        }
                    }
                    Err(error) => {
                        total.postponed += 1;
                        iroha_logger::warn!(
                            stream = %hex::encode(transaction),
                            %error,
                            "expired Taikai evidence is still retained"
                        );
                        break;
                    }
                }
            }
        }
        let (floors, damaged) = floors::scan(&self.spool)?;
        total.postponed += damaged;
        for floor in floors {
            if self.shutdown.is_sent() {
                return Ok(total);
            }
            match self.retire_stream(&floor, finalized) {
                Ok(retired) => total.streams += usize::from(retired),
                Err(error) => {
                    total.postponed += 1;
                    iroha_logger::warn!(
                        stream = %hex::encode(floor.transaction),
                        %error,
                        "idle Taikai stream still holds its replay window"
                    );
                }
            }
        }
        Ok(total)
    }

    /// Remove one bounded run of expired fragments of a stream, oldest first.
    fn reclaim_fragments(&self, transaction: [u8; 32], finalized: u64) -> io::Result<Run> {
        if source::expired_fragments(&self.spool, &transaction, 0)?.len() == 0 {
            // An interrupted release can leave an empty directory.
            source::settle(&self.spool)?;
            return Ok(Run::default());
        }
        let binding = stream_binding(transaction)?;
        // An interrupted publication still needs its evidence.
        taikai_ingest::recover_pin(&self.spool, binding, &self.receipt_log)?;
        let guard = taikai_ingest::stream_guard(&self.spool, &binding.alias_binding())?;
        let mut rows = source::expired_fragments(&self.spool, &transaction, 0)?;
        let expired = rows.len();
        let Some(first) = rows.next().transpose()? else {
            return Ok(Run::default());
        };
        let lane_epoch = iroha_core::da::LaneEpoch::new(
            iroha_model_base::topology::LaneId::new(first.lane),
            first.epoch,
        );
        if first.epoch != binding.epoch() {
            return Err(invalid("expired fragment belongs to another stream epoch"));
        }
        let current = floors::load(&self.spool, lane_epoch)?;
        if current.is_some_and(|floor| floor.transaction != transaction) {
            return Err(invalid("two paid streams share one DA replay window"));
        }
        let mut floor = current.unwrap_or(StreamFloor {
            transaction,
            lane: first.lane,
            epoch: first.epoch,
            sequence: 0,
            media: 0,
            deadline: 0,
        });
        let alias = binding.alias_binding();
        let head = self.receipt_log.window_head(lane_epoch);
        // A request beyond the head was admitted but never got a receipt. It does not
        // wait for the fragments before it, because its publisher may send it again.
        let refused = source::expired_fragments(
            &self.spool,
            &transaction,
            head.map_or(0, |head| head.saturating_add(1)),
        )?;
        let published = std::iter::once(Ok(first)).chain(rows);
        let rows: Box<dyn Iterator<Item = io::Result<_>>> = if refused.len() == 0 {
            Box::new(published)
        } else {
            Box::new(refused)
        };
        let newest = head
            .map(|head| self.media_position(&transaction, head))
            .transpose()?
            .flatten();
        let mut waits = false;
        let mut released = Vec::new();
        for row in rows.take(source::FORGET_BATCH) {
            let row = row?;
            let fragment = row
                .fragment
                .ok_or_else(|| invalid("missing Taikai coordinates"))?;
            if row.lane != floor.lane || row.epoch != floor.epoch {
                return Err(invalid("expired fragment belongs to another replay window"));
            }
            let sequence = fragment.sequence;
            let ticket = StorageTicketId::new(row.ticket);
            let retained = head.is_some_and(|head| sequence <= head) && sequence >= floor.sequence;
            // A request that was refused before its receipt leaves a row, and another
            // ticket may have taken the sequence since.
            let replaced =
                retained && !persistence::has_receipt(&self.spool, lane_epoch, sequence, &ticket)?;
            if retained && !replaced {
                if sequence > floor.sequence {
                    // An earlier fragment asked for a longer retention.
                    break;
                }
                let envelope = published::load(&self.spool, &transaction, sequence)?
                    .map(|evidence| {
                        norito::decode_from_bytes::<TaikaiSegmentEnvelopeV1>(&evidence.envelope)
                    })
                    .transpose()
                    .map_err(invalid)?;
                if self.anchored
                    && taikai_ingest::awaits_anchor(
                        &self.spool,
                        &guard,
                        &alias,
                        lane_epoch,
                        (sequence, &ticket),
                        envelope.as_ref(),
                    )?
                {
                    waits = true;
                    break;
                }
                // The checkpoint that closes a window names all its fragments.
                if let Some(envelope) = &envelope
                    && finalized < row.expires.saturating_add(self.stream_idle_secs)
                    && guard.may_still_close(envelope.segment_sequence, newest)
                {
                    break;
                }
                if let Some(envelope) = envelope {
                    floor.media = floor.media.max(envelope.segment_sequence.saturating_add(1));
                }
                floor.sequence = sequence + 1;
                floor.deadline = floor.deadline.max(row.expires);
            }
            released.push((row, sequence, ticket, replaced));
        }
        if released.is_empty() {
            return Ok(Run { removed: 0, waits });
        }
        // From here a restart no longer expects these receipts, and no later
        // request can publish at a media position whose evidence is gone.
        if floor.sequence > 0 && current != Some(floor) {
            floors::store(&self.spool, &floor)?;
        }
        // The next sweep repeats an interrupted removal, so one flush is enough for all. A
        // publisher of the same stream waits meanwhile, so the rest is left to the next run.
        let started = std::time::Instant::now();
        let mut removed = 0;
        iroha_fs::durable_commit(
            || {
                for (_, sequence, ticket, replaced) in &released {
                    if removed != 0 && started.elapsed() >= REMOVAL_TIME {
                        break;
                    }
                    taikai_ingest::remove_fragment(
                        &self.spool,
                        (!replaced).then_some(&transaction),
                        &alias,
                        lane_epoch,
                        *sequence,
                        ticket,
                    )?;
                    persistence::remove_reclaimed_fragment(
                        &self.spool,
                        (!replaced).then_some(&self.network_id),
                        lane_epoch,
                        *sequence,
                        ticket,
                    )?;
                    removed += 1;
                }
                Ok(())
            },
            |error: io::Error| error,
        )?;
        released.truncate(removed);
        drop(guard);
        let count = released.len();
        // No floor points to a stream that never consumed a sequence. Remove what is left of
        // it before its last rows, so that an interrupted sweep starts here again. A request
        // that arrives meanwhile creates its files again.
        if floor.sequence == 0 && head.is_none() && count == expired {
            let _lifecycle = self.lifecycle.lock();
            if self.receipt_log.window_head(lane_epoch).is_none() {
                persistence::remove_stream_assignments(
                    &self.spool,
                    &self.network_id,
                    lane_epoch,
                    false,
                )?;
                taikai_ingest::remove_stream(&self.spool, &alias)?;
            }
        }
        source::forget(
            &self.spool,
            released.into_iter().map(|(row, ..)| row).collect(),
        )?;
        Ok(Run {
            removed: count,
            waits,
        })
    }

    /// The media sequence published at one DA sequence.
    fn media_position(&self, transaction: &[u8; 32], sequence: u64) -> io::Result<Option<u64>> {
        published::load(&self.spool, transaction, sequence)?
            .map(|evidence| {
                norito::decode_from_bytes::<TaikaiSegmentEnvelopeV1>(&evidence.envelope)
                    .map(|envelope| envelope.segment_sequence)
                    .map_err(invalid)
            })
            .transpose()
    }

    /// Release the replay window of a stream without retained media.
    fn retire_stream(&self, floor: &StreamFloor, finalized: u64) -> io::Result<bool> {
        if finalized < floor.deadline.saturating_add(self.stream_idle_secs) {
            return Ok(false);
        }
        let _lifecycle = self.lifecycle.lock();
        let lane_epoch = floor.lane_epoch();
        // A publisher may have resumed since the caller listed the floors.
        if floors::load(&self.spool, lane_epoch)? != Some(*floor)
            || self
                .receipt_log
                .window_head(lane_epoch)
                .is_some_and(|head| head >= floor.sequence)
        {
            return Ok(false);
        }
        self.receipt_log
            .retire_stream_window(lane_epoch, floor.sequence)
            .map_err(invalid)?;
        self.replay_cache.clear_lane_epoch(lane_epoch);
        persistence::remove_stream_assignments(&self.spool, &self.network_id, lane_epoch, true)?;
        published::remove_stream(&self.spool, &floor.transaction)?;
        taikai_ingest::remove_stream(
            &self.spool,
            &stream_binding(floor.transaction)?.alias_binding(),
        )?;
        // The floor goes last. Until then a restart restores the consumed
        // sequences, and the next sweep repeats these steps.
        floors::remove(&self.spool, lane_epoch)?;
        Ok(true)
    }
}

/// Export what retained media occupies on this node and where admission stops.
pub(super) fn report_usage(
    custody: &MediaCustody,
    budget: Budget<'_>,
    telemetry: &crate::routing::MaybeTelemetry,
) -> io::Result<()> {
    if !telemetry.is_enabled() || custody.spool.as_os_str().is_empty() {
        return Ok(());
    }
    let (all, paid) = source::usage(&custody.spool)?;
    let free = source::free_space(&custody.spool)?;
    let (streams, windows) = custody.receipt_log.paid_window_usage();
    let count = |value: usize| u64::try_from(value).unwrap_or(u64::MAX);
    telemetry.with_metrics(|metrics| {
        for (resource, used, limit) in [
            ("all_bytes", all, budget.total),
            ("paid_bytes", paid, budget.paid()),
            (
                "paid_streams",
                count(streams),
                count(paid_window_limit(windows)),
            ),
        ] {
            metrics.set_torii_da_custody(resource, used, limit);
        }
        if let Some((reserved, available)) = free {
            metrics.set_torii_da_custody("free_space", reserved, available);
        }
    });
    Ok(())
}

/// Run a sweep each time finalized chain time has advanced.
pub(crate) fn spawn_media_custody_worker(
    custody: MediaCustody,
    config: &iroha_config::parameters::actual::DaIngest,
    telemetry: crate::routing::MaybeTelemetry,
    state: Arc<iroha_core::state::State>,
) -> tokio::task::JoinHandle<crate::ToriiCriticalWorkerExit> {
    let budget = Budget::new(config);
    let shutdown = custody.shutdown.clone();
    tokio::spawn(async move {
        let mut ticks = tokio::time::interval(POLL);
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut swept = 0;
        let mut repeat: Option<tokio::time::Instant> = None;
        loop {
            tokio::select! {
                () = shutdown.receive() => {
                    return crate::ToriiCriticalWorkerExit::StoppedByShutdown;
                }
                _ = ticks.tick() => {}
            }
            let (work, metrics) = (custody.clone(), telemetry.clone());
            match tokio::task::spawn_blocking(move || report_usage(&work, budget, &metrics)).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    iroha_logger::warn!(%error, "cannot read the DA custody usage");
                }
                Err(error) => {
                    iroha_logger::warn!(%error, "the DA custody usage report stopped");
                }
            }
            let finalized = super::ingest::finalized_source_time(&state);
            // An idle chain finalizes nothing, so postponed work cannot wait for the
            // next block.
            if finalized == swept
                && repeat.is_none_or(|repeat| tokio::time::Instant::now() < repeat)
            {
                continue;
            }
            let work = custody.clone();
            match tokio::task::spawn_blocking(move || work.sweep(finalized)).await {
                Ok(Ok(reclaimed)) => {
                    swept = finalized;
                    repeat =
                        (reclaimed.postponed != 0).then(|| tokio::time::Instant::now() + POSTPONED);
                    if reclaimed.sources + reclaimed.fragments + reclaimed.streams != 0 {
                        iroha_logger::info!(
                            finalized,
                            sources = reclaimed.sources,
                            fragments = reclaimed.fragments,
                            streams = reclaimed.streams,
                            "reclaimed expired DA custody"
                        );
                    }
                }
                Ok(Err(error)) => {
                    iroha_logger::error!(%error, "DA custody reclamation failed; retrying");
                }
                Err(error) => {
                    iroha_logger::error!(%error, "DA custody reclamation stopped; retrying");
                }
            }
        }
    })
}
