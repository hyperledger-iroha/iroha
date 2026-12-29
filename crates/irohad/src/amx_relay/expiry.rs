//! Bounded local Decision recovery before a funded Global expiry carrier is dispatched.

use super::*;
use iroha_core::{
    query::native_receipts::{
        NativeAmxExpiryDecisionCursorV1, NativeAmxExpiryDecisionPollV1, expiry_amx_decision,
    },
    state::StateReadOnly,
};

/// Only scheduling state: restart reconstructs source authority from certified history.
#[derive(Default)]
pub(super) struct ExpiryRecovery {
    active: Option<[u8; 32]>,
    cursor: NativeAmxExpiryDecisionCursorV1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ExpiryProgress {
    Ordinary,
    Waiting,
    Ready,
    Decided,
}

impl ExpiryRecovery {
    // A second observer can retire the exact reservation between bounded
    // turns. A successful absence read ends just that local Decision walk
    // before the fresh frontier can filter its source. Neither refusal nor
    // absence for a different original can release the active cursor.
    pub(super) fn reservation(&mut self, plan: [u8; 32], present: Result<bool>) -> Result<bool> {
        let held = present?;
        if !held
            && self.active == Some(plan)
            && !cfg!(all(test, sumeragi_daemon_mutation = "DAMX104"))
        {
            *self = Self::default();
        }
        Ok(held)
    }

    // Keep one finite cursor per configured Global route. Revisiting other historical
    // Begins cannot repeatedly reset an unfinished scan; ordinary relays remain independent.
    fn select(&mut self, identity: [u8; 32]) -> bool {
        if self.active.is_some_and(|active| active != identity) {
            return false;
        }
        self.active = Some(identity);
        true
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn observe<V: StateReadOnly>(
        &mut self,
        view: &V,
        intent: &NativeAmxRelayIntentV1,
        now_ms: u64,
        max_polls: usize,
        runtime: &tokio::runtime::Handle,
        shutdown: &ShutdownSignal,
        cadence: Duration,
    ) -> Result<ExpiryProgress> {
        let Some(ready_at) = intent.descriptor().ready_at_ms() else {
            return Ok(ExpiryProgress::Ordinary);
        };
        if !ready(now_ms, ready_at) {
            return Ok(ExpiryProgress::Waiting);
        }
        let identity = plan(
            intent.descriptor(),
            ledger::instruction_digest(intent.instruction())?,
        )?
        .request_context_digest;
        if !self.select(identity) {
            return Ok(ExpiryProgress::Waiting);
        }
        let mut read = expiry_amx_decision(view, intent, &mut self.cursor)?;
        let mut polls = 0usize;
        loop {
            if shutdown.is_sent() {
                // Shutdown explicitly retires the borrower and all its owned custody.
                return Ok(ExpiryProgress::Waiting);
            }
            match read.poll() {
                Ok(NativeAmxExpiryDecisionPollV1::Complete(decision)) => {
                    self.active = None;
                    return Ok(if decision.is_some() {
                        // A verified business decision suppresses redundant submission.
                        // It never changes an unknown/rejected local carrier to Applied.
                        ExpiryProgress::Decided
                    } else {
                        // Absence is only within the captured prefix. A competing decision
                        // may arrive next; native Expire execution resolves that race.
                        ExpiryProgress::Ready
                    });
                }
                Ok(NativeAmxExpiryDecisionPollV1::Pending) => {
                    polls = polls.saturating_add(1);
                    if polls >= max_polls.max(1) && read.can_retire() {
                        return Ok(ExpiryProgress::Waiting);
                    }
                }
                Err(error) if read.can_retire() => return Err(error.into()),
                Err(error) => {
                    // Before issuance the exact job borrows this State view. Keep both
                    // through refusal instead of restarting certification with new credit.
                    iroha_logger::warn!(%error, "AMX expiry original source retained for retry");
                    if wait(runtime, shutdown, cadence) {
                        return Ok(ExpiryProgress::Waiting);
                    }
                }
            }
        }
    }
}

// The caller has independently verified the business Decision. This helper can only
// reconcile an already existing exact carrier; it cannot create, sign, or dispatch one.
pub(super) async fn recover_carrier(
    engine: &WorkflowEngine,
    ledger: &dyn WorkflowLedger,
    plan: WorkflowPlanV1,
    cadence: Duration,
) -> Result<()> {
    let handle = engine.workflow(plan)?;
    if handle.progress()?.is_none() {
        return Ok(());
    }
    let progress = handle
        .recover(
            None,
            &WorkflowRunOptions {
                observation_timeout: cadence,
                poll_interval: cadence,
                retransmit_identical_bytes: false,
                retry_rejected_step: false,
            },
        )
        .await?;
    if cfg!(all(test, sumeragi_daemon_mutation = "HC340")) {
        // Mutation: decoded terminal journal progress replaces a fresh exact-carrier read.
        return Ok(());
    }
    // Restart may find an unsigned replacement after a rejected carrier.
    // The latest signed attempt still needs fresh evidence in that case.
    if let Some(identity) = progress.steps.first().and_then(|step| {
        step.identities
            .iter()
            .rev()
            .find_map(|attempt| attempt.identity.as_ref())
    }) {
        match ledger.committed_outcome(identity).await {
            // The production ledger returns Expired only after a certified
            // negative prefix. The separate business Decision is still required.
            CommittedOutcome::Applied { .. }
            | CommittedOutcome::Rejected { .. }
            | CommittedOutcome::Expired => {}
            _ => {
                return Err(eyre!(
                    "AMX business decision is verified; exact expiry carrier remains unresolved"
                ));
            }
        }
    }
    Ok(())
}

fn ready(now_ms: u64, ready_at_ms: u64) -> bool {
    now_ms >= ready_at_ms
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_signed_wake_is_inclusive_and_never_changes_with_local_observation() {
        for (now, expected) in [(9_999, false), (10_000, true), (10_001, true), (0, false)] {
            assert_eq!(ready(now, 10_000), expected);
        }
        assert!(ready(u64::MAX, u64::MAX));
        assert!(!ready(u64::MAX - 1, u64::MAX));
    }

    #[test]
    fn historical_rescans_cannot_replace_the_unfinished_expiry_cursor() {
        let mut recovery = ExpiryRecovery::default();
        assert!(recovery.select([2; 32]));
        assert!(!recovery.select([1; 32]));
        assert!(!recovery.select([3; 32]));
        assert!(recovery.select([2; 32]));
        recovery.active = None;
        assert!(recovery.select([3; 32]));
        assert!(ExpiryRecovery::default().select([1; 32]));
    }

    #[test]
    fn retired_expiry_cannot_pin_the_only_slot_after_restart() {
        let mut admissions = FreshAdmissions::default();
        let mut recovery = ExpiryRecovery::default();
        let first = AdmissionPosition {
            height: 2,
            ordinal: 0,
            plan: [1; 32],
        };
        let next = AdmissionPosition {
            ordinal: 1,
            plan: [2; 32],
            ..first
        };
        let restored = [3; 32];

        // H2 encounters capacity. As the original source catches up, its H3
        // expiry owns the only slot and yields an unfinished Decision walk.
        assert_eq!(admissions.sweep_tip(2), 2);
        assert!(admissions.consider(first, true));
        assert!(!admissions.finish_sweep());
        assert_eq!(admissions.sweep_tip(3), 3);
        assert!(admissions.consider(first, true));
        assert!(recovery.reservation(restored, Ok(true)).unwrap());
        assert!(recovery.select(restored));
        assert!(!admissions.finish_sweep());

        // A failed read cannot retire the cursor, nor can a held reservation.
        assert!(
            recovery
                .reservation(restored, Err(CustodyError::Busy.into()))
                .is_err()
        );
        assert_eq!(recovery.active, Some(restored));
        assert!(recovery.reservation(restored, Ok(true)).unwrap());
        assert_eq!(recovery.active, Some(restored));

        // A second observer retires H3 between turns. The first H2 expiry
        // now takes that slot. The next H2 expiry holds the fresh frontier.
        assert_eq!(admissions.sweep_tip(3), 3);
        assert_eq!(admissions.frontier(3), 2);
        assert!(!recovery.reservation(first.plan, Ok(false)).unwrap());
        assert!(admissions.consider(first, true));
        assert!(admissions.admitted(first));
        assert!(!recovery.select(first.plan));
        assert!(admissions.consider(next, true));

        // H3 is now beyond the fresh frontier. Its observed absence must
        // unblock H2, without admitting H3 or skipping the waiting H2 request.
        assert!(!recovery.reservation(restored, Ok(false)).unwrap());
        assert!(!admissions.finish_sweep());
        assert_eq!(admissions.sweep_tip(3), 3);
        assert_eq!(admissions.frontier(3), 2);
        assert!(recovery.reservation(first.plan, Ok(true)).unwrap());
        assert!(
            recovery.select(first.plan),
            "retired expiry must release its local scan for the first pending request"
        );
        assert!(admissions.consider(next, true));
    }
}
