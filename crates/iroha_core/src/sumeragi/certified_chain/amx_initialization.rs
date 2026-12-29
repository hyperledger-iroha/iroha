//! The real AMX borrower's original constructor acquisition, retained through refusal.
//!
//! Shared native I/O and signed-genesis authentication remain the only kernels. This stage
//! supplies neither result finality nor a lifetime-free recovery job. The same raw frame and
//! prepaid body transfer into `CertifiedChain` before this empty stage retires.

use super::*;
use iroha_data_model::{
    block::SharedSignedBlock,
    sumeragi_finality::{OriginalGenesisRead, OriginalGenesisReadError},
};

/// The authenticated source, exact result slots and upper bound for the two live
/// schedule generations. The returned target has its own independent reservation.
pub(super) struct AmxGenesisPrefix {
    frame: parking_lot::Mutex<AdmittedFrameRead>,
    genesis: SharedSignedBlock,
    schedules: iroha_allocation::AllocationReservation,
}

impl AmxGenesisPrefix {
    fn admit(
        genesis: &SharedSignedBlock,
        budget: &iroha_allocation::AllocationBudget,
    ) -> Result<Self, ExecutionAttemptError<ChainReadError>> {
        if !genesis.belongs_to(budget) {
            return Err(ExecutionAttemptError::Deferred(
                retained_query_authority::invariant(),
            ));
        }
        // A late capacity refusal cannot refund an earlier slot into its own
        // release wait. Split the two real backing allocations only after admission.
        let bytes = schedule_custody::retained_schedule_bytes()
            .and_then(|bytes| bytes.checked_add(std::mem::size_of::<CommittedBlock>()))
            .and_then(|bytes| bytes.checked_add(std::mem::size_of::<CertifiedResultV1>()))
            .ok_or_else(|| {
                ExecutionAttemptError::Deferred(
                    iroha_allocation::AllocationRefusal::DemandOverflow.into(),
                )
            })?;
        let mut schedules = budget
            .try_reserve_bytes(bytes)
            .map_err(|error| ExecutionAttemptError::Deferred(error.into()))?;
        let frame = AdmittedFrameRead {
            committed: Some(prepaid_verification_slot(&mut schedules)?),
            result: Some(prepaid_verification_slot(&mut schedules)?),
            ..AdmittedFrameRead::default()
        };
        Ok(Self {
            frame: parking_lot::Mutex::new(frame),
            genesis: genesis.clone(),
            schedules,
        })
    }

    #[inline(never)]
    pub(super) fn initialize(
        &self,
        genesis: SharedSignedBlock,
        epoch: &ValidatorEpochContextV1,
        scope: SumeragiRootScope,
    ) -> Result<VerifiedPrefix, ExecutionAttemptError<ChainReadError>> {
        let budget = self.schedules.allocation_budget();
        if !SharedSignedBlock::ptr_eq(&genesis, &self.genesis) || !genesis.belongs_to(&budget) {
            return Err(ExecutionAttemptError::Deferred(
                retained_query_authority::invariant(),
            ));
        }
        let mut frame = self.frame.lock();
        let mut validation = EpochValidationScope::new();
        frame.initialize(genesis, GENESIS_HEIGHT, scope, &mut validation, &budget)?;
        let tip = frame.committed();
        schedule_custody::check_outcome(&tip.commitment().schedule)?;
        let (schedule, authority) = funded_genesis_authority(tip, epoch, &mut validation, &budget)?;
        schedule_custody::check_prefix(&schedule)?;
        // Any refusal above leaves the completed original result in its prepaid
        // frame. Only the full signed-body/result/authority relation may move it.
        let tip = frame
            .take_committed()
            .pop()
            .expect("original authenticated genesis");
        Ok(VerifiedPrefix {
            tip,
            schedule,
            authority,
            validation,
            proof_source: None,
        })
    }
}

/// Private original-source initialization used by the native AMX reader.
/// An unfinished stage retains its exact pool, slot, raw bytes and prepaid body.
pub struct AmxChainInitialization<'v, V: StateReadOnly> {
    view: &'v V,
    // Retire completed policy values/charges before the body/raw source and pool.
    authentication: Option<OriginalGenesisRead>,
    body: Option<SharedSignedBlock>,
    acquisition: Option<native_acquisition::NativeCarrierAcquisition<'v>>,
    completed: bool,
}
impl<'v, V: StateReadOnly> AmxChainInitialization<'v, V> {
    /// Select the same State-pinned genesis identity as `CertifiedChain::new`, without I/O.
    pub(crate) fn new(view: &'v V) -> Result<Self, ExecutionAttemptError<ChainReadError>> {
        Ok(Self {
            view,
            authentication: None,
            body: None,
            acquisition: Some(Self::acquisition(view)?),
            completed: false,
        })
    }

    fn acquisition(
        view: &'v V,
    ) -> Result<
        native_acquisition::NativeCarrierAcquisition<'v>,
        ExecutionAttemptError<ChainReadError>,
    > {
        let index = NonZeroUsize::new(1).expect("the fixed signed genesis height is nonzero");
        let expected = view.block_hashes().get(index.get() - 1).copied().ok_or(
            ChainReadError::NotCommitted {
                height: GENESIS_HEIGHT,
            },
        )?;
        Ok(native_acquisition::NativeCarrierAcquisition::new(
            view.kura(),
            index,
            expected,
            view.execution_budget(),
            usize::MAX,
        ))
    }

    #[cfg(test)]
    pub(crate) fn frame_for_test(&self) -> Option<&crate::kura::NativeFrameBytes> {
        self.acquisition
            .as_ref()
            .and_then(|original| original.bytes_for_test())
    }

    /// Observe the original delivered body identity without constructing or cloning it.
    #[cfg(test)]
    pub(crate) fn body_for_test(&self) -> Option<&SharedSignedBlock> {
        self.body.as_ref()
    }

    /// Complete only after the unchanged signed-genesis validator succeeds.
    /// No refusal consumes this original acquisition, and success moves it into the chain.
    pub(crate) fn complete(
        &mut self,
    ) -> Result<CertifiedChain<'v, V>, ExecutionAttemptError<ChainReadError>> {
        if self.completed {
            return Err(ChainReadError::NotInView {
                height: GENESIS_HEIGHT,
            }
            .into());
        }
        // The original Taira network has no current-format genesis to acquire. Its audited
        // archive is the root, and the unused genesis source retires without any I/O.
        if let Some(root) = taira_resume::taira_root(self.view)? {
            self.acquisition = None;
            self.completed = true;
            return Ok(CertifiedChain::from_taira_root(
                ChainSource::State(self.view),
                root,
            ));
        }
        #[cfg(all(test, sumeragi_core_mutation = "HC204"))]
        if self.acquisition.is_none() {
            // Only the deliberate HC204 omission recreates a discarded original.
            self.acquisition = Some(Self::acquisition(self.view)?);
        }
        let original = self
            .acquisition
            .as_mut()
            .expect("original constructor stage");
        if self.body.is_none() {
            match original.complete() {
                Ok(body) => self.body = Some(body),
                Err(cause) => {
                    #[cfg(all(test, sumeragi_core_mutation = "HC204"))]
                    {
                        // Restore only the former lost-acquisition bug. The next call still
                        // runs original I/O and all validators, but reads a replacement frame.
                        self.acquisition = None;
                    }
                    return Err(cause);
                }
            }
        } else {
            original.recheck_original_source()?;
        }
        #[cfg(all(test, sumeragi_core_mutation = "HC215"))]
        {
            // Deliberately abandon only the completed original policy stage.
            // Source rechecks, canonical authentication and decoder limits still run.
            self.authentication = None;
        }
        if self.authentication.is_none() {
            self.authentication = Some(
                OriginalGenesisRead::new(
                    self.body.as_ref().expect("original native body").clone(),
                    &self.view.execution_budget(),
                )
                .map_err(original_authentication_error)?,
            );
        }
        let authentication = self
            .authentication
            .as_mut()
            .expect("original genesis policy owner");
        let genesis = self.body.as_ref().expect("original native body").clone();
        let (epoch, instance, root_scope) = authenticate_genesis_with(
            &genesis,
            self.view.network_id(),
            self.view.chain_id(),
            || {
                authentication
                    .authenticate()
                    .map_err(original_authentication_error)
            },
        )?;
        schedule_custody::check_epoch(&epoch)?;
        let prefix = AmxGenesisPrefix::admit(&genesis, &self.view.execution_budget())?;
        // TODO(S6): partial first-policy and other decoded transaction/result
        // children still need independent physical backing during construction.
        let mut chain = CertifiedChain::from_authenticated_genesis(
            ChainSource::State(self.view),
            genesis,
            epoch,
            instance,
            root_scope,
        );
        chain.amx_prefix = Some(prefix);
        chain.amx_genesis_authentication = self.authentication.take();
        // Retain the very same bytes/descriptor after body delivery. Prefix retries lend
        // chain.genesis and recheck this source; they never call complete a second time.
        chain.amx_genesis_source = self.acquisition.take();
        self.body = None;
        self.completed = true;
        Ok(chain)
    }
}

// Preserve physical admission identity before a deterministic source projection.
pub(super) fn original_authentication_error(
    cause: OriginalGenesisReadError,
) -> ExecutionAttemptError<ChainReadError> {
    match cause {
        OriginalGenesisReadError::Validation(cause) => {
            crate::execution_attempt::genesis_read_attempt_error(cause, |_| {
                ChainReadError::ForeignGenesis
            })
        }
        OriginalGenesisReadError::Allocation(cause) => {
            ExecutionAttemptError::Deferred(retained_query_authority::buffer_refusal(cause))
        }
        // Only local allocation identity can fail here. A pool substitution
        // says nothing about the signed network or the genesis wire.
        OriginalGenesisReadError::ForeignPool => {
            ExecutionAttemptError::Deferred(retained_query_authority::invariant())
        }
    }
}

#[cfg(test)]
mod tests;
