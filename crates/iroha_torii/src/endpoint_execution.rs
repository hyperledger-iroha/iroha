//! One finite owner for public contract work and cold endpoint block reads.
//!
//! A service and all of its listeners, workers and cached artifacts share this
//! owner. State publication, durable replay and existing charged objects keep
//! their original credit. An endpoint refusal never borrows from State.
//! Cold DA proof, faucet, ledger, version and stream reads use this pool.
//! Existing State indexes, warm blocks and push replay keep their own charges.

use iroha_allocation::AllocationBudget;
#[cfg(feature = "app_api")]
use iroha_core::smartcontracts::ivm::cache::{IvmCache, PreparedContractCache, ProgramSummary};

/// Public execution resources shared by one Torii service.
#[derive(Clone)]
pub struct EndpointExecution {
    budget: AllocationBudget,
    #[cfg(feature = "app_api")]
    summaries: std::sync::Arc<parking_lot::Mutex<IvmCache>>,
}

impl EndpointExecution {
    pub(super) fn new(
        max_bytes: u64,
        cache_entries: usize,
    ) -> Result<Self, crate::ToriiBuildError> {
        let limit = usize::try_from(max_bytes)
            .ok()
            .filter(|bytes| *bytes > 0)
            .ok_or_else(|| {
                crate::ToriiBuildError::invalid_configuration(
                    "endpoint_execution_max_bytes",
                    "endpoint pool must be positive and fit the platform address space",
                )
            })?;
        let budget = AllocationBudget::new(limit);
        #[cfg(not(feature = "app_api"))]
        let _ = cache_entries;
        Ok(Self {
            #[cfg(feature = "app_api")]
            summaries: std::sync::Arc::new(parking_lot::Mutex::new(
                IvmCache::with_prepared_contract_cache(
                    cache_entries,
                    PreparedContractCache::with_execution_budget(cache_entries, budget.clone()),
                ),
            )),
            budget,
        })
    }

    pub(super) fn budget(&self) -> &AllocationBudget {
        &self.budget
    }

    #[cfg(feature = "app_api")]
    pub(super) fn prepare(
        &self,
        world: &impl iroha_core::state::WorldReadOnly,
        hash: iroha_crypto::Hash,
        bytes: &[u8],
    ) -> Result<ProgramSummary, ivm::VMError> {
        IvmCache::prepare_query(&self.summaries, world, hash, bytes)
    }

    #[cfg(test)]
    pub(super) fn for_test() -> Self {
        use iroha_config::parameters::defaults;
        Self::new(
            defaults::torii::ENDPOINT_EXECUTION_MAX_BYTES.get(),
            defaults::pipeline::CACHE_SIZE,
        )
        .unwrap()
    }
}

impl crate::Torii {
    /// Borrow this service's execution owner for a direct endpoint call.
    pub fn endpoint_execution(&self) -> &EndpointExecution {
        &self.endpoint_execution
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_execution_limit_is_shared_by_service_clones_only() {
        assert!(EndpointExecution::new(0, 1).is_err());
        let execution = EndpointExecution::new(4096, 1).unwrap();
        let worker = execution.clone();
        let other = EndpointExecution::new(4096, 1).unwrap();
        assert_eq!(worker.budget().limit_bytes(), 4096);
        assert!(worker.budget().same_pool(execution.budget()));
        assert!(!worker.budget().same_pool(other.budget()));
        let held = worker.budget().try_reserve_bytes(4096).unwrap();
        assert!(execution.budget().try_reserve_bytes(1).is_err());
        assert!(other.budget().try_reserve_bytes(4096).is_ok());
        drop(held);
        assert!(execution.budget().try_reserve_bytes(4096).is_ok());
    }
}
