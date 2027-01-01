//! SCCP governance through the SORA Parliament (`specs/sccp.md` §4.14.3). Owner: ws33.
//!
//! `ProposeSccpRouteGovernance` → 8-body Parliament → due certificate → atomic enactment. The
//! expected head is scoped per SCCP subject: for a proposal `P` with sorted subjects `S(P)`,
//! `version = 1 + Σ rev(s)` and `head_root = parliament_governance_head_root_v1(&[(s,
//! rev(s))])` ([`subject_heads`]; the Parliament code in `world.rs` wraps it). Attempt creation
//! additionally checks `base_revisions`, every `RegisterRoute` destination word and TON
//! bootstrap freshness through the qualified latency of the entire attempt
//! ([`preflight_attempt`]). Enactment ([`enact`]) applies every action in order and increments
//! `rev(s)` for each subject inside the same effect transaction; any failed precondition fails
//! the whole enactment, which the pipeline records as `ExecutionFailed` with no SCCP change.

#[cfg(test)]
#[path = "governance/anchor_tests.rs"]
mod anchor_tests;
#[cfg(test)]
#[path = "governance/bootstrap_tests.rs"]
mod bootstrap_tests;
#[path = "governance/holds.rs"]
mod holds;
#[cfg(test)]
#[path = "governance/installation_tests.rs"]
mod installation_tests;
#[cfg(test)]
#[path = "governance/reference_fixtures.rs"]
mod reference_fixtures;
#[path = "governance/registration.rs"]
mod registration;

use super::{
    Error, controls, escrow, light_clients,
    recipients::{self, SccpRecipientClassV1},
    registry, store,
};
use crate::state::{StateReadOnly, StateTransaction, WorldReadOnly};
use iroha_data_model::{
    account::AccountId,
    block::consensus::SumeragiRootScope,
    bridge::SccpNetworkV1,
    governance::{
        GovernanceAnchorV1,
        anonymous_ballot::{Digest512, PARLIAMENT_BALLOT_QUALIFICATION_V1, framing::frame_digest},
        types::{ProposalKind, SccpRouteGovernanceProposal},
    },
    parameter::{CustomParameter, sccp_operator},
    sccp::{
        deployment::SccpDeploymentV1,
        events::{SccpEvent, SccpGovernanceEnactedV1, SccpStrandedReleasedV1},
        governance::{
            SccpGovernanceActionV1, SccpGovernanceProposalV1, SccpGovernanceSubjectV1,
            SccpInitializeLightClientActionV1, SccpRegisterRouteActionV1,
            SccpReleaseStrandedActionV1, SccpRouteRevisionActionV1, SccpSwitchRevisionActionV1,
        },
        registry::{SccpRouteActivationV1, SccpRouteRevisionV1},
    },
};
use iroha_sccp::v1::amount::check_lane_amount;

fn refuse(reason: impl core::fmt::Display) -> Error {
    Error::InvariantViolation(format!("SCCP governance: {reason}").into())
}

/// A separate release decision on the original shared-pass accounting (§10.2).
/// TODO: pin the independent review and replay evidence with the qualified ballot it covers.
/// Neither a successfully closed local window nor operator history supplies that evidence.
const RECONCILIATION_REVIEW: Option<(Digest512, &[u8])> = None;

fn reviewed_reconciliation(
    qualification: Option<Digest512>,
    review: Option<(Digest512, &[u8])>,
) -> bool {
    let (Some(ballot), Some((pin, evidence))) = (qualification, review) else {
        return false;
    };
    !evidence.is_empty()
        && frame_digest(b"SCCP/RECONCILIATION/v1", &[ballot.as_bytes(), evidence]) == Ok(pin)
}

/// Only the selected accounting definitions and the original, unrestricted pass can
/// finish quarantined revisions. A review cannot carry across a ballot replacement.
pub(crate) fn sccp_reconciliation_available(
    world: &impl WorldReadOnly,
) -> Result<bool, crate::execution_attempt::ExecutionAttemptError<Error>> {
    use iroha_data_model::isi::{sccp::FundSccpReconciliationV1, wire_id_of};
    static REVIEWED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*REVIEWED.get_or_init(|| {
        reviewed_reconciliation(PARLIAMENT_BALLOT_QUALIFICATION_V1, RECONCILIATION_REVIEW)
    }) {
        return Ok(false);
    }
    let selection = world.runtime_selection();
    Ok(super::risk::selected(selection)
        && super::risk::permits_reconciliation(world)
        && wire_id_of::<FundSccpReconciliationV1>()
            .is_some_and(|wire| super::risk::executable(selection, wire, u64::MAX))
        && super::parliament_iface::shared_pass_active(world)?)
}

/// A stored proposal is data, including after restore. Each Parliament attempt
/// needs current binding authority and a hold covering its entire service bound.
/// The immediate genesis-operator path has no Parliament attempt.
pub(crate) fn require_parliament_attempt(
    state: &mut StateTransaction<'_, '_>,
) -> Result<(), Error> {
    let world = &*state.world;
    if !super::parliament_iface::parliament_binding_ballot_available(world)
        .map_err(|error| state.world.attempt_error_to_instruction_error(error))?
    {
        return Err(Error::InvariantViolation(
            "ParliamentBallotUnavailable".into(),
        ));
    }
    let latency =
        super::parliament_iface::parliament_sccp_attempt_latency_ms(world, state.block_height())
            .map_err(|error| state.world.attempt_error_to_instruction_error(error))?;
    require_attempt_hold(world, latency)
}

fn require_attempt_hold(
    world: &(impl WorldReadOnly + ?Sized),
    latency_ms: Option<u64>,
) -> Result<(), Error> {
    let parameters = store::parameters::get(world)
        .as_ref()
        .ok_or_else(|| refuse("SCCP does not exist on this network"))?;
    if !latency_ms
        .is_some_and(|ms| ms != 0 && ms != u64::MAX && ms <= parameters.fast_pause_hold_ms)
    {
        return Err(refuse(
            "fast pause hold requires a covered, finite Parliament attempt latency",
        ));
    }
    Ok(())
}

/// Return `(version, heads)` of `proposal` against `world`: `heads = [(s, rev(s))]` over the
/// sorted subjects `S(P)` and `version = 1 + Σ rev(s)` (§4.14.3).
///
/// # Errors
///
/// Fails when the version overflows `u64`.
pub fn subject_heads(
    world: &(impl WorldReadOnly + ?Sized),
    proposal: &SccpGovernanceProposalV1,
) -> Result<(u64, Vec<(SccpGovernanceSubjectV1, u64)>), Error> {
    heads_for_subjects(world, proposal.subjects())
}

/// Read revision heads and their checked version for an already ordered subject set.
fn heads_for_subjects(
    world: &(impl WorldReadOnly + ?Sized),
    subjects: impl IntoIterator<Item = SccpGovernanceSubjectV1>,
) -> Result<(u64, Vec<(SccpGovernanceSubjectV1, u64)>), Error> {
    let heads: Vec<_> = subjects
        .into_iter()
        .map(|subject| {
            let revision = store::governance_revision(world, &subject);
            (subject, revision)
        })
        .collect();
    let version = heads
        .iter()
        .try_fold(1_u64, |sum, (_, revision)| sum.checked_add(*revision))
        .ok_or_else(|| refuse("the proposal's head version overflows"))?;
    Ok((version, heads))
}

/// Check a production submission or new Parliament attempt (§4.14.3 steps 1–2).
/// Every retry must still fit inside its original TON signing set's lifetime.
///
/// # Errors
///
/// Fails on a stale proposal, unavailable qualified latency, insufficient signing-set
/// lifetime, invalid TON bootstrap or local verifier refusal.
pub fn preflight_attempt(
    state_transaction: &mut StateTransaction<'_, '_>,
    proposal: &SccpGovernanceProposalV1,
) -> Result<(), Error> {
    preflight_parliament(
        state_transaction,
        proposal,
        super::parliament_iface::release_latency_floor_ms(),
    )
}

fn ton_initializations(
    proposal: &SccpGovernanceProposalV1,
) -> impl Iterator<Item = &SccpInitializeLightClientActionV1> {
    proposal.actions.iter().filter_map(|action| match action {
        SccpGovernanceActionV1::InitializeLightClient(init) if init.network.is_ton() => Some(init),
        _ => None,
    })
}

fn preflight_parliament(
    state_transaction: &mut StateTransaction<'_, '_>,
    proposal: &SccpGovernanceProposalV1,
    latency_ms: Option<u64>,
) -> Result<(), Error> {
    check_preflight(shared_rejection_in(&*state_transaction.world, proposal))?;
    for init in ton_initializations(proposal) {
        let latency = latency_ms
            .filter(|&ms| ms > 0 && ms < u64::MAX)
            .ok_or_else(|| PreflightRejection::TonLatencyUnavailable.error())?;
        let through_ms = state_transaction
            .block_unix_timestamp_ms()
            .checked_add(latency)
            .ok_or_else(|| refuse("TON bootstrap attempt deadline overflows"))?;
        light_clients::preflight_ton_bootstrap(state_transaction, init, through_ms)?;
    }
    Ok(())
}

/// Scalar preflight for the proposals read API. The charged native proof check runs
/// only on submission and attempt creation, with the executing block's time and profiles.
///
/// # Errors
///
/// Fails on stale heads, a reused destination, mixed client changes and progress
/// attestation for one network, or an unavailable TON latency bound.
pub fn preflight_attempt_in(
    world: &(impl WorldReadOnly + ?Sized),
    proposal: &SccpGovernanceProposalV1,
) -> Result<(), Error> {
    check_preflight(preflight_rejection_in(world, proposal))
}

/// Scalar outcome of the shared preflight relation, before diagnostic string construction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PreflightRejection {
    /// The first base revision differs from current committed state.
    Stale {
        subject: SccpGovernanceSubjectV1,
        current: u64,
        base: u64,
    },
    /// A requested deployment word is already registered.
    DestinationUsed,
    /// An attestation would rely on evidence from a client this same proposal changes.
    MixedClientProgress,
    /// No qualified bound covers the proposed TON light-client initialization.
    TonLatencyUnavailable,
}

impl PreflightRejection {
    fn error(self) -> Error {
        match self {
            Self::Stale {
                subject,
                current,
                base,
            } => refuse(format_args!(
                "stale proposal: subject {subject:?} is at revision {current}, not {base}"
            )),
            Self::DestinationUsed => refuse("the destination word is already registered"),
            Self::MixedClientProgress => refuse(
                "attest deployment progress separately from changes to the same light client",
            ),
            Self::TonLatencyUnavailable => {
                refuse("TON bootstrap requires a qualified Parliament attempt latency")
            }
        }
    }
}

fn check_preflight(rejection: Option<PreflightRejection>) -> Result<(), Error> {
    rejection.map_or(Ok(()), |reason| Err(reason.error()))
}

/// Project the scalar preflight checks without allocating a diagnostic on rejection.
pub(super) fn preflight_rejection_in(
    world: &(impl WorldReadOnly + ?Sized),
    proposal: &SccpGovernanceProposalV1,
) -> Option<PreflightRejection> {
    shared_rejection_in(world, proposal).or_else(|| {
        (ton_initializations(proposal).next().is_some()
            && super::parliament_iface::release_latency_floor_ms()
                .is_none_or(|ms| ms == 0 || ms == u64::MAX))
        .then_some(PreflightRejection::TonLatencyUnavailable)
    })
}

/// Each subject revision increments only after the last action. Neither action order
/// may carry an attestation across a client change under the previous revision.
fn mixed_client_progress(proposal: &SccpGovernanceProposalV1) -> Option<PreflightRejection> {
    proposal.actions.iter().find_map(|action| {
        let SccpGovernanceActionV1::AttestSccpDeploymentProgress(progress) = action else {
            return None;
        };
        let client = SccpGovernanceSubjectV1::LightClient(progress.network.source_chain());
        proposal
            .actions
            .iter()
            .any(|a| a.subject() == client)
            .then_some(PreflightRejection::MixedClientProgress)
    })
}

/// Common checks for Parliament and immediate test-network effects.
fn shared_rejection_in(
    world: &(impl WorldReadOnly + ?Sized),
    proposal: &SccpGovernanceProposalV1,
) -> Option<PreflightRejection> {
    for base in &proposal.base_revisions {
        let current = store::governance_revision(world, &base.subject);
        if current != base.revision {
            return Some(PreflightRejection::Stale {
                subject: base.subject,
                current,
                base: base.revision,
            });
        }
    }
    for action in &proposal.actions {
        if let SccpGovernanceActionV1::RegisterRoute(register) = action
            && store::destination_words::contains(world, &register.deployment.destination_word())
        {
            return Some(PreflightRejection::DestinationUsed);
        }
    }
    mixed_client_progress(proposal)
}

fn ensure_word_unused(
    world: &(impl WorldReadOnly + ?Sized),
    deployment: &SccpDeploymentV1,
) -> Result<(), Error> {
    if store::destination_words::contains(world, &deployment.destination_word()) {
        return Err(refuse("the destination word is already registered"));
    }
    Ok(())
}

/// Apply every action of the certified `proposal` in order and increment the revision of each
/// of its subjects (§4.14.3 step 4). Runs inside the isolated effect transaction.
/// The Parliament adapter authenticates the certificate id, effect hash and approving Policy
/// Jury's casting-open `s0` before calling; SCCP consumes no certificate internals.
///
/// # Errors
///
/// Fails on the first action whose precondition does not hold; the caller drops the effect
/// transaction.
pub fn enact(
    state_transaction: &mut StateTransaction<'_, '_>,
    certificate_id: [u8; 32],
    effect_hash: [u8; 32],
    s0: GovernanceAnchorV1,
    proposal: &SccpGovernanceProposalV1,
) -> Result<(), Error> {
    enact_as(
        state_transaction,
        Enactor::Parliament,
        certificate_id,
        effect_hash,
        s0,
        proposal,
    )
}

/// The authority behind one enactment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Enactor {
    /// A due Parliament certificate (§4.14.3). `RegisterRoute` needs the launch gate (§10.2).
    Parliament,
    /// The account fixed by test-network genesis (§4.14.8). Its route registration skips P0.
    Operator,
}

/// Domain tag of the opaque control-cause id of an operator enactment (§4.14.8).
const OPERATOR_ENACTMENT_TAG: &[u8] = b"iroha/sccp/operator-enactment/v1";

fn operator_account(
    stx: &StateTransaction<'_, '_>,
    parameter: &CustomParameter,
) -> Result<AccountId, Error> {
    sccp_operator::account_id(parameter).map_err(|error| {
        stx.world.attempt_error_to_instruction_error(
            crate::execution_attempt::json_decode_attempt_error(error, |error| {
                refuse(format_args!("invalid sccp_test_network_operator: {error}"))
            }),
        )
    })
}

/// Admit the reserved custom parameter once, from an authenticated Global genesis input.
pub(crate) fn admit_test_network_operator(
    stx: &StateTransaction<'_, '_>,
    parameter: &CustomParameter,
) -> Result<(), Error> {
    if stx
        .genesis_execution_scope
        .as_ref()
        .and_then(|scope| scope.for_transaction(stx))
        != Some(SumeragiRootScope::Global)
        || stx
            .world
            .parameters
            .get()
            .custom()
            .contains_key(parameter.id())
    {
        return Err(refuse(
            "sccp_test_network_operator can only be set once in authenticated Global genesis",
        ));
    }
    operator_account(stx, parameter)?;
    Ok(())
}

/// Whether the initialized network's signed genesis selected this authority (§4.14.8).
pub(crate) fn is_test_network_operator(
    stx: &StateTransaction<'_, '_>,
    authority: &AccountId,
) -> Result<bool, Error> {
    if store::parameters::get(&*stx.world).is_none() {
        return Ok(false);
    }
    let Some(parameter) = stx
        .world
        .parameters
        .get()
        .custom()
        .get(sccp_operator::parameter_id())
    else {
        return Ok(false);
    };
    Ok(operator_account(stx, parameter)? == *authority)
}

/// Enact the test-network operator's `ProposeSccpRouteGovernance` at once (§4.14.8).
///
/// The caller has established that `authority` is the genesis-fixed test-network operator
/// ([`is_test_network_operator`]). The proposal passes the same static validation and
/// revision and destination checks. With no Parliament attempt to wait for, the full
/// bootstrap is checked at this block's time through the same effect as a
/// certificate, anchored after every earlier position of the current block. No Parliament
/// proposal is recorded.
///
/// # Errors
///
/// Fails without any SCCP change when the proposal is invalid or stale, or any action's
/// precondition does not hold.
pub(in crate::smartcontracts::isi) fn enact_as_operator(
    state_transaction: &mut StateTransaction<'_, '_>,
    authority: &iroha_data_model::account::AccountId,
    proposal: &SccpGovernanceProposalV1,
) -> Result<(), Error> {
    use sha2::{Digest as _, Sha256};

    proposal
        .validate_static(state_transaction.network_id())
        .map_err(|error| refuse(format_args!("invalid proposal: {error}")))?;
    check_preflight(shared_rejection_in(&*state_transaction.world, proposal))?;
    let proposal_id = proposal_fingerprint(proposal);
    // The operator's anchor follows every earlier position of this block, so an operator lift
    // clears every fast pause enacted before it, as a later Parliament ballot would.
    let s0 = GovernanceAnchorV1 {
        height: state_transaction._curr_block.height().get(),
        position: u32::MAX,
        timestamp_ms: state_transaction.block_unix_timestamp_ms(),
    };
    let certificate_id: [u8; 32] = Sha256::new()
        .chain_update(OPERATOR_ENACTMENT_TAG)
        .chain_update(norito::codec::Encode::encode(authority))
        .chain_update(s0.height.to_be_bytes())
        .chain_update(proposal_id)
        .finalize()
        .into();
    enact_as(
        state_transaction,
        Enactor::Operator,
        certificate_id,
        proposal_id,
        s0,
        proposal,
    )
}

fn proposal_fingerprint(proposal: &SccpGovernanceProposalV1) -> [u8; 32] {
    ProposalKind::SccpRouteGovernance(SccpRouteGovernanceProposal {
        proposal: Box::new(proposal.clone()),
    })
    .fingerprint()
}

fn enact_as(
    state_transaction: &mut StateTransaction<'_, '_>,
    enactor: Enactor,
    certificate_id: [u8; 32],
    effect_hash: [u8; 32],
    s0: GovernanceAnchorV1,
    proposal: &SccpGovernanceProposalV1,
) -> Result<(), Error> {
    if proposal.network_id != *state_transaction.network_id() {
        return Err(refuse("the proposal belongs to a different NetworkId"));
    }
    if store::parameters::get(&*state_transaction.world).is_none() {
        return Err(refuse("SCCP does not exist on this network"));
    }
    check_preflight(mixed_client_progress(proposal))?;
    let proposal_id = proposal_fingerprint(proposal);
    #[cfg(all(test, sumeragi_core_mutation = "HC237"))]
    let certificate_id = {
        let _ = certificate_id;
        proposal_id
    };
    let cause = controls::ControlCauseV1::from_parliament(certificate_id, effect_hash)?;
    #[cfg(all(test, sumeragi_core_mutation = "HC401"))]
    let s0 = {
        let _ = s0;
        GovernanceAnchorV1 {
            height: 0,
            position: 0,
            timestamp_ms: 0,
        }
    };
    // `ReleaseStranded` moves escrow value; every enactment must stay a balanced entry (§4.15).
    let guard = super::conservation::ValueGuard::capture(&*state_transaction.world)?;
    for (index, action) in proposal.actions.iter().enumerate() {
        apply_action(state_transaction, enactor, action, proposal_id, cause, s0)
            .map_err(|error| refuse(format_args!("action {index}: {error}")))?;
    }
    guard.verify(&*state_transaction.world)?;
    let subjects = proposal.subjects();
    for subject in &subjects {
        let next = store::governance_revision(&*state_transaction.world, subject)
            .checked_add(1)
            .ok_or_else(|| refuse("a subject revision overflows"))?;
        store::set_governance_revision(state_transaction, *subject, next);
    }
    state_transaction
        .world
        .emit_events(Some(SccpEvent::GovernanceEnacted(
            SccpGovernanceEnactedV1 {
                proposal_id,
                subjects,
            },
        )));
    Ok(())
}

fn apply_action(
    state_transaction: &mut StateTransaction<'_, '_>,
    enactor: Enactor,
    action: &SccpGovernanceActionV1,
    proposal_id: [u8; 32],
    cause: controls::ControlCauseV1,
    s0: GovernanceAnchorV1,
) -> Result<(), Error> {
    match action {
        SccpGovernanceActionV1::RegisterRoute(register) => {
            register_route(state_transaction, enactor, register)
        }
        SccpGovernanceActionV1::AttestSccpDeploymentProgress(action) => {
            holds::attest(state_transaction, action)
        }
        SccpGovernanceActionV1::QuarantineSccpRevision(action) => {
            holds::quarantine(state_transaction, *action, cause)
        }
        SccpGovernanceActionV1::OpenSccpReconciliation(action) => super::reconciliation::open(
            state_transaction,
            action.network,
            action.revision,
            action.window_ms,
        ),
        SccpGovernanceActionV1::ActivateRevision(action) => {
            activate_revision(state_transaction, *action)
        }
        SccpGovernanceActionV1::SwitchRevision(action) => {
            switch_revision(state_transaction, action)
        }
        SccpGovernanceActionV1::DeactivateOutbound(action) => registry::set_activation(
            state_transaction,
            action.network,
            action.revision,
            SccpRouteActivationV1::InboundOnly,
        ),
        SccpGovernanceActionV1::RetireRevision(action) => {
            retire_revision(state_transaction, *action)
        }
        SccpGovernanceActionV1::RemoveStaged(action) => remove_staged(state_transaction, *action),
        SccpGovernanceActionV1::ReleaseStranded(action) => {
            release_stranded(state_transaction, action, proposal_id)
        }
        SccpGovernanceActionV1::SetTairaPaused(action) => {
            if !action.paused {
                super::fast_pause::lift(
                    state_transaction,
                    action.network,
                    iroha_data_model::sccp::events::SccpFastPausePartV1::Taira,
                    s0,
                )?;
            }
            set_taira_paused(state_transaction, action.network, action.paused)
        }
        SccpGovernanceActionV1::SetDestinationPaused(action) => {
            let Some(mut route) =
                store::routes::get(&*state_transaction.world, &action.network).cloned()
            else {
                return Ok(());
            };
            // A revision retired or removed since the proposal has nothing left to mint.
            if let Some(revision) = route
                .revisions
                .get_mut(&action.revision)
                .filter(|revision| revision.activation != SccpRouteActivationV1::Retired)
            {
                // The caller writes only its own Parliament flag. record_control snapshots
                // the complete post-update state inside this same isolated effect transaction.
                if !action.paused {
                    super::fast_pause::lift(
                        state_transaction,
                        action.network,
                        iroha_data_model::sccp::events::SccpFastPausePartV1::Destination {
                            revision: action.revision,
                        },
                        s0,
                    )?;
                }
                revision.destination_paused = action.paused;
                store::routes::insert(state_transaction, action.network, route)?;
                controls::record_control(
                    state_transaction,
                    action.network,
                    action.revision,
                    cause,
                )?;
            }
            Ok(())
        }
        SccpGovernanceActionV1::InitializeLightClient(action) => {
            light_clients::initialize(state_transaction, action, proposal_id)
        }
        SccpGovernanceActionV1::InstallTrustedCheckpoint(action) => {
            light_clients::install_checkpoint(state_transaction, action, proposal_id)
        }
        SccpGovernanceActionV1::FreezeLightClient(action) => {
            light_clients::freeze(state_transaction, action, proposal_id)
        }
        SccpGovernanceActionV1::SetFastPauseSuspended(action) => {
            super::fast_pause::suspend(state_transaction, action.network, action.duration_ms)
        }
        SccpGovernanceActionV1::SetParameters(action) => {
            super::init::check_parameters(state_transaction, &action.next)
                .map_err(|error| refuse(format_args!("parameters: {error}")))?;
            store::parameters::set(state_transaction, Some(action.next));
            Ok(())
        }
        SccpGovernanceActionV1::ActivateLightClientProfile(action) => {
            light_clients::activate_profile(state_transaction, action, proposal_id)
        }
    }
}

fn register_route(
    state_transaction: &mut StateTransaction<'_, '_>,
    enactor: Enactor,
    register: &SccpRegisterRouteActionV1,
) -> Result<(), Error> {
    let network = register.network;
    let world = &*state_transaction.world;
    store::parameters::get(world)
        .as_ref()
        .ok_or_else(|| refuse("SCCP does not exist on this network"))?;
    let route = store::routes::get(world, &network)
        .ok_or_else(|| refuse(format_args!("no route to {}", network.profile_key())))?;
    // `latest` is the highest revision ever registered, removed ones included: the never-freed
    // destination words remember them. A number is never reused, so no per-revision record
    // (reconciliation window, control, pending count) left by a removed revision can price or
    // shadow a new deployment.
    let latest = store::destination_words::iter(world)
        .filter(|(_, (word_network, _))| *word_network == network)
        .map(|(_, (_, revision))| *revision)
        .fold(route.latest_revision(), u32::max);
    let expected_revision = latest
        .checked_add(1)
        .ok_or_else(|| refuse("the revision counter is exhausted"))?;
    if register.revision != expected_revision {
        return Err(refuse(format_args!(
            "revision {} is not the next revision {expected_revision}",
            register.revision
        )));
    }
    if !register.deployment.fits_network(network) {
        return Err(refuse("the deployment does not fit the network"));
    }
    let cap = register.max_wrapped_supply;
    if check_lane_amount(cap, SccpNetworkV1::SoraTaira, network).is_err() {
        return Err(refuse(format_args!("supply cap {cap} is out of bounds")));
    }
    ensure_word_unused(world, &register.deployment)?;
    registration::validate_available(state_transaction, register)?;
    let gates = if enactor == Enactor::Parliament {
        let refusal = |error| {
            state_transaction
                .world
                .attempt_error_to_instruction_error(error)
        };
        (
            super::parliament_iface::parliament_binding_ballot_available(world).map_err(refusal)?,
            sccp_reconciliation_available(world).map_err(refusal)?,
            super::parliament_iface::parliament_sccp_attempt_latency_ms(
                world,
                state_transaction.block_height(),
            )
            .map_err(refusal)?,
        )
    } else {
        (false, false, None)
    };
    // Only module unit tests can exercise installation before the owners open P0.
    #[cfg(test)]
    let gates = tests::LAUNCH_GATES.with(|override_| override_.get().unwrap_or(gates));
    // A test-network operator's enactment is the one installation path that does not wait for
    // the Parliament launch gate (§4.14.8); only a genesis-selected operator can use it.
    if !(cfg!(all(test, sumeragi_core_mutation = "HC400"))
        || enactor == Enactor::Operator
        || gates.0 && gates.1)
    {
        return Err(refuse(
            "RegisterRoute launch/reconciliation authority is unavailable",
        ));
    }
    if enactor == Enactor::Parliament {
        // Eligibility can change between the attempt and this isolated effect.
        require_attempt_hold(world, gates.2)?;
    }
    escrow::ensure_route_asset(world, network)?;
    let revision = SccpRouteRevisionV1::staged(
        register.revision,
        register.deployment,
        register.initial_committee,
        register.max_wrapped_supply,
        state_transaction._curr_block.height().get(),
    );
    let destination_word = revision.destination_word;
    let mut route = route.clone();
    route.revisions.insert(register.revision, revision);
    store::routes::insert(state_transaction, network, route)?;
    super::generations::reopen_destinations(
        state_transaction,
        register.initial_committee.generation,
    )?;
    store::destination_words::insert(
        state_transaction,
        destination_word,
        (network, register.revision),
    )?;
    registry::emit_activation_changed(
        state_transaction,
        network,
        register.revision,
        None,
        Some(SccpRouteActivationV1::Staged),
    );
    Ok(())
}

fn revision_activation(
    world: &(impl WorldReadOnly + ?Sized),
    network: SccpNetworkV1,
    revision: u32,
) -> Result<SccpRouteActivationV1, Error> {
    store::routes::get(world, &network)
        .and_then(|route| route.revisions.get(&revision))
        .map(|record| record.activation)
        .ok_or_else(|| refuse(format_args!("revision {revision} does not exist")))
}

fn activate_revision(
    state_transaction: &mut StateTransaction<'_, '_>,
    action: SccpRouteRevisionActionV1,
) -> Result<(), Error> {
    let world = &*state_transaction.world;
    if revision_activation(world, action.network, action.revision)? != SccpRouteActivationV1::Staged
    {
        return Err(refuse(format_args!(
            "revision {} is not Staged",
            action.revision
        )));
    }
    super::risk::check_new_exposure(state_transaction, action.network, action.revision)?;
    registry::set_activation(
        state_transaction,
        action.network,
        action.revision,
        SccpRouteActivationV1::Bidirectional,
    )
}

fn switch_revision(
    state_transaction: &mut StateTransaction<'_, '_>,
    action: &SccpSwitchRevisionActionV1,
) -> Result<(), Error> {
    if revision_activation(&*state_transaction.world, action.network, action.to)?
        != SccpRouteActivationV1::Staged
    {
        return Err(refuse(format_args!("revision {} is not Staged", action.to)));
    }
    super::risk::check_new_exposure(state_transaction, action.network, action.to)?;
    registry::set_activation(
        state_transaction,
        action.network,
        action.from,
        SccpRouteActivationV1::InboundOnly,
    )?;
    registry::set_activation(
        state_transaction,
        action.network,
        action.to,
        SccpRouteActivationV1::Bidirectional,
    )
}

fn retire_revision(
    state_transaction: &mut StateTransaction<'_, '_>,
    action: SccpRouteRevisionActionV1,
) -> Result<(), Error> {
    let world = &*state_transaction.world;
    let record = store::routes::get(world, &action.network)
        .and_then(|route| route.revisions.get(&action.revision))
        .ok_or_else(|| refuse(format_args!("revision {} does not exist", action.revision)))?;
    if !cfg!(all(test, sumeragi_core_mutation = "HC288"))
        && record.quarantine.is_some()
        && !super::reconciliation::is_reconciled(world, action.network, action.revision)
    {
        return Err(refuse(
            "quarantined revision must be reconciled before retirement",
        ));
    }
    let liability = record.liability;
    if liability != 0 {
        return Err(refuse(format_args!(
            "revision {} still has liability {liability}",
            action.revision
        )));
    }
    let key = (action.network, action.revision);
    if store::pending_count(world, &key) != (0, 0)
        || super::risk::get(world, key).pending_inbound_amount != 0
        || super::reconciliation_store::pending_refunds(world, &key) != 0
    {
        return Err(refuse(format_args!(
            "revision {} has pending settlements",
            action.revision
        )));
    }
    registry::set_activation(
        state_transaction,
        action.network,
        action.revision,
        SccpRouteActivationV1::Retired,
    )
}

fn remove_staged(
    state_transaction: &mut StateTransaction<'_, '_>,
    action: SccpRouteRevisionActionV1,
) -> Result<(), Error> {
    let mut route = store::routes::get(&*state_transaction.world, &action.network)
        .cloned()
        .ok_or_else(|| refuse(format_args!("no route to {}", action.network.profile_key())))?;
    let removable = route.revisions.get(&action.revision).is_some_and(|record| {
        record.activation == SccpRouteActivationV1::Staged
            && !record.ever_activated
            && record.liability == 0
    });
    if !removable {
        return Err(refuse(format_args!(
            "revision {} is not a never-activated Staged revision",
            action.revision
        )));
    }
    // A quarantine and its reconciliation window never end (§4.10): removing the revision
    // would orphan the window, whose block-start close needs the revision's liability.
    if route
        .revisions
        .get(&action.revision)
        .is_some_and(|record| record.quarantine.is_some())
        || super::reconciliation_store::get(
            &*state_transaction.world,
            &(action.network, action.revision),
        )
        .is_some()
    {
        return Err(refuse(format_args!(
            "revision {} is quarantined or has a reconciliation window",
            action.revision
        )));
    }
    // A staged deployment can already have installation evidence. Refuse to
    // orphan obligations and remove only its unspent, unactivated proof row.
    let key = (action.network, action.revision);
    let observation = super::risk::get(&*state_transaction.world, key);
    if observation != Default::default() {
        super::risk::require_selected(&*state_transaction.world)?;
        if observation.pending_inbound_amount != 0 || observation.proof_window.is_some() {
            return Err(refuse("staged revision retains SCCP obligations"));
        }
        state_transaction
            .world
            .sccp_risk
            .remove(iroha_data_model::sccp::risk::risk_key(
                action.network,
                action.revision,
            ));
    }
    // The destination word stays reserved forever.
    route.revisions.remove(&action.revision);
    store::routes::insert(state_transaction, action.network, route)?;
    registry::emit_activation_changed(
        state_transaction,
        action.network,
        action.revision,
        Some(SccpRouteActivationV1::Staged),
        None,
    );
    Ok(())
}

fn release_stranded(
    state_transaction: &mut StateTransaction<'_, '_>,
    action: &SccpReleaseStrandedActionV1,
    proposal_id: [u8; 32],
) -> Result<(), Error> {
    let network = action.network;
    let mut route = store::routes::get(&*state_transaction.world, &network)
        .cloned()
        .ok_or_else(|| refuse(format_args!("no route to {}", network.profile_key())))?;
    route.stranded = route
        .stranded
        .checked_sub(action.amount)
        .ok_or_else(|| refuse(format_args!("only {} is stranded", route.stranded)))?;
    let registered =
        match recipients::classify_account(state_transaction, action.recipient.clone())? {
            SccpRecipientClassV1::Creditable { registered, .. } => registered,
            SccpRecipientClassV1::Uncreditable { .. } | SccpRecipientClassV1::Undecodable => {
                return Err(refuse("the recipient cannot be credited"));
            }
        };
    if !registered {
        recipients::register_recipient(state_transaction, &action.recipient, network, None)?;
    }
    escrow::release(
        state_transaction,
        network,
        &action.recipient,
        action.amount,
        proposal_id,
    )?;
    store::routes::insert(state_transaction, network, route)?;
    state_transaction
        .world
        .emit_events(Some(SccpEvent::StrandedReleased(SccpStrandedReleasedV1 {
            network,
            recipient: action.recipient.clone(),
            amount: action.amount,
            memo: action.memo.clone(),
            proposal_id,
        })));
    Ok(())
}

/// Apply `SetTairaPaused` with "ensure" semantics: it never fails (§4.14.3). Resuming a
/// revision whose destination froze during the pause drains it, because nothing can be sent
/// there any more (§4.14.2).
fn set_taira_paused(
    state_transaction: &mut StateTransaction<'_, '_>,
    network: SccpNetworkV1,
    paused: bool,
) -> Result<(), Error> {
    let from = if paused {
        SccpRouteActivationV1::Bidirectional
    } else {
        SccpRouteActivationV1::Paused
    };
    let revision = store::routes::get(&*state_transaction.world, &network).and_then(|route| {
        route
            .revisions
            .values()
            .find(|record| record.activation == from)
            .map(|record| (record.revision, record.destination_frozen))
    });
    if let Some((revision, frozen)) = revision {
        let to = match (paused, frozen) {
            (true, _) => SccpRouteActivationV1::Paused,
            (false, true) => SccpRouteActivationV1::InboundOnly,
            (false, false) => SccpRouteActivationV1::Bidirectional,
        };
        registry::set_activation(state_transaction, network, revision, to)?;
    }
    Ok(())
}

#[cfg(test)]
pub(crate) use registration::reference_pin_rows;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::smartcontracts::isi::sccp::test_support::{
        blank_state, header, initialize_route_escrows, sample_generation_at, sample_pin,
        sample_proposal,
    };
    use iroha_data_model::sccp::{
        deployment::{SccpEvmDeploymentV1, SccpTonCodeRefV1, SccpTonDeploymentV1},
        governance::{
            SccpSetDestinationPausedActionV1, SccpSetParametersActionV1, SccpSetTairaPausedActionV1,
        },
        params::SccpParametersV1,
        registry::SccpRouteRevisionV1,
    };

    const S0: GovernanceAnchorV1 = GovernanceAnchorV1 {
        height: 1,
        position: 0,
        timestamp_ms: 1,
    };

    type LaunchInputs = (bool, bool, Option<u64>);

    thread_local! {
        pub(super) static LAUNCH_GATES: std::cell::Cell<Option<LaunchInputs>> = const { std::cell::Cell::new(None) };
    }

    /// Exercise either gate at the inclusive hold boundary.
    pub(super) fn with_launch_gates<R>(gates: (bool, bool), run: impl FnOnce() -> R) -> R {
        let latency = SccpParametersV1::taira_default().fast_pause_hold_ms;
        with_launch_inputs((gates.0, gates.1, Some(latency)), run)
    }

    /// Supply both predicates and the independent service bound on this test's thread.
    pub(super) fn with_launch_inputs<R>(gates: LaunchInputs, run: impl FnOnce() -> R) -> R {
        struct Restore(Option<LaunchInputs>);
        impl Drop for Restore {
            fn drop(&mut self) {
                LAUNCH_GATES.with(|slot| slot.set(self.0));
            }
        }
        let _restore = Restore(LAUNCH_GATES.with(|slot| slot.replace(Some(gates))));
        run()
    }

    const NETWORK: SccpNetworkV1 = SccpNetworkV1::EthereumMainnet;

    fn proposal(
        network_id: iroha_data_model::NetworkId,
        base: Vec<(SccpGovernanceSubjectV1, u64)>,
        actions: Vec<SccpGovernanceActionV1>,
    ) -> SccpGovernanceProposalV1 {
        SccpGovernanceProposalV1 {
            network_id,
            base_revisions: base.into_iter().map(Into::into).collect(),
            actions,
        }
    }

    fn evm(seed: u8) -> SccpDeploymentV1 {
        SccpDeploymentV1::Evm(SccpEvmDeploymentV1 {
            address: [seed; 20],
            runtime_code_hash: [seed; 32],
        })
    }

    fn register(revision: u32, seed: u8) -> SccpGovernanceActionV1 {
        SccpGovernanceActionV1::RegisterRoute(SccpRegisterRouteActionV1 {
            network: NETWORK,
            revision,
            deployment: evm(seed),
            initial_committee: sample_pin(&sample_generation_at(1, 1)),
            max_wrapped_supply: 1_000_000_000_000,
        })
    }

    /// Initialize SCCP with generation 1 current.
    fn setup(stx: &mut StateTransaction<'_, '_>) {
        store::parameters::set(stx, Some(SccpParametersV1::taira_default()));
        crate::smartcontracts::isi::sccp::test_support::install_generation(
            stx,
            1,
            &(sample_generation_at(1, 1)),
        )
        .expect("generation");
        store::committee_current::set(stx, 1);
    }

    /// Existing-state fixture for lifecycle tests, not evidence of successful registration.
    /// `RegisterRoute` still requires the original identity and all launch/forgery authority.
    fn existing_staged(stx: &mut StateTransaction<'_, '_>, revision: u32, seed: u8) {
        let mut route = store::routes::get(&*stx.world, &NETWORK)
            .cloned()
            .expect("route");
        let deployment = evm(seed);
        route.revisions.insert(
            revision,
            SccpRouteRevisionV1::staged(
                revision,
                deployment,
                sample_pin(store::committee_generations::get(&*stx.world, &1).expect("generation")),
                1_000_000_000_000,
                1,
            ),
        );
        store::routes::insert(stx, NETWORK, route).expect("existing revision");
        store::destination_words::insert(stx, deployment.destination_word(), (NETWORK, revision))
            .expect("existing destination");
    }

    #[test]
    fn a_solana_route_cannot_be_registered_before_its_first_profile() {
        let state = blank_state();
        initialize_route_escrows(&state);
        let mut block = state.block(header(5));
        let mut stx = block.transaction();
        setup(&mut stx);
        let network = SccpNetworkV1::SolanaMainnet;
        let deployment =
            SccpDeploymentV1::Solana(iroha_data_model::sccp::deployment::SccpSolanaDeploymentV1 {
                program: [1; 32],
                route: [2; 32],
                program_hash: [3; 32],
            });
        let proposal = proposal(
            stx.network_id,
            Vec::new(),
            vec![SccpGovernanceActionV1::RegisterRoute(
                SccpRegisterRouteActionV1 {
                    network,
                    revision: 1,
                    deployment,
                    initial_committee: sample_pin(&sample_generation_at(1, 1)),
                    max_wrapped_supply: 1_000_000_000_000,
                },
            )],
        );
        // Open launch gates do not help: only the network's first profile creates the route.
        let error = with_launch_gates((true, true), || {
            enact(&mut stx, [0x43; 32], [0x45; 32], S0, &proposal)
        })
        .expect_err("no route");
        assert!(
            error.to_string().contains("no route to solana-mainnet"),
            "{error}"
        );
        assert!(!store::routes::contains(&*stx.world, &network));
        assert!(!store::destination_words::contains(
            &*stx.world,
            &deployment.destination_word()
        ));
    }

    #[test]
    fn register_route_refuses_without_authenticated_native_committee_pin() {
        let state = blank_state();
        initialize_route_escrows(&state);
        let mut block = state.block(header(5));
        let mut stx = block.transaction();
        setup(&mut stx);
        let code = SccpTonCodeRefV1 {
            hash: [5; 32],
            depth: 0,
        };
        for (network, deployment) in [
            (NETWORK, evm(7)),
            (
                SccpNetworkV1::TonMainnet,
                SccpDeploymentV1::Ton(SccpTonDeploymentV1 {
                    master_account: [9; 32],
                    minter_code: code,
                    wallet_code: code,
                    bucket_code: code,
                }),
            ),
        ] {
            let before = store::routes::get(&*stx.world, &network)
                .cloned()
                .expect("route");
            let proposal = proposal(
                stx.network_id,
                Vec::new(),
                vec![SccpGovernanceActionV1::RegisterRoute(
                    SccpRegisterRouteActionV1 {
                        network,
                        revision: 1,
                        deployment,
                        initial_committee: sample_pin(&sample_generation_at(1, 1)),
                        max_wrapped_supply: 1_000_000_000_000,
                    },
                )],
            );
            let error = enact(&mut stx, [0x43; 32], [0x45; 32], S0, &proposal)
                .expect_err("no original authority for the supplied native pin");
            assert!(
                error
                    .to_string()
                    .contains("original committed execution tip is absent"),
                "{error}"
            );
            assert_eq!(store::routes::get(&*stx.world, &network), Some(&before));
            assert!(!store::destination_words::contains(
                &*stx.world,
                &deployment.destination_word()
            ));
            assert_eq!(
                store::governance_revision(&*stx.world, &SccpGovernanceSubjectV1::Route(network)),
                0
            );
        }
    }

    fn activation(stx: &StateTransaction<'_, '_>, revision: u32) -> Option<SccpRouteActivationV1> {
        store::routes::get(&*stx.world, &NETWORK)
            .and_then(|route| route.revisions.get(&revision))
            .map(|record| record.activation)
    }

    #[test]
    fn heads_are_scoped_per_subject() {
        let state = blank_state();
        let mut block = state.block(header(2));
        let mut stx = block.transaction();
        let id = stx.network_id;
        let route = SccpGovernanceSubjectV1::Route(NETWORK);
        let pause = proposal(
            id,
            vec![],
            vec![
                register(1, 7),
                SccpGovernanceActionV1::SetParameters(SccpSetParametersActionV1 {
                    next: SccpParametersV1::taira_default(),
                }),
            ],
        );
        let (version, heads) = subject_heads(&*stx.world, &pause).expect("heads");
        assert_eq!(version, 1);
        assert_eq!(
            heads,
            vec![
                (SccpGovernanceSubjectV1::Route(NETWORK), 0),
                (SccpGovernanceSubjectV1::Parameters, 0),
            ]
        );
        store::set_governance_revision(&mut stx, route, 3);
        store::set_governance_revision(&mut stx, SccpGovernanceSubjectV1::Parameters, 2);
        assert_eq!(subject_heads(&*stx.world, &pause).expect("heads").0, 6);
    }

    #[test]
    fn stale_base_revisions_and_taken_words_refuse_attempts() {
        let state = blank_state();
        initialize_route_escrows(&state);
        let mut block = state.block(header(2));
        let mut stx = block.transaction();
        let id = stx.network_id;
        setup(&mut stx);
        let route = SccpGovernanceSubjectV1::Route(NETWORK);
        let fresh = proposal(id, vec![(route, 0)], vec![register(1, 7)]);
        assert_eq!(preflight_rejection_in(stx.world(), &fresh), None);
        preflight_attempt(&mut stx, &fresh).expect("fresh");
        store::destination_words::insert(&mut stx, evm(7).destination_word(), (NETWORK, 9))
            .expect("word");
        preflight_attempt(&mut stx, &fresh).expect_err("word taken");
        assert_eq!(
            preflight_rejection_in(stx.world(), &fresh),
            Some(PreflightRejection::DestinationUsed)
        );
        let other = proposal(id, vec![(route, 0)], vec![register(1, 8)]);
        store::set_governance_revision(&mut stx, route, 1);
        assert_eq!(
            preflight_rejection_in(stx.world(), &fresh),
            Some(PreflightRejection::Stale {
                subject: route,
                current: 1,
                base: 0,
            }),
            "stale revision is reported before a reused destination word"
        );
        let error = preflight_attempt(&mut stx, &other).expect_err("stale");
        assert!(error.to_string().contains("stale"), "{error}");
    }

    #[test]
    fn existing_revision_activation_pause_and_subject_counts_follow_their_rules() {
        let state = blank_state();
        initialize_route_escrows(&state);
        let mut block = state.block(header(5));
        let mut stx = block.transaction();
        let id = stx.network_id;
        setup(&mut stx);
        let route = SccpGovernanceSubjectV1::Route(NETWORK);
        let control = SccpGovernanceSubjectV1::RouteControl(NETWORK);
        existing_staged(&mut stx, 1, 7);
        store::set_governance_revision(&mut stx, route, 1);
        assert_eq!(activation(&stx, 1), Some(SccpRouteActivationV1::Staged));
        assert_eq!(store::governance_revision(&*stx.world, &route), 1);
        assert_eq!(
            store::destination_words::get(&*stx.world, &evm(7).destination_word()),
            Some(&(NETWORK, 1))
        );
        let staged = store::routes::get(&*stx.world, &NETWORK)
            .and_then(|route| route.revisions.get(&1))
            .expect("revision");
        assert_eq!(staged.deployment, evm(7));
        assert_eq!(staged.destination_word, evm(7).destination_word());

        // Activation needs a usable light client; the failure leaves the caller to drop the
        // effect transaction.
        let activate = proposal(
            id,
            vec![(route, 1)],
            vec![SccpGovernanceActionV1::ActivateRevision(
                SccpRouteRevisionActionV1 {
                    network: NETWORK,
                    revision: 1,
                },
            )],
        );
        let error =
            enact(&mut stx, [0x43; 32], [0x45; 32], S0, &activate).expect_err("no light client");
        assert!(error.to_string().contains("light client"), "{error}");

        // Force the revision live to exercise the pause pair.
        registry::set_activation(&mut stx, NETWORK, 1, SccpRouteActivationV1::Bidirectional)
            .expect("live");
        let pause = proposal(
            id,
            vec![(route, 1), (control, 0)],
            vec![
                SccpGovernanceActionV1::SetTairaPaused(SccpSetTairaPausedActionV1 {
                    network: NETWORK,
                    paused: true,
                }),
                SccpGovernanceActionV1::SetDestinationPaused(SccpSetDestinationPausedActionV1 {
                    network: NETWORK,
                    revision: 1,
                    paused: true,
                }),
            ],
        );
        enact(&mut stx, [0x43; 32], [0x45; 32], S0, &pause).expect("pause");
        assert_eq!(activation(&stx, 1), Some(SccpRouteActivationV1::Paused));
        assert!(registry::destination_paused(&*stx.world, NETWORK, 1));
        assert_eq!(store::governance_revision(&*stx.world, &route), 2);
        assert_eq!(store::governance_revision(&*stx.world, &control), 1);
        assert_eq!(store::control_messages::len(&*stx.world), 1);
        // Ensure semantics: pausing again changes nothing and never fails.
        set_taira_paused(&mut stx, NETWORK, true).expect("ensure");
        assert_eq!(activation(&stx, 1), Some(SccpRouteActivationV1::Paused));
        set_taira_paused(&mut stx, NETWORK, false).expect("resume");
        assert_eq!(
            activation(&stx, 1),
            Some(SccpRouteActivationV1::Bidirectional)
        );
        // Anyone can prove a frozen void. It must not lift the pause, and once Parliament
        // does, the frozen deployment only drains.
        let mut frozen = store::routes::get(&*stx.world, &NETWORK).unwrap().clone();
        frozen.revisions.get_mut(&1).unwrap().activation = SccpRouteActivationV1::Paused;
        let open = store::routes::insert(&mut stx, NETWORK, frozen)
            .expect("paused")
            .expect("route");
        registry::apply_frozen_void(&mut stx, NETWORK, 1).expect("frozen void");
        assert_eq!(activation(&stx, 1), Some(SccpRouteActivationV1::Paused));
        set_taira_paused(&mut stx, NETWORK, true).expect("ensure");
        assert_eq!(activation(&stx, 1), Some(SccpRouteActivationV1::Paused));
        set_taira_paused(&mut stx, NETWORK, false).expect("resume");
        assert_eq!(
            activation(&stx, 1),
            Some(SccpRouteActivationV1::InboundOnly)
        );
        store::routes::insert(&mut stx, NETWORK, open).expect("undo the freeze");

        let error = enact(
            &mut stx,
            [0x43; 32],
            [0x45; 32],
            S0,
            &proposal(id, vec![(route, 2)], vec![register(5, 9)]),
        )
        .expect_err("revision gap");
        assert!(error.to_string().contains("next revision"), "{error}");
    }

    #[test]
    fn retirement_removal_and_switching_follow_their_rules() {
        let state = blank_state();
        crate::runtime::activate_additions_for_testing(&state.world, "iroha.sccp.risk.v1").unwrap();
        initialize_route_escrows(&state);
        let mut block = state.block(header(5));
        let mut stx = block.transaction();
        setup(&mut stx);
        existing_staged(&mut stx, 1, 7);
        existing_staged(&mut stx, 2, 8);
        registry::set_activation(&mut stx, NETWORK, 1, SccpRouteActivationV1::Bidirectional)
            .expect("live");
        let revision = |revision| SccpRouteRevisionActionV1 {
            network: NETWORK,
            revision,
        };
        switch_revision(
            &mut stx,
            &SccpSwitchRevisionActionV1 {
                network: NETWORK,
                from: 1,
                to: 2,
            },
        )
        .expect_err("no client");
        assert_eq!(
            activation(&stx, 1),
            Some(SccpRouteActivationV1::Bidirectional)
        );
        assert_eq!(activation(&stx, 2), Some(SccpRouteActivationV1::Staged));
        crate::smartcontracts::isi::sccp::test_support::install_exposure_fixture(&mut stx, NETWORK);
        apply_action(
            &mut stx,
            Enactor::Parliament,
            &SccpGovernanceActionV1::SwitchRevision(SccpSwitchRevisionActionV1 {
                network: NETWORK,
                from: 1,
                to: 2,
            }),
            [2; 32],
            controls::ControlCauseV1::for_test([0x43; 32], [0x45; 32]),
            S0,
        )
        .expect("switch");
        assert_eq!(
            activation(&stx, 1),
            Some(SccpRouteActivationV1::InboundOnly)
        );
        assert_eq!(
            activation(&stx, 2),
            Some(SccpRouteActivationV1::Bidirectional)
        );

        store::set_pending_counts(&mut stx, (NETWORK, 1), (1, 0));
        apply_action(
            &mut stx,
            Enactor::Parliament,
            &SccpGovernanceActionV1::RetireRevision(revision(1)),
            [3; 32],
            controls::ControlCauseV1::for_test([0x43; 32], [0x45; 32]),
            S0,
        )
        .expect_err("pending");
        store::set_pending_counts(&mut stx, (NETWORK, 1), (0, 0));
        apply_action(
            &mut stx,
            Enactor::Parliament,
            &SccpGovernanceActionV1::RetireRevision(revision(1)),
            [3; 32],
            controls::ControlCauseV1::for_test([0x43; 32], [0x45; 32]),
            S0,
        )
        .expect("retire");
        assert_eq!(activation(&stx, 1), Some(SccpRouteActivationV1::Retired));
        // A control for a retired revision is a successful no-op.
        apply_action(
            &mut stx,
            Enactor::Parliament,
            &SccpGovernanceActionV1::SetDestinationPaused(SccpSetDestinationPausedActionV1 {
                network: NETWORK,
                revision: 1,
                paused: true,
            }),
            [4; 32],
            controls::ControlCauseV1::for_test([0x43; 32], [0x45; 32]),
            S0,
        )
        .expect("no-op");
        assert_eq!(store::control_messages::len(&*stx.world), 0);

        existing_staged(&mut stx, 3, 9);
        use crate::smartcontracts::isi::sccp::risk;
        risk::put(
            &mut stx,
            (NETWORK, 3),
            iroha_data_model::sccp::risk::SccpRiskV1 {
                proven_rotation: Some(sample_pin(&sample_generation_at(2, 2))),
                rotation_client_revision: 1,
                ..Default::default()
            },
        )
        .unwrap();
        apply_action(
            &mut stx,
            Enactor::Parliament,
            &SccpGovernanceActionV1::RemoveStaged(revision(3)),
            [6; 32],
            controls::ControlCauseV1::for_test([0x43; 32], [0x45; 32]),
            S0,
        )
        .expect("remove");
        assert_eq!(activation(&stx, 3), None);
        assert_eq!(risk::get(&*stx.world, (NETWORK, 3)), Default::default());
        assert!(store::destination_words::contains(
            &*stx.world,
            &evm(9).destination_word()
        ));
        apply_action(
            &mut stx,
            Enactor::Parliament,
            &SccpGovernanceActionV1::RemoveStaged(revision(2)),
            [7; 32],
            controls::ControlCauseV1::for_test([0x43; 32], [0x45; 32]),
            S0,
        )
        .expect_err("live revisions cannot be removed");
    }

    #[test]
    fn remove_staged_refuses_a_quarantined_or_reconciling_revision() {
        use iroha_data_model::sccp::{
            native::SccpQuarantineV1, reconciliation::SccpReconciliationStateV1,
        };
        let state = blank_state();
        initialize_route_escrows(&state);
        let mut block = state.block(header(5));
        let mut stx = block.transaction();
        setup(&mut stx);
        existing_staged(&mut stx, 1, 7);
        let remove = SccpGovernanceActionV1::RemoveStaged(SccpRouteRevisionActionV1 {
            network: NETWORK,
            revision: 1,
        });
        let set_quarantine = |stx: &mut StateTransaction<'_, '_>, quarantine| {
            let mut route = store::routes::get(&*stx.world, &NETWORK)
                .cloned()
                .expect("route");
            route.revisions.get_mut(&1).expect("revision").quarantine = quarantine;
            store::routes::insert(stx, NETWORK, route).expect("route");
        };

        set_quarantine(
            &mut stx,
            Some(SccpQuarantineV1 {
                certificate_id: [0x81; 32],
                since_height: 1,
            }),
        );
        let error = apply_action(
            &mut stx,
            Enactor::Parliament,
            &remove,
            [6; 32],
            controls::ControlCauseV1::for_test([0x43; 32], [0x45; 32]),
            S0,
        )
        .expect_err("a quarantine never ends");
        assert!(error.to_string().contains("quarantined"), "{error}");

        // A reconciliation window alone also keeps the revision: its block-start close
        // reads the revision's liability.
        set_quarantine(&mut stx, None);
        super::super::reconciliation_store::put(
            &mut stx,
            (NETWORK, 1),
            SccpReconciliationStateV1 {
                opened_at_ms: 0,
                closes_at_ms: 10,
                forged_supply: 0,
                rho: None,
                settled_face: 0,
            },
        )
        .expect("window");
        apply_action(
            &mut stx,
            Enactor::Parliament,
            &remove,
            [6; 32],
            controls::ControlCauseV1::for_test([0x43; 32], [0x45; 32]),
            S0,
        )
        .expect_err("a reconciliation window never ends");
        assert_eq!(activation(&stx, 1), Some(SccpRouteActivationV1::Staged));
    }

    #[test]
    fn register_route_never_reuses_a_removed_revision_number() {
        let state = blank_state();
        initialize_route_escrows(&state);
        let mut block = state.block(header(5));
        let mut stx = block.transaction();
        setup(&mut stx);
        existing_staged(&mut stx, 1, 7);
        existing_staged(&mut stx, 2, 8);
        apply_action(
            &mut stx,
            Enactor::Parliament,
            &SccpGovernanceActionV1::RemoveStaged(SccpRouteRevisionActionV1 {
                network: NETWORK,
                revision: 2,
            }),
            [6; 32],
            controls::ControlCauseV1::for_test([0x43; 32], [0x45; 32]),
            S0,
        )
        .expect("remove");
        assert_eq!(
            store::routes::get(&*stx.world, &NETWORK)
                .expect("route")
                .latest_revision(),
            1
        );
        let cause = controls::ControlCauseV1::for_test([0x43; 32], [0x45; 32]);
        let error = with_launch_gates((true, true), || {
            apply_action(
                &mut stx,
                Enactor::Parliament,
                &register(2, 9),
                [7; 32],
                cause,
                S0,
            )
        })
        .expect_err("the removed number stays retired");
        assert!(
            error.to_string().contains("is not the next revision 3"),
            "{error}"
        );
        let error = with_launch_gates((true, true), || {
            apply_action(
                &mut stx,
                Enactor::Parliament,
                &register(3, 9),
                [7; 32],
                cause,
                S0,
            )
        })
        .expect_err("this fixture has no authenticated native pin");
        assert!(!error.to_string().contains("next revision"), "{error}");
    }

    #[test]
    fn profile_activation_is_enacted_under_the_light_client_subject() {
        use iroha_data_model::sccp::governance::SccpActivateLightClientProfileActionV1;
        let state = blank_state();
        initialize_route_escrows(&state);
        let mut block = state.block(header(5));
        let subject = SccpGovernanceSubjectV1::LightClient(NETWORK);
        let activate = |version: u32| {
            SccpGovernanceActionV1::ActivateLightClientProfile(
                SccpActivateLightClientProfileActionV1 {
                    network: NETWORK,
                    version,
                    profile_hash: [3; 32],
                },
            )
        };
        {
            let mut stx = block.transaction();
            let id = stx.network_id;
            setup(&mut stx);
            let heads = subject_heads(&*stx.world, &proposal(id, vec![], vec![activate(2)]))
                .expect("heads")
                .1;
            assert_eq!(heads, vec![(subject, 0)]);
            // Version 1 is active from genesis: re-activating it is refused at enactment and
            // the light-client head does not move.
            let error = enact(
                &mut stx,
                [0x43; 32],
                [0x45; 32],
                S0,
                &proposal(id, vec![(subject, 0)], vec![activate(1)]),
            )
            .expect_err("not above version 1");
            assert!(error.to_string().contains("does not exceed"), "{error}");
            assert!(!stx.is_execution_deferred());
            assert_eq!(store::governance_revision(&*stx.world, &subject), 0);
        }
        {
            // An unselected verifier rejects the proposal without deferring the block.
            let mut stx = block.transaction();
            let id = stx.network_id;
            setup(&mut stx);
            enact(
                &mut stx,
                [0x43; 32],
                [0x45; 32],
                S0,
                &proposal(id, vec![(subject, 0)], vec![activate(2)]),
            )
            .expect_err("no approved runtime verifier for version 2");
            assert!(!stx.is_execution_deferred());
            assert!(store::light_client_profiles::is_empty(&*stx.world));
        }
    }

    #[test]
    fn enactment_checks_the_network_id_and_sccp() {
        let state = blank_state();
        initialize_route_escrows(&state);
        let mut block = state.block(header(5));
        let mut stx = block.transaction();
        let id = stx.network_id;
        let proposal = sample_proposal(id);
        store::parameters::set(&mut stx, None);
        enact(&mut stx, [0x43; 32], [0x45; 32], S0, &proposal).expect_err("no SCCP");
        let mut foreign = proposal;
        foreign.network_id = iroha_data_model::NetworkId::from_genesis_hash(
            iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new([9; 32])),
        );
        setup(&mut stx);
        let error =
            enact(&mut stx, [0x43; 32], [0x45; 32], S0, &foreign).expect_err("foreign network");
        assert!(error.to_string().contains("NetworkId"), "{error}");
    }

    fn staking_policy(
        delay_ms: u64,
    ) -> iroha_data_model::block::consensus::PublicLaneStakingPolicy {
        let mut policy = crate::sumeragi::test_chain::staking_fixture_policy(
            iroha_data_model::parameter::system::SumeragiNposParameters::default()
                .xor_asset_definition_id,
        );
        policy.unbonding_delay_ms = delay_ms;
        policy.max_slash_bps = 1;
        policy
    }

    fn monetary_state(delay_ms: u64) -> crate::state::State {
        let mut state =
            super::super::test_support::blank_state_with_staking(Some(staking_policy(delay_ms)));
        let mut consensus = state.world.parameters.view().get().sumeragi().clone();
        consensus.epoch_length_blocks = std::num::NonZeroU64::new(3_600).expect("epoch");
        consensus.block_cadence_ms = std::num::NonZeroU64::new(1_000).expect("cadence");
        state.world.set_sumeragi_for_testing(consensus).unwrap();
        state
    }

    fn stage_staking(stx: &mut StateTransaction<'_, '_>, delay_ms: u64) {
        stx.world
            .set_parameter_for_testing(iroha_data_model::parameter::Parameter::Custom(
                staking_policy(delay_ms).into_custom_parameter().unwrap(),
            ))
            .unwrap();
    }

    #[test]
    fn set_parameters_validates_the_full_pinned_policy_before_writing() {
        let delay = super::super::test_support::SCCP_UNBONDING_DELAY_MS;
        let state = monetary_state(delay);
        initialize_route_escrows(&state);
        let mut block = state.block(header(5));
        let mut stx = block.transaction();
        setup(&mut stx);
        let original = *store::parameters::get(&*stx.world);
        let mut next = original.expect("original parameters");
        next.enabled = false;
        let action = SccpGovernanceActionV1::SetParameters(SccpSetParametersActionV1 { next });
        stage_staking(&mut stx, delay - 1);
        let events_before = stx.world.internal_event_buf.clone();
        let error = apply_action(
            &mut stx,
            Enactor::Parliament,
            &action,
            [7; 32],
            controls::ControlCauseV1::for_test([0x43; 32], [0x45; 32]),
            S0,
        )
        .expect_err("short pending delay");
        assert!(error.to_string().contains("unbonding_delay"), "{error}");
        assert_eq!(*store::parameters::get(&*stx.world), original);
        assert_eq!(stx.world.internal_event_buf, events_before);
        assert_eq!(
            stx.staking_monetary_policy().unwrap().unbonding_delay_ms,
            delay
        );
        assert_eq!(
            stx.world
                .parameters()
                .require_staking_policy()
                .unwrap()
                .unbonding_delay_ms,
            delay - 1
        );
        stage_staking(&mut stx, delay);
        apply_action(
            &mut stx,
            Enactor::Parliament,
            &action,
            [7; 32],
            controls::ControlCauseV1::for_test([0x43; 32], [0x45; 32]),
            S0,
        )
        .expect("valid complete parameters");
        assert_eq!(*store::parameters::get(&*stx.world), Some(next));
    }

    #[test]
    fn pending_staking_cannot_repair_missing_original_liability_authority() {
        let delay = super::super::test_support::SCCP_UNBONDING_DELAY_MS;
        for original in [None, Some(delay - 1)] {
            let state = original.map_or_else(blank_state, monetary_state);
            initialize_route_escrows(&state);
            let mut block = state.block(header(5));
            let mut stx = block.transaction();
            setup(&mut stx);
            stage_staking(&mut stx, delay);
            let before = *store::parameters::get(&*stx.world);
            let mut next = before.unwrap();
            next.enabled = false;
            let action = SccpGovernanceActionV1::SetParameters(SccpSetParametersActionV1 { next });
            let events_before = stx.world.internal_event_buf.clone();
            let error = apply_action(
                &mut stx,
                Enactor::Parliament,
                &action,
                [7; 32],
                controls::ControlCauseV1::for_test([0x43; 32], [0x45; 32]),
                S0,
            )
            .expect_err("pending policy cannot replace original authority");
            let expected = if original.is_some() {
                "unbonding_delay"
            } else {
                "staking"
            };
            assert!(error.to_string().contains(expected), "{error}");
            assert_eq!(*store::parameters::get(&*stx.world), before);
            assert_eq!(stx.world.internal_event_buf, events_before);
        }
    }

    #[test]
    fn staking_and_sccp_successors_validate_the_joint_pair_in_both_orders() {
        const DAY: u64 = 86_400_000;
        let delay = super::super::test_support::SCCP_UNBONDING_DELAY_MS;
        for staking_first in [true, false] {
            let state = monetary_state(delay + DAY);
            initialize_route_escrows(&state);
            let mut block = state.block(header(5));
            let mut stx = block.transaction();
            setup(&mut stx);
            let original = *store::parameters::get(&*stx.world);
            let mut longer = original.unwrap();
            longer.enabled = false; // Disabling value movement must not erase liabilities.
            longer.committee_validity_ms += DAY;
            let action =
                SccpGovernanceActionV1::SetParameters(SccpSetParametersActionV1 { next: longer });
            if staking_first {
                super::super::params::validate_staking_successor(
                    &*stx.world,
                    &staking_policy(delay),
                )
                .unwrap();
                stage_staking(&mut stx, delay);
                let events_before = stx.world.internal_event_buf.clone();
                let error = apply_action(
                    &mut stx,
                    Enactor::Parliament,
                    &action,
                    [7; 32],
                    controls::ControlCauseV1::for_test([0x43; 32], [0x45; 32]),
                    S0,
                )
                .expect_err("later SCCP period cannot invalidate the current monetary successor");
                assert!(error.to_string().contains("unbonding_delay"), "{error}");
                assert_eq!(*store::parameters::get(&*stx.world), original);
                assert_eq!(stx.world.internal_event_buf, events_before);
                assert_eq!(
                    stx.world
                        .parameters()
                        .require_staking_policy()
                        .unwrap()
                        .unbonding_delay_ms,
                    delay
                );
            } else {
                apply_action(
                    &mut stx,
                    Enactor::Parliament,
                    &action,
                    [7; 32],
                    controls::ControlCauseV1::for_test([0x43; 32], [0x45; 32]),
                    S0,
                )
                .expect("longer original policy covers this SCCP update");
                let error = super::super::params::validate_staking_successor(
                    &*stx.world,
                    &staking_policy(delay),
                )
                .expect_err("later monetary candidate cannot shrink current SCCP liabilities");
                assert!(error.to_string().contains("unbonding_delay"), "{error}");
                assert_eq!(*store::parameters::get(&*stx.world), Some(longer));
                assert_eq!(
                    stx.world
                        .parameters()
                        .require_staking_policy()
                        .unwrap()
                        .unbonding_delay_ms,
                    delay + DAY
                );
            }
        }
    }

    #[test]
    fn enactment_rejects_empty_parliament_bindings_before_effects() {
        let state = blank_state();
        initialize_route_escrows(&state);
        let mut block = state.block(header(5));
        let mut stx = block.transaction();
        setup(&mut stx);
        existing_staged(&mut stx, 1, 7);
        let proposal = proposal(
            stx.network_id,
            vec![(SccpGovernanceSubjectV1::RouteControl(NETWORK), 0)],
            vec![SccpGovernanceActionV1::SetDestinationPaused(
                SccpSetDestinationPausedActionV1 {
                    network: NETWORK,
                    revision: 1,
                    paused: true,
                },
            )],
        );
        let original = store::routes::get(&*stx.world, &NETWORK).unwrap().clone();
        for (certificate_id, effect_hash) in [([0; 32], [0x45; 32]), ([0x43; 32], [0; 32])] {
            let error = enact(&mut stx, certificate_id, effect_hash, S0, &proposal)
                .expect_err("invalid cause");
            assert!(error.to_string().contains("binding is zero"), "{error}");
            assert_eq!(store::routes::get(&*stx.world, &NETWORK), Some(&original));
            assert!(store::control_messages::is_empty(&*stx.world));
            assert_eq!(
                store::governance_revision(
                    &*stx.world,
                    &SccpGovernanceSubjectV1::RouteControl(NETWORK)
                ),
                0
            );
        }
    }
}
