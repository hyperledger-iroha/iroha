//! Source transfers that run beside the finalized scan.
//!
//! A payload can take hours to arrive. Each transfer holds its durable claim in a task of its
//! own, so later scans still admit, sign, submit and reconcile every other assignment. A
//! finished transfer only records the stored payload. The next scan completes it against the
//! finalized row of that time.

use std::{
    collections::{BTreeSet, VecDeque},
    future::Future,
    sync::Arc,
    time::Duration,
};

use tokio::task::JoinSet;

use super::{
    FinalizedProviderIngestAuthorizationV1, ProviderIngestAuthenticatedSourceFetchV1,
    ProviderIngestClockV1, ProviderIngestDeadLetterReasonV1, ProviderIngestFailureClassV1,
    ProviderIngestFinalizedAnchorLeaseV1, ProviderIngestFinalizedCursorV1,
    ProviderIngestFinalizedMusubiArchiveClaimV1, ProviderIngestLocalStorageErrorV1,
    ProviderIngestLocalStorageV1, ProviderIngestLocalStoredV1,
    ProviderIngestMusubiArchiveFetchBindingV1, ProviderIngestOutbox, ProviderIngestOutboxError,
    ProviderIngestRuntimeErrorV1, ProviderIngestRuntimePolicyV1, ProviderIngestSourceClaimV1,
    ProviderIngestSourceFetchErrorV1, ProviderIngestSourceRequestV1, ProviderIngestTickOutcomeV1,
    ValidatedAssignmentV1, local_stored_matches,
};

/// One claimed assignment and everything its transfer needs.
pub(super) struct SourceJobV1 {
    pub(super) claim: ProviderIngestSourceClaimV1,
    pub(super) assignment: ValidatedAssignmentV1,
    pub(super) cursor: ProviderIngestFinalizedCursorV1,
    /// Keeps the scanned finalized anchor until the job reaches its next durable state.
    pub(super) anchor: Arc<ProviderIngestFinalizedAnchorLeaseV1>,
}

/// The adapters that one transfer uses.
pub(super) struct SourceTransferV1<Fetch, Storage, Clock> {
    pub(super) policy: ProviderIngestRuntimePolicyV1,
    pub(super) outbox: ProviderIngestOutbox,
    pub(super) fetch: Arc<Fetch>,
    pub(super) storage: Arc<Storage>,
    pub(super) clock: Arc<Clock>,
}

enum LeaseOperationOutcomeV1<T> {
    Completed(T),
    TimedOut,
}

struct EndedTransferV1 {
    manifest_digest: [u8; 32],
    order_id: [u8; 32],
    /// Whether the exact payload is stored now.
    stored: Result<bool, ProviderIngestRuntimeErrorV1>,
}

/// The transfers of one runtime. Dropping it aborts them.
#[derive(Default)]
pub(super) struct SourceTransfersV1 {
    /// Manifests that a transfer is writing. Two orders can name one manifest, and a store
    /// admits one writer of it at a time.
    manifests: BTreeSet<[u8; 32]>,
    tasks: JoinSet<EndedTransferV1>,
    /// Ended transfers that no scan has reported yet.
    ended: VecDeque<EndedTransferV1>,
}

impl SourceTransfersV1 {
    /// Number of transfers that still run.
    pub(super) fn running(&self) -> usize {
        self.manifests.len()
    }

    /// Whether a transfer still owns the bytes of this manifest, for whichever order.
    pub(super) fn writes(&self, manifest_digest: &[u8; 32]) -> bool {
        self.manifests.contains(manifest_digest)
    }

    /// Free the places of the transfers that have ended.
    pub(super) fn reap(&mut self) {
        while let Some(end) = self.tasks.try_join_next() {
            self.record(end);
        }
    }

    pub(super) fn start<Fetch, Storage, Clock>(
        &mut self,
        transfer: SourceTransferV1<Fetch, Storage, Clock>,
        job: SourceJobV1,
    ) where
        Fetch: ProviderIngestAuthenticatedSourceFetchV1,
        Storage: ProviderIngestLocalStorageV1<Fetch::Fetched>,
        Clock: ProviderIngestClockV1,
    {
        let manifest_digest = job.assignment.authorization.manifest_digest();
        let order_id = job.assignment.authorization.order_id();
        self.manifests.insert(manifest_digest);
        self.tasks.spawn(async move {
            EndedTransferV1 {
                manifest_digest,
                order_id,
                stored: transfer.run(job).await,
            }
        });
    }

    /// Wait until one transfer ends and return whether it stored its payload. `None` when no
    /// transfer runs. A cancelled wait loses nothing.
    pub(super) async fn next_end(&mut self) -> Option<bool> {
        let end = self.tasks.join_next().await?;
        Some(self.record(end))
    }

    fn record(&mut self, end: Result<EndedTransferV1, tokio::task::JoinError>) -> bool {
        match end {
            Ok(end) => {
                self.manifests.remove(&end.manifest_digest);
                let stored = matches!(end.stored, Ok(true));
                self.ended.push_back(end);
                stored
            }
            // A defect in a transfer is a defect in the worker, so it ends the worker too. Only
            // a stopping executor cancels a transfer.
            Err(error) => match error.try_into_panic() {
                Ok(panic) => std::panic::resume_unwind(panic),
                Err(_) => false,
            },
        }
    }

    /// Report every transfer that ended since the last call.
    ///
    /// # Errors
    ///
    /// Returns the last failure that concerns the whole outbox, after counting the others.
    pub(super) fn report(
        &mut self,
        outcome: &mut ProviderIngestTickOutcomeV1,
    ) -> Result<(), ProviderIngestRuntimeErrorV1> {
        self.reap();
        let mut result = Ok(());
        for end in self.ended.drain(..) {
            match end.stored {
                Ok(stored) => {
                    outcome.manifests_stored =
                        outcome.manifests_stored.saturating_add(usize::from(stored));
                }
                Err(ProviderIngestRuntimeErrorV1::Outbox(
                    ProviderIngestOutboxError::SourceClaimExpired
                    | ProviderIngestOutboxError::InvalidSourceClaim
                    | ProviderIngestOutboxError::UnknownJob,
                )) => {
                    // Its result is discarded. Either the next bounded claim charges this
                    // expiry and verifies any bytes already published, or the assignment was
                    // withdrawn during the transfer, and perhaps admitted again since.
                    iroha_logger::warn!(
                        order_id = %hex::encode(end.order_id),
                        "SoraFS ingest transfer lost its source claim"
                    );
                }
                Err(ProviderIngestRuntimeErrorV1::Outbox(error)) if error.is_full() => {
                    outcome.rows_deferred = outcome.rows_deferred.saturating_add(1);
                }
                Err(error) if error.concerns_one_row() => {
                    outcome.record_row_failure(&end.order_id, &error);
                }
                Err(error) => result = Err(error),
            }
        }
        result
    }
}

impl<Fetch, Storage, Clock> SourceTransferV1<Fetch, Storage, Clock>
where
    Fetch: ProviderIngestAuthenticatedSourceFetchV1,
    Storage: ProviderIngestLocalStorageV1<Fetch::Fetched>,
    Clock: ProviderIngestClockV1,
{
    /// Verify or fetch one payload and return whether it is stored now. Every other result has
    /// scheduled the job's next step in the outbox.
    async fn run(self, job: SourceJobV1) -> Result<bool, ProviderIngestRuntimeErrorV1> {
        // This is intentionally the pre-completion path. Finalized completed
        // rows are independently scanned and reverified by the completed-Musubi
        // capture driver before an approval-only attestation enters its journal;
        // neither this claim nor its receipt authorizes one.
        let SourceJobV1 {
            claim,
            assignment:
                ValidatedAssignmentV1 {
                    authorization,
                    source_provider_ids,
                    is_recovery,
                    musubi_archive,
                },
            cursor,
            anchor: _anchor,
        } = job;
        let verify = self
            .storage
            .verify_existing(authorization.clone(), musubi_archive.clone());
        // A local hit can commit a staged upload. Hold the claim until the
        // physical operation settles, even if its soft deadline passes.
        let (claim, existing) = self
            .await_mutating_storage_with_lease(claim, cursor, verify)
            .await?;
        match existing {
            Ok(Some(stored)) => {
                self.record_stored(
                    &claim,
                    &authorization,
                    musubi_archive.as_ref(),
                    cursor,
                    &stored,
                )?;
                return Ok(true);
            }
            // An incomplete staged upload is a clean miss even after a slow scan.
            // Give the assigned peers their independent fetch budget.
            Ok(None) => {}
            Err(error) => {
                self.handle_storage_failure(&claim, cursor, error)?;
                return Ok(false);
            }
        }
        let (claim, source_provider_ids) = if is_recovery && source_provider_ids.is_empty() {
            let resolve = self.fetch.recovery_sources(authorization.clone());
            let (claim, result) = self.await_with_lease(claim, cursor, resolve).await?;
            let sources = match result {
                LeaseOperationOutcomeV1::Completed(ids) => ids,
                LeaseOperationOutcomeV1::TimedOut => Vec::new(),
            };
            (claim, sources)
        } else {
            (claim, source_provider_ids)
        };
        if source_provider_ids.is_empty() {
            // No admitted source exists yet: wait for staging or an assigned provider's
            // completion without consuming the bounded retry budget.
            iroha_logger::debug!(
                order_id = %hex::encode(authorization.order_id()),
                "SoraFS ingest waits for a first source"
            );
            self.outbox
                .defer_source_unavailable(&claim, self.clock.now_ms(), cursor)?;
            return Ok(false);
        }
        let mut request = match ProviderIngestSourceRequestV1::new(
            authorization.clone(),
            source_provider_ids,
            musubi_archive
                .as_ref()
                .map(ProviderIngestMusubiArchiveFetchBindingV1::from_finalized_claim),
        ) {
            Ok(request) => request,
            Err(_) => {
                self.charge_source(&claim, cursor, ProviderIngestFailureClassV1::SourceRejected)?;
                return Err(ProviderIngestRuntimeErrorV1::SourceProtocolViolation);
            }
        };
        // An assignment may list more providers than one fetch may name. Each
        // claim takes the next page and rotates the first peer.
        request.schedule_sources(self.policy.max_source_providers, claim.generation());
        let fetch = self.fetch.fetch(request);
        let (claim, fetched) = self.await_with_lease(claim, cursor, fetch).await?;
        let fetched = match fetched {
            LeaseOperationOutcomeV1::Completed(Ok(fetched)) => fetched,
            LeaseOperationOutcomeV1::Completed(Err(
                ProviderIngestSourceFetchErrorV1::Unavailable,
            ))
            | LeaseOperationOutcomeV1::TimedOut => {
                // Every admitted source answered that it does not hold the payload yet, was
                // unreachable or stayed silent. Keep polling until the finalized order deadline
                // instead of dead-lettering while the publisher is still staging a large payload.
                iroha_logger::info!(
                    order_id = %hex::encode(authorization.order_id()),
                    "SoraFS ingest got no answer from any source and asks again later"
                );
                self.outbox
                    .defer_source_unavailable(&claim, self.clock.now_ms(), cursor)?;
                return Ok(false);
            }
            LeaseOperationOutcomeV1::Completed(Err(
                ProviderIngestSourceFetchErrorV1::ContentRejected,
            )) => {
                self.charge_source(&claim, cursor, ProviderIngestFailureClassV1::SourceRejected)?;
                return Ok(false);
            }
            LeaseOperationOutcomeV1::Completed(Err(ProviderIngestSourceFetchErrorV1::Rejected)) => {
                self.charge_source(&claim, cursor, ProviderIngestFailureClassV1::SourceRejected)?;
                return Err(ProviderIngestRuntimeErrorV1::SourceProtocolViolation);
            }
        };
        let store = self
            .storage
            .store(authorization.clone(), musubi_archive.clone(), fetched);
        let (claim, stored) = self
            .await_mutating_storage_with_lease(claim, cursor, store)
            .await?;
        match stored {
            Ok(stored) => {
                self.record_stored(
                    &claim,
                    &authorization,
                    musubi_archive.as_ref(),
                    cursor,
                    &stored,
                )?;
                Ok(true)
            }
            Err(error) => {
                self.handle_storage_failure(&claim, cursor, error)?;
                Ok(false)
            }
        }
    }

    fn charge_source(
        &self,
        claim: &ProviderIngestSourceClaimV1,
        cursor: ProviderIngestFinalizedCursorV1,
        failure_class: ProviderIngestFailureClassV1,
    ) -> Result<(), ProviderIngestRuntimeErrorV1> {
        self.outbox
            .schedule_source_retry(claim, self.clock.now_ms(), cursor, failure_class)?;
        Ok(())
    }

    fn reject_stored(
        &self,
        claim: &ProviderIngestSourceClaimV1,
        cursor: ProviderIngestFinalizedCursorV1,
    ) -> Result<(), ProviderIngestRuntimeErrorV1> {
        self.outbox.dead_letter_source(
            claim,
            self.clock.now_ms(),
            cursor,
            ProviderIngestDeadLetterReasonV1::StorageRejected,
            ProviderIngestFailureClassV1::StorageRejected,
        )?;
        Ok(())
    }

    /// Record the exact payload that storage reported, or end a job whose storage answered for
    /// another one.
    fn record_stored(
        &self,
        claim: &ProviderIngestSourceClaimV1,
        authorization: &FinalizedProviderIngestAuthorizationV1,
        musubi_archive: Option<&ProviderIngestFinalizedMusubiArchiveClaimV1>,
        cursor: ProviderIngestFinalizedCursorV1,
        stored: &ProviderIngestLocalStoredV1,
    ) -> Result<(), ProviderIngestRuntimeErrorV1> {
        if !local_stored_matches(stored, authorization, musubi_archive) {
            self.reject_stored(claim, cursor)?;
            return Err(ProviderIngestRuntimeErrorV1::StorageProtocolViolation);
        }
        match self.outbox.mark_local_stored_verified(
            claim,
            self.clock.now_ms(),
            stored.manifest_id().to_owned(),
            stored.musubi_bundle().cloned(),
        ) {
            Ok(()) => Ok(()),
            Err(ProviderIngestOutboxError::InvalidManifestId) => {
                self.reject_stored(claim, cursor)?;
                Err(ProviderIngestRuntimeErrorV1::StorageProtocolViolation)
            }
            Err(error) => Err(error.into()),
        }
    }

    fn handle_storage_failure(
        &self,
        claim: &ProviderIngestSourceClaimV1,
        cursor: ProviderIngestFinalizedCursorV1,
        error: ProviderIngestLocalStorageErrorV1,
    ) -> Result<(), ProviderIngestRuntimeErrorV1> {
        match error {
            ProviderIngestLocalStorageErrorV1::SourceInterrupted => {
                // Nothing counts these attempts, so the log is where an endless one shows.
                iroha_logger::warn!(
                    order_id = %hex::encode(claim.authorization().order_id()),
                    "SoraFS ingest attempt was interrupted and starts again later"
                );
                self.outbox
                    .defer_source_unavailable(claim, self.clock.now_ms(), cursor)?;
            }
            ProviderIngestLocalStorageErrorV1::Full => {
                self.outbox
                    .defer_source_storage_full(claim, self.clock.now_ms(), cursor)?;
            }
            ProviderIngestLocalStorageErrorV1::Retryable => {
                self.charge_source(claim, cursor, ProviderIngestFailureClassV1::StorageRejected)?;
            }
            ProviderIngestLocalStorageErrorV1::Permanent
            | ProviderIngestLocalStorageErrorV1::Quarantined => {
                self.reject_stored(claim, cursor)?;
            }
        }
        Ok(())
    }

    async fn await_with_lease<T, Fut>(
        &self,
        mut claim: ProviderIngestSourceClaimV1,
        cursor: ProviderIngestFinalizedCursorV1,
        future: Fut,
    ) -> Result<
        (ProviderIngestSourceClaimV1, LeaseOperationOutcomeV1<T>),
        ProviderIngestRuntimeErrorV1,
    >
    where
        Fut: Future<Output = T> + Send,
    {
        tokio::pin!(future);
        let timeout = tokio::time::sleep(Duration::from_millis(
            self.policy.source_operation_timeout_ms,
        ));
        tokio::pin!(timeout);
        let mut renewal = self.renewal_timer();
        loop {
            tokio::select! {
                biased;
                _ = renewal.tick() => self.renew(&mut claim, cursor)?,
                output = &mut future => {
                    return Ok((claim, LeaseOperationOutcomeV1::Completed(output)));
                }
                _ = &mut timeout => {
                    return Ok((claim, LeaseOperationOutcomeV1::TimedOut));
                }
            }
        }
    }

    /// Await an in-flight atomic storage mutation without ever detaching it.
    ///
    /// The configured operation timeout is a soft diagnostic boundary for mutating storage. Once
    /// storage may be writing, the runtime keeps the durable claim renewed and waits for the exact
    /// operation to finish before it can persist success or schedule a retry. This prevents a
    /// timed-out blocking writer from racing a replacement attempt. The same holds after the
    /// claim is lost, for example because the assignment was withdrawn. The writer's own
    /// authority check then ends it, and its result is discarded.
    async fn await_mutating_storage_with_lease<T, Fut>(
        &self,
        mut claim: ProviderIngestSourceClaimV1,
        cursor: ProviderIngestFinalizedCursorV1,
        future: Fut,
    ) -> Result<(ProviderIngestSourceClaimV1, T), ProviderIngestRuntimeErrorV1>
    where
        Fut: Future<Output = T> + Send,
    {
        tokio::pin!(future);
        let soft_timeout = tokio::time::sleep(Duration::from_millis(
            self.policy.source_operation_timeout_ms,
        ));
        tokio::pin!(soft_timeout);
        let mut renewal = self.renewal_timer();
        let mut exceeded_soft_timeout = false;
        let mut lost = None;
        loop {
            tokio::select! {
                biased;
                _ = renewal.tick(), if lost.is_none() => {
                    lost = self.renew(&mut claim, cursor).err();
                }
                output = &mut future => {
                    return match lost {
                        None => Ok((claim, output)),
                        Some(error) => Err(error.into()),
                    };
                }
                _ = &mut soft_timeout, if !exceeded_soft_timeout => {
                    exceeded_soft_timeout = true;
                    iroha_logger::warn!(
                        timeout_ms = self.policy.source_operation_timeout_ms,
                        "SoraFS ingest storage exceeded its soft deadline, awaiting the active writer"
                    );
                }
            }
        }
    }

    /// Renew the claim, or return why it is lost.
    ///
    /// The lease outlives several renewals. An outbox that cannot be written for a moment
    /// therefore costs nothing: the next renewal can still succeed until the lease expires.
    fn renew(
        &self,
        claim: &mut ProviderIngestSourceClaimV1,
        cursor: ProviderIngestFinalizedCursorV1,
    ) -> Result<(), ProviderIngestOutboxError> {
        let now_ms = self.clock.now_ms();
        match self.outbox.renew_source_claim(claim, now_ms, cursor) {
            Ok(renewed) => {
                *claim = renewed;
                Ok(())
            }
            Err(error) if error.concerns_whole_outbox() || error.is_full() => {
                if now_ms >= claim.lease_expires_at_ms() {
                    return Err(ProviderIngestOutboxError::SourceClaimExpired);
                }
                iroha_logger::warn!(
                    order_id = %hex::encode(claim.authorization().order_id()),
                    %error,
                    "SoraFS ingest could not renew its source claim and tries again"
                );
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    fn renewal_timer(&self) -> tokio::time::Interval {
        let period = Duration::from_millis(self.policy.source_lease_renew_interval_ms);
        let mut renewal = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
        renewal.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        renewal
    }
}
