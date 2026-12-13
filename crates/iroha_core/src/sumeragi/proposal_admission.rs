//! Paid native proposal clock admission retaining exact builder or recovered body custody.

use super::driver::traits::{PublicationDeferral, PublicationError};
use iroha_allocation::{AllocationBudget, ChargedShared};
use iroha_primitives::time::TimeSource;
use iroha_sumeragi::{
    availability::PayloadBytes,
    crypto::SigningError,
    proposal_admission::{ProposalAdmission, ProposalAdmissionOwner, ProposalSigningRequest},
    types::{EpochId, Hash32},
};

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

struct NativeProposalAdmission {
    source: ProposalSource,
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
impl ProposalAdmissionOwner for NativeProposalAdmission {
    fn check(&self, request: &ProposalSigningRequest) -> Result<(), SigningError> {
        let source = self.source;
        // Fresh RS16 authoring moves the builder's nonempty, immutable allocation.
        // A second admission of the same transaction can produce identical bytes.
        // Recovery instead binds the authenticated block hash and exact payload,
        // since the original process's allocation cannot survive a restart.
        let fresh = source.block_hash.is_none()
            && !request.certified()
            && !cfg!(all(test, sumeragi_core_mutation = "HC869"));
        if request.instance() != source.instance
            || request.epoch() != source.epoch
            || request.height() != source.height
            || request.view() != source.view
            || request.parent_hash() != source.parent_hash
            || request.parent_result() != source.parent_result
            || source
                .block_hash
                .is_some_and(|hash| request.block_hash() != hash)
            || (fresh && !std::ptr::eq(request.payload().as_slice(), self.payload.as_slice()))
            || (!fresh && request.payload() != &self.payload)
        {
            return Err(SigningError::InvalidInput);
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
pub fn capture(
    source: ProposalSource,
    payload: &PayloadBytes,
    creation_time: std::time::Duration,
    clock: &TimeSource,
    budget: &AllocationBudget,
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
                assert_eq!(recovered.check(&request), Ok(()));
                assert_eq!(queue.queued_len(), 1);
                assert_eq!(chain.height(), 1);
            })
            .expect("spawn proposal admission fixture")
            .join()
            .expect("proposal admission fixture");
    }
}
