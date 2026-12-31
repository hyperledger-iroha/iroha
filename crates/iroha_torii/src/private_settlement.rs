//! Fail-closed Torii boundary for atomic private cross-dataspace settlement.
//!
//! The HTTP layer persists only encrypted sidecars, authenticates the bundle
//! sponsor for uploads, binds auditor access to the exact request-signing key,
//! and returns explicitly allowlisted projections.  It never accepts or emits
//! auditor plaintext or private note openings.  On every shipping route,
//! proof verification, signing and sidecar reads and writes run on the
//! blocking pool under node-local in-flight bounds; excess requests are shed
//! with typed retryable errors.

#[path = "private_settlement_context.rs"]
mod context;
pub use context::handler as handler_context;
#[path = "private_settlement_priced.rs"]
pub(crate) mod priced;

#[cfg(feature = "test-network-private-settlement-route-control")]
#[path = "private_settlement_transparent.rs"]
pub(crate) mod transparent;

use crate::{JsonBody, NoritoJson, SharedAppState, app_auth::VerifiedCanonicalRequest};
use axum::{
    Extension,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use iroha_core::execution_attempt::{ExecutionAttemptError, ExecutionDeferred};
use iroha_core::private_settlement::sidecar_store::{
    admit_private_settlement_provisional_upload_v1,
    recheck_private_settlement_provisional_upload_v1,
};
use iroha_core::private_settlement::{
    PrivateSettlementAvailabilityErrorV1, PrivateSettlementAvailabilitySignerV1,
    PrivateSettlementCommitteeErrorV1, PrivateSettlementFileSidecarStoreV1,
    PrivateSettlementPhaseErrorV1, PrivateSettlementPhaseSignerV1,
    PrivateSettlementReconciliationCandidateV1, PrivateSettlementReconciliationOutcomeV1,
    PrivateSettlementRestrictedSidecarV1, PrivateSettlementSidecarLifecycleV1,
    PrivateSettlementSidecarStoreConfigV1, PrivateSettlementSidecarStoreErrorV1,
    PrivateSettlementSidecarStoreOutcomeV1, fetch_private_settlement_auditor_view_v1,
    fetch_private_settlement_retained_auditor_view_v1,
    fetch_private_settlement_retained_committee_view_v1, private_settlement_carrier_frame_bytes_v1,
    read_private_settlement_policy_v1, validate_private_settlement_committee_authority_v1,
};
use iroha_core::state::{StateReadOnly as _, StorageReadOnly as _, WorldReadOnly as _};
use iroha_crypto::{Hash, PublicKey};
use iroha_data_model::{
    account::AccountId,
    isi::private_settlement::{
        AbortAtomicPrivateSettlementV1, FinalizeAtomicPrivateSettlementV1,
        RegisterAtomicPrivateSettlementPrepareV1,
    },
    nexus::{
        ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1, PrivateSettlementAbortReasonV1,
        PrivateSettlementAuditApprovalAcknowledgementAttestationBodyV1,
        PrivateSettlementAuditApprovalAcknowledgementDigestMaterialV1,
        PrivateSettlementAuditApprovalV1, PrivateSettlementAuditorViewAttestationBodyV1,
        PrivateSettlementAuditorViewDigestMaterialV1, PrivateSettlementPhaseV1,
    },
    parameter::system::resource_coherence::validate_private_settlement_continuation_context,
    privacy::{
        PrivacyProtocolPolicyKeyV1, PrivacyRuntimeProtocolIdV1, PrivateSettlementValidityLimitsV1,
    },
    transaction::{Executable, SignedTransaction},
};
use iroha_futures::supervisor::ShutdownSignal;
use iroha_torii_shared::private_settlement_api::{
    PrivateSettlementAuditApprovalRequestV1, PrivateSettlementAuditApprovalResponseV1,
    PrivateSettlementAuditorCapsuleRequestV1, PrivateSettlementAuditorCapsuleResponseV1,
    PrivateSettlementAvailabilityShareRequestV1, PrivateSettlementAvailabilityShareResponseV1,
    PrivateSettlementBundleReceiptResponseV1, PrivateSettlementBundleStatusResponseV1,
    PrivateSettlementBundleSubmitRequestV1, PrivateSettlementBundleSubmitResponseV1,
    PrivateSettlementCommitVoteRequestV1, PrivateSettlementCommitteeProofResponseV1,
    PrivateSettlementLegStatusResponseV1, PrivateSettlementLegUploadDispositionV1,
    PrivateSettlementLegUploadRequestV1, PrivateSettlementLegUploadResponseV1,
    PrivateSettlementLifecycleDtoV1, PrivateSettlementPhaseCertificateRequestV1,
    PrivateSettlementPhaseCertificateResponseV1, PrivateSettlementPhaseCertificatesResponseV1,
    PrivateSettlementPhaseVoteResponseV1, PrivateSettlementPrepareVoteRequestV1,
    PrivateSettlementRetainedCapsuleRequestV1, PrivateSettlementRetainedCapsuleResponseV1,
    PrivateSettlementRetainedProofRequestV1, PrivateSettlementRetainedProofResponseV1,
};
use std::{
    collections::BTreeMap,
    str::FromStr as _,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Kura-relative owner-only directory for encrypted private-settlement sidecars.
pub const PRIVATE_SETTLEMENT_SIDECAR_DIRECTORY_V1: &str = "private-settlement-sidecars-v1";
const PRIVATE_SETTLEMENT_RECONCILIATION_PAGE_RECORDS_V1: usize = 16;
const PRIVATE_SETTLEMENT_RECONCILIATION_MAX_PAGES_PER_TICK_V1: usize = 16;
const PRIVATE_SETTLEMENT_RECONCILIATION_INTERVAL_V1: Duration = Duration::from_secs(1);

const fn private_settlement_carrier_height_is_live_v1(
    current_height: u64,
    authority_context_height: u64,
    expiry_height: u64,
) -> bool {
    let Some(candidate_height) = current_height.checked_add(1) else {
        return false;
    };
    current_height >= authority_context_height && candidate_height <= expiry_height
}

const fn private_settlement_prepare_registration_height_is_live_v1(
    current_height: u64,
    authority_context_height: u64,
    expiry_height: u64,
) -> bool {
    let Some(finalization_candidate_height) = current_height.checked_add(2) else {
        return false;
    };
    current_height >= authority_context_height && finalization_candidate_height <= expiry_height
}

const fn private_settlement_abort_height_is_admissible_v1(
    current_height: u64,
    authority_context_height: u64,
    expiry_height: u64,
    reason: PrivateSettlementAbortReasonV1,
) -> bool {
    let Some(candidate_height) = current_height.checked_add(1) else {
        return false;
    };
    current_height >= authority_context_height
        && (candidate_height > expiry_height)
            == matches!(reason, PrivateSettlementAbortReasonV1::Expired)
}

fn private_settlement_carrier_within_frame_bound_v1(
    transaction: &SignedTransaction,
    max_signed_transaction_bytes: u64,
) -> Result<bool, ExecutionAttemptError<iroha_data_model::ValidationFail>> {
    let signed_transaction_bytes = private_settlement_carrier_frame_bytes_v1(transaction)?;
    Ok(max_signed_transaction_bytes != 0
        && signed_transaction_bytes <= max_signed_transaction_bytes)
}

fn governed_sidecar_store_config_v1(
    config: &iroha_config::parameters::actual::NexusAtomicPrivateSettlement,
) -> Result<PrivateSettlementSidecarStoreConfigV1, PrivateSettlementSidecarStoreErrorV1> {
    let max_records = usize::try_from(config.sidecar_max_records.get())
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::ConfigurationInvalid)?;
    let max_unbound_records_per_sponsor =
        usize::try_from(config.sidecar_max_unbound_records_per_sponsor.get())
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::ConfigurationInvalid)?;
    PrivateSettlementSidecarStoreConfigV1::new(max_records, config.sidecar_max_total_bytes.get())?
        .with_sponsor_quota(
            max_unbound_records_per_sponsor,
            config.sidecar_max_unbound_bytes_per_sponsor.get(),
        )
}

/// `Retry-After` seconds for a request shed by [`PrivateSettlementRequestAdmissionV1`].
const PRIVATE_SETTLEMENT_SHED_RETRY_AFTER_SECONDS_V1: &str = "1";

/// Why a private-settlement request was shed before any blocking work started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PrivateSettlementSheddingV1 {
    /// Every permit of the request's class is in use on this node.
    Overloaded,
    /// The authenticated account already has its whole in-flight share here.
    AccountBusy,
}

impl PrivateSettlementSheddingV1 {
    fn response(self) -> Response {
        let (status, code) = match self {
            Self::Overloaded => (
                StatusCode::SERVICE_UNAVAILABLE,
                "private_settlement_overloaded",
            ),
            Self::AccountBusy => (
                StatusCode::TOO_MANY_REQUESTS,
                "private_settlement_account_busy",
            ),
        };
        let mut response = error_response(status, code);
        response.headers_mut().insert(
            axum::http::header::RETRY_AFTER,
            axum::http::HeaderValue::from_static(PRIVATE_SETTLEMENT_SHED_RETRY_AFTER_SECONDS_V1),
        );
        response
    }
}

/// Who a private-settlement request is charged to.
#[derive(Clone, Copy)]
enum PrivateSettlementPrincipalV1<'a> {
    /// A canonical-request account: the sponsor routes.
    Account(&'a AccountId),
    /// An operator key: the committee-proof and auditor routes.
    Operator,
    /// No authentication: the bundle-status route.
    Public,
}

/// Node-local in-flight bounds for private-settlement HTTP work.
///
/// Every handler that verifies a proof, signs, reads or writes a sidecar
/// takes one permit before its blocking job starts and holds it until the job
/// ends, even when the client disconnects. Account, operator and public
/// requests draw on separate pools of `max_inflight_requests` permits each, so
/// unauthenticated status polling cannot starve sponsors, committee members or
/// auditors. One account may hold at most `max_inflight_requests_per_account`
/// of the account pool. A request that finds no permit is shed at once with a
/// typed retryable error; nothing queues.
#[derive(Clone)]
struct PrivateSettlementRequestAdmissionV1 {
    accounts: Arc<Semaphore>,
    operators: Arc<Semaphore>,
    public: Arc<Semaphore>,
    max_per_account: usize,
    inflight_by_account: Arc<Mutex<BTreeMap<AccountId, usize>>>,
}

impl PrivateSettlementRequestAdmissionV1 {
    fn new(config: &iroha_config::parameters::actual::NexusAtomicPrivateSettlement) -> Self {
        let permits = |value: std::num::NonZeroU32| {
            usize::try_from(value.get())
                .unwrap_or(usize::MAX)
                .min(Semaphore::MAX_PERMITS)
        };
        let max_inflight = permits(config.max_inflight_requests);
        Self {
            accounts: Arc::new(Semaphore::new(max_inflight)),
            operators: Arc::new(Semaphore::new(max_inflight)),
            public: Arc::new(Semaphore::new(max_inflight)),
            max_per_account: permits(config.max_inflight_requests_per_account),
            inflight_by_account: Arc::new(Mutex::new(BTreeMap::new())),
        }
    }

    fn admit(
        &self,
        principal: PrivateSettlementPrincipalV1<'_>,
    ) -> Result<PrivateSettlementAdmittedV1, PrivateSettlementSheddingV1> {
        let pool = match principal {
            PrivateSettlementPrincipalV1::Account(_) => &self.accounts,
            PrivateSettlementPrincipalV1::Operator => &self.operators,
            PrivateSettlementPrincipalV1::Public => &self.public,
        };
        let permit = Arc::clone(pool)
            .try_acquire_owned()
            .map_err(|_| PrivateSettlementSheddingV1::Overloaded)?;
        let PrivateSettlementPrincipalV1::Account(account) = principal else {
            return Ok(PrivateSettlementAdmittedV1 {
                _account: None,
                _permit: permit,
            });
        };
        let mut inflight = self
            .inflight_by_account
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let held = inflight.get(account).copied().unwrap_or(0);
        if held >= self.max_per_account {
            return Err(PrivateSettlementSheddingV1::AccountBusy);
        }
        inflight.insert(account.clone(), held.saturating_add(1));
        drop(inflight);
        Ok(PrivateSettlementAdmittedV1 {
            _account: Some(PrivateSettlementAccountLeaseV1 {
                account: account.clone(),
                inflight_by_account: Arc::clone(&self.inflight_by_account),
            }),
            _permit: permit,
        })
    }
}

/// One admitted request: its pool permit and, for accounts, its account lease.
///
/// The account lease is declared first so it is released before the permit.
struct PrivateSettlementAdmittedV1 {
    _account: Option<PrivateSettlementAccountLeaseV1>,
    _permit: OwnedSemaphorePermit,
}

/// One unit of an account's in-flight share; dropping it returns the unit.
struct PrivateSettlementAccountLeaseV1 {
    account: AccountId,
    inflight_by_account: Arc<Mutex<BTreeMap<AccountId, usize>>>,
}

impl Drop for PrivateSettlementAccountLeaseV1 {
    fn drop(&mut self) {
        let mut inflight = self
            .inflight_by_account
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(held) = inflight.get_mut(&self.account) {
            *held = held.saturating_sub(1);
            if *held == 0 {
                inflight.remove(&self.account);
            }
        }
    }
}

/// Run admitted work on the blocking pool, off the async executor.
///
/// This follows `execute_admitted_blocking_v1` in `privacy_issuance_api.rs`:
/// the admission guard moves into the worker, so the permit stays held until
/// the work ends even if the client disconnects and this future is dropped.
/// A worker that panics or is cancelled answers 503
/// `private_settlement_service_unavailable`.
async fn run_admitted_blocking_v1<T, F>(
    admitted: PrivateSettlementAdmittedV1,
    work: F,
) -> Result<T, Response>
where
    F: FnOnce() -> Result<T, Response> + Send + 'static,
    T: Send + 'static,
{
    crate::panic_recovery::join_recoverable(crate::panic_recovery::spawn_blocking_recoverable(
        move || {
            let output = work();
            drop(admitted);
            output
        },
    ))
    .await
    .unwrap_or_else(|_| {
        Err(error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "private_settlement_service_unavailable",
        ))
    })
}

/// Route-local durable runtime installed as an Axum extension.
#[derive(Clone)]
pub struct PrivateSettlementToriiRuntimeV1 {
    store: Option<Arc<PrivateSettlementFileSidecarStoreV1>>,
    availability_signer: Option<Arc<PrivateSettlementAvailabilitySignerV1>>,
    phase_signer: Option<Arc<PrivateSettlementPhaseSignerV1>>,
    admission: PrivateSettlementRequestAdmissionV1,
}

impl PrivateSettlementToriiRuntimeV1 {
    /// Open the durable runtime for the built-in private-settlement path on Strict startup.
    ///
    /// This retains the supplied node signers and validates local store custody;
    /// it does not authorize a settlement request. Request admission separately
    /// checks the selected native profile and the exact committed resource policy.
    /// Emergency Fast startup withholds the store and signers, even if
    /// supplied. Signers of either committee suite (BLS-normal or ML-DSA-65)
    /// are accepted.
    pub(crate) fn open(
        state: &iroha_core::state::State,
        kura_root: &std::path::Path,
        withhold_capabilities: bool,
        availability_signer: Option<Arc<PrivateSettlementAvailabilitySignerV1>>,
        phase_signer: Option<Arc<PrivateSettlementPhaseSignerV1>>,
    ) -> Result<Self, PrivateSettlementSidecarStoreErrorV1> {
        let nexus = state.nexus_snapshot();
        let config = nexus.atomic_private_settlement;
        let admission = PrivateSettlementRequestAdmissionV1::new(&config);
        if withhold_capabilities {
            return Ok(Self {
                store: None,
                availability_signer: None,
                phase_signer: None,
                admission,
            });
        }
        if availability_signer.is_none() || phase_signer.is_none() {
            return Err(PrivateSettlementSidecarStoreErrorV1::ConfigurationInvalid);
        }
        let root = kura_root.join(PRIVATE_SETTLEMENT_SIDECAR_DIRECTORY_V1);
        let store = PrivateSettlementFileSidecarStoreV1::open(
            root,
            governed_sidecar_store_config_v1(&config)?,
        )?;
        Ok(Self {
            store: Some(Arc::new(store)),
            availability_signer,
            phase_signer,
            admission,
        })
    }

    #[expect(
        clippy::result_large_err,
        reason = "HTTP rejections retain the complete Axum response at this transport boundary."
    )]
    fn store(&self) -> Result<Arc<PrivateSettlementFileSidecarStoreV1>, Response> {
        self.store
            .clone()
            .ok_or_else(private_settlement_unavailable)
    }

    #[expect(
        clippy::result_large_err,
        reason = "HTTP rejections retain the complete Axum response at this transport boundary."
    )]
    fn availability_signer(&self) -> Result<Arc<PrivateSettlementAvailabilitySignerV1>, Response> {
        self.availability_signer
            .clone()
            .ok_or_else(private_settlement_unavailable)
    }

    #[expect(
        clippy::result_large_err,
        reason = "HTTP rejections retain the complete Axum response at this transport boundary."
    )]
    fn phase_signer(&self) -> Result<Arc<PrivateSettlementPhaseSignerV1>, Response> {
        self.phase_signer
            .clone()
            .ok_or_else(private_settlement_unavailable)
    }

    /// Admit `work` for `principal` and run it on the blocking pool.
    ///
    /// A shed request answers 503 `private_settlement_overloaded` or 429
    /// `private_settlement_account_busy`, both with `Retry-After`, before any
    /// work starts.
    async fn run_blocking<T, F>(
        &self,
        principal: PrivateSettlementPrincipalV1<'_>,
        work: F,
    ) -> Result<T, Response>
    where
        F: FnOnce() -> Result<T, Response> + Send + 'static,
        T: Send + 'static,
    {
        let admitted = self
            .admission
            .admit(principal)
            .map_err(PrivateSettlementSheddingV1::response)?;
        run_admitted_blocking_v1(admitted, work).await
    }

    fn reconciliation_store(&self) -> Option<Arc<PrivateSettlementFileSidecarStoreV1>> {
        self.store.clone()
    }
}

#[cfg(test)]
mod runtime_startup_tests {
    use super::*;
    use iroha_core::{kura::Kura, query::store::LiveQueryStore, state::World};
    use iroha_crypto::{Algorithm, KeyPair};

    fn state() -> iroha_core::state::State {
        iroha_core::state::State::new_for_testing(
            World::default(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        )
    }

    fn signers() -> (
        Arc<PrivateSettlementAvailabilitySignerV1>,
        Arc<PrivateSettlementPhaseSignerV1>,
    ) {
        let key_pair = KeyPair::from_seed(vec![0x75; 32], Algorithm::BlsNormal);
        (
            Arc::new(
                PrivateSettlementAvailabilitySignerV1::new(key_pair.clone())
                    .expect("native availability signer"),
            ),
            Arc::new(PrivateSettlementPhaseSignerV1::new(key_pair).expect("native phase signer")),
        )
    }

    #[test]
    fn emergency_fast_withholds_supplied_runtime_capabilities() {
        let state = state();
        let directory = tempfile::tempdir().expect("temporary Kura root");
        let (availability, phase) = signers();
        for supplied in [false, true] {
            let runtime = PrivateSettlementToriiRuntimeV1::open(
                &state,
                directory.path(),
                true,
                supplied.then(|| availability.clone()),
                supplied.then(|| phase.clone()),
            )
            .expect("Emergency Fast retains an unavailable runtime");
            assert!(runtime.store.is_none());
            assert!(runtime.availability_signer.is_none());
            assert!(runtime.phase_signer.is_none());
            assert!(runtime.reconciliation_store().is_none());
            assert_eq!(runtime.store().unwrap_err().status(), StatusCode::NOT_FOUND);
            assert_eq!(
                runtime.availability_signer().unwrap_err().status(),
                StatusCode::NOT_FOUND
            );
            assert_eq!(
                runtime.phase_signer().unwrap_err().status(),
                StatusCode::NOT_FOUND
            );
            assert!(
                !directory
                    .path()
                    .join(PRIVATE_SETTLEMENT_SIDECAR_DIRECTORY_V1)
                    .exists(),
                "Emergency Fast must not create the durable sidecar store"
            );
        }
    }

    #[test]
    fn empty_reconciliation_page_needs_only_the_published_height() {
        let state = state();
        let expected = state.committed_height() as u64;
        std::thread::scope(|scope| {
            state.with_held_header_for_reader_test(|_| {
                let (tx, rx) = std::sync::mpsc::channel();
                let state = &state;
                scope.spawn(move || {
                    let result =
                        snapshot_private_settlement_reconciliation_work_v1(state, Vec::new())
                            .map(|(height, work)| (height, work.len()));
                    let _ = tx.send(result);
                });
                assert_eq!(
                    rx.recv_timeout(crate::test_utils::HANG_LIMIT),
                    Ok(Ok((expected, 0)))
                );
            });
        });
    }

    #[test]
    fn reconciliation_page_job_is_synchronous_and_owns_the_page_read() {
        // The tick hands this whole function to a blocking worker; it needs no
        // async runtime, so the page read and the State snapshot never run on
        // the executor.
        let state = state();
        let directory = tempfile::tempdir().expect("temporary sidecar directory");
        let store_root = directory.path().join("restricted-sidecars");
        let config = PrivateSettlementSidecarStoreConfigV1::new(4, 1024 * 1024)
            .expect("bounded sidecar configuration");
        let store = PrivateSettlementFileSidecarStoreV1::open(&store_root, config)
            .expect("open empty sidecar store");
        // An idle tick must finish without acquiring the published journal
        // or falling back to the blocking World reader during publication.
        std::thread::scope(|scope| {
            state.with_held_view_publication_for_reader_test(|_| {
                let (tx, rx) = std::sync::mpsc::channel();
                let (store, state) = (&store, &state);
                scope.spawn(move || {
                    let _ = tx.send(reconcile_private_settlement_page_v1(store, state, None));
                });
                assert_eq!(rx.recv_timeout(crate::test_utils::HANG_LIMIT), Ok(Ok(None)));
            });
        });
    }

    #[test]
    fn strict_startup_requires_both_supplied_signers_before_opening_store() {
        let state = state();
        let directory = tempfile::tempdir().expect("temporary Kura root");
        let (availability, phase) = signers();
        for (has_availability, has_phase) in [(false, false), (true, false), (false, true)] {
            assert!(matches!(
                PrivateSettlementToriiRuntimeV1::open(
                    &state,
                    directory.path(),
                    false,
                    has_availability.then(|| availability.clone()),
                    has_phase.then(|| phase.clone()),
                ),
                Err(PrivateSettlementSidecarStoreErrorV1::ConfigurationInvalid)
            ));
            assert!(
                !directory
                    .path()
                    .join(PRIVATE_SETTLEMENT_SIDECAR_DIRECTORY_V1)
                    .exists(),
                "missing node signers must be rejected before durable-store creation"
            );
        }
    }

    #[test]
    fn strict_startup_retains_original_signers_and_exclusive_store_custody() {
        let state = state();
        let directory = tempfile::tempdir().expect("temporary Kura root");
        // Match the spelling supplied to the native store, including the
        // verbatim drive prefix returned by Windows canonicalization.
        let kura_root = directory.path().canonicalize().expect("resolve Kura root");
        let (availability, phase) = signers();
        let open = || {
            PrivateSettlementToriiRuntimeV1::open(
                &state,
                &kura_root,
                false,
                Some(availability.clone()),
                Some(phase.clone()),
            )
        };
        let runtime = open().expect("built-in Strict runtime opens without an enable flag");
        assert!(Arc::ptr_eq(
            runtime.availability_signer.as_ref().unwrap(),
            &availability
        ));
        assert!(Arc::ptr_eq(runtime.phase_signer.as_ref().unwrap(), &phase));
        assert_eq!(
            runtime.store().unwrap().root(),
            directory
                .path()
                .join(PRIVATE_SETTLEMENT_SIDECAR_DIRECTORY_V1)
                .canonicalize()
                .unwrap()
        );
        assert!(matches!(
            open(),
            Err(PrivateSettlementSidecarStoreErrorV1::StoreAlreadyOpen)
        ));
        drop(runtime);
        let reopened = open().expect("dropping the runtime releases the original durable lease");
        assert!(reopened.store().is_ok());
    }

    #[test]
    fn strict_startup_rejects_invalid_durable_store_root() {
        let state = state();
        let directory = tempfile::tempdir().expect("temporary Kura root");
        let root = directory
            .path()
            .join(PRIVATE_SETTLEMENT_SIDECAR_DIRECTORY_V1);
        std::fs::write(&root, b"not a store directory").expect("invalid existing store root");
        let (availability, phase) = signers();
        assert!(matches!(
            PrivateSettlementToriiRuntimeV1::open(
                &state,
                directory.path(),
                false,
                Some(availability),
                Some(phase),
            ),
            Err(PrivateSettlementSidecarStoreErrorV1::Corrupt)
        ));
        assert_eq!(std::fs::read(root).unwrap(), b"not a store directory");
    }
}

#[cfg(test)]
mod request_admission_tests {
    use std::num::NonZeroU32;

    use iroha_crypto::{Algorithm, KeyPair};

    use super::*;

    fn admission(max_inflight: u32, per_account: u32) -> PrivateSettlementRequestAdmissionV1 {
        PrivateSettlementRequestAdmissionV1::new(
            &iroha_config::parameters::actual::NexusAtomicPrivateSettlement {
                max_inflight_requests: NonZeroU32::new(max_inflight).expect("non-zero bound"),
                max_inflight_requests_per_account: NonZeroU32::new(per_account)
                    .expect("non-zero bound"),
                ..iroha_config::parameters::actual::NexusAtomicPrivateSettlement::default()
            },
        )
    }

    fn account(seed: u8) -> AccountId {
        AccountId::new(
            KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
                .public_key()
                .clone(),
        )
    }

    async fn refusal(response: Response) -> (StatusCode, Option<String>, String) {
        let status = response.status();
        let retry_after = response
            .headers()
            .get(axum::http::header::RETRY_AFTER)
            .map(|value| value.to_str().expect("ASCII Retry-After").to_owned());
        let body = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .expect("bounded refusal body");
        let envelope = crate::decode_error_envelope(&body, crate::ResponseFormat::Json)
            .expect("typed refusal envelope");
        (status, retry_after, envelope.code().to_owned())
    }

    #[test]
    fn one_account_is_capped_while_other_accounts_and_classes_proceed() {
        let admission = admission(3, 2);
        let (busy, other) = (account(1), account(2));
        let first = admission
            .admit(PrivateSettlementPrincipalV1::Account(&busy))
            .expect("first request of the busy account");
        let _second = admission
            .admit(PrivateSettlementPrincipalV1::Account(&busy))
            .expect("second request of the busy account");
        assert_eq!(
            admission
                .admit(PrivateSettlementPrincipalV1::Account(&busy))
                .err(),
            Some(PrivateSettlementSheddingV1::AccountBusy),
            "the account's own share is exhausted"
        );
        let _other = admission
            .admit(PrivateSettlementPrincipalV1::Account(&other))
            .expect("another account proceeds while the first is capped");
        assert_eq!(
            admission
                .admit(PrivateSettlementPrincipalV1::Account(&account(3)))
                .err(),
            Some(PrivateSettlementSheddingV1::Overloaded),
            "the account pool is exhausted"
        );
        let _operator = admission
            .admit(PrivateSettlementPrincipalV1::Operator)
            .expect("operator requests draw on their own pool");
        let _public = admission
            .admit(PrivateSettlementPrincipalV1::Public)
            .expect("public requests draw on their own pool");
        drop(first);
        let _again = admission
            .admit(PrivateSettlementPrincipalV1::Account(&busy))
            .expect("a finished request returns its permit and account unit");
    }

    #[test]
    fn released_account_units_leave_no_entries_behind() {
        let admission = admission(4, 2);
        let sponsor = account(4);
        let guards = [
            admission.admit(PrivateSettlementPrincipalV1::Account(&sponsor)),
            admission.admit(PrivateSettlementPrincipalV1::Account(&sponsor)),
        ];
        assert!(guards.iter().all(Result::is_ok));
        assert_eq!(
            admission
                .inflight_by_account
                .lock()
                .expect("account map")
                .get(&sponsor),
            Some(&2)
        );
        drop(guards);
        assert!(
            admission
                .inflight_by_account
                .lock()
                .expect("account map")
                .is_empty(),
            "the per-account map is bounded by the requests in flight"
        );
        assert_eq!(admission.accounts.available_permits(), 4);
    }

    #[tokio::test]
    async fn shed_requests_answer_typed_retryable_refusals() {
        assert_eq!(
            refusal(PrivateSettlementSheddingV1::Overloaded.response()).await,
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Some("1".to_owned()),
                "private_settlement_overloaded".to_owned()
            )
        );
        assert_eq!(
            refusal(PrivateSettlementSheddingV1::AccountBusy.response()).await,
            (
                StatusCode::TOO_MANY_REQUESTS,
                Some("1".to_owned()),
                "private_settlement_account_busy".to_owned()
            )
        );
    }

    #[tokio::test]
    async fn admission_refusals_keep_their_typed_codes() {
        assert_eq!(
            refusal(map_store_error(
                PrivateSettlementSidecarStoreErrorV1::SponsorQuotaExceeded
            ))
            .await,
            (
                StatusCode::TOO_MANY_REQUESTS,
                None,
                "private_settlement_sponsor_quota_exceeded".to_owned()
            )
        );
        assert_eq!(
            refusal(map_store_error(
                PrivateSettlementSidecarStoreErrorV1::NotAdmissible
            ))
            .await,
            (
                StatusCode::FORBIDDEN,
                None,
                "private_settlement_upload_not_admissible".to_owned()
            )
        );
        for (inner, status, retry_after, code) in [
            (
                PrivateSettlementSidecarStoreErrorV1::SponsorQuotaExceeded,
                StatusCode::TOO_MANY_REQUESTS,
                None,
                "private_settlement_sponsor_quota_exceeded",
            ),
            (
                PrivateSettlementSidecarStoreErrorV1::CapacityExceeded,
                StatusCode::INSUFFICIENT_STORAGE,
                None,
                "private_settlement_capacity_exceeded",
            ),
            (
                PrivateSettlementSidecarStoreErrorV1::Conflict,
                StatusCode::CONFLICT,
                None,
                "private_settlement_conflict",
            ),
            (
                PrivateSettlementSidecarStoreErrorV1::Unavailable,
                StatusCode::NOT_FOUND,
                None,
                "private_settlement_unavailable",
            ),
            (
                PrivateSettlementSidecarStoreErrorV1::AdmissionPending,
                StatusCode::SERVICE_UNAVAILABLE,
                Some("1".to_owned()),
                "private_settlement_admission_pending",
            ),
        ] {
            assert_eq!(
                refusal(map_store_error(inner)).await,
                (status, retry_after.clone(), code.to_owned()),
                "the store refusal keeps its typed code"
            );
            assert_eq!(
                refusal(map_availability_error(inner.into())).await,
                (status, retry_after, code.to_owned()),
                "a refusal from persist_and_sign keeps the store's typed code"
            );
        }
    }

    #[tokio::test]
    async fn blocking_work_holds_its_permit_until_it_ends() {
        let admission = admission(1, 1);
        let guard = admission
            .admit(PrivateSettlementPrincipalV1::Public)
            .expect("the only public permit");
        let probe = admission.clone();
        let during = run_admitted_blocking_v1(guard, move || {
            Ok(probe.admit(PrivateSettlementPrincipalV1::Public).err())
        })
        .await
        .expect("blocking job completes");
        assert_eq!(
            during,
            Some(PrivateSettlementSheddingV1::Overloaded),
            "the running job still holds its permit"
        );
        assert!(
            admission
                .admit(PrivateSettlementPrincipalV1::Public)
                .is_ok(),
            "the permit returns when the job ends"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_panicking_job_answers_503_and_returns_its_permit() {
        let admission = admission(1, 1);
        let sponsor = account(5);
        let guard = admission
            .admit(PrivateSettlementPrincipalV1::Account(&sponsor))
            .expect("the only account permit");
        let failed = run_admitted_blocking_v1(guard, || -> Result<(), Response> {
            panic!("injected private-settlement worker panic")
        })
        .await
        .expect_err("a panicking job fails closed");
        assert_eq!(
            refusal(failed).await,
            (
                StatusCode::SERVICE_UNAVAILABLE,
                None,
                "private_settlement_service_unavailable".to_owned()
            )
        );
        assert!(
            admission
                .admit(PrivateSettlementPrincipalV1::Account(&sponsor))
                .is_ok(),
            "the permit and account unit return after a panic"
        );
    }
}

#[cfg(test)]
mod governed_sidecar_store_config_tests {
    use std::num::{NonZeroU32, NonZeroU64};

    use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
    use iroha_data_model::{
        Level, NetworkId,
        account::AccountId,
        block::BlockHeader,
        isi::Log,
        nexus::{
            ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1, PRIVATE_SETTLEMENT_XCHACHA_NONCE_BYTES_V1,
            PrivateSettlementAuditAadV1, PrivateSettlementAuditCapsuleV1,
            PrivateSettlementCapsulePaddingV1, PrivateSettlementRouteV1,
        },
        transaction::{FeePaymentIntent, TransactionBuilder},
    };
    use iroha_model_base::{topology::DataSpaceId, topology::LaneId};

    use super::*;

    #[test]
    fn governed_limits_are_forwarded_exactly() {
        let config = iroha_config::parameters::actual::NexusAtomicPrivateSettlement {
            sidecar_max_records: NonZeroU32::new(17).expect("non-zero record bound"),
            sidecar_max_total_bytes: NonZeroU64::new(23 * 1024 * 1024)
                .expect("non-zero byte bound"),
            sidecar_max_unbound_records_per_sponsor: NonZeroU32::new(5)
                .expect("non-zero sponsor record bound"),
            sidecar_max_unbound_bytes_per_sponsor: NonZeroU64::new(7 * 1024 * 1024)
                .expect("non-zero sponsor byte bound"),
            ..iroha_config::parameters::actual::NexusAtomicPrivateSettlement::default()
        };

        let store = governed_sidecar_store_config_v1(&config).expect("bounded store config");
        assert_eq!(store.max_records(), 17);
        assert_eq!(store.max_total_bytes(), 23 * 1024 * 1024);
        assert_eq!(store.max_unbound_records_per_sponsor(), 5);
        assert_eq!(store.max_unbound_bytes_per_sponsor(), 7 * 1024 * 1024);
    }

    #[test]
    fn share_retention_must_equal_expiry_plus_the_governed_window() {
        assert!(retention_is_governed_v1(4_116, 20, 4_096));
        assert!(!retention_is_governed_v1(4_115, 20, 4_096));
        assert!(
            !retention_is_governed_v1(4_117, 20, 4_096),
            "a longer uploader-chosen custody period is refused"
        );
        assert!(
            !retention_is_governed_v1(u64::MAX, u64::MAX, 1),
            "an overflowing governed retention admits nothing"
        );
    }

    #[test]
    fn capsule_bound_counts_the_complete_canonical_envelope() {
        let capsule = PrivateSettlementAuditCapsuleV1 {
            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
            aad: PrivateSettlementAuditAadV1 {
                network_id: NetworkId::from_genesis_hash(
                    HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(b"capsule bound")),
                ),
                bundle_id: Hash::new(b"capsule-bound-bundle"),
                leg_ordinal: 0,
                route: PrivateSettlementRouteV1 {
                    dataspace_id: DataSpaceId::new(7),
                    lane_id: LaneId::SINGLE,
                    lane_incarnation: Hash::new(b"capsule-bound-incarnation"),
                },
                authority_digest: Hash::new(b"capsule-bound-authority"),
                authority_context_height: 1,
                audit_policy_digest: Hash::new(b"capsule-bound-policy"),
                audit_key_epoch: 1,
                plaintext_commitment: Hash::new(b"capsule-bound-plaintext"),
            },
            padding: PrivateSettlementCapsulePaddingV1::KiB4,
            nonce: [0; PRIVATE_SETTLEMENT_XCHACHA_NONCE_BYTES_V1],
            ciphertext: vec![0; PrivateSettlementCapsulePaddingV1::KiB4.ciphertext_bytes()],
            wrapped_deks: Vec::new(),
        };
        let ciphertext_only_bound = u64::try_from(capsule.ciphertext.len()).expect("fits u64");
        assert!(
            !audit_capsule_within_canonical_bound(&capsule, ciphertext_only_bound),
            "the AAD, nonce, padding tag, and recipient inventory must count against the bound"
        );
        let canonical_bound = u64::try_from(
            norito::encode_canonical(&capsule)
                .expect("capsule encodes")
                .len(),
        )
        .expect("fits u64");
        assert!(audit_capsule_within_canonical_bound(
            &capsule,
            canonical_bound
        ));
    }

    #[test]
    fn deployment_auditor_floor_is_enforced() {
        assert!(audit_threshold_meets_governed_floor(1, 1));
        assert!(audit_threshold_meets_governed_floor(3, 2));
        assert!(!audit_threshold_meets_governed_floor(1, 2));
    }

    #[test]
    fn carrier_ingress_reserves_one_block_before_expiry() {
        assert!(!private_settlement_carrier_height_is_live_v1(9, 10, 20));
        assert!(private_settlement_carrier_height_is_live_v1(10, 10, 20));
        assert!(private_settlement_carrier_height_is_live_v1(19, 10, 20));
        assert!(!private_settlement_carrier_height_is_live_v1(20, 10, 20));
        assert!(!private_settlement_carrier_height_is_live_v1(21, 10, 20));
        assert!(!private_settlement_carrier_height_is_live_v1(
            u64::MAX,
            10,
            u64::MAX,
        ));
    }

    #[test]
    fn late_prepare_certificate_handoff_is_only_a_registered_repair_in_the_commit_window() {
        use PhaseCertificateHandoffV1::{Ordinary, RegisteredPrepareRepair};
        let (prepare_deadline, commit_deadline) = (20, 30);
        // The vote column is the vote routes' rule: no Prepare vote after the
        // Prepare deadline, although the registered Prepare QC is still handed off.
        for (phase, height, expected, vote) in [
            (PrivateSettlementPhaseV1::Prepare, 20, Some(Ordinary), true),
            (
                PrivateSettlementPhaseV1::Prepare,
                21,
                Some(RegisteredPrepareRepair),
                false,
            ),
            (
                PrivateSettlementPhaseV1::Prepare,
                30,
                Some(RegisteredPrepareRepair),
                false,
            ),
            (PrivateSettlementPhaseV1::Prepare, 31, None, false),
            (PrivateSettlementPhaseV1::Commit, 20, Some(Ordinary), true),
            (PrivateSettlementPhaseV1::Commit, 30, Some(Ordinary), true),
            (PrivateSettlementPhaseV1::Commit, 31, None, false),
        ] {
            assert_eq!(
                phase_certificate_handoff_v1(phase, height, prepare_deadline, commit_deadline),
                expected,
                "{phase:?} certificate at height {height}"
            );
            assert_eq!(
                phase_request_within_deadline_v1(phase, height, prepare_deadline, commit_deadline),
                vote,
                "{phase:?} vote at height {height}"
            );
        }
    }

    #[test]
    fn prepare_registration_reserves_a_successor_finalization_block() {
        assert!(!private_settlement_prepare_registration_height_is_live_v1(
            9, 10, 20
        ));
        assert!(private_settlement_prepare_registration_height_is_live_v1(
            10, 10, 20
        ));
        assert!(private_settlement_prepare_registration_height_is_live_v1(
            18, 10, 20
        ));
        assert!(!private_settlement_prepare_registration_height_is_live_v1(
            19, 10, 20
        ));
        assert!(!private_settlement_prepare_registration_height_is_live_v1(
            u64::MAX,
            10,
            u64::MAX,
        ));
    }

    #[test]
    fn abort_carrier_ingress_separates_expired_from_pre_expiry_reasons() {
        assert!(private_settlement_abort_height_is_admissible_v1(
            19,
            10,
            20,
            PrivateSettlementAbortReasonV1::ParticipantRejected,
        ));
        assert!(!private_settlement_abort_height_is_admissible_v1(
            20,
            10,
            20,
            PrivateSettlementAbortReasonV1::ParticipantRejected,
        ));
        assert!(private_settlement_abort_height_is_admissible_v1(
            20,
            10,
            20,
            PrivateSettlementAbortReasonV1::Expired,
        ));
        assert!(private_settlement_abort_height_is_admissible_v1(
            21,
            10,
            20,
            PrivateSettlementAbortReasonV1::Expired,
        ));
        assert!(!private_settlement_abort_height_is_admissible_v1(
            u64::MAX,
            10,
            u64::MAX,
            PrivateSettlementAbortReasonV1::Expired,
        ));
    }

    #[test]
    fn carrier_frame_bound_counts_the_complete_canonical_signed_envelope() {
        let signer = KeyPair::from_seed(vec![0xA7; 32], Algorithm::Ed25519);
        let transaction = TransactionBuilder::new(
            NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(
                b"Torii carrier wire bound",
            ))),
            AccountId::new(signer.public_key().clone()),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(
            Level::INFO,
            "complete signed carrier envelope".to_owned(),
        )])
        .sign(signer.private_key());
        let exact_signed_bytes = SignedTransaction::canonical_frame_len_from_wire_len_v1(
            transaction
                .encode_wire_v1()
                .expect("fixed V1 transaction wire encodes")
                .len(),
        )
        .unwrap() as u64;
        assert!(
            !private_settlement_carrier_within_frame_bound_v1(&transaction, exact_signed_bytes - 1,)
                .expect("carrier measurement succeeds")
        );
        assert!(
            private_settlement_carrier_within_frame_bound_v1(&transaction, exact_signed_bytes)
                .expect("carrier measurement succeeds")
        );
        assert!(
            !private_settlement_carrier_within_frame_bound_v1(&transaction, 0)
                .expect("zero limit fails closed")
        );
    }

    #[test]
    fn reconciliation_page_runs_retention_pruning_even_without_candidates() {
        let directory = tempfile::tempdir().expect("temporary sidecar directory");
        // Let the store create its own owner-only directory; the temporary
        // parent follows the process umask and may allow other users to read it.
        let store_root = directory.path().join("restricted-sidecars");
        let config = PrivateSettlementSidecarStoreConfigV1::new(4, 1024 * 1024)
            .expect("bounded sidecar configuration");
        let store = PrivateSettlementFileSidecarStoreV1::open(&store_root, config)
            .expect("open empty sidecar store");

        let removed =
            reconcile_and_prune_private_settlement_page_v1(&store, Vec::new(), 10, |_| {
                panic!("an empty page takes no new snapshot")
            })
            .expect("empty reconciliation page still prunes");

        assert_eq!(removed, 0);
    }
}

/// Committed terminal rows of one bundle at one committed height.
struct PrivateSettlementCommittedRowsV1 {
    authoritative_height: u64,
    receipt: Option<iroha_data_model::nexus::PrivateSettlementReceiptV1>,
    abort: Option<iroha_data_model::nexus::PrivateSettlementAbortReceiptV1>,
}

struct PrivateSettlementReconciliationWorkV1 {
    payload_digest: Hash,
    bundle_id: Hash,
    receipt: Option<iroha_data_model::nexus::PrivateSettlementReceiptV1>,
    abort: Option<iroha_data_model::nexus::PrivateSettlementAbortReceiptV1>,
}

/// Reconcile one page's records against their snapshotted rows, then prune.
///
/// A writer can advance a record from a newer committed view between the
/// page snapshot and its reconciliation; the store then reports a stale
/// observation and writes nothing. That record is reconciled once more from
/// `resnapshot`, a new committed view of its bundle's rows. A record still
/// stale after that stays pending until the next page reaches it. Every
/// other store refusal stops the reconciler.
fn reconcile_and_prune_private_settlement_page_v1<R>(
    store: &PrivateSettlementFileSidecarStoreV1,
    work: Vec<PrivateSettlementReconciliationWorkV1>,
    authoritative_height: u64,
    mut resnapshot: R,
) -> Result<usize, PrivateSettlementReconciliationFailureV1>
where
    R: FnMut(
        Hash,
    )
        -> Result<PrivateSettlementCommittedRowsV1, PrivateSettlementReconciliationFailureV1>,
{
    for item in work {
        // Committed rows are found by bundle; one naming another final manifest
        // of the same intent is set aside by the store, not treated as failure.
        let outcome = store
            .reconcile_committed_state_v1(
                item.payload_digest,
                item.receipt.as_ref(),
                item.abort.as_ref(),
                authoritative_height,
            )
            .map_err(|_| PrivateSettlementReconciliationFailureV1::StoreRejected)?;
        if outcome == PrivateSettlementReconciliationOutcomeV1::StaleObservation {
            let fresh = resnapshot(item.bundle_id)?;
            store
                .reconcile_committed_state_v1(
                    item.payload_digest,
                    fresh.receipt.as_ref(),
                    fresh.abort.as_ref(),
                    fresh.authoritative_height,
                )
                .map_err(|_| PrivateSettlementReconciliationFailureV1::StoreRejected)?;
        }
    }
    store
        .prune(authoritative_height)
        .map_err(|_| PrivateSettlementReconciliationFailureV1::StoreRejected)
}

/// Read one bundle's committed terminal rows from a new committed view.
fn snapshot_private_settlement_committed_rows_v1(
    state: &iroha_core::state::State,
    bundle_id: Hash,
) -> Result<PrivateSettlementCommittedRowsV1, PrivateSettlementReconciliationFailureV1> {
    let view = state.view();
    let authoritative_height = u64::try_from(view.height())
        .map_err(|_| PrivateSettlementReconciliationFailureV1::HeightUnavailable)?;
    let world = view.world();
    Ok(PrivateSettlementCommittedRowsV1 {
        authoritative_height,
        receipt: world.private_settlement_receipt_v1(&bundle_id).cloned(),
        abort: world.private_settlement_abort_v1(&bundle_id).copied(),
    })
}

fn snapshot_private_settlement_reconciliation_work_v1(
    state: &iroha_core::state::State,
    candidates: Vec<PrivateSettlementReconciliationCandidateV1>,
) -> Result<
    (u64, Vec<PrivateSettlementReconciliationWorkV1>),
    PrivateSettlementReconciliationFailureV1,
> {
    // An empty page still needs a published height for pruning. Avoid
    // acquiring every World table on each idle reconciliation tick.
    if candidates.is_empty() {
        match state.try_published_block_hashes() {
            Ok(hashes) => {
                let height = u64::try_from(hashes.len())
                    .map_err(|_| PrivateSettlementReconciliationFailureV1::HeightUnavailable)?;
                return Ok((height, Vec::new()));
            }
            // The page already runs on a blocking worker. Keep the original
            // stable-view wait when publication is in progress.
            Err(iroha_core::state::StateViewError::Busy(_)) => {}
            Err(_) => return Err(PrivateSettlementReconciliationFailureV1::HeightUnavailable),
        }
    }
    let view = state.view();
    let authoritative_height = u64::try_from(view.height())
        .map_err(|_| PrivateSettlementReconciliationFailureV1::HeightUnavailable)?;
    let world = view.world();
    let work = candidates
        .into_iter()
        .map(|candidate| PrivateSettlementReconciliationWorkV1 {
            payload_digest: candidate.payload_digest,
            bundle_id: candidate.bundle_id,
            receipt: world
                .private_settlement_receipt_v1(&candidate.bundle_id)
                .cloned(),
            abort: world
                .private_settlement_abort_v1(&candidate.bundle_id)
                .copied(),
        })
        .collect();
    Ok((authoritative_height, work))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PrivateSettlementReconciliationFailureV1 {
    HeightUnavailable,
    StoreRejected,
    CursorDidNotAdvance,
    BlockingWorkerFailed,
    WorkerExitedUnexpectedly,
    WorkerPanicked,
    WorkerCancelled,
}

impl PrivateSettlementReconciliationFailureV1 {
    const fn code(self) -> &'static str {
        match self {
            Self::HeightUnavailable => "height_unavailable",
            Self::StoreRejected => "store_rejected",
            Self::CursorDidNotAdvance => "cursor_did_not_advance",
            Self::BlockingWorkerFailed => "blocking_worker_failed",
            Self::WorkerExitedUnexpectedly => "worker_exited_unexpectedly",
            Self::WorkerPanicked => "worker_panicked",
            Self::WorkerCancelled => "worker_cancelled",
        }
    }
}

/// One reconciliation page: read it, snapshot committed rows, reconcile and prune.
///
/// Every step takes the store mutex or a State view, so the whole page runs on
/// a blocking worker and never on the async executor.
fn reconcile_private_settlement_page_v1(
    store: &PrivateSettlementFileSidecarStoreV1,
    state: &iroha_core::state::State,
    cursor: Option<Hash>,
) -> Result<Option<Hash>, PrivateSettlementReconciliationFailureV1> {
    let page = store
        .reconciliation_page(cursor, PRIVATE_SETTLEMENT_RECONCILIATION_PAGE_RECORDS_V1)
        .map_err(|_| PrivateSettlementReconciliationFailureV1::StoreRejected)?;
    if page.next_cursor.is_some() && page.next_cursor == cursor {
        return Err(PrivateSettlementReconciliationFailureV1::CursorDidNotAdvance);
    }
    // The healthy store had no durable records at the page read. A concurrent
    // insertion belongs to the next tick. Avoid contending with status on the
    // published hash journal simply to prune an empty store.
    if page.store_empty {
        return Ok(None);
    }
    // Independent cursor, including when this node holds no ordinary legs.
    store
        .reconcile_priced_registrations_v1(state, PRIVATE_SETTLEMENT_RECONCILIATION_PAGE_RECORDS_V1)
        .map_err(|_| PrivateSettlementReconciliationFailureV1::StoreRejected)?;
    let (authoritative_height, work) =
        snapshot_private_settlement_reconciliation_work_v1(state, page.candidates)?;
    reconcile_and_prune_private_settlement_page_v1(
        store,
        work,
        authoritative_height,
        |bundle_id| snapshot_private_settlement_committed_rows_v1(state, bundle_id),
    )?;
    Ok(page.next_cursor)
}

async fn reconcile_private_settlement_finality_tick_v1(
    store: Arc<PrivateSettlementFileSidecarStoreV1>,
    state: Arc<iroha_core::state::State>,
    mut cursor: Option<Hash>,
) -> Result<Option<Hash>, PrivateSettlementReconciliationFailureV1> {
    for _ in 0..PRIVATE_SETTLEMENT_RECONCILIATION_MAX_PAGES_PER_TICK_V1 {
        let blocking_store = Arc::clone(&store);
        let blocking_state = Arc::clone(&state);
        cursor = crate::panic_recovery::join_recoverable(
            crate::panic_recovery::spawn_blocking_recoverable(move || {
                reconcile_private_settlement_page_v1(&blocking_store, &blocking_state, cursor)
            }),
        )
        .await
        .map_err(|_| PrivateSettlementReconciliationFailureV1::BlockingWorkerFailed)??;
        if cursor.is_none() {
            break;
        }
    }
    Ok(cursor)
}

async fn run_private_settlement_finality_reconciliation_v1(
    store: Arc<PrivateSettlementFileSidecarStoreV1>,
    state: Arc<iroha_core::state::State>,
    shutdown_signal: ShutdownSignal,
) -> Result<(), PrivateSettlementReconciliationFailureV1> {
    let mut ticker = tokio::time::interval(PRIVATE_SETTLEMENT_RECONCILIATION_INTERVAL_V1);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut cursor = None;
    loop {
        tokio::select! {
            biased;
            () = shutdown_signal.receive() => return Ok(()),
            _ = ticker.tick() => {
                if shutdown_signal.is_sent() {
                    return Ok(());
                }
                cursor = reconcile_private_settlement_finality_tick_v1(
                    Arc::clone(&store),
                    Arc::clone(&state),
                    cursor,
                ).await?;
            }
        }
    }
}

/// Start the fail-closed local finality reconciler under the Torii shutdown tree.
pub fn spawn_private_settlement_finality_reconciliation_v1(
    runtime: &PrivateSettlementToriiRuntimeV1,
    state: Arc<iroha_core::state::State>,
    shutdown_signal: ShutdownSignal,
) -> Option<tokio::task::JoinHandle<crate::ToriiCriticalWorkerExit>> {
    let store = runtime.reconciliation_store()?;
    let worker_shutdown = shutdown_signal.clone();
    Some(tokio::spawn(async move {
        let worker = crate::panic_recovery::spawn_joined_recoverable(
            run_private_settlement_finality_reconciliation_v1(store, state, worker_shutdown),
        );
        let failure = match crate::panic_recovery::join_recoverable(worker).await {
            Ok(Ok(())) if shutdown_signal.is_sent() => {
                return crate::ToriiCriticalWorkerExit::StoppedByShutdown;
            }
            Ok(Ok(())) => PrivateSettlementReconciliationFailureV1::WorkerExitedUnexpectedly,
            Ok(Err(failure)) => failure,
            Err(crate::panic_recovery::RecoverableTaskError::Panicked) => {
                PrivateSettlementReconciliationFailureV1::WorkerPanicked
            }
            Err(crate::panic_recovery::RecoverableTaskError::Join(_)) => {
                PrivateSettlementReconciliationFailureV1::WorkerCancelled
            }
        };
        iroha_logger::error!(
            code = failure.code(),
            "private-settlement finality reconciliation failed closed"
        );
        crate::ToriiCriticalWorkerExit::UnexpectedExit
    }))
}

#[cfg(feature = "test-network-private-settlement-route-control")]
const PRIVATE_SETTLEMENT_TEST_NETWORK_STATE_EVIDENCE_DOMAIN_V1: &[u8] =
    b"iroha:test-network:private-settlement:combined-state-evidence:v1\0";

/// Redacted evidence-only count vector returned solely by an instrumented
/// test-network validator.
#[cfg(feature = "test-network-private-settlement-route-control")]
#[derive(Clone, Debug, crate::json_macros::JsonSerialize)]
struct PrivateSettlementTestNetworkStateCountsV1 {
    governance: u64,
    pools: u64,
    roots: u64,
    nullifiers: u64,
    commitments: u64,
    encrypted_outputs: u64,
    replay_markers: u64,
    receipts: u64,
    abort_markers: u64,
    staged_nullifiers: u64,
    staged_output_commitments: u64,
    replicated_staged_locks: u64,
    staged_locks: u64,
}

/// Evidence-only response. It intentionally contains no account, asset,
/// amount, memo, ciphertext, commitment key, nullifier key, or reservation
/// owner. The containing route is absent from shipping builds.
#[cfg(feature = "test-network-private-settlement-route-control")]
#[derive(Clone, Debug, crate::json_macros::JsonSerialize)]
struct PrivateSettlementTestNetworkStateEvidenceResponseV1 {
    format_version: u8,
    height: u64,
    commitment: Hash,
    ledger_commitment: Hash,
    replicated_staged_lock_commitment: Hash,
    staged_lock_commitment: Hash,
    counts: PrivateSettlementTestNetworkStateCountsV1,
}

#[cfg(feature = "test-network-private-settlement-route-control")]
fn private_settlement_test_network_peer_is_local_v1(
    app: &SharedAppState,
    authenticated: &crate::operator_signatures::AuthenticatedOperatorPublicKey,
) -> bool {
    app.local_peer_id.as_ref()
        == Some(&iroha_model_base::peer::PeerId::from(
            authenticated.0.clone(),
        ))
}

fn error_response(status: StatusCode, code: &'static str) -> Response {
    let (_, message) = crate::generic_error_for_status(status);
    (
        status,
        JsonBody(iroha_torii_shared::ErrorEnvelope::new(code, message)),
    )
        .into_response()
}

/// Capture all replicated evidence from the same original immutable publication.
#[cfg(feature = "test-network-private-settlement-route-control")]
#[expect(
    clippy::result_large_err,
    reason = "HTTP rejections retain the complete Axum response at this transport boundary."
)]
fn private_settlement_test_network_ledger_evidence_at_view(
    view: &iroha_core::state::StateView<'_>,
) -> Result<
    (
        u64,
        iroha_core::state::PrivateSettlementLedgerEvidenceV1,
        iroha_core::state::PrivateSettlementReplicatedStagedLockEvidenceV1,
    ),
    Response,
> {
    let height = view_height_v1(view)?;
    private_settlement_admission_open_at_view_v1(height, view)?;
    let unavailable = |_| {
        error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "private_settlement_state_evidence_unavailable",
        )
    };
    let ledger = view
        .world()
        .private_settlement_ledger_evidence_v1()
        .map_err(unavailable)?;
    let replicated_staged = view
        .world()
        .private_settlement_replicated_staged_lock_evidence_v1()
        .map_err(unavailable)?;
    Ok((height, ledger, replicated_staged))
}

/// Return a commitment to public APS maps and staged locks on this exact
/// validator. This is a non-shipping release-evidence diagnostic, not a
/// production privacy API.
#[cfg(feature = "test-network-private-settlement-route-control")]
pub async fn handler_test_network_state_commitment(
    State(app): State<SharedAppState>,
    Extension(runtime): Extension<PrivateSettlementToriiRuntimeV1>,
    Extension(authenticated): Extension<crate::operator_signatures::AuthenticatedOperatorPublicKey>,
) -> Response {
    if !private_settlement_test_network_peer_is_local_v1(&app, &authenticated) {
        return error_response(
            StatusCode::FORBIDDEN,
            "private_settlement_local_validator_required",
        );
    }
    let (height, ledger, replicated_staged) =
        match private_settlement_test_network_ledger_evidence_at_view(&app.state.view()) {
            Ok(evidence) => evidence,
            Err(response) => return response,
        };
    // Local reservations have their own atomic owner and retire asynchronously after
    // finality. Release the World view before acquiring that owner; the observer checks
    // monotonic local cleanup separately from the indivisible replicated ledger cut.
    let staged = match runtime
        .store()
        .and_then(|store| store.staged_lock_evidence_v1().map_err(map_store_error))
    {
        Ok(evidence) => evidence,
        Err(response) => return response,
    };
    let commitment = Hash::new_from_chunks(&[
        PRIVATE_SETTLEMENT_TEST_NETWORK_STATE_EVIDENCE_DOMAIN_V1,
        &height.to_le_bytes(),
        ledger.commitment.as_ref(),
        replicated_staged.commitment.as_ref(),
        staged.commitment.as_ref(),
    ]);
    let counts = PrivateSettlementTestNetworkStateCountsV1 {
        governance: ledger.counts.governance,
        pools: ledger.counts.pools,
        roots: ledger.counts.roots,
        nullifiers: ledger.counts.nullifiers,
        commitments: ledger.counts.commitments,
        encrypted_outputs: ledger.counts.encrypted_outputs,
        replay_markers: ledger.counts.replay_markers,
        receipts: ledger.counts.receipts,
        abort_markers: ledger.counts.abort_markers,
        staged_nullifiers: staged.counts.nullifiers,
        staged_output_commitments: staged.counts.output_commitments,
        replicated_staged_locks: replicated_staged.count,
        staged_locks: staged.counts.total,
    };
    let mut response = JsonBody(PrivateSettlementTestNetworkStateEvidenceResponseV1 {
        format_version: 1,
        height,
        commitment,
        ledger_commitment: ledger.commitment,
        replicated_staged_lock_commitment: replicated_staged.commitment,
        staged_lock_commitment: staged.commitment,
        counts,
    })
    .into_response();
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("private, no-store"),
    );
    response
}

#[cfg(feature = "test-network-private-settlement-route-control")]
async fn apply_private_settlement_route_control_v1<T: norito::json::JsonSerialize + Sync>(
    phase: crate::private_settlement_route_control::Phase,
    bundle_id: Hash,
    request: &T,
    authenticated: &VerifiedCanonicalRequest,
) -> Result<(), Response> {
    let request_bytes = norito::json::to_vec(request).map_err(|_| {
        error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "private_settlement_control_invalid",
        )
    })?;
    let identity = authenticated.account.to_string();
    match crate::private_settlement_route_control::admit(
        phase,
        bundle_id,
        &request_bytes,
        identity.as_bytes(),
    )
    .await
    {
        Ok(crate::private_settlement_route_control::Disposition::Pass) => Ok(()),
        Ok(crate::private_settlement_route_control::Disposition::Drop) => Err(error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "private_settlement_controlled_loss",
        )),
        Err(code) => Err(error_response(StatusCode::SERVICE_UNAVAILABLE, code)),
    }
}

fn private_settlement_unavailable() -> Response {
    error_response(StatusCode::NOT_FOUND, "private_settlement_unavailable")
}

fn map_store_error(error: PrivateSettlementSidecarStoreErrorV1) -> Response {
    match error {
        PrivateSettlementSidecarStoreErrorV1::InvalidSidecar
        | PrivateSettlementSidecarStoreErrorV1::ConfigurationInvalid => error_response(
            StatusCode::BAD_REQUEST,
            "private_settlement_invalid_request",
        ),
        PrivateSettlementSidecarStoreErrorV1::Conflict => {
            error_response(StatusCode::CONFLICT, "private_settlement_conflict")
        }
        PrivateSettlementSidecarStoreErrorV1::Unavailable => private_settlement_unavailable(),
        PrivateSettlementSidecarStoreErrorV1::InvalidTransition => error_response(
            StatusCode::CONFLICT,
            "private_settlement_invalid_transition",
        ),
        PrivateSettlementSidecarStoreErrorV1::CapacityExceeded => error_response(
            StatusCode::INSUFFICIENT_STORAGE,
            "private_settlement_capacity_exceeded",
        ),
        // Clears once earlier records of the sponsor receive a Prepare
        // certificate, finalize, are released by an exact committed receipt,
        // or are pruned after their signed retention height.
        PrivateSettlementSidecarStoreErrorV1::SponsorQuotaExceeded => error_response(
            StatusCode::TOO_MANY_REQUESTS,
            "private_settlement_sponsor_quota_exceeded",
        ),
        // Committed state, as this validator currently sees it, does not
        // entitle this exact leg to custody. A committed receipt or abort for
        // the bundle permanently rules out this upload. A view behind the
        // leg's anchor epoch can catch up, and a network mask that excludes
        // the leg's audit class can change.
        // Not retried by the SDK.
        PrivateSettlementSidecarStoreErrorV1::NotAdmissible => error_response(
            StatusCode::FORBIDDEN,
            "private_settlement_upload_not_admissible",
        ),
        // Another request for the same digest or leg is being admitted; the
        // retry returns its outcome once it is durable or refused.
        PrivateSettlementSidecarStoreErrorV1::AdmissionPending => {
            let mut response = error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "private_settlement_admission_pending",
            );
            response.headers_mut().insert(
                axum::http::header::RETRY_AFTER,
                axum::http::HeaderValue::from_static(
                    PRIVATE_SETTLEMENT_SHED_RETRY_AFTER_SECONDS_V1,
                ),
            );
            response
        }
        // The verifier ran out of a local resource before judging the proof;
        // the upload may verify on a retry. Same envelope and one-second hint
        // as a request shed for overload.
        PrivateSettlementSidecarStoreErrorV1::VerificationResourceExhausted => {
            PrivateSettlementSheddingV1::Overloaded.response()
        }
        PrivateSettlementSidecarStoreErrorV1::StoreAlreadyOpen
        | PrivateSettlementSidecarStoreErrorV1::Corrupt
        | PrivateSettlementSidecarStoreErrorV1::Backend
        | PrivateSettlementSidecarStoreErrorV1::VerificationFault => error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "private_settlement_service_unavailable",
        ),
    }
}

fn map_availability_error(error: PrivateSettlementAvailabilityErrorV1) -> Response {
    match error {
        PrivateSettlementAvailabilityErrorV1::InvalidSigner
        | PrivateSettlementAvailabilityErrorV1::Storage => error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "private_settlement_service_unavailable",
        ),
        PrivateSettlementAvailabilityErrorV1::InvalidShare
        | PrivateSettlementAvailabilityErrorV1::InvalidQuorum => error_response(
            StatusCode::BAD_REQUEST,
            "private_settlement_invalid_request",
        ),
        PrivateSettlementAvailabilityErrorV1::AdmissionRefused(error) => map_store_error(error),
    }
}

fn map_phase_error(_: PrivateSettlementPhaseErrorV1) -> Response {
    error_response(StatusCode::BAD_REQUEST, "private_settlement_phase_rejected")
}

/// The Prepare-vote answer. A refusal is the uniform phase rejection. A
/// native proof verifier that stopped before it judged the proof is answered
/// as on the share route; no vote was signed and nothing was staged, so a
/// later vote request for the same leg verifies again.
fn map_prepare_vote_error(error: PrivateSettlementCommitteeErrorV1) -> Response {
    match error {
        PrivateSettlementCommitteeErrorV1::Rejected => {
            map_phase_error(PrivateSettlementPhaseErrorV1)
        }
        PrivateSettlementCommitteeErrorV1::VerifierResourceLimit => {
            PrivateSettlementSheddingV1::Overloaded.response()
        }
        PrivateSettlementCommitteeErrorV1::VerifierFault => error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "private_settlement_service_unavailable",
        ),
    }
}

/// Preserve the original local refusal until the endpoint chooses its public response.
#[derive(Debug)]
enum ManifestPolicyError {
    Unavailable,
    PhaseRejected,
    Deferred(ExecutionDeferred),
}

impl IntoResponse for ManifestPolicyError {
    fn into_response(self) -> Response {
        match self {
            Self::Unavailable => private_settlement_unavailable(),
            Self::PhaseRejected => {
                error_response(StatusCode::BAD_REQUEST, "private_settlement_phase_rejected")
            }
            Self::Deferred(_) => error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "private_settlement_service_unavailable",
            ),
        }
    }
}

/// Whether committed state admits new private-settlement work at `height`,
/// and under which limits and exclusive deadline.
///
/// This predicate gates only work that creates a new obligation: the
/// availability share, promotion, Prepare and Commit votes, certificate
/// handoff, auditor approval and the Register carrier. Committed policy owns
/// it (the native IPS1 relation limits, the compiled settlement profile and
/// `PrivateSettlementPolicyV1`), and a closure takes effect only after every
/// previously admissible expiry.
///
/// Work that finishes or serves an existing obligation never consults it:
/// committee-proof, auditor-capsule, leg-status and sponsor certificate
/// reads serve a record through its signed retention, and Finalize, Abort,
/// expiry, reconciliation and pruning continue after a closure. Their
/// obligation ends when the record does (`obligations_v1` on the store).
fn private_settlement_admission_window_at_view_v1(
    height: u64,
    state: &iroha_core::state::StateView<'_>,
) -> Result<(PrivateSettlementValidityLimitsV1, Option<u64>), ManifestPolicyError> {
    use ManifestPolicyError::Unavailable;

    let committed_height = u64::try_from(state.height()).map_err(|_| Unavailable)?;
    if committed_height != height {
        return Err(Unavailable);
    }
    let id = PrivacyRuntimeProtocolIdV1::IrohaIvmPrivateNoteStarkV1;
    let admitted = state
        .admitted_privacy_protocol_v1(id)
        .map_err(|_| Unavailable)?;
    iroha_core_privacy::privacy_engines::atomic_private_settlement::validate_atomic_private_settlement_profile_v1()
        .map_err(|_| Unavailable)?;
    let iroha_data_model::privacy::PrivacyRuntimeProtocolLimitsV1::IrohaIvmPrivateNoteStarkV1(
        limits,
    ) = admitted.protocol_limits()
    else {
        return Err(Unavailable);
    };
    if limits.max_input_count < iroha_data_model::privacy::IVM_PRIVATE_NOTE_MAX_INPUTS_V1
        || limits.max_output_count < iroha_data_model::privacy::IVM_PRIVATE_NOTE_MAX_OUTPUTS_V1
    {
        return Err(Unavailable);
    }
    let world = state.world();
    let protocol = world
        .privacy_protocol_policies()
        .get(&PrivacyProtocolPolicyKeyV1::new(id));
    let policy = read_private_settlement_policy_v1(world.parameters(), protocol, height).map_err(
        |error| match error {
            ExecutionAttemptError::Deferred(original) => ManifestPolicyError::Deferred(original),
            ExecutionAttemptError::Rejected(_) => Unavailable,
        },
    )?;
    let deadline =
        iroha_data_model::privacy::private_settlement_admission_deadline_v1(&policy, protocol);
    Ok((policy.current_limits, deadline))
}

/// Check new-work admission for endpoints without a manifest deadline to compare.
#[expect(
    clippy::result_large_err,
    reason = "HTTP rejections retain the complete Axum response at this transport boundary."
)]
fn private_settlement_admission_open_at_view_v1(
    height: u64,
    state: &iroha_core::state::StateView<'_>,
) -> Result<PrivateSettlementValidityLimitsV1, Response> {
    let (limits, _) = private_settlement_admission_window_at_view_v1(height, state)
        .map_err(IntoResponse::into_response)?;
    Ok(limits)
}

fn lifecycle_dto(
    lifecycle: PrivateSettlementSidecarLifecycleV1,
) -> PrivateSettlementLifecycleDtoV1 {
    match lifecycle {
        PrivateSettlementSidecarLifecycleV1::Collecting => {
            PrivateSettlementLifecycleDtoV1::Collecting
        }
        PrivateSettlementSidecarLifecycleV1::Audited => PrivateSettlementLifecycleDtoV1::Audited,
        PrivateSettlementSidecarLifecycleV1::Prepared => PrivateSettlementLifecycleDtoV1::Prepared,
        PrivateSettlementSidecarLifecycleV1::CommitCertified => {
            PrivateSettlementLifecycleDtoV1::CommitCertified
        }
        PrivateSettlementSidecarLifecycleV1::Finalized => {
            PrivateSettlementLifecycleDtoV1::Finalized
        }
        PrivateSettlementSidecarLifecycleV1::Aborted => PrivateSettlementLifecycleDtoV1::Aborted,
        PrivateSettlementSidecarLifecycleV1::Expired => PrivateSettlementLifecycleDtoV1::Expired,
    }
}

fn phase_certificate_acknowledges_lifecycle_v1(
    phase: PrivateSettlementPhaseV1,
    lifecycle: PrivateSettlementSidecarLifecycleV1,
) -> bool {
    match phase {
        PrivateSettlementPhaseV1::Prepare => matches!(
            lifecycle,
            PrivateSettlementSidecarLifecycleV1::Prepared
                | PrivateSettlementSidecarLifecycleV1::CommitCertified
        ),
        PrivateSettlementPhaseV1::Commit => {
            lifecycle == PrivateSettlementSidecarLifecycleV1::CommitCertified
        }
    }
}

#[expect(
    clippy::result_large_err,
    reason = "HTTP rejections retain the complete Axum response at this transport boundary."
)]
fn parse_digest(literal: &str) -> Result<Hash, Response> {
    let digest = Hash::from_str(literal).map_err(|_| {
        error_response(
            StatusCode::BAD_REQUEST,
            "private_settlement_invalid_identifier",
        )
    })?;
    if digest.to_string() != literal {
        return Err(error_response(
            StatusCode::BAD_REQUEST,
            "private_settlement_invalid_identifier",
        ));
    }
    Ok(digest)
}

fn audit_capsule_within_canonical_bound(
    capsule: &iroha_data_model::nexus::PrivateSettlementAuditCapsuleV1,
    maximum_bytes: u64,
) -> bool {
    norito::encode_canonical(capsule)
        .ok()
        .and_then(|encoded| u64::try_from(encoded.len()).ok())
        .is_some_and(|encoded_bytes| encoded_bytes <= maximum_bytes)
}

fn audit_threshold_meets_governed_floor(policy_min_approvals: u8, governed_floor: u16) -> bool {
    u16::from(policy_min_approvals) >= governed_floor
}

/// A new upload must sign exactly the governed retention: its expiry plus
/// the committed `sidecar_retention_blocks`. The uploader cannot choose a
/// longer custody period for this validator's disk.
fn retention_is_governed_v1(
    retention_until_height: u64,
    expiry_height: u64,
    sidecar_retention_blocks: u64,
) -> bool {
    expiry_height.checked_add(sidecar_retention_blocks) == Some(retention_until_height)
}

/// Validate a caller-supplied committee authority, roster proofs of
/// possession included, against `view`. This is cryptographic work, so it
/// runs only on the blocking pool under a permit.
fn committee_authority_is_authoritative(
    view: &iroha_core::state::StateView<'_>,
    authority_context_height: u64,
    authority: &iroha_data_model::nexus::PrivateSettlementCommitteeAuthorityV1,
) -> bool {
    validate_private_settlement_committee_authority_v1(view, authority_context_height, authority)
        .is_ok()
}

/// Which manifest form a private-settlement route carries.
///
/// An availability-share request carries the provisional manifest: every
/// leg's availability-certificate digest is the reserved zero, because the
/// committees sign that exact material before any certificate exists. Every
/// later route (promotion, Prepare, Commit, phase certificates, carrier
/// submission) carries the final manifest with every certificate digest set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PrivateSettlementManifestStageV1 {
    Provisional,
    Certified,
}

/// Structural manifest check for the form `stage` requires.
fn manifest_shape_admissible_v1(
    manifest: &iroha_data_model::nexus::AtomicPrivateSettlementV1,
    stage: PrivateSettlementManifestStageV1,
) -> bool {
    match stage {
        PrivateSettlementManifestStageV1::Provisional => manifest.validate_provisional().is_ok(),
        PrivateSettlementManifestStageV1::Certified => manifest.validate().is_ok(),
    }
}

/// Structural check of share-request material, run before any committed
/// state or cryptography: every material binding. Provisional material
/// validates its manifest in the provisional form, so a final manifest fails
/// here; the share route names its manifest stage only at the phase gate.
fn share_material_shape_admissible_v1(
    material: &iroha_data_model::nexus::PrivateSettlementProvisionalLegMaterialV1,
) -> bool {
    material.validate().is_ok()
}

/// Committed height of `view`.
#[expect(
    clippy::result_large_err,
    reason = "HTTP rejections retain the complete Axum response at this transport boundary."
)]
fn view_height_v1(view: &iroha_core::state::StateView<'_>) -> Result<u64, Response> {
    u64::try_from(view.height()).map_err(|_| {
        error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "private_settlement_height_unavailable",
        )
    })
}

/// Policy for a promotion upload, evaluated against one committed `view`.
///
/// Cheap structural and governed-limit checks run first; the committee
/// authority, whose roster proofs of possession are cryptographic, last.
#[expect(
    clippy::result_large_err,
    reason = "HTTP rejections retain the complete Axum response at this transport boundary."
)]
fn validate_upload_policy(
    app: &SharedAppState,
    view: &iroha_core::state::StateView<'_>,
    request: &PrivateSettlementLegUploadRequestV1,
    stored_at_height: u64,
) -> Result<(), Response> {
    let config = validate_phase_manifest_policy_at_view(
        app,
        view,
        &request.manifest,
        stored_at_height,
        PrivateSettlementManifestStageV1::Certified,
    )
    .map_err(IntoResponse::into_response)?;
    if request.manifest.network_id != app.state.network_id
        || request.manifest.legs.len() > usize::from(config.max_participants)
        || request
            .manifest
            .expiry_height
            .checked_sub(request.manifest.authority_context_height)
            .is_none_or(|span| span > config.max_expiry_blocks)
        || request.payload.proof.len() as u64 > config.max_proof_bytes
        || !audit_capsule_within_canonical_bound(
            &request.payload.audit_capsule,
            config.max_capsule_bytes,
        )
        || request.audit_policy.body.version != ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1
        || !audit_threshold_meets_governed_floor(
            request.audit_policy.body.min_approvals,
            config.min_auditor_approvals,
        )
        || !config.permits_padding(request.payload.audit_capsule.padding)
        || request.payload.availability.body.retention_until_height
            < stored_at_height.saturating_add(config.sidecar_retention_blocks)
        || !committee_authority_is_authoritative(
            view,
            request.manifest.authority_context_height,
            &request.committee_authority,
        )
    {
        return Err(error_response(
            StatusCode::BAD_REQUEST,
            "private_settlement_invalid_request",
        ));
    }
    Ok(())
}

/// Policy for an availability-share request, evaluated against one
/// committed `view`.
///
/// The request carries provisional material, so the manifest is checked in
/// its provisional form, together with every material binding, before any
/// committed state is read. The committee authority's cryptographic checks
/// run last.
#[expect(
    clippy::result_large_err,
    reason = "HTTP rejections retain the complete Axum response at this transport boundary."
)]
fn validate_availability_share_policy(
    app: &SharedAppState,
    view: &iroha_core::state::StateView<'_>,
    request: &PrivateSettlementAvailabilityShareRequestV1,
    stored_at_height: u64,
) -> Result<(), Response> {
    let material = &request.material;
    if !share_material_shape_admissible_v1(material) {
        return Err(error_response(
            StatusCode::BAD_REQUEST,
            "private_settlement_invalid_request",
        ));
    }
    let config = validate_phase_manifest_policy_at_view(
        app,
        view,
        &material.manifest,
        stored_at_height,
        PrivateSettlementManifestStageV1::Provisional,
    )
    .map_err(IntoResponse::into_response)?;
    if material.manifest.network_id != app.state.network_id
        || material.manifest.legs.len() > usize::from(config.max_participants)
        || material
            .manifest
            .expiry_height
            .checked_sub(material.manifest.authority_context_height)
            .is_none_or(|span| span > config.max_expiry_blocks)
        || material.proof.len() as u64 > config.max_proof_bytes
        || !audit_capsule_within_canonical_bound(&material.audit_capsule, config.max_capsule_bytes)
        || material.audit_policy.body.version != ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1
        || !audit_threshold_meets_governed_floor(
            material.audit_policy.body.min_approvals,
            config.min_auditor_approvals,
        )
        || !config.permits_padding(material.audit_capsule.padding)
        || material.availability_body.retention_until_height
            < stored_at_height.saturating_add(config.sidecar_retention_blocks)
        || !retention_is_governed_v1(
            material.availability_body.retention_until_height,
            material.manifest.expiry_height,
            config.sidecar_retention_blocks,
        )
        || !committee_authority_is_authoritative(
            view,
            material.manifest.authority_context_height,
            &material.committee_authority,
        )
    {
        return Err(error_response(
            StatusCode::BAD_REQUEST,
            "private_settlement_invalid_request",
        ));
    }
    Ok(())
}

/// Common manifest policy: the structural form `stage` requires, the
/// network, the governed admission window and the sponsor account.
fn validate_phase_manifest_policy_at_view(
    app: &SharedAppState,
    view: &iroha_core::state::StateView<'_>,
    manifest: &iroha_data_model::nexus::AtomicPrivateSettlementV1,
    authoritative_height: u64,
    stage: PrivateSettlementManifestStageV1,
) -> Result<PrivateSettlementValidityLimitsV1, ManifestPolicyError> {
    let (config, deadline) =
        private_settlement_admission_window_at_view_v1(authoritative_height, view)?;
    if !manifest_shape_admissible_v1(manifest, stage)
        || manifest.network_id != app.state.network_id
        || config
            .validate_admission(
                manifest.legs.len(),
                manifest.authority_context_height,
                manifest.expiry_height,
                authoritative_height,
                deadline,
            )
            .is_err()
        || manifest.validate_sponsor().is_err()
    {
        return Err(ManifestPolicyError::PhaseRejected);
    }
    Ok(config)
}

/// Deadlines for one retained leg, evaluated at one committed height.
#[derive(Clone, Copy, Debug)]
struct PhaseWindowV1 {
    height: u64,
    prepare_deadline: u64,
    commit_deadline: u64,
}

impl PhaseWindowV1 {
    #[expect(
        clippy::result_large_err,
        reason = "HTTP rejections retain the complete Axum response at this transport boundary."
    )]
    fn vote_height(self, phase: PrivateSettlementPhaseV1) -> Result<u64, Response> {
        phase_request_within_deadline_v1(
            phase,
            self.height,
            self.prepare_deadline,
            self.commit_deadline,
        )
        .then_some(self.height)
        .ok_or_else(|| map_phase_error(PrivateSettlementPhaseErrorV1))
    }

    #[expect(
        clippy::result_large_err,
        reason = "HTTP rejections retain the complete Axum response at this transport boundary."
    )]
    fn handoff(
        self,
        phase: PrivateSettlementPhaseV1,
    ) -> Result<PhaseCertificateHandoffV1, Response> {
        phase_certificate_handoff_v1(
            phase,
            self.height,
            self.prepare_deadline,
            self.commit_deadline,
        )
        .ok_or_else(|| map_phase_error(PrivateSettlementPhaseErrorV1))
    }
}

/// Bind policy, retention and the phase deadlines to the view the worker will
/// actually use. A block can land while either admitted job is queued, or
/// during route control. Only an unchanged tip can reuse the preflight.
#[expect(
    clippy::result_large_err,
    reason = "HTTP rejections retain the complete Axum response at this transport boundary."
)]
fn phase_view_v1<'a>(
    app: &'a SharedAppState,
    manifest: &iroha_data_model::nexus::AtomicPrivateSettlementV1,
    previous: Option<PhaseWindowV1>,
    stored_at: impl FnOnce(u64) -> Result<u64, Response>,
) -> Result<(iroha_core::state::StateView<'a>, PhaseWindowV1), Response> {
    let view = app.state.view();
    let height = view_height_v1(&view)?;
    if let Some(window) = previous.filter(|window| window.height == height) {
        return Ok((view, window));
    }
    let config = validate_phase_manifest_policy_at_view(
        app,
        &view,
        manifest,
        height,
        PrivateSettlementManifestStageV1::Certified,
    )
    .map_err(IntoResponse::into_response)?;
    let prepare_deadline = stored_at(height)?
        .saturating_add(config.audit_timeout_blocks)
        .saturating_add(config.prepare_timeout_blocks);
    Ok((
        view,
        PhaseWindowV1 {
            height,
            prepare_deadline,
            commit_deadline: prepare_deadline.saturating_add(config.commit_timeout_blocks),
        },
    ))
}

#[expect(
    clippy::result_large_err,
    reason = "HTTP rejections retain the complete Axum response at this transport boundary."
)]
fn stored_phase_view_v1<'a>(
    app: &'a SharedAppState,
    store: &PrivateSettlementFileSidecarStoreV1,
    manifest: &iroha_data_model::nexus::AtomicPrivateSettlementV1,
    payload_digest: Hash,
    previous: Option<PhaseWindowV1>,
) -> Result<(iroha_core::state::StateView<'a>, PhaseWindowV1), Response> {
    phase_view_v1(app, manifest, previous, |height| {
        store
            .public_status(payload_digest, height)
            .map(|status| status.stored_at_height)
            .map_err(|_| map_phase_error(PrivateSettlementPhaseErrorV1))
    })
}

/// Whether a vote of `phase` at `height` is inside that phase's own deadline.
///
/// Votes never extend past their own phase: a Prepare vote closes at the
/// Prepare deadline even while [`phase_certificate_handoff_v1`] still admits
/// the registered Prepare QC as a repair.
const fn phase_request_within_deadline_v1(
    phase: PrivateSettlementPhaseV1,
    height: u64,
    prepare_deadline: u64,
    commit_deadline: u64,
) -> bool {
    match phase {
        PrivateSettlementPhaseV1::Prepare => height <= prepare_deadline,
        PrivateSettlementPhaseV1::Commit => height <= commit_deadline,
    }
}

enum PhaseRequestV1 {
    Vote(PrivateSettlementPhaseV1),
    Certificate(PrivateSettlementPhaseV1),
}

/// Run policy and the applicable deadline check before route control.
/// Neither the permit nor the committed view crosses a controlled hold.
async fn validate_phase_request_blocking_v1(
    app: &SharedAppState,
    runtime: &PrivateSettlementToriiRuntimeV1,
    store: &Arc<PrivateSettlementFileSidecarStoreV1>,
    sponsor: &AccountId,
    manifest: iroha_data_model::nexus::AtomicPrivateSettlementV1,
    payload_digest: Hash,
    request: PhaseRequestV1,
) -> Result<PhaseWindowV1, Response> {
    let app = Arc::clone(app);
    let store = Arc::clone(store);
    runtime
        .run_blocking(PrivateSettlementPrincipalV1::Account(sponsor), move || {
            let (_, window) = stored_phase_view_v1(&app, &store, &manifest, payload_digest, None)?;
            match request {
                PhaseRequestV1::Vote(phase) => {
                    window.vote_height(phase)?;
                }
                PhaseRequestV1::Certificate(phase) => {
                    window.handoff(phase)?;
                }
            }
            Ok(window)
        })
        .await
}

/// How one certificate handoff is admitted at an authoritative height.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PhaseCertificateHandoffV1 {
    /// Within the certificate's own phase deadline.
    Ordinary,
    /// A Prepare QC past the Prepare deadline but inside the Commit window: only
    /// the live registered barrier's certificate for an already-staged leg.
    RegisteredPrepareRepair,
}

/// Classify a certificate handoff of `phase` at `height`; `None` is past its window.
///
/// Commit votes are collected until the Commit deadline, and a member votes only
/// with its own durable Prepare QC, so a staged member that missed the Prepare
/// handoff can still take custody of the registered certificate in that window.
const fn phase_certificate_handoff_v1(
    phase: PrivateSettlementPhaseV1,
    height: u64,
    prepare_deadline: u64,
    commit_deadline: u64,
) -> Option<PhaseCertificateHandoffV1> {
    match phase {
        PrivateSettlementPhaseV1::Prepare if height <= prepare_deadline => {
            Some(PhaseCertificateHandoffV1::Ordinary)
        }
        PrivateSettlementPhaseV1::Prepare if height <= commit_deadline => {
            Some(PhaseCertificateHandoffV1::RegisteredPrepareRepair)
        }
        PrivateSettlementPhaseV1::Commit if height <= commit_deadline => {
            Some(PhaseCertificateHandoffV1::Ordinary)
        }
        PrivateSettlementPhaseV1::Prepare | PrivateSettlementPhaseV1::Commit => None,
    }
}

/// Persist sponsor-authenticated provisional bytes and issue this node's share.
///
/// After the sponsor check and the local committee-membership check, every
/// step that reads committed state, runs cryptography or touches the store
/// runs on the blocking pool under the sponsor's account permits: first the
/// request policy, then (after any test-network route control) the
/// admission, which re-checks the policy if a block landed in between, then
/// the durable write and the signature.
pub async fn handler_availability_share(
    State(app): State<SharedAppState>,
    Extension(runtime): Extension<PrivateSettlementToriiRuntimeV1>,
    Extension(authenticated): Extension<VerifiedCanonicalRequest>,
    NoritoJson(request): NoritoJson<PrivateSettlementAvailabilityShareRequestV1>,
) -> Response {
    let Ok(store) = runtime.store() else {
        return private_settlement_unavailable();
    };
    let Ok(signer) = runtime.availability_signer() else {
        return private_settlement_unavailable();
    };
    if &authenticated.account != request.material.manifest.sponsor() {
        return error_response(StatusCode::FORBIDDEN, "private_settlement_sponsor_required");
    }
    // A node outside the named committee can never sign; refuse it before
    // any cryptography, as `persist_and_sign` would after it.
    if !request
        .material
        .committee_authority
        .validators
        .iter()
        .any(|validator| validator == signer.peer_id())
    {
        return map_availability_error(PrivateSettlementAvailabilityErrorV1::InvalidSigner);
    }
    let policy_app = Arc::clone(&app);
    let (request, height) = match runtime
        .run_blocking(
            PrivateSettlementPrincipalV1::Account(&authenticated.account),
            move || {
                let view = policy_app.state.view();
                let height = view_height_v1(&view)?;
                validate_availability_share_policy(&policy_app, &view, &request, height)?;
                Ok((request, height))
            },
        )
        .await
    {
        Ok(checked) => checked,
        Err(response) => return response,
    };
    let bundle_id = request.material.manifest.bundle_id;
    #[cfg(feature = "test-network-private-settlement-route-control")]
    if let Err(response) = apply_private_settlement_route_control_v1(
        crate::private_settlement_route_control::Phase::RestrictedDa,
        bundle_id,
        &request,
        &authenticated,
    )
    .await
    {
        return response;
    }
    let payload_digest = request.material.availability_body.payload_digest;
    let leg_ordinal = request.material.statement.leg_ordinal;
    let worker_app = Arc::clone(&app);
    // Committed-state entitlement, then the store precheck with its quota
    // and capacity reservation, then proof verification, all before
    // `persist_and_sign` writes. Policy, World gates, verification and the
    // stored height all use this job's single committed view. Only a
    // successful verification yields the upload `persist_and_sign` consumes,
    // so an exact durable retry is verified again as well, or shares the
    // store's in-memory verdict for the same verifier input.
    let signed = runtime
        .run_blocking(
            PrivateSettlementPrincipalV1::Account(&authenticated.account),
            move || {
                let upload = {
                    let view = worker_app.state.view();
                    let current = view_height_v1(&view)?;
                    if current != height {
                        validate_availability_share_policy(&worker_app, &view, &request, current)?;
                    }
                    admit_private_settlement_provisional_upload_v1(
                        &view,
                        &store,
                        request.material,
                        current,
                    )
                    .map_err(map_store_error)?
                };
                // The committed view is released before the write; the
                // upload holds its reservation until the write takes it over
                // or a refusal drops it. Right before the write, a fresh
                // committed view repeats the entitlement. A receipt or
                // abort, an anchor outside the window, a spent resource or
                // an excluded audit class now refuses the write and share
                // with 403. A head advance alone can leave the leg eligible.
                signer
                    .persist_and_sign(upload, |material| {
                        let view = worker_app.state.view();
                        recheck_private_settlement_provisional_upload_v1(&view, material)
                    })
                    .map_err(map_availability_error)
            },
        )
        .await;
    let (outcome, share) = match signed {
        Ok(result) => result,
        Err(response) => return response,
    };
    let disposition = match outcome {
        PrivateSettlementSidecarStoreOutcomeV1::Stored => {
            PrivateSettlementLegUploadDispositionV1::Stored
        }
        PrivateSettlementSidecarStoreOutcomeV1::AlreadyStored => {
            PrivateSettlementLegUploadDispositionV1::AlreadyStored
        }
    };
    JsonBody(PrivateSettlementAvailabilityShareResponseV1 {
        bundle_id,
        payload_digest,
        leg_ordinal,
        disposition,
        share,
    })
    .into_response()
}

/// Independently validate current WSV, fsync-stage, and issue one Prepare vote.
pub async fn handler_prepare_vote(
    State(app): State<SharedAppState>,
    Extension(runtime): Extension<PrivateSettlementToriiRuntimeV1>,
    Extension(authenticated): Extension<VerifiedCanonicalRequest>,
    NoritoJson(request): NoritoJson<PrivateSettlementPrepareVoteRequestV1>,
) -> Response {
    let Ok(store) = runtime.store() else {
        return private_settlement_unavailable();
    };
    let Ok(signer) = runtime.phase_signer() else {
        return private_settlement_unavailable();
    };
    if &authenticated.account != request.manifest.sponsor() {
        return error_response(StatusCode::FORBIDDEN, "private_settlement_sponsor_required");
    }
    let checked = match validate_phase_request_blocking_v1(
        &app,
        &runtime,
        &store,
        &authenticated.account,
        request.manifest.clone(),
        request.payload_digest,
        PhaseRequestV1::Vote(PrivateSettlementPhaseV1::Prepare),
    )
    .await
    {
        Ok(window) => window,
        Err(response) => return response,
    };
    #[cfg(feature = "test-network-private-settlement-route-control")]
    if let Err(response) = apply_private_settlement_route_control_v1(
        crate::private_settlement_route_control::Phase::Prepare,
        request.manifest.bundle_id,
        &request,
        &authenticated,
    )
    .await
    {
        return response;
    }
    let payload_digest = request.payload_digest;
    let manifest = request.manifest;
    let worker_app = Arc::clone(&app);
    // Native proof verification and the fsynced staging write run here.
    let vote = match runtime
        .run_blocking(
            PrivateSettlementPrincipalV1::Account(&authenticated.account),
            move || {
                let (view, window) = stored_phase_view_v1(
                    &worker_app,
                    &store,
                    &manifest,
                    payload_digest,
                    Some(checked),
                )?;
                let height = window.vote_height(PrivateSettlementPhaseV1::Prepare)?;
                signer
                    .prepare_vote(&view, &store, &manifest, payload_digest, height)
                    .map_err(map_prepare_vote_error)
            },
        )
        .await
    {
        Ok(vote) => vote,
        Err(response) => return response,
    };
    JsonBody(PrivateSettlementPhaseVoteResponseV1 {
        bundle_id: vote.body.bundle_id,
        payload_digest,
        leg_ordinal: vote.body.leg_ordinal,
        vote,
    })
    .into_response()
}

/// Verify one exact complete all-Prepare barrier and issue a read-only Commit vote.
pub async fn handler_commit_vote(
    State(app): State<SharedAppState>,
    Extension(runtime): Extension<PrivateSettlementToriiRuntimeV1>,
    Extension(authenticated): Extension<VerifiedCanonicalRequest>,
    NoritoJson(request): NoritoJson<PrivateSettlementCommitVoteRequestV1>,
) -> Response {
    let Ok(store) = runtime.store() else {
        return private_settlement_unavailable();
    };
    let Ok(signer) = runtime.phase_signer() else {
        return private_settlement_unavailable();
    };
    if &authenticated.account != request.barrier.manifest.sponsor() {
        return error_response(StatusCode::FORBIDDEN, "private_settlement_sponsor_required");
    }
    if request.barrier.validate_shape().is_err() {
        return map_phase_error(PrivateSettlementPhaseErrorV1);
    }
    let checked = match validate_phase_request_blocking_v1(
        &app,
        &runtime,
        &store,
        &authenticated.account,
        request.barrier.manifest.clone(),
        request.payload_digest,
        PhaseRequestV1::Vote(PrivateSettlementPhaseV1::Commit),
    )
    .await
    {
        Ok(window) => window,
        Err(response) => return response,
    };
    #[cfg(feature = "test-network-private-settlement-route-control")]
    if let Err(response) = apply_private_settlement_route_control_v1(
        crate::private_settlement_route_control::Phase::Commit,
        request.barrier.manifest.bundle_id,
        &request,
        &authenticated,
    )
    .await
    {
        return response;
    }
    let payload_digest = request.payload_digest;
    let barrier = request.barrier;
    let worker_app = Arc::clone(&app);
    // Barrier certificate verification and the durable-record read run here.
    let vote = match runtime
        .run_blocking(
            PrivateSettlementPrincipalV1::Account(&authenticated.account),
            move || {
                let (view, window) = stored_phase_view_v1(
                    &worker_app,
                    &store,
                    &barrier.manifest,
                    payload_digest,
                    Some(checked),
                )?;
                let height = window.vote_height(PrivateSettlementPhaseV1::Commit)?;
                signer
                    .commit_vote(&view, &store, payload_digest, &barrier, height)
                    .map_err(map_phase_error)
            },
        )
        .await
    {
        Ok(vote) => vote,
        Err(response) => return response,
    };
    JsonBody(PrivateSettlementPhaseVoteResponseV1 {
        bundle_id: vote.body.bundle_id,
        payload_digest,
        leg_ordinal: vote.body.leg_ordinal,
        vote,
    })
    .into_response()
}

/// Verify and fsync one aggregate Prepare or Commit certificate on a signer node.
pub async fn handler_phase_certificate(
    State(app): State<SharedAppState>,
    Extension(runtime): Extension<PrivateSettlementToriiRuntimeV1>,
    Extension(authenticated): Extension<VerifiedCanonicalRequest>,
    NoritoJson(request): NoritoJson<PrivateSettlementPhaseCertificateRequestV1>,
) -> Response {
    let Ok(store) = runtime.store() else {
        return private_settlement_unavailable();
    };
    let Ok(signer) = runtime.phase_signer() else {
        return private_settlement_unavailable();
    };
    if &authenticated.account != request.manifest.sponsor() {
        return error_response(StatusCode::FORBIDDEN, "private_settlement_sponsor_required");
    }
    let phase = request.certificate.body.phase;
    let checked = match validate_phase_request_blocking_v1(
        &app,
        &runtime,
        &store,
        &authenticated.account,
        request.manifest.clone(),
        request.payload_digest,
        PhaseRequestV1::Certificate(phase),
    )
    .await
    {
        Ok(window) => window,
        Err(response) => return response,
    };
    #[cfg(feature = "test-network-private-settlement-route-control")]
    if let Err(response) = apply_private_settlement_route_control_v1(
        match phase {
            PrivateSettlementPhaseV1::Prepare => {
                crate::private_settlement_route_control::Phase::Prepare
            }
            PrivateSettlementPhaseV1::Commit => {
                crate::private_settlement_route_control::Phase::Commit
            }
        },
        request.manifest.bundle_id,
        &request,
        &authenticated,
    )
    .await
    {
        return response;
    }
    let leg_ordinal = request.certificate.body.leg_ordinal;
    let payload_digest = request.payload_digest;
    let manifest = request.manifest;
    let certificate = request.certificate;
    let worker_app = Arc::clone(&app);
    // Certificate verification, the fsynced write and the record read run here.
    // A Prepare QC that crossed the deadline while queued must now pass
    // the registered-repair checks against this job's committed view.
    let acknowledged = runtime
        .run_blocking(
            PrivateSettlementPrincipalV1::Account(&authenticated.account),
            move || {
                let (view, window) = stored_phase_view_v1(
                    &worker_app,
                    &store,
                    &manifest,
                    payload_digest,
                    Some(checked),
                )?;
                let height = window.height;
                match window.handoff(phase)? {
                    PhaseCertificateHandoffV1::Ordinary => signer.persist_certificate(
                        &store,
                        &manifest,
                        payload_digest,
                        certificate,
                        height,
                    ),
                    PhaseCertificateHandoffV1::RegisteredPrepareRepair => signer
                        .persist_registered_prepare_certificate(
                            &view,
                            &store,
                            &manifest,
                            payload_digest,
                            certificate,
                            height,
                        ),
                }
                .map_err(map_phase_error)?;
                let status = store
                    .public_status(payload_digest, height)
                    .map_err(|_| map_phase_error(PrivateSettlementPhaseErrorV1))?;
                if status.leg_ordinal != leg_ordinal
                    || !phase_certificate_acknowledges_lifecycle_v1(phase, status.lifecycle)
                {
                    return Err(map_phase_error(PrivateSettlementPhaseErrorV1));
                }
                Ok(JsonBody(PrivateSettlementPhaseCertificateResponseV1 {
                    bundle_id: status.bundle_id,
                    payload_digest: status.payload_digest,
                    leg_ordinal,
                    phase,
                    lifecycle: lifecycle_dto(status.lifecycle),
                })
                .into_response())
            },
        )
        .await;
    match acknowledged {
        Ok(response) | Err(response) => response,
    }
}

/// Recover exact durable Prepare and Commit QCs as the immutable bundle sponsor.
///
/// Recovery serves existing custody, so it does not consult
/// [`private_settlement_admission_open_at_view_v1`]. The record's signed
/// retention and the sponsor binding decide.
pub async fn handler_phase_certificates_get(
    State(app): State<SharedAppState>,
    Extension(runtime): Extension<PrivateSettlementToriiRuntimeV1>,
    Extension(authenticated): Extension<VerifiedCanonicalRequest>,
    Path(payload_digest): Path<String>,
) -> Response {
    let payload_digest = match parse_digest(&payload_digest) {
        Ok(digest) => digest,
        Err(response) => return response,
    };
    let height = match view_height_v1(&app.state.view()) {
        Ok(height) => height,
        Err(response) => return response,
    };
    let store = match runtime.store() {
        Ok(store) => store,
        Err(response) => return response,
    };
    let sponsor = authenticated.account.clone();
    let recovered = runtime
        .run_blocking(
            PrivateSettlementPrincipalV1::Account(&authenticated.account),
            move || {
                store
                    .sponsor_phase_certificates(payload_digest, &sponsor, height)
                    .map_err(map_store_error)
            },
        )
        .await;
    let recovered = match recovered {
        Ok(recovered) => recovered,
        Err(response) => return response,
    };
    JsonBody(PrivateSettlementPhaseCertificatesResponseV1 {
        bundle_id: recovered.bundle_id,
        payload_digest: recovered.payload_digest,
        leg_ordinal: recovered.leg_ordinal,
        lifecycle: lifecycle_dto(recovered.lifecycle),
        prepare_certificate: recovered.prepare_certificate,
        commit_certificate: recovered.commit_certificate,
    })
    .into_response()
}

/// Persist one sponsor-authenticated encrypted leg through restricted DA.
///
/// After the sponsor check and the local committee-membership check, the
/// request policy, whose committee-authority check is cryptographic, runs on
/// the blocking pool under the sponsor's account permits; the promotion runs
/// in a second admitted job after any test-network route control.
pub async fn handler_leg_upload(
    State(app): State<SharedAppState>,
    Extension(runtime): Extension<PrivateSettlementToriiRuntimeV1>,
    Extension(authenticated): Extension<VerifiedCanonicalRequest>,
    NoritoJson(request): NoritoJson<PrivateSettlementLegUploadRequestV1>,
) -> Response {
    let Ok(store) = runtime.store() else {
        return private_settlement_unavailable();
    };
    // The runtime holds the availability signer whenever it holds a store.
    let Ok(signer) = runtime.availability_signer() else {
        return private_settlement_unavailable();
    };
    if &authenticated.account != request.manifest.sponsor() {
        return error_response(StatusCode::FORBIDDEN, "private_settlement_sponsor_required");
    }
    // Promotion needs this node's own provisional copy, which exists only if
    // this node is in the named committee; answer as promotion would.
    if !request
        .committee_authority
        .validators
        .iter()
        .any(|validator| validator == signer.peer_id())
    {
        return private_settlement_unavailable();
    }
    let policy_app = Arc::clone(&app);
    let (request, height) = match runtime
        .run_blocking(
            PrivateSettlementPrincipalV1::Account(&authenticated.account),
            move || {
                let view = policy_app.state.view();
                let height = view_height_v1(&view)?;
                validate_upload_policy(&policy_app, &view, &request, height)?;
                Ok((request, height))
            },
        )
        .await
    {
        Ok(checked) => checked,
        Err(response) => return response,
    };
    let bundle_id = request.manifest.bundle_id;
    #[cfg(feature = "test-network-private-settlement-route-control")]
    if let Err(response) = apply_private_settlement_route_control_v1(
        crate::private_settlement_route_control::Phase::RestrictedDa,
        bundle_id,
        &request,
        &authenticated,
    )
    .await
    {
        return response;
    }
    let payload_digest = request.payload.availability.body.payload_digest;
    let leg_ordinal = request.payload.statement.leg_ordinal;
    let sidecar = PrivateSettlementRestrictedSidecarV1 {
        manifest: request.manifest,
        policy: request.audit_policy,
        authority: request.committee_authority,
        payload: request.payload,
        stored_at_height: height,
    };
    // The provisional read, the fsynced promotion and the status read run here.
    let uploaded = runtime
        .run_blocking(
            PrivateSettlementPrincipalV1::Account(&authenticated.account),
            move || {
                let disposition = match store.promote(sidecar).map_err(map_store_error)? {
                    PrivateSettlementSidecarStoreOutcomeV1::Stored => {
                        PrivateSettlementLegUploadDispositionV1::Stored
                    }
                    PrivateSettlementSidecarStoreOutcomeV1::AlreadyStored => {
                        PrivateSettlementLegUploadDispositionV1::AlreadyStored
                    }
                };
                let status = store
                    .public_status(payload_digest, height)
                    .map_err(map_store_error)?;
                Ok((disposition, lifecycle_dto(status.lifecycle)))
            },
        )
        .await;
    let (disposition, lifecycle) = match uploaded {
        Ok(uploaded) => uploaded,
        Err(response) => return response,
    };
    JsonBody(PrivateSettlementLegUploadResponseV1 {
        bundle_id,
        payload_digest,
        leg_ordinal,
        disposition,
        lifecycle,
    })
    .into_response()
}

/// Return an allowlisted lifecycle projection for one encrypted leg.
///
/// The projection serves existing custody through the record's signed
/// retention, whether or not new admissions are open.
pub async fn handler_leg_status(
    State(app): State<SharedAppState>,
    Extension(runtime): Extension<PrivateSettlementToriiRuntimeV1>,
    Extension(authenticated): Extension<VerifiedCanonicalRequest>,
    Path(payload_digest): Path<String>,
) -> Response {
    let Ok(store) = runtime.store() else {
        return private_settlement_unavailable();
    };
    let height = match view_height_v1(&app.state.view()) {
        Ok(height) => height,
        Err(response) => return response,
    };
    let digest = match parse_digest(&payload_digest) {
        Ok(digest) => digest,
        Err(response) => return response,
    };
    let status = runtime
        .run_blocking(
            PrivateSettlementPrincipalV1::Account(&authenticated.account),
            move || store.public_status(digest, height).map_err(map_store_error),
        )
        .await;
    let status = match status {
        Ok(status) => status,
        Err(response) => return response,
    };
    JsonBody(PrivateSettlementLegStatusResponseV1 {
        bundle_id: status.bundle_id,
        payload_digest: status.payload_digest,
        leg_ordinal: status.leg_ordinal,
        route: status.route,
        stored_at_height: status.stored_at_height,
        lifecycle_height: status.lifecycle_height,
        expiry_height: status.expiry_height,
        lifecycle: lifecycle_dto(status.lifecycle),
    })
    .into_response()
}

/// Return proof and opaque delta material only to an exact committee validator.
///
/// The availability share promised this custody until its signed retention,
/// so the read does not depend on whether new admissions are open.
pub async fn handler_committee_proof(
    State(app): State<SharedAppState>,
    Extension(runtime): Extension<PrivateSettlementToriiRuntimeV1>,
    Extension(authenticated): Extension<crate::operator_signatures::AuthenticatedOperatorPublicKey>,
    Path(payload_digest): Path<String>,
) -> Response {
    let Ok(store) = runtime.store() else {
        return private_settlement_unavailable();
    };
    let height = match view_height_v1(&app.state.view()) {
        Ok(height) => height,
        Err(response) => return response,
    };
    let digest = match parse_digest(&payload_digest) {
        Ok(digest) => digest,
        Err(response) => return response,
    };
    let validator = iroha_model_base::peer::PeerId::from(authenticated.0);
    // The response, up to a full proof, is encoded inside the admitted job.
    let served = runtime
        .run_blocking(PrivateSettlementPrincipalV1::Operator, move || {
            let view = store
                .fetch_for_committee(digest, &validator, height)
                .map_err(map_store_error)?;
            Ok(JsonBody(PrivateSettlementCommitteeProofResponseV1 {
                manifest: view.manifest,
                audit_policy: view.policy,
                committee_authority: view.authority,
                statement: view.statement,
                proof: view.proof,
                delta: view.delta,
                audit_approvals: view.audit_approvals,
                audit_capsule_digest: view.audit_capsule_digest,
                availability: view.availability,
                lifecycle: lifecycle_dto(view.lifecycle),
            })
            .into_response())
        })
        .await;
    match served {
        Ok(response) | Err(response) => response,
    }
}

/// Return the material this validator's availability share covers to an exact
/// committee validator, whether or not the record was promoted.
///
/// The request names the final manifest and the certificate it binds for the
/// leg; the core read refuses a set-aside record, a manifest the committed
/// receipt contradicts, a certificate without this validator's signer bit, a
/// reader outside the leg committee and a height past signed retention, all as
/// `private_settlement_unavailable`. It writes nothing, so it does not depend
/// on whether new admissions are open.
pub async fn handler_retained_proof(
    State(app): State<SharedAppState>,
    Extension(runtime): Extension<PrivateSettlementToriiRuntimeV1>,
    Extension(authenticated): Extension<crate::operator_signatures::AuthenticatedOperatorPublicKey>,
    Path(payload_digest): Path<String>,
    NoritoJson(request): NoritoJson<PrivateSettlementRetainedProofRequestV1>,
) -> Response {
    let (Ok(store), Ok(signer)) = (runtime.store(), runtime.availability_signer()) else {
        return private_settlement_unavailable();
    };
    let digest = match parse_digest(&payload_digest) {
        Ok(digest) => digest,
        Err(response) => return response,
    };
    let validator = iroha_model_base::peer::PeerId::from(authenticated.0);
    // The response, up to a full proof, is encoded inside the admitted job.
    let served = runtime
        .run_blocking(PrivateSettlementPrincipalV1::Operator, move || {
            let state = app.state.view();
            let view = fetch_private_settlement_retained_committee_view_v1(
                &state,
                &store,
                digest,
                signer.peer_id(),
                &validator,
                &request.manifest,
                &request.availability,
            )
            .map_err(map_store_error)?;
            Ok(JsonBody(PrivateSettlementRetainedProofResponseV1 {
                authoritative_height: view.authoritative_height,
                manifest: view.manifest,
                audit_policy: view.audit_policy,
                committee_authority: view.committee_authority,
                statement: view.statement,
                proof: view.proof,
                delta: view.delta,
                audit_capsule_digest: view.audit_capsule_digest,
                availability: view.availability,
            })
            .into_response())
        })
        .await;
    match served {
        Ok(response) | Err(response) => response,
    }
}

/// Return the retained encrypted capsule this validator's availability share
/// covers to an exact governed auditor, whether or not the record was promoted.
///
/// The share-covered read is the one [`handler_retained_proof`] performs; the
/// auditor is then authorized against committed pool governance exactly as for
/// [`handler_auditor_capsule`]. Proof bytes are absent.
pub async fn handler_retained_capsule(
    State(app): State<SharedAppState>,
    Extension(runtime): Extension<PrivateSettlementToriiRuntimeV1>,
    Extension(authenticated): Extension<crate::operator_signatures::AuthenticatedOperatorPublicKey>,
    Path(payload_digest): Path<String>,
    NoritoJson(request): NoritoJson<PrivateSettlementRetainedCapsuleRequestV1>,
) -> Response {
    let (Ok(store), Ok(signer)) = (runtime.store(), runtime.availability_signer()) else {
        return private_settlement_unavailable();
    };
    let digest = match parse_digest(&payload_digest) {
        Ok(digest) => digest,
        Err(response) => return response,
    };
    let served = runtime
        .run_blocking(PrivateSettlementPrincipalV1::Operator, move || {
            let state = app.state.view();
            let view = fetch_private_settlement_retained_auditor_view_v1(
                &state,
                &store,
                digest,
                signer.peer_id(),
                &request.manifest,
                &request.availability,
                &request.audit_policy,
                &authenticated.0,
            )
            .map_err(map_store_error)?;
            let material = view.material;
            Ok(JsonBody(PrivateSettlementRetainedCapsuleResponseV1 {
                authoritative_height: view.authoritative_height,
                manifest: material.manifest,
                audit_policy: material.audit_policy,
                access_audit_policy: view.access_policy,
                committee_authority: material.committee_authority,
                statement: material.statement,
                delta: material.delta,
                audit_capsule: material.audit_capsule,
                availability: material.availability,
            })
            .into_response())
        })
        .await;
    match served {
        Ok(response) | Err(response) => response,
    }
}

/// Authorize one governed auditor against one committed view.
///
/// Reading retained capsule material serves existing custody, so this does
/// not consult [`private_settlement_admission_open_at_view_v1`]. The auditor
/// approval route checks admission before recording new evidence.
#[expect(
    clippy::result_large_err,
    reason = "HTTP rejections retain the complete Axum response at this transport boundary."
)]
fn governed_auditor_view(
    app: &SharedAppState,
    runtime: &PrivateSettlementToriiRuntimeV1,
    payload_digest: &str,
    access_policy: &iroha_data_model::nexus::PrivateSettlementAuditPolicyV1,
    signing_key: &PublicKey,
) -> Result<
    (
        Hash,
        u64,
        iroha_core::private_settlement::PrivateSettlementAuthenticatedAuditorViewV1,
    ),
    Response,
> {
    let store = runtime.store()?;
    let state = app.state.view();
    let height = view_height_v1(&state)?;
    let digest = parse_digest(payload_digest)?;
    let authenticated = fetch_private_settlement_auditor_view_v1(
        &state,
        &store,
        digest,
        access_policy,
        signing_key,
    )
    .map_err(map_store_error)?;
    Ok((digest, height, authenticated))
}

/// Return the padded encrypted capsule only to an exact governed auditor key.
pub async fn handler_auditor_capsule(
    State(app): State<SharedAppState>,
    Extension(runtime): Extension<PrivateSettlementToriiRuntimeV1>,
    Extension(authenticated): Extension<crate::operator_signatures::AuthenticatedOperatorPublicKey>,
    Path(payload_digest): Path<String>,
    NoritoJson(request): NoritoJson<PrivateSettlementAuditorCapsuleRequestV1>,
) -> Response {
    let worker_runtime = runtime.clone();
    // The durable-record read and the responder signature run here.
    let served = runtime
        .run_blocking(PrivateSettlementPrincipalV1::Operator, move || {
            Ok(auditor_capsule_v1(
                &app,
                &worker_runtime,
                &payload_digest,
                &request,
                &authenticated.0,
            ))
        })
        .await;
    match served {
        Ok(response) | Err(response) => response,
    }
}

/// Blocking body of [`handler_auditor_capsule`].
fn auditor_capsule_v1(
    app: &SharedAppState,
    runtime: &PrivateSettlementToriiRuntimeV1,
    payload_digest: &str,
    request: &PrivateSettlementAuditorCapsuleRequestV1,
    signing_key: &PublicKey,
) -> Response {
    let Ok(signer) = runtime.availability_signer() else {
        return private_settlement_unavailable();
    };
    let (payload_digest, authoritative_height, authenticated_view) = match governed_auditor_view(
        app,
        runtime,
        payload_digest,
        &request.audit_policy,
        signing_key,
    ) {
        Ok(value) => value,
        Err(response) => return response,
    };
    let access_audit_policy = authenticated_view.access_policy;
    let view = authenticated_view.view;
    let lifecycle = lifecycle_dto(view.lifecycle);
    let view_digest = match (PrivateSettlementAuditorViewDigestMaterialV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        authoritative_height,
        manifest: view.manifest.clone(),
        access_audit_policy: access_audit_policy.clone(),
        audit_policy: view.policy.clone(),
        committee_authority: view.authority.clone(),
        statement: view.statement.clone(),
        delta: view.delta.clone(),
        audit_capsule: view.audit_capsule.clone(),
        availability: view.availability.clone(),
        lifecycle_code: lifecycle.attestation_code(),
    })
    .digest()
    {
        Ok(digest) => digest,
        Err(_) => {
            return error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "private_settlement_service_unavailable",
            );
        }
    };
    let authority_digest = match view.authority.digest() {
        Ok(digest) => digest,
        Err(_) => {
            return error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "private_settlement_service_unavailable",
            );
        }
    };
    let attestation = match signer.sign_auditor_view(
        PrivateSettlementAuditorViewAttestationBodyV1 {
            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
            network_id: view.manifest.network_id,
            payload_digest,
            view_digest,
            authority_digest,
            lifecycle_code: lifecycle.attestation_code(),
            authoritative_height,
            responder: signer.peer_id().clone(),
        },
        &view.authority,
    ) {
        Ok(attestation) => attestation,
        Err(error) => return map_availability_error(error),
    };
    JsonBody(PrivateSettlementAuditorCapsuleResponseV1 {
        authoritative_height,
        manifest: view.manifest,
        access_audit_policy,
        audit_policy: view.policy,
        committee_authority: view.authority,
        statement: view.statement,
        delta: view.delta,
        audit_capsule: view.audit_capsule,
        availability: view.availability,
        lifecycle,
        responder_attestation: attestation,
    })
    .into_response()
}

/// Persist one approval after binding its body to the authenticated auditor key.
pub async fn handler_auditor_approval(
    State(app): State<SharedAppState>,
    Extension(runtime): Extension<PrivateSettlementToriiRuntimeV1>,
    Extension(authenticated): Extension<crate::operator_signatures::AuthenticatedOperatorPublicKey>,
    Path(payload_digest): Path<String>,
    NoritoJson(request): NoritoJson<PrivateSettlementAuditApprovalRequestV1>,
) -> Response {
    let worker_runtime = runtime.clone();
    // The durable-record read, the fsynced approval write and the responder
    // signature run here.
    let recorded = runtime
        .run_blocking(PrivateSettlementPrincipalV1::Operator, move || {
            Ok(auditor_approval_v1(
                &app,
                &worker_runtime,
                &payload_digest,
                request,
                &authenticated.0,
            ))
        })
        .await;
    match recorded {
        Ok(response) | Err(response) => response,
    }
}

// The sidecar reads may span publication of an unrelated bundle. Only an
// advancing committed height permits another read. Re-run authorization
// from scratch at most twice and discard the stale material before each pass.
// A failed authorization, changed policy or rollback cannot grant access.
// There is no write, signature or network retry inside this loop.
#[expect(
    clippy::result_large_err,
    reason = "HTTP rejections retain the complete Axum response at this transport boundary."
)]
fn current_audit_material<T, C>(
    mut read: impl FnMut() -> Result<(u64, T), Response>,
    mut current: impl FnMut() -> Result<(u64, C), Response>,
) -> Result<(u64, T, C), Response> {
    let mut minimum = 0;
    for _ in 0..3 {
        let (height, material) = read()?;
        if height < minimum {
            return Err(private_settlement_unavailable());
        }
        let (tip, config) = current()?;
        match tip.cmp(&height) {
            std::cmp::Ordering::Equal => return Ok((height, material, config)),
            std::cmp::Ordering::Less => return Err(private_settlement_unavailable()),
            std::cmp::Ordering::Greater => minimum = tip,
        }
    }
    Err(private_settlement_unavailable())
}

/// Blocking body of [`handler_auditor_approval`].
fn auditor_approval_v1(
    app: &SharedAppState,
    runtime: &PrivateSettlementToriiRuntimeV1,
    payload_digest: &str,
    request: PrivateSettlementAuditApprovalRequestV1,
    signing_key: &PublicKey,
) -> Response {
    let Ok(signer) = runtime.availability_signer() else {
        return private_settlement_unavailable();
    };
    let approval: PrivateSettlementAuditApprovalV1 = request.approval;
    let checked = current_audit_material(
        || {
            let (digest, height, authenticated) = governed_auditor_view(
                app,
                runtime,
                payload_digest,
                &request.audit_policy,
                signing_key,
            )?;
            if authenticated.access_policy != authenticated.view.policy
                || approval.body.auditor_id != authenticated.auditor_id
                || !authenticated
                    .view
                    .authority
                    .validators
                    .contains(signer.peer_id())
            {
                return Err(private_settlement_unavailable());
            }
            let status = runtime
                .store()?
                .public_status(digest, height)
                .map_err(map_store_error)?;
            Ok((height, (digest, authenticated, status.stored_at_height)))
        },
        || {
            let state = app.state.view();
            let tip = view_height_v1(&state)?;
            Ok((
                tip,
                private_settlement_admission_open_at_view_v1(tip, &state)?,
            ))
        },
    );
    let (height, (digest, authenticated_view, stored_at), config) = match checked {
        Ok(material) => material,
        Err(response) => return response,
    };
    if height > stored_at.saturating_add(config.audit_timeout_blocks) {
        return error_response(StatusCode::CONFLICT, "private_settlement_audit_timeout");
    }
    let authority = authenticated_view.view.authority.clone();
    let network_id = approval.body.network_id;
    let approval_digest = match approval.digest() {
        Ok(digest) => digest,
        Err(_) => return private_settlement_unavailable(),
    };
    let outcome = match runtime.store().and_then(|store| {
        store
            .record_audit_approval(digest, approval, height)
            .map_err(map_store_error)
    }) {
        Ok(outcome) => outcome,
        Err(response) => return response,
    };
    let lifecycle = if outcome.audited {
        PrivateSettlementLifecycleDtoV1::Audited
    } else {
        PrivateSettlementLifecycleDtoV1::Collecting
    };
    let bundle_id = authenticated_view.view.manifest.bundle_id;
    let leg_ordinal = authenticated_view.view.statement.leg_ordinal;
    let acknowledgement_digest =
        match (PrivateSettlementAuditApprovalAcknowledgementDigestMaterialV1 {
            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
            authoritative_height: height,
            bundle_id,
            payload_digest: digest,
            leg_ordinal,
            committee_authority: authority.clone(),
            collected: outcome.collected,
            required: outcome.required,
            newly_recorded: outcome.newly_recorded,
            lifecycle_code: lifecycle.attestation_code(),
        })
        .digest()
        {
            Ok(digest) => digest,
            Err(_) => return private_settlement_unavailable(),
        };
    let authority_digest = match authority.digest() {
        Ok(digest) => digest,
        Err(_) => return private_settlement_unavailable(),
    };
    let responder_attestation = match signer.sign_audit_approval_acknowledgement(
        PrivateSettlementAuditApprovalAcknowledgementAttestationBodyV1 {
            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
            network_id,
            payload_digest: digest,
            approval_digest,
            acknowledgement_digest,
            authority_digest,
            lifecycle_code: lifecycle.attestation_code(),
            authoritative_height: height,
            responder: signer.peer_id().clone(),
        },
        &authority,
    ) {
        Ok(attestation) => attestation,
        Err(error) => return map_availability_error(error),
    };
    JsonBody(PrivateSettlementAuditApprovalResponseV1 {
        authoritative_height: height,
        bundle_id,
        payload_digest: digest,
        leg_ordinal,
        committee_authority: authority,
        collected: outcome.collected,
        required: outcome.required,
        newly_recorded: outcome.newly_recorded,
        lifecycle,
        responder_attestation,
    })
    .into_response()
}

enum ExactPrivateSettlementCarrierV1<'a> {
    RegisterPrepare(&'a RegisterAtomicPrivateSettlementPrepareV1),
    Finalize(&'a FinalizeAtomicPrivateSettlementV1),
    Abort(&'a AbortAtomicPrivateSettlementV1),
}

impl ExactPrivateSettlementCarrierV1<'_> {
    fn manifest(&self) -> &iroha_data_model::nexus::AtomicPrivateSettlementV1 {
        match self {
            Self::RegisterPrepare(carrier) => &carrier.barrier.manifest,
            Self::Finalize(carrier) => &carrier.commit_bundle.manifest,
            Self::Abort(carrier) => &carrier.manifest,
        }
    }

    fn is_structurally_admissible(&self, current_height: u64, max_participants: u16) -> bool {
        let manifest = self.manifest();
        if manifest.validate().is_err() || manifest.legs.len() > usize::from(max_participants) {
            return false;
        }
        match self {
            Self::RegisterPrepare(carrier) => {
                private_settlement_prepare_registration_height_is_live_v1(
                    current_height,
                    manifest.authority_context_height,
                    manifest.expiry_height,
                ) && carrier.barrier.validate_shape().is_ok()
                    && carrier.barrier.deltas.len() <= usize::from(max_participants)
                    && carrier.barrier.prepare_certificates.len() == carrier.barrier.deltas.len()
            }
            Self::Finalize(carrier) => {
                let candidate_receipt = carrier
                    .commit_bundle
                    .clone()
                    .into_receipt(manifest.authority_context_height);
                private_settlement_carrier_height_is_live_v1(
                    current_height,
                    manifest.authority_context_height,
                    manifest.expiry_height,
                ) && candidate_receipt.validate_shape().is_ok()
                    && carrier.commit_bundle.legs.len() <= usize::from(max_participants)
            }
            Self::Abort(carrier) => private_settlement_abort_height_is_admissible_v1(
                current_height,
                manifest.authority_context_height,
                manifest.expiry_height,
                carrier.reason,
            ),
        }
    }
}

#[expect(
    clippy::result_large_err,
    reason = "HTTP rejections retain the complete Axum response at this transport boundary."
)]
fn exact_private_settlement_carrier(
    transaction: &SignedTransaction,
) -> Result<ExactPrivateSettlementCarrierV1<'_>, Response> {
    let Executable::Instructions(instructions) = transaction.instructions() else {
        return Err(error_response(
            StatusCode::BAD_REQUEST,
            "private_settlement_invalid_carrier",
        ));
    };
    if instructions.len() != 1 {
        return Err(error_response(
            StatusCode::BAD_REQUEST,
            "private_settlement_invalid_carrier",
        ));
    }
    let instruction = instructions[0].as_any();
    if let Some(carrier) = instruction.downcast_ref::<RegisterAtomicPrivateSettlementPrepareV1>() {
        return Ok(ExactPrivateSettlementCarrierV1::RegisterPrepare(carrier));
    }
    if let Some(carrier) = instruction.downcast_ref::<FinalizeAtomicPrivateSettlementV1>() {
        return Ok(ExactPrivateSettlementCarrierV1::Finalize(carrier));
    }
    if let Some(carrier) = instruction.downcast_ref::<AbortAtomicPrivateSettlementV1>() {
        return Ok(ExactPrivateSettlementCarrierV1::Abort(carrier));
    }
    Err(error_response(
        StatusCode::BAD_REQUEST,
        "private_settlement_invalid_carrier",
    ))
}

/// Admit one exact sponsor-signed global Prepare-lock, finalization, or abort carrier.
pub async fn handler_bundle_submit(
    State(app): State<SharedAppState>,
    Extension(authenticated): Extension<VerifiedCanonicalRequest>,
    headers: HeaderMap,
    accept: Option<crate::utils::extractors::ExtractAccept>,
    NoritoJson(request): NoritoJson<PrivateSettlementBundleSubmitRequestV1>,
) -> Result<Response, crate::Error> {
    let transaction = request.transaction;
    // Live admission's checks before step S come first (`specs/account_id_commitment.md`
    // section 5.3; review round 3B, F5): a carrier whose witness does not bind its authority
    // is `AuthorityWitnessMismatch`, and a foreign network is admission's envelope refusal,
    // whatever this route's own carrier checks below would say. Those checks read the
    // authority, the fee intent, the signature count and an encoded length, never a carried
    // key, algorithm or member. Step S runs at submission.
    crate::routing::submission_pre_signature_checks(&app.state, &transaction)?;
    let carrier = exact_private_settlement_carrier(&transaction).map_err(|_| {
        crate::Error::AppQueryValidation {
            code: "private_settlement_invalid_carrier",
            message: "private-settlement carrier is invalid".to_owned(),
        }
    })?;
    let manifest = carrier.manifest();
    let invalid = || crate::Error::AppQueryValidation {
        code: "private_settlement_invalid_carrier",
        message: "private-settlement carrier is invalid".to_owned(),
    };
    // Use the same committed cut for the carrier bounds, sponsor and
    // admission window. Release the view before asynchronous submission.
    let (height, max_carrier_bytes, max_participants) = {
        let view = app.state.view();
        let height = view_height_v1(&view).map_err(|_| crate::Error::AppServiceUnavailable {
            code: "private_settlement_height_unavailable",
            message: "private-settlement height is unavailable".to_owned(),
        })?;
        let (max_carrier_bytes, max_participants) = match &carrier {
            ExactPrivateSettlementCarrierV1::RegisterPrepare(register) => {
                let config = validate_phase_manifest_policy_at_view(
                    &app,
                    &view,
                    manifest,
                    height,
                    PrivateSettlementManifestStageV1::Certified,
                )
                .map_err(|error| match error {
                    ManifestPolicyError::Deferred(original) => {
                        crate::Error::TransactionAdmissionDeferred(original)
                    }
                    ManifestPolicyError::Unavailable | ManifestPolicyError::PhaseRejected => {
                        invalid()
                    }
                })?;
                // Register creates a lock. Even the first lock must leave room
                // for cleanup under the generic limits Core checks at commit.
                let limits = view.world().parameters().transaction();
                validate_private_settlement_continuation_context(
                    limits.max_tx_bytes(),
                    limits.max_signatures(),
                    &config,
                )
                .map_err(|_| invalid())?;
                let reserved = norito::core::classify_decode_attempt(|| {
                    iroha_data_model::nexus::private_settlement_required_continuation_bytes_v1(
                        &transaction,
                        register,
                    )
                })
                .map_err(|error| match error.into_local_refusal() {
                    Ok(original) => crate::Error::TransactionAdmissionDeferred(original.into()),
                    Err(_) => invalid(),
                })?;
                if reserved > config.max_carrier_bytes {
                    return Err(invalid());
                }
                (config.max_carrier_bytes, config.max_participants)
            }
            ExactPrivateSettlementCarrierV1::Finalize(_)
            | ExactPrivateSettlementCarrierV1::Abort(_) => (
                iroha_data_model::privacy::PRIVATE_SETTLEMENT_MAX_CLEANUP_TRANSACTION_BYTES_V1,
                u16::try_from(iroha_data_model::nexus::ATOMIC_PRIVATE_SETTLEMENT_MAX_LEGS_V1)
                    .map_err(|_| invalid())?,
            ),
        };
        (height, max_carrier_bytes, max_participants)
    };
    let carrier_within_bound =
        private_settlement_carrier_within_frame_bound_v1(&transaction, max_carrier_bytes).map_err(
            |error| match error {
                ExecutionAttemptError::Deferred(original) => {
                    crate::Error::TransactionAdmissionDeferred(original)
                }
                ExecutionAttemptError::Rejected(_) => invalid(),
            },
        )?;
    if &authenticated.account != manifest.sponsor()
        || transaction.authority() != manifest.sponsor()
        || transaction.fee_payment_intent() != &manifest.public_fee_intent
        || transaction.signature_count()
            > iroha_data_model::privacy::PRIVATE_SETTLEMENT_MAX_CARRIER_SIGNERS_V1
        || manifest.validate_sponsor().is_err()
        || manifest.network_id != app.state.network_id
        || !carrier.is_structurally_admissible(height, max_participants)
        || !carrier_within_bound
    {
        return Err(invalid());
    }
    let bundle_id = manifest.bundle_id;
    let carrier_id = Hash::from(transaction.hash());
    let admitted =
        crate::submit_signed_transaction_for_ingress(app, headers, accept, transaction).await?;
    if !admitted.status().is_success() {
        return Ok(admitted);
    }
    let mut response = JsonBody(PrivateSettlementBundleSubmitResponseV1 {
        bundle_id,
        accepted_at_height: height,
        carrier_id,
    })
    .into_response();
    *response.status_mut() = admitted.status();
    Ok(response)
}

/// Return an allowlisted aggregate bundle lifecycle.
pub async fn handler_bundle_status(
    State(app): State<SharedAppState>,
    Extension(runtime): Extension<PrivateSettlementToriiRuntimeV1>,
    Path(bundle_id): Path<String>,
) -> Response {
    let bundle_id = match parse_digest(&bundle_id) {
        Ok(bundle_id) => bundle_id,
        Err(response) => return response,
    };
    let worker_runtime = runtime.clone();
    // Unauthenticated polling draws on its own pool; the sidecar read runs here.
    let served = runtime
        .run_blocking(PrivateSettlementPrincipalV1::Public, move || {
            Ok(bundle_status_v1(&app, &worker_runtime, bundle_id))
        })
        .await;
    match served {
        Ok(response) | Err(response) => response,
    }
}

/// Blocking body of [`handler_bundle_status`].
fn bundle_status_v1(
    app: &SharedAppState,
    runtime: &PrivateSettlementToriiRuntimeV1,
    bundle_id: Hash,
) -> Response {
    let view = app.state.view();
    let height = match u64::try_from(view.height()) {
        Ok(height) => height,
        Err(_) => {
            return error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "private_settlement_height_unavailable",
            );
        }
    };
    if height == 0 {
        return private_settlement_unavailable();
    }
    // An admission-policy change cannot erase an already committed outcome.
    // Height and both terminal records belong to this one original World view.
    let world = view.world();
    let receipt = world.private_settlement_receipt_v1(&bundle_id).cloned();
    let abort = world.private_settlement_abort_v1(&bundle_id).copied();
    if let Some(receipt) = receipt {
        return JsonBody(PrivateSettlementBundleStatusResponseV1 {
            manifest: Some(receipt.manifest),
            lifecycle: PrivateSettlementLifecycleDtoV1::Finalized,
            finalized_height: Some(receipt.finalized_height),
        })
        .into_response();
    }
    let sidecar = runtime.store().and_then(|store| {
        store
            .public_bundle_status(bundle_id, height)
            .map_err(map_store_error)
    });
    if let Some(abort) = abort {
        let manifest = sidecar.ok().map(|status| status.manifest);
        let lifecycle = if abort.reason == PrivateSettlementAbortReasonV1::Expired {
            PrivateSettlementLifecycleDtoV1::Expired
        } else {
            PrivateSettlementLifecycleDtoV1::Aborted
        };
        return JsonBody(PrivateSettlementBundleStatusResponseV1 {
            manifest,
            lifecycle,
            finalized_height: Some(abort.finalized_height),
        })
        .into_response();
    }
    let status = match sidecar {
        Ok(status) => status,
        Err(response) => return response,
    };
    JsonBody(PrivateSettlementBundleStatusResponseV1 {
        manifest: Some(status.manifest),
        lifecycle: lifecycle_dto(status.lifecycle),
        finalized_height: None,
    })
    .into_response()
}

/// Read only public terminal state; absence makes no claim about local sidecars.
fn public_bundle_receipt(
    bundle_id: Hash,
    receipt: Option<iroha_data_model::nexus::PrivateSettlementReceiptV1>,
    abort: Option<iroha_data_model::nexus::PrivateSettlementAbortReceiptV1>,
) -> PrivateSettlementBundleReceiptResponseV1 {
    receipt.map_or_else(
        || {
            abort.map_or_else(
                || PrivateSettlementBundleReceiptResponseV1::Pending { bundle_id },
                PrivateSettlementBundleReceiptResponseV1::Aborted,
            )
        },
        PrivateSettlementBundleReceiptResponseV1::Finalized,
    )
}

/// Return public terminal state from one committed view, independently of sidecar placement.
///
/// A finalized receipt can be megabytes; reading, cloning and encoding it run
/// as one admitted job of the public pool.
pub async fn handler_bundle_receipt(
    State(app): State<SharedAppState>,
    Extension(runtime): Extension<PrivateSettlementToriiRuntimeV1>,
    Path(bundle_id): Path<String>,
) -> Response {
    let bundle_id = match parse_digest(&bundle_id) {
        Ok(bundle_id) => bundle_id,
        Err(response) => return response,
    };
    let served = runtime
        .run_blocking(PrivateSettlementPrincipalV1::Public, move || {
            Ok(bundle_receipt_v1(&app, bundle_id))
        })
        .await;
    match served {
        Ok(response) | Err(response) => response,
    }
}

/// Blocking body of [`handler_bundle_receipt`].
fn bundle_receipt_v1(app: &SharedAppState, bundle_id: Hash) -> Response {
    let view = app.state.view();
    let height = match u64::try_from(view.height()) {
        Ok(height) => height,
        Err(_) => {
            return error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "private_settlement_height_unavailable",
            );
        }
    };
    if height == 0 {
        return private_settlement_unavailable();
    }
    let world = view.world();
    JsonBody(public_bundle_receipt(
        bundle_id,
        world.private_settlement_receipt_v1(&bundle_id).cloned(),
        world.private_settlement_abort_v1(&bundle_id).copied(),
    ))
    .into_response()
}

#[cfg(test)]
#[path = "private_settlement_padding_class_tests.rs"]
mod padding_class_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, HashOf, KeyPair};
    use iroha_data_model::{
        NetworkId,
        account::AccountId,
        block::BlockHeader,
        nexus::{
            AtomicPrivateSettlementV1, PrivateSettlementLegCommitmentV1, PrivateSettlementRouteV1,
        },
        privacy::PrivacyPoolIdV1,
        transaction::FeePaymentIntent,
    };
    use iroha_model_base::{topology::DataSpaceId, topology::LaneId};

    #[test]
    fn approval_refresh_discards_stale_material_and_checks_the_new_authority() {
        let mut reads = [(10, "old"), (11, "next"), (14, "current")].into_iter();
        let mut tips = [(11, 1), (13, 2), (14, 3)].into_iter();
        let selected =
            current_audit_material(|| Ok(reads.next().unwrap()), || Ok(tips.next().unwrap()))
                .unwrap();
        assert_eq!(selected, (14, "current", 3));
        let mut calls = 0;
        let denied = current_audit_material(
            || {
                calls += 1;
                match calls {
                    1 => Ok((10, ())),
                    2 => Err(error_response(StatusCode::FORBIDDEN, "revoked")),
                    _ => panic!("denial must be terminal"),
                }
            },
            || Ok((11, ())),
        )
        .unwrap_err();
        assert_eq!(denied.status(), StatusCode::FORBIDDEN);
        assert_eq!(calls, 2);
    }

    #[test]
    fn approval_refresh_refuses_rollback_policy_failure_and_unstable_tip() {
        assert!(current_audit_material(|| Ok((3, ())), || Ok((2, ()))).is_err());
        let mut tips = [5, 4].into_iter();
        assert!(current_audit_material(|| Ok((4, ())), || Ok((tips.next().unwrap(), ()))).is_err());
        let mut reads = 0;
        let denied = current_audit_material::<_, ()>(
            || {
                reads += 1;
                Ok((3, ()))
            },
            || Err(error_response(StatusCode::FORBIDDEN, "disabled")),
        )
        .unwrap_err();
        assert_eq!(denied.status(), StatusCode::FORBIDDEN);
        assert_eq!(reads, 1);
        let mut height = 0;
        let mut tip = 1;
        let stale = current_audit_material(
            || {
                height += 1;
                Ok((height, ()))
            },
            || {
                tip += 1;
                Ok((tip, ()))
            },
        );
        assert!(stale.is_err());
        assert_eq!(height, 3);
    }

    #[tokio::test]
    async fn availability_refusals_retain_public_codes_across_typed_error_negotiation() {
        use axum::{Router, body::Body, http::Request, routing::post};
        use tower::ServiceExt as _;

        for code in [
            "private_settlement_invalid_request",
            "private_settlement_phase_rejected",
        ] {
            let router = Router::new()
                .route(
                    "/",
                    post(move || async move { error_response(StatusCode::BAD_REQUEST, code) }),
                )
                .layer(axum::middleware::from_fn(
                    crate::enforce_typed_error_contract,
                ));
            for (mime, format) in [
                ("application/json", crate::ResponseFormat::Json),
                (
                    crate::utils::NORITO_MIME_TYPE,
                    crate::ResponseFormat::Norito,
                ),
            ] {
                let request = Request::post("/")
                    .header("accept", mime)
                    .body(Body::empty())
                    .unwrap();
                let response = router.clone().oneshot(request).await.unwrap();
                assert_eq!(response.status(), StatusCode::BAD_REQUEST);
                let body = axum::body::to_bytes(response.into_body(), 4096)
                    .await
                    .unwrap();
                let envelope = crate::decode_error_envelope(&body, format).expect("public refusal");
                assert_eq!(envelope.code(), code);
                assert_eq!(envelope.message(), "The request is invalid.");
                assert!(envelope.details.is_none());
            }
        }
    }

    /// The share route takes the provisional manifest the SDK and wallet
    /// emit before any certificate exists; every later route takes the final
    /// manifest. A mixed manifest passes neither.
    #[test]
    fn share_requests_carry_the_provisional_manifest_and_later_routes_the_final_one() {
        use iroha_core_privacy::privacy_engines::atomic_private_settlement::test_fixtures::{
            aps_provisional_material_fixture_v1, aps_sidecar_material_fixture_v1,
        };

        let fixture = aps_sidecar_material_fixture_v1();
        let parts = &fixture.sidecar;
        // Before any certificate: the request body exactly as the SDK builds
        // it (`norito::json::to_vec` of the share request), decoded as Torii's
        // JSON extractor does.
        let material = aps_provisional_material_fixture_v1(
            &parts.manifest,
            &parts.policy,
            &parts.authority,
            &parts.payload,
        );
        let sent = PrivateSettlementAvailabilityShareRequestV1 {
            material: material.clone(),
        };
        let body = norito::json::to_vec(&sent).expect("SDK share request encoding");
        let request: PrivateSettlementAvailabilityShareRequestV1 =
            norito::json::from_slice(&body).expect("Torii share request decoding");
        assert_eq!(request, sent);
        assert!(
            share_material_shape_admissible_v1(&request.material),
            "the SDK's first share request passes the share route's shape checks"
        );
        assert!(manifest_shape_admissible_v1(
            &request.material.manifest,
            PrivateSettlementManifestStageV1::Provisional
        ));
        assert!(
            !manifest_shape_admissible_v1(
                &request.material.manifest,
                PrivateSettlementManifestStageV1::Certified
            ),
            "a provisional manifest is refused where the final one is due"
        );

        // After the certificates exist: the final manifest that promotion,
        // the phase routes and carrier submission carry.
        assert!(manifest_shape_admissible_v1(
            &parts.manifest,
            PrivateSettlementManifestStageV1::Certified
        ));
        assert!(!manifest_shape_admissible_v1(
            &parts.manifest,
            PrivateSettlementManifestStageV1::Provisional
        ));
        let mut final_on_share = material.clone();
        final_on_share.manifest = parts.manifest.clone();
        assert!(
            !share_material_shape_admissible_v1(&final_on_share),
            "a final manifest is refused on the share route"
        );

        // One leg certified, the other still reserved.
        let mut mixed = material.manifest.clone();
        mixed.legs[0].availability_certificate_digest =
            parts.manifest.legs[0].availability_certificate_digest;
        assert!(!manifest_shape_admissible_v1(
            &mixed,
            PrivateSettlementManifestStageV1::Provisional
        ));
        assert!(!manifest_shape_admissible_v1(
            &mixed,
            PrivateSettlementManifestStageV1::Certified
        ));
    }

    fn abort_carrier_manifest_fixture() -> AtomicPrivateSettlementV1 {
        let sponsor = KeyPair::from_seed(vec![0xD4; 32], Algorithm::Ed25519);
        carrier_manifest_for_sponsor(AccountId::new(sponsor.public_key().clone()))
    }

    fn carrier_manifest_for_sponsor(sponsor: AccountId) -> AtomicPrivateSettlementV1 {
        let mut manifest = AtomicPrivateSettlementV1::new(
            AtomicPrivateSettlementV1::VERSION,
            NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(
                b"carrier bound network",
            ))),
            Hash::new(b"carrier bound bundle"),
            10,
            20,
            sponsor,
            None,
            FeePaymentIntent::authority(Vec::new(), None),
            Hash::new(b"carrier bound fee intent"),
            Hash::new(b"carrier bound reimbursement"),
            0,
            (0_u8..2)
                .map(|ordinal| PrivateSettlementLegCommitmentV1 {
                    ordinal,
                    route: PrivateSettlementRouteV1 {
                        dataspace_id: DataSpaceId::new(u64::from(ordinal) + 1),
                        lane_id: LaneId::new(u32::from(ordinal) + 1),
                        lane_incarnation: Hash::new([ordinal, 0x11]),
                    },
                    pool_id: PrivacyPoolIdV1::new([ordinal + 1; 32]),
                    asset_binding_commitment: Hash::new([ordinal, 0x22]),
                    audit_policy_digest: Hash::new([ordinal, 0x33]),
                    payload_digest: Hash::new([ordinal, 0x44]),
                    availability_certificate_digest: Hash::new([ordinal, 0x55]),
                    delta_digest: Hash::new([ordinal, 0x66]),
                })
                .collect(),
        );
        manifest.fee_intent_digest = manifest
            .computed_fee_intent_digest()
            .expect("fixture fee intent hashes");
        manifest.bundle_id = manifest
            .computed_bundle_id()
            .expect("fixture bundle hashes");
        manifest
    }

    #[cfg(feature = "app_api")]
    #[tokio::test]
    async fn bundle_submit_admits_the_carrier_before_its_own_checks() {
        // Review round 3B, F5: the bundle route runs live admission's checks before step S
        // ahead of its own carrier checks. A carrier that is route-invalid (its manifest names
        // another network, and another account authenticated the request) and whose witness
        // does not bind its sponsor authority is refused at W4 with the admission reject
        // code, not as an invalid carrier. The same carrier with its own binding witness gets
        // the route's refusal. Neither reaches the queue.
        let app = crate::tests_runtime_handlers::mk_app_state_for_tests();
        let sponsor = KeyPair::from_seed(vec![0xD4; 32], Algorithm::Ed25519);
        let manifest = abort_carrier_manifest_fixture();
        assert_eq!(
            manifest.sponsor(),
            &AccountId::new(sponsor.public_key().clone())
        );
        assert_ne!(
            manifest.network_id,
            *app.state.network_id_ref(),
            "the manifest names another network, so the carrier is route-invalid"
        );
        let carrier = iroha_data_model::transaction::TransactionBuilder::new(
            *app.state.network_id_ref(),
            manifest.sponsor().clone(),
            manifest.public_fee_intent.clone(),
        )
        .with_instructions([AbortAtomicPrivateSettlementV1::new(
            manifest,
            PrivateSettlementAbortReasonV1::ParticipantRejected,
        )])
        .sign(sponsor.private_key());
        let attacker = KeyPair::from_seed(vec![0xD5; 32], Algorithm::Ed25519);
        let forged = crate::forged_witness_transaction_for_test(&carrier, &attacker);
        let submit = |transaction: SignedTransaction| {
            handler_bundle_submit(
                State(app.clone()),
                Extension(VerifiedCanonicalRequest {
                    account: AccountId::new(attacker.public_key().clone()),
                    signer: attacker.public_key().clone(),
                    verified_signers: vec![attacker.public_key().clone()],
                    offchain_signing_key: false,
                }),
                HeaderMap::new(),
                None,
                NoritoJson(PrivateSettlementBundleSubmitRequestV1 { transaction }),
            )
        };
        let reject_code = |response: &Response| {
            response
                .headers()
                .get("x-iroha-reject-code")
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
        };
        let refusal = submit(forged)
            .await
            .expect_err("the carried witness does not bind the sponsor")
            .into_response();
        assert_eq!(refusal.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            reject_code(&refusal).as_deref(),
            Some(iroha_core::tx::SignatureRejectionCode::AuthorityWitnessMismatch.as_str())
        );
        assert_eq!(app.queue.active_len(), 0);
        let refusal = submit(carrier)
            .await
            .expect_err("the honest carrier is still route-invalid")
            .into_response();
        assert_eq!(refusal.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            reject_code(&refusal).as_deref(),
            Some("private_settlement_invalid_carrier")
        );
        assert_eq!(app.queue.active_len(), 0);
    }

    #[cfg(feature = "app_api")]
    #[tokio::test]
    async fn bundle_submit_enforces_the_register_continuation_reservation() {
        use std::num::NonZeroU64;

        use crate::tests_runtime_handlers::{
            mk_native_app_state_for_tests_with_world, world_with_account,
        };
        use iroha_core::state::{parameter_cell_block_for_testing, set_parameter_cell_for_testing};
        use iroha_data_model::{
            crypto_admission_policy::CryptoAdmissionPolicyV1,
            nexus::{
                PrivateSettlementPhaseBodyV1, PrivateSettlementPhaseCertificateV1,
                PrivateSettlementQuorumSignatureV1,
                private_settlement_required_continuation_bytes_v1,
            },
            parameter::{Parameter, system::TransactionParameter},
            privacy::{
                PRIVATE_SETTLEMENT_MAX_CARRIER_SIGNERS_V1,
                PRIVATE_SETTLEMENT_MAX_CLEANUP_TRANSACTION_BYTES_V1, PrivateSettlementPolicyV1,
            },
            transaction::TransactionBuilder,
        };
        use iroha_test_samples::private_settlement::{
            finalization_authority_v1, finalization_delta_v1,
        };

        let key = KeyPair::from_seed(vec![0xD6; 32], Algorithm::MlDsa87);
        let sponsor = AccountId::new(key.public_key().clone());
        let app = mk_native_app_state_for_tests_with_world(world_with_account(&sponsor));
        // Bind the two structural deltas and their signed Prepare certificates to this
        // network. Only carrier admission runs here, before execution of the private proofs.
        let mut manifest = carrier_manifest_for_sponsor(sponsor.clone());
        assert_eq!(manifest.sponsor(), &sponsor);
        assert!(manifest.sponsor_policy().unwrap().is_none());
        manifest.network_id = *app.state.network_id_ref();
        manifest.authority_context_height = view_height_v1(&app.state.view()).unwrap();
        manifest.bundle_id = manifest.computed_bundle_id().unwrap();
        let deltas = (0..manifest.legs.len())
            .map(|index| finalization_delta_v1(&manifest, index))
            .collect::<Vec<_>>();
        for (leg, delta) in manifest.legs.iter_mut().zip(&deltas) {
            leg.delta_digest = delta.digest().unwrap();
        }
        let mut authorities = Vec::new();
        let mut certificates = Vec::new();
        for leg in &manifest.legs {
            let (authority, keys) = finalization_authority_v1(leg.route, leg.ordinal);
            let body = PrivateSettlementPhaseBodyV1 {
                network_id: manifest.network_id,
                bundle_id: manifest.bundle_id,
                manifest_digest: manifest.manifest_digest().unwrap(),
                leg_ordinal: leg.ordinal,
                route: leg.route,
                delta_digest: leg.delta_digest,
                authority_digest: authority.digest().unwrap(),
                prepared_bundle_digest: Hash::prehashed([0; Hash::LENGTH]),
                phase: PrivateSettlementPhaseV1::Prepare,
                authority_context_height: manifest.authority_context_height,
                expiry_height: manifest.expiry_height,
            };
            let preimage = body.signature_preimage().unwrap();
            certificates.push(PrivateSettlementPhaseCertificateV1 {
                body,
                authority_catalog_index: leg.ordinal,
                signers_bitmap: 0b0111,
                quorum_signature: PrivateSettlementQuorumSignatureV1::sign_by_members(
                    [&keys[0], &keys[1], &keys[2]],
                    &preimage,
                )
                .unwrap(),
            });
            authorities.push(authority);
        }
        let barrier = iroha::client::Client::build_private_settlement_prepare_barrier_v1(
            manifest,
            &authorities,
            deltas,
            certificates,
        )
        .unwrap();
        let register = RegisterAtomicPrivateSettlementPrepareV1::new(barrier);
        let transaction = TransactionBuilder::new(
            register.barrier.manifest.network_id,
            sponsor.clone(),
            register.barrier.manifest.public_fee_intent.clone(),
        )
        .with_instructions([register.clone()])
        .sign(key.private_key());
        let reserved =
            private_settlement_required_continuation_bytes_v1(&transaction, &register).unwrap();
        assert!(u64::try_from(transaction.canonical_frame_len().unwrap()).unwrap() < reserved);

        let pool = app.state.view().execution_budget();
        let install = |parameter| {
            let mut parameters = parameter_cell_block_for_testing(&app.state.world).unwrap();
            set_parameter_cell_for_testing(&mut parameters, parameter, &pool).unwrap();
            parameters.commit();
        };
        install(
            CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519, Algorithm::MlDsa87])
                .unwrap()
                .into_parameter()
                .unwrap(),
        );
        let set_carrier_limit = |max_carrier_bytes| {
            let mut policy = PrivateSettlementPolicyV1::protocol_default();
            policy.current_limits.max_carrier_bytes = max_carrier_bytes;
            install(Parameter::Custom(policy.to_custom_parameter().unwrap()));
        };
        let submit = || {
            handler_bundle_submit(
                State(app.clone()),
                Extension(VerifiedCanonicalRequest {
                    account: sponsor.clone(),
                    signer: key.public_key().clone(),
                    verified_signers: vec![key.public_key().clone()],
                    offchain_signing_key: false,
                }),
                HeaderMap::new(),
                None,
                NoritoJson(PrivateSettlementBundleSubmitRequestV1 {
                    transaction: transaction.clone(),
                }),
            )
        };
        // The single-key Register itself fits every case. Vary just one
        // continuation constraint at a time and keep the queue empty on refusal.
        let cleanup = PRIVATE_SETTLEMENT_MAX_CLEANUP_TRANSACTION_BYTES_V1;
        let slots = PRIVATE_SETTLEMENT_MAX_CARRIER_SIGNERS_V1 as u64;
        assert!(reserved < cleanup);
        let set_limits = |bytes, signatures| {
            install(Parameter::Transaction(TransactionParameter::MaxTxBytes(
                NonZeroU64::new(bytes).unwrap(),
            )));
            install(Parameter::Transaction(TransactionParameter::MaxSignatures(
                NonZeroU64::new(signatures).unwrap(),
            )));
        };
        for (bytes, signatures, carrier) in [
            (cleanup, slots - 1, reserved),
            (cleanup - 1, slots, reserved),
            (cleanup, slots, reserved - 1),
        ] {
            set_limits(bytes, signatures);
            set_carrier_limit(carrier);
            assert!(matches!(
                submit().await,
                Err(crate::Error::AppQueryValidation {
                    code: "private_settlement_invalid_carrier",
                    ..
                })
            ));
            assert_eq!(app.queue.active_len(), 0);
            // Ordinary signed ingress does not run the dedicated route's checks.
            // It must refuse the same bytes before taking queue custody.
            let refused = crate::submit_signed_transaction_for_ingress(
                app.clone(),
                HeaderMap::new(),
                None,
                transaction.clone(),
            )
            .await
            .expect("ordinary queue response");
            assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
            assert_eq!(
                refused.headers().get("x-iroha-reject-code").unwrap(),
                "PRTRY:UNSUPPORTED_TRANSACTION_ADMISSION"
            );
            assert_eq!(app.queue.active_len(), 0);
        }
        set_limits(cleanup, slots);
        // A malformed committed extension remains a completed failure. Never
        // substitute native defaults or expose the extension on this route.
        install(Parameter::Custom(
            iroha_data_model::parameter::CustomParameter::new(
                PrivateSettlementPolicyV1::parameter_id().clone(),
                iroha_primitives::json::Json::from_str_norito("{}").unwrap(),
            ),
        ));
        assert!(matches!(
            submit().await,
            Err(crate::Error::AppQueryValidation {
                code: "private_settlement_invalid_carrier",
                ..
            })
        ));
        assert_eq!(app.queue.active_len(), 0);
        set_carrier_limit(reserved);

        // Fund the pre-signature checks, then the committed policy too. The
        // first attempt must defer on the policy read, the second on sizing
        // the continuation. Neither can take custody or reject the carrier.
        let budget = |bytes| {
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, bytes, usize::MAX)
        };
        let (_, precheck) = norito::core::with_decode_limits_measured(budget(usize::MAX), || {
            crate::routing::submission_pre_signature_checks(&app.state, &transaction).unwrap();
        });
        let (_, policy) = norito::core::with_decode_limits_measured(budget(usize::MAX), || {
            let view = app.state.view();
            validate_phase_manifest_policy_at_view(
                &app,
                &view,
                &register.barrier.manifest,
                view_height_v1(&view).unwrap(),
                PrivateSettlementManifestStageV1::Certified,
            )
            .unwrap();
        });
        assert!(policy.total_allocated_bytes() > 0);
        let before_policy = precheck.total_allocated_bytes();
        for bytes in [
            before_policy,
            before_policy + policy.total_allocated_bytes(),
        ] {
            let request = submit();
            let error = norito::with_decode_limits_scope(budget(bytes), || {
                futures::FutureExt::now_or_never(request)
                    .expect("defer before asynchronous submission")
            })
            .unwrap_err();
            let crate::Error::TransactionAdmissionDeferred(original) = &error else {
                panic!("expected a retryable admission error, got {error:?}");
            };
            assert!(matches!(
                original.decode_refusal().unwrap().resource_error(),
                norito::core::DecodeResourceError::TotalAllocationExceeded { limit, .. } if limit == bytes as u64
            ));
            let response = error.into_response();
            assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
            assert_eq!(response.headers()[axum::http::header::RETRY_AFTER], "1");
            assert!(response.headers().get("x-iroha-reject-code").is_none());
            assert_eq!(app.queue.active_len(), 0);
        }
        let accepted = submit()
            .await
            .expect("identical retry at the exact reservation");
        assert_eq!(accepted.status(), StatusCode::ACCEPTED);
        assert_eq!(app.queue.active_len(), 1);

        // A tighter new-carrier limit must not displace the fixed cleanup frame.
        let manifest = register.barrier.manifest;
        let abort = TransactionBuilder::new(
            manifest.network_id,
            sponsor,
            manifest.public_fee_intent.clone(),
        )
        .with_instructions([AbortAtomicPrivateSettlementV1::new(
            manifest,
            PrivateSettlementAbortReasonV1::ParticipantRejected,
        )])
        .sign(key.private_key());
        set_carrier_limit(u64::try_from(abort.canonical_frame_len().unwrap()).unwrap() - 1);
        let cleanup = crate::submit_signed_transaction_for_ingress(
            app.clone(),
            HeaderMap::new(),
            None,
            abort,
        )
        .await
        .expect("ordinary cleanup response");
        assert_eq!(cleanup.status(), StatusCode::ACCEPTED);
        assert_eq!(app.queue.active_len(), 2);
    }

    #[test]
    fn availability_shares_require_provisional_digests_and_later_phases_require_certificates() {
        use PrivateSettlementManifestStageV1::{Certified, Provisional};

        let mut manifest = abort_carrier_manifest_fixture();
        assert!(
            manifest_shape_admissible_v1(&manifest, Certified),
            "certified manifest"
        );
        assert!(!manifest_shape_admissible_v1(&manifest, Provisional));

        let reserved = Hash::prehashed([0; Hash::LENGTH]);
        manifest.legs[0].availability_certificate_digest = reserved;
        assert!(!manifest_shape_admissible_v1(&manifest, Provisional));
        assert!(!manifest_shape_admissible_v1(&manifest, Certified));

        manifest.legs[1].availability_certificate_digest = reserved;
        assert!(
            manifest_shape_admissible_v1(&manifest, Provisional),
            "provisional manifest"
        );
        assert!(!manifest_shape_admissible_v1(&manifest, Certified));

        manifest.legs[0].payload_digest = reserved;
        assert!(!manifest_shape_admissible_v1(&manifest, Provisional));
    }

    #[test]
    fn public_receipt_absence_is_pending_and_terminal_state_takes_precedence() {
        let manifest = abort_carrier_manifest_fixture();
        let bundle_id = manifest.bundle_id;
        assert_eq!(
            public_bundle_receipt(bundle_id, None, None),
            PrivateSettlementBundleReceiptResponseV1::Pending { bundle_id }
        );
        let abort = iroha_data_model::nexus::PrivateSettlementAbortReceiptV1 {
            version: AtomicPrivateSettlementV1::VERSION,
            network_id: manifest.network_id,
            bundle_id,
            manifest_digest: manifest.manifest_digest().expect("manifest digest"),
            finalized_height: 12,
            reason: PrivateSettlementAbortReasonV1::ParticipantRejected,
        };
        assert_eq!(
            public_bundle_receipt(bundle_id, None, Some(abort)),
            PrivateSettlementBundleReceiptResponseV1::Aborted(abort)
        );
        // Classification trusts authenticated WSV terminal records, without consulting a sidecar store.
        let receipt = iroha_data_model::nexus::PrivateSettlementReceiptV1 {
            version: AtomicPrivateSettlementV1::VERSION,
            manifest,
            authority_catalog:
                iroha_data_model::nexus::PrivateSettlementAuthorityCatalogV1::default(),
            legs: Vec::new(),
            finalized_height: 12,
        };
        for competing_abort in [None, Some(abort)] {
            assert_eq!(
                public_bundle_receipt(bundle_id, Some(receipt.clone()), competing_abort),
                PrivateSettlementBundleReceiptResponseV1::Finalized(receipt.clone())
            );
        }
    }

    #[cfg(feature = "app_api")]
    fn configured_private_settlement_chain_for_test(
        next_limits: Option<iroha_data_model::privacy::PrivacyRuntimeProtocolLimitsV1>,
    ) -> iroha_core::sumeragi::test_chain::CertifiedTestChain {
        use iroha_core::state::World;
        use iroha_data_model::{
            isi::privacy::SchedulePrivacyProtocolLimitsUpdateV1,
            privacy::PrivacyRuntimeProtocolIdV1,
        };
        let config = iroha_config::parameters::actual::Nexus::default();
        let mut chain_config =
            iroha_core::sumeragi::test_chain::TestChainConfig::new(World::default(), 1);
        chain_config.nexus = Some(config);
        if let Some(next_limits) = next_limits {
            chain_config.genesis_instructions = vec![
                SchedulePrivacyProtocolLimitsUpdateV1::new(
                    (PrivacyRuntimeProtocolIdV1::IrohaIvmPrivateNoteStarkV1)
                        .try_into()
                        .expect("frozen Exact12 test input"),
                    2,
                    (next_limits).try_into().expect("frozen Exact12 test input"),
                )
                .into(),
            ];
        }
        let mut chain = iroha_core::sumeragi::test_chain::CertifiedTestChain::start(chain_config)
            .expect("execute original signed genesis with optional future resource update");
        chain.commit_at(2, Vec::new());
        chain
    }

    #[cfg(feature = "app_api")]
    #[test]
    fn admission_open_reads_committed_private_extension_at_its_effective_height() {
        use iroha_core::{
            state::World,
            sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
        };
        use iroha_data_model::{
            parameter::Parameter,
            privacy::{PrivateSettlementPolicyUpdateV1, PrivateSettlementPolicyV1},
        };

        let mut policy = PrivateSettlementPolicyV1::protocol_default();
        let mut successor = policy.current_limits;
        successor.max_carrier_bytes = 2 * 1024 * 1024;
        policy.pending_update = Some(PrivateSettlementPolicyUpdateV1 {
            scheduled_at_height: 1,
            effective_at_height: 2,
            next_limits: successor,
        });
        let mut config = TestChainConfig::new(World::default(), 1);
        config
            .genesis_parameters
            .push(Parameter::Custom(policy.to_custom_parameter().unwrap()));
        let mut chain = CertifiedTestChain::start(config).expect("signed private policy schedule");
        assert_eq!(view_height_v1(&chain.state().view()).unwrap(), 1);
        assert_eq!(
            private_settlement_admission_open_at_view_v1(1, &chain.state().view()).unwrap(),
            policy.current_limits,
        );
        chain.commit_at(2, Vec::new());
        assert_eq!(
            private_settlement_admission_open_at_view_v1(2, &chain.state().view()).unwrap(),
            successor
        );
        assert_eq!(view_height_v1(&chain.state().view()).unwrap(), 2);
    }

    #[cfg(feature = "app_api")]
    fn terminal_read_fixture_after_admission_closure() -> (
        SharedAppState,
        iroha_data_model::nexus::PrivateSettlementReceiptV1,
        iroha_data_model::nexus::PrivateSettlementAbortReceiptV1,
    ) {
        use iroha_data_model::privacy::{IvmPrivateNoteLimitsV1, PrivacyRuntimeProtocolLimitsV1};

        let chain = configured_private_settlement_chain_for_test(Some(
            PrivacyRuntimeProtocolLimitsV1::IrohaIvmPrivateNoteStarkV1(IvmPrivateNoteLimitsV1 {
                max_input_count: 1,
                max_output_count: 2,
            }),
        ));
        let mut manifest = abort_carrier_manifest_fixture();
        manifest.network_id = *chain.state().network_id_ref();
        manifest.authority_context_height = 1;
        manifest.expiry_height = 20;
        // These are deliberately trusted World-to-HTTP fixture rows. Their
        // empty certificate material does not establish private execution or
        // STARK validity; Core's native carrier tests own those boundaries.
        let receipt = iroha_data_model::nexus::PrivateSettlementReceiptV1 {
            version: AtomicPrivateSettlementV1::VERSION,
            manifest: manifest.clone(),
            authority_catalog:
                iroha_data_model::nexus::PrivateSettlementAuthorityCatalogV1::default(),
            legs: Vec::new(),
            finalized_height: 1,
        };
        let abort = iroha_data_model::nexus::PrivateSettlementAbortReceiptV1 {
            version: AtomicPrivateSettlementV1::VERSION,
            network_id: manifest.network_id,
            bundle_id: Hash::new(b"separate original aborted payment"),
            manifest_digest: manifest
                .manifest_digest()
                .expect("original manifest digest"),
            finalized_height: 1,
            reason: PrivateSettlementAbortReasonV1::ParticipantRejected,
        };
        let mut world = chain.state().world.block();
        world.seed_private_settlement_terminal_read_fixture(receipt.clone(), abort);
        world.commit();
        let mut app = crate::tests_runtime_handlers::mk_app_state_for_tests();
        let inner = Arc::get_mut(&mut app).expect("unique fixture app");
        inner.state = chain.state().clone();
        inner.kura = chain.kura().clone();
        assert!(
            private_settlement_admission_open_at_view_v1(2, &app.state.view()).is_err(),
            "actual new-admission policy is closed after the committed update"
        );
        (app, receipt, abort)
    }

    /// A runtime as Emergency Fast leaves it: request pools but no sidecar store.
    #[cfg(feature = "app_api")]
    fn storeless_runtime_v1() -> PrivateSettlementToriiRuntimeV1 {
        PrivateSettlementToriiRuntimeV1 {
            store: None,
            availability_signer: None,
            phase_signer: None,
            admission: PrivateSettlementRequestAdmissionV1::new(
                &iroha_config::parameters::actual::NexusAtomicPrivateSettlement::default(),
            ),
        }
    }

    #[cfg(feature = "app_api")]
    #[tokio::test]
    async fn terminal_receipt_reads_survive_current_admission_tightening() {
        use tower::ServiceExt as _;

        let (app, receipt, abort) = terminal_read_fixture_after_admission_closure();
        let pending = Hash::new(b"unknown original remains pending");
        // The runtime carries no sidecar store: public terminal custody is World.
        let router = axum::Router::new()
            .route(
                "/receipt/{bundle_id}",
                axum::routing::get(handler_bundle_receipt),
            )
            .layer(Extension(storeless_runtime_v1()))
            .with_state(app);
        let expected = [
            (
                receipt.manifest.bundle_id,
                PrivateSettlementBundleReceiptResponseV1::Finalized(receipt),
            ),
            (
                abort.bundle_id,
                PrivateSettlementBundleReceiptResponseV1::Aborted(abort),
            ),
            (
                pending,
                PrivateSettlementBundleReceiptResponseV1::Pending { bundle_id: pending },
            ),
        ];
        let mut statuses = Vec::new();
        for (bundle, expected) in expected {
            let response = router
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .uri(format!("/receipt/{bundle}"))
                        .body(axum::body::Body::empty())
                        .expect("request"),
                )
                .await
                .expect("actual handler");
            statuses.push(response.status());
            if response.status() == StatusCode::OK {
                let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
                    .await
                    .expect("bounded public receipt");
                let actual: PrivateSettlementBundleReceiptResponseV1 =
                    norito::json::from_slice(&bytes).expect("exact receipt DTO");
                assert_eq!(
                    actual, expected,
                    "original terminal record must not be rewritten"
                );
            }
        }
        assert_eq!(
            statuses,
            [StatusCode::OK; 3],
            "new-admission closure must not hide successful, aborted or unresolved originals"
        );
    }

    /// A chain whose committed IPS1 limits close new private-settlement
    /// admissions at height 2, advanced to `height`, served by a fresh app.
    #[cfg(feature = "app_api")]
    fn admission_closed_app_v1(
        height: u64,
    ) -> (
        iroha_core::sumeragi::test_chain::CertifiedTestChain,
        SharedAppState,
    ) {
        use iroha_data_model::privacy::{IvmPrivateNoteLimitsV1, PrivacyRuntimeProtocolLimitsV1};

        let mut chain = configured_private_settlement_chain_for_test(Some(
            PrivacyRuntimeProtocolLimitsV1::IrohaIvmPrivateNoteStarkV1(IvmPrivateNoteLimitsV1 {
                max_input_count: 1,
                max_output_count: 2,
            }),
        ));
        // `commit_at` takes a block time; each call commits one block.
        for time_ms in 3..=height {
            chain.commit_at(time_ms, Vec::new());
        }
        let mut app = crate::tests_runtime_handlers::mk_app_state_for_tests();
        let inner = Arc::get_mut(&mut app).expect("unique fixture app");
        inner.state = chain.state().clone();
        inner.kura = chain.kura().clone();
        assert_eq!(view_height_v1(&app.state.view()).ok(), Some(height));
        assert!(
            private_settlement_admission_open_at_view_v1(height, &app.state.view()).is_err(),
            "committed IPS1 limits close new admissions"
        );
        (chain, app)
    }

    /// A runtime over `store`, without signers: reads need none.
    #[cfg(feature = "app_api")]
    fn store_runtime_v1(
        store: PrivateSettlementFileSidecarStoreV1,
        availability_signer: Option<Arc<PrivateSettlementAvailabilitySignerV1>>,
    ) -> PrivateSettlementToriiRuntimeV1 {
        PrivateSettlementToriiRuntimeV1 {
            store: Some(Arc::new(store)),
            availability_signer,
            phase_signer: None,
            admission: PrivateSettlementRequestAdmissionV1::new(
                &iroha_config::parameters::actual::NexusAtomicPrivateSettlement::default(),
            ),
        }
    }

    /// The statuses of the four custody reads: committee proof for a member
    /// and for an outside key, leg status, and sponsor certificate recovery.
    #[cfg(feature = "app_api")]
    async fn custody_read_statuses_v1(
        app: &SharedAppState,
        runtime: &PrivateSettlementToriiRuntimeV1,
        payload_digest: Hash,
        member: &PublicKey,
        sponsor: &AccountId,
    ) -> [StatusCode; 4] {
        let outsider = KeyPair::from_seed(vec![0xE7; 32], Algorithm::BlsNormal);
        let client = KeyPair::from_seed(vec![0xE8; 32], Algorithm::Ed25519);
        let account = |account: AccountId| VerifiedCanonicalRequest {
            signer: client.public_key().clone(),
            verified_signers: vec![client.public_key().clone()],
            account,
            offchain_signing_key: false,
        };
        let committee = |key: PublicKey| {
            handler_committee_proof(
                State(app.clone()),
                Extension(runtime.clone()),
                Extension(crate::operator_signatures::AuthenticatedOperatorPublicKey(
                    key,
                )),
                Path(payload_digest.to_string()),
            )
        };
        let member_proof = committee(member.clone()).await;
        let member_status = member_proof.status();
        if member_status == StatusCode::OK {
            let bytes = axum::body::to_bytes(member_proof.into_body(), 16 * 1024 * 1024)
                .await
                .expect("bounded committee view");
            let view: PrivateSettlementCommitteeProofResponseV1 =
                norito::json::from_slice(&bytes).expect("committee view DTO");
            assert_eq!(view.availability.body.payload_digest, payload_digest);
        }
        [
            member_status,
            committee(outsider.public_key().clone()).await.status(),
            handler_leg_status(
                State(app.clone()),
                Extension(runtime.clone()),
                Extension(account(AccountId::new(client.public_key().clone()))),
                Path(payload_digest.to_string()),
            )
            .await
            .status(),
            handler_phase_certificates_get(
                State(app.clone()),
                Extension(runtime.clone()),
                Extension(account(sponsor.clone())),
                Path(payload_digest.to_string()),
            )
            .await
            .status(),
        ]
    }

    /// Reads of existing custody keep serving after committed policy closes
    /// new admissions: before and after a store reopen, after the bundle's
    /// committed abort is reconciled, and until the signed retention, after
    /// which the store owes nothing.
    #[cfg(feature = "app_api")]
    #[tokio::test]
    async fn custody_reads_survive_admission_closure_across_restart_until_retention() {
        use iroha_core_privacy::privacy_engines::atomic_private_settlement::test_fixtures::{
            aps_provisional_material_fixture_v1, aps_sidecar_material_fixture_v1,
        };

        let fixture = aps_sidecar_material_fixture_v1();
        let parts = &fixture.sidecar;
        let body = &parts.payload.availability.body;
        let digest = body.payload_digest;
        let member = fixture.validator.public_key().clone();
        let sponsor = parts.manifest.sponsor().clone();
        let stored_at = parts.manifest.authority_context_height + 1;
        let (chain, app) = admission_closed_app_v1(stored_at + 1);
        let height = stored_at + 1;

        let directory = tempfile::tempdir().expect("temporary sidecar parent");
        let root = directory.path().join("restricted-sidecars");
        let config = PrivateSettlementSidecarStoreConfigV1::default();
        let store = PrivateSettlementFileSidecarStoreV1::open(&root, config).expect("open store");
        store
            .store_provisional_unverified_for_tests(
                aps_provisional_material_fixture_v1(
                    &parts.manifest,
                    &parts.policy,
                    &parts.authority,
                    &parts.payload,
                ),
                stored_at,
            )
            .expect("signed provisional custody");
        store
            .promote(PrivateSettlementRestrictedSidecarV1 {
                manifest: parts.manifest.clone(),
                policy: parts.policy.clone(),
                authority: parts.authority.clone(),
                payload: parts.payload.clone(),
                stored_at_height: stored_at,
            })
            .expect("promotion");
        let served = [
            StatusCode::OK,
            StatusCode::NOT_FOUND,
            StatusCode::OK,
            StatusCode::OK,
        ];
        let runtime = store_runtime_v1(store, None);
        assert_eq!(
            custody_read_statuses_v1(&app, &runtime, digest, &member, &sponsor).await,
            served,
            "closing new admissions must not end custody this validator signed for"
        );
        drop(runtime);

        // Restart: the reopened store serves the same custody.
        let reopened =
            PrivateSettlementFileSidecarStoreV1::open(&root, config).expect("reopen store");
        let abort = iroha_data_model::nexus::PrivateSettlementAbortReceiptV1 {
            version: AtomicPrivateSettlementV1::VERSION,
            network_id: parts.manifest.network_id,
            bundle_id: parts.manifest.bundle_id,
            manifest_digest: parts.manifest.manifest_digest().expect("manifest digest"),
            finalized_height: height,
            reason: PrivateSettlementAbortReasonV1::ParticipantRejected,
        };
        let mut unrelated = abort_carrier_manifest_fixture();
        unrelated.network_id = *chain.state().network_id_ref();
        let unrelated_receipt = iroha_data_model::nexus::PrivateSettlementReceiptV1 {
            version: AtomicPrivateSettlementV1::VERSION,
            manifest: unrelated,
            authority_catalog:
                iroha_data_model::nexus::PrivateSettlementAuthorityCatalogV1::default(),
            legs: Vec::new(),
            finalized_height: height,
        };
        assert_ne!(
            unrelated_receipt.manifest.bundle_id,
            parts.manifest.bundle_id
        );
        let mut world = chain.state().world.block();
        world.seed_private_settlement_terminal_read_fixture(unrelated_receipt, abort);
        world.commit();
        // The supervised worker's page job reconciles under closed admission.
        assert_eq!(
            reconcile_private_settlement_page_v1(&reopened, &app.state, None),
            Ok(None)
        );
        assert_eq!(
            reopened
                .public_status(digest, height)
                .expect("reconciled status")
                .lifecycle,
            PrivateSettlementSidecarLifecycleV1::Aborted
        );
        assert_eq!(
            reopened.obligations_v1(height).expect("obligations"),
            iroha_core::private_settlement::PrivateSettlementSidecarObligationsV1 {
                unresolved: 0,
                retained: 1,
                retained_until: Some(body.retention_until_height),
            }
        );
        let runtime = store_runtime_v1(reopened, None);
        assert_eq!(
            custody_read_statuses_v1(&app, &runtime, digest, &member, &sponsor).await,
            served,
            "a reconciled terminal record is served through its signed retention"
        );
        // Past the signed retention nothing is owed and pruning reclaims it.
        let store = runtime.store.clone().expect("store");
        let past = body.retention_until_height + 1;
        assert!(store.obligations_v1(past).expect("drained").is_drained());
        assert_eq!(store.prune(past).expect("retention prune"), 1);
        assert_eq!(
            store
                .fetch_for_committee(digest, &fixture.validator, past)
                .err(),
            Some(PrivateSettlementSidecarStoreErrorV1::Unavailable)
        );
    }

    /// Under closed admission the auditor capsule read still reaches request
    /// parsing and core authorization: a malformed digest is a 400, not the
    /// admission refusal it used to receive first.
    #[cfg(feature = "app_api")]
    #[test]
    fn auditor_capsule_reads_reach_authorization_after_admission_closure() {
        use iroha_core_privacy::privacy_engines::atomic_private_settlement::test_fixtures::aps_sidecar_material_fixture_v1;

        let fixture = aps_sidecar_material_fixture_v1();
        let (_chain, app) = admission_closed_app_v1(2);
        let directory = tempfile::tempdir().expect("temporary sidecar parent");
        let store = PrivateSettlementFileSidecarStoreV1::open(
            directory.path().join("restricted-sidecars"),
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("open store");
        let availability = Arc::new(
            PrivateSettlementAvailabilitySignerV1::new(KeyPair::from_seed(
                vec![0x76; 32],
                Algorithm::BlsNormal,
            ))
            .expect("native availability signer"),
        );
        let runtime = store_runtime_v1(store, Some(availability));
        let request = PrivateSettlementAuditorCapsuleRequestV1 {
            audit_policy: fixture.sidecar.policy.clone(),
        };
        let signing = fixture.signing.public_key().clone();
        let malformed = auditor_capsule_v1(&app, &runtime, "not-a-digest", &request, &signing);
        assert_eq!(malformed.status(), StatusCode::BAD_REQUEST);
        let unknown = auditor_capsule_v1(
            &app,
            &runtime,
            &Hash::new(b"unknown retained leg").to_string(),
            &request,
            &signing,
        );
        assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    }

    /// The retained-leg reads serve a signed but unpromoted leg, under closed
    /// admission, to an entitled committee validator naming the exact final
    /// manifest and certificate, and refuse every other reader, certificate
    /// and responder with the uniform 404.
    #[cfg(feature = "app_api")]
    #[tokio::test]
    async fn retained_leg_reads_serve_unpromoted_custody_only_to_entitled_readers() {
        use iroha_core_privacy::privacy_engines::atomic_private_settlement::test_fixtures::{
            aps_provisional_material_fixture_v1, aps_sidecar_material_fixture_v1,
        };
        use iroha_torii_shared::private_settlement_api::validate_private_settlement_retained_proof_response_v1;

        let fixture = aps_sidecar_material_fixture_v1();
        let parts = &fixture.sidecar;
        let digest = parts.payload.availability.body.payload_digest;
        let stored_at = parts.manifest.authority_context_height + 1;
        let (_chain, app) = admission_closed_app_v1(stored_at + 1);
        let directory = tempfile::tempdir().expect("temporary sidecar parent");
        let root = directory.path().join("restricted-sidecars");
        let config = PrivateSettlementSidecarStoreConfigV1::default();
        {
            let store =
                PrivateSettlementFileSidecarStoreV1::open(&root, config).expect("open store");
            store
                .store_provisional_unverified_for_tests(
                    aps_provisional_material_fixture_v1(
                        &parts.manifest,
                        &parts.policy,
                        &parts.authority,
                        &parts.payload,
                    ),
                    stored_at,
                )
                .expect("signed provisional custody");
        }
        assert_eq!(parts.payload.availability.signers_bitmap, 0b0111);
        let runtime_signed_by = |index: usize| {
            let store =
                PrivateSettlementFileSidecarStoreV1::open(&root, config).expect("reopen store");
            store_runtime_v1(
                store,
                Some(Arc::new(
                    PrivateSettlementAvailabilitySignerV1::new(
                        fixture.validator_keys[index].clone(),
                    )
                    .expect("committee availability signer"),
                )),
            )
        };
        let request = PrivateSettlementRetainedProofRequestV1 {
            manifest: parts.manifest.clone(),
            availability: parts.payload.availability.clone(),
        };
        let read = |runtime: &PrivateSettlementToriiRuntimeV1,
                    key: &PublicKey,
                    request: &PrivateSettlementRetainedProofRequestV1| {
            handler_retained_proof(
                State(app.clone()),
                Extension(runtime.clone()),
                Extension(crate::operator_signatures::AuthenticatedOperatorPublicKey(
                    key.clone(),
                )),
                Path(digest.to_string()),
                NoritoJson(request.clone()),
            )
        };
        let member = fixture.validator_keys[1].public_key().clone();
        let outsider = KeyPair::from_seed(vec![0xE7; 32], Algorithm::BlsNormal);

        let runtime = runtime_signed_by(0);
        let served = read(&runtime, &member, &request).await;
        assert_eq!(served.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(served.into_body(), 16 * 1024 * 1024)
            .await
            .expect("bounded retained view");
        let view: PrivateSettlementRetainedProofResponseV1 =
            norito::json::from_slice(&bytes).expect("retained view DTO");
        assert_eq!(view.authoritative_height, stored_at + 1);
        assert_eq!(view.proof, parts.payload.proof);
        validate_private_settlement_retained_proof_response_v1(
            &parts.manifest.network_id,
            digest,
            &request,
            &view,
        )
        .expect("the retained view authenticates against its request");

        let mut unnamed = request.clone();
        unnamed.availability.signers_bitmap = 0b1011;
        for (key, request) in [(outsider.public_key(), &request), (&member, &unnamed)] {
            let refused = read(&runtime, key, request).await;
            assert_eq!(refused.status(), StatusCode::NOT_FOUND);
            let bytes = axum::body::to_bytes(refused.into_body(), 4096)
                .await
                .expect("bounded error body");
            let error: norito::json::Value =
                norito::json::from_slice(&bytes).expect("typed JSON error body");
            assert_eq!(
                error["code"].as_str(),
                Some("private_settlement_unavailable")
            );
        }
        drop(runtime);
        // Validator 3's share is not in the certificate: it serves nothing.
        let unsigned = runtime_signed_by(3);
        assert_eq!(
            read(&unsigned, &member, &request).await.status(),
            StatusCode::NOT_FOUND
        );
        drop(unsigned);

        // The auditor read is refused by committed governance this chain lacks,
        // and a malformed digest is still a 400.
        let runtime = runtime_signed_by(0);
        let capsule_request = PrivateSettlementRetainedCapsuleRequestV1 {
            manifest: parts.manifest.clone(),
            availability: parts.payload.availability.clone(),
            audit_policy: parts.policy.clone(),
        };
        let capsule = |payload_digest: String| {
            handler_retained_capsule(
                State(app.clone()),
                Extension(runtime.clone()),
                Extension(crate::operator_signatures::AuthenticatedOperatorPublicKey(
                    fixture.signing.public_key().clone(),
                )),
                Path(payload_digest),
                NoritoJson(capsule_request.clone()),
            )
        };
        assert_eq!(
            capsule(digest.to_string()).await.status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            capsule("not-a-digest".to_owned()).await.status(),
            StatusCode::BAD_REQUEST
        );
    }

    #[cfg(feature = "app_api")]
    #[tokio::test]
    async fn terminal_status_reads_survive_current_admission_tightening() {
        use tower::ServiceExt as _;

        let (app, receipt, abort) = terminal_read_fixture_after_admission_closure();
        let router = axum::Router::new()
            .route(
                "/status/{bundle_id}",
                axum::routing::get(handler_bundle_status),
            )
            .layer(Extension(PrivateSettlementToriiRuntimeV1 {
                store: None,
                availability_signer: None,
                phase_signer: None,
                admission: PrivateSettlementRequestAdmissionV1::new(
                    &iroha_config::parameters::actual::NexusAtomicPrivateSettlement::default(),
                ),
            }))
            .with_state(app);
        let expected = [
            (
                receipt.manifest.bundle_id,
                PrivateSettlementBundleStatusResponseV1 {
                    manifest: Some(receipt.manifest),
                    lifecycle: PrivateSettlementLifecycleDtoV1::Finalized,
                    finalized_height: Some(receipt.finalized_height),
                },
            ),
            (
                abort.bundle_id,
                PrivateSettlementBundleStatusResponseV1 {
                    manifest: None,
                    lifecycle: PrivateSettlementLifecycleDtoV1::Aborted,
                    finalized_height: Some(abort.finalized_height),
                },
            ),
        ];
        let mut statuses = Vec::new();
        for (bundle, expected) in expected {
            let response = router
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .uri(format!("/status/{bundle}"))
                        .body(axum::body::Body::empty())
                        .expect("request"),
                )
                .await
                .expect("actual handler");
            statuses.push(response.status());
            if response.status() == StatusCode::OK {
                let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
                    .await
                    .expect("bounded public status");
                let actual: PrivateSettlementBundleStatusResponseV1 =
                    norito::json::from_slice(&bytes).expect("exact status DTO");
                assert_eq!(
                    actual, expected,
                    "terminal status must preserve its original height"
                );
            }
        }
        assert_eq!(
            statuses,
            [StatusCode::OK; 2],
            "terminal status does not require current admission or local sidecars"
        );
    }

    #[cfg(feature = "app_api")]
    #[tokio::test]
    async fn unauthenticated_status_polling_is_shed_with_a_typed_retryable_error() {
        use std::num::NonZeroU32;
        use tower::ServiceExt as _;

        let (app, receipt, _) = terminal_read_fixture_after_admission_closure();
        let runtime = PrivateSettlementToriiRuntimeV1 {
            store: None,
            availability_signer: None,
            phase_signer: None,
            admission: PrivateSettlementRequestAdmissionV1::new(
                &iroha_config::parameters::actual::NexusAtomicPrivateSettlement {
                    max_inflight_requests: NonZeroU32::MIN,
                    max_inflight_requests_per_account: NonZeroU32::MIN,
                    ..iroha_config::parameters::actual::NexusAtomicPrivateSettlement::default()
                },
            ),
        };
        let router = axum::Router::new()
            .route(
                "/status/{bundle_id}",
                axum::routing::get(handler_bundle_status),
            )
            .layer(Extension(runtime.clone()))
            .with_state(app);
        let request = || {
            axum::http::Request::builder()
                .uri(format!("/status/{}", receipt.manifest.bundle_id))
                .body(axum::body::Body::empty())
                .expect("request")
        };
        let held = runtime
            .admission
            .admit(PrivateSettlementPrincipalV1::Public)
            .expect("hold the only public permit");
        let shed = router
            .clone()
            .oneshot(request())
            .await
            .expect("actual handler");
        assert_eq!(shed.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            shed.headers().get(axum::http::header::RETRY_AFTER),
            Some(&axum::http::HeaderValue::from_static("1"))
        );
        let body = axum::body::to_bytes(shed.into_body(), 4096)
            .await
            .expect("bounded refusal");
        assert_eq!(
            crate::decode_error_envelope(&body, crate::ResponseFormat::Json)
                .expect("typed refusal")
                .code(),
            "private_settlement_overloaded"
        );
        drop(held);
        let served = router.oneshot(request()).await.expect("actual handler");
        assert_eq!(
            served.status(),
            StatusCode::OK,
            "the same poll succeeds once a permit is free"
        );
    }

    /// SDK transport that hands each request to an in-process Torii router.
    ///
    /// The router sits behind the two response layers of the public stack,
    /// nested as in the router builder (the UTF-8 media-type normalization
    /// wraps the typed error contract), so status, headers and body reach the
    /// SDK as they leave Torii. It logs each response's status and
    /// `Retry-After` header, and the `code` of each JSON error envelope.
    #[cfg(feature = "app_api")]
    #[derive(Debug)]
    struct MountedRouterTransportV1 {
        router: axum::Router,
        runtime: tokio::runtime::Runtime,
        served: std::sync::Mutex<Vec<(StatusCode, Option<String>)>>,
        codes: std::sync::Mutex<Vec<Option<String>>>,
    }

    #[cfg(feature = "app_api")]
    impl MountedRouterTransportV1 {
        fn new(router: axum::Router) -> Arc<Self> {
            Arc::new(Self {
                // `Router::layer` wraps outward, while the builder's
                // `ServiceBuilder` lists the outermost layer first.
                router: router
                    .layer(axum::middleware::from_fn(
                        crate::enforce_typed_error_contract,
                    ))
                    .layer(axum::middleware::from_fn(crate::enforce_json_utf8_charset)),
                runtime: tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .expect("router runtime"),
                served: std::sync::Mutex::new(Vec::new()),
                codes: std::sync::Mutex::new(Vec::new()),
            })
        }

        async fn serve(
            &self,
            request: iroha::http::TransportRequest,
        ) -> eyre::Result<axum::http::Response<Vec<u8>>> {
            use tower::ServiceExt as _;

            let mut builder = axum::http::Request::builder()
                .method(request.method)
                .uri(request.url.as_str());
            for (name, value) in request.headers {
                builder = builder.header(name, value);
            }
            let response = self
                .router
                .clone()
                .oneshot(builder.body(axum::body::Body::from(request.body))?)
                .await?;
            let (parts, body) = response.into_parts();
            let body = axum::body::to_bytes(body, 64 * 1024).await?.to_vec();
            let retry_after = parts
                .headers
                .get(axum::http::header::RETRY_AFTER)
                .map(|value| value.to_str().unwrap_or("non-ASCII").to_owned());
            self.served
                .lock()
                .expect("served log")
                .push((parts.status, retry_after));
            self.codes.lock().expect("code log").push(
                crate::decode_error_envelope(&body, crate::ResponseFormat::Json)
                    .map(|envelope| envelope.code().to_owned()),
            );
            Ok(axum::http::Response::from_parts(parts, body))
        }

        fn served(&self) -> Vec<(StatusCode, Option<String>)> {
            self.served.lock().expect("served log").clone()
        }

        fn codes(&self) -> Vec<Option<String>> {
            self.codes.lock().expect("code log").clone()
        }
    }

    #[cfg(feature = "app_api")]
    impl iroha::http::HttpTransport for MountedRouterTransportV1 {
        fn send_blocking(
            &self,
            request: iroha::http::TransportRequest,
        ) -> eyre::Result<axum::http::Response<Vec<u8>>> {
            self.runtime.block_on(self.serve(request))
        }

        fn send(&self, request: iroha::http::TransportRequest) -> iroha::http::TransportFuture<'_> {
            Box::pin(self.serve(request))
        }
    }

    /// An SDK client whose every request goes to `transport`, and the
    /// network and account it signs for.
    #[cfg(feature = "app_api")]
    fn mounted_sdk_client_v1(
        transport: &Arc<MountedRouterTransportV1>,
    ) -> (iroha::client::Client, NetworkId, AccountId) {
        let key_pair = KeyPair::from_seed(vec![0xD6; 32], Algorithm::Ed25519);
        let account = AccountId::new(key_pair.public_key().clone());
        let network_id = NetworkId::from_genesis_hash(
            HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(b"mounted refusal network")),
        );
        let client = iroha::client::Client::builder(iroha::config::Config {
            chain: iroha_model_base::chain::ChainId::from("mounted-refusals"),
            network_id,
            account: account.clone(),
            account_chain_discriminant: iroha_torii_shared::MINAMOTO_CHAIN_DISCRIMINANT,
            key_pair,
            basic_auth: None,
            api_token: None,
            http_transport_policy: iroha::config::HttpTransportPolicy::Ordinary,
            torii_api_url: "http://m0.test/".parse().expect("base URL"),
            torii_request_timeout: std::time::Duration::from_secs(30),
            transaction_ttl: std::time::Duration::from_secs(30),
            transaction_status_timeout: std::time::Duration::from_secs(30),
            transaction_add_nonce: true,
            sorafs_alias_cache: iroha::config::AliasCache::default().into_policy(),
            sorafs_anonymity_policy: iroha_service_model::soranet::AnonymityPolicy::default(),
            sorafs_rollout_phase: iroha_service_model::soranet::RolloutPhase::default(),
        })
        .http_transport(transport.clone())
        .build()
        .expect("SDK client");
        (client, network_id, account)
    }

    /// Four distinct committee base URLs; the transport ignores the host.
    #[cfg(feature = "app_api")]
    fn mounted_committee_endpoints_v1() -> [url::Url; 4] {
        [
            "http://m0.test/",
            "http://m1.test/",
            "http://m2.test/",
            "http://m3.test/",
        ]
        .map(|endpoint| endpoint.parse().expect("committee endpoint"))
    }

    /// The share route's answer to one store refusal, as the SDK sees it.
    #[cfg(feature = "app_api")]
    fn mounted_share_refusal_v1(
        error: PrivateSettlementSidecarStoreErrorV1,
    ) -> (eyre::Report, Vec<(StatusCode, Option<String>)>) {
        let transport = MountedRouterTransportV1::new(axum::Router::new().route(
            "/v1/nexus/private-settlements/legs/availability-shares",
            axum::routing::post(move || async move { map_store_error(error) }),
        ));
        let (client, network_id, account) = mounted_sdk_client_v1(&transport);
        let (material, _) =
            iroha_test_samples::private_settlement::availability_material_fixture_v1(
                &network_id,
                &account,
            );
        let failure = client
            .certify_private_settlement_leg_availability_v1(
                &mounted_committee_endpoints_v1(),
                &material,
            )
            .expect_err("every committee member refuses");
        (failure, transport.served())
    }

    /// A verifier that runs out of a local resource answers with the
    /// overload refusal of a shed request, so the SDK retries it twice on
    /// the one-second hint and then reports it typed. A proof that does not
    /// verify stays 400 and a local verifier fault is a service error; the
    /// SDK sends each of those once. The store errors are the ones
    /// `verify_provisional_proof_once_v1` returns for those verifier results.
    #[cfg(feature = "app_api")]
    #[test]
    fn verifier_resource_failures_reach_the_sdk_as_retryable_and_invalid_proofs_do_not() {
        use iroha::client::PrivateSettlementAdmissionError;

        let hint = Some("1".to_owned());
        let (failure, served) = mounted_share_refusal_v1(
            PrivateSettlementSidecarStoreErrorV1::VerificationResourceExhausted,
        );
        assert_eq!(
            failure.downcast_ref::<PrivateSettlementAdmissionError>(),
            Some(&PrivateSettlementAdmissionError::Overloaded {
                retry_after: Some(std::time::Duration::from_secs(1))
            })
        );
        assert_eq!(
            served,
            vec![(StatusCode::SERVICE_UNAVAILABLE, hint.clone()); 12],
            "each of four members is asked three times"
        );

        let (failure, served) =
            mounted_share_refusal_v1(PrivateSettlementSidecarStoreErrorV1::InvalidSidecar);
        assert!(
            failure
                .downcast_ref::<PrivateSettlementAdmissionError>()
                .is_none()
        );
        assert_eq!(served, vec![(StatusCode::BAD_REQUEST, None); 4]);

        let (failure, served) =
            mounted_share_refusal_v1(PrivateSettlementSidecarStoreErrorV1::VerificationFault);
        assert!(
            failure
                .downcast_ref::<PrivateSettlementAdmissionError>()
                .is_none()
        );
        assert_eq!(
            served,
            vec![(StatusCode::SERVICE_UNAVAILABLE, hint); 4],
            "the public layer's hint on a service error does not make it retryable"
        );
    }

    /// The Prepare-vote route's answer to one committee error, as one SDK
    /// vote request sees it: the error, and each response's status, hint and
    /// code.
    #[cfg(feature = "app_api")]
    fn mounted_prepare_vote_refusal_v1(
        error: PrivateSettlementCommitteeErrorV1,
    ) -> (
        eyre::Report,
        Vec<(StatusCode, Option<String>)>,
        Vec<Option<String>>,
    ) {
        let transport = MountedRouterTransportV1::new(axum::Router::new().route(
            "/v1/nexus/private-settlements/phases/prepare-votes",
            axum::routing::post(move || async move { map_prepare_vote_error(error) }),
        ));
        let (client, network_id, account) = mounted_sdk_client_v1(&transport);
        let (manifest, _) =
            iroha_test_samples::private_settlement::finalization_manifest_v1(&network_id, &account);
        let (authority, _) = iroha_test_samples::private_settlement::finalization_authority_v1(
            manifest.legs[0].route,
            0,
        );
        let failure = client
            .request_private_settlement_prepare_vote_v1(
                &mounted_committee_endpoints_v1()[0],
                &manifest,
                manifest.legs[0].payload_digest,
                &authority,
            )
            .expect_err("the member refuses the vote");
        (failure, transport.served(), transport.codes())
    }

    /// A Prepare verifier that stops on a local resource limit or a local
    /// fault has not judged the leg, so the vote route answers as the share
    /// route does: the overload refusal, which the SDK's vote request resends
    /// twice on its one-second hint before it reports it typed, or the
    /// service error, which it sends once. A refusal stays the uniform 400
    /// `private_settlement_phase_rejected`, sent once. The committee errors
    /// are the ones `prepare_vote` returns for those verifier results.
    #[cfg(feature = "app_api")]
    #[test]
    fn prepare_vote_verifier_stops_are_answered_as_on_the_share_route() {
        use iroha::client::PrivateSettlementAdmissionError;

        let hint = Some("1".to_owned());
        let code = |code: &str| Some(code.to_owned());
        let (failure, served, codes) = mounted_prepare_vote_refusal_v1(
            PrivateSettlementCommitteeErrorV1::VerifierResourceLimit,
        );
        assert_eq!(
            failure.downcast_ref::<PrivateSettlementAdmissionError>(),
            Some(&PrivateSettlementAdmissionError::Overloaded {
                retry_after: Some(std::time::Duration::from_secs(1))
            })
        );
        assert_eq!(
            served,
            vec![(StatusCode::SERVICE_UNAVAILABLE, hint.clone()); 3],
            "one vote request and two resends on the hint"
        );
        assert_eq!(codes, vec![code("private_settlement_overloaded"); 3]);

        let (failure, served, codes) =
            mounted_prepare_vote_refusal_v1(PrivateSettlementCommitteeErrorV1::VerifierFault);
        assert!(
            failure
                .downcast_ref::<PrivateSettlementAdmissionError>()
                .is_none()
        );
        assert_eq!(
            served,
            vec![(StatusCode::SERVICE_UNAVAILABLE, hint)],
            "the public layer's hint on a service error does not make it retryable"
        );
        assert_eq!(codes, vec![code("private_settlement_service_unavailable")]);

        let (failure, served, codes) =
            mounted_prepare_vote_refusal_v1(PrivateSettlementCommitteeErrorV1::Rejected);
        assert!(
            failure
                .downcast_ref::<PrivateSettlementAdmissionError>()
                .is_none()
        );
        assert_eq!(served, vec![(StatusCode::BAD_REQUEST, None)]);
        assert_eq!(codes, vec![code("private_settlement_phase_rejected")]);
    }

    /// The handler-level refusal table is not the wire: the public response
    /// layer adds `Retry-After: 1` to every 429 and 503, a quota refusal
    /// included. S1's decoder keys on the exact status and code, so the SDK
    /// reports a typed quota refusal without a replay, and retries a real
    /// overload shed twice on its hint before reporting it typed.
    #[cfg(feature = "app_api")]
    #[test]
    fn mounted_quota_and_overload_refusals_reach_the_sdk_through_the_public_response_layer() {
        use iroha::client::PrivateSettlementAdmissionError;
        use std::num::NonZeroU32;

        let (failure, served) =
            mounted_share_refusal_v1(PrivateSettlementSidecarStoreErrorV1::SponsorQuotaExceeded);
        assert_eq!(
            failure.downcast_ref::<PrivateSettlementAdmissionError>(),
            Some(&PrivateSettlementAdmissionError::SponsorQuotaExceeded)
        );
        assert_eq!(
            served,
            vec![(StatusCode::TOO_MANY_REQUESTS, Some("1".to_owned())); 4],
            "the public layer adds a hint; the SDK does not replay a quota refusal"
        );

        // The real bundle-status handler, shed while its only public permit
        // is held.
        let runtime = PrivateSettlementToriiRuntimeV1 {
            store: None,
            availability_signer: None,
            phase_signer: None,
            admission: PrivateSettlementRequestAdmissionV1::new(
                &iroha_config::parameters::actual::NexusAtomicPrivateSettlement {
                    max_inflight_requests: NonZeroU32::MIN,
                    max_inflight_requests_per_account: NonZeroU32::MIN,
                    ..iroha_config::parameters::actual::NexusAtomicPrivateSettlement::default()
                },
            ),
        };
        let held = runtime
            .admission
            .admit(PrivateSettlementPrincipalV1::Public)
            .expect("hold the only public permit");
        let transport = MountedRouterTransportV1::new(
            axum::Router::new()
                .route(
                    "/v1/nexus/private-settlements/bundles/{bundle_id}",
                    axum::routing::get(handler_bundle_status),
                )
                .layer(Extension(runtime.clone()))
                .with_state(crate::tests_runtime_handlers::mk_app_state_for_tests()),
        );
        let (client, _, _) = mounted_sdk_client_v1(&transport);
        let failure = client
            .private_settlement_bundle_status_v1(Hash::new(b"mounted overload bundle"))
            .expect_err("every attempt is shed");
        assert_eq!(
            failure.downcast_ref::<PrivateSettlementAdmissionError>(),
            Some(&PrivateSettlementAdmissionError::Overloaded {
                retry_after: Some(std::time::Duration::from_secs(1))
            })
        );
        assert_eq!(
            transport.served(),
            vec![(StatusCode::SERVICE_UNAVAILABLE, Some("1".to_owned())); 3],
            "two retries on the one-second hint"
        );
        drop(held);
    }

    #[cfg(feature = "app_api")]
    #[test]
    fn settlement_admission_uses_native_defaults_and_rejects_insufficient_ordinary_policy() {
        use iroha_data_model::privacy::{
            IvmPrivateNoteLimitsV1, PrivacyRuntimeProtocolIdV1, PrivacyRuntimeProtocolLimitsV1,
        };
        let chain = configured_private_settlement_chain_for_test(None);
        let view = chain.state().view();
        let snapshot = view
            .privacy_capability_snapshot_v1()
            .expect("committed capabilities");
        let row = snapshot
            .protocols
            .iter()
            .find(|row| row.protocol_id == PrivacyRuntimeProtocolIdV1::IrohaIvmPrivateNoteStarkV1)
            .unwrap();
        assert!(
            row.policy.is_none(),
            "native defaults require no registration"
        );
        private_settlement_admission_open_at_view_v1(2, &view)
            .expect("actual selected native relation and defaults");
        assert!(
            private_settlement_admission_open_at_view_v1(1, &view).is_err(),
            "another committed height cannot replace this view"
        );
        for (inputs, outputs) in [(1, 2), (2, 1)] {
            let limits = PrivacyRuntimeProtocolLimitsV1::IrohaIvmPrivateNoteStarkV1(
                IvmPrivateNoteLimitsV1 {
                    max_input_count: inputs,
                    max_output_count: outputs,
                },
            );
            let chain = configured_private_settlement_chain_for_test(Some(limits));
            let view = chain.state().view();
            let admitted = view
                .admitted_privacy_protocol_v1(
                    PrivacyRuntimeProtocolIdV1::IrohaIvmPrivateNoteStarkV1,
                )
                .expect(
                    "the genuine native protocol remains available with bounded ordinary limits",
                );
            assert_eq!(
                admitted.protocol_limits(),
                &limits,
                "certified block applies the scheduled policy"
            );
            assert!(
                private_settlement_admission_open_at_view_v1(2, &view).is_err(),
                "settlement requires its complete input/output relation"
            );
        }
    }

    #[cfg(feature = "app_api")]
    #[tokio::test]
    async fn configured_public_receipt_route_returns_pending_without_sidecar_runtime() {
        use tower::ServiceExt as _;
        let chain = configured_private_settlement_chain_for_test(None);
        let mut app = crate::tests_runtime_handlers::mk_app_state_for_tests();
        let inner = Arc::get_mut(&mut app).expect("unique test app");
        inner.state = chain.state().clone();
        inner.kura = chain.kura().clone();
        let view = app.state.view();
        assert_eq!(view.height(), 2);
        private_settlement_admission_open_at_view_v1(2, &view)
            .expect("actual selected native admission with default policy");
        let bundle_id = Hash::new(b"identifier without local sidecars or terminal records");
        assert!(
            view.world()
                .private_settlement_receipt_v1(&bundle_id)
                .is_none()
        );
        assert!(
            view.world()
                .private_settlement_abort_v1(&bundle_id)
                .is_none()
        );
        drop(view);
        // The real route carries the runtime only for its public request pool;
        // the runtime here has no sidecar store at all.
        let router = axum::Router::new()
            .route(
                "/v1/nexus/private-settlements/bundles/{bundle_id}/receipt",
                axum::routing::get(handler_bundle_receipt),
            )
            .layer(Extension(storeless_runtime_v1()))
            .with_state(app);
        let response = router
            .oneshot(
                axum::http::Request::builder()
                    .uri(format!(
                        "/v1/nexus/private-settlements/bundles/{bundle_id}/receipt"
                    ))
                    .body(axum::body::Body::empty())
                    .expect("request"),
            )
            .await
            .expect("route response");
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .expect("bounded response");
        let decoded: PrivateSettlementBundleReceiptResponseV1 =
            norito::json::from_slice(&bytes).expect("strict receipt DTO");
        assert_eq!(
            decoded,
            PrivateSettlementBundleReceiptResponseV1::Pending { bundle_id }
        );
        let json: norito::json::Value = norito::json::from_slice(&bytes).expect("JSON");
        assert_eq!(json["value"].as_object().expect("pending value").len(), 1);
    }

    #[cfg(all(
        feature = "app_api",
        feature = "test-network-private-settlement-route-control"
    ))]
    #[test]
    fn state_evidence_retains_one_committed_view_across_publication() {
        let mut chain = configured_private_settlement_chain_for_test(None);
        let state = Arc::clone(chain.state());
        let captured = state.view();
        let original = private_settlement_test_network_ledger_evidence_at_view(&captured)
            .expect("original active evidence cut");
        assert_eq!(original.0, 2);
        chain.commit_at(3, Vec::new());
        assert_eq!(
            private_settlement_test_network_ledger_evidence_at_view(&captured).unwrap(),
            original,
            "a later publication cannot mix the retained height, ledger and replicated locks"
        );
        let current = state.view();
        assert_eq!(
            private_settlement_test_network_ledger_evidence_at_view(&current)
                .unwrap()
                .0,
            3
        );
        assert!(
            private_settlement_admission_open_at_view_v1(2, &current).is_err(),
            "a height from another cut is rejected"
        );
        assert_eq!(
            private_settlement_admission_open_at_view_v1(3, &current).unwrap(),
            iroha_data_model::privacy::PrivateSettlementPolicyV1::from_parameters(
                current.world().parameters(),
            )
            .unwrap()
            .current_limits,
            "the captured authenticated policy owns admission, without a local version selector"
        );
    }

    #[cfg(feature = "app_api")]
    #[tokio::test]
    async fn public_receipt_requires_history_and_survives_admission_closure_without_runtime() {
        let mut app = crate::tests_runtime_handlers::mk_app_state_for_tests();
        let digest = Hash::new(b"unknown receipt bundle");
        let runtime = storeless_runtime_v1();
        let uncommitted = handler_bundle_receipt(
            State(app.clone()),
            Extension(runtime.clone()),
            Path(digest.to_string()),
        )
        .await;
        assert_eq!(uncommitted.status(), StatusCode::NOT_FOUND);
        let baseline = configured_private_settlement_chain_for_test(None);
        Arc::get_mut(&mut app).expect("unique receipt app").state = Arc::clone(baseline.state());
        let available = handler_bundle_receipt(
            State(app.clone()),
            Extension(runtime.clone()),
            Path(digest.to_string()),
        )
        .await;
        assert_eq!(
            available.status(),
            StatusCode::OK,
            "the native default profile serves public pending receipts without a sidecar runtime"
        );
        let chain = configured_private_settlement_chain_for_test(Some(
            iroha_data_model::privacy::PrivacyRuntimeProtocolLimitsV1::IrohaIvmPrivateNoteStarkV1(
                iroha_data_model::privacy::IvmPrivateNoteLimitsV1 {
                    max_input_count: 1,
                    max_output_count: 2,
                },
            ),
        ));
        Arc::get_mut(&mut app).expect("unique receipt app").state = Arc::clone(chain.state());
        assert!(
            private_settlement_admission_open_at_view_v1(2, &app.state.view()).is_err(),
            "new settlement admission is closed"
        );
        let pending = handler_bundle_receipt(
            State(app.clone()),
            Extension(runtime.clone()),
            Path(digest.to_string()),
        )
        .await;
        assert_eq!(
            pending.status(),
            StatusCode::OK,
            "public receipt reads survive admission closure"
        );
        let malformed = handler_bundle_receipt(
            State(app),
            Extension(runtime),
            Path("invalid-digest".to_owned()),
        )
        .await;
        assert_eq!(malformed.status(), StatusCode::BAD_REQUEST);
    }

    #[cfg(feature = "app_api")]
    async fn phase_refusal_code(response: Response) -> String {
        let body = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .expect("bounded refusal");
        crate::decode_error_envelope(&body, crate::ResponseFormat::Json)
            .expect("public refusal envelope")
            .code()
            .to_owned()
    }

    /// A committed chain at the shared provisional fixture's context height, with the
    /// genuine provisional material and the same manifest after certification.
    #[cfg(feature = "app_api")]
    fn phase_manifest_stage_fixture() -> (
        iroha_core::sumeragi::test_chain::CertifiedTestChain,
        SharedAppState,
        iroha_data_model::nexus::PrivateSettlementProvisionalLegMaterialV1,
        AtomicPrivateSettlementV1,
        u64,
    ) {
        let mut chain = configured_private_settlement_chain_for_test(None);
        let sponsor = AccountId::new(
            KeyPair::from_seed(vec![0xD5; 32], Algorithm::Ed25519)
                .public_key()
                .clone(),
        );
        let (material, _) =
            iroha_test_samples::private_settlement::availability_material_fixture_v1(
                chain.state().network_id_ref(),
                &sponsor,
            );
        material
            .manifest
            .validate_provisional()
            .expect("availability material carries the reserved-zero manifest");
        let mut height = u64::try_from(chain.state().view().height()).expect("height fits u64");
        while height < material.manifest.authority_context_height {
            height += 1;
            chain.commit_at(height, Vec::new());
        }
        assert_eq!(
            u64::try_from(chain.state().view().height()).expect("height fits u64"),
            height
        );
        let mut certified = material.manifest.clone();
        for (ordinal, leg) in (0_u8..).zip(&mut certified.legs) {
            leg.availability_certificate_digest = Hash::new([ordinal, 0x55]);
        }
        certified
            .validate()
            .expect("the same manifest with certificate digests is final");
        let mut app = crate::tests_runtime_handlers::mk_app_state_for_tests();
        let inner = Arc::get_mut(&mut app).expect("unique fixture app");
        inner.state = chain.state().clone();
        inner.kura = chain.kura().clone();
        (chain, app, material, certified, height)
    }

    #[cfg(feature = "app_api")]
    #[tokio::test]
    async fn phase_manifest_policy_checks_the_stage_each_request_carries() {
        let (_chain, app, material, certified, height) = phase_manifest_stage_fixture();
        validate_phase_manifest_policy_at_view(
            &app,
            &app.state.view(),
            &material.manifest,
            height,
            PrivateSettlementManifestStageV1::Provisional,
        )
        .expect("availability shares admit the reserved-zero manifest");
        validate_phase_manifest_policy_at_view(
            &app,
            &app.state.view(),
            &certified,
            height,
            PrivateSettlementManifestStageV1::Certified,
        )
        .expect("later phases admit the certified manifest");
        for (manifest, stage) in [
            (&certified, PrivateSettlementManifestStageV1::Provisional),
            (
                &material.manifest,
                PrivateSettlementManifestStageV1::Certified,
            ),
        ] {
            let refusal = validate_phase_manifest_policy_at_view(
                &app,
                &app.state.view(),
                manifest,
                height,
                stage,
            )
            .expect_err("a manifest of the other stage is refused");
            assert_eq!(
                phase_refusal_code(refusal.into_response()).await,
                "private_settlement_phase_rejected",
                "{stage:?}"
            );
        }
    }

    #[cfg(feature = "app_api")]
    #[tokio::test]
    async fn availability_share_policy_admits_only_the_provisional_manifest() {
        let (_chain, app, material, certified, height) = phase_manifest_stage_fixture();
        // The fixture committee holds no live committee keys on this chain, so a request that
        // passes the phase gate is refused afterwards by the committee-authority check.
        let request = PrivateSettlementAvailabilityShareRequestV1 {
            material: material.clone(),
        };
        assert!(share_material_shape_admissible_v1(&request.material));
        let refusal = validate_availability_share_policy(&app, &app.state.view(), &request, height)
            .expect_err("unregistered fixture committee");
        assert_eq!(
            phase_refusal_code(refusal).await,
            "private_settlement_invalid_request",
            "a genuine provisional manifest passes the phase gate"
        );
        let mut certified_material = material;
        certified_material.manifest = certified;
        // The share route checks the material's shape before reading any state, so the
        // final manifest is refused there, ahead of the phase gate and the committee check.
        assert!(!share_material_shape_admissible_v1(&certified_material));
        let request = PrivateSettlementAvailabilityShareRequestV1 {
            material: certified_material,
        };
        let refusal = validate_availability_share_policy(&app, &app.state.view(), &request, height)
            .expect_err("availability shares precede every certificate");
        assert_eq!(
            phase_refusal_code(refusal).await,
            "private_settlement_invalid_request"
        );
    }

    #[cfg(feature = "app_api")]
    #[tokio::test]
    async fn leg_upload_policy_admits_only_the_certified_manifest() {
        let (_chain, app, material, certified, height) = phase_manifest_stage_fixture();
        let upload = |manifest: AtomicPrivateSettlementV1| PrivateSettlementLegUploadRequestV1 {
            manifest,
            audit_policy: material.audit_policy.clone(),
            committee_authority: material.committee_authority.clone(),
            payload: material.payload_with_certificate(
                iroha_data_model::nexus::PrivateSettlementSidecarAvailabilityV1 {
                    body: material.availability_body,
                    signers_bitmap: 0,
                    quorum_signature:
                        iroha_data_model::nexus::PrivateSettlementQuorumSignatureV1::BlsNormal(
                            [0; 96].into(),
                        ),
                },
            ),
        };
        let refusal = validate_upload_policy(
            &app,
            &app.state.view(),
            &upload(material.manifest.clone()),
            height,
        )
        .expect_err("uploads follow certification");
        assert_eq!(
            phase_refusal_code(refusal).await,
            "private_settlement_phase_rejected"
        );
        // As above, the unregistered fixture committee is refused after the phase gate.
        let refusal = validate_upload_policy(&app, &app.state.view(), &upload(certified), height)
            .expect_err("unregistered fixture committee");
        assert_eq!(
            phase_refusal_code(refusal).await,
            "private_settlement_invalid_request",
            "a certified manifest passes the phase gate"
        );
    }

    /// Commit between the two admitted jobs, without a timing race. The
    /// retained leg has one fixed storage height. Its read must use the
    /// worker's new tip, as must the height handed to either signer.
    #[cfg(feature = "app_api")]
    #[tokio::test]
    async fn phase_queued_jobs_use_their_own_tip_for_votes_and_handoff() {
        use PhaseCertificateHandoffV1::{Ordinary, RegisteredPrepareRepair};
        use PrivateSettlementPhaseV1::{Commit, Prepare};
        let (mut chain, app, _, manifest, stored) = phase_manifest_stage_fixture();
        let sponsor = manifest.sponsor().clone();
        let runtime = storeless_runtime_v1();
        let worker = |previous, expected| {
            let app = Arc::clone(&app);
            let manifest = manifest.clone();
            move || {
                let mut read = false;
                let (view, window) = phase_view_v1(&app, &manifest, previous, |height| {
                    assert_eq!(height, expected, "retention checked at worker height");
                    read = true;
                    Ok(stored)
                })?;
                assert!(read, "the changed tip requires a fresh record read");
                assert_eq!(view_height_v1(&view)?, expected);
                assert_eq!(window.height, expected, "height passed to the signer");
                Ok(window)
            }
        };
        let principal = || PrivateSettlementPrincipalV1::Account(&sponsor);
        let checked = runtime
            .run_blocking(principal(), worker(None, stored))
            .await
            .unwrap();
        assert_eq!(checked.vote_height(Prepare).unwrap(), stored);
        assert_eq!(checked.vote_height(Commit).unwrap(), stored);
        assert_eq!(checked.handoff(Prepare).unwrap(), Ordinary);

        // The request is already prepared for the queue before the commit.
        let height = stored + 1;
        let queued = worker(Some(checked), height);
        chain.commit_at(height, Vec::new());
        let current = runtime.run_blocking(principal(), queued).await.unwrap();
        assert_eq!(current.vote_height(Prepare).unwrap(), height);
        assert_eq!(current.vote_height(Commit).unwrap(), height);
        assert_eq!(current.handoff(Prepare).unwrap(), Ordinary);
        assert_eq!(current.prepare_deadline, checked.prepare_deadline);
        assert_eq!(current.commit_deadline, checked.commit_deadline);

        // Exercise both inclusive cutoffs separately using the actual policy
        // deadlines, without changing the signed genesis or advancing 3,600 blocks.
        let at = |height| PhaseWindowV1 { height, ..current };
        let last_prepare = at(current.prepare_deadline);
        assert_eq!(
            last_prepare.vote_height(Prepare).unwrap(),
            current.prepare_deadline
        );
        assert_eq!(last_prepare.handoff(Prepare).unwrap(), Ordinary);
        let repair = at(current.prepare_deadline + 1);
        assert_eq!(
            repair.vote_height(Prepare).unwrap_err().status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(repair.handoff(Prepare).unwrap(), RegisteredPrepareRepair);
        let last_commit = at(current.commit_deadline);
        assert_eq!(
            last_commit.vote_height(Commit).unwrap(),
            current.commit_deadline
        );
        assert_eq!(last_commit.handoff(Commit).unwrap(), Ordinary);
        let expired = at(current.commit_deadline + 1);
        for phase in [Prepare, Commit] {
            assert_eq!(
                expired.vote_height(phase).unwrap_err().status(),
                StatusCode::BAD_REQUEST
            );
            assert!(expired.handoff(phase).is_err());
        }
    }

    #[cfg(feature = "app_api")]
    #[tokio::test]
    async fn phase_queued_jobs_recheck_expiry_before_retention() {
        let (mut chain, app, _, mut manifest, height) = phase_manifest_stage_fixture();
        manifest.expiry_height = height + 1;
        manifest.fee_intent_digest = manifest.computed_fee_intent_digest().unwrap();
        manifest.bundle_id = manifest.computed_bundle_id().unwrap();
        let (_, checked) = phase_view_v1(&app, &manifest, None, |_| Ok(height)).unwrap();
        chain.commit_at(height + 1, Vec::new());
        chain.commit_at(height + 2, Vec::new());
        let response = phase_view_v1(&app, &manifest, Some(checked), |_| {
            panic!("an expired manifest must fail before reading the record")
        })
        .err()
        .expect("the preflight cannot extend the manifest's validity");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            phase_refusal_code(response).await,
            "private_settlement_phase_rejected"
        );
    }

    /// The certificate handoff through the actual handler, its extractors and its
    /// first admitted job, as far as a store without a staged leg reaches: each
    /// refusal keeps its code and position, and none writes a record.
    #[cfg(feature = "app_api")]
    #[tokio::test]
    async fn phase_certificate_handler_refuses_in_order_without_mutation() {
        use std::num::NonZeroU32;
        use tower::ServiceExt as _;

        let (_chain, app, material, certified, height) = phase_manifest_stage_fixture();
        let directory = tempfile::tempdir().expect("temporary sidecar directory");
        let store = Arc::new(
            PrivateSettlementFileSidecarStoreV1::open(
                directory.path().join("restricted-sidecars"),
                PrivateSettlementSidecarStoreConfigV1::new(4, 1024 * 1024)
                    .expect("bounded sidecar configuration"),
            )
            .expect("open empty sidecar store"),
        );
        let runtime = PrivateSettlementToriiRuntimeV1 {
            store: Some(Arc::clone(&store)),
            availability_signer: None,
            phase_signer: Some(Arc::new(
                PrivateSettlementPhaseSignerV1::new(KeyPair::from_seed(
                    vec![0x42; 32],
                    Algorithm::BlsNormal,
                ))
                .expect("BLS phase signer"),
            )),
            admission: PrivateSettlementRequestAdmissionV1::new(
                &iroha_config::parameters::actual::NexusAtomicPrivateSettlement {
                    max_inflight_requests_per_account: NonZeroU32::MIN,
                    ..iroha_config::parameters::actual::NexusAtomicPrivateSettlement::default()
                },
            ),
        };
        let sponsor_key = KeyPair::from_seed(vec![0xD5; 32], Algorithm::Ed25519);
        let sponsor = AccountId::new(sponsor_key.public_key().clone());
        assert_eq!(certified.sponsor(), &sponsor, "the fixture's sponsor");
        let stranger_key = KeyPair::from_seed(vec![0xD6; 32], Algorithm::Ed25519);
        let stranger = AccountId::new(stranger_key.public_key().clone());
        let leg = &certified.legs[0];
        let payload_digest = leg.payload_digest;
        let request = |manifest: &AtomicPrivateSettlementV1, phase| {
            iroha_torii_shared::private_settlement_api::PrivateSettlementPhaseCertificateRequestV1 {
                manifest: manifest.clone(),
                payload_digest,
                certificate: iroha_data_model::nexus::PrivateSettlementPhaseCertificateV1 {
                    body: iroha_data_model::nexus::PrivateSettlementPhaseBodyV1 {
                        network_id: manifest.network_id,
                        bundle_id: manifest.bundle_id,
                        manifest_digest: Hash::new(b"manifest"),
                        leg_ordinal: leg.ordinal,
                        route: leg.route.clone(),
                        delta_digest: leg.delta_digest,
                        authority_digest: Hash::new(b"authority"),
                        prepared_bundle_digest: Hash::new(b"prepared bundle"),
                        phase,
                        authority_context_height: manifest.authority_context_height,
                        expiry_height: manifest.expiry_height,
                    },
                    authority_catalog_index: 0,
                    signers_bitmap: 0b0111,
                    quorum_signature:
                        iroha_data_model::nexus::PrivateSettlementQuorumSignatureV1::BlsNormal(
                            [0; 96].into(),
                        ),
                },
            }
        };
        let post = |account: &AccountId,
                    key: &KeyPair,
                    request: &iroha_torii_shared::private_settlement_api::PrivateSettlementPhaseCertificateRequestV1| {
            let router = axum::Router::new()
                .route("/certificate", axum::routing::post(handler_phase_certificate))
                .layer(Extension(runtime.clone()))
                .layer(Extension(VerifiedCanonicalRequest {
                    account: account.clone(),
                    signer: key.public_key().clone(),
                    verified_signers: vec![key.public_key().clone()],
                    offchain_signing_key: false,
                }))
                .with_state(app.clone());
            let http = axum::http::Request::post("/certificate")
                .header(axum::http::header::CONTENT_TYPE, "application/json")
                .body(axum::body::Body::from(
                    norito::json::to_vec(request).expect("request JSON"),
                ))
                .expect("request");
            async move { router.oneshot(http).await.expect("actual handler") }
        };
        let unwritten = || {
            assert!(
                store.public_status(payload_digest, height).is_err(),
                "no refusal writes a local record"
            );
        };
        let prepare = request(&certified, PrivateSettlementPhaseV1::Prepare);

        // The sponsor check runs before any admitted job.
        let refusal = post(&stranger, &stranger_key, &prepare).await;
        assert_eq!(refusal.status(), StatusCode::FORBIDDEN);
        assert_eq!(
            phase_refusal_code(refusal).await,
            "private_settlement_sponsor_required"
        );
        unwritten();

        // Job (a) is admitted on the sponsor's account pool and sheds with its typed
        // code while that pool is full.
        let held = runtime
            .admission
            .admit(PrivateSettlementPrincipalV1::Account(&sponsor))
            .expect("hold the sponsor's only account permit");
        let shed = post(&sponsor, &sponsor_key, &prepare).await;
        assert_eq!(shed.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(
            shed.headers().get(axum::http::header::RETRY_AFTER),
            Some(&axum::http::HeaderValue::from_static("1"))
        );
        assert_eq!(
            phase_refusal_code(shed).await,
            "private_settlement_account_busy"
        );
        drop(held);
        unwritten();

        // Inside job (a), the Certified manifest policy precedes the classification.
        let provisional = post(
            &sponsor,
            &sponsor_key,
            &request(&material.manifest, PrivateSettlementPhaseV1::Prepare),
        )
        .await;
        assert_eq!(provisional.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            phase_refusal_code(provisional).await,
            "private_settlement_phase_rejected"
        );
        unwritten();

        // A certified manifest reaches the classification, which needs this member's
        // record for the deadlines; without it both phases are the phase refusal.
        for phase in [
            PrivateSettlementPhaseV1::Prepare,
            PrivateSettlementPhaseV1::Commit,
        ] {
            let refusal = post(&sponsor, &sponsor_key, &request(&certified, phase)).await;
            assert_eq!(refusal.status(), StatusCode::BAD_REQUEST, "{phase:?}");
            assert_eq!(
                phase_refusal_code(refusal).await,
                "private_settlement_phase_rejected",
                "{phase:?}"
            );
            unwritten();
        }
        assert!(
            runtime
                .admission
                .admit(PrivateSettlementPrincipalV1::Account(&sponsor))
                .is_ok(),
            "every admitted job returned its permit"
        );
    }

    #[test]
    fn structural_carrier_applies_governed_u16_participant_boundary() {
        let carrier = AbortAtomicPrivateSettlementV1::new(
            abort_carrier_manifest_fixture(),
            PrivateSettlementAbortReasonV1::ParticipantRejected,
        );
        let carrier = ExactPrivateSettlementCarrierV1::Abort(&carrier);
        let exact_participant_bound: u16 = 2;

        assert!(carrier.is_structurally_admissible(10, exact_participant_bound));
        assert!(!carrier.is_structurally_admissible(10, exact_participant_bound - 1));
    }

    #[test]
    fn phase_certificate_acknowledgement_is_monotonic() {
        assert!(phase_certificate_acknowledges_lifecycle_v1(
            PrivateSettlementPhaseV1::Prepare,
            PrivateSettlementSidecarLifecycleV1::Prepared,
        ));
        assert!(phase_certificate_acknowledges_lifecycle_v1(
            PrivateSettlementPhaseV1::Prepare,
            PrivateSettlementSidecarLifecycleV1::CommitCertified,
        ));
        assert!(!phase_certificate_acknowledges_lifecycle_v1(
            PrivateSettlementPhaseV1::Prepare,
            PrivateSettlementSidecarLifecycleV1::Audited,
        ));
        assert!(phase_certificate_acknowledges_lifecycle_v1(
            PrivateSettlementPhaseV1::Commit,
            PrivateSettlementSidecarLifecycleV1::CommitCertified,
        ));
        assert!(!phase_certificate_acknowledges_lifecycle_v1(
            PrivateSettlementPhaseV1::Commit,
            PrivateSettlementSidecarLifecycleV1::Prepared,
        ));
    }

    #[test]
    fn digest_path_segments_require_canonical_lowercase_hex() {
        let digest = Hash::new(b"canonical private settlement digest");
        let canonical = digest.to_string();
        assert_eq!(parse_digest(&canonical).expect("canonical digest"), digest);

        for alias in [
            canonical.to_ascii_uppercase(),
            format!("0x{canonical}"),
            format!(" {canonical}"),
            format!("{canonical} "),
        ] {
            assert!(
                parse_digest(&alias).is_err(),
                "non-canonical digest alias must fail: {alias:?}"
            );
        }
    }
}
