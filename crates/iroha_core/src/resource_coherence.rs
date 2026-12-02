//! Complete-invocation resource policy checks before publication and during restore.

use std::num::NonZeroU32;

use iroha_data_model::parameter::system::resource_coherence::{
    SuccessorResourceCoherenceError, TransactionAuthorizationGeometry,
    validate_privacy_action_context_with_authorization,
    validate_successor_resource_limits_with_authorization,
};

use crate::{execution_attempt::ExecutionAttemptError, state::WorldReadOnly};
use mv::storage::StorageReadOnly;

/// A semantic policy or authenticated schedule inconsistency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PolicyCoherenceError {
    /// The final candidate cannot describe its two successor heights.
    #[error("two successor heights cannot follow committed height {committed_height}")]
    HeightOverflow { committed_height: u64 },
    /// The authenticated retained schedule omits a needed successor cap.
    #[error("authenticated block parameters are missing at height {height}")]
    MissingScheduledParameters { height: u64 },
    /// A retained schedule carries a zero block cap.
    #[error("authenticated block cap is zero at height {height}")]
    ZeroScheduledBlockCap { height: u64 },
    /// Restored canonical parameters disagree with their retained lag-two cap.
    #[error(
        "restored parameter block cap {parameter_max_block_bytes} differs from authenticated cap {scheduled_max_block_bytes} at height {height}"
    )]
    RestoredBlockCapMismatch {
        height: u64,
        parameter_max_block_bytes: u32,
        scheduled_max_block_bytes: u32,
    },
    /// The committed private-settlement extension or its bound protocol drain is invalid.
    #[error("committed private-settlement policy or protocol drain is invalid")]
    PrivateSettlementPolicy,
    /// A complete privacy/chain candidate is incoherent at an effective height.
    #[error(transparent)]
    Effective(#[from] SuccessorResourceCoherenceError),
}

impl PolicyCoherenceError {
    /// Reject the complete invocation through its ordinary disposable-overlay path.
    pub(crate) fn into_transaction_rejection(
        self,
    ) -> iroha_data_model::transaction::error::TransactionRejectionReason {
        iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
            iroha_data_model::ValidationFail::NotPermitted(format!(
                "incoherent final resource policy: {self}"
            )),
        )
    }
}

fn scheduled_cap(
    world: &impl WorldReadOnly,
    height: u64,
) -> Result<NonZeroU32, PolicyCoherenceError> {
    let slot = world
        .consensus_schedule()
        .get(height)
        .ok_or(PolicyCoherenceError::MissingScheduledParameters { height })?;
    NonZeroU32::new(slot.params().max_block_bytes)
        .ok_or(PolicyCoherenceError::ZeroScheduledBlockCap { height })
}

/// Validate the final invocation/block candidate without mutating either policy owner.
pub fn validate_final_policy(
    world: &impl WorldReadOnly,
    committed_height: u64,
) -> Result<(), ExecutionAttemptError<PolicyCoherenceError>> {
    let parameters = world.parameters();
    let after_next_cap = parameters.sumeragi().max_block_bytes();
    let next_height = committed_height
        .checked_add(1)
        .ok_or(PolicyCoherenceError::HeightOverflow { committed_height })?;
    let next_cap = if committed_height == 1 {
        // The authenticated genesis result installs both successor parameter slots.
        after_next_cap
    } else {
        scheduled_cap(world, next_height)?
    };
    let protocol_key = iroha_data_model::privacy::PrivacyProtocolPolicyKeyV1::new(
        iroha_data_model::privacy::PrivacyRuntimeProtocolIdV1::IrohaIvmPrivateNoteStarkV1,
    );
    let private_policy = crate::private_settlement::policy::read(
        parameters,
        world.privacy_protocol_policies().get(&protocol_key),
        committed_height,
    )
    .map_err(|error| error.map_rejection(|_| PolicyCoherenceError::PrivateSettlementPolicy))?;
    let definition_at =
        crate::runtime::mldsa87_transaction::selected_definition_at(world.runtime_selection())
            .map_err(|_| {
                ExecutionAttemptError::Deferred(
                    ivm::ExecutionDeferral::LocalInvariantViolation.into(),
                )
            })?;
    validate_successor_resource_limits_with_authorization(
        committed_height,
        parameters.transaction().max_tx_bytes(),
        parameters.transaction().max_signatures(),
        next_cap,
        after_next_cap,
        world.privacy_consensus_policy(),
        parameters
            .custom()
            .contains_key(iroha_data_model::privacy::PrivateSettlementPolicyV1::parameter_id())
            .then_some(&private_policy),
        world
            .private_settlement_staged_locks()
            .iter()
            .next()
            .is_some(),
        |height| {
            definition_at(height).map_or(
                TransactionAuthorizationGeometry::Original,
                TransactionAuthorizationGeometry::MlDsa87,
            )
        },
    )
    .map_err(PolicyCoherenceError::from)?;
    Ok(())
}

#[cfg(test)]
mod tests;

/// Check restored original policies against both admitted successor schedule slots.
pub fn validate_restored_policy(
    world: &impl WorldReadOnly,
    committed_height: u64,
) -> Result<(), ExecutionAttemptError<PolicyCoherenceError>> {
    let parameters = world.parameters();
    let parameter_cap = parameters.sumeragi().max_block_bytes();
    let (next, after_next) = if committed_height == 0 {
        // A pre-genesis snapshot has no certified schedule. Its own full parameters
        // govern bootstrap; no local runtime settings participate in this check.
        (parameter_cap, parameter_cap)
    } else {
        let next_height = committed_height
            .checked_add(1)
            .ok_or(PolicyCoherenceError::HeightOverflow { committed_height })?;
        let after_height = next_height
            .checked_add(1)
            .ok_or(PolicyCoherenceError::HeightOverflow { committed_height })?;
        let after_cap = scheduled_cap(world, after_height)?;
        if after_cap != parameter_cap {
            return Err(PolicyCoherenceError::RestoredBlockCapMismatch {
                height: after_height,
                parameter_max_block_bytes: parameter_cap.get(),
                scheduled_max_block_bytes: after_cap.get(),
            }
            .into());
        }
        (scheduled_cap(world, next_height)?, after_cap)
    };
    let protocol_key = iroha_data_model::privacy::PrivacyProtocolPolicyKeyV1::new(
        iroha_data_model::privacy::PrivacyRuntimeProtocolIdV1::IrohaIvmPrivateNoteStarkV1,
    );
    let private_policy = crate::private_settlement::policy::read(
        parameters,
        world.privacy_protocol_policies().get(&protocol_key),
        committed_height,
    )
    .map_err(|error| error.map_rejection(|_| PolicyCoherenceError::PrivateSettlementPolicy))?;
    let definition_at =
        crate::runtime::mldsa87_transaction::selected_definition_at(world.runtime_selection())
            .map_err(|_| {
                ExecutionAttemptError::Deferred(
                    ivm::ExecutionDeferral::LocalInvariantViolation.into(),
                )
            })?;
    validate_successor_resource_limits_with_authorization(
        committed_height,
        parameters.transaction().max_tx_bytes(),
        parameters.transaction().max_signatures(),
        next,
        after_next,
        world.privacy_consensus_policy(),
        parameters
            .custom()
            .contains_key(iroha_data_model::privacy::PrivateSettlementPolicyV1::parameter_id())
            .then_some(&private_policy),
        world
            .private_settlement_staged_locks()
            .iter()
            .next()
            .is_some(),
        |height| {
            definition_at(height).map_or(
                TransactionAuthorizationGeometry::Original,
                TransactionAuthorizationGeometry::MlDsa87,
            )
        },
    )
    .map_err(PolicyCoherenceError::from)?;
    Ok(())
}

/// A newly active authorization must fit the privacy action at activation and at every
/// already committed later change to its envelope limits. Closing an authorization only
/// reduces the admission geometry. The existing cleanup cap remains mandatory for live locks.
pub(crate) fn check_authorization_transition(
    world: &impl WorldReadOnly,
    before: &iroha_data_model::runtime::definition::RootSelectionV1,
    after: &iroha_data_model::runtime::definition::RootSelectionV1,
    height: u64,
) -> Result<(), String> {
    use crate::runtime::mldsa87_transaction::selected_definition_at;
    let before_at = selected_definition_at(before).map_err(|error| error.to_string())?;
    let after_at = selected_definition_at(after).map_err(|error| error.to_string())?;
    let policy = world.privacy_consensus_policy();
    let pending = policy.pending_update.as_ref();
    let boundaries = std::iter::once(height).chain(
        pending
            .map(|p| p.effective_at_height)
            .filter(|h| *h > height),
    );
    for h in boundaries {
        let Some(definition) = after_at(h) else {
            continue;
        };
        if before_at(h).is_some() {
            continue;
        }
        let limits = pending
            .filter(|p| p.effective_at_height <= h)
            .map_or(&policy.current_limits, |p| &p.next_limits);
        let tx = world.parameters().transaction();
        validate_privacy_action_context_with_authorization(
            tx.max_tx_bytes(),
            tx.max_signatures(),
            limits,
            TransactionAuthorizationGeometry::MlDsa87(definition),
        )
        .map_err(|error| format!("selected transaction resource limits at height {h}: {error}"))?;
    }
    Ok(())
}
