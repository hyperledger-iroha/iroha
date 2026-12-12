//! SoraFS-related helpers exposed by Torii.
/// HTTP response header identifying content served by a SoraFS gateway.
pub(crate) const HEADER_SORA_CONTENT_CID: &str = "sora-content-cid";

pub mod admission;
pub mod alias_cache;
#[cfg(feature = "app_api")]
pub mod api;
mod authority_auth;
pub mod blinded;
#[cfg(all(test, feature = "app_api"))]
pub mod concurrency;
#[cfg(feature = "app_api")]
pub mod delegated_routing;
pub mod discovery;
#[cfg(feature = "app_api")]
pub(crate) mod evidence_viewer_api;
#[cfg(feature = "app_api")]
pub(crate) mod evidence_viewer_runtime;
pub mod gateway;
#[cfg(feature = "app_api")]
pub(crate) mod gateway_compliance_api;
pub(crate) mod gateway_errors;
pub mod gc;
#[cfg(feature = "app_api")]
pub(crate) mod hedging_billing_api;
pub mod hosts;
pub mod limits;
#[cfg(feature = "app_api")]
pub mod moderation_runtime;
#[cfg(feature = "app_api")]
pub mod native_transaction_signer;
#[cfg(feature = "app_api")]
pub(crate) mod orderbook_runtime;
#[cfg(any(feature = "app_api", test))]
pub(crate) mod orderbook_worker;
#[cfg(feature = "app_api")]
pub mod pop_api;
pub mod por;
#[cfg(feature = "app_api")]
pub mod potr_signing;
pub(crate) mod provider_attestation;
pub(crate) mod provider_source;
pub(crate) mod public_gateway;
#[cfg(feature = "app_api")]
pub(crate) mod publisher;
#[cfg(all(test, feature = "app_api"))]
pub mod quota;
#[cfg(feature = "app_api")]
pub mod registry;
#[cfg(feature = "app_api")]
pub(crate) mod reserve_api;
#[cfg(feature = "app_api")]
pub(crate) mod reserve_runtime;
#[cfg(any(feature = "app_api", test))]
pub(crate) mod reserve_worker;
pub mod site;
#[cfg(feature = "app_api")]
pub mod stream_token_admission;
#[cfg(feature = "app_api")]
pub(crate) mod stream_token_cleanup;
#[cfg(feature = "app_api")]
pub(crate) mod stream_token_runtime;
pub mod token;
pub use admission::{
    AdmissionRegistry, AdmissionRegistryError, AdmissionRegistryUpdateError,
    ProviderAdmissionAdvertError,
};
pub use alias_cache::{
    AliasCacheEnforcement, AliasCachePolicy, AliasCachePolicyExt, AliasCachePolicyHttpExt,
    AliasProofError, AliasProofEvaluation, AliasProofEvaluationExt, AliasProofState, CacheDecision,
    CacheDecisionOutcome, GovernanceAssessment, SuccessorAssessment, decode_alias_proof,
    decode_alias_proof_untrusted_signers, enforcement_from_config, policy_from_config,
    unix_now_secs,
};
pub use blinded::{
    BLINDED_CID_LEN, BlindedCidResolver, ResolveError as BlindedResolveError, SaltSchedule,
    SaltScheduleError,
};
#[cfg(all(test, feature = "app_api"))]
pub(crate) use concurrency::{StreamTokenConcurrencyPermit, StreamTokenConcurrencyTracker};
pub use discovery::{
    ProviderAdvertCache, ReplayCheckpointError, capability_name, parse_capability_name,
};
#[cfg(feature = "app_api")]
pub use gc::GcSweeperRuntime;
pub use hosts::{HostMappingInput, HostMappingSummary};
pub use limits::{
    QuotaExceeded, SorafsAction, SorafsQuotaConfig, SorafsQuotaEnforcer, SorafsQuotaWindow,
};
#[cfg(feature = "app_api")]
pub use por::{
    DrandHttpRandomnessProvider, PorAutomationError, PorCoordinatorRuntime, PorStorage,
    RandomnessProvider, VerifiedVrfProvider, VrfError, VrfProvider,
};
pub use por::{PorCoordinator, PorCoordinatorError, PorStatusFilter};
#[cfg(feature = "app_api")]
pub use potr_signing::{
    PotrAdmissionMaterialResolverV1, PotrAdmissionReaderError, PotrAdmissionReaderV1,
    PotrAdmissionRegistryResolverV1, PotrAdmissionSnapshotV1,
    PotrFinalizedAdmissionReaderConfigError, PotrFinalizedAdmissionReaderV1,
    PotrFinalizedPolicySnapshotV1, PotrFinalizedPolicySourceV1, PotrGatewaySignerV1,
    PotrProviderSignerV1, PotrRuntimeProviderBindingV1, PotrRuntimeProviderQualificationV1,
    PotrRuntimeReaderBindingsV1, PotrRuntimeSignerConfigError, PotrRuntimeSignerRolesV1,
    PotrRuntimeSignersV1, PotrSignerServiceError, PotrStateFinalizedPolicySourceV1,
};
#[cfg(all(test, feature = "app_api"))]
pub(crate) use quota::{StreamTokenQuotaError, StreamTokenQuotaTracker};
pub use sorafs_manifest::{
    capacity::ReplicationOrderV1,
    provider_advert::{EndpointKind, TransportProtocol},
};
#[cfg(feature = "app_api")]
pub use sorafs_node::{
    PotrAdmissionPolicyBindingError, PotrAdmissionPolicyBindingV1, PotrAdmissionPolicyProgressError,
};
#[cfg(feature = "app_api")]
pub use stream_token_admission::{
    StreamTokenAdmissionCaptureV1, StreamTokenGatewayAdmissionProviderV1,
    StreamTokenGatewayReconciliationReadV1, StreamTokenReconciliationOutcomeV1,
    StreamTokenReputationDeliveryV1,
};
#[cfg(any(test, feature = "test-fixtures"))]
pub use token::native_issuer_test_fixture;
#[cfg(test)]
pub(crate) use token::signer_test_support;
pub(crate) use token::{
    MAX_CLIENT_ID_BYTES, MAX_NONCE_BYTES, MAX_STREAM_TOKEN_BASE64_BYTES, StreamTokenQuotaSubject,
};
pub use token::{
    StreamTokenApprovedCustodyAnchorV1, StreamTokenHeaderError, StreamTokenIssuer,
    StreamTokenIssuerError, StreamTokenObserverReplyV1, StreamTokenSignerCallErrorV1,
    StreamTokenSignerClientV1, StreamTokenSignerPinsV1, StreamTokenSignerReceiptV1,
    StreamTokenStateObserverClientV1, TokenOverrides, decode_token_base64, encode_token_base64,
};

/// Whether local queue or pipeline-cache evidence shows the transaction may still land.
///
/// Such evidence blocks every absence-based resubmission decision.
#[cfg(feature = "app_api")]
pub(crate) fn pending_evidence_blocks_absence_retry(
    queue_pending: bool,
    cache_kind: Option<crate::PipelineStatusKind>,
) -> bool {
    queue_pending
        || matches!(
            cache_kind,
            Some(
                crate::PipelineStatusKind::Queued
                    | crate::PipelineStatusKind::Approved
                    | crate::PipelineStatusKind::Committed
                    | crate::PipelineStatusKind::Applied
            )
        )
}
/// Return the retained signed-transaction digest only when it binds the retained bytes exactly.
#[cfg(feature = "app_api")]
pub(crate) fn retained_transaction_digest(
    retained_digest: Option<[u8; 32]>,
    signed_transaction_bytes: Option<&[u8]>,
) -> Option<[u8; 32]> {
    let retained_digest = retained_digest.filter(|digest| *digest != [0; 32])?;
    let signed_transaction_bytes = signed_transaction_bytes?;
    (*blake3::hash(signed_transaction_bytes).as_bytes() == retained_digest)
        .then_some(retained_digest)
}

/// Live admission of a transaction that one of SoraFS's own forwarders signed and submits.
#[cfg(feature = "app_api")]
pub(crate) enum ForwardedAdmission {
    /// Admitted; the forwarder routes and submits it.
    Accepted(iroha_core::tx::AcceptedTransaction<'static>),
    /// Core's completed verdict on the transaction itself: the forwarder may mark its
    /// operation rejected durably.
    Rejected,
    /// The verdict is still open (this node cannot read a committed crypto policy, its
    /// network time is unhealthy, ingress is closed): the operation stays as it is and is
    /// retried.
    Deferred,
}

/// Admit a transaction a SoraFS forwarder signed and classify a refusal.
///
/// Only [`ForwardedAdmission::Rejected`] lets a forwarder mark its operation rejected
/// (`specs/account_id_commitment.md` section 5.3; review round 3B, F1).
#[cfg(feature = "app_api")]
pub(crate) fn admit_forwarded_transaction(
    state: &crate::SharedAppState,
    transaction: iroha_data_model::transaction::SignedTransaction,
) -> ForwardedAdmission {
    match crate::routing::accept_transaction_for_ingress(
        &state.state,
        transaction,
        &state.telemetry,
    ) {
        Ok(accepted) => ForwardedAdmission::Accepted(accepted),
        Err(error) if forwarded_refusal_is_final(&error) => ForwardedAdmission::Rejected,
        Err(_) => ForwardedAdmission::Deferred,
    }
}

/// Whether an ingress refusal is Core's completed verdict on the transaction itself.
///
/// Unhealthy network time and a creation time in the future describe this node's clock,
/// not the transaction; every error outside `Error::AcceptTransaction` (a deferred
/// admission, closed ingress) leaves the verdict open.
#[cfg(feature = "app_api")]
pub(crate) fn forwarded_refusal_is_final(error: &crate::Error) -> bool {
    matches!(
        error,
        crate::Error::AcceptTransaction(failure)
            if !matches!(
                failure,
                iroha_core::tx::AcceptTransactionFail::NetworkTimeUnhealthy { .. }
                    | iroha_core::tx::AcceptTransactionFail::TransactionInTheFuture { .. }
            )
    )
}

#[cfg(all(test, feature = "app_api"))]
static FORWARDED_REJECTIONS_FOR_TEST: std::sync::Mutex<Vec<(usize, [u8; 32])>> =
    std::sync::Mutex::new(Vec::new());

/// Record that a forwarder entered its durable-rejection branch for `operation_id`.
#[cfg(all(test, feature = "app_api"))]
pub(crate) fn note_forwarded_rejection_for_test(
    state: &crate::SharedAppState,
    operation_id: [u8; 32],
) {
    FORWARDED_REJECTIONS_FOR_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push((std::sync::Arc::as_ptr(state).addr(), operation_id));
}

/// Whether a forwarder on `state` entered its durable-rejection branch for `operation_id`.
#[cfg(all(test, feature = "app_api"))]
pub(crate) fn forwarded_rejection_noted_for_test(
    state: &crate::SharedAppState,
    operation_id: [u8; 32],
) -> bool {
    FORWARDED_REJECTIONS_FOR_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains(&(std::sync::Arc::as_ptr(state).addr(), operation_id))
}

/// One open and one final admission for a forwarder regression: a current transaction on
/// an app without a committed crypto policy, and a correctly signed but long expired
/// transaction on an app that has one.
#[cfg(all(test, feature = "app_api"))]
pub(crate) struct ForwardedAdmissionFixture {
    pub(crate) pristine: crate::SharedAppState,
    pub(crate) deferred: iroha_data_model::transaction::SignedTransaction,
    pub(crate) ready: crate::SharedAppState,
    pub(crate) refused: iroha_data_model::transaction::SignedTransaction,
}

#[cfg(all(test, feature = "app_api"))]
impl ForwardedAdmissionFixture {
    pub(crate) fn new(seed: u8) -> Self {
        use iroha_crypto::{Algorithm, KeyPair};
        use iroha_data_model::{
            account::AccountId,
            isi::Log,
            level::Level,
            transaction::{FeePaymentIntent, TransactionBuilder},
        };
        let pristine = crate::tests_runtime_handlers::mk_app_state_for_tests_with_pre_genesis_world(
            iroha_core::state::World::default(),
        );
        let ready = crate::mk_app_state_for_tests();
        let key = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
        let builder = |app: &crate::SharedAppState| {
            TransactionBuilder::new(
                *app.state.network_id_ref(),
                AccountId::new(key.public_key().clone()),
                FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, "forwarded".to_owned())])
        };
        let deferred = builder(&pristine).sign(key.private_key());
        let mut expired = builder(&ready);
        expired
            .set_creation_time(std::time::Duration::from_secs(1))
            .set_ttl(std::time::Duration::from_secs(1));
        let refused = expired.sign(key.private_key());
        assert!(deferred.verify_signature().is_ok() && refused.verify_signature().is_ok());
        assert!(matches!(
            admit_forwarded_transaction(&pristine, deferred.clone()),
            ForwardedAdmission::Deferred
        ));
        assert!(matches!(
            admit_forwarded_transaction(&ready, refused.clone()),
            ForwardedAdmission::Rejected
        ));
        Self {
            pristine,
            deferred,
            ready,
            refused,
        }
    }
}

/// Unsigned plans for supplemental replication from terminal repair evidence.
#[cfg(feature = "app_api")]
pub(crate) mod repair_plan;

/// Authenticated chunks for current finalized native repair leases.
pub(crate) mod repair_source;

#[cfg(all(test, feature = "app_api"))]
mod forwarded_admission_tests {
    use super::*;

    #[test]
    fn only_a_completed_verdict_on_the_transaction_is_final() {
        use iroha_core::tx::AcceptTransactionFail;
        let fixture = ForwardedAdmissionFixture::new(0xB6);
        let final_error = crate::routing::accept_transaction_for_ingress(
            &fixture.ready.state,
            fixture.refused.clone(),
            &fixture.ready.telemetry,
        )
        .expect_err("an expired transaction is refused");
        assert!(matches!(final_error, crate::Error::AcceptTransaction(_)));
        assert!(forwarded_refusal_is_final(&final_error));
        let open_error = crate::routing::accept_transaction_for_ingress(
            &fixture.pristine.state,
            fixture.deferred.clone(),
            &fixture.pristine.telemetry,
        )
        .expect_err("no committed crypto policy");
        assert!(matches!(
            open_error,
            crate::Error::TransactionAdmissionDeferred(_)
        ));
        assert!(!forwarded_refusal_is_final(&open_error));
        for clock in [
            AcceptTransactionFail::NetworkTimeUnhealthy {
                reason: "unhealthy".to_owned(),
            },
            AcceptTransactionFail::TransactionInTheFuture {
                creation_time_ms: 2,
                now_ms: 1,
                max_clock_drift_ms: 0,
            },
        ] {
            assert!(!forwarded_refusal_is_final(
                &crate::Error::AcceptTransaction(clock)
            ));
        }
    }
}
