//! One private, current native capture for selecting and preparing a single Check phase.
//!
//! Captures supply public preparation data only. The pending Check still reconstructs its
//! signed execution and current authority from the original source after publication.

use super::*;

/// Move-only phase inputs tied to the source that acquired them; no caller supplies a snapshot.
pub(super) struct CapturedPhaseV1<'source> {
    source: &'source NativeStreamTokenSourceV1,
    current: StreamTokenAuthoritySnapshotV1,
}

impl<'source> CapturedPhaseV1<'source> {
    pub(super) fn capture(
        source: &'source NativeStreamTokenSourceV1,
        operation_id: [u8; 32],
    ) -> Result<Self, SignerOperationErrorV1> {
        Ok(Self {
            source,
            current: source.capture(operation_id)?,
        })
    }

    /// Consume the row once. The observer still has to match its authenticated subject.
    pub(super) fn take_row(&mut self) -> Option<StreamTokenNativeOperationV1> {
        self.current.operation.take().map(|record| record.operation)
    }

    /// Take this capture's exact operation once, preserving the original local claim checks.
    pub(super) fn take_operation(
        &mut self,
        request: &SignerOperationReservationRequestV1<'_>,
        reservation: Option<SignerOperationReservationV1>,
    ) -> Result<StreamTokenNativeOperationV1, SignerOperationErrorV1> {
        let row = self
            .take_row()
            .ok_or(SignerOperationErrorV1::StateUnavailable)?;
        if row.operation.reviewed.intent != *request.intent()
            || row.operation.reviewed.intent.digest().ok() != Some(request.intent_digest())
            || row.operation.reviewed.request.original_custody
                != SignerOperationCustodyV1::from_verified(request.custody())
            || reservation.is_some_and(|expected| row.operation.reservation != expected)
        {
            return Err(SignerOperationErrorV1::CustodyChanged);
        }
        Ok(row)
    }

    pub(super) fn into_mutation(
        self,
        action: Action,
    ) -> Result<MutateSorafsStreamTokenAuthority, SignerOperationErrorV1> {
        if self.current.operator != self.source.transactions.operator() {
            return Err(SignerOperationErrorV1::CustodyChanged);
        }
        let sorafs_manifest::signer::protocol::SignerPurposeBindingV1::StreamToken { provider_id } =
            self.source.binding.purpose
        else {
            return Err(SignerOperationErrorV1::InvalidOperation);
        };
        Ok(MutateSorafsStreamTokenAuthority {
            request: StreamTokenAuthorityRequestV1 {
                network_id: self.source.binding.network_id,
                provider_id: ProviderId::new(provider_id),
                expected_control_revision: self.current.control_revision,
                expected_control_digest: self.current.anchor.state_digest,
                action,
            },
        })
    }

    /// Select and prepare a single completed observer Check at one certified floor.
    /// A journal comparison detects changes only. It cannot authorize a signature or
    /// replace the independent, post-execution proof of the entire lineage.
    pub(super) fn into_observer_check(
        self,
        reviewed: &StreamTokenReviewedV1,
        phase: Phase,
    ) -> Result<PreparedStreamTokenCheckV1, SignerOperationErrorV1> {
        let floor = self.current.floor;
        // Keep both full physical captures for a scoped caller. On contention, or if
        // publication advanced during subject validation, prepare from a fresh capture.
        let unchanged = !norito::core::decode_limits_active()
            && self
                .source
                .state
                .try_published_block_hashes()
                .is_ok_and(|hashes| {
                    u64::try_from(hashes.len()).ok() == Some(floor.height)
                        && hashes
                            .last()
                            .is_some_and(|hash| *hash.as_ref() == floor.block_hash)
                });
        if unchanged {
            self.into_check(reviewed, phase)
        } else {
            self.source.prepare_check(reviewed, phase)
        }
    }

    /// Consume the same capture into one fresh round; nothing survives for a later phase.
    pub(super) fn into_check(
        self,
        reviewed: &StreamTokenReviewedV1,
        phase: Phase,
    ) -> Result<PreparedStreamTokenCheckV1, SignerOperationErrorV1> {
        if self.current.operator != self.source.transactions.operator() {
            return Err(SignerOperationErrorV1::CustodyChanged);
        }
        begin_stream_token_check_v1(
            Arc::clone(&self.source.state),
            StreamTokenCheckExpectedV1 {
                binding: self.source.binding.clone(),
                observer: self.source.transactions.observer(),
                expected_operator: self.current.operator,
                control_revision: self.current.control_revision,
                control_digest: self.current.anchor.state_digest,
                reviewed: *reviewed,
                phase,
                floor: self.current.floor,
            },
            self.source.timeout,
        )
        .map_err(|_| SignerOperationErrorV1::StateUnavailable)
    }
}

impl NativeStreamTokenSourceV1 {
    /// Select the exact reserved row and its control CAS together before signing. Consensus
    /// rechecks the reservation, control and expiry when the signed Complete executes.
    pub(super) fn prepare_complete(
        &self,
        request: &SignerOperationCommitRequestV1<'_>,
    ) -> Result<MutateSorafsStreamTokenAuthority, SignerOperationErrorV1> {
        let id = request.check().request().intent().operation_id;
        let mut captured = CapturedPhaseV1::capture(self, id)?;
        let row = captured.take_operation(
            request.check().request(),
            Some(request.check().reservation()),
        )?;
        if row.operation.reviewed.request.operation_id != id
            || row.operation.outcome != StreamTokenOutcomeV1::Reserved
            || row.operation.reviewed.request.original_custody != request.original_custody()
        {
            return Err(SignerOperationErrorV1::CustodyChanged);
        }
        // Preserve both original physical reads and their charges for a scoped caller.
        if norito::core::decode_limits_active() {
            captured = CapturedPhaseV1::capture(self, id)?;
        }
        captured.into_mutation(Action::Complete(StreamTokenCompleteRequestV1 {
            reviewed: row.operation.reviewed,
            reservation: request.check().reservation(),
            commitment: request.commitment(),
            signatures_digest: request.signatures_digest(),
        }))
    }

    pub(super) fn prepare_check(
        &self,
        reviewed: &StreamTokenReviewedV1,
        phase: Phase,
    ) -> Result<PreparedStreamTokenCheckV1, SignerOperationErrorV1> {
        CapturedPhaseV1::capture(self, reviewed.request.operation_id)?.into_check(reviewed, phase)
    }

    pub(super) fn prepare_reserved_check(
        &self,
        check: &SignerOperationReservationCheckV1<'_>,
        phase: SignerReservedObservationPhaseV1,
    ) -> Result<PreparedStreamTokenCheckV1, SignerOperationErrorV1> {
        let mut captured = CapturedPhaseV1::capture(self, check.request().intent().operation_id)?;
        let row = captured.take_operation(check.request(), Some(check.reservation()))?;
        let reviewed = row.operation.reviewed;
        let phase = match phase {
            SignerReservedObservationPhaseV1::BeforeProvider => Phase::BeforeProvider(row),
            SignerReservedObservationPhaseV1::AfterProvider => Phase::AfterProvider(row),
            SignerReservedObservationPhaseV1::BeforeCommit => Phase::BeforeCommit(row),
        };
        captured.into_check(&reviewed, phase)
    }
    pub(super) fn prepare_committed_check(
        &self,
        request: &SignerOperationCommitRequestV1<'_>,
        phase: SignerCommittedObservationPhaseV1,
    ) -> Result<PreparedStreamTokenCheckV1, SignerOperationErrorV1> {
        self.prepare_committed_transaction_check(request, phase, None)
    }

    /// After Complete, qualify the signed transaction and its exact committed row at one
    /// newly certified cut. The subsequent challenged Check still needs its own finality.
    pub(super) fn prepare_committed_transaction_check(
        &self,
        request: &SignerOperationCommitRequestV1<'_>,
        phase: SignerCommittedObservationPhaseV1,
        submitted: Option<[u8; 32]>,
    ) -> Result<PreparedStreamTokenCheckV1, SignerOperationErrorV1> {
        let mut captured =
            CapturedPhaseV1::capture(self, request.check().request().intent().operation_id)?;
        let mut row = captured.take_operation(
            request.check().request(),
            Some(request.check().reservation()),
        )?;
        if let Some(submitted) = submitted {
            if row
                .terminal_execution
                .as_ref()
                .map(|execution| execution.transaction_hash)
                != Some(submitted)
            {
                return Err(SignerOperationErrorV1::ReservationConflict);
            }
            if norito::core::decode_limits_active() {
                captured = CapturedPhaseV1::capture(
                    self,
                    request.check().request().intent().operation_id,
                )?;
                row = captured.take_operation(
                    request.check().request(),
                    Some(request.check().reservation()),
                )?;
            }
        }
        let StreamTokenOutcomeV1::Completed(completed) = row.operation.outcome else {
            return Err(SignerOperationErrorV1::StateUnavailable);
        };
        if completed.commitment != request.commitment()
            || completed.signatures_digest != request.signatures_digest()
            || completed.reviewed.request.original_custody != request.original_custody()
        {
            return Err(SignerOperationErrorV1::CustodyChanged);
        }
        let reviewed = row.operation.reviewed;
        let phase = match phase {
            SignerCommittedObservationPhaseV1::AfterCommit => Phase::AfterCommit(row),
            SignerCommittedObservationPhaseV1::BeforeRelease => Phase::BeforeRelease(row),
        };
        captured.into_check(&reviewed, phase)
    }
}

/// Observes only successful real captures in unit tests; never supplies capture or finality.
#[cfg(test)]
pub(super) mod capture_counts {
    use std::cell::RefCell;

    thread_local! {
        static CAPTURES: RefCell<Option<Vec<u64>>> = const { RefCell::new(None) };
    }

    pub(in super::super) fn record(height: u64) {
        CAPTURES.with_borrow_mut(|captures| {
            if let Some(captures) = captures {
                captures.push(height);
            }
        });
    }

    pub(in super::super) fn measure<T>(run: impl FnOnce() -> T) -> (T, Vec<u64>) {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                CAPTURES.with_borrow_mut(|captures| *captures = None);
            }
        }
        CAPTURES.with_borrow_mut(|captures| {
            assert!(captures.is_none(), "nested native capture measurement");
            *captures = Some(Vec::new());
        });
        let reset = Reset;
        let result = run();
        let captures = CAPTURES.with_borrow_mut(|captures| captures.take().unwrap());
        drop(reset);
        (result, captures)
    }
}
