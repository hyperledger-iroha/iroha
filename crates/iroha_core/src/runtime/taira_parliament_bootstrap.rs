//! The one four-seat activation of the anonymous Parliament family on Taira, and the authority
//! its activated certificate carries (`specs/runtime/taira_parliament_bootstrap_v1.md`).
//!
//! The certificate takes the place of Parliament's approval of exactly one change set: the
//! release's activation of the family ([`ReleaseCatalog::activation`] of
//! `iroha.governance.parliament.anonymous.v1`), computed from committed State. One direct
//! transaction carrying it records that change set as `Scheduled` through the path Parliament
//! enactment uses, and retains the certificate as the receipt. The first committed schedule
//! consumes the owner authorization: no later certificate is accepted, even after a lapse.
//!
//! Networks 4978 and 2536 each have a recorded owner decision. A later network on the Taira chain
//! has the operator its signed genesis fixed instead: that account sends the transaction and is
//! the plan's runtime proposer.
//!
//! After the change set activates, and only on this chain and network, the retained
//! certificate is the network-bootstrap production authority of anonymous runtime-upgrade
//! attempts ([`ParliamentNetworkBootstrapV1`], bound to the plan identity), and its named
//! runtime proposer may create those attempts in place of `CanProposeRuntimeChangeSet`.
//!
//! [`ReleaseCatalog::activation`]: super::ReleaseCatalog::activation

use iroha_crypto::PublicKey;
use iroha_data_model::{
    NetworkId, ValidationFail,
    account::AccountId,
    governance::anonymous_ballot::{
        GENESIS_OPERATOR_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1, ParliamentNetworkBootstrapV1,
    },
    isi::{
        error::InstructionExecutionError,
        taira_parliament_bootstrap::{
            ScheduleCompactTairaParliamentBootstrapV1, ScheduleTairaParliamentBootstrapV1,
        },
    },
    parameter::sccp_operator,
    runtime::{
        lifecycle::{
            ChangeSetId, ChangeSetStatusV1, ChangeSetV1, RuntimeUpgradeActionV1,
            checked_change_set_id_v1,
        },
        taira_parliament_bootstrap::{
            TairaParliamentBootstrapCertificateV1, TairaParliamentBootstrapErrorV1,
            TairaParliamentBootstrapPlanV1,
        },
    },
};
use iroha_model_base::{chain::ChainId, state_path::StatePath};
use mv::storage::StorageReadOnly;

use super::taira_activation::AdmittedSchedule;
use crate::{
    execution_attempt::{ExecutionAttemptError, ExecutionDeferred, json_decode_attempt_error},
    smartcontracts::Execute,
    state::{StateTransaction, WorldReadOnly},
};

fn certificate_path() -> StatePath {
    "runtime/taira_parliament_bootstrap/certificate"
        .parse()
        .expect("fixed certificate path")
}

/// The retained certificate, if this chain scheduled the bootstrap.
///
/// # Errors
/// A retained receipt is not an exact canonical, fully signed certificate.
pub(crate) fn retained(
    world: &impl WorldReadOnly,
) -> Result<Option<TairaParliamentBootstrapCertificateV1>, TairaParliamentBootstrapErrorV1> {
    world
        .smart_contract_state()
        .get(&certificate_path())
        .map(|bytes| TairaParliamentBootstrapCertificateV1::from_bytes(bytes))
        .transpose()
}

pub(super) fn validate_context(
    received: &TairaParliamentBootstrapCertificateV1,
    world: &impl WorldReadOnly,
    chain_id: &ChainId,
    network: NetworkId,
    height: u64,
    now_ms: u64,
    committee: &[PublicKey],
) -> Result<[u8; 32], ExecutionAttemptError<ValidationFail>> {
    let reject = |reason: String| {
        ExecutionAttemptError::Rejected(ValidationFail::NotPermitted(format!(
            "Taira Parliament bootstrap: {reason}"
        )))
    };
    let certificate_error = |error| match error {
        TairaParliamentBootstrapErrorV1::Unavailable(original) => {
            ExecutionAttemptError::Deferred(original.into())
        }
        error => reject(error.to_string()),
    };
    received.verify().map_err(&certificate_error)?;
    let plan = &received.plan;
    if &plan.chain_id != chain_id || plan.network_id != network || committee != plan.committee {
        return Err(reject(
            "deployment or ordered validator roster differs".into(),
        ));
    }
    if now_ms == 0
        || now_ms > plan.expires_at_unix_ms
        || plan
            .change_set
            .effective_height
            .checked_sub(height)
            .is_none_or(|distance| distance < plan.notice.blocks)
    {
        return Err(reject(
            "certificate expired or insufficient scheduling notice".into(),
        ));
    }
    // One certificate: its first committed schedule consumes the owner authorization, whatever
    // became of the change set. Only the operator rule admits a new certificate after a lapse.
    if world
        .smart_contract_state()
        .get(&certificate_path())
        .is_some()
        && !(plan.authorization_digest == GENESIS_OPERATOR_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1
            && retained_lapsed(world).map_err(ExecutionAttemptError::Deferred)?)
    {
        return Err(reject("the one certificate was already scheduled".into()));
    }
    // A later network may found with planned upgrades. This activation replaces the selection each
    // of them starts from, so all of them would lapse for good.
    if plan.authorization_digest == GENESIS_OPERATOR_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1
        && world
            .runtime_change_sets()
            .iter()
            .any(|(_, record)| record.status == ChangeSetStatusV1::Scheduled)
    {
        return Err(reject("another change set is still scheduled".into()));
    }
    if world.accounts().get(&plan.runtime_proposer).is_none() {
        return Err(reject(
            "the named runtime proposer is not an account".into(),
        ));
    }
    let exact = super::draft_addition(
        world,
        network,
        super::catalog::additions::PARLIAMENT_ANONYMOUS.module,
        plan.change_set.effective_height,
        plan.change_set.qualification,
    )
    .map_err(|error| reject(error.to_string()))?;
    if plan.change_set != exact {
        return Err(reject(
            "change set differs from the release's anonymous Parliament activation".into(),
        ));
    }
    plan.id().map_err(certificate_error)
}

/// Preserve a local codec refusal. A completed malformed certificate grants no authority.
fn verified<T>(
    result: Result<T, TairaParliamentBootstrapErrorV1>,
) -> Result<Option<T>, ExecutionDeferred> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(TairaParliamentBootstrapErrorV1::Unavailable(original)) => Err(original.into()),
        Err(_) => Ok(None),
    }
}

/// The change-set identity with the original canonical writer's refusal.
fn change_id(change: &ChangeSetV1) -> Result<Option<ChangeSetId>, ExecutionDeferred> {
    match checked_change_set_id_v1(change) {
        Ok(id) => Ok(Some(id)),
        Err(error) => match error.into_local_refusal() {
            Ok(original) => Err(original.into()),
            Err(_) => Ok(None),
        },
    }
}

/// Did the retained attempt lapse? Then it selected nothing. A missing or unreadable record is no
/// lapse.
fn retained_lapsed(world: &impl WorldReadOnly) -> Result<bool, ExecutionDeferred> {
    let Some(Some(old)) = verified(retained(world))? else {
        return Ok(false);
    };
    let Some(id) = change_id(&old.plan.change_set)? else {
        return Ok(false);
    };
    Ok(world
        .runtime_change_sets()
        .get(&id)
        .is_some_and(|record| matches!(record.status, ChangeSetStatusV1::Lapsed(_))))
}

/// The two deployments with a recorded owner decision. The other original Taira schedules and the
/// repair certificate stay limited to their original genesis.
pub(super) fn is_deployment(chain_id: &ChainId, network: NetworkId) -> bool {
    super::taira_activation::is_taira(chain_id, network)
        || iroha_data_model::runtime::taira_parliament_bootstrap::is_taira_2536_parliament_deployment(chain_id, network)
}

/// Who decides the one activation on a deployment.
enum Decision {
    /// The recorded owner decision of one of the two named deployments.
    Owner,
    /// The operator fixed by the signed genesis of a later network on the Taira chain.
    GenesisOperator(AccountId),
}

impl Decision {
    /// Whether the plan names this decision. The operator rule and the recorded decisions
    /// exclude each other.
    fn names(&self, plan: &TairaParliamentBootstrapPlanV1) -> bool {
        let by_operator =
            plan.authorization_digest == GENESIS_OPERATOR_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1;
        match self {
            Self::Owner => !by_operator,
            Self::GenesisOperator(operator) => by_operator && plan.runtime_proposer == *operator,
        }
    }
}

/// The decision this deployment accepts. Only genesis can write the operator parameter.
fn decision(
    world: &impl WorldReadOnly,
    chain_id: &ChainId,
    network: NetworkId,
) -> Result<Option<Decision>, ExecutionDeferred> {
    if is_deployment(chain_id, network) {
        return Ok(Some(Decision::Owner));
    }
    if chain_id.as_str() != super::sorafs_repair::TAIRA_CHAIN {
        return Ok(None);
    }
    let Some(parameter) = world
        .parameters()
        .custom()
        .get(sccp_operator::parameter_id())
    else {
        return Ok(None);
    };
    match sccp_operator::account_id(parameter) {
        Ok(operator) => Ok(Some(Decision::GenesisOperator(operator))),
        Err(error) => match json_decode_attempt_error(error, |_| ()) {
            ExecutionAttemptError::Deferred(original) => Err(original),
            ExecutionAttemptError::Rejected(()) => Ok(None),
        },
    }
}

/// Whether `sender` may submit the certificate of `plan` on this deployment.
pub(super) fn may_schedule(
    world: &impl WorldReadOnly,
    chain_id: &ChainId,
    network: NetworkId,
    plan: &TairaParliamentBootstrapPlanV1,
    sender: &AccountId,
) -> Result<bool, ExecutionDeferred> {
    Ok(decision(world, chain_id, network)?.is_some_and(|decision| {
        decision.names(plan)
            && match decision {
                Decision::Owner => true,
                Decision::GenesisOperator(operator) => operator == *sender,
            }
    }))
}

/// Read the verified certificate from the authenticated universal root of its Taira deployment.
fn scoped_plan(
    world: &impl WorldReadOnly,
    chain_id: &ChainId,
    network: NetworkId,
) -> Result<Option<TairaParliamentBootstrapPlanV1>, ExecutionDeferred> {
    let Some(decision) = decision(world, chain_id, network)? else {
        return Ok(None);
    };
    let Some(certificate) = verified(retained(world))?.flatten() else {
        return Ok(None);
    };
    let plan = certificate.plan;
    if &plan.chain_id != chain_id
        || plan.network_id != network
        || !decision.names(&plan)
        || crate::sumeragi::lanes::routing::read_routing_root_scope(world)?
            != Some(iroha_data_model::block::consensus::SumeragiRootScope::Global)
    {
        return Ok(None);
    }
    Ok(Some(plan))
}

/// Match the exact signed change and its notice to the retained lifecycle record.
fn plan_record_matches(
    world: &impl WorldReadOnly,
    id: ChangeSetId,
    plan: &TairaParliamentBootstrapPlanV1,
    status: ChangeSetStatusV1,
) -> bool {
    world.runtime_change_sets().get(&id).is_some_and(|record| {
        record.status == status
            && record.change_set == plan.change_set
            && record.notice == plan.notice
            && record.support_window_blocks == std::num::NonZeroU64::MIN
    })
}

/// Whether the retained certificate scheduled the change set `target`, which still awaits activation.
pub(super) fn attests_retained(
    world: &impl WorldReadOnly,
    chain_id: &ChainId,
    network: NetworkId,
    target: ChangeSetId,
) -> Result<bool, ExecutionDeferred> {
    let Some(plan) = scoped_plan(world, chain_id, network)? else {
        return Ok(false);
    };
    Ok(change_id(&plan.change_set)? == Some(target)
        && plan_record_matches(world, target, &plan, ChangeSetStatusV1::Scheduled))
}

/// Read the exact plan activated by this root at or before `height`.
fn activated(
    world: &impl WorldReadOnly,
    chain_id: &ChainId,
    network: NetworkId,
    height: u64,
) -> Result<Option<TairaParliamentBootstrapPlanV1>, ExecutionDeferred> {
    let Some(plan) = scoped_plan(world, chain_id, network)? else {
        return Ok(None);
    };
    let activation = plan.change_set.effective_height;
    if activation > height {
        return Ok(None);
    }
    let Some(id) = change_id(&plan.change_set)? else {
        return Ok(None);
    };
    Ok(
        plan_record_matches(world, id, &plan, ChangeSetStatusV1::Activated(activation))
            .then_some(plan),
    )
}

/// The verified bootstrap purpose on this deployment and committed root.
///
/// # Errors
/// A local decoder refusal prevented reading the certificate, its identity or the root scope.
pub(crate) fn purpose_authority(
    world: &impl WorldReadOnly,
    chain_id: &ChainId,
    network: NetworkId,
    height: u64,
) -> Result<Option<ParliamentNetworkBootstrapV1>, ExecutionDeferred> {
    let Some(plan) = activated(world, chain_id, network, height)? else {
        return Ok(None);
    };
    Ok(verified(plan.id())?.map(|id| ParliamentNetworkBootstrapV1 {
        authorization_digest: plan.authorization_digest,
        plan: id,
    }))
}

/// Whether the activated plan names this runtime proposer, including after subsequent activations.
pub(crate) fn certified_runtime_proposer(
    state: &StateTransaction<'_, '_>,
    authority: &AccountId,
) -> Result<bool, ExecutionDeferred> {
    Ok(activated(
        &*state.world,
        &state.chain_id,
        state.network_id,
        state.block_height(),
    )?
    .is_some_and(|plan| plan.runtime_proposer == *authority))
}

impl Execute for ScheduleTairaParliamentBootstrapV1 {
    fn execute(
        self,
        authority: &AccountId,
        state: &mut StateTransaction<'_, '_>,
    ) -> Result<(), InstructionExecutionError> {
        execute_admitted(
            self.certificate,
            authority,
            state,
            AdmittedSchedule::ParliamentBootstrap,
        )
    }
}

impl Execute for ScheduleCompactTairaParliamentBootstrapV1 {
    fn execute(
        self,
        authority: &AccountId,
        state: &mut StateTransaction<'_, '_>,
    ) -> Result<(), InstructionExecutionError> {
        if !matches!(
            state.taira_activation_entrypoint,
            Some(AdmittedSchedule::CompactParliamentBootstrap(_))
        ) {
            return Err(InstructionExecutionError::InvariantViolation(
                "compact Parliament bootstrap requires a certified transaction".into(),
            ));
        }
        let certificate = self.unpack_unverified().map_err(|err| match err {
            TairaParliamentBootstrapErrorV1::Unavailable(local) => state
                .world
                .attempt_error_to_instruction_error(ExecutionAttemptError::Deferred(local.into())),
            err => InstructionExecutionError::InvariantViolation(err.to_string().into()),
        })?;
        execute_admitted(
            certificate,
            authority,
            state,
            AdmittedSchedule::CompactParliamentBootstrap,
        )
    }
}

fn execute_admitted(
    certificate: TairaParliamentBootstrapCertificateV1,
    authority: &AccountId,
    state: &mut StateTransaction<'_, '_>,
    marker: fn([u8; 32]) -> AdmittedSchedule,
) -> Result<(), InstructionExecutionError> {
    let reject = |reason: String| {
        InstructionExecutionError::InvariantViolation(
            format!("Taira Parliament bootstrap schedule: {reason}").into(),
        )
    };
    let plan = &certificate.plan;
    let certificate_error = |error| match error {
        TairaParliamentBootstrapErrorV1::Unavailable(original) => state
            .world
            .attempt_error_to_instruction_error(ExecutionAttemptError::Deferred(original.into())),
        error => reject(error.to_string()),
    };
    let id = plan.id().map_err(&certificate_error)?;
    if state.taira_activation_entrypoint != Some(marker(id)) {
        return Err(reject("requires the exact certified transaction".into()));
    }
    let bytes = certificate.to_bytes().map_err(certificate_error)?;
    let now = super::change_set::block_ms(state);
    super::change_set::enact(
        state,
        &iroha_data_model::governance::types::RuntimeUpgradeProposal {
            proposal_operator: authority.clone(),
            action: RuntimeUpgradeActionV1::Schedule(plan.change_set.clone()),
            notice: plan.notice,
            proposed_ms: now,
        },
    )?;
    state
        .world
        .smart_contract_state
        .insert(certificate_path(), bytes);
    Ok(())
}

/// Retain a fully signed certificate naming `proposer` for this transaction's chain and
/// network, record its stand-in change set with `status`, and accept the fixture deployment as
/// Taira. Only the boundary writes these rows in production; fixtures of the authority's
/// consumers use this instead of a whole certified chain.
#[cfg(test)]
pub(crate) fn retain_for_test(
    state: &mut StateTransaction<'_, '_>,
    proposer: AccountId,
    status: ChangeSetStatusV1,
) -> ParliamentNetworkBootstrapV1 {
    use iroha_crypto::{Algorithm, KeyPair, Signature};
    use iroha_data_model::runtime::{
        definition::{
            DefinitionDescriptorV1, ProjectionV1, SchemaV1, SelectionId, StorageDescriptorV1,
            StorageShapeV1,
        },
        lifecycle::{ChangeSetRecordV1, RootScopeV1, RuntimeNoticeV1, SelectionTransitionV1},
        taira_parliament_bootstrap::TAIRA_PARLIAMENT_BOOTSTRAP_VERSION_V1,
    };
    let keys: [KeyPair; 4] =
        std::array::from_fn(|i| KeyPair::from_seed(vec![0x70 + i as u8; 32], Algorithm::Ed25519));
    let storage = DefinitionDescriptorV1::Storage(StorageDescriptorV1 {
        namespace: "world.parliament_anonymous_attempts".into(),
        shape: StorageShapeV1::Cell,
        value: SchemaV1::Codec("norito:fixture@1.0.0".into()),
        initial: None,
        invariants: [0x71; 32],
        projection: ProjectionV1::BareNorito,
    });
    let installed = storage.id().expect("fixture storage");
    let change_set = ChangeSetV1 {
        network: state.network_id,
        root: RootScopeV1::Universal,
        predecessor: SelectionId([0x72; 32]),
        successor: SelectionId([0x73; 32]),
        effective_height: 2,
        publish: vec![storage],
        transitions: vec![SelectionTransitionV1::InstallStorage(installed)],
        qualification: [0x74; 32],
    };
    let notice = RuntimeNoticeV1 {
        blocks: 1,
        ms: 0,
        approval_cushion_ms: 0,
    };
    let plan = TairaParliamentBootstrapPlanV1 {
        version: TAIRA_PARLIAMENT_BOOTSTRAP_VERSION_V1,
        chain_id: state.chain_id.clone(),
        network_id: state.network_id,
        operation_id: [0x75; 32],
        change_set: change_set.clone(),
        notice,
        committee: keys.each_ref().map(|key| key.public_key().clone()),
        expires_at_unix_ms: u64::MAX,
        authorization_digest:
            iroha_data_model::governance::anonymous_ballot::TAIRA_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1,
        release_digest: [0x76; 32],
        source_closure_digest: [0x77; 32],
        runtime_proposer: proposer,
    };
    let bytes = plan.signing_bytes().expect("fixture plan");
    let certificate = TairaParliamentBootstrapCertificateV1 {
        signatures: keys
            .each_ref()
            .map(|key| Signature::new(key.private_key(), &bytes)),
        plan,
    };
    super::taira_activation::fixture_deployment::allow(&state.chain_id, state.network_id);
    state.world.smart_contract_state.insert(
        certificate_path(),
        certificate.to_bytes().expect("fixture certificate"),
    );
    state.world.runtime_change_sets.insert(
        change_set.id().expect("fixture change set"),
        ChangeSetRecordV1 {
            change_set,
            status,
            proposed_ms: 0,
            approved_height: 1,
            approved_ms: 0,
            notice,
            support_window_blocks: std::num::NonZeroU64::MIN,
            attestations: Vec::new(),
        },
    );
    ParliamentNetworkBootstrapV1::taira_v1(certificate.plan.id().expect("fixture plan id"))
}

#[cfg(test)]
mod operator_tests;
#[cfg(test)]
mod tests;
