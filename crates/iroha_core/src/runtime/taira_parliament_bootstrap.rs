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
    governance::anonymous_ballot::ParliamentNetworkBootstrapV1,
    isi::{
        error::InstructionExecutionError,
        taira_parliament_bootstrap::ScheduleTairaParliamentBootstrapV1,
    },
    runtime::{
        definition::{DefinitionLookup, RootSelectionV1},
        lifecycle::{ChangeSetId, ChangeSetStatusV1, ChangeSetV1, RuntimeUpgradeActionV1},
        taira_parliament_bootstrap::{
            TairaParliamentBootstrapCertificateV1, TairaParliamentBootstrapPlanV1,
        },
    },
};
use iroha_model_base::{chain::ChainId, state_path::StatePath};
use mv::storage::StorageReadOnly;

use super::{change_set::PublishedDefinitions, taira_activation::AdmittedSchedule};
use crate::{
    execution_attempt::ExecutionDeferred,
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
) -> Result<Option<TairaParliamentBootstrapCertificateV1>, String> {
    world
        .smart_contract_state()
        .get(&certificate_path())
        .map(|bytes| {
            TairaParliamentBootstrapCertificateV1::from_bytes(bytes).map_err(|e| e.to_string())
        })
        .transpose()
}

/// The sole change set this boundary accepts from `current`: the release's activation of the
/// anonymous Parliament family, at `height` with `qualification`.
///
/// # Errors
/// A zero qualification, a height below 2, or the activation does not apply to `current`.
pub fn expected_change_set(
    current: &RootSelectionV1,
    published: &impl DefinitionLookup,
    network: NetworkId,
    height: u64,
    qualification: [u8; 32],
) -> Result<ChangeSetV1, String> {
    if height < 2 || qualification == [0; 32] {
        return Err("a qualified successor height is required".into());
    }
    super::release_catalog()
        .map_err(|e| e.to_string())?
        .activation(
            super::catalog::additions::PARLIAMENT_ANONYMOUS.module,
            current,
            published,
            network,
            height,
            qualification,
        )
        .map_err(|e| e.to_string())
}

pub(super) fn validate_context(
    received: &TairaParliamentBootstrapCertificateV1,
    world: &impl WorldReadOnly,
    chain_id: &ChainId,
    network: NetworkId,
    height: u64,
    now_ms: u64,
    committee: &[PublicKey],
) -> Result<[u8; 32], ValidationFail> {
    let reject = |reason: String| {
        ValidationFail::NotPermitted(format!("Taira Parliament bootstrap: {reason}"))
    };
    received.verify().map_err(|e| reject(e.to_string()))?;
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
    // became of the change set.
    if world
        .smart_contract_state()
        .get(&certificate_path())
        .is_some()
    {
        return Err(reject("the one certificate was already scheduled".into()));
    }
    if world.accounts().get(&plan.runtime_proposer).is_none() {
        return Err(reject(
            "the named runtime proposer is not an account".into(),
        ));
    }
    let exact = expected_change_set(
        world.runtime_selection(),
        &PublishedDefinitions(world.runtime_definitions()),
        network,
        plan.change_set.effective_height,
        plan.change_set.qualification,
    )
    .map_err(&reject)?;
    if plan.change_set != exact {
        return Err(reject(
            "change set differs from the release's anonymous Parliament activation".into(),
        ));
    }
    plan.id().map_err(|e| reject(e.to_string()))
}

/// Whether the retained certificate scheduled the change set `target`.
pub(super) fn attests_retained(world: &impl WorldReadOnly, target: ChangeSetId) -> bool {
    retained(world).ok().flatten().is_some_and(|certificate| {
        certificate
            .plan
            .change_set
            .id()
            .is_ok_and(|id| id == target)
    })
}

/// The retained plan when its change set activated on `network`.
fn activated(
    world: &impl WorldReadOnly,
    network: NetworkId,
) -> Option<TairaParliamentBootstrapPlanV1> {
    let plan = retained(world).ok().flatten()?.plan;
    if plan.network_id != network {
        return None;
    }
    let id = plan.change_set.id().ok()?;
    world
        .runtime_change_sets()
        .get(&id)
        .is_some_and(|record| matches!(record.status, ChangeSetStatusV1::Activated(_)))
        .then_some(plan)
}

/// The network-bootstrap authority of the activated certificate this Taira chain retains, for
/// anonymous attempts created now on its universal root.
///
/// # Errors
/// The committed routing root scope cannot be read now: a local deferral, never a verdict.
pub(crate) fn purpose_authority(
    world: &impl WorldReadOnly,
    chain_id: &ChainId,
    network: NetworkId,
) -> Result<Option<ParliamentNetworkBootstrapV1>, ExecutionDeferred> {
    if !super::taira_activation::is_taira(chain_id, network) {
        return Ok(None);
    }
    let Some(plan) = activated(world, network) else {
        return Ok(None);
    };
    if &plan.chain_id != chain_id
        || crate::sumeragi::lanes::routing::read_routing_root_scope(world)?
            != Some(iroha_data_model::block::consensus::SumeragiRootScope::Global)
    {
        return Ok(None);
    }
    Ok(plan.id().ok().map(ParliamentNetworkBootstrapV1::taira_v1))
}

/// Whether `bootstrap` is exactly the authority of the activated certificate this chain
/// retains on `network`. Restore and G3 use it, so it reads only committed World rows: the
/// scheduling boundary already authenticated the chain and roster.
pub(crate) fn authorizes(
    world: &impl WorldReadOnly,
    network: NetworkId,
    bootstrap: &ParliamentNetworkBootstrapV1,
) -> bool {
    bootstrap.is_recognized()
        && activated(world, network)
            .and_then(|plan| plan.id().ok())
            .is_some_and(|plan| plan == bootstrap.plan)
}

/// Whether `authority` is the runtime proposer the activated certificate names. Later
/// selections, including the Spartan activation, do not end it: Parliament still decides
/// every proposal.
pub(crate) fn certified_runtime_proposer(
    state: &StateTransaction<'_, '_>,
    authority: &AccountId,
) -> bool {
    super::taira_activation::is_taira(&state.chain_id, state.network_id)
        && activated(&*state.world, state.network_id).is_some_and(|plan| {
            plan.chain_id == state.chain_id && plan.runtime_proposer == *authority
        })
}

impl Execute for ScheduleTairaParliamentBootstrapV1 {
    fn execute(
        self,
        authority: &AccountId,
        state: &mut StateTransaction<'_, '_>,
    ) -> Result<(), InstructionExecutionError> {
        let reject = |reason: String| {
            InstructionExecutionError::InvariantViolation(
                format!("Taira Parliament bootstrap schedule: {reason}").into(),
            )
        };
        let plan = &self.certificate.plan;
        let id = plan.id().map_err(|e| reject(e.to_string()))?;
        if state.taira_activation_entrypoint != Some(AdmittedSchedule::ParliamentBootstrap(id)) {
            return Err(reject("requires the exact certified transaction".into()));
        }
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
        let bytes = self
            .certificate
            .to_bytes()
            .map_err(|e| reject(e.to_string()))?;
        state
            .world
            .smart_contract_state
            .insert(certificate_path(), bytes);
        Ok(())
    }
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
            attestations: Vec::new(),
        },
    );
    ParliamentNetworkBootstrapV1::taira_v1(certificate.plan.id().expect("fixture plan id"))
}

#[cfg(test)]
mod tests;
