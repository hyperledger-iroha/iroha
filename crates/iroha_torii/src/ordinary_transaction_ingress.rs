//! Native queue ingress for single-route ordinary transactions.
//!
//! The leader samples these transactions from its local queue. An exact-height
//! threshold-key lifecycle certificate additionally authenticates its own
//! frozen-roster quorum before entering that queue.
use super::*;
use iroha_core::queue::SubmissionSource;
use iroha_data_model::isi::consensus_keys::{
    ApplyThresholdKeyLifecycleCertificateV1, ThresholdKeyLifecycleCertificateV1,
};

tokio::task_local! {
    /// Who sent the submissions of the running request. Every route sets it before its handler
    /// runs, so no push has to be told. A task that a handler spawns does not inherit it.
    static SUBMISSION_SOURCE: SubmissionSource;
}

/// Run `request` with every transaction that it pushes counted against the client at `address`,
/// or against the common source of all senders without a name.
pub(crate) async fn submitted_by<F: Future>(address: Option<IpAddr>, request: F) -> F::Output {
    let source = address.map_or_else(SubmissionSource::default, |address| {
        SubmissionSource::client(limits::policy_ip(address))
    });
    SUBMISSION_SOURCE.scope(source, request).await
}

/// Who sent what the current task or worker pushes.
pub(crate) fn submission_source() -> SubmissionSource {
    SUBMISSION_SOURCE
        .try_with(|source| *source)
        .unwrap_or_default()
}

/// Run `work` on a physical worker for the request that `source` sent.
pub(crate) fn with_submission_source<T>(source: SubmissionSource, work: impl FnOnce() -> T) -> T {
    SUBMISSION_SOURCE.sync_scope(source, work)
}

/// Whose allowance a transaction uses that `sender` forwards from one of its own Torii clients.
///
/// The envelope does not name that client. A registered node therefore counts as one source of
/// its own, which its gossip and the clients of this node do not share. Any other sender counts
/// as the client that it is here.
#[cfg(feature = "connect")]
pub(crate) fn forwarded_submission_source(
    app: &AppState,
    sender: Option<&PeerId>,
) -> SubmissionSource {
    sender
        .filter(|peer| torii_proxy_authenticated_peer_is_trusted(app, peer))
        .map_or_else(submission_source, SubmissionSource::forwarder)
}

/// [`submit`] for a transaction that `sender` forwards from one of its own Torii clients.
#[cfg(feature = "connect")]
pub(crate) async fn submit_forwarded(
    app: &SharedAppState,
    sender: Option<&PeerId>,
    accepted: iroha_core::tx::AcceptedTransaction<'static>,
    routing_plan: RoutingPlan,
) -> Response {
    let source = forwarded_submission_source(app, sender);
    let submitted = submit(
        app.clone(),
        accepted,
        routing_plan,
        true,
        ResponseFormat::Json,
    );
    SUBMISSION_SOURCE.scope(source, submitted).await
}

/// A replay index is only a locator. Acknowledgment requires the exact carrier,
/// including its authorization proof, from the original authenticated execution.
/// No State read guard is retained across bounded native history authentication.
///
/// # Errors
/// Indexed history is unavailable, exceeds the query budget, or changes during authentication.
pub fn contains_exact_committed_input(
    state: &CoreState,
    transaction: &TransactionEntrypoint,
) -> Result<bool, Error> {
    let unavailable = || Error::AppServiceUnavailable {
        code: "transaction_replay_history_unavailable",
        message: "committed transaction history could not be authenticated".to_owned(),
    };
    let transaction_hash = transaction.hash();
    // A miss in the committed membership index takes the ordinary, fenced
    // queue path. Only a hit needs a coherent hash journal and authenticated
    // history. Membership alone cannot acknowledge an input.
    if !state.has_committed_entrypoint(transaction_hash) {
        return Ok(false);
    }
    let capture = || -> Result<_, Error> {
        let view = state.view();
        let Some(height) = view.transactions.get(&transaction_hash) else {
            return Ok(None);
        };
        let hash = view
            .block_hashes()
            .get(height.get() - 1)
            .copied()
            .ok_or_else(unavailable)?;
        Ok(Some((height, hash)))
    };
    let Some((height, hash)) = capture()? else {
        return Ok(false);
    };
    let work = routing::app_query_limits().max_fetch_size;
    let mut exact = false;
    let mut occurrences = 0;
    let receipt = state
        .read_committed_execution(
            height,
            work,
            iroha_core::smartcontracts::isi::tx::transaction_history_byte_limit(work),
        )
        .map_err(|error| match error {
            iroha_core::execution_attempt::ExecutionAttemptError::Rejected(_) => unavailable(),
            deferred @ iroha_core::execution_attempt::ExecutionAttemptError::Deferred(_) => {
                crate::canonical_history::query_attempt_error(deferred)
            }
        })?;
    if receipt.block().hash() != hash {
        return Err(unavailable());
    }
    for original in receipt.block().network_entrypoints() {
        if original.hash() == transaction_hash {
            occurrences += 1;
            exact |= original == transaction;
        }
    }
    if occurrences != 1 || capture()? != Some((height, hash)) {
        return Err(unavailable());
    }
    Ok(exact)
}

/// Recheck routing after authenticating a retry's original pending or committed custody.
pub fn validate_retry_route(
    app: &SharedAppState,
    transaction: &iroha_core::tx::AcceptedTransaction<'_>,
    expected: &RoutingPlan,
) -> Result<RoutingDecision, Error> {
    let current = app
        .queue
        .route_plan_with_state(transaction, app.state.as_ref());
    checked_retry_route(app, current, expected)
}

/// [`validate_retry_route`] against a shared admission's committed view.
pub(crate) fn validate_retry_route_in_admission(
    app: &SharedAppState,
    admission: &mut iroha_core::queue::IngressAdmission<'_, '_>,
    transaction: &iroha_core::tx::AcceptedTransaction<'_>,
    expected: &RoutingPlan,
) -> Result<RoutingDecision, Error> {
    let current = admission.route_plan(transaction);
    checked_retry_route(app, current, expected)
}

fn checked_retry_route(
    app: &SharedAppState,
    current: Result<RoutingPlan, iroha_core::queue::RoutingResolveError>,
    expected: &RoutingPlan,
) -> Result<RoutingDecision, Error> {
    let current = current.map_err(|error| routing_resolve_error_to_torii_error(app, error))?;
    require_current_transaction_route(&current)?;
    if &current != expected {
        return Err(Error::AppServiceUnavailable {
            code: "transaction_retry_route_changed",
            message: "transaction route changed during retry authentication".to_owned(),
        });
    }
    Ok(current.coordinator_route())
}

fn certificate(transaction: &SignedTransaction) -> Option<&ThresholdKeyLifecycleCertificateV1> {
    if transaction.attachments().is_some()
        || transaction.multisig_signatures().is_some()
        || !transaction.metadata().is_empty()
    {
        return None;
    }
    let iroha_data_model::transaction::Executable::Instructions(instructions) =
        transaction.instructions()
    else {
        return None;
    };
    if instructions.len() != 1 {
        return None;
    }
    instructions[0]
        .as_any()
        .downcast_ref::<ApplyThresholdKeyLifecycleCertificateV1>()
        .map(|instruction| &instruction.certificate)
}

/// Detect even a malformed or mixed lifecycle envelope before any roster read.
fn lifecycle_input(transaction: &TransactionEntrypoint) -> Option<&SignedTransaction> {
    let signed = match transaction {
        TransactionEntrypoint::External(signed) => signed,
        TransactionEntrypoint::SealedReveal(reveal) => reveal.signed_transaction(),
        TransactionEntrypoint::SealedCommitment(_) | TransactionEntrypoint::AnonymousBallot(_) => {
            return None;
        }
    };
    signed
        .instructions()
        .explicit_instructions()
        .any(|instruction| {
            instruction
                .as_any()
                .downcast_ref::<ApplyThresholdKeyLifecycleCertificateV1>()
                .is_some()
        })
        .then_some(signed)
}

/// Replay authentication and lifecycle verification can each acquire fresh State
/// readers. Publication can hold the membership writer while waiting for this
/// admission's fence to retire fees. Resume those entries outside the fence.
pub(super) fn requires_separate_batch_admission(
    admission: &queue::IngressAdmission<'_, '_>,
    transaction: &iroha_core::tx::AcceptedTransaction<'static>,
) -> bool {
    admission.requires_separate_replay_check(transaction)
        || lifecycle_input(transaction.entrypoint()).is_some()
}

/// Enforce single-route ingress and authenticate any signed lifecycle certificate.
///
/// Inputs without signed instructions have no lifecycle certificate to check here.
/// This is not ballot authentication: Core admission must already have resolved
/// the authoritative ballot context before producing an accepted transaction.
pub fn authenticate_lifecycle_certificate(
    app: &AppState,
    transaction: &TransactionEntrypoint,
    routing_plan: &RoutingPlan,
) -> Result<(), String> {
    if !matches!(routing_plan, RoutingPlan::Single(_)) {
        return Err(
            "multi-route transaction admission is unsupported by the current consensus driver"
                .to_owned(),
        );
    }
    let Some(signed) = lifecycle_input(transaction) else {
        return Ok(());
    };
    let certificate = certificate(signed)
        .ok_or_else(|| "lifecycle instruction must be one exact certificate".to_owned())?;
    let global_route = resolve_torii_route_for_dataspace_id(app, DataSpaceId::UNIVERSAL)
        .map_err(|error| format!("lifecycle global route is unavailable: {error}"))?;
    if routing_plan != &RoutingPlan::single(global_route) {
        return Err(
            "lifecycle certificate requires the exact single global control route".to_owned(),
        );
    }
    let (_parent_hash, roster) = app
        .state
        .verify_next_height_threshold_key_lifecycle_certificate_v1(certificate)?;
    let route = app
        .state
        .resolve_route_authority(iroha_core::state::LaneAuthorityRoute::new(
            global_route.lane_id,
            global_route.dataspace_id,
        ))
        .map_err(|error| format!("lifecycle route authority is unavailable: {error}"))?;
    let local = app
        .local_peer_id
        .as_ref()
        .ok_or_else(|| "lifecycle ingress has no local validator identity".to_owned())?;
    if !roster.contains(local)
        || !route.validators().contains(local)
        || route
            .validators()
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            != roster.iter().collect::<std::collections::BTreeSet<_>>()
    {
        return Err(
            "lifecycle ingress does not own the authenticated global control route".to_owned(),
        );
    }
    Ok(())
}

/// The physical admission of [`submit`] for one input of a shared admission.
///
/// [`requires_separate_batch_admission`] ruled out both lifecycle instructions
/// and committed replay on this immutable entrypoint. The push evaluates against the
/// admission's committed view under its lifecycle fence.
pub(crate) fn admit_in_admission(
    app: &SharedAppState,
    admission: &mut iroha_core::queue::IngressAdmission<'_, '_>,
    accepted: iroha_core::tx::AcceptedTransaction<'static>,
    routing_plan: RoutingPlan,
) -> Result<RoutingDecision, Error> {
    require_current_transaction_route(&routing_plan)?;
    authenticate_lifecycle_certificate(app, accepted.entrypoint(), &routing_plan)
        .map_err(|message| Error::Query(iroha_data_model::ValidationFail::NotPermitted(message)))?;
    routing::push_accepted_transaction_in_admission(
        &app.queue,
        &app.state,
        admission,
        accepted,
        routing_plan,
    )
}

pub async fn submit(
    app: SharedAppState,
    accepted: iroha_core::tx::AcceptedTransaction<'static>,
    routing_plan: RoutingPlan,
    minimal_response: bool,
    format: ResponseFormat,
) -> Response {
    let entrypoint_hash = accepted.entrypoint().hash();
    let signed_hash = signed_transaction_hash_for_entrypoint(accepted.entrypoint());
    let permit =
        match try_acquire_transaction_ingress_compute(&app.transaction_ingress_compute_inflight) {
            Ok(permit) => permit,
            Err(error) => return error.into_response(),
        };
    let worker_app = app.clone();
    let result = run_transaction_ingress_compute_job(
        permit,
        "ordinary_transaction_admission_worker_failed",
        move || {
            require_current_transaction_route(&routing_plan)?;
            authenticate_lifecycle_certificate(&worker_app, accepted.entrypoint(), &routing_plan)
                .map_err(|message| {
                Error::Query(iroha_data_model::ValidationFail::NotPermitted(message))
            })?;
            if !worker_app.queue.is_expired(&accepted)
                && contains_exact_committed_input(&worker_app.state, accepted.entrypoint())?
            {
                return validate_retry_route(&worker_app, &accepted, &routing_plan);
            }
            routing::push_accepted_transaction_for_ingress_with_routing_plan(
                &(worker_app.queue),
                &(worker_app.state),
                accepted,
                Some(routing_plan),
            )
        },
    )
    .await;
    match result {
        Ok((route, _permit)) => transaction_submission_response(
            &app,
            entrypoint_hash,
            signed_hash,
            route,
            "local",
            minimal_response,
            format,
        ),
        Err(error) => error.into_response(),
    }
}
