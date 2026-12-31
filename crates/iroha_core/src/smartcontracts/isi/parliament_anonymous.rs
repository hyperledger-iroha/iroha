//! The interfaces of the anonymous Parliament family, the
//! `iroha.governance.parliament.anonymous.v1` addition (design §3.2, §8.1, §9 and §12.3).
//!
//! - [`CreateAnonymousParliamentAttemptV1`](iroha_data_model::governance::anonymous_ballot::CreateAnonymousParliamentAttemptV1) creates an attempt for exact proposal content.
//!   Any signer may submit it while fewer than `K` anonymous attempts are nonterminal (the
//!   admission cap of design §9). Core selects the purpose, freezes the policy from committed
//!   parameters, and derives every identifier, binding and the compare-and-set head; the
//!   caller chooses none of them. Excess admission is refused before any State is written.
//!   SCCP requires its own admitted proposal and qualified ballot even on a candidate network.
//! - [`SubmitAnonymousParliamentTransitionV1`](iroha_data_model::governance::anonymous_ballot::SubmitAnonymousParliamentTransitionV1) records one account-signed fact or intent of
//!   design §8.1. Risk escalation and the two early-close intents need `CanManageParliament`;
//!   the sortition registrations are permissionless and derive their snapshot from committed
//!   State and the containing height; a response, an absence or an endorsement is the signing
//!   authority's own. No transaction applies a lifecycle transition: the positioned
//!   block-start pass does (`governance::parliament_anonymous::world_pass`).
//! - [`RegisterParliamentCredentialV1`](iroha_data_model::governance::anonymous_ballot::RegisterParliamentCredentialV1) executes only as the sole instruction of a direct
//!   signed input under an anonymous purpose authority (the network's candidate-testing
//!   selection or its activated Taira network-bootstrap certificate), and only while the
//!   registering attempt's own purpose still holds. The handler takes the
//!   input's one-use original, which locates the proof the credential record names, and lets
//!   the attempt's reducer accept the authority's binding seat with its verified credential.
//!   The reducer rebuilds the election's registration ledger from the credentials World keeps,
//!   so seat and commitment freshness is checked before the proof is verified. The attempt and
//!   the new credential are written together.
//!
//! A refusal the node cannot decide defers the input instead of rejecting it: an unavailable
//! verifier or local read, or stored credentials that are not the election's, which is
//! World's corruption and never the signer's fault.
//!
//! The attempt stores the admitted proposal itself. Its reducer derives the proposal digest
//! and the effect hash from it and checks the attempt's identifiers and the head's subject
//! against it, at creation and at every restore.
//!
//! Runtime proposals use the distinct original-signed creator in `runtime_upgrade`; generic
//! creation cannot supply their notice or admission time. SCCP additionally requires a
//! qualified ballot and the exact proposal retained by its own admission owner.
//! TODO(design §12.3, slice 5): qualify production ballot authority and
//! implement other proposal effects. This release creates candidate-testing attempts, and
//! production runtime-upgrade attempts only under Taira's activated network-bootstrap
//! certificate (`runtime::taira_parliament_bootstrap`) while the G3 result owner is selected.

use iroha_data_model::{
    account::AccountId,
    governance::{
        anonymous_ballot::{
            AnonymousParliamentTransitionV1, CreateAnonymousParliamentAttemptV1,
            FrozenParliamentAttemptPolicyV1, ParliamentBallotParametersV1,
            ParliamentBallotPurposeV1, ParliamentCandidateTestingPolicyV1,
            ParliamentLifecycleParametersV1, ParliamentNetworkBootstrapV1,
            RegisterParliamentCredentialV1, SubmitAnonymousParliamentTransitionV1,
        },
        types::{GovernanceAttemptStatusV1, ParliamentBody, ProposalKind, RiskTierV1},
    },
    isi::governance::ParliamentInvitationDecisionV1,
    permission::Permission,
};
use iroha_executor_data_model::permission::governance::CanManageParliament;
use ivm::error::ExecutionDeferral;
use mv::storage::StorageReadOnly;

use crate::{
    execution_attempt::ExecutionAttemptError,
    governance::parliament_anonymous::{
        AnonymousAttemptOriginV1, AnonymousParliamentAttemptStateV1, AnonymousParliamentErrorV1,
        supports_production_effect, world_pass::casting_window_limit,
    },
    smartcontracts::{
        Execute,
        isi::{
            Error,
            world::isi::{
                has_exact_permission, parliament_expected_head_v1,
                parliament_sortition_pulse_epoch_length_v1,
            },
        },
    },
    state::{
        StateReadOnly, StateTransaction, WorldReadOnly,
        parliament_anonymous_tables::{
            election_credentials, eligible_citizens, nonterminal_attempts, store_attempt,
        },
    },
};

fn refused(reason: impl core::fmt::Display) -> Error {
    Error::InvariantViolation(reason.to_string().into())
}

/// The rejection of a refused reducer step, or a deferral recorded in `state` for a refusal the
/// node cannot decide.
pub(crate) fn anonymous_refusal(
    error: &AnonymousParliamentErrorV1,
    state: &mut StateTransaction<'_, '_>,
) -> Error {
    if let Some(original) = error.original_codec_refusal() {
        let _ = state.defer_execution(crate::execution_attempt::ExecutionDeferred::from(
            original.clone(),
        ));
        return refused("local anonymous Parliament proposal encoding did not complete");
    }
    let deferral = if error.is_local() {
        Some(ExecutionDeferral::VerifierArtifactsUnavailable)
    } else if matches!(error, AnonymousParliamentErrorV1::CredentialStore) {
        Some(ExecutionDeferral::LocalInvariantViolation)
    } else {
        None
    };
    match deferral {
        Some(reason) => {
            let _ = state.defer_execution(reason);
            refused("local anonymous Parliament step did not complete")
        }
        None => refused(format!("anonymous Parliament step refused: {error}")),
    }
}

/// The original refusal of a read that may be deferred.
fn attempt_refusal(
    state: &mut StateTransaction<'_, '_>,
    error: ExecutionAttemptError<Error>,
) -> Error {
    match error {
        ExecutionAttemptError::Rejected(error) => error,
        ExecutionAttemptError::Deferred(reason) => {
            let _ = state.defer_execution(reason);
            refused("local anonymous Parliament read did not complete")
        }
    }
}

/// The time of the executing block in milliseconds.
fn block_time_ms(state: &StateTransaction<'_, '_>) -> Result<u64, Error> {
    u64::try_from(state._curr_block.creation_time().as_millis())
        .map_err(|_| refused("the block time exceeds the Parliament time domain"))
}

fn require_parliament_manager(
    authority: &AccountId,
    state: &StateTransaction<'_, '_>,
) -> Result<(), Error> {
    let required: Permission = CanManageParliament.into();
    if has_exact_permission(&state.world, authority, &required) {
        Ok(())
    } else {
        Err(refused("not permitted: CanManageParliament"))
    }
}

/// The network's committed candidate-testing selection, if genesis selected one.
fn committed_candidate(
    state: &mut StateTransaction<'_, '_>,
) -> Result<Option<ParliamentCandidateTestingPolicyV1>, Error> {
    state
        .world
        .parameters()
        .custom()
        .get(ParliamentCandidateTestingPolicyV1::parameter_id())
        .map(ParliamentCandidateTestingPolicyV1::from_custom_parameter)
        .transpose()
        .map_err(|error| {
            match crate::state::parliament_candidate_testing::candidate_policy_attempt_error(error)
            {
                ExecutionAttemptError::Deferred(original) => {
                    attempt_refusal(state, ExecutionAttemptError::Deferred(original))
                }
                ExecutionAttemptError::Rejected(reason) => refused(reason),
            }
        })
}

/// The network-bootstrap authority of this chain's activated Taira certificate, if any.
fn committed_bootstrap(
    state: &mut StateTransaction<'_, '_>,
) -> Result<Option<ParliamentNetworkBootstrapV1>, Error> {
    crate::runtime::taira_parliament_bootstrap::purpose_authority(
        &*state.world,
        &state.chain_id,
        state.network_id,
        state.block_height(),
    )
    .map_err(|original| attempt_refusal(state, ExecutionAttemptError::Deferred(original)))
}

/// The purpose of an attempt about `proposal` created now (design §12.3): the release's
/// qualification, the network's activated network-bootstrap authority (runtime upgrades
/// only), or its committed candidate-testing selection, or none.
fn committed_purpose(
    proposal: &ProposalKind,
    state: &mut StateTransaction<'_, '_>,
) -> Result<ParliamentBallotPurposeV1, Error> {
    let candidate = committed_candidate(state)?;
    let bootstrap = committed_bootstrap(state)?;
    let purpose =
        ParliamentBallotPurposeV1::select_v1(bootstrap.as_ref(), candidate.as_ref(), proposal)
            .map_err(refused)?;
    if matches!(purpose, ParliamentBallotPurposeV1::Qualified(_)) {
        require_recorded_purpose(&purpose, proposal, state)?;
    }
    Ok(purpose)
}

/// Require that the authority `purpose` was recorded under still holds for `proposal`: the
/// same committed candidate selection, the release's qualification, or exactly the activated
/// network-bootstrap plan. A retry keeps its predecessor's purpose this way, and a
/// registration refuses an attempt whose authority no longer holds.
pub(crate) fn require_recorded_purpose(
    purpose: &ParliamentBallotPurposeV1,
    proposal: &ProposalKind,
    state: &mut StateTransaction<'_, '_>,
) -> Result<(), Error> {
    purpose.validate().map_err(refused)?;
    purpose.admits(proposal).map_err(refused)?;
    let holds = match purpose {
        ParliamentBallotPurposeV1::CandidateTesting(policy) => {
            committed_candidate(state)? == Some(*policy)
        }
        ParliamentBallotPurposeV1::Qualified(digest) => {
            crate::governance::parliament_anonymous::qualification::qualified_record().is_some()
                && Some(*digest) == iroha_data_model::governance::anonymous_ballot::PARLIAMENT_BALLOT_QUALIFICATION_V1
        },
        ParliamentBallotPurposeV1::NetworkBootstrap(bootstrap) => {
            committed_bootstrap(state)? == Some(*bootstrap)
        }
    };
    if holds {
        Ok(())
    } else {
        Err(refused(
            "the authority this anonymous Parliament attempt was created under no longer holds",
        ))
    }
}

/// The protocol-defined pipeline of `proposal` in the anonymous family, with its risk tier: the
/// baseline's bodies for the proposal kind, followed by the conditional Confirmation Jury of a
/// binding pipeline. The caller cannot choose either.
pub(crate) fn anonymous_pipeline_v1(proposal: &ProposalKind) -> (RiskTierV1, Vec<ParliamentBody>) {
    let (risk_tier, required) =
        crate::governance::parliament::parliament_attempt_policy_v1(proposal);
    let mut bodies: Vec<ParliamentBody> = required.iter().map(|body| body.body).collect();
    if bodies.contains(&ParliamentBody::PolicyJury) {
        bodies.push(ParliamentBody::ConfirmationJury);
    }
    (risk_tier, bodies)
}

/// The attempt policy frozen at admission from committed parameters (design §8.1): the
/// committed `gov.parliament_lifecycle` and `gov.parliament_ballot` values, or their defaults
/// while none is committed, at the committed block cadence and the native pulse cadence.
fn frozen_policy(
    pipeline: &[ParliamentBody],
    state: &mut StateTransaction<'_, '_>,
) -> Result<FrozenParliamentAttemptPolicyV1, Error> {
    let pulse_cadence_blocks = parliament_sortition_pulse_epoch_length_v1(state)?;
    let parameters = state.world.parameters();
    let custom = parameters.custom();
    let lifecycle = custom
        .get(ParliamentLifecycleParametersV1::parameter_id())
        .map(|parameter| {
            crate::runtime::change_set::anonymous::policy::<ParliamentLifecycleParametersV1>(
                parameter,
                ParliamentLifecycleParametersV1::MAX_PAYLOAD_BYTES,
            )
        })
        .transpose();
    let ballot = custom
        .get(ParliamentBallotParametersV1::parameter_id())
        .map(|parameter| {
            crate::runtime::change_set::anonymous::policy::<ParliamentBallotParametersV1>(
                parameter, 512,
            )
        })
        .transpose();
    let block_cadence_ms = parameters.sumeragi().block_cadence_ms.get();
    let lifecycle = lifecycle
        .map_err(|error| attempt_refusal(state, error))?
        .unwrap_or_default();
    lifecycle.validate().map_err(refused)?;
    let ballot = ballot
        .map_err(|error| attempt_refusal(state, error))?
        .unwrap_or_default();
    FrozenParliamentAttemptPolicyV1::freeze_v1(
        pipeline,
        &lifecycle,
        Some(&ballot),
        block_cadence_ms,
        pulse_cadence_blocks,
    )
    .map_err(|error| refused(format!("anonymous Parliament attempt policy: {error}")))
}

impl Execute for CreateAnonymousParliamentAttemptV1 {
    fn execute(
        self,
        _authority: &AccountId,
        state: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        if matches!(&self.proposal, ProposalKind::RuntimeUpgrade(_)) {
            return Err(refused(
                "runtime proposals require their original signed runtime creator",
            ));
        }
        if matches!(&self.proposal, ProposalKind::EconomicMandate(_)) {
            return Err(refused(
                "economic proposals require the selected producer finance creator",
            ));
        }
        create_attempt(self, state)
    }
}

mod runtime_upgrade;

/// The governed producer finance instruction verified the caller and parent operation.
/// The frozen generic creator cannot introduce a new economic proposal.
pub(crate) fn create_economic_attempt(
    proposal: &[u8],
    attempt_sequence: u32,
    authority: &AccountId,
    state: &mut StateTransaction<'_, '_>,
) -> Result<(), Error> {
    use iroha_data_model::governance::{
        anonymous_ballot::{AnonymousBallotCodecErrorV1, framing::decode_enc_bounded},
        economics::{MAX_OPERATION_BYTES, authority::EconomicProposalV1},
    };
    let proposal: EconomicProposalV1 =
        decode_enc_bounded(proposal, "economic proposal", MAX_OPERATION_BYTES).map_err(
            |error| match error {
                AnonymousBallotCodecErrorV1::DecodeUnavailable(original) => {
                    attempt_refusal(state, ExecutionAttemptError::Deferred(original.into()))
                }
                other => refused(other),
            },
        )?;
    if &proposal.motion.proposer != authority {
        return Err(refused("economic proposal signed by another account"));
    }
    create_attempt(
        CreateAnonymousParliamentAttemptV1 {
            proposal: ProposalKind::EconomicMandate(Box::new(proposal)),
            attempt_sequence,
        },
        state,
    )
}

/// Store only metadata derived by this module's public instruction owners.
fn create_attempt(
    request: CreateAnonymousParliamentAttemptV1,
    state: &mut StateTransaction<'_, '_>,
) -> Result<(), Error> {
    if matches!(&request.proposal, ProposalKind::SccpRouteGovernance(_)) {
        // Neither generic attempt creation nor a retry may substitute a candidate
        // ballot or a runtime-only bootstrap for the binding SCCP ballot.
        super::sccp::governance::require_parliament_attempt(state)?;
    }
    if let Some(reason) = request
        .proposal
        .first_release_exact_json_u64_invariant_error()
    {
        return Err(refused(reason));
    }
    let content = iroha_data_model::governance::types::ProposalContentId::derive_checked_v1(
        &request.proposal,
    )
    .map_err(|original| {
        state.attempt_error_to_instruction_error(
            crate::execution_attempt::canonical_decode_attempt_error(original, refused),
        )
    })?;
    let id =
        iroha_data_model::governance::anonymous_ballot::checked_anonymous_governance_attempt_id_v1(
            content,
            request.attempt_sequence,
        )
        .map_err(|original| {
            state.attempt_error_to_instruction_error(
                crate::execution_attempt::canonical_decode_attempt_error(original, refused),
            )
        })?;
    let previous_id = request.attempt_sequence.checked_sub(1)
        .map(|previous| iroha_data_model::governance::anonymous_ballot::checked_anonymous_governance_attempt_id_v1(content, previous))
        .transpose().map_err(|original| state.attempt_error_to_instruction_error(crate::execution_attempt::canonical_decode_attempt_error(original, refused)))?;
    let attempts = &state.world.parliament_anonymous_attempts;
    if attempts.get(&id).is_some() {
        return Err(refused("the anonymous Parliament attempt already exists"));
    }
    // Both the spent units and the ceiling belong to the proposal lineage (§8.1).
    let (inherited, randomness_redraws_before_attempt, previous_status) = match previous_id {
        None => (None, 0, crate::state::GovernanceProposalStatus::Proposed),
        Some(previous) => {
            let predecessor = attempts.get(&previous).ok_or_else(|| {
                refused("an anonymous Parliament retry requires its exact predecessor")
            })?;
            if !matches!(
                predecessor.attempt().status,
                GovernanceAttemptStatusV1::Rejected
                    | GovernanceAttemptStatusV1::Superseded
                    | GovernanceAttemptStatusV1::ExecutionFailed
            ) {
                return Err(refused(
                    "an anonymous Parliament retry requires a terminal non-enacted predecessor",
                ));
            }
            let ceiling = predecessor.policy().sortition_policy.max_randomness_redraws;
            let used = predecessor
                .randomness_redraws_used()
                .map_err(|error| refused(format!("predecessor redraw count: {error}")))?;
            (
                Some((*predecessor.purpose(), ceiling)),
                used,
                crate::state::GovernanceProposalStatus::from_attempt_status(
                    predecessor.attempt().status,
                ),
            )
        }
    };
    let purpose = if let Some((purpose, _)) = inherited {
        require_recorded_purpose(&purpose, &request.proposal, state)?;
        purpose
    } else {
        committed_purpose(&request.proposal, state)?
    };
    if let ProposalKind::SccpRouteGovernance(payload) = &request.proposal {
        purpose.require_production().map_err(refused)?;
        // Permissionless creation does not confer permission to propose. Bind
        // the exact content that passed admission and recheck its heads and
        // bootstrap lifetime under the executing block's policy (§4.14.5).
        if state
            .world
            .governance_proposals
            .get(content.as_bytes())
            .is_none_or(|row| row.kind != request.proposal || row.status != previous_status)
        {
            return Err(refused("SCCP requires the exact open governance proposal"));
        }
        super::sccp::governance::preflight_attempt(state, &payload.proposal)?;
    }
    // A production attempt must be able to reach its terminal G3 receipt.
    if purpose.is_production() {
        if !supports_production_effect(&request.proposal) {
            return Err(refused("no G3 owner for this proposal kind"));
        }
        crate::runtime::catalog::parliament_runtime_enactment::require_production_support(
            state.world.runtime_selection.get(),
        )
        .map_err(refused)?;
    }
    if matches!(&request.proposal, ProposalKind::EconomicMandate(_))
        && !crate::governance::economic_authority::binds(&purpose)
    {
        return Err(refused(
            "economic mandates require a qualified binding ballot",
        ));
    }
    // The admission cap: one casting position per nonterminal attempt (design §9).
    let limit = casting_window_limit(&*state.world).map_err(|error| match error {
        crate::governance::parliament_anonymous::world_pass::AnonymousPassWorldErrorV1::Execution(original) => attempt_refusal(state, ExecutionAttemptError::Deferred(original)),
        error => refused(format!("admission cap: {error}")),
    })?;
    let available = crate::governance::economic_authority::slot_limit(&request.proposal, limit);
    if nonterminal_attempts(&state.world.parliament_anonymous_due) >= available {
        return Err(refused(if available < limit {
            format!(
                "{available} of {limit} anonymous Parliament attempts are open, and the last \
                 slot is kept for the later stages of motions under way"
            )
        } else {
            format!(
                "the anonymous Parliament admission cap of {limit} nonterminal attempts is reached"
            )
        }));
    }
    let (risk_tier, pipeline) = anonymous_pipeline_v1(&request.proposal);
    let mut policy = frozen_policy(&pipeline, state)?;
    if let Some((_, ceiling)) = inherited {
        let limit = &mut policy.sortition_policy.max_randomness_redraws;
        *limit = (*limit).min(ceiling);
    }
    let expected_head = match &request.proposal {
        ProposalKind::RuntimeUpgrade(proposal) => {
            crate::runtime::change_set::anonymous::expected_head(proposal, state)
        }
        other => parliament_expected_head_v1(other, state),
    }
    .map_err(|error| attempt_refusal(state, error))?;
    let created_at_ms = block_time_ms(state)?;
    if let ProposalKind::EconomicMandate(proposal) = &request.proposal {
        crate::governance::economic_authority::admit(
            state,
            proposal,
            request.attempt_sequence,
            &purpose,
            expected_head,
            created_at_ms,
            &mut policy,
        )
        .map_err(|error| attempt_refusal(state, error))?;
    }
    // The attempt stores the proposal; its reducer derives the digest and the effect hash
    // and checks the snapshot and the head against it.
    let snapshot =
        iroha_data_model::governance::anonymous_ballot::AnonymousGovernanceAttemptV1::try_new_v1(
            content,
            request.attempt_sequence,
            risk_tier,
        )
        .map_err(|original| {
            state.attempt_error_to_instruction_error(
                crate::execution_attempt::canonical_decode_attempt_error(original, refused),
            )
        })?;
    let attempt = AnonymousParliamentAttemptStateV1::try_new(
        purpose,
        snapshot,
        policy,
        request.proposal,
        expected_head,
        AnonymousAttemptOriginV1 {
            created_at_ms,
            randomness_redraws_before_attempt,
        },
    )
    .map_err(|error| anonymous_refusal(&error, state))?;
    if previous_id.is_some() && matches!(attempt.proposal(), ProposalKind::SccpRouteGovernance(_)) {
        // Reopen only after the exact predecessor, retained proposal, live heads, current
        // qualification and casting capacity all passed admission in this same child.
        let mut proposal = crate::state::parliament_anonymous_tables::sccp_proposal(
            &*state.world,
            &attempt,
            state.network_id(),
        )
        .map_err(refused)?
        .clone();
        proposal.status = crate::state::GovernanceProposalStatus::Proposed;
        state
            .world
            .put_governance_proposal(*content.as_bytes(), proposal)
            .map_err(refused)?;
    }
    store_attempt(&mut state.world, id, attempt);
    Ok(())
}

impl Execute for SubmitAnonymousParliamentTransitionV1 {
    fn execute(
        self,
        authority: &AccountId,
        state: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        use AnonymousParliamentTransitionV1 as Transition;

        self.validate_static().map_err(refused)?;
        let id = self.governance_attempt_id;
        if matches!(
            self.transition,
            Transition::EscalateRisk(_)
                | Transition::CloseQualificationEarly
                | Transition::ClosePhaseEarly(_)
        ) {
            if state
                .world
                .parliament_anonymous_attempts
                .get(&id)
                .is_some_and(|attempt| {
                    matches!(attempt.proposal(), ProposalKind::SccpRouteGovernance(_))
                })
            {
                // SCCP has no clerk. The risk is fixed by its constitutional pipeline and
                // the pass advances its windows without a discretionary early close.
                return Err(refused(
                    "SCCP risk and lifecycle deadlines are core-derived",
                ));
            }
            if state
                .world
                .parliament_anonymous_attempts
                .get(&id)
                .is_some_and(|attempt| {
                    matches!(attempt.proposal(), ProposalKind::EconomicMandate(_))
                })
            {
                return Err(refused(
                    "economic risk and lifecycle deadlines are core-derived",
                ));
            }
            require_parliament_manager(authority, state)?;
        }
        let now_ms = block_time_ms(state)?;
        let height = state.block_height();
        let network_id = *state.network_id();
        let mut attempt = state
            .world
            .parliament_anonymous_attempts
            .get(&id)
            .cloned()
            .ok_or_else(|| refused("unknown anonymous Parliament attempt"))?;
        let eligible = |state: &StateTransaction<'_, '_>,
                        attempt: &AnonymousParliamentAttemptStateV1| {
            eligible_citizens(
                &state.world.citizens,
                &attempt.policy().sortition_policy.minimum_citizenship_bond,
            )
        };
        let result = match self.transition {
            Transition::EscalateRisk(payload) => attempt.escalate_risk(id, payload.target),
            Transition::CloseQualificationEarly => attempt.close_qualification_early(id, now_ms),
            Transition::RegisterInitialSortition => {
                let candidates = eligible(state, &attempt);
                match attempt.economic_proposal().cloned() {
                    Some(proposal) => {
                        let voters = crate::governance::economic_authority::voters(
                            &*state.world,
                            &attempt,
                            &proposal,
                            candidates,
                        )
                        .map_err(|error| state.attempt_error_to_instruction_error(error))?;
                        crate::governance::economic_authority::register_first_draw(
                            &mut attempt,
                            &proposal,
                            height,
                            now_ms,
                            &network_id,
                            voters,
                        )
                    }
                    None => attempt
                        .register_initial_sortition(id, &network_id, height, now_ms, candidates)
                        .map(|_| ()),
                }
            }
            Transition::RegisterSortitionRetry => {
                let mut candidates = eligible(state, &attempt);
                if let Some(proposal) = attempt.economic_proposal() {
                    candidates = crate::governance::economic_authority::voters(
                        &*state.world,
                        &attempt,
                        proposal,
                        candidates,
                    )
                    .map_err(|error| state.attempt_error_to_instruction_error(error))?
                    .invited;
                }
                attempt
                    .register_sortition_retry(id, &network_id, height, now_ms, candidates)
                    .map(|_| ())
            }
            Transition::RecordInvitationResponse(payload) => attempt
                .record_invitation_response(
                    id,
                    payload.election_attempt_id,
                    payload.body,
                    authority,
                    payload.decision == ParliamentInvitationDecisionV1::Accept,
                    now_ms,
                )
                .map(|_| ()),
            Transition::ClosePhaseEarly(intent) => attempt.close_phase_early(id, intent, now_ms),
            Transition::RecordAttemptAbsence(payload) => attempt.record_absence(
                id,
                payload.body_instance_id,
                payload.assignment_id,
                authority,
                now_ms,
            ),
            Transition::EndorsePublicFinding(payload) => {
                if let ProposalKind::EconomicMandate(proposal) = attempt.proposal()
                    && !crate::governance::economic_authority::finding_matches(
                        &attempt,
                        proposal,
                        payload.body_instance_id,
                        payload.result_root,
                    )
                {
                    return Err(refused(
                        "economic finding does not match its required public record",
                    ));
                }
                attempt.endorse_public_finding(
                    id,
                    payload.body_instance_id,
                    payload.result_root,
                    authority,
                    now_ms,
                )
            }
        };
        result.map_err(|error| anonymous_refusal(&error, state))?;
        store_attempt(&mut state.world, id, attempt);
        Ok(())
    }
}

impl Execute for RegisterParliamentCredentialV1 {
    fn execute(
        self,
        authority: &AccountId,
        state: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let source = match state.consume_direct_parliament_registration() {
            Ok(source) => source,
            Err(error) => {
                return Err(match error.into_deferral() {
                    Ok(reason) => {
                        let _ = state.defer_execution(reason);
                        refused("local credential registration did not complete")
                    }
                    Err(error) => refused(error),
                });
            }
        };
        let now_ms = block_time_ms(state)?;
        let network_id = *state.network_id();
        let mut attempt = state
            .world
            .parliament_anonymous_attempts
            .get(&self.governance_attempt_id)
            .cloned()
            .ok_or_else(|| refused("unknown anonymous Parliament attempt"))?;
        // The seat belongs to an attempt whose own frozen authority must still hold.
        require_recorded_purpose(attempt.purpose(), attempt.proposal(), state)?;
        // An election the attempt does not hold has no credentials; the reducer refuses it.
        let records = attempt
            .accepted_assignments(self.election_attempt_id)
            .map(|accepted| {
                election_credentials(&state.world.parliament_anonymous_registrations, accepted)
            })
            .unwrap_or_default();
        match attempt.register_credential(&network_id, authority, &self, &records, source, now_ms) {
            Ok((assignment, record)) => {
                store_attempt(&mut state.world, self.governance_attempt_id, attempt);
                state
                    .world
                    .parliament_anonymous_registrations
                    .insert(assignment, record);
                Ok(())
            }
            Err(error) => Err(anonymous_refusal(&error, state)),
        }
    }
}
