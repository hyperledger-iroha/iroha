//! Atomic installation of original signed-genesis policies and optional child authority.
//!
//! Validate the pristine State once for the complete bootstrap operation. Each
//! source-specific validator runs before any projection changes. Decode into
//! disposable candidates, then move their capabilities and candidates together.
//! Every unpublished parameter graph is funded from the original World pool.
//! TODO(original-source-admission): original signed-input retention and capability-selection backing remain with
//! the authenticated source owner; they are not retroactively admitted here.

use iroha_data_model::block::SignedBlock;

use super::{
    AuthenticatedGenesisOutputSource, BlockValidationError, InvalidGenesisError,
    genesis_crypto_policy::GenesisCryptoPolicy, genesis_staking_policy::GenesisStakingPolicy,
};
use crate::state::{State, StateBlock};

/// Mandatory policies and optional runtime foundation from one authenticated signed source.
#[derive(Debug)]
pub(crate) struct GenesisPolicies {
    crypto: GenesisCryptoPolicy,
    staking: GenesisStakingPolicy,
    foundation: Option<super::genesis_child_runtime::GenesisRuntimeFoundation>,
}

impl AuthenticatedGenesisOutputSource {
    /// Select both mandatory policies without giving an ordinary caller bootstrap authority.
    pub(crate) fn initial_policies(
        &self,
        block: &SignedBlock,
    ) -> Result<GenesisPolicies, BlockValidationError> {
        Ok(GenesisPolicies {
            crypto: self.initial_crypto_policy(block)?,
            staking: self.initial_staking_policy(block)?,
            foundation: self.initial_runtime_foundation(block)?,
        })
    }
}

impl GenesisPolicies {
    /// Install policy projections and optional child authority at one verified pristine cut.
    /// Any source or decoder refusal leaves State and all source capabilities intact.
    pub(crate) fn install(
        original: &mut Option<Self>,
        block: &SignedBlock,
        overlay: &mut StateBlock<'_>,
        state: &State,
        generation: u64,
    ) -> Result<(), BlockValidationError> {
        let invalid = |message: &str| {
            BlockValidationError::from(InvalidGenesisError::StakingPolicy(message.into()))
        };
        if overlay.genesis_crypto_policy.is_some()
            || overlay.genesis_staking_policy.is_some()
            || overlay.genesis_runtime_foundation.is_some()
        {
            return Err(invalid(
                "genesis overlay already retains an initial policy capability",
            ));
        }
        let selected = original
            .as_ref()
            .ok_or_else(|| invalid("combined initial policy capability was already consumed"))?;
        // Both checks still require an empty execution write-set. Neither is
        // weakened to permit the writes of a previously installed policy.
        selected
            .crypto
            .validate_installation(block, overlay, state, generation)?;
        selected
            .staking
            .validate_installation(block, overlay, state, generation)?;
        let foundation = selected
            .foundation
            .as_ref()
            .map(|runtime| runtime.prepare_installation(block, overlay, state, generation))
            .transpose()?;
        let predecessor = overlay.world.parameters.get().clone();
        let budget = overlay.world.sccp_committee_generations.allocation_budget();
        let crypto = selected
            .crypto
            .initialize_candidate(&predecessor, block, budget)?;
        let candidate = selected
            .staking
            .initialize_candidate(&crypto, block, budget)?;
        selected
            .crypto
            .policy_for_parameters(&block.header(), &candidate)
            .map_err(|_| invalid("combined candidate lost its original crypto policy"))?;
        selected
            .staking
            .policy_for_parameters(&block.header(), &candidate)
            .map_err(|_| invalid("combined candidate lost its original staking policy"))?;
        if !predecessor.same_version(overlay.world.parameters.get()) {
            return Err(BlockValidationError::ExecutionDeferred(
                ivm::error::ExecutionDeferral::LocalInvariantViolation.into(),
            ));
        }
        // No fallible decoder or source check follows the first overlay write.
        // All retained source owners move with their exact validated projections.
        *overlay.world.parameters.get_mut() = candidate;
        if let Some(runtime) = foundation {
            runtime.install(overlay);
        }
        let selected = original
            .take()
            .expect("checked original combined capability");
        overlay.genesis_crypto_policy = Some(selected.crypto);
        overlay.genesis_staking_policy = Some(selected.staking);
        overlay.genesis_runtime_foundation = selected.foundation;
        Ok(())
    }
}
