//! Paid native proposal clock admission retaining exact builder or recovered body custody.

use super::driver::traits::{PublicationDeferral, PublicationError};
use crate::queue::{PendingPayloadLease, Queue};
use iroha_allocation::{AllocationBudget, ChargedShared};
use iroha_primitives::time::TimeSource;
use iroha_sumeragi::{
    availability::PayloadBytes,
    crypto::SigningError,
    proposal_admission::{ProposalAdmission, ProposalAdmissionOwner, ProposalSigningRequest},
    types::{EpochId, Hash32},
};
use std::sync::{Arc, Weak};

/// One paid table shared between the global builder and its first-signing owner.
/// A pending signature must not keep a retired Queue alive.
#[derive(Clone)]
pub(super) struct ProposalInputs {
    queue: Weak<Queue>,
    lease: ChargedShared<PendingPayloadLease>,
}

impl ProposalInputs {
    /// Share the original rows before assembly, without copying or funding them twice.
    #[expect(
        clippy::result_large_err,
        reason = "Keep the original typed publication refusal."
    )]
    pub(super) fn retain(
        queue: &Arc<Queue>,
        lease: PendingPayloadLease,
        budget: &AllocationBudget,
    ) -> Result<Self, PublicationError> {
        if !lease.belongs_to(budget) {
            return Err(PublicationError::RecoveryRequired(
                "proposal inputs changed their original allocation pool".into(),
            ));
        }
        let mut reservation = budget
            .try_reserve(ChargedShared::<PendingPayloadLease>::allocation_layout())
            .map_err(|original| {
                PublicationError::Deferred(
                    crate::execution_attempt::ExecutionDeferred::from(original).into(),
                )
            })?;
        let lease =
            ChargedShared::from_reservation(lease, &mut reservation).map_err(|(_, original)| {
                PublicationError::Deferred(PublicationDeferral::SharedControl(original))
            })?;
        Ok(Self {
            queue: Arc::downgrade(queue),
            lease,
        })
    }
}

impl std::ops::Deref for ProposalInputs {
    type Target = PendingPayloadLease;

    fn deref(&self) -> &Self::Target {
        &self.lease
    }
}

/// Original source captured before asynchronous control, authoring or signing work.
#[derive(Clone, Copy, Debug)]
pub struct ProposalSource {
    pub(crate) instance: Hash32,
    pub(crate) epoch: EpochId,
    pub(crate) height: u64,
    pub(crate) view: u64,
    pub(crate) parent_hash: Hash32,
    pub(crate) parent_result: Hash32,
    /// Present when reacquiring the exact completed body after restart.
    pub(crate) block_hash: Option<Hash32>,
}

/// The original funded selection lives through asynchronous RS16 authoring.
/// Neither variant owns the Queue or grants execution authority.
pub(super) enum SigningInputs {
    Global(ProposalInputs),
    Lane(iroha_allocation::shared::ErasedShared<dyn super::lanes::executor::LaneLease>),
}

struct NativeProposalAdmission {
    source: ProposalSource,
    inputs: Option<SigningInputs>,
    payload: PayloadBytes,
    creation_time: std::time::Duration,
    clock: TimeSource,
}
impl core::fmt::Debug for NativeProposalAdmission {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("NativeProposalAdmission")
            .field("source", &self.source)
            .field("creation_time", &self.creation_time)
            .finish_non_exhaustive()
    }
}

impl NativeProposalAdmission {
    /// Only the original receipts can establish custody. A busy writer also
    /// refuses this nonblocking observation, without retiring the paid owner.
    fn inputs_current(&self) -> bool {
        match &self.inputs {
            Some(SigningInputs::Global(inputs)) => {
                cfg!(all(test, sumeragi_core_mutation = "HC876"))
                    || inputs
                        .queue
                        .upgrade()
                        .is_some_and(|queue| queue.admits_first_proposal(inputs))
            }
            Some(SigningInputs::Lane(lease)) => {
                cfg!(all(test, sumeragi_core_mutation = "HC877")) || lease.admits_first_proposal()
            }
            None => true,
        }
    }
}

impl ProposalAdmissionOwner for NativeProposalAdmission {
    fn defer_reservation(&self) -> bool {
        !cfg!(all(test, sumeragi_core_mutation = "HC1045"))
            && self.source.block_hash.is_none()
            && !self.inputs_current()
    }

    fn check(&self, request: &ProposalSigningRequest) -> Result<(), SigningError> {
        let source = self.source;
        // Fresh RS16 authoring moves the builder's nonempty, immutable allocation.
        // A second admission of the same transaction can produce identical bytes.
        // Recovery instead binds the authenticated block hash and exact payload,
        // since the original process's allocation cannot survive a restart.
        let fresh = source.block_hash.is_none() && !request.certified();
        let require_allocation = fresh && !cfg!(all(test, sumeragi_core_mutation = "HC869"));
        if request.instance() != source.instance
            || request.epoch() != source.epoch
            || request.height() != source.height
            || request.view() != source.view
            || request.parent_hash() != source.parent_hash
            || request.parent_result() != source.parent_result
            || source
                .block_hash
                .is_some_and(|hash| request.block_hash() != hash)
            || (require_allocation
                && !std::ptr::eq(request.payload().as_slice(), self.payload.as_slice()))
            || (!require_allocation && request.payload() != &self.payload)
        {
            return Err(SigningError::InvalidInput);
        }
        if fresh && !self.inputs_current() {
            return Err(SigningError::Refused);
        }
        if !request.certified() && !cfg!(all(test, sumeragi_core_mutation = "HC377")) {
            let now = self.clock.now();
            if self.creation_time > now {
                return Err(SigningError::ClockAhead {
                    block_time_ms: u64::try_from(self.creation_time.as_millis())
                        .map_err(|_| SigningError::InvalidInput)?,
                    observed_ms: u64::try_from(now.as_millis())
                        .map_err(|_| SigningError::InvalidInput)?,
                    max_clock_drift_ms: 0,
                });
            }
        }
        Ok(())
    }
}

/// Retain the original paid bytes and clock; this grants no block execution authority.
#[expect(
    clippy::result_large_err,
    reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
)]
pub(super) fn capture(
    source: ProposalSource,
    payload: &PayloadBytes,
    creation_time: std::time::Duration,
    clock: &TimeSource,
    budget: &AllocationBudget,
    inputs: Option<SigningInputs>,
) -> Result<ProposalAdmission, PublicationError> {
    if !payload.admitted_to(budget) {
        return Err(PublicationError::RecoveryRequired(
            "proposal admission changed its original payload pool".into(),
        ));
    }
    let mut reservation = budget
        .try_reserve(ChargedShared::<NativeProposalAdmission>::allocation_layout())
        .map_err(|original| {
            PublicationError::Deferred(
                crate::execution_attempt::ExecutionDeferred::from(original).into(),
            )
        })?;
    let owner = ChargedShared::from_reservation(
        NativeProposalAdmission {
            source,
            inputs,
            payload: payload.clone(),
            creation_time,
            clock: clock.clone(),
        },
        &mut reservation,
    )
    .map_err(|(_, original)| {
        PublicationError::Deferred(PublicationDeferral::SharedControl(original))
    })?;
    Ok(ProposalAdmission::from_owner(
        owner.project::<dyn ProposalAdmissionOwner>(|value| value),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sumeragi::{
        driver::exec::{ExecDone, ExecOp},
        test_chain::native_payment::queued_payment,
    };
    use iroha_sumeragi::testing::proposal_signing_request;

    #[test]
    fn sharing_the_original_signing_lease_preserves_refusal_and_last_reader_credit() {
        crate::sumeragi::threads::sumeragi_thread_builder("funded-signing-lease")
            .spawn(|| {
                // Pin before setup so retired fixture State generations cannot
                // refund the measured pool while we account for the signing lease.
                let _pin = crossbeam_epoch::pin();
                let payment = queued_payment();
                let queue = &payment.queue;
                let state = payment.chain.state();
                let view = state.view();
                let budget = payment.chain.execution_budget();
                let capture = || {
                    let cut = queue
                        .begin_pending_payload_selection(state, state.state_view_generation())
                        .unwrap();
                    let selected = queue
                        .bounded_pending_inputs(&view, crate::sumeragi::payload::MAX_QUEUE_SCAN)
                        .unwrap();
                    queue
                        .capture_pending_payload_lease(state, cut, &view, &selected, &budget)
                        .unwrap()
                        .unwrap()
                };
                let before = budget.reserved_bytes();
                let foreign = AllocationBudget::new(budget.limit_bytes());
                assert!(matches!(
                    ProposalInputs::retain(queue, capture(), &foreign),
                    Err(PublicationError::RecoveryRequired(_))
                ));
                assert_eq!(budget.reserved_bytes(), before);
                let lease = capture();
                let layout = ChargedShared::<PendingPayloadLease>::allocation_layout();
                let blocker = budget
                    .try_reserve_bytes(
                        budget.limit_bytes() - budget.reserved_bytes() - layout.size() + 1,
                    )
                    .unwrap();
                let expected = budget.try_reserve(layout).unwrap_err();
                let Err(PublicationError::Deferred(PublicationDeferral::Execution(actual))) =
                    ProposalInputs::retain(queue, lease, &budget)
                else {
                    panic!("one byte short must refuse signing custody before assembly");
                };
                assert_eq!(actual.allocation_refusal(), Some(&expected));
                drop(blocker);
                assert_eq!(budget.reserved_bytes(), before);
                let lease = capture();
                let rows = budget.reserved_bytes();
                let inputs = ProposalInputs::retain(queue, lease, &budget).unwrap();
                let reader = inputs.clone();
                assert!(ChargedShared::ptr_eq(&inputs.lease, &reader.lease));
                drop(inputs);
                assert_eq!(budget.reserved_bytes(), rows + layout.size());
                assert!(queue.admits_first_proposal(&reader));
                drop(reader);
                assert_eq!(budget.reserved_bytes(), before);
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn fresh_payment_receipt_cannot_sign_an_earlier_identical_payload() {
        crate::sumeragi::threads::sumeragi_thread_builder("funded-proposal-admission")
            .spawn(|| {
                let mut payment = queued_payment();
                let body = &payment.body;
                let hash = body.source().block_hash();
                let request = proposal_signing_request(body, hash, 0, Hash32::ZERO, false);
                assert_eq!(payment.admission.check(&request), Ok(()));

                // Preserve the signed envelope and clock across a real Queue readmission.
                let queue = &payment.queue;
                let chain = &mut payment.chain;
                let selected = queue
                    .all_transactions(&chain.state().view())
                    .next()
                    .unwrap();
                queue.clear_all();
                queue.push(selected, chain.state().view()).unwrap();
                assert_eq!(
                    payment.admission.check(&request),
                    Err(SigningError::Refused),
                    "a withdrawn receipt must not sign its own payload after same-hash readmission"
                );
                assert!(payment.admission.defer_reservation());
                let certified = proposal_signing_request(body, hash, 0, Hash32::ZERO, true);
                assert_eq!(payment.admission.check(&certified), Ok(()));
                let ExecDone::Built(Ok(Some(fresh))) = chain.replay_worker(ExecOp::Build {
                    req: 2,
                    height: 2,
                    view: 0,
                    max_bytes: 1 << 20,
                    exec_budget_ms: 100,
                }) else {
                    panic!("same payment must acquire a new Queue admission");
                };
                assert_eq!(fresh.payload, *body.payload());
                assert!(fresh.payload.admitted_to(&chain.execution_budget()));
                assert!(!std::ptr::eq(
                    fresh.payload.as_slice(),
                    body.payload().as_slice()
                ));
                assert_ne!(fresh.admission, payment.admission);
                assert!(!fresh.admission.defer_reservation());
                {
                    let _busy = queue.hold_payload_mutation_fence_for_test();
                    assert!(fresh.admission.defer_reservation());
                }
                assert!(!fresh.admission.defer_reservation());
                assert!(
                    matches!(
                        fresh.admission.check(&request),
                        Err(SigningError::InvalidInput)
                    ),
                    "fresh signing must reject the previous allocation after same-hash readmission"
                );

                // A recorded reservation is independently authenticated by its actual
                // available body. It has no live Queue or process-address dependency.
                let restored =
                    chain.author_payload(body.header().clone(), body.payload().as_slice().to_vec());
                assert_eq!(restored.source().block_hash(), hash);
                let ExecDone::ProposalAdmissionRecovered(Ok(recovered)) =
                    chain.replay_worker(ExecOp::RecoverProposalAdmission {
                        req: 3,
                        body: restored,
                    })
                else {
                    panic!("recover the exact signed RS16 body");
                };
                assert!(!recovered.defer_reservation());
                assert_eq!(recovered.check(&request), Ok(()));
                assert_eq!(queue.queued_len(), 1);
                assert_eq!(chain.height(), 1);
            })
            .expect("spawn proposal admission fixture")
            .join()
            .expect("proposal admission fixture");
    }
}
