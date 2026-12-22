//! Explicit owner-authorized scheduling of Taira's certified runtime steps; not a general grant.
//!
//! Taira adopts the keyed State commitment through the two ordinary governed change sets, the
//! kernel adoption then the profile cutover, moves its keyed selection off its retired original
//! host profile onto the one this release executes (the host profile cutover,
//! [`super::retired_host_profile`]), and then activates the anonymous Parliament family
//! (`iroha.governance.parliament.anonymous.v1`) on the keyed selection. A last step can restore the
//! original host profile beside that one (`specs/runtime/taira_dual_host_profile.md`). No account on
//! Taira can propose a change set, so each step is scheduled by its own certificate, which takes the place
//! of Parliament's approval and of nothing else. One direct transaction carrying it records the
//! exact compiled change set as `Scheduled` through the path Parliament enactment uses. Every
//! validator still attests, and `change_set::activate_due` still applies the change set at the
//! start of its effective height (`specs/runtime/taira_keyed_state_v1.md`).
//!
//! The retained, activated Parliament activation certificate is Taira's testnet Parliament
//! authority ([`taira_testnet_parliament_authority`]): from then on Parliament itself decides,
//! with binding anonymous ballots under the honestly labelled Taira testnet ballot profile.

use iroha_crypto::PublicKey;
use iroha_data_model::{
    NetworkId, ValidationFail,
    governance::anonymous_ballot::{
        TAIRA_TESTNET_BALLOT_PROFILE_V1, TairaTestnetBallotAuthorityV1,
    },
    isi::{
        error::InstructionExecutionError, runtime_upgrade::AttestRuntimeSupportV1,
        taira_keyed_state::ScheduleTairaKeyedStateV1,
    },
    runtime::{
        lifecycle::{ChangeSetStatusV1, RuntimeUpgradeActionV1},
        taira_keyed_state::TairaKeyedStateCertificateV1,
    },
    transaction::{Executable, SignedTransaction},
};
use iroha_model_base::{chain::ChainId, state_path::StatePath};
use mv::storage::StorageReadOnly;

use super::{change_set::PublishedDefinitions, keyed_state::KeyedStateStep};
use crate::{
    smartcontracts::Execute,
    state::{StateReadOnly, StateTransaction, StateView, WorldReadOnly},
};

/// Every step, in the order the root takes them.
const STEPS: [KeyedStateStep; 5] = [
    KeyedStateStep::KernelAdoption,
    KeyedStateStep::ProfileCutover,
    KeyedStateStep::HostProfileCutover,
    KeyedStateStep::ParliamentActivation,
    KeyedStateStep::BaselineHostProfileRestoration,
];

fn rejected(reason: impl std::fmt::Display) -> ValidationFail {
    ValidationFail::NotPermitted(format!("Taira keyed State rejected: {reason}"))
}

/// Each step keeps its own once-only receipt, so the adoption's stays when the cutover is
/// scheduled.
fn certificate_path(step: KeyedStateStep) -> StatePath {
    match step {
        KeyedStateStep::KernelAdoption => "runtime/taira_keyed_state/kernel_adoption/certificate",
        KeyedStateStep::ProfileCutover => "runtime/taira_keyed_state/profile_cutover/certificate",
        KeyedStateStep::HostProfileCutover => {
            "runtime/taira_keyed_state/host_profile_cutover/certificate"
        }
        KeyedStateStep::ParliamentActivation => {
            "runtime/taira_keyed_state/parliament_activation/certificate"
        }
        KeyedStateStep::BaselineHostProfileRestoration => {
            "runtime/taira_keyed_state/baseline_host_profile_restoration/certificate"
        }
    }
    .parse()
    .expect("fixed keyed State receipt path")
}

/// The retained certificate of `step`, if this chain scheduled it.
///
/// # Errors
/// A retained receipt is not an exact canonical, fully signed certificate.
pub(crate) fn retained_certificate(
    world: &(impl WorldReadOnly + ?Sized),
    step: KeyedStateStep,
) -> Result<Option<TairaKeyedStateCertificateV1>, String> {
    world
        .smart_contract_state()
        .get(&certificate_path(step))
        .map(|bytes| TairaKeyedStateCertificateV1::from_bytes(bytes).map_err(|e| e.to_string()))
        .transpose()
}

/// The Taira testnet Parliament authority, derived from committed State: on the exact Taira
/// deployment only, once the retained Parliament activation certificate's change set has
/// activated and the selection installs the anonymous Parliament family.
///
/// It names the release's testnet ballot profile, the activation plan and the owner
/// authorization that plan exercised. Every other network, mainnet included, has none, so its
/// Parliament ballots stay candidate testing or nothing until the release is qualified.
///
/// # Errors
/// The retained certificate, its change set or the selection cannot be read.
pub fn taira_testnet_parliament_authority(
    world: &(impl WorldReadOnly + ?Sized),
    chain_id: &ChainId,
    network: NetworkId,
) -> Result<Option<TairaTestnetBallotAuthorityV1>, String> {
    #[cfg(test)]
    if let Some(authority) = fixture_authority::granted(chain_id, network) {
        return Ok(
            super::parliament_anonymous_installed(world.runtime_selection())?.then_some(authority),
        );
    }
    if !super::taira_activation::is_taira(chain_id, network) {
        return Ok(None);
    }
    let Some(certificate) = retained_certificate(world, KeyedStateStep::ParliamentActivation)?
    else {
        return Ok(None);
    };
    let plan = &certificate.plan;
    let change_set = plan.change_set.id().map_err(|error| error.to_string())?;
    let activated = world
        .runtime_change_sets()
        .get(&change_set)
        .is_some_and(|record| matches!(record.status, ChangeSetStatusV1::Activated(_)));
    if !activated || !super::parliament_anonymous_installed(world.runtime_selection())? {
        return Ok(None);
    }
    Ok(Some(TairaTestnetBallotAuthorityV1 {
        profile: TAIRA_TESTNET_BALLOT_PROFILE_V1,
        activation_plan: plan.id().map_err(|error| error.to_string())?,
        owner_authorization: plan.authorization_digest,
    }))
}

/// Test seam for Parliament tests on a synthetic chain: it stands for the retained, activated
/// Parliament activation certificate of an authorized deployment, and still requires the
/// selection to install the family. The real derivation is tested on a certified chain; no
/// production caller reaches this. Grants are per test thread, so parallel tests never see
/// each other's.
#[cfg(test)]
pub(crate) mod fixture_authority {
    use std::{cell::RefCell, collections::BTreeMap};

    use iroha_data_model::governance::anonymous_ballot::{
        TAIRA_TESTNET_BALLOT_PROFILE_V1, TairaTestnetBallotAuthorityV1,
    };

    use super::{ChainId, NetworkId};

    thread_local! {
        static GRANTED: RefCell<BTreeMap<(String, [u8; 32]), TairaTestnetBallotAuthorityV1>> =
            const { RefCell::new(BTreeMap::new()) };
    }

    /// Treat `(chain_id, network)` as an authorized testnet whose activation is retained.
    pub(crate) fn grant(chain_id: &ChainId, network: NetworkId) -> TairaTestnetBallotAuthorityV1 {
        let authority = TairaTestnetBallotAuthorityV1 {
            profile: TAIRA_TESTNET_BALLOT_PROFILE_V1,
            activation_plan: [0x71; 32],
            owner_authorization: [0x72; 32],
        };
        GRANTED.with_borrow_mut(|granted| {
            granted.insert((chain_id.to_string(), *network.as_bytes()), authority)
        });
        authority
    }

    pub(super) fn granted(
        chain_id: &ChainId,
        network: NetworkId,
    ) -> Option<TairaTestnetBallotAuthorityV1> {
        GRANTED.with_borrow(|granted| {
            granted
                .get(&(chain_id.to_string(), *network.as_bytes()))
                .copied()
        })
    }
}

pub(crate) fn sole_schedule(executable: &Executable) -> Option<&ScheduleTairaKeyedStateV1> {
    let Executable::Instructions(instructions) = executable else {
        return None;
    };
    if instructions.len() != 1 {
        return None;
    }
    instructions[0]
        .as_any()
        .downcast_ref::<ScheduleTairaKeyedStateV1>()
}

/// Authenticate the exact deployment, roster, selection and change set without changing State.
fn validate_boundary(
    certificate: &TairaKeyedStateCertificateV1,
    world: &impl WorldReadOnly,
    chain_id: &ChainId,
    network: NetworkId,
    height: u64,
    now_ms: u64,
    committee: &[PublicKey],
) -> Result<(KeyedStateStep, [u8; 32]), ValidationFail> {
    if !super::taira_activation::is_taira(chain_id, network) {
        return Err(rejected(
            "owner authorization is for this exact Taira network only",
        ));
    }
    validate_context(
        certificate,
        world,
        chain_id,
        network,
        height,
        now_ms,
        committee,
    )
}

fn validate_context(
    certificate: &TairaKeyedStateCertificateV1,
    world: &impl WorldReadOnly,
    chain_id: &ChainId,
    network: NetworkId,
    height: u64,
    now_ms: u64,
    committee: &[PublicKey],
) -> Result<(KeyedStateStep, [u8; 32]), ValidationFail> {
    certificate.verify().map_err(rejected)?;
    let plan = &certificate.plan;
    if &plan.chain_id != chain_id || plan.network_id != network {
        return Err(rejected("chain or network differs"));
    }
    if committee != plan.committee {
        return Err(rejected("the ordered scheduled committee changed"));
    }
    if now_ms == 0 || now_ms > plan.expires_at_unix_ms {
        return Err(rejected("certificate is expired or block time is invalid"));
    }
    if plan.change_set.effective_height < height.saturating_add(plan.notice.blocks) {
        return Err(rejected("the change set takes effect before its notice"));
    }
    // The committed selection alone names the step: the exact Time and Ironwood selection takes
    // the kernel adoption, its successor takes the profile cutover, a keyed selection of Taira's
    // retired host profile takes the host profile cutover, a keyed selection of the profile this
    // release executes takes the Parliament activation, that selection with the family installed
    // takes the restoration of the original host profile, and nothing else takes any of them. A
    // sixth change set therefore has no predecessor here.
    let published = PublishedDefinitions(world.runtime_definitions());
    let (step, exact) = super::keyed_state::taira_next_change_set(
        network,
        world.runtime_selection(),
        &published,
        plan.change_set.effective_height,
        plan.change_set.qualification,
    )
    .map_err(rejected)?;
    // A lapsed attempt selected nothing, so a new certificate may replace its receipt. Every other
    // recorded outcome ends this step's authorization.
    if let Some(retained) = retained_certificate(world, step).map_err(rejected)? {
        let id = retained.plan.change_set.id().map_err(rejected)?;
        let lapsed = world
            .runtime_change_sets()
            .get(&id)
            .is_some_and(|record| matches!(record.status, ChangeSetStatusV1::Lapsed(_)));
        if !lapsed {
            return Err(rejected("this step was already scheduled"));
        }
    }
    if exact != plan.change_set {
        return Err(rejected("change set exceeds the exact authorized scope"));
    }
    Ok((step, plan.id().map_err(rejected)?))
}

/// Queue-only admissibility. A valid certificate permits this exact new envelope to reach the
/// execution boundary; ordinary signature, authority, fees and resource checks still apply.
pub(crate) fn queue_admits(view: &StateView<'_>, signed: &SignedTransaction) -> bool {
    let Some(schedule) = sole_schedule(signed.instructions()) else {
        return false;
    };
    let Some(tip) = view.native_execution_tip() else {
        return false;
    };
    let Some(height) = tip.height().checked_add(1) else {
        return false;
    };
    let Ok(roster) = crate::state::threshold_key_lifecycle_roster_v1(view.world(), height) else {
        return false;
    };
    let committee: Vec<_> = roster
        .iter()
        .map(|peer| peer.public_key().clone())
        .collect();
    validate_boundary(
        &schedule.certificate,
        view.world(),
        &view.chain_id,
        view.network_id,
        height,
        tip.creation_time_ms(),
        &committee,
    )
    .is_ok()
}

/// Admit the exact certified envelope in this signed transaction's rollback-owned overlay.
/// Every other transaction follows its ordinary path unchanged. An invalid certificate stays the
/// unbound envelope it is on a release that kept this payload opaque. This must run before
/// envelope admission; it is explicitly the exceptional kernel boundary, not a dispatch bypass.
pub(crate) fn prepare_signed_boundary(
    state: &mut StateTransaction<'_, '_>,
    signed: &SignedTransaction,
) -> Result<(), ValidationFail> {
    let Some(schedule) = sole_schedule(signed.instructions()) else {
        return Ok(());
    };
    // The second admission call of the same transaction finds the marker in the same overlay.
    if state.taira_keyed_state_entrypoint.is_some() {
        return Ok(());
    }
    let qualification = (|| {
        if crate::executor::root_scope::execution_root_scope(state)?
            != iroha_data_model::block::consensus::SumeragiRootScope::Global
        {
            return Err(rejected(
                "the schedule requires the universal execution root",
            ));
        }
        let roster = state
            .threshold_key_lifecycle_frozen_roster_v1()
            .map_err(rejected)?;
        let committee: Vec<_> = roster
            .iter()
            .map(|peer| peer.public_key().clone())
            .collect();
        validate_boundary(
            &schedule.certificate,
            &*state.world,
            &state.chain_id,
            state.network_id,
            state.block_height(),
            state.block_unix_timestamp_ms(),
            &committee,
        )
    })();
    match qualification {
        Ok(_) if state.is_execution_deferred() => Err(ValidationFail::InternalError(
            "local Taira keyed State boundary did not complete".into(),
        )),
        Ok(admitted) => {
            state.taira_keyed_state_entrypoint = Some(admitted);
            Ok(())
        }
        // Keep the original local-refusal owner in its existing non-wire latch.
        Err(error) if state.is_execution_deferred() => Err(error),
        Err(_) => Ok(()),
    }
}

/// Whether the certified boundary admitted `instruction` in this transaction, in place of the
/// binding no selection gives it.
pub(crate) fn admitted_by_boundary(
    state: &StateTransaction<'_, '_>,
    instruction: &iroha_data_model::isi::InstructionBox,
) -> bool {
    state.taira_keyed_state_entrypoint.is_some()
        && instruction
            .as_any()
            .downcast_ref::<ScheduleTairaKeyedStateV1>()
            .is_some()
}

impl Execute for ScheduleTairaKeyedStateV1 {
    fn execute(
        self,
        authority: &iroha_data_model::account::AccountId,
        state: &mut StateTransaction<'_, '_>,
    ) -> Result<(), InstructionExecutionError> {
        let invalid = |reason: &str| {
            InstructionExecutionError::InvariantViolation(
                format!("Taira keyed State rejected: {reason}").into(),
            )
        };
        let plan = &self.certificate.plan;
        let id = plan.id().map_err(|error| invalid(&error.to_string()))?;
        let Some((step, _)) = state
            .taira_keyed_state_entrypoint
            .filter(|(_, admitted)| *admitted == id)
        else {
            return Err(invalid("schedule requires the exact certified boundary"));
        };
        let now_ms = super::change_set::block_ms(state);
        super::change_set::enact(
            state,
            &iroha_data_model::governance::types::RuntimeUpgradeProposal {
                proposal_operator: authority.clone(),
                action: RuntimeUpgradeActionV1::Schedule(plan.change_set.clone()),
                notice: plan.notice,
                proposed_ms: now_ms,
            },
        )?;
        // Retain the complete certificate as the step's once-only authority receipt, independently
        // of the signed transaction's membership in history.
        let frame = self
            .certificate
            .to_bytes()
            .map_err(|error| invalid(&error.to_string()))?;
        state
            .world
            .smart_contract_state
            .insert(certificate_path(step), frame);
        Ok(())
    }
}

/// Whether `signed` does nothing but attest a change set one of this chain's retained
/// certificates scheduled.
///
/// The universal root's runtime-upgrade lane policy asks for a Parliament module, and this
/// deployment's consensus configuration never named one. Each certificate takes Parliament's
/// place for its own change set, and nothing else: the attestation is still verified against the
/// committee at activation. Without a retained certificate every release refuses the same way.
pub(crate) fn attests_certified_change_set(
    state: &StateTransaction<'_, '_>,
    signed: &SignedTransaction,
) -> bool {
    let Executable::Instructions(instructions) = signed.instructions() else {
        return false;
    };
    if instructions.len() != 1 {
        return false;
    }
    let Some(attest) = instructions[0]
        .as_any()
        .downcast_ref::<AttestRuntimeSupportV1>()
    else {
        return false;
    };
    STEPS.into_iter().any(|step| {
        retained_certificate(&*state.world, step)
            .ok()
            .flatten()
            .and_then(|certificate| certificate.plan.change_set.id().ok())
            .is_some_and(|id| id == attest.attestation.attestation.change_set)
    })
}

/// Test fixtures exercise the same certificate and selection validation on a native synthetic
/// chain. Only the two deployment identity constants differ; no production caller accepts them.
#[cfg(test)]
pub(crate) fn validate_fixture_boundary(
    certificate: &TairaKeyedStateCertificateV1,
    world: &impl WorldReadOnly,
    chain_id: &ChainId,
    network: NetworkId,
    height: u64,
    now_ms: u64,
    committee: &[PublicKey],
) -> Result<(KeyedStateStep, [u8; 32]), ValidationFail> {
    validate_context(
        certificate,
        world,
        chain_id,
        network,
        height,
        now_ms,
        committee,
    )
}

#[cfg(test)]
mod tests;
