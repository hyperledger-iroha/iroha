//! Mutually exclusive, journaled continuations of the original prepared bundle.

use super::*;
use PrivateSettlementAbortReasonV1 as Reason;

pub(super) struct AbortWorkflow {
    pub(super) handle: WorkflowHandle,
    pub(super) reason: Reason,
}

// The child plan's identity commits to the reason. Creating its journal is the durable
// choice, before building/signing. Looking up handles never creates those journals.
pub(super) fn workflows(
    engine: &WorkflowEngine,
    original: &WorkflowPlanV1,
) -> Result<Vec<AbortWorkflow>, WorkflowError> {
    [
        (Reason::ParticipantRejected, "abort_participant_rejected"),
        (Reason::AuditUnavailable, "abort_audit_unavailable"),
        (Reason::SidecarUnavailable, "abort_sidecar_unavailable"),
        (Reason::Expired, "abort_expired"),
    ]
    .into_iter()
    .map(|(reason, label)| {
        let mut plan = original.clone();
        plan.steps = vec![StepDescriptorV1::transaction(
            label,
            plan.request_context_digest,
        )];
        Ok(AbortWorkflow {
            handle: engine.workflow(plan)?,
            reason,
        })
    })
    .collect()
}

impl PrivateSettlementOperation {
    // All callers hold the same request's interprocess action lease across selection and run.
    pub(super) fn active_abort(&self) -> Result<Option<&AbortWorkflow>, PrivateSettlementError> {
        let mut ordinary = None;
        let mut expired = None;
        for abort in &self.aborts {
            if abort.handle.journal_snapshot()?.is_none() {
                continue;
            }
            if abort.reason == Reason::Expired {
                expired = Some(abort);
            } else if ordinary.replace(abort).is_some() {
                return Err(PrivateSettlementError::CarrierConflict);
            }
        }
        Ok(expired.or(ordinary))
    }

    pub(super) async fn recover_business(
        &self,
        original: &WorkflowJournalV1,
        abort: Option<&AbortWorkflow>,
    ) -> Result<Option<VerifiedPrivateSettlementOutcome>, PrivateSettlementError> {
        let child = match abort {
            Some(abort) => abort.handle.journal_snapshot()?,
            None => None,
        };
        self.ledger.recover_business(original, child.as_ref()).await
    }

    pub(super) fn carrier_progress(
        &self,
        active: Option<&AbortWorkflow>,
        original: &WorkflowJournalV1,
    ) -> Result<WorkflowProgressV1, PrivateSettlementError> {
        match active {
            Some(abort) => abort
                .handle
                .progress()?
                .ok_or(PrivateSettlementError::Binding),
            None => Ok(original.progress()),
        }
    }

    pub(super) async fn select_abort<'a>(
        &'a self,
        original: &WorkflowJournalV1,
        active: Option<&'a AbortWorkflow>,
        requested: Option<Reason>,
    ) -> Result<Option<&'a AbortWorkflow>, PrivateSettlementError> {
        let Some(reason) = requested.or_else(|| active.map(|abort| abort.reason)) else {
            return Ok(None);
        };
        if !original.steps[AVAILABILITY].is_done() {
            return Err(PrivateSettlementError::Unresolved);
        }
        if reason == Reason::Expired {
            // A Register identity without an authenticated execution (for example one that
            // admission refused near expiry) may or may not have executed. Finality strictly
            // past expiry admits Expired either way, and no Finalize can follow it.
            let registered = match self.ledger.registration_applied(original).await {
                Ok(registered) => registered,
                Err(PrivateSettlementError::Unresolved) => false,
                Err(error) => return Err(error),
            };
            let expiry = self.driver.request.manifest().expiry_height;
            let target = if registered {
                expiry
            } else {
                expiry
                    .checked_add(1)
                    .ok_or(PrivateSettlementError::Unresolved)?
            };
            if !self.ledger.expiry_reached(Some(target)).await? {
                return Err(PrivateSettlementError::Unresolved);
            }
        } else {
            self.ledger.exclude_live_finalize(original).await?;
            self.ledger.verify_registration(original).await?;
            // The next block would reject a non-Expired reason. A cold reopen
            // checks the authenticated custody checkpoints as well as the live cursor.
            if self.ledger.expiry_reached(None).await? {
                return Err(PrivateSettlementError::CarrierConflict);
            }
        }
        self.driver.aborting(reason)?;
        self.aborts
            .iter()
            .find(|abort| abort.reason == reason)
            .map(Some)
            .ok_or(PrivateSettlementError::Binding)
    }
}

impl SettlementDriver {
    pub(super) fn aborting(&self, reason: Reason) -> Result<(), PrivateSettlementError> {
        let mut state = lock(&self.state)?;
        match state.as_mut() {
            Some(PublicContext::Prepared { phase, abort, .. }) => {
                *phase = ABORT;
                *abort = Some(reason);
            }
            Some(PublicContext::Available { abort, .. }) if reason == Reason::Expired => {
                *abort = Some(reason);
            }
            _ => return Err(PrivateSettlementError::Binding),
        }
        Ok(())
    }
}

pub(super) struct AbortDriver<'a> {
    pub(super) workflow: &'a AbortWorkflow,
    pub(super) settlement: &'a SettlementDriver,
}

impl WorkflowDriver for AbortDriver<'_> {
    fn identity(&self) -> DriverIdentityV1 {
        driver_identity()
    }

    fn build_transaction<'a>(
        &'a self,
        context: StepContext<'a>,
    ) -> WorkflowFuture<'a, Result<BuiltStepPayload, StepFailure>> {
        Box::pin(async move {
            if context.step_index != 0 || context.journal.id() != self.workflow.handle.id() {
                return Err(failure(&PrivateSettlementError::Binding));
            }
            let manifest = lock(&self.settlement.state)
                .map_err(|error| failure(&error))?
                .as_ref()
                .ok_or_else(|| failure(&PrivateSettlementError::Binding))?
                .manifest()
                .clone();
            let carrier = AbortAtomicPrivateSettlementV1::new(manifest, self.workflow.reason);
            self.settlement.build_payload(carrier.into())
        })
    }
}
