//! Injectable SoraFS Governance DAG publisher and bounded public mirror service.

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{OsStr, OsString},
    fmt,
    fs::{self, OpenOptions},
    future::{Future, IntoFuture},
    io::{self, Read},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::{Component, Path, PathBuf},
    process,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[cfg(test)]
use std::fs::File;
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

pub use crate::governance::{
    GOVERNANCE_DAG_REQUEST_AUTH_HEADER_NAMES_V1,
    GOVERNANCE_DAG_REQUEST_AUTH_REPLAY_CACHE_CAPACITY_V1,
    GOVERNANCE_DAG_REQUEST_AUTH_SELECTED_HEADER_NAMES_V1, GovernanceDagHttpRequestReceiverV1,
    GovernanceDagRequestAuthenticationErrorV1, GovernanceDagRequestAuthenticationPolicyV1,
    GovernanceDagRequestAuthenticationReplayCacheV1,
    canonicalize_governance_dag_outbound_http_request_v1,
    governance_dag_request_authentication_headers_v1,
    parse_governance_dag_request_authentication_headers_v1,
    verify_governance_dag_request_authentication_v1,
};
use crate::{
    GovernanceDagAuthenticationScope, GovernanceDagCanonicalRequestV1,
    GovernanceDagRequestAuthenticationEnvelopeV1, GovernanceDagRequestAuthenticator,
    GovernanceDagRuntimeProviderQualificationV1, GovernanceDagSealedCheckpointStore,
    GovernanceDagSealedStateRecord, GovernanceDagSealedStateSlot,
    governance::{
        GOVERNANCE_DAG_REQUEST_AUTH_MAX_ENVELOPE_LIFETIME_SECS_V1,
        GOVERNANCE_DAG_REQUEST_AUTH_MAX_FUTURE_SKEW_SECS_V1,
        GOVERNANCE_RUNTIME_DAG_PRODUCER_CHECKPOINT_VERSION_V1, GovernanceFilesystemRootGuard,
        RuntimeDagProducerCheckpointV1, runtime_dag_producer_root_digest,
        validate_runtime_dag_snapshot_authority_lineage,
    },
    governance_dag_sealed_state_payload_max_bytes_v1,
    governance_rooted_fs::{ExpectedFile, FileBinding, FileSnapshot, RetainedFile},
};
use axum::{
    Router,
    body::Body,
    extract::{Path as AxumPath, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::Response,
    routing::get,
};
use iroha_config::{
    base::toml::TomlSource,
    parameters::{
        ProductionRuntimeHandleError,
        actual::{SorafsGovernanceDagService, SorafsGovernanceDagServiceView},
        validate_production_runtime_handle,
    },
};
use iroha_crypto::{Algorithm, PublicKey};
use norito::{
    core::DecodeLimits,
    derive::{NoritoDeserialize, NoritoSerialize},
    json::{self, Map as JsonMap, Value as JsonValue},
};
use reqwest::{Client, Method, RequestBuilder, redirect::Policy};
#[cfg(test)]
use sorafs_manifest::validate_governance_dag_head_against_chain_v1;
use sorafs_manifest::{
    GOVERNANCE_DAG_BLOCK_MAX_CANONICAL_BYTES_V1, GOVERNANCE_DAG_CHECKPOINT_WINDOW_BLOCKS_V1,
    GOVERNANCE_DAG_PUBLISHER_PEER_ID_MAX_BYTES_V1,
    GOVERNANCE_DAG_SOURCE_PAYLOAD_MAX_CANONICAL_BYTES_V1, GovernanceDagBlockV1,
    GovernanceDagHeadV1, GovernanceLogPayloadV1, GovernanceSignatureAlgorithm,
    MAX_REPUTATION_TRUST_EDGES, validate_governance_dag_head_against_rotatable_chain_v1,
};
use thiserror::Error;
use tokio::{net::TcpListener, signal, sync::RwLock, time};
use url::Url;

const CONFIG_MAX_BYTES: u64 = 1024 * 1024;
const MUTABLE_STATE_MAX_BYTES: u64 = 64 * 1024 * 1024;
const RUNTIME_INDEX_MAX_BYTES: u64 = 64 * 1024 * 1024;
const CHECKPOINT_VERSION_V1: u8 = 1;
const PUBLISH_INTENT_VERSION_V1: u8 = 1;
const REQUEST_AUTH_REPLAY_STATE_VERSION_V1: u8 = 1;
const RUNTIME_INDEX_SCHEMA: &str = "sorafs.governance_dag.runtime_signed_index.v1";
const MIRROR_INDEX_SCHEMA: &str = "sorafs.governance_dag.mirror.v1";
const MIRROR_INDEX_FILE: &str = "mirror-index.json";
const SERVICE_LOCK_FILE: &str = ".service.lock";
const MAX_DNS_ADDRESSES: usize = 8;
const MAX_RESPONSE_HEADERS: usize = 64;
const MAX_RESPONSE_HEADER_BYTES: usize = 16 * 1024;
const MAX_IPFS_CID_BYTES: usize = 160;
const MAX_PUBLIC_TOKEN_BYTES: usize = 512;
const SOURCE_ENTRY_HARD_CAP: usize = 131_072;
const SOURCE_TOTAL_BYTES_HARD_CAP: u64 = 1024 * 1024 * 1024;
const IPFS_MULTIPART_BOUNDARY_PREFIX: &str = "iroha-sorafs-gdag-v1";
// Norito temporarily copies nested length-delimited fields while decoding.
// The governed block/head schemas stay below this amplification, while the
// finite multiplier still rejects archives that attempt allocation bombs.
const CANONICAL_DECODE_ALLOCATION_MULTIPLIER: usize = 16;
const CANONICAL_DECODE_MAX_TOTAL_ELEMENTS: usize = 4_000_000;
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[cfg(unix)]
unsafe extern "C" {
    fn geteuid() -> std::os::raw::c_uint;
}

#[derive(Debug, Error)]
/// Fail-closed Governance DAG service startup or reconciliation error.
pub enum GovernanceDagServiceError {
    /// Resolved service policy is missing or invalid.
    #[error("configuration rejected: {0}")]
    Config(String),
    /// A filesystem object violates the service's ownership/link/type policy.
    #[error("filesystem safety check failed: {0}")]
    Filesystem(String),
    /// The signed local source snapshot is invalid or inconsistent.
    #[error("source snapshot rejected: {0}")]
    Source(String),
    /// Sealed durable state is invalid, unavailable, or non-monotonic.
    #[error("durable state rejected: {0}")]
    State(String),
    /// Authenticated publication or verified readback failed.
    #[error("network publication failed: {0}")]
    Network(String),
    /// Compare-and-swap or public-head continuity failed.
    #[error("public head conflict: {0}")]
    Conflict(String),
    /// The bounded local status/query listener failed.
    #[error("service listener failed: {0}")]
    Listener(String),
}

#[derive(Clone, Default)]
/// Deployment-owned runtime providers for the supervised Governance DAG service.
///
/// An empty container is intentionally constructible for assembly and negative
/// tests, but startup rejects it before service state is opened. Production
/// registries attach opaque HSM/credential/checkpoint implementations through
/// the builder methods below.
pub struct GovernanceDagServiceRuntimeProviders {
    ipfs_authenticator: Option<Arc<dyn GovernanceDagRequestAuthenticator>>,
    head_authenticator: Option<Arc<dyn GovernanceDagRequestAuthenticator>>,
    checkpoint_store: Option<Arc<dyn GovernanceDagSealedCheckpointStore>>,
}

impl fmt::Debug for GovernanceDagServiceRuntimeProviders {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GovernanceDagServiceRuntimeProviders")
            .field("ipfs_authenticator", &self.ipfs_authenticator.is_some())
            .field("head_authenticator", &self.head_authenticator.is_some())
            .field("checkpoint_store", &self.checkpoint_store.is_some())
            .finish()
    }
}

impl GovernanceDagServiceRuntimeProviders {
    /// Attach the rotation-aware Kubo/IPFS/IPNS authenticator.
    #[must_use]
    pub fn with_ipfs_authenticator(
        mut self,
        authenticator: Arc<dyn GovernanceDagRequestAuthenticator>,
    ) -> Self {
        self.ipfs_authenticator = Some(authenticator);
        self
    }

    /// Attach the rotation-aware signed-head CAS authenticator.
    #[must_use]
    pub fn with_head_authenticator(
        mut self,
        authenticator: Arc<dyn GovernanceDagRequestAuthenticator>,
    ) -> Self {
        self.head_authenticator = Some(authenticator);
        self
    }

    /// Attach the sealed, monotonic checkpoint and publish-intent store.
    #[must_use]
    pub fn with_checkpoint_store(
        mut self,
        checkpoint_store: Arc<dyn GovernanceDagSealedCheckpointStore>,
    ) -> Self {
        self.checkpoint_store = Some(checkpoint_store);
        self
    }
}

/// Public stable-handle bindings requested from a deployment runtime registry.
///
/// This value contains no credentials, private keys, provider diagnostics, or
/// endpoint secrets. A deployment registry uses it only to select already
/// provisioned HSM/authentication/sealed-CAS adapters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GovernanceDagServiceRuntimeProviderBindingsV1 {
    ipfs_authenticator_handle: String,
    ipfs_authenticator_qualification: GovernanceDagRuntimeProviderQualificationV1,
    ipfs_request_auth_public_key: [u8; 32],
    head_authenticator_handle: Option<String>,
    head_authenticator_qualification: Option<GovernanceDagRuntimeProviderQualificationV1>,
    head_request_auth_public_key: Option<[u8; 32]>,
    request_auth_max_body_bytes: u64,
    request_auth_max_envelope_lifetime_secs: u64,
    request_auth_max_future_skew_secs: u64,
    checkpoint_store_handle: String,
    checkpoint_store_qualification: GovernanceDagRuntimeProviderQualificationV1,
}

impl GovernanceDagServiceRuntimeProviderBindingsV1 {
    /// Stable handle for the Kubo/IPFS/IPNS authenticator.
    #[must_use]
    pub fn ipfs_authenticator_handle(&self) -> &str {
        &self.ipfs_authenticator_handle
    }

    /// Exact configured Kubo/IPFS/IPNS authenticator qualification.
    #[must_use]
    pub const fn ipfs_authenticator_qualification(
        &self,
    ) -> GovernanceDagRuntimeProviderQualificationV1 {
        self.ipfs_authenticator_qualification
    }

    /// Configured raw Ed25519 key pin for IPFS request authentication.
    #[must_use]
    pub const fn ipfs_request_auth_public_key(&self) -> [u8; 32] {
        self.ipfs_request_auth_public_key
    }

    /// Stable handle for signed-head authentication, when that mode is active.
    #[must_use]
    pub fn head_authenticator_handle(&self) -> Option<&str> {
        self.head_authenticator_handle.as_deref()
    }

    /// Exact configured signed-head authenticator qualification, when active.
    #[must_use]
    pub const fn head_authenticator_qualification(
        &self,
    ) -> Option<GovernanceDagRuntimeProviderQualificationV1> {
        self.head_authenticator_qualification
    }

    /// Configured raw Ed25519 key pin for signed-head request authentication.
    #[must_use]
    pub const fn head_request_auth_public_key(&self) -> Option<[u8; 32]> {
        self.head_request_auth_public_key
    }

    /// Maximum request body accepted by either request authenticator.
    #[must_use]
    pub const fn request_auth_max_body_bytes(&self) -> u64 {
        self.request_auth_max_body_bytes
    }

    /// Maximum accepted signed-envelope lifetime in seconds.
    #[must_use]
    pub const fn request_auth_max_envelope_lifetime_secs(&self) -> u64 {
        self.request_auth_max_envelope_lifetime_secs
    }

    /// Maximum accepted future issuance skew in seconds.
    #[must_use]
    pub const fn request_auth_max_future_skew_secs(&self) -> u64 {
        self.request_auth_max_future_skew_secs
    }

    /// Stable handle for the sealed monotonic checkpoint store.
    #[must_use]
    pub fn checkpoint_store_handle(&self) -> &str {
        &self.checkpoint_store_handle
    }

    /// Exact configured sealed-checkpoint store qualification.
    #[must_use]
    pub const fn checkpoint_store_qualification(
        &self,
    ) -> GovernanceDagRuntimeProviderQualificationV1 {
        self.checkpoint_store_qualification
    }
}

/// Redacted deployment-registry resolution failure.
///
/// Variants deliberately carry no provider diagnostics because HSM, KMS, and
/// credential-control-plane errors can contain secrets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum GovernanceDagServiceRuntimeProviderRegistryErrorV1 {
    /// The deployment registry or its control plane is unavailable.
    #[error("Governance DAG runtime provider registry is unavailable")]
    Unavailable,
    /// The deployment registry policy is stale or revoked.
    #[error("Governance DAG runtime provider registry policy is stale or revoked")]
    StaleOrRevoked,
    /// The registry rejected the exact configured stable-handle bindings.
    #[error("Governance DAG runtime provider registry rejected the configured bindings")]
    RejectedBindings,
}

/// Deployment-owned factory for Governance DAG runtime providers.
///
/// Implementations resolve only the stable handles in `bindings`. Credentials,
/// private keys, tokens, and provider diagnostics must stay inside the registry
/// and returned adapters. The service independently qualifies every returned
/// adapter and verifies its exact configured handle before touching durable
/// service state.
pub trait GovernanceDagServiceRuntimeProviderRegistryV1: Send + Sync {
    /// Resolve one coherent provider set for the exact configured bindings.
    fn resolve(
        &self,
        bindings: &GovernanceDagServiceRuntimeProviderBindingsV1,
    ) -> Result<
        GovernanceDagServiceRuntimeProviders,
        GovernanceDagServiceRuntimeProviderRegistryErrorV1,
    >;
}

/// Typed startup failure for the registry-aware Governance DAG launcher.
#[derive(Debug, Error)]
pub enum GovernanceDagServiceLauncherError {
    /// The packaged launcher was not supplied a deployment runtime registry.
    #[error("Governance DAG runtime provider registry was not injected")]
    MissingRuntimeProviderRegistry,
    /// The injected registry failed without exposing provider diagnostics.
    #[error(transparent)]
    RuntimeProviderRegistry(#[from] GovernanceDagServiceRuntimeProviderRegistryErrorV1),
    /// Configuration or qualified service startup failed.
    #[error(transparent)]
    Service(#[from] GovernanceDagServiceError),
}

#[derive(Clone)]
struct OpaqueAuthenticator {
    handle: String,
    qualification: GovernanceDagRuntimeProviderQualificationV1,
    verification_policy: GovernanceDagRequestAuthenticationPolicyV1,
    authentication_scope: GovernanceDagAuthenticationScope,
    provider: Arc<dyn GovernanceDagRequestAuthenticator>,
    replay_store: OpaqueCheckpointStore,
}

impl fmt::Debug for OpaqueAuthenticator {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OpaqueAuthenticator")
            .field("handle", &self.handle)
            .field(
                "public_key",
                &hex::encode(self.verification_policy.public_key()),
            )
            .field(
                "max_envelope_lifetime_secs",
                &self.verification_policy.max_envelope_lifetime_secs(),
            )
            .field(
                "max_future_skew_secs",
                &self.verification_policy.max_future_skew_secs(),
            )
            .field("authentication_scope", &self.authentication_scope)
            .field("provider", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

impl OpaqueAuthenticator {
    fn try_new(
        expected_handle: &str,
        expected_qualification: GovernanceDagRuntimeProviderQualificationV1,
        verification_policy: GovernanceDagRequestAuthenticationPolicyV1,
        provider: Arc<dyn GovernanceDagRequestAuthenticator>,
        authentication_scope: GovernanceDagAuthenticationScope,
        replay_store: OpaqueCheckpointStore,
        label: &'static str,
    ) -> Result<Self, GovernanceDagServiceError> {
        let handle = validate_runtime_handle(expected_handle, label)?;
        if !expected_qualification.is_valid() {
            return Err(GovernanceDagServiceError::Config(format!(
                "{label} configured policy qualification is invalid"
            )));
        }
        let expected_public_key = verification_policy.public_key();
        let provider_handle = validate_runtime_handle(provider.handle(), label)?;
        if provider_handle != handle {
            return Err(GovernanceDagServiceError::Config(format!(
                "{label} provider handle does not match configured handle"
            )));
        }
        if provider.public_key() != expected_public_key {
            return Err(GovernanceDagServiceError::Config(format!(
                "{label} provider public key does not match configuration"
            )));
        }
        let qualification = provider.qualification().map_err(|_| {
            GovernanceDagServiceError::Config(format!(
                "{label} provider is unavailable, stale, or unqualified"
            ))
        })?;
        if !qualification.is_valid() || qualification != expected_qualification {
            return Err(GovernanceDagServiceError::Config(format!(
                "{label} provider qualification does not match configuration"
            )));
        }
        let rechecked_qualification = provider.qualification().map_err(|_| {
            GovernanceDagServiceError::Config(format!(
                "{label} provider is unavailable, stale, or unqualified"
            ))
        })?;
        if provider.handle() != handle
            || provider.public_key() != expected_public_key
            || rechecked_qualification != expected_qualification
        {
            return Err(GovernanceDagServiceError::Config(format!(
                "{label} provider identity, public key, or policy changed during startup qualification"
            )));
        }
        Ok(Self {
            handle,
            qualification: expected_qualification,
            verification_policy,
            authentication_scope,
            provider,
            replay_store,
        })
    }

    fn authenticate(
        &self,
        request: &GovernanceDagCanonicalRequestV1,
    ) -> Result<GovernanceDagRequestAuthenticationEnvelopeV1, GovernanceDagServiceError> {
        self.assert_identity()?;
        let result = self.provider.authenticate(request);
        self.assert_identity()?;
        let envelope = result.map_err(|_| {
            GovernanceDagServiceError::Network(
                "Governance DAG authenticator refused the outbound request".to_owned(),
            )
        })?;
        self.validate_envelope(request, &envelope)?;
        Ok(envelope)
    }

    fn assert_identity(&self) -> Result<(), GovernanceDagServiceError> {
        let qualification = self.provider.qualification().map_err(|_| {
            GovernanceDagServiceError::Network(
                "Governance DAG authenticator is unavailable, stale, or unqualified".to_owned(),
            )
        })?;
        if self.provider.handle() != self.handle
            || self.provider.public_key() != self.verification_policy.public_key()
            || qualification != self.qualification
        {
            return Err(GovernanceDagServiceError::Network(
                "Governance DAG authenticator identity, public key, or policy changed after injection"
                    .to_owned(),
            ));
        }
        Ok(())
    }

    fn validate_envelope(
        &self,
        request: &GovernanceDagCanonicalRequestV1,
        envelope: &GovernanceDagRequestAuthenticationEnvelopeV1,
    ) -> Result<(), GovernanceDagServiceError> {
        let now = current_unix_timestamp_seconds();
        let mut validation_cache = GovernanceDagRequestAuthenticationReplayCacheV1::new();
        verify_governance_dag_request_authentication_v1(
            request,
            envelope,
            self.authentication_scope,
            &self.verification_policy,
            now,
            &mut validation_cache,
        )
        .map_err(|error| GovernanceDagServiceError::Network(error.to_string()))?;
        consume_sealed_request_auth_nonce(
            &self.replay_store,
            request_auth_replay_slot(self.authentication_scope),
            envelope.nonce(),
            envelope.expires_at_unix_secs(),
            now,
        )
    }
}

fn validate_request_auth_policy(
    public_key: [u8; 32],
    max_envelope_lifetime_secs: u64,
    max_future_skew_secs: u64,
    label: &str,
) -> Result<GovernanceDagRequestAuthenticationPolicyV1, GovernanceDagServiceError> {
    GovernanceDagRequestAuthenticationPolicyV1::try_new(
        public_key,
        max_envelope_lifetime_secs,
        max_future_skew_secs,
    )
    .map_err(|error| {
        let reason = match error {
            GovernanceDagRequestAuthenticationErrorV1::InvalidPolicyTiming => {
                "request-auth timing bounds are invalid"
            }
            GovernanceDagRequestAuthenticationErrorV1::InvalidPolicyPublicKey => {
                "request-auth public key is not canonical Ed25519"
            }
            _ => "request-auth policy is invalid",
        };
        GovernanceDagServiceError::Config(format!("{label} {reason}"))
    })
}

#[derive(Clone)]
struct OpaqueCheckpointStore {
    handle: String,
    qualification: GovernanceDagRuntimeProviderQualificationV1,
    provider: Arc<dyn GovernanceDagSealedCheckpointStore>,
}

impl fmt::Debug for OpaqueCheckpointStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OpaqueCheckpointStore")
            .field("handle", &self.handle)
            .finish_non_exhaustive()
    }
}

impl OpaqueCheckpointStore {
    fn try_new(
        expected_handle: &str,
        expected_qualification: GovernanceDagRuntimeProviderQualificationV1,
        provider: Arc<dyn GovernanceDagSealedCheckpointStore>,
    ) -> Result<Self, GovernanceDagServiceError> {
        let handle = validate_runtime_handle(expected_handle, "sealed checkpoint store")?;
        if !expected_qualification.is_valid() {
            return Err(GovernanceDagServiceError::Config(
                "sealed checkpoint store configured policy qualification is invalid".to_owned(),
            ));
        }
        let provider_handle =
            validate_runtime_handle(provider.handle(), "sealed checkpoint store")?;
        if provider_handle != handle {
            return Err(GovernanceDagServiceError::Config(
                "sealed checkpoint store provider handle does not match configured handle"
                    .to_owned(),
            ));
        }
        let qualification = provider.qualification().map_err(|_| {
            GovernanceDagServiceError::Config(
                "sealed checkpoint store is unavailable, stale, or unqualified".to_owned(),
            )
        })?;
        if !qualification.is_valid() || qualification != expected_qualification {
            return Err(GovernanceDagServiceError::Config(
                "sealed checkpoint store qualification does not match configuration".to_owned(),
            ));
        }
        let rechecked_qualification = provider.qualification().map_err(|_| {
            GovernanceDagServiceError::Config(
                "sealed checkpoint store is unavailable, stale, or unqualified".to_owned(),
            )
        })?;
        if provider.handle() != handle || rechecked_qualification != expected_qualification {
            return Err(GovernanceDagServiceError::Config(
                "sealed checkpoint store identity or policy changed during startup qualification"
                    .to_owned(),
            ));
        }
        Ok(Self {
            handle,
            qualification: expected_qualification,
            provider,
        })
    }

    fn assert_identity(&self) -> Result<(), GovernanceDagServiceError> {
        let qualification = self.provider.qualification().map_err(|_| {
            GovernanceDagServiceError::State(
                "sealed checkpoint store is unavailable, stale, or unqualified".to_owned(),
            )
        })?;
        if self.provider.handle() != self.handle || qualification != self.qualification {
            return Err(GovernanceDagServiceError::State(
                "sealed checkpoint store identity or policy changed after injection".to_owned(),
            ));
        }
        Ok(())
    }
}

/// Qualified receiver boundary for authenticated Governance DAG HTTP ingress.
///
/// The receiver retains only public endpoint policy and one opaque, qualified
/// sealed-store adapter. It canonicalizes and verifies a complete request with
/// the shared V1 HTTP receiver, then uses the scope-specific sealed CAS slot as
/// the sole replay authority. A fresh process-local cache is created for each
/// call only because the shared signature verifier requires one; it is never
/// consulted across calls and cannot authorize backend dispatch.
///
/// Independently administered Kubo/IPFS/IPNS and signed-head frontends can
/// reuse this type at their last pre-dispatch boundary. Constructing it does
/// not install, package, or supervise such a frontend.
#[derive(Clone)]
pub struct GovernanceDagSealedHttpRequestReceiverV1 {
    scope: GovernanceDagAuthenticationScope,
    max_body_bytes: u64,
    verification_policy: GovernanceDagRequestAuthenticationPolicyV1,
    replay_store: OpaqueCheckpointStore,
}

impl fmt::Debug for GovernanceDagSealedHttpRequestReceiverV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GovernanceDagSealedHttpRequestReceiverV1")
            .field("scope", &self.scope)
            .field("max_body_bytes", &self.max_body_bytes)
            .field(
                "public_key",
                &hex::encode(self.verification_policy.public_key()),
            )
            .field(
                "max_envelope_lifetime_secs",
                &self.verification_policy.max_envelope_lifetime_secs(),
            )
            .field(
                "max_future_skew_secs",
                &self.verification_policy.max_future_skew_secs(),
            )
            .field("sealed_store_handle", &self.replay_store.handle)
            .finish_non_exhaustive()
    }
}

impl GovernanceDagSealedHttpRequestReceiverV1 {
    /// Bind public request policy to one exact production sealed-store adapter.
    ///
    /// Constructor inputs are limited to an endpoint scope, public request
    /// bounds and key policy, a stable credential-free store handle, its public
    /// qualification, and the opaque store adapter. Credentials and private
    /// keys do not cross this boundary.
    ///
    /// # Errors
    ///
    /// Rejects a zero body bound or a missing, substituted, stale,
    /// test-marked, unavailable, or ambiguously qualified sealed-store adapter.
    pub fn try_new(
        scope: GovernanceDagAuthenticationScope,
        max_body_bytes: u64,
        verification_policy: GovernanceDagRequestAuthenticationPolicyV1,
        checkpoint_store_handle: &str,
        checkpoint_store_qualification: GovernanceDagRuntimeProviderQualificationV1,
        checkpoint_store: Option<Arc<dyn GovernanceDagSealedCheckpointStore>>,
    ) -> Result<Self, GovernanceDagServiceError> {
        if max_body_bytes == 0 {
            return Err(GovernanceDagServiceError::Config(
                "Governance DAG ingress request body bound must be non-zero".to_owned(),
            ));
        }
        let replay_store = OpaqueCheckpointStore::try_new(
            checkpoint_store_handle,
            checkpoint_store_qualification,
            checkpoint_store.ok_or_else(|| {
                GovernanceDagServiceError::Config(
                    "Governance DAG ingress sealed replay store was not injected".to_owned(),
                )
            })?,
        )?;
        Ok(Self {
            scope,
            max_body_bytes,
            verification_policy,
            replay_store,
        })
    }

    /// Authenticate and durably consume one complete inbound HTTP request.
    ///
    /// The exact method, canonical URL, selected public headers, framing, and
    /// byte body are verified before any sealed state is touched. A descriptor
    /// is returned only after the nonce has committed through strict monotonic
    /// compare-and-swap and passed qualified post-CAS readback.
    ///
    /// # Errors
    ///
    /// Returns a payload-free request or sealed-state rejection. Every request
    /// failure preceding replay consumption leaves sealed state unchanged;
    /// store conflict, drift, corruption, rollback, or readback ambiguity fails
    /// closed without authorizing backend dispatch.
    pub fn verify_http_request<'h>(
        &self,
        method: &str,
        canonical_url: &str,
        headers: impl IntoIterator<Item = (&'h str, &'h [u8])>,
        body: &[u8],
        now_unix_secs: u64,
    ) -> Result<GovernanceDagCanonicalRequestV1, GovernanceDagServiceError> {
        // This one-call cache is only the signature verifier's scratch replay
        // surface. The sealed store below is the sole cross-call authority.
        let mut verification_cache = GovernanceDagRequestAuthenticationReplayCacheV1::new();
        let mut verifier = GovernanceDagHttpRequestReceiverV1::try_new(
            self.scope,
            self.max_body_bytes,
            &self.verification_policy,
            &mut verification_cache,
        )
        .map_err(|error| GovernanceDagServiceError::Network(error.to_string()))?;
        let (request, envelope) = verifier
            .verify_http_request_with_envelope(method, canonical_url, headers, body, now_unix_secs)
            .map_err(|error| GovernanceDagServiceError::Network(error.to_string()))?;
        consume_sealed_request_auth_nonce(
            &self.replay_store,
            request_auth_replay_slot(self.scope),
            envelope.nonce(),
            envelope.expires_at_unix_secs(),
            now_unix_secs,
        )?;
        Ok(request)
    }

    /// Endpoint scope bound to this receiver.
    #[must_use]
    pub const fn scope(&self) -> GovernanceDagAuthenticationScope {
        self.scope
    }

    /// Maximum complete body size accepted by this receiver.
    #[must_use]
    pub const fn max_body_bytes(&self) -> u64 {
        self.max_body_bytes
    }

    /// Stable credential-free handle of the authoritative sealed replay store.
    #[must_use]
    pub fn checkpoint_store_handle(&self) -> &str {
        &self.replay_store.handle
    }

    /// Exact public qualification pinned for the sealed replay store.
    #[must_use]
    pub const fn checkpoint_store_qualification(
        &self,
    ) -> GovernanceDagRuntimeProviderQualificationV1 {
        self.replay_store.qualification
    }
}

#[derive(Debug, Clone, NoritoSerialize, NoritoDeserialize, PartialEq, Eq)]
struct PublishedBlockV1 {
    sequence: u64,
    governance_block_cid: Vec<u8>,
    governance_node_cid: Vec<u8>,
    payload_kind: String,
    timestamp: u64,
    encoded_blake3: [u8; 32],
    encoded_len: u64,
    ipfs_cid: String,
}

#[derive(Debug, Clone, NoritoSerialize, NoritoDeserialize, PartialEq, Eq)]
struct CheckpointBodyV1 {
    version: u8,
    generation: u64,
    head_block_cid: Vec<u8>,
    block_count: u64,
    head_bytes_blake3: [u8; 32],
    head_ipfs_cid: String,
    public_head_token: String,
    source_index_blake3: [u8; 32],
    mirror_blake3: [u8; 32],
    published_at_unix: u64,
    mirror_blocks: Vec<PublishedBlockV1>,
}

#[derive(Debug, Clone, NoritoSerialize, NoritoDeserialize, PartialEq, Eq)]
struct IntentBlockV1 {
    sequence: u64,
    governance_block_cid: Vec<u8>,
    governance_node_cid: Vec<u8>,
    payload_kind: String,
    timestamp: u64,
    encoded_blake3: [u8; 32],
    encoded_len: u64,
    ipfs_cid: Option<String>,
}

#[derive(Debug, Clone, NoritoSerialize, NoritoDeserialize, PartialEq, Eq)]
struct PublishIntentBodyV1 {
    version: u8,
    generation: u64,
    target_head_block_cid: Vec<u8>,
    target_block_count: u64,
    target_head_bytes: Vec<u8>,
    target_head_blake3: [u8; 32],
    target_source_index_blake3: [u8; 32],
    previous_public_head_blake3: Option<[u8; 32]>,
    created_at_unix: u64,
    blocks: Vec<IntentBlockV1>,
    head_ipfs_cid: Option<String>,
}

#[derive(Debug, Clone, NoritoSerialize, NoritoDeserialize, PartialEq, Eq)]
struct RequestAuthReplayEntryV1 {
    nonce: [u8; 32],
    expires_at_unix_secs: u64,
}

#[derive(Debug, Clone, NoritoSerialize, NoritoDeserialize, PartialEq, Eq)]
struct RequestAuthReplayStateV1 {
    version: u8,
    entries: Vec<RequestAuthReplayEntryV1>,
}

#[derive(Debug, Clone)]
struct SourceBlock {
    block: GovernanceDagBlockV1,
    bytes: Vec<u8>,
    encoded_blake3: [u8; 32],
    payload_kind: String,
}

#[derive(Debug, Clone)]
struct SourceSnapshot {
    index_blake3: [u8; 32],
    head: GovernanceDagHeadV1,
    head_bytes: Vec<u8>,
    blocks: Vec<SourceBlock>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProducerCommitGuard {
    record: GovernanceDagSealedStateRecord,
    checkpoint: RuntimeDagProducerCheckpointV1,
}

#[derive(Debug)]
struct RuntimeConfig {
    source_dir: PathBuf,
    source_root_guard: GovernanceFilesystemRootGuard,
    state_root_guard: GovernanceFilesystemRootGuard,
    listen_addr: SocketAddr,
    poll_interval: Duration,
    max_response_bytes: u64,
    max_request_bytes: u64,
    mirror_max_entries: usize,
    mirror_max_bytes: u64,
    max_head_age_secs: u64,
    max_future_skew_secs: u64,
    allow_head_bootstrap: bool,
    expected_producer_signer_handle: String,
    expected_producer_signer_qualification: GovernanceDagRuntimeProviderQualificationV1,
    expected_publisher_peer_id: Vec<u8>,
    expected_public_key: [u8; 32],
}

impl RuntimeConfig {
    fn revalidate_source_root(&self) -> Result<(), GovernanceDagServiceError> {
        self.source_root_guard.revalidate().map_err(|err| {
            GovernanceDagServiceError::Filesystem(format!(
                "Governance DAG source root identity changed: {err}"
            ))
        })
    }

    fn revalidate_state_root(&self) -> Result<(), GovernanceDagServiceError> {
        self.state_root_guard.revalidate().map_err(|err| {
            GovernanceDagServiceError::Filesystem(format!(
                "Governance DAG state root identity changed: {err}"
            ))
        })
    }
}

#[derive(Debug)]
struct PinnedEndpoint {
    url: Url,
    client: Client,
    authentication_scope: GovernanceDagAuthenticationScope,
    authenticator: OpaqueAuthenticator,
    max_request_bytes: u64,
}

#[derive(Debug)]
enum HeadMode {
    SignedHttp(Box<PinnedEndpoint>),
    Ipns { name: String, key_name: String },
}

#[derive(Debug, Clone)]
enum PublicHead {
    Missing,
    Present { bytes: Vec<u8>, token: String },
}

#[derive(Debug, Clone, Default)]
struct ServiceMetrics {
    publish_success_total: u64,
    publish_failure_total: u64,
    published_bytes_total: u64,
    last_publish_timestamp_seconds: u64,
    backlog: u64,
    head_age_seconds: u64,
    ipfs_pin_lag_seconds: u64,
    ipns_update_success_total: u64,
    ipns_update_failure_total: u64,
    last_ipns_update_timestamp_seconds: u64,
    validation_failure_total: u64,
    mirror_drift: u64,
}

#[derive(Debug, Clone, Default)]
struct ApiSnapshot {
    live: bool,
    ready: bool,
    last_error: Option<String>,
    mirror: Option<JsonValue>,
    checkpoint: Option<CheckpointBodyV1>,
    metrics: ServiceMetrics,
}

#[derive(Clone)]
struct ApiState(Arc<RwLock<ApiSnapshot>>);

struct Service {
    config: RuntimeConfig,
    checkpoint_store: OpaqueCheckpointStore,
    checkpoint_revision: Option<[u8; 32]>,
    checkpoint_generation_floor: u64,
    checkpoint: Option<CheckpointBodyV1>,
    intent_revision: Option<[u8; 32]>,
    intent_generation_floor: u64,
    intent: Option<PublishIntentBodyV1>,
    ipfs: PinnedEndpoint,
    head_mode: HeadMode,
    api: ApiState,
    state_lock: RetainedFile,
}

/// Run the supervised Governance DAG publisher using injected runtime providers.
///
/// The config contains only public endpoint policy, expected identities, and
/// opaque provider handles. The supplied providers must match those handles;
/// missing or mismatched dependencies fail before listener or network startup.
///
/// # Errors
///
/// Returns a fail-closed error for invalid configuration/source/state,
/// unavailable providers, CAS conflicts, publication failures, or listener
/// failures.
pub async fn run_governance_dag_service(
    config_path: impl AsRef<Path>,
    once: bool,
    providers: GovernanceDagServiceRuntimeProviders,
) -> Result<(), GovernanceDagServiceError> {
    let view = load_service_config(config_path.as_ref())?;
    run_governance_dag_service_from_view(view, once, providers).await
}

/// Run the supervised Governance DAG publisher through a deployment registry.
///
/// The registry receives only validated stable provider handles. The packaged
/// launcher passes `None` when no supported deployment registry was linked and
/// therefore fails with a typed error before service state is opened.
///
/// # Errors
///
/// Returns [`GovernanceDagServiceLauncherError::MissingRuntimeProviderRegistry`]
/// when no registry was injected, a redacted typed registry error when provider
/// construction fails, or the underlying fail-closed service startup error.
pub async fn run_governance_dag_service_with_runtime_registry(
    config_path: impl AsRef<Path>,
    once: bool,
    registry: Option<Arc<dyn GovernanceDagServiceRuntimeProviderRegistryV1>>,
) -> Result<(), GovernanceDagServiceLauncherError> {
    let view = load_service_config(config_path.as_ref())?;
    let providers = resolve_runtime_registry_providers(&view, registry)?;
    run_governance_dag_service_from_view(view, once, providers).await?;
    Ok(())
}

/// Qualify every runtime-only provider against one resolved service view.
///
/// This performs the same exact handle/revision/policy checks as service
/// construction without opening filesystem state, resolving endpoints, or
/// starting a listener. Embedding launchers use it before starting any node
/// subsystem so missing, substituted, stale, or test-marked adapters fail the
/// launch rather than a later background task.
///
/// # Errors
///
/// Returns a fail-closed configuration error when a required provider is
/// missing, its public identity differs from configuration, its qualification
/// is unavailable or stale, or an unexpected signed-head provider is supplied
/// in IPNS mode.
pub fn validate_governance_dag_service_runtime_providers(
    view: &SorafsGovernanceDagServiceView,
    providers: &GovernanceDagServiceRuntimeProviders,
) -> Result<(), GovernanceDagServiceError> {
    let bindings = runtime_provider_bindings(view)?;
    let checkpoint_store = OpaqueCheckpointStore::try_new(
        bindings.checkpoint_store_handle(),
        bindings.checkpoint_store_qualification(),
        providers.checkpoint_store.clone().ok_or_else(|| {
            GovernanceDagServiceError::Config(
                "sealed checkpoint store is enabled but no runtime provider was injected"
                    .to_owned(),
            )
        })?,
    )?;
    OpaqueAuthenticator::try_new(
        bindings.ipfs_authenticator_handle(),
        bindings.ipfs_authenticator_qualification(),
        validate_request_auth_policy(
            bindings.ipfs_request_auth_public_key(),
            bindings.request_auth_max_envelope_lifetime_secs(),
            bindings.request_auth_max_future_skew_secs(),
            "IPFS authenticator",
        )?,
        providers.ipfs_authenticator.clone().ok_or_else(|| {
            GovernanceDagServiceError::Config(
                "IPFS authentication is enabled but no runtime provider was injected".to_owned(),
            )
        })?,
        GovernanceDagAuthenticationScope::Ipfs,
        checkpoint_store.clone(),
        "IPFS authenticator",
    )?;
    match (
        bindings.head_authenticator_handle(),
        bindings.head_authenticator_qualification(),
        bindings.head_request_auth_public_key(),
        providers.head_authenticator.clone(),
    ) {
        (Some(handle), Some(qualification), Some(public_key), Some(provider)) => {
            OpaqueAuthenticator::try_new(
                handle,
                qualification,
                validate_request_auth_policy(
                    public_key,
                    bindings.request_auth_max_envelope_lifetime_secs(),
                    bindings.request_auth_max_future_skew_secs(),
                    "signed-head authenticator",
                )?,
                provider,
                GovernanceDagAuthenticationScope::SignedHead,
                checkpoint_store.clone(),
                "signed-head authenticator",
            )?;
        }
        (Some(_), Some(_), Some(_), None) => {
            return Err(GovernanceDagServiceError::Config(
                "signed-head authentication is enabled but no runtime provider was injected"
                    .to_owned(),
            ));
        }
        (None, None, None, None) => {}
        (None, None, None, Some(_)) => {
            return Err(GovernanceDagServiceError::Config(
                "signed-head authenticator provider must be absent in IPNS mode".to_owned(),
            ));
        }
        _ => {
            return Err(GovernanceDagServiceError::Config(
                "signed-head authenticator binding is incomplete".to_owned(),
            ));
        }
    }
    Ok(())
}

fn resolve_runtime_registry_providers(
    view: &SorafsGovernanceDagServiceView,
    registry: Option<Arc<dyn GovernanceDagServiceRuntimeProviderRegistryV1>>,
) -> Result<GovernanceDagServiceRuntimeProviders, GovernanceDagServiceLauncherError> {
    let bindings = runtime_provider_bindings(view)?;
    let registry =
        registry.ok_or(GovernanceDagServiceLauncherError::MissingRuntimeProviderRegistry)?;
    Ok(registry.resolve(&bindings)?)
}

fn runtime_provider_bindings(
    view: &SorafsGovernanceDagServiceView,
) -> Result<GovernanceDagServiceRuntimeProviderBindingsV1, GovernanceDagServiceError> {
    let service = &view.service;
    if !service.enabled {
        return Err(GovernanceDagServiceError::Config(
            "sorafs.storage.governance_dag_service.enabled must be true".to_owned(),
        ));
    }
    let ipfs_authenticator_handle = validate_runtime_handle(
        service
            .ipfs_authenticator_handle
            .as_deref()
            .ok_or_else(|| {
                GovernanceDagServiceError::Config("IPFS authenticator handle is missing".to_owned())
            })?,
        "IPFS authenticator",
    )?;
    let ipfs_authenticator_qualification = configured_provider_qualification(
        service.ipfs_authenticator_revision,
        service.ipfs_authenticator_policy_digest,
        "IPFS authenticator",
    )?;
    let ipfs_request_auth_public_key = service.ipfs_request_auth_public_key.ok_or_else(|| {
        GovernanceDagServiceError::Config("IPFS request-auth public key is missing".to_owned())
    })?;
    validate_request_auth_policy(
        ipfs_request_auth_public_key,
        service.request_auth_max_envelope_lifetime_secs,
        service.request_auth_max_future_skew_secs,
        "IPFS authenticator",
    )?;
    let checkpoint_store_handle = validate_runtime_handle(
        service.checkpoint_store_handle.as_deref().ok_or_else(|| {
            GovernanceDagServiceError::Config("checkpoint store handle is missing".to_owned())
        })?,
        "sealed checkpoint store",
    )?;
    let checkpoint_store_qualification = configured_provider_qualification(
        service.checkpoint_store_revision,
        service.checkpoint_store_policy_digest,
        "sealed checkpoint store",
    )?;
    let (head_authenticator_handle, head_authenticator_qualification, head_request_auth_public_key) =
        match service.head_mode.as_str() {
            "signed_http" => {
                let public_key = service.head_request_auth_public_key.ok_or_else(|| {
                    GovernanceDagServiceError::Config(
                        "signed-head request-auth public key is missing".to_owned(),
                    )
                })?;
                validate_request_auth_policy(
                    public_key,
                    service.request_auth_max_envelope_lifetime_secs,
                    service.request_auth_max_future_skew_secs,
                    "signed-head authenticator",
                )?;
                (
                    Some(validate_runtime_handle(
                        service
                            .head_authenticator_handle
                            .as_deref()
                            .ok_or_else(|| {
                                GovernanceDagServiceError::Config(
                                    "signed-head authenticator handle is missing".to_owned(),
                                )
                            })?,
                        "signed-head authenticator",
                    )?),
                    Some(configured_provider_qualification(
                        service.head_authenticator_revision,
                        service.head_authenticator_policy_digest,
                        "signed-head authenticator",
                    )?),
                    Some(public_key),
                )
            }
            "ipns" => {
                if service.head_authenticator_handle.is_some()
                    || service.head_authenticator_revision.is_some()
                    || service.head_authenticator_policy_digest.is_some()
                    || service.head_request_auth_public_key.is_some()
                {
                    return Err(GovernanceDagServiceError::Config(
                        "signed-head authenticator binding must be absent in IPNS mode".to_owned(),
                    ));
                }
                (None, None, None)
            }
            _ => {
                return Err(GovernanceDagServiceError::Config(
                    "head_mode must be signed_http or ipns".to_owned(),
                ));
            }
        };
    Ok(GovernanceDagServiceRuntimeProviderBindingsV1 {
        ipfs_authenticator_handle,
        ipfs_authenticator_qualification,
        ipfs_request_auth_public_key,
        head_authenticator_handle,
        head_authenticator_qualification,
        head_request_auth_public_key,
        request_auth_max_body_bytes: service.max_request_bytes.0,
        request_auth_max_envelope_lifetime_secs: service.request_auth_max_envelope_lifetime_secs,
        request_auth_max_future_skew_secs: service.request_auth_max_future_skew_secs,
        checkpoint_store_handle,
        checkpoint_store_qualification,
    })
}

fn configured_provider_qualification(
    revision: Option<u64>,
    policy_digest: Option<[u8; 32]>,
    label: &'static str,
) -> Result<GovernanceDagRuntimeProviderQualificationV1, GovernanceDagServiceError> {
    let qualification = GovernanceDagRuntimeProviderQualificationV1::new(
        revision.ok_or_else(|| {
            GovernanceDagServiceError::Config(format!("{label} revision is missing"))
        })?,
        policy_digest.ok_or_else(|| {
            GovernanceDagServiceError::Config(format!("{label} policy digest is missing"))
        })?,
    );
    if !qualification.is_valid() {
        return Err(GovernanceDagServiceError::Config(format!(
            "{label} configured policy qualification is invalid"
        )));
    }
    Ok(qualification)
}

/// Run the supervised publisher from an already validated standalone view.
///
/// Embedding launchers use this entrypoint so they do not need to re-read a
/// configuration file that may also contain validator-only settings. Runtime
/// providers are requalified during service construction and around every
/// authenticated or sealed-store operation.
///
/// # Errors
///
/// Returns a fail-closed error for provider qualification, source/state
/// validation, endpoint pinning, publication/readback, public-head continuity,
/// or listener failures.
pub async fn run_governance_dag_service_from_view(
    view: SorafsGovernanceDagServiceView,
    once: bool,
    providers: GovernanceDagServiceRuntimeProviders,
) -> Result<(), GovernanceDagServiceError> {
    if once {
        let mut service = Service::from_view(view, providers).await?;
        service.reconcile_once().await?;
        return Ok(());
    }
    prepare_governance_dag_service_from_view(view, providers)
        .await?
        .run()
        .await
}

/// Prepared continuous Governance DAG service owned by a supervisor.
///
/// Construction completes provider qualification, source/state validation,
/// endpoint pinning, sealed-state load, and listener binding. A launcher may
/// therefore finish preparation before reporting successful startup.
pub struct GovernanceDagServiceRunner {
    service: Service,
    listener: TcpListener,
}

impl GovernanceDagServiceRunner {
    /// Reconcile continuously until the listener exits or an operating-system
    /// shutdown signal is received.
    ///
    /// # Errors
    ///
    /// Returns a fail-closed publication, reconciliation, or listener error.
    pub async fn run(self) -> Result<(), GovernanceDagServiceError> {
        self.run_until(shutdown_signal()).await
    }

    /// Reconcile continuously until the listener exits or the embedding
    /// supervisor requests shutdown.
    ///
    /// Standalone launchers should use [`Self::run`]. Embedded launchers pass
    /// their existing supervisor signal here so the service does not install a
    /// competing operating-system signal consumer and can drain its listener
    /// gracefully during programmatic shutdown.
    ///
    /// # Errors
    ///
    /// Returns a fail-closed publication, reconciliation, or listener error.
    pub async fn run_until<F>(mut self, shutdown: F) -> Result<(), GovernanceDagServiceError>
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let router = service_router(self.service.api.clone());
        let api = self.service.api.clone();
        api.0.write().await.live = true;
        let server = axum::serve(self.listener, router.into_make_service())
            .with_graceful_shutdown(shutdown)
            .into_future();
        tokio::pin!(server);

        let mut interval = time::interval(self.service.config.poll_interval);
        interval.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                result = &mut server => {
                    return result.map_err(|err| GovernanceDagServiceError::Listener(err.to_string()));
                }
                _ = interval.tick() => {
                    if let Err(err) = self.service.reconcile_once().await {
                        let mut state = self.service.api.0.write().await;
                        state.ready = false;
                        state.last_error = Some(err.to_string());
                        state.metrics.publish_failure_total = state.metrics.publish_failure_total.saturating_add(1);
                        state.metrics.validation_failure_total = state.metrics.validation_failure_total.saturating_add(1);
                        if matches!(&self.service.head_mode, HeadMode::Ipns { .. }) {
                            state.metrics.ipns_update_failure_total = state.metrics.ipns_update_failure_total.saturating_add(1);
                        }
                        eprintln!("governance DAG reconciliation failed; readiness withdrawn: {err}");
                    }
                }
            }
        }
    }
}

/// Prepare a continuous Governance DAG service from a resolved view.
///
/// The returned runner has already qualified all providers, opened and
/// reconciled sealed local state, pinned endpoint addresses, and bound its
/// loopback status listener. It has not yet attempted publication.
///
/// # Errors
///
/// Returns a fail-closed provider, source/state, endpoint, or listener error.
pub async fn prepare_governance_dag_service_from_view(
    view: SorafsGovernanceDagServiceView,
    providers: GovernanceDagServiceRuntimeProviders,
) -> Result<GovernanceDagServiceRunner, GovernanceDagServiceError> {
    let mut service = Service::from_view(view, providers).await?;
    service.validate_initial_state().await?;
    let listener = TcpListener::bind(service.config.listen_addr)
        .await
        .map_err(|err| GovernanceDagServiceError::Listener(err.to_string()))?;
    Ok(GovernanceDagServiceRunner { service, listener })
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut signal) = signal(SignalKind::terminate()) {
            signal.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}

fn load_service_config(
    path: &Path,
) -> Result<SorafsGovernanceDagServiceView, GovernanceDagServiceError> {
    let bytes = read_unrooted_regular_file(path, CONFIG_MAX_BYTES, false)?;
    let text = std::str::from_utf8(&bytes).map_err(|_| {
        GovernanceDagServiceError::Config("configuration file is not UTF-8".to_owned())
    })?;
    let table = text.parse().map_err(|err| {
        GovernanceDagServiceError::Config(format!("configuration TOML is invalid: {err}"))
    })?;
    SorafsGovernanceDagServiceView::from_toml_source(TomlSource::new(path.to_owned(), table))
        .map_err(|err| GovernanceDagServiceError::Config(err.to_string()))
}

impl Service {
    async fn from_view(
        view: SorafsGovernanceDagServiceView,
        providers: GovernanceDagServiceRuntimeProviders,
    ) -> Result<Self, GovernanceDagServiceError> {
        let SorafsGovernanceDagServiceView {
            source_dir,
            producer_publisher_peer_id,
            producer_signer_handle,
            producer_signer_revision,
            producer_signer_policy_digest,
            producer_publisher_public_key_hex,
            service,
        } = view;
        if !service.enabled {
            return Err(GovernanceDagServiceError::Config(
                "sorafs.storage.governance_dag_service.enabled must be true".to_owned(),
            ));
        }
        let canonical_block_max = u64::try_from(GOVERNANCE_DAG_BLOCK_MAX_CANONICAL_BYTES_V1)
            .map_err(|_| {
                GovernanceDagServiceError::Config(
                    "canonical Governance DAG block ceiling exceeds host limits".to_owned(),
                )
            })?;
        if service.max_request_bytes.0 < canonical_block_max {
            return Err(GovernanceDagServiceError::Config(format!(
                "max_request_bytes must be at least the canonical Governance DAG block ceiling of {canonical_block_max} bytes"
            )));
        }
        let listen_addr = service.listen_addr.parse::<SocketAddr>().map_err(|_| {
            GovernanceDagServiceError::Config("listen_addr is not a socket address".to_owned())
        })?;
        if !listen_addr.ip().is_loopback() {
            return Err(GovernanceDagServiceError::Config(
                "the Governance DAG status listener must bind a loopback address".to_owned(),
            ));
        }
        let expected_public_key = decode_strong_ed25519_public_key_hex(
            service.publisher_public_key_hex.as_deref().ok_or_else(|| {
                GovernanceDagServiceError::Config("publisher public key is missing".to_owned())
            })?,
            "publisher public key",
        )?;
        let expected_producer_public_key = decode_strong_ed25519_public_key_hex(
            producer_publisher_public_key_hex
                .as_deref()
                .ok_or_else(|| {
                    GovernanceDagServiceError::Config(
                        "local Governance DAG producer public key is missing".to_owned(),
                    )
                })?,
            "local Governance DAG producer public key",
        )?;
        if expected_producer_public_key != expected_public_key {
            return Err(GovernanceDagServiceError::Config(
                "public service key does not match the signed local producer key".to_owned(),
            ));
        }
        let expected_producer_signer_handle = validate_runtime_handle(
            producer_signer_handle.as_deref().ok_or_else(|| {
                GovernanceDagServiceError::Config(
                    "local Governance DAG producer signer handle is missing".to_owned(),
                )
            })?,
            "local Governance DAG producer signer",
        )?;
        let expected_producer_signer_qualification = configured_provider_qualification(
            producer_signer_revision,
            producer_signer_policy_digest,
            "local Governance DAG producer signer",
        )?;
        let expected_publisher_peer_id = producer_publisher_peer_id
            .ok_or_else(|| {
                GovernanceDagServiceError::Config(
                    "local Governance DAG producer peer id is missing".to_owned(),
                )
            })?
            .into_bytes();
        if expected_publisher_peer_id.is_empty()
            || expected_publisher_peer_id.len() > GOVERNANCE_DAG_PUBLISHER_PEER_ID_MAX_BYTES_V1
            || !expected_publisher_peer_id
                .iter()
                .all(|byte| byte.is_ascii_graphic())
        {
            return Err(GovernanceDagServiceError::Config(
                "local Governance DAG producer peer id is invalid".to_owned(),
            ));
        }
        let source_dir_path = source_dir.ok_or_else(|| {
            GovernanceDagServiceError::Config("governance_dag_dir is missing".to_owned())
        })?;
        let ipfs_url = service.ipfs_api_url.clone().ok_or_else(|| {
            GovernanceDagServiceError::Config("IPFS API URL is missing".to_owned())
        })?;
        let GovernanceDagServiceRuntimeProviders {
            ipfs_authenticator,
            head_authenticator,
            checkpoint_store,
        } = providers;
        let checkpoint_store_handle =
            service.checkpoint_store_handle.as_deref().ok_or_else(|| {
                GovernanceDagServiceError::Config("checkpoint store handle is missing".to_owned())
            })?;
        let checkpoint_store_qualification = configured_provider_qualification(
            service.checkpoint_store_revision,
            service.checkpoint_store_policy_digest,
            "sealed checkpoint store",
        )?;
        let checkpoint_store = OpaqueCheckpointStore::try_new(
            checkpoint_store_handle,
            checkpoint_store_qualification,
            checkpoint_store.ok_or_else(|| {
                GovernanceDagServiceError::Config(
                    "sealed checkpoint store is enabled but no runtime provider was injected"
                        .to_owned(),
                )
            })?,
        )?;

        let ipfs_authenticator_handle =
            service
                .ipfs_authenticator_handle
                .as_deref()
                .ok_or_else(|| {
                    GovernanceDagServiceError::Config(
                        "IPFS authenticator handle is missing".to_owned(),
                    )
                })?;
        let ipfs_authenticator_qualification = configured_provider_qualification(
            service.ipfs_authenticator_revision,
            service.ipfs_authenticator_policy_digest,
            "IPFS authenticator",
        )?;
        let ipfs_authenticator = OpaqueAuthenticator::try_new(
            ipfs_authenticator_handle,
            ipfs_authenticator_qualification,
            validate_request_auth_policy(
                service.ipfs_request_auth_public_key.ok_or_else(|| {
                    GovernanceDagServiceError::Config(
                        "IPFS request-auth public key is missing".to_owned(),
                    )
                })?,
                service.request_auth_max_envelope_lifetime_secs,
                service.request_auth_max_future_skew_secs,
                "IPFS authenticator",
            )?,
            ipfs_authenticator.ok_or_else(|| {
                GovernanceDagServiceError::Config(
                    "IPFS authentication is enabled but no runtime provider was injected"
                        .to_owned(),
                )
            })?,
            GovernanceDagAuthenticationScope::Ipfs,
            checkpoint_store.clone(),
            "IPFS authenticator",
        )?;
        enum QualifiedHeadMode {
            SignedHttp {
                url: String,
                authenticator: OpaqueAuthenticator,
            },
            Ipns {
                name: String,
                key_name: String,
            },
        }
        let qualified_head_mode = match service.head_mode.as_str() {
            "signed_http" => {
                let handle = service
                    .head_authenticator_handle
                    .as_deref()
                    .ok_or_else(|| {
                        GovernanceDagServiceError::Config(
                            "signed-head authenticator handle is missing".to_owned(),
                        )
                    })?;
                let qualification = configured_provider_qualification(
                    service.head_authenticator_revision,
                    service.head_authenticator_policy_digest,
                    "signed-head authenticator",
                )?;
                let authenticator = OpaqueAuthenticator::try_new(
                    handle,
                    qualification,
                    validate_request_auth_policy(
                        service.head_request_auth_public_key.ok_or_else(|| {
                            GovernanceDagServiceError::Config(
                                "signed-head request-auth public key is missing".to_owned(),
                            )
                        })?,
                        service.request_auth_max_envelope_lifetime_secs,
                        service.request_auth_max_future_skew_secs,
                        "signed-head authenticator",
                    )?,
                    head_authenticator.ok_or_else(|| {
                        GovernanceDagServiceError::Config(
                            "signed-head authentication is enabled but no runtime provider was injected"
                                .to_owned(),
                        )
                    })?,
                    GovernanceDagAuthenticationScope::SignedHead,
                    checkpoint_store.clone(),
                    "signed-head authenticator",
                )?;
                let url = service.signed_head_url.clone().ok_or_else(|| {
                    GovernanceDagServiceError::Config("signed head URL is missing".to_owned())
                })?;
                QualifiedHeadMode::SignedHttp { url, authenticator }
            }
            "ipns" => {
                if service.head_authenticator_handle.is_some()
                    || service.head_authenticator_revision.is_some()
                    || service.head_authenticator_policy_digest.is_some()
                    || service.head_request_auth_public_key.is_some()
                    || head_authenticator.is_some()
                {
                    return Err(GovernanceDagServiceError::Config(
                        "signed-head authenticator binding must be absent in IPNS mode".to_owned(),
                    ));
                }
                QualifiedHeadMode::Ipns {
                    name: validate_public_token(
                        service.ipns_name.as_deref().ok_or_else(|| {
                            GovernanceDagServiceError::Config("IPNS name is missing".to_owned())
                        })?,
                        "IPNS name",
                    )?,
                    key_name: validate_public_token(
                        service.ipns_key_name.as_deref().ok_or_else(|| {
                            GovernanceDagServiceError::Config("IPNS key name is missing".to_owned())
                        })?,
                        "IPNS key name",
                    )?,
                }
            }
            _ => {
                return Err(GovernanceDagServiceError::Config(
                    "head_mode must be signed_http or ipns".to_owned(),
                ));
            }
        };

        // Provider qualification above is deliberately complete before any
        // mutable directory, lock, sealed checkpoint, or publication endpoint
        // is opened.
        let (source_dir, source_root_guard) = secure_existing_directory(&source_dir_path, false)?;
        let (_, state_root_guard) = secure_state_directory(
            &service
                .state_dir
                .clone()
                .unwrap_or_else(|| source_dir.join("governance-dag-service")),
        )?;
        state_root_guard.revalidate().map_err(|err| {
            GovernanceDagServiceError::Filesystem(format!(
                "state root identity changed before lock acquisition: {err}"
            ))
        })?;
        let state_lock = acquire_service_lock(&state_root_guard)?;
        state_root_guard.revalidate().map_err(|err| {
            GovernanceDagServiceError::Filesystem(format!(
                "state root identity changed during lock acquisition: {err}"
            ))
        })?;
        let runtime_config = RuntimeConfig {
            source_dir,
            source_root_guard,
            state_root_guard,
            listen_addr,
            poll_interval: service.poll_interval,
            max_response_bytes: service.max_response_bytes.0,
            max_request_bytes: service.max_request_bytes.0,
            mirror_max_entries: service.mirror_max_entries,
            mirror_max_bytes: service.mirror_max_bytes.0,
            max_head_age_secs: service.max_head_age_secs,
            max_future_skew_secs: service.max_future_skew_secs,
            allow_head_bootstrap: service.allow_head_bootstrap,
            expected_producer_signer_handle,
            expected_producer_signer_qualification,
            expected_publisher_peer_id,
            expected_public_key,
        };
        let (checkpoint, checkpoint_revision) = load_checkpoint(&checkpoint_store)?;
        let (intent, intent_revision) = load_publish_intent(&checkpoint_store)?;
        let ipfs = build_pinned_endpoint(
            &ipfs_url,
            ipfs_authenticator,
            GovernanceDagAuthenticationScope::Ipfs,
            &service,
            true,
        )
        .await?;
        let head_mode = match qualified_head_mode {
            QualifiedHeadMode::SignedHttp { url, authenticator } => HeadMode::SignedHttp(Box::new(
                build_pinned_endpoint(
                    &url,
                    authenticator,
                    GovernanceDagAuthenticationScope::SignedHead,
                    &service,
                    false,
                )
                .await?,
            )),
            QualifiedHeadMode::Ipns { name, key_name } => HeadMode::Ipns { name, key_name },
        };
        let checkpoint_generation_floor = checkpoint
            .as_ref()
            .map_or(0, |checkpoint| checkpoint.generation);
        let intent_generation_floor = intent.as_ref().map_or(0, |intent| intent.generation);
        let api = ApiState(Arc::new(RwLock::new(ApiSnapshot::default())));
        Ok(Self {
            config: runtime_config,
            checkpoint_store,
            checkpoint_revision,
            checkpoint_generation_floor,
            checkpoint,
            intent_revision,
            intent_generation_floor,
            intent,
            ipfs,
            head_mode,
            api,
            state_lock,
        })
    }
}

fn secure_existing_directory(
    path: &Path,
    secret: bool,
) -> Result<(PathBuf, GovernanceFilesystemRootGuard), GovernanceDagServiceError> {
    let metadata = fs::symlink_metadata(path).map_err(|err| {
        GovernanceDagServiceError::Filesystem(format!("cannot inspect `{}`: {err}", path.display()))
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(GovernanceDagServiceError::Filesystem(format!(
            "`{}` must be a real directory",
            path.display()
        )));
    }
    #[cfg(unix)]
    if secret
        && (metadata.uid() != unsafe { geteuid() } || metadata.permissions().mode() & 0o077 != 0)
    {
        return Err(GovernanceDagServiceError::Filesystem(format!(
            "state directory `{}` must be owned by the service user and mode 0700 or stricter",
            path.display()
        )));
    }
    let guard = if secret {
        GovernanceFilesystemRootGuard::capture_writer(path)
    } else {
        GovernanceFilesystemRootGuard::capture_source(path)
    }
    .map_err(|err| {
        GovernanceDagServiceError::Filesystem(format!(
            "cannot fence filesystem root `{}`: {err}",
            path.display()
        ))
    })?;
    let canonical = guard.root().to_path_buf();
    Ok((canonical, guard))
}

fn secure_state_directory(
    path: &Path,
) -> Result<(PathBuf, GovernanceFilesystemRootGuard), GovernanceDagServiceError> {
    let absolute_path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|error| {
                GovernanceDagServiceError::Filesystem(format!(
                    "cannot resolve current directory for state root: {error}"
                ))
            })?
            .join(path)
    };
    let path = absolute_path.as_path();
    if fs::symlink_metadata(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound) {
        let mut ancestor = path.parent().ok_or_else(|| {
            GovernanceDagServiceError::Filesystem(format!(
                "state directory `{}` has no parent",
                path.display()
            ))
        })?;
        loop {
            match fs::symlink_metadata(ancestor) {
                Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => break,
                Ok(_) => {
                    return Err(GovernanceDagServiceError::Filesystem(format!(
                        "state ancestor `{}` must be a real directory",
                        ancestor.display()
                    )));
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    ancestor = ancestor.parent().ok_or_else(|| {
                        GovernanceDagServiceError::Filesystem(format!(
                            "state directory `{}` has no existing ancestor",
                            path.display()
                        ))
                    })?;
                }
                Err(error) => {
                    return Err(GovernanceDagServiceError::Filesystem(format!(
                        "cannot inspect state ancestor `{}`: {error}",
                        ancestor.display()
                    )));
                }
            }
        }
        let relative = path.strip_prefix(ancestor).map_err(|_| {
            GovernanceDagServiceError::Filesystem(format!(
                "state directory `{}` escaped its retained ancestor",
                path.display()
            ))
        })?;
        let ancestor_guard =
            GovernanceFilesystemRootGuard::capture_writer(ancestor).map_err(|error| {
                GovernanceDagServiceError::Filesystem(format!(
                    "cannot retain writable state ancestor `{}`: {error}",
                    ancestor.display()
                ))
            })?;
        let mut directory = ancestor_guard.rooted_directory().clone();
        for component in relative.components() {
            let Component::Normal(name) = component else {
                return Err(GovernanceDagServiceError::Filesystem(format!(
                    "state directory `{}` contains a non-canonical component",
                    path.display()
                )));
            };
            directory = directory.open_or_create_directory(name).map_err(|error| {
                GovernanceDagServiceError::Filesystem(format!(
                    "cannot create rooted state directory `{}`: {error}",
                    path.display()
                ))
            })?;
        }
        directory.sync_all().map_err(|error| {
            GovernanceDagServiceError::Filesystem(format!(
                "cannot durably create state directory `{}`: {error}",
                path.display()
            ))
        })?;
        ancestor_guard.revalidate().map_err(|error| {
            GovernanceDagServiceError::Filesystem(format!(
                "state ancestor changed while creating `{}`: {error}",
                path.display()
            ))
        })?;
    }
    secure_existing_directory(path, true)
}

fn read_unrooted_regular_file(
    path: &Path,
    max_bytes: u64,
    secret: bool,
) -> Result<Vec<u8>, GovernanceDagServiceError> {
    let before = fs::symlink_metadata(path).map_err(|err| {
        GovernanceDagServiceError::Filesystem(format!("cannot inspect `{}`: {err}", path.display()))
    })?;
    validate_regular_metadata(path, &before, max_bytes, secret)?;
    let mut options = OpenOptions::new();
    options.read(true);
    set_no_follow_flag(&mut options);
    let mut file = options.open(path).map_err(|err| {
        GovernanceDagServiceError::Filesystem(format!("cannot open `{}`: {err}", path.display()))
    })?;
    let opened = file.metadata().map_err(|err| {
        GovernanceDagServiceError::Filesystem(format!(
            "cannot inspect open `{}`: {err}",
            path.display()
        ))
    })?;
    validate_regular_metadata(path, &opened, max_bytes, secret)?;
    if !same_file(&before, &opened) {
        return Err(GovernanceDagServiceError::Filesystem(format!(
            "`{}` changed while being opened",
            path.display()
        )));
    }
    let capacity = usize::try_from(opened.len()).map_err(|_| {
        GovernanceDagServiceError::Filesystem(format!(
            "`{}` exceeds host size limits",
            path.display()
        ))
    })?;
    let mut bytes = Vec::with_capacity(capacity);
    Read::by_ref(&mut file)
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|err| {
            GovernanceDagServiceError::Filesystem(format!(
                "cannot read `{}`: {err}",
                path.display()
            ))
        })?;
    if bytes.len() as u64 > max_bytes || bytes.len() as u64 != opened.len() {
        return Err(GovernanceDagServiceError::Filesystem(format!(
            "`{}` grew, shrank, or exceeds its {} byte limit",
            path.display(),
            max_bytes
        )));
    }
    let after = fs::symlink_metadata(path).map_err(|err| {
        GovernanceDagServiceError::Filesystem(format!(
            "cannot re-inspect `{}`: {err}",
            path.display()
        ))
    })?;
    validate_regular_metadata(path, &after, max_bytes, secret)?;
    if !same_file(&opened, &after) || after.len() != opened.len() {
        return Err(GovernanceDagServiceError::Filesystem(format!(
            "`{}` changed while being read",
            path.display()
        )));
    }
    Ok(bytes)
}

fn rooted_byte_limit(max_bytes: u64, label: &str) -> Result<usize, GovernanceDagServiceError> {
    usize::try_from(max_bytes).map_err(|_| {
        GovernanceDagServiceError::Filesystem(format!(
            "{label} byte limit exceeds host address space"
        ))
    })
}

fn read_rooted_file(
    root_guard: &GovernanceFilesystemRootGuard,
    relative: &Path,
    max_bytes: u64,
    private: bool,
) -> Result<FileSnapshot, GovernanceDagServiceError> {
    root_guard.revalidate().map_err(|error| {
        GovernanceDagServiceError::Filesystem(format!(
            "root identity changed before reading `{}`: {error}",
            root_guard.root().join(relative).display()
        ))
    })?;
    let (parent, name) = root_guard
        .rooted_directory()
        .resolve_parent(relative, false)
        .map_err(|error| {
            GovernanceDagServiceError::Filesystem(format!(
                "cannot resolve rooted file `{}`: {error}",
                root_guard.root().join(relative).display()
            ))
        })?;
    let max_bytes = rooted_byte_limit(max_bytes, "rooted governance file")?;
    let snapshot = if private {
        parent.read_private_file(&name, max_bytes)
    } else {
        parent.read_file(&name, max_bytes)
    }
    .map_err(|error| {
        GovernanceDagServiceError::Filesystem(format!(
            "cannot read rooted file `{}`: {error}",
            root_guard.root().join(relative).display()
        ))
    })?;
    root_guard.revalidate().map_err(|error| {
        GovernanceDagServiceError::Filesystem(format!(
            "root identity changed after reading `{}`: {error}",
            root_guard.root().join(relative).display()
        ))
    })?;
    Ok(snapshot)
}

fn verify_rooted_file_binding(
    root_guard: &GovernanceFilesystemRootGuard,
    binding: &FileBinding,
) -> Result<(), GovernanceDagServiceError> {
    root_guard.revalidate().map_err(|error| {
        GovernanceDagServiceError::Filesystem(format!(
            "root identity changed before verifying a retained source file: {error}"
        ))
    })?;
    binding.verify().map_err(|error| {
        GovernanceDagServiceError::Filesystem(format!(
            "rooted source file was substituted during snapshot loading: {error}"
        ))
    })?;
    root_guard.revalidate().map_err(|error| {
        GovernanceDagServiceError::Filesystem(format!(
            "root identity changed after verifying a retained source file: {error}"
        ))
    })
}

fn validate_regular_metadata(
    path: &Path,
    metadata: &fs::Metadata,
    max_bytes: u64,
    secret: bool,
) -> Result<(), GovernanceDagServiceError> {
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(GovernanceDagServiceError::Filesystem(format!(
            "`{}` must be a regular file",
            path.display()
        )));
    }
    if metadata.len() > max_bytes {
        return Err(GovernanceDagServiceError::Filesystem(format!(
            "`{}` exceeds its {} byte limit",
            path.display(),
            max_bytes
        )));
    }
    #[cfg(unix)]
    {
        if metadata.nlink() != 1 {
            return Err(GovernanceDagServiceError::Filesystem(format!(
                "`{}` must have exactly one hard link",
                path.display()
            )));
        }
        if secret
            && (metadata.uid() != unsafe { geteuid() }
                || metadata.permissions().mode() & 0o077 != 0)
        {
            return Err(GovernanceDagServiceError::Filesystem(format!(
                "secret file `{}` must be owned by the service user and mode 0600 or stricter",
                path.display()
            )));
        }
    }
    Ok(())
}

#[cfg(unix)]
fn same_file(left: &fs::Metadata, right: &fs::Metadata) -> bool {
    left.dev() == right.dev() && left.ino() == right.ino()
}

#[cfg(not(unix))]
fn same_file(left: &fs::Metadata, right: &fs::Metadata) -> bool {
    left.len() == right.len()
}

fn acquire_service_lock(
    state_root_guard: &GovernanceFilesystemRootGuard,
) -> Result<RetainedFile, GovernanceDagServiceError> {
    state_root_guard.revalidate().map_err(|error| {
        GovernanceDagServiceError::Filesystem(format!(
            "state root changed before service lock acquisition: {error}"
        ))
    })?;
    let file = state_root_guard
        .rooted_directory()
        .open_or_create_private_file(OsStr::new(SERVICE_LOCK_FILE), 4096)
        .map_err(|error| {
            GovernanceDagServiceError::Filesystem(format!(
                "cannot open rooted service lock: {error}"
            ))
        })?;
    match file.handle().try_lock() {
        Ok(()) => {
            file.verify().map_err(|error| {
                GovernanceDagServiceError::Filesystem(format!(
                    "service lock binding changed during acquisition: {error}"
                ))
            })?;
            state_root_guard.revalidate().map_err(|error| {
                GovernanceDagServiceError::Filesystem(format!(
                    "state root changed during service lock acquisition: {error}"
                ))
            })?;
            Ok(file)
        }
        Err(fs::TryLockError::WouldBlock) => Err(GovernanceDagServiceError::Filesystem(
            "another Governance DAG service owns the configured state directory".to_owned(),
        )),
        Err(fs::TryLockError::Error(err)) => Err(GovernanceDagServiceError::Filesystem(format!(
            "cannot acquire Governance DAG service lock: {err}"
        ))),
    }
}

fn write_rooted_atomic_secret(
    state_root_guard: &GovernanceFilesystemRootGuard,
    relative: &Path,
    bytes: &[u8],
) -> Result<(), GovernanceDagServiceError> {
    if bytes.len() as u64 > MUTABLE_STATE_MAX_BYTES {
        return Err(GovernanceDagServiceError::Filesystem(format!(
            "durable state `{}` exceeds its byte bound",
            state_root_guard.root().join(relative).display()
        )));
    }
    state_root_guard.revalidate().map_err(|error| {
        GovernanceDagServiceError::Filesystem(format!(
            "state root changed before writing `{}`: {error}",
            state_root_guard.root().join(relative).display()
        ))
    })?;
    let (parent, name) = state_root_guard
        .rooted_directory()
        .resolve_parent(relative, false)
        .map_err(|error| {
            GovernanceDagServiceError::Filesystem(format!(
                "cannot resolve durable state `{}`: {error}",
                state_root_guard.root().join(relative).display()
            ))
        })?;
    let target_name = name.to_str().ok_or_else(|| {
        GovernanceDagServiceError::Filesystem(
            "durable state target name must be canonical UTF-8".to_owned(),
        )
    })?;
    parent
        .remove_atomic_temps_for(target_name)
        .map_err(|error| {
            GovernanceDagServiceError::Filesystem(format!(
                "cannot recover durable temporaries for `{}`: {error}",
                state_root_guard.root().join(relative).display()
            ))
        })?;
    let expected = parent
        .private_file_binding(
            &name,
            rooted_byte_limit(MUTABLE_STATE_MAX_BYTES, "durable state")?,
        )
        .map_err(|error| {
            GovernanceDagServiceError::Filesystem(format!(
                "cannot inspect durable predecessor `{}`: {error}",
                state_root_guard.root().join(relative).display()
            ))
        })?
        .map_or(ExpectedFile::Missing, ExpectedFile::Identity);
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temporary_name = OsString::from(format!(".{target_name}.tmp-{}-{counter}", process::id()));
    parent
        .atomic_write(&name, &temporary_name, bytes, expected)
        .map_err(|error| {
            GovernanceDagServiceError::Filesystem(format!(
                "cannot install rooted durable state `{}`: {error}",
                state_root_guard.root().join(relative).display()
            ))
        })?;
    let readback = parent
        .read_private_file(
            &name,
            rooted_byte_limit(MUTABLE_STATE_MAX_BYTES, "durable state")?,
        )
        .map_err(|error| {
            GovernanceDagServiceError::Filesystem(format!(
                "cannot read back durable state `{}`: {error}",
                state_root_guard.root().join(relative).display()
            ))
        })?;
    if readback.bytes() != bytes {
        return Err(GovernanceDagServiceError::Filesystem(format!(
            "durable state `{}` readback diverged",
            state_root_guard.root().join(relative).display()
        )));
    }
    state_root_guard.revalidate().map_err(|error| {
        GovernanceDagServiceError::Filesystem(format!(
            "state root changed after writing `{}`: {error}",
            state_root_guard.root().join(relative).display()
        ))
    })
}

#[cfg(unix)]
fn set_no_follow_flag(options: &mut OpenOptions) {
    options.custom_flags(platform_no_follow_flag());
}

#[cfg(not(unix))]
fn set_no_follow_flag(_options: &mut OpenOptions) {}

#[cfg(all(
    target_os = "android",
    not(any(
        target_arch = "aarch64",
        target_arch = "arm",
        target_arch = "riscv64",
        target_arch = "x86",
        target_arch = "x86_64"
    ))
))]
compile_error!(
    "Governance DAG service filesystem flags are not qualified for this Android architecture"
);

#[cfg(all(
    unix,
    not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))
))]
compile_error!("Governance DAG service filesystem flags are not qualified for this Unix target");

#[cfg(all(target_os = "android", target_arch = "riscv64"))]
fn platform_no_follow_flag() -> i32 {
    0x400000
}

#[cfg(all(
    target_os = "android",
    any(target_arch = "aarch64", target_arch = "arm")
))]
fn platform_no_follow_flag() -> i32 {
    0x8000
}

#[cfg(all(
    target_os = "android",
    any(target_arch = "x86", target_arch = "x86_64")
))]
fn platform_no_follow_flag() -> i32 {
    0x20000
}

#[cfg(all(
    target_os = "linux",
    any(
        target_arch = "aarch64",
        target_arch = "arm",
        target_arch = "m68k",
        target_arch = "powerpc",
        target_arch = "powerpc64"
    )
))]
fn platform_no_follow_flag() -> i32 {
    0x8000
}

#[cfg(all(
    target_os = "linux",
    not(any(
        target_arch = "aarch64",
        target_arch = "arm",
        target_arch = "m68k",
        target_arch = "powerpc",
        target_arch = "powerpc64"
    ))
))]
fn platform_no_follow_flag() -> i32 {
    0x20000
}

#[cfg(all(
    unix,
    not(any(target_os = "linux", target_os = "android")),
    any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    )
))]
fn platform_no_follow_flag() -> i32 {
    0x100
}

fn decode_fixed_hex<const N: usize>(
    value: &str,
    label: &str,
) -> Result<[u8; N], GovernanceDagServiceError> {
    if value.len() != N * 2
        || !value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(GovernanceDagServiceError::Config(format!(
            "{label} must be canonical lowercase {}-byte hex",
            N
        )));
    }
    let bytes = hex::decode(value)
        .map_err(|_| GovernanceDagServiceError::Config(format!("{label} is invalid hex")))?;
    let mut out = [0_u8; N];
    out.copy_from_slice(&bytes);
    Ok(out)
}

fn decode_strong_ed25519_public_key_hex(
    value: &str,
    label: &str,
) -> Result<[u8; 32], GovernanceDagServiceError> {
    let bytes = decode_fixed_hex::<32>(value, label)?;
    let public_key = PublicKey::from_bytes(Algorithm::Ed25519, &bytes).map_err(|_| {
        GovernanceDagServiceError::Config(format!(
            "{label} must be a canonical strong Ed25519 point"
        ))
    })?;
    let (algorithm, canonical_bytes) = public_key.try_to_bytes().map_err(|_| {
        GovernanceDagServiceError::Config(format!(
            "{label} must be a canonical strong Ed25519 point"
        ))
    })?;
    if algorithm != Algorithm::Ed25519 || canonical_bytes != bytes.as_slice() {
        return Err(GovernanceDagServiceError::Config(format!(
            "{label} must be a canonical strong Ed25519 point"
        )));
    }
    Ok(bytes)
}

fn validate_public_token(value: &str, label: &str) -> Result<String, GovernanceDagServiceError> {
    if value.is_empty()
        || value.len() > MAX_PUBLIC_TOKEN_BYTES
        || value.trim() != value
        || value.chars().any(char::is_control)
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':'))
    {
        return Err(GovernanceDagServiceError::Config(format!(
            "{label} is not canonical"
        )));
    }
    Ok(value.to_owned())
}

fn validate_runtime_handle(value: &str, label: &str) -> Result<String, GovernanceDagServiceError> {
    match validate_production_runtime_handle(value) {
        Ok(()) => Ok(value.to_owned()),
        Err(ProductionRuntimeHandleError::InvalidSyntax) => Err(GovernanceDagServiceError::Config(
            format!("{label} handle is not a canonical credential-free production runtime handle"),
        )),
        Err(ProductionRuntimeHandleError::TestMarked) => Err(GovernanceDagServiceError::Config(
            format!("{label} handle is test-marked and cannot qualify a production adapter"),
        )),
    }
}

fn current_unix_timestamp_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default()
}

const fn request_auth_replay_slot(
    scope: GovernanceDagAuthenticationScope,
) -> GovernanceDagSealedStateSlot {
    match scope {
        GovernanceDagAuthenticationScope::Ipfs => GovernanceDagSealedStateSlot::IpfsRequestReplay,
        GovernanceDagAuthenticationScope::SignedHead => {
            GovernanceDagSealedStateSlot::SignedHeadRequestReplay
        }
    }
}

fn decode_request_auth_replay_state(
    record: &GovernanceDagSealedStateRecord,
    slot: GovernanceDagSealedStateSlot,
    now_unix_secs: u64,
) -> Result<RequestAuthReplayStateV1, GovernanceDagServiceError> {
    let max_bytes = governance_dag_sealed_state_payload_max_bytes_v1(slot);
    if record.payload.len() > max_bytes {
        return Err(GovernanceDagServiceError::State(
            "sealed request-auth replay state exceeds its byte bound".to_owned(),
        ));
    }
    let state: RequestAuthReplayStateV1 = norito::decode_from_bytes_with_limits(
        &record.payload,
        request_auth_replay_decode_limits(max_bytes),
    )
    .map_err(|_| {
        GovernanceDagServiceError::State(
            "sealed request-auth replay state is not valid canonical Norito".to_owned(),
        )
    })?;
    let canonical = norito::to_bytes(&state).map_err(|_| {
        GovernanceDagServiceError::State(
            "sealed request-auth replay state could not be canonically encoded".to_owned(),
        )
    })?;
    if canonical != record.payload
        || state.version != REQUEST_AUTH_REPLAY_STATE_VERSION_V1
        || state.entries.len() > GOVERNANCE_DAG_REQUEST_AUTH_REPLAY_CACHE_CAPACITY_V1
    {
        return Err(GovernanceDagServiceError::State(
            "sealed request-auth replay state is noncanonical or out of bounds".to_owned(),
        ));
    }
    let maximum_live_expiry = now_unix_secs
        .saturating_add(GOVERNANCE_DAG_REQUEST_AUTH_MAX_FUTURE_SKEW_SECS_V1)
        .saturating_add(GOVERNANCE_DAG_REQUEST_AUTH_MAX_ENVELOPE_LIFETIME_SECS_V1);
    let mut previous_nonce = None;
    for entry in &state.entries {
        if entry.nonce.iter().all(|byte| *byte == 0)
            || entry.expires_at_unix_secs == 0
            || previous_nonce.is_some_and(|previous| previous >= entry.nonce)
            || (entry.expires_at_unix_secs > now_unix_secs
                && entry.expires_at_unix_secs > maximum_live_expiry)
        {
            return Err(GovernanceDagServiceError::State(
                "sealed request-auth replay state contains invalid entries".to_owned(),
            ));
        }
        previous_nonce = Some(entry.nonce);
    }
    Ok(state)
}

fn consume_sealed_request_auth_nonce(
    store: &OpaqueCheckpointStore,
    slot: GovernanceDagSealedStateSlot,
    nonce: [u8; 32],
    expires_at_unix_secs: u64,
    now_unix_secs: u64,
) -> Result<(), GovernanceDagServiceError> {
    if !matches!(
        slot,
        GovernanceDagSealedStateSlot::IpfsRequestReplay
            | GovernanceDagSealedStateSlot::SignedHeadRequestReplay
    ) {
        return Err(GovernanceDagServiceError::State(
            "request-auth replay state selected a non-replay sealed slot".to_owned(),
        ));
    }
    if nonce.iter().all(|byte| *byte == 0) {
        return Err(GovernanceDagServiceError::Network(
            GovernanceDagRequestAuthenticationErrorV1::MalformedEnvelope.to_string(),
        ));
    }
    let maximum_expiry = now_unix_secs
        .saturating_add(GOVERNANCE_DAG_REQUEST_AUTH_MAX_FUTURE_SKEW_SECS_V1)
        .saturating_add(GOVERNANCE_DAG_REQUEST_AUTH_MAX_ENVELOPE_LIFETIME_SECS_V1);
    if expires_at_unix_secs <= now_unix_secs || expires_at_unix_secs > maximum_expiry {
        return Err(GovernanceDagServiceError::Network(
            GovernanceDagRequestAuthenticationErrorV1::InvalidTiming.to_string(),
        ));
    }
    let loaded = load_sealed_record(store, slot)?;
    let (mut state, expected_revision, next_generation) = match loaded.as_ref() {
        Some(record) => (
            decode_request_auth_replay_state(record, slot, now_unix_secs)?,
            Some(record.revision),
            record.generation.checked_add(1).ok_or_else(|| {
                GovernanceDagServiceError::State(
                    "sealed request-auth replay generation is exhausted".to_owned(),
                )
            })?,
        ),
        None => (
            RequestAuthReplayStateV1 {
                version: REQUEST_AUTH_REPLAY_STATE_VERSION_V1,
                entries: Vec::new(),
            },
            None,
            1,
        ),
    };
    state
        .entries
        .retain(|entry| entry.expires_at_unix_secs > now_unix_secs);
    let insertion_index = match state
        .entries
        .binary_search_by_key(&nonce, |entry| entry.nonce)
    {
        Ok(_) => {
            return Err(GovernanceDagServiceError::Network(
                GovernanceDagRequestAuthenticationErrorV1::Replay.to_string(),
            ));
        }
        Err(index) => index,
    };
    if state.entries.len() >= GOVERNANCE_DAG_REQUEST_AUTH_REPLAY_CACHE_CAPACITY_V1 {
        return Err(GovernanceDagServiceError::Network(
            GovernanceDagRequestAuthenticationErrorV1::ReplayCacheFull.to_string(),
        ));
    }
    state.entries.insert(
        insertion_index,
        RequestAuthReplayEntryV1 {
            nonce,
            expires_at_unix_secs,
        },
    );
    let payload = norito::to_bytes(&state).map_err(|_| {
        GovernanceDagServiceError::State(
            "sealed request-auth replay state could not be canonically encoded".to_owned(),
        )
    })?;
    if payload.is_empty() || payload.len() > governance_dag_sealed_state_payload_max_bytes_v1(slot)
    {
        return Err(GovernanceDagServiceError::State(
            "sealed request-auth replay state exceeds its byte bound".to_owned(),
        ));
    }
    let next = GovernanceDagSealedStateRecord::new(slot, next_generation, payload);
    store.assert_identity()?;
    let result = store
        .provider
        .compare_and_swap(slot, expected_revision, next.clone());
    store.assert_identity()?;
    result.map_err(|_| {
        GovernanceDagServiceError::State(
            "sealed request-auth replay compare-and-swap failed".to_owned(),
        )
    })?;

    let observed = load_sealed_record(store, slot)?.ok_or_else(|| {
        GovernanceDagServiceError::State(
            "sealed request-auth replay state disappeared after compare-and-swap".to_owned(),
        )
    })?;
    let observed_state = decode_request_auth_replay_state(&observed, slot, now_unix_secs)?;
    let contains_exact_nonce = observed_state
        .entries
        .binary_search_by_key(&nonce, |entry| entry.nonce)
        .ok()
        .and_then(|index| observed_state.entries.get(index))
        .is_some_and(|entry| entry.expires_at_unix_secs == expires_at_unix_secs);
    if observed.generation < next.generation || !contains_exact_nonce {
        return Err(GovernanceDagServiceError::State(
            "sealed request-auth replay readback diverged".to_owned(),
        ));
    }
    Ok(())
}

fn blake3_array(bytes: &[u8]) -> [u8; 32] {
    *blake3::hash(bytes).as_bytes()
}

fn durable_decode_limits(max_bytes: u64) -> DecodeLimits {
    let max = usize::try_from(max_bytes).unwrap_or(usize::MAX);
    DecodeLimits::new(150_000, max, 1_000_000, max.saturating_mul(2), 128)
}

fn request_auth_replay_decode_limits(max_bytes: usize) -> DecodeLimits {
    DecodeLimits::new(
        GOVERNANCE_DAG_REQUEST_AUTH_REPLAY_CACHE_CAPACITY_V1,
        max_bytes,
        max_bytes.saturating_mul(8),
        max_bytes.saturating_mul(CANONICAL_DECODE_ALLOCATION_MULTIPLIER),
        128,
    )
}

fn load_checkpoint(
    store: &OpaqueCheckpointStore,
) -> Result<(Option<CheckpointBodyV1>, Option<[u8; 32]>), GovernanceDagServiceError> {
    let Some(record) = load_sealed_record(store, GovernanceDagSealedStateSlot::Checkpoint)? else {
        return Ok((None, None));
    };
    let body: CheckpointBodyV1 = norito::decode_from_bytes_with_limits(
        &record.payload,
        durable_decode_limits(MUTABLE_STATE_MAX_BYTES),
    )
    .map_err(|err| GovernanceDagServiceError::State(format!("checkpoint decode failed: {err}")))?;
    if norito::to_bytes(&body).map_err(|err| GovernanceDagServiceError::State(err.to_string()))?
        != record.payload
    {
        return Err(GovernanceDagServiceError::State(
            "checkpoint encoding is not canonical".to_owned(),
        ));
    }
    if body.version != CHECKPOINT_VERSION_V1 {
        return Err(GovernanceDagServiceError::State(
            "checkpoint version is unsupported".to_owned(),
        ));
    }
    if body.generation != record.generation {
        return Err(GovernanceDagServiceError::State(
            "checkpoint generation does not match its sealed monotonic record".to_owned(),
        ));
    }
    validate_checkpoint_body(&body)?;
    Ok((Some(body), Some(record.revision)))
}

fn save_checkpoint(
    store: &OpaqueCheckpointStore,
    expected_revision: Option<[u8; 32]>,
    body: &CheckpointBodyV1,
) -> Result<[u8; 32], GovernanceDagServiceError> {
    validate_checkpoint_body(body)?;
    let bytes = norito::to_bytes(body).map_err(|err| {
        GovernanceDagServiceError::State(format!("checkpoint encode failed: {err}"))
    })?;
    save_sealed_record(
        store,
        GovernanceDagSealedStateSlot::Checkpoint,
        expected_revision,
        body.generation,
        bytes,
        "checkpoint",
    )
}

fn validate_checkpoint_body(body: &CheckpointBodyV1) -> Result<(), GovernanceDagServiceError> {
    if body.version != CHECKPOINT_VERSION_V1
        || body.generation == 0
        || body.block_count == 0
        || body.head_block_cid.len() != 32
        || !is_canonical_cid_v1(&body.head_ipfs_cid)
        || body.public_head_token.is_empty()
        || body.public_head_token.len() > MAX_PUBLIC_TOKEN_BYTES
        || body.mirror_blocks.is_empty()
    {
        return Err(GovernanceDagServiceError::State(
            "checkpoint fields violate first-release bounds".to_owned(),
        ));
    }
    let mut previous = None;
    let mut seen = BTreeSet::new();
    for block in &body.mirror_blocks {
        validate_published_block(block)?;
        if previous.is_some_and(|value| block.sequence != value + 1)
            || !seen.insert(block.governance_block_cid.clone())
        {
            return Err(GovernanceDagServiceError::State(
                "checkpoint mirror block order is invalid".to_owned(),
            ));
        }
        previous = Some(block.sequence);
    }
    if body
        .mirror_blocks
        .last()
        .is_none_or(|block| block.governance_block_cid != body.head_block_cid)
    {
        return Err(GovernanceDagServiceError::State(
            "checkpoint mirror does not end at the public head".to_owned(),
        ));
    }
    Ok(())
}

fn validate_published_block(block: &PublishedBlockV1) -> Result<(), GovernanceDagServiceError> {
    if block.governance_block_cid.len() != 32
        || block.governance_node_cid.len() != 32
        || block.payload_kind.is_empty()
        || block.encoded_len == 0
        || !is_canonical_cid_v1(&block.ipfs_cid)
    {
        return Err(GovernanceDagServiceError::State(
            "published block fields violate first-release bounds".to_owned(),
        ));
    }
    Ok(())
}

fn load_publish_intent(
    store: &OpaqueCheckpointStore,
) -> Result<(Option<PublishIntentBodyV1>, Option<[u8; 32]>), GovernanceDagServiceError> {
    let Some(record) = load_sealed_record(store, GovernanceDagSealedStateSlot::PublishIntent)?
    else {
        return Ok((None, None));
    };
    let body: PublishIntentBodyV1 = norito::decode_from_bytes_with_limits(
        &record.payload,
        durable_decode_limits(MUTABLE_STATE_MAX_BYTES),
    )
    .map_err(|err| {
        GovernanceDagServiceError::State(format!("publish intent decode failed: {err}"))
    })?;
    if norito::to_bytes(&body).map_err(|err| GovernanceDagServiceError::State(err.to_string()))?
        != record.payload
    {
        return Err(GovernanceDagServiceError::State(
            "publish intent encoding is not canonical".to_owned(),
        ));
    }
    if body.version != PUBLISH_INTENT_VERSION_V1 {
        return Err(GovernanceDagServiceError::State(
            "publish intent version is unsupported".to_owned(),
        ));
    }
    if body.generation != record.generation {
        return Err(GovernanceDagServiceError::State(
            "publish intent generation does not match its sealed monotonic record".to_owned(),
        ));
    }
    validate_publish_intent(&body)?;
    Ok((Some(body), Some(record.revision)))
}

fn save_publish_intent(
    store: &OpaqueCheckpointStore,
    expected_revision: Option<[u8; 32]>,
    body: &PublishIntentBodyV1,
) -> Result<[u8; 32], GovernanceDagServiceError> {
    validate_publish_intent(body)?;
    let bytes = norito::to_bytes(body).map_err(|err| {
        GovernanceDagServiceError::State(format!("publish intent encode failed: {err}"))
    })?;
    save_sealed_record(
        store,
        GovernanceDagSealedStateSlot::PublishIntent,
        expected_revision,
        body.generation,
        bytes,
        "publish intent",
    )
}

fn load_sealed_record(
    store: &OpaqueCheckpointStore,
    slot: GovernanceDagSealedStateSlot,
) -> Result<Option<GovernanceDagSealedStateRecord>, GovernanceDagServiceError> {
    store.assert_identity()?;
    let record = store.provider.load(slot);
    store.assert_identity()?;
    let record = record.map_err(|_| {
        GovernanceDagServiceError::State("sealed checkpoint store read failed".to_owned())
    })?;
    let Some(record) = record else {
        return Ok(None);
    };
    if record.generation == 0
        || record.payload.is_empty()
        || record.payload.len()
            > governance_dag_sealed_state_payload_max_bytes_v1(slot)
                .min(usize::try_from(MUTABLE_STATE_MAX_BYTES).unwrap_or(usize::MAX))
        || !record.has_valid_revision(slot)
    {
        return Err(GovernanceDagServiceError::State(
            "sealed checkpoint store returned an invalid record".to_owned(),
        ));
    }
    Ok(Some(record))
}

fn load_producer_commit_guard(
    config: &RuntimeConfig,
    store: &OpaqueCheckpointStore,
) -> Result<ProducerCommitGuard, GovernanceDagServiceError> {
    if load_sealed_record(store, GovernanceDagSealedStateSlot::ProducerPublishIntent)?.is_some() {
        return Err(GovernanceDagServiceError::State(
            "local Governance DAG producer has an active sealed publish intent".to_owned(),
        ));
    }
    let record = load_sealed_record(store, GovernanceDagSealedStateSlot::ProducerCheckpoint)?
        .ok_or_else(|| {
            GovernanceDagServiceError::State(
                "local Governance DAG producer checkpoint is missing".to_owned(),
            )
        })?;
    if load_sealed_record(store, GovernanceDagSealedStateSlot::ProducerPublishIntent)?.is_some() {
        return Err(GovernanceDagServiceError::State(
            "local Governance DAG producer began a transaction during checkpoint read".to_owned(),
        ));
    }
    let checkpoint: RuntimeDagProducerCheckpointV1 = norito::decode_from_bytes_with_limits(
        &record.payload,
        durable_decode_limits(MUTABLE_STATE_MAX_BYTES),
    )
    .map_err(|err| {
        GovernanceDagServiceError::State(format!(
            "local Governance DAG producer checkpoint decode failed: {err}"
        ))
    })?;
    if norito::to_bytes(&checkpoint)
        .map_err(|err| GovernanceDagServiceError::State(err.to_string()))?
        != record.payload
    {
        return Err(GovernanceDagServiceError::State(
            "local Governance DAG producer checkpoint encoding is not canonical".to_owned(),
        ));
    }
    let expected_generation = checkpoint
        .block_count
        .checked_add(checkpoint.qualification_transition_generation)
        .and_then(|generation| generation.checked_add(checkpoint.qualification_archive_generation))
        .and_then(|generation| generation.checked_add(1))
        .ok_or_else(|| {
            GovernanceDagServiceError::State(
                "local Governance DAG producer checkpoint generation exhausted".to_owned(),
            )
        })?;
    let signer_qualification = GovernanceDagRuntimeProviderQualificationV1::new(
        checkpoint.signer_revision,
        checkpoint.signer_policy_digest,
    );
    let store_qualification = GovernanceDagRuntimeProviderQualificationV1::new(
        checkpoint.checkpoint_store_revision,
        checkpoint.checkpoint_store_policy_digest,
    );
    if checkpoint.version != GOVERNANCE_RUNTIME_DAG_PRODUCER_CHECKPOINT_VERSION_V1
        || record.generation != expected_generation
        || validate_runtime_handle(
            &checkpoint.signer_handle,
            "local Governance DAG producer signer",
        )
        .is_err()
        || !signer_qualification.is_valid()
        || checkpoint.signer_handle != config.expected_producer_signer_handle
        || signer_qualification != config.expected_producer_signer_qualification
        || checkpoint.publisher_peer_id.is_empty()
        || checkpoint.publisher_peer_id.len() > GOVERNANCE_DAG_PUBLISHER_PEER_ID_MAX_BYTES_V1
        || checkpoint.publisher_peer_id != config.expected_publisher_peer_id
        || checkpoint.publisher_public_key != config.expected_public_key
        || checkpoint.checkpoint_store_handle != store.handle
        || !store_qualification.is_valid()
        || store_qualification != store.qualification
    {
        return Err(GovernanceDagServiceError::State(
            "local Governance DAG producer checkpoint identity or generation is invalid".to_owned(),
        ));
    }
    Ok(ProducerCommitGuard { record, checkpoint })
}

fn validate_source_against_producer_guard(
    config: &RuntimeConfig,
    source: &SourceSnapshot,
    guard: &ProducerCommitGuard,
) -> Result<(), GovernanceDagServiceError> {
    let checkpoint = &guard.checkpoint;
    let root_digest = runtime_dag_producer_root_digest(&config.source_dir).map_err(|err| {
        GovernanceDagServiceError::State(format!(
            "local Governance DAG producer root binding failed: {err}"
        ))
    })?;
    let source_block_count = u64::try_from(source.blocks.len()).map_err(|_| {
        GovernanceDagServiceError::State("source block count exceeds u64".to_owned())
    })?;
    if checkpoint.root_digest != root_digest
        || checkpoint.publisher_public_key != config.expected_public_key
        || checkpoint.block_count != source_block_count
        || checkpoint.block_count != source.head.block_count
        || checkpoint.head_block_cid.as_slice() != source.head.head_block_cid.as_slice()
        || checkpoint.head_bytes_digest != blake3_array(&source.head_bytes)
        || checkpoint.index_bytes_digest != source.index_blake3
    {
        return Err(GovernanceDagServiceError::Conflict(
            "verified source snapshot does not match the sealed local producer checkpoint"
                .to_owned(),
        ));
    }
    config.revalidate_source_root()?;
    validate_runtime_dag_snapshot_authority_lineage(
        &config.source_dir,
        checkpoint,
        source.blocks.iter().map(|block| &block.block),
        &source.head,
    )
    .map_err(|error| {
        GovernanceDagServiceError::Conflict(format!(
            "verified source snapshot has an invalid authority-segment lineage: {error}"
        ))
    })?;
    config.revalidate_source_root()?;
    Ok(())
}

fn load_committed_source_snapshot(
    config: &RuntimeConfig,
    store: &OpaqueCheckpointStore,
) -> Result<SourceSnapshot, GovernanceDagServiceError> {
    config.revalidate_source_root()?;
    let first_guard = load_producer_commit_guard(config, store)?;
    let source = load_source_snapshot(config)?;
    config.revalidate_source_root()?;
    let second_guard = load_producer_commit_guard(config, store)?;
    if second_guard != first_guard {
        return Err(GovernanceDagServiceError::Conflict(
            "local Governance DAG producer checkpoint changed while reading source".to_owned(),
        ));
    }
    validate_source_against_producer_guard(config, &source, &second_guard)?;
    config.revalidate_source_root()?;
    Ok(source)
}

fn save_sealed_record(
    store: &OpaqueCheckpointStore,
    slot: GovernanceDagSealedStateSlot,
    expected_revision: Option<[u8; 32]>,
    generation: u64,
    payload: Vec<u8>,
    label: &'static str,
) -> Result<[u8; 32], GovernanceDagServiceError> {
    if payload.is_empty() || payload.len() as u64 > MUTABLE_STATE_MAX_BYTES {
        return Err(GovernanceDagServiceError::State(format!(
            "{label} exceeds the sealed-state byte bound"
        )));
    }
    store.assert_identity()?;
    let next = GovernanceDagSealedStateRecord::new(slot, generation, payload);
    let revision = next.revision;
    let result = store
        .provider
        .compare_and_swap(slot, expected_revision, next.clone());
    store.assert_identity()?;
    result.map_err(|_| {
        GovernanceDagServiceError::State(format!(
            "sealed checkpoint store compare-and-swap failed for {label}"
        ))
    })?;
    let observed = load_sealed_record(store, slot)?.ok_or_else(|| {
        GovernanceDagServiceError::State(format!(
            "sealed checkpoint store lost {label} after compare-and-swap"
        ))
    })?;
    if observed != next {
        return Err(GovernanceDagServiceError::State(format!(
            "sealed checkpoint store readback diverged for {label}"
        )));
    }
    Ok(revision)
}

fn delete_publish_intent(
    store: &OpaqueCheckpointStore,
    expected_revision: Option<[u8; 32]>,
) -> Result<(), GovernanceDagServiceError> {
    let revision = expected_revision.ok_or_else(|| {
        GovernanceDagServiceError::State(
            "cannot delete publish intent without its exact sealed revision".to_owned(),
        )
    })?;
    store.assert_identity()?;
    let result = store
        .provider
        .delete(GovernanceDagSealedStateSlot::PublishIntent, revision);
    store.assert_identity()?;
    result.map_err(|_| {
        GovernanceDagServiceError::State(
            "sealed checkpoint store publish-intent delete failed".to_owned(),
        )
    })?;
    if load_sealed_record(store, GovernanceDagSealedStateSlot::PublishIntent)?.is_some() {
        return Err(GovernanceDagServiceError::State(
            "sealed checkpoint store retained publish intent after delete".to_owned(),
        ));
    }
    Ok(())
}

fn validate_publish_intent(body: &PublishIntentBodyV1) -> Result<(), GovernanceDagServiceError> {
    if body.version != PUBLISH_INTENT_VERSION_V1
        || body.generation == 0
        || body.target_block_count == 0
        || body.target_head_block_cid.len() != 32
        || body.target_head_bytes.is_empty()
        || body.target_head_bytes.len() as u64 > MUTABLE_STATE_MAX_BYTES
        || body.blocks.is_empty()
    {
        return Err(GovernanceDagServiceError::State(
            "publish intent fields violate first-release bounds".to_owned(),
        ));
    }
    let mut previous = None;
    let mut seen = BTreeSet::new();
    for block in &body.blocks {
        if block.governance_block_cid.len() != 32
            || block.governance_node_cid.len() != 32
            || block.payload_kind.is_empty()
            || block.encoded_len == 0
            || block
                .ipfs_cid
                .as_ref()
                .is_some_and(|cid| !is_canonical_cid_v1(cid))
        {
            return Err(GovernanceDagServiceError::State(
                "publish intent block fields are invalid".to_owned(),
            ));
        }
        if previous.is_some_and(|value| block.sequence != value + 1)
            || !seen.insert(block.governance_block_cid.clone())
        {
            return Err(GovernanceDagServiceError::State(
                "publish intent block order is invalid".to_owned(),
            ));
        }
        previous = Some(block.sequence);
    }
    if body
        .head_ipfs_cid
        .as_ref()
        .is_some_and(|cid| !is_canonical_cid_v1(cid))
    {
        return Err(GovernanceDagServiceError::State(
            "publish intent head CID is not canonical CIDv1 base32".to_owned(),
        ));
    }
    Ok(())
}

fn resolve_index_relative_path(raw: &str) -> Result<PathBuf, GovernanceDagServiceError> {
    if raw.is_empty() || raw.contains('\\') {
        return Err(GovernanceDagServiceError::Source(
            "runtime index path is empty or contains a backslash".to_owned(),
        ));
    }
    let relative = Path::new(raw);
    if relative.is_absolute() {
        return Err(GovernanceDagServiceError::Source(
            "runtime index path must be relative".to_owned(),
        ));
    }
    let mut path = PathBuf::new();
    for component in relative.components() {
        match component {
            Component::Normal(value) => path.push(value),
            _ => {
                return Err(GovernanceDagServiceError::Source(
                    "runtime index path contains traversal or platform prefixes".to_owned(),
                ));
            }
        }
    }
    Ok(path)
}

fn digest_sidecar_path(path: &Path) -> PathBuf {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty())
        .map_or_else(|| "blake3".to_owned(), |value| format!("{value}.blake3"));
    path.with_extension(extension)
}

fn read_verified_sidecar_file(
    root_guard: &GovernanceFilesystemRootGuard,
    relative: &Path,
    max_bytes: u64,
    retained_bindings: Option<&mut Vec<FileBinding>>,
) -> Result<Vec<u8>, GovernanceDagServiceError> {
    let file = read_rooted_file(root_guard, relative, max_bytes, false)?;
    let sidecar_path = digest_sidecar_path(relative);
    let sidecar = read_rooted_file(root_guard, &sidecar_path, 65, false)?;
    let expected = format!("{}\n", hex::encode(blake3_array(file.bytes())));
    if sidecar.bytes() != expected.as_bytes() {
        return Err(GovernanceDagServiceError::Source(format!(
            "digest sidecar does not match `{}`",
            root_guard.root().join(relative).display()
        )));
    }
    if let Some(bindings) = retained_bindings {
        bindings.push(file.binding());
        bindings.push(sidecar.binding());
    }
    Ok(file.into_bytes())
}

fn decode_canonical<T>(bytes: &[u8], label: &str) -> Result<T, GovernanceDagServiceError>
where
    for<'de> T: norito::NoritoDeserialize<'de>,
    T: norito::NoritoSerialize,
{
    let max = bytes.len().max(1);
    let value = norito::decode_from_bytes_with_limits(
        bytes,
        DecodeLimits::new(
            MAX_REPUTATION_TRUST_EDGES,
            max,
            CANONICAL_DECODE_MAX_TOTAL_ELEMENTS,
            max.saturating_mul(CANONICAL_DECODE_ALLOCATION_MULTIPLIER),
            128,
        ),
    )
    .map_err(|err| GovernanceDagServiceError::Source(format!("{label} decode failed: {err}")))?;
    let canonical = norito::to_bytes(&value).map_err(|err| {
        GovernanceDagServiceError::Source(format!("{label} encode failed: {err}"))
    })?;
    if canonical != bytes {
        return Err(GovernanceDagServiceError::Source(format!(
            "{label} is not canonical Norito"
        )));
    }
    Ok(value)
}

fn required_json_string(map: &JsonMap, field: &str) -> Result<String, GovernanceDagServiceError> {
    map.get(field)
        .and_then(JsonValue::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            GovernanceDagServiceError::Source(format!("runtime index is missing `{field}`"))
        })
}

fn required_json_u64(map: &JsonMap, field: &str) -> Result<u64, GovernanceDagServiceError> {
    map.get(field).and_then(JsonValue::as_u64).ok_or_else(|| {
        GovernanceDagServiceError::Source(format!("runtime index is missing `{field}`"))
    })
}

fn optional_json_string(
    map: &JsonMap,
    field: &str,
) -> Result<Option<String>, GovernanceDagServiceError> {
    match map.get(field) {
        None | Some(JsonValue::Null) => Ok(None),
        Some(value) => value
            .as_str()
            .map(|value| Some(value.to_owned()))
            .ok_or_else(|| {
                GovernanceDagServiceError::Source(format!(
                    "runtime index `{field}` is not a string"
                ))
            }),
    }
}

fn canonical_hex_vec(
    value: &str,
    expected_bytes: usize,
    label: &str,
) -> Result<Vec<u8>, GovernanceDagServiceError> {
    if value.len() != expected_bytes * 2
        || !value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(GovernanceDagServiceError::Source(format!(
            "{label} must be canonical lowercase {expected_bytes}-byte hex"
        )));
    }
    hex::decode(value)
        .map_err(|_| GovernanceDagServiceError::Source(format!("{label} is invalid hex")))
}

fn canonical_source_payload_bytes(
    payload: &GovernanceLogPayloadV1,
) -> Result<Vec<u8>, GovernanceDagServiceError> {
    fn encode_bounded<T: norito::NoritoSerialize>(
        value: &T,
    ) -> Result<Vec<u8>, GovernanceDagServiceError> {
        let exact = value.encoded_len_exact().ok_or_else(|| {
            GovernanceDagServiceError::Source(
                "canonical governance source payload has no allocation-free exact size".to_owned(),
            )
        })?;
        if exact > GOVERNANCE_DAG_SOURCE_PAYLOAD_MAX_CANONICAL_BYTES_V1 {
            return Err(GovernanceDagServiceError::Source(format!(
                "canonical governance source payload exceeds the V1 ceiling of {GOVERNANCE_DAG_SOURCE_PAYLOAD_MAX_CANONICAL_BYTES_V1} bytes"
            )));
        }
        let bytes = norito::to_bytes(value).map_err(|err| {
            GovernanceDagServiceError::Source(format!(
                "failed to encode canonical governance source payload: {err}"
            ))
        })?;
        if bytes.len() > GOVERNANCE_DAG_SOURCE_PAYLOAD_MAX_CANONICAL_BYTES_V1 {
            return Err(GovernanceDagServiceError::Source(format!(
                "canonical governance source payload exceeds the V1 ceiling of {GOVERNANCE_DAG_SOURCE_PAYLOAD_MAX_CANONICAL_BYTES_V1} bytes"
            )));
        }
        Ok(bytes)
    }

    macro_rules! encode {
        ($value:expr) => {
            encode_bounded($value)
        };
    }

    match payload {
        GovernanceLogPayloadV1::ProviderAdvert(value) => encode!(value),
        GovernanceLogPayloadV1::ReplicationOrder(value) => encode!(value),
        GovernanceLogPayloadV1::PorProof(value) => encode!(value),
        GovernanceLogPayloadV1::PdpArchive(value) => encode!(value),
        GovernanceLogPayloadV1::AuditVerdict(value) => encode!(value),
        GovernanceLogPayloadV1::DealSettlement(value) => encode!(value.as_ref()),
        GovernanceLogPayloadV1::SignedReputationSnapshot(value) => encode!(value),
        GovernanceLogPayloadV1::ModerationBallotEvent(value) => encode!(value),
        GovernanceLogPayloadV1::AppealFinanceReport(value) => encode!(value),
        GovernanceLogPayloadV1::AppealFinanceWeeklyRollup(value) => encode!(value),
        GovernanceLogPayloadV1::AppealFinanceSettlementReceipt(value) => encode!(value),
        GovernanceLogPayloadV1::OrderbookSettlementReceipt(value) => encode!(value),
        GovernanceLogPayloadV1::ExternalPayload(value) => {
            if value.encoded_payload.is_empty()
                || value.encoded_payload.len()
                    > GOVERNANCE_DAG_SOURCE_PAYLOAD_MAX_CANONICAL_BYTES_V1
            {
                return Err(GovernanceDagServiceError::Source(format!(
                    "canonical governance source payload exceeds the V1 ceiling of {GOVERNANCE_DAG_SOURCE_PAYLOAD_MAX_CANONICAL_BYTES_V1} bytes"
                )));
            }
            Ok(value.encoded_payload.clone())
        }
        GovernanceLogPayloadV1::PorChallengePublication(value) => encode!(value),
        GovernanceLogPayloadV1::PorWeeklyReport(value) => encode!(value),
    }
}

#[cfg(test)]
fn validate_expected_signer(
    block: &GovernanceDagBlockV1,
    expected_public_key: &[u8; 32],
    expected_peer_id: &[u8],
) -> Result<(), GovernanceDagServiceError> {
    if block.block_signature.algorithm != GovernanceSignatureAlgorithm::Ed25519
        || block.node.publisher_signature.algorithm != GovernanceSignatureAlgorithm::Ed25519
        || block.block_signature.public_key.as_slice() != expected_public_key
        || block.node.publisher_signature.public_key.as_slice() != expected_public_key
    {
        return Err(GovernanceDagServiceError::Source(
            "runtime DAG block or node is signed by an unexpected key".to_owned(),
        ));
    }
    if block.publisher_peer_id != expected_peer_id
        || block.node.publisher_peer_id != expected_peer_id
    {
        return Err(GovernanceDagServiceError::Source(
            "runtime DAG block or node uses an unexpected publisher peer id".to_owned(),
        ));
    }
    Ok(())
}

fn load_source_snapshot(
    config: &RuntimeConfig,
) -> Result<SourceSnapshot, GovernanceDagServiceError> {
    config.revalidate_source_root()?;
    let mut observed_bindings = Vec::<FileBinding>::new();
    let index_path = Path::new("runtime-dag-index.json");
    let index_bytes = read_verified_sidecar_file(
        &config.source_root_guard,
        index_path,
        RUNTIME_INDEX_MAX_BYTES,
        Some(&mut observed_bindings),
    )?;
    let index_blake3 = blake3_array(&index_bytes);
    let index: JsonValue = json::from_slice(&index_bytes).map_err(|err| {
        GovernanceDagServiceError::Source(format!("runtime index JSON is invalid: {err}"))
    })?;
    let map = index.as_object().ok_or_else(|| {
        GovernanceDagServiceError::Source("runtime index root is not an object".to_owned())
    })?;
    if map.get("schema").and_then(JsonValue::as_str) != Some(RUNTIME_INDEX_SCHEMA) {
        return Err(GovernanceDagServiceError::Source(
            "runtime index schema is unsupported".to_owned(),
        ));
    }
    let key_hex = required_json_string(map, "publisher_public_key_hex")?;
    if decode_fixed_hex::<32>(&key_hex, "runtime index publisher key")?
        != config.expected_public_key
    {
        return Err(GovernanceDagServiceError::Source(
            "runtime index publisher key does not match configuration".to_owned(),
        ));
    }
    let peer_hex = required_json_string(map, "publisher_peer_id_hex")?;
    if peer_hex.is_empty()
        || peer_hex.len() > GOVERNANCE_DAG_PUBLISHER_PEER_ID_MAX_BYTES_V1 * 2
        || peer_hex.len() % 2 != 0
    {
        return Err(GovernanceDagServiceError::Source(
            "runtime index publisher peer id is invalid".to_owned(),
        ));
    }
    let peer_id = canonical_hex_vec(&peer_hex, peer_hex.len() / 2, "publisher peer id")?;
    if peer_id != config.expected_publisher_peer_id {
        return Err(GovernanceDagServiceError::Source(
            "runtime index publisher peer id does not match configuration".to_owned(),
        ));
    }
    let block_values = map
        .get("blocks")
        .and_then(JsonValue::as_array)
        .ok_or_else(|| {
            GovernanceDagServiceError::Source("runtime index blocks are missing".to_owned())
        })?;
    if block_values.is_empty() || block_values.len() > SOURCE_ENTRY_HARD_CAP {
        return Err(GovernanceDagServiceError::Source(format!(
            "runtime index block count must be within 1..={SOURCE_ENTRY_HARD_CAP}"
        )));
    }
    let advertised_count = required_json_u64(map, "block_count")?;
    let available_block_count = u64::try_from(block_values.len()).map_err(|_| {
        GovernanceDagServiceError::Source("runtime index block count exceeds u64".to_owned())
    })?;
    if advertised_count != available_block_count {
        return Err(GovernanceDagServiceError::Source(
            "runtime index block_count does not match its blocks array".to_owned(),
        ));
    }

    let now = current_unix_timestamp_seconds();
    let latest_allowed = now.saturating_add(config.max_future_skew_secs);
    let mut blocks = Vec::with_capacity(block_values.len());
    let mut decoded_blocks = Vec::with_capacity(block_values.len());
    let mut expected_by_digest = BTreeMap::<String, Vec<JsonValue>>::new();
    let mut expected_by_source_payload_digest = BTreeMap::<String, Vec<JsonValue>>::new();
    let mut expected_by_kind = BTreeMap::<String, Vec<JsonValue>>::new();
    let mut total_bytes = 0_u64;
    let mut previous_node_cid: Option<Vec<u8>> = None;
    for (position, value) in block_values.iter().enumerate() {
        let position_u64 = u64::try_from(position).map_err(|_| {
            GovernanceDagServiceError::Source("runtime index position exceeds u64".to_owned())
        })?;
        let entry = value.as_object().ok_or_else(|| {
            GovernanceDagServiceError::Source(format!(
                "runtime index block {position} is not an object"
            ))
        })?;
        if required_json_u64(entry, "position")? != position_u64
            || required_json_u64(entry, "sequence")? != position_u64
        {
            return Err(GovernanceDagServiceError::Source(format!(
                "runtime index block {position} position or sequence is invalid"
            )));
        }
        let block_path = required_json_string(entry, "block_path")?;
        let path = resolve_index_relative_path(&block_path)?;
        let bytes = read_verified_sidecar_file(
            &config.source_root_guard,
            &path,
            u64::try_from(GOVERNANCE_DAG_BLOCK_MAX_CANONICAL_BYTES_V1).map_err(|_| {
                GovernanceDagServiceError::Source(
                    "canonical Governance DAG block ceiling exceeds host limits".to_owned(),
                )
            })?,
            None,
        )?;
        let block_encoded_len = u64::try_from(bytes.len()).map_err(|_| {
            GovernanceDagServiceError::Source(format!(
                "runtime index block {position} length exceeds u64"
            ))
        })?;
        if required_json_u64(entry, "encoded_len")? != block_encoded_len {
            return Err(GovernanceDagServiceError::Source(format!(
                "runtime index block {position} encoded_len is invalid"
            )));
        }
        total_bytes = total_bytes.checked_add(block_encoded_len).ok_or_else(|| {
            GovernanceDagServiceError::Source("source byte count overflow".to_owned())
        })?;
        if total_bytes > SOURCE_TOTAL_BYTES_HARD_CAP {
            return Err(GovernanceDagServiceError::Source(format!(
                "runtime DAG exceeds the {SOURCE_TOTAL_BYTES_HARD_CAP} byte hard cap"
            )));
        }
        let block: GovernanceDagBlockV1 = decode_canonical(&bytes, "governance DAG block")?;
        block.validate().map_err(|err| {
            GovernanceDagServiceError::Source(format!("block {position} is invalid: {err}"))
        })?;
        if block.sequence != position_u64 || block.timestamp > latest_allowed {
            return Err(GovernanceDagServiceError::Source(format!(
                "block {position} sequence or timestamp is invalid"
            )));
        }
        if block.node.prev_cid != previous_node_cid {
            return Err(GovernanceDagServiceError::Source(format!(
                "block {position} node parent link is invalid"
            )));
        }
        previous_node_cid = Some(block.node.node_cid.clone());
        let block_cid_hex = required_json_string(entry, "block_cid_hex")?;
        let node_cid_hex = required_json_string(entry, "node_cid_hex")?;
        if canonical_hex_vec(&block_cid_hex, 32, "block CID")? != block.block_cid
            || canonical_hex_vec(&node_cid_hex, 32, "node CID")? != block.node.node_cid
        {
            return Err(GovernanceDagServiceError::Source(format!(
                "runtime index block {position} CID does not match canonical bytes"
            )));
        }
        let expected_block_path = format!(
            "runtime-dag/blocks/{:020}_{}.to",
            block.sequence, block_cid_hex
        );
        if block_path != expected_block_path {
            return Err(GovernanceDagServiceError::Source(format!(
                "runtime index block {position} path does not bind its sequence and CID"
            )));
        }
        let expected_prev_block = optional_json_string(entry, "prev_block_cid_hex")?
            .map(|value| canonical_hex_vec(&value, 32, "previous block CID"))
            .transpose()?;
        let expected_prev_node = optional_json_string(entry, "prev_node_cid_hex")?
            .map(|value| canonical_hex_vec(&value, 32, "previous node CID"))
            .transpose()?;
        if expected_prev_block != block.prev_block_cid || expected_prev_node != block.node.prev_cid
        {
            return Err(GovernanceDagServiceError::Source(format!(
                "runtime index block {position} parent metadata is invalid"
            )));
        }
        let kind = crate::governance::runtime_dag_payload_kind(&block.node.payload).to_owned();
        if !crate::governance::runtime_dag_payload_kind_is_supported(&kind) {
            return Err(GovernanceDagServiceError::Source(format!(
                "runtime index block {position} uses unsupported payload kind `{kind}`"
            )));
        }
        if required_json_string(entry, "payload_kind")? != kind {
            return Err(GovernanceDagServiceError::Source(format!(
                "runtime index block {position} payload kind is invalid"
            )));
        }
        let digest = blake3_array(&bytes);
        if required_json_string(entry, "encoded_blake3")? != hex::encode(digest) {
            return Err(GovernanceDagServiceError::Source(format!(
                "runtime index block {position} digest is invalid"
            )));
        }
        expected_by_digest
            .entry(hex::encode(digest))
            .or_default()
            .push(JsonValue::from(position_u64));

        let source_payload_path = required_json_string(entry, "encoded_path")?;
        let source_payload_path = resolve_index_relative_path(&source_payload_path)?;
        let source_payload_bytes = read_verified_sidecar_file(
            &config.source_root_guard,
            &source_payload_path,
            u64::try_from(GOVERNANCE_DAG_SOURCE_PAYLOAD_MAX_CANONICAL_BYTES_V1).map_err(|_| {
                GovernanceDagServiceError::Source(
                    "canonical Governance DAG source-payload ceiling exceeds host limits"
                        .to_owned(),
                )
            })?,
            None,
        )?;
        let source_payload_len = u64::try_from(source_payload_bytes.len()).map_err(|_| {
            GovernanceDagServiceError::Source(format!(
                "runtime index block {position} source payload length exceeds u64"
            ))
        })?;
        total_bytes = total_bytes.checked_add(source_payload_len).ok_or_else(|| {
            GovernanceDagServiceError::Source("source byte count overflow".to_owned())
        })?;
        if total_bytes > SOURCE_TOTAL_BYTES_HARD_CAP {
            return Err(GovernanceDagServiceError::Source(format!(
                "runtime DAG exceeds the {SOURCE_TOTAL_BYTES_HARD_CAP} byte hard cap"
            )));
        }
        if required_json_u64(entry, "source_payload_len")? != source_payload_len {
            return Err(GovernanceDagServiceError::Source(format!(
                "runtime index block {position} source_payload_len is invalid"
            )));
        }
        let source_payload_digest = blake3_array(&source_payload_bytes);
        if required_json_string(entry, "source_payload_blake3")?
            != hex::encode(source_payload_digest)
        {
            return Err(GovernanceDagServiceError::Source(format!(
                "runtime index block {position} source payload digest is invalid"
            )));
        }
        if canonical_source_payload_bytes(&block.node.payload)? != source_payload_bytes {
            return Err(GovernanceDagServiceError::Source(format!(
                "runtime index block {position} source payload does not match its signed governance node"
            )));
        }
        expected_by_source_payload_digest
            .entry(hex::encode(source_payload_digest))
            .or_default()
            .push(JsonValue::from(position_u64));
        expected_by_kind
            .entry(kind.clone())
            .or_default()
            .push(JsonValue::from(position_u64));
        decoded_blocks.push(block.clone());
        blocks.push(SourceBlock {
            block,
            bytes,
            encoded_blake3: digest,
            payload_kind: kind,
        });
    }

    let expected_by_digest = expected_by_digest
        .into_iter()
        .map(|(digest, positions)| (digest, JsonValue::Array(positions)))
        .collect::<JsonMap>();
    let expected_by_source_payload_digest = expected_by_source_payload_digest
        .into_iter()
        .map(|(digest, positions)| (digest, JsonValue::Array(positions)))
        .collect::<JsonMap>();
    let expected_by_kind = expected_by_kind
        .into_iter()
        .map(|(kind, positions)| (kind, JsonValue::Array(positions)))
        .collect::<JsonMap>();
    if map.get("by_encoded_blake3") != Some(&JsonValue::Object(expected_by_digest))
        || map.get("by_source_payload_blake3")
            != Some(&JsonValue::Object(expected_by_source_payload_digest))
        || map.get("by_payload_kind") != Some(&JsonValue::Object(expected_by_kind))
    {
        return Err(GovernanceDagServiceError::Source(
            "runtime index lookup maps are non-canonical or inconsistent".to_owned(),
        ));
    }

    let head_path_label = required_json_string(map, "head_path")?;
    if head_path_label != "runtime-dag/head.to" {
        return Err(GovernanceDagServiceError::Source(
            "runtime index head_path is not canonical".to_owned(),
        ));
    }
    let head_path = resolve_index_relative_path(&head_path_label)?;
    let head_bytes = read_verified_sidecar_file(
        &config.source_root_guard,
        &head_path,
        MUTABLE_STATE_MAX_BYTES,
        None,
    )?;
    let head: GovernanceDagHeadV1 = decode_canonical(&head_bytes, "governance DAG head")?;
    validate_source_head_chain(&head, &decoded_blocks)?;
    if head.generated_at > latest_allowed
        || blocks
            .last()
            .is_some_and(|block| head.generated_at < block.block.timestamp)
        || now.saturating_sub(head.generated_at) > config.max_head_age_secs
    {
        return Err(GovernanceDagServiceError::Source(
            "signed head is stale, future-dated, or predates its tip".to_owned(),
        ));
    }
    if required_json_string(map, "head_block_cid_hex")? != hex::encode(&head.head_block_cid)
        || required_json_u64(map, "head_generated_at")? != head.generated_at
    {
        return Err(GovernanceDagServiceError::Source(
            "runtime index head metadata does not match signed head bytes".to_owned(),
        ));
    }
    let stable_index = read_verified_sidecar_file(
        &config.source_root_guard,
        index_path,
        RUNTIME_INDEX_MAX_BYTES,
        Some(&mut observed_bindings),
    )?;
    if stable_index != index_bytes {
        return Err(GovernanceDagServiceError::Source(
            "runtime index changed while the source snapshot was being read".to_owned(),
        ));
    }
    let source = SourceSnapshot {
        index_blake3,
        head,
        head_bytes,
        blocks,
    };
    for binding in &observed_bindings {
        verify_rooted_file_binding(&config.source_root_guard, binding)?;
    }
    config.revalidate_source_root()?;
    Ok(source)
}

fn validate_source_head_chain(
    head: &GovernanceDagHeadV1,
    blocks: &[GovernanceDagBlockV1],
) -> Result<(), GovernanceDagServiceError> {
    validate_governance_dag_head_against_rotatable_chain_v1(head, blocks).map_err(|err| {
        GovernanceDagServiceError::Source(format!("signed head chain is invalid: {err}"))
    })?;
    if blocks.len() > GOVERNANCE_DAG_CHECKPOINT_WINDOW_BLOCKS_V1 {
        let tail_start = blocks.len() - GOVERNANCE_DAG_CHECKPOINT_WINDOW_BLOCKS_V1;
        validate_governance_dag_head_against_rotatable_chain_v1(head, &blocks[tail_start..])
            .map_err(|err| {
                GovernanceDagServiceError::Source(format!(
                    "signed head checkpoint window is invalid: {err}"
                ))
            })?;
    }
    Ok(())
}

async fn build_pinned_endpoint(
    raw: &str,
    authenticator: OpaqueAuthenticator,
    authentication_scope: GovernanceDagAuthenticationScope,
    config: &SorafsGovernanceDagService,
    ipfs_base: bool,
) -> Result<PinnedEndpoint, GovernanceDagServiceError> {
    if raw.is_empty()
        || raw.trim() != raw
        || raw.contains('\\')
        || raw.chars().any(char::is_control)
    {
        return Err(GovernanceDagServiceError::Config(
            "endpoint URL contains non-canonical text".to_owned(),
        ));
    }
    let mut url = Url::parse(raw).map_err(|_| {
        GovernanceDagServiceError::Config("endpoint URL is not absolute".to_owned())
    })?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(GovernanceDagServiceError::Config(
            "endpoint URL must not contain credentials, query, or fragment".to_owned(),
        ));
    }
    match url.scheme() {
        "https" => {}
        "http" if config.allow_insecure_http => {}
        "http" => {
            return Err(GovernanceDagServiceError::Config(
                "plain HTTP endpoint requires allow_insecure_http".to_owned(),
            ));
        }
        _ => {
            return Err(GovernanceDagServiceError::Config(
                "endpoint URL scheme must be http or https".to_owned(),
            ));
        }
    }
    let host = url
        .host_str()
        .ok_or_else(|| GovernanceDagServiceError::Config("endpoint URL has no host".to_owned()))?
        .to_owned();
    let port = url.port_or_known_default().ok_or_else(|| {
        GovernanceDagServiceError::Config("endpoint URL has no usable port".to_owned())
    })?;
    if ipfs_base {
        let path = url.path().trim_end_matches('/');
        let normalized_path = if path.is_empty() {
            "/".to_owned()
        } else {
            format!("{path}/")
        };
        url.set_path(&normalized_path);
    }

    let allow_private_endpoint = if ipfs_base {
        config.allow_private_ipfs_endpoint
    } else {
        config.allow_private_head_endpoint
    };
    let resolution = async {
        tokio::net::lookup_host((host.as_str(), port))
            .await
            .map(|addresses| addresses.collect::<Vec<_>>())
    };
    let addresses =
        resolve_endpoint_addresses(resolution, config.dns_timeout, allow_private_endpoint).await?;
    let mut builder = Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .referer(false)
        .connect_timeout(config.connect_timeout)
        .timeout(config.request_timeout)
        .pool_max_idle_per_host(2)
        .user_agent("iroha-sorafs-governance-dag/1");
    if host.parse::<IpAddr>().is_err() {
        builder = builder.resolve_to_addrs(&host, &addresses);
    }
    let client = builder.build().map_err(|_| {
        GovernanceDagServiceError::Config("cannot construct hardened HTTP client".to_owned())
    })?;
    Ok(PinnedEndpoint {
        url,
        client,
        authentication_scope,
        authenticator,
        max_request_bytes: config.max_request_bytes.0,
    })
}

async fn resolve_endpoint_addresses<F>(
    resolution: F,
    timeout: Duration,
    allow_private: bool,
) -> Result<Vec<SocketAddr>, GovernanceDagServiceError>
where
    F: Future<Output = io::Result<Vec<SocketAddr>>>,
{
    let mut addresses = time::timeout(timeout, resolution)
        .await
        .map_err(|_| {
            GovernanceDagServiceError::Config("endpoint DNS resolution timed out".to_owned())
        })?
        .map_err(|_| {
            GovernanceDagServiceError::Config("endpoint DNS resolution failed".to_owned())
        })?;
    addresses.sort_unstable();
    addresses.dedup();
    if addresses.is_empty() || addresses.len() > MAX_DNS_ADDRESSES {
        return Err(GovernanceDagServiceError::Config(format!(
            "endpoint DNS must resolve to 1..={MAX_DNS_ADDRESSES} addresses"
        )));
    }
    if !allow_private
        && addresses
            .iter()
            .any(|address| !is_publicly_routable(address.ip()))
    {
        return Err(GovernanceDagServiceError::Config(
            "endpoint DNS includes a private, local, reserved, or documentation address".to_owned(),
        ));
    }
    Ok(addresses)
}

fn is_publicly_routable(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_public_ipv4(ip),
        IpAddr::V6(ip) => {
            if let Some(ipv4) = ip.to_ipv4_mapped() {
                return is_public_ipv4(ipv4);
            }
            is_public_ipv6(ip)
        }
    }
}

fn is_public_ipv4(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
        || ip.is_documentation()
        || octets[0] == 0
        || octets[0] >= 240
        || (octets[0] == 100 && (64..=127).contains(&octets[1]))
        || (octets[0] == 192 && octets[1] == 0 && octets[2] == 0)
        || (octets[0] == 198 && matches!(octets[1], 18 | 19)))
}

fn is_public_ipv6(ip: Ipv6Addr) -> bool {
    let segments = ip.segments();
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_multicast()
        || ip.is_unique_local()
        || ip.is_unicast_link_local()
        || (segments[0] == 0x2001 && segments[1] == 0x0db8)
        || (segments[0] == 0x2001 && segments[1] == 0x0010))
}

impl PinnedEndpoint {
    fn request(
        &self,
        method: Method,
        url: Url,
    ) -> Result<reqwest::RequestBuilder, GovernanceDagServiceError> {
        Ok(self
            .client
            .request(method, url)
            .header(header::ACCEPT_ENCODING.as_str(), "identity"))
    }

    async fn execute(
        &self,
        request: RequestBuilder,
        failure: &'static str,
    ) -> Result<reqwest::Response, GovernanceDagServiceError> {
        // Build exactly once after the caller has attached its final byte body
        // and conditional headers. The runtime adapter receives only the
        // bounded data-only descriptor and cannot mutate HTTP state.
        let mut request = request.build().map_err(|_| {
            GovernanceDagServiceError::Network(
                "Governance DAG outbound request could not be finalized".to_owned(),
            )
        })?;
        let descriptor = canonical_outbound_request_descriptor(
            &request,
            self.authentication_scope,
            self.max_request_bytes,
        )?;
        let envelope = self.authenticator.authenticate(&descriptor)?;
        attach_request_authentication_headers(&mut request, &envelope)?;
        let response = self.client.execute(request).await;
        // A provider may be revoked or substituted while the request is in
        // flight. Discard the response unless the same qualified identity is
        // still active after execution.
        self.authenticator.assert_identity()?;
        response.map_err(|_| GovernanceDagServiceError::Network(failure.to_owned()))
    }

    fn ipfs_url(
        &self,
        operation: &str,
        query: &[(&str, &str)],
    ) -> Result<Url, GovernanceDagServiceError> {
        if operation.is_empty()
            || operation.len() > 256
            || operation.starts_with('/')
            || operation.contains('\\')
            || operation.split('/').any(|component| {
                component.is_empty()
                    || matches!(component, "." | "..")
                    || !component.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')
                    })
            })
        {
            return Err(GovernanceDagServiceError::Network(
                "IPFS operation path is not canonical".to_owned(),
            ));
        }
        let mut url = self.url.join(operation).map_err(|_| {
            GovernanceDagServiceError::Network("cannot construct configured IPFS URL".to_owned())
        })?;
        let mut canonical_query = query.to_vec();
        canonical_query.sort_unstable();
        if canonical_query
            .windows(2)
            .any(|pair| pair[0].0 == pair[1].0)
            || canonical_query.iter().any(|(key, value)| {
                key.is_empty()
                    || key.len() > 128
                    || value.len() > 1024
                    || !key.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')
                    })
                    || value.chars().any(char::is_control)
            })
        {
            return Err(GovernanceDagServiceError::Network(
                "IPFS query is not canonical or bounded".to_owned(),
            ));
        }
        {
            let mut pairs = url.query_pairs_mut();
            for (key, value) in canonical_query {
                pairs.append_pair(key, value);
            }
        }
        Ok(url)
    }
}

fn canonical_outbound_request_descriptor(
    request: &reqwest::Request,
    scope: GovernanceDagAuthenticationScope,
    max_request_bytes: u64,
) -> Result<GovernanceDagCanonicalRequestV1, GovernanceDagServiceError> {
    let body = match request.body() {
        None => &[][..],
        Some(body) => body.as_bytes().ok_or_else(|| {
            GovernanceDagServiceError::Network(
                "Governance DAG outbound request body must be complete in-memory bytes".to_owned(),
            )
        })?,
    };
    canonicalize_governance_dag_outbound_http_request_v1(
        scope,
        request.method().as_str(),
        request.url().as_str(),
        request
            .headers()
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_bytes())),
        body,
        max_request_bytes,
    )
    .map_err(|error| {
        GovernanceDagServiceError::Network(format!(
            "Governance DAG outbound request was rejected: {error}"
        ))
    })
}

fn attach_request_authentication_headers(
    request: &mut reqwest::Request,
    envelope: &GovernanceDagRequestAuthenticationEnvelopeV1,
) -> Result<(), GovernanceDagServiceError> {
    for (name, value) in governance_dag_request_authentication_headers_v1(envelope) {
        let value = HeaderValue::from_str(&value).map_err(|_| {
            GovernanceDagServiceError::Network(
                "Governance DAG request-auth public header encoding failed".to_owned(),
            )
        })?;
        request
            .headers_mut()
            .insert(header::HeaderName::from_static(name), value);
    }
    Ok(())
}

async fn read_bounded_response(
    mut response: reqwest::Response,
    max_bytes: u64,
) -> Result<Vec<u8>, GovernanceDagServiceError> {
    let headers = response.headers();
    if headers.len() > MAX_RESPONSE_HEADERS {
        return Err(GovernanceDagServiceError::Network(
            "remote response contains too many headers".to_owned(),
        ));
    }
    let header_bytes = headers
        .iter()
        .try_fold(0_usize, |total, (name, value)| {
            total
                .checked_add(name.as_str().len())?
                .checked_add(value.as_bytes().len())
        })
        .ok_or_else(|| {
            GovernanceDagServiceError::Network("remote header size overflow".to_owned())
        })?;
    if header_bytes > MAX_RESPONSE_HEADER_BYTES {
        return Err(GovernanceDagServiceError::Network(
            "remote response headers exceed the configured safety limit".to_owned(),
        ));
    }
    if let Some(encoding) = headers.get(header::CONTENT_ENCODING)
        && encoding.as_bytes() != b"identity"
    {
        return Err(GovernanceDagServiceError::Network(
            "compressed remote responses are forbidden".to_owned(),
        ));
    }
    let advertised_len = response.content_length();
    if advertised_len.is_some_and(|length| length > max_bytes) {
        return Err(GovernanceDagServiceError::Network(
            "remote response exceeds the configured body limit".to_owned(),
        ));
    }
    let capacity = usize::try_from(advertised_len.unwrap_or(0).min(max_bytes)).unwrap_or(0);
    let mut body = Vec::with_capacity(capacity);
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| GovernanceDagServiceError::Network("remote response body failed".to_owned()))?
    {
        let next_len = body.len().checked_add(chunk.len()).ok_or_else(|| {
            GovernanceDagServiceError::Network("remote response size overflow".to_owned())
        })?;
        if next_len as u64 > max_bytes {
            return Err(GovernanceDagServiceError::Network(
                "chunked remote response exceeds the configured body limit".to_owned(),
            ));
        }
        body.extend_from_slice(&chunk);
    }
    if advertised_len.is_some_and(|length| length != body.len() as u64) {
        return Err(GovernanceDagServiceError::Network(
            "remote response Content-Length does not match the body".to_owned(),
        ));
    }
    Ok(body)
}

fn validate_ipfs_cid(value: &str) -> Result<String, GovernanceDagServiceError> {
    if !is_canonical_cid_v1(value) {
        return Err(GovernanceDagServiceError::Network(
            "IPFS API returned a non-canonical CIDv1 base32 value".to_owned(),
        ));
    }
    Ok(value.to_owned())
}

fn validate_ipfs_cid_for_bytes(
    value: &str,
    bytes: &[u8],
) -> Result<String, GovernanceDagServiceError> {
    let cid = validate_ipfs_cid(value)?;
    let expected = canonical_raw_sha256_cid(bytes);
    if cid != expected {
        return Err(GovernanceDagServiceError::Network(
            "IPFS API returned a CID that does not commit to the uploaded bytes".to_owned(),
        ));
    }
    Ok(cid)
}

fn canonical_raw_sha256_cid(bytes: &[u8]) -> String {
    const CID_VERSION_V1: u8 = 0x01;
    const RAW_CODEC: u8 = 0x55;
    const SHA2_256_MULTIHASH: u8 = 0x12;
    const SHA2_256_DIGEST_LENGTH: u8 = 32;

    let digest = iroha_crypto::sha256(bytes);
    let mut cid = Vec::with_capacity(4 + digest.len());
    cid.extend_from_slice(&[
        CID_VERSION_V1,
        RAW_CODEC,
        SHA2_256_MULTIHASH,
        SHA2_256_DIGEST_LENGTH,
    ]);
    cid.extend_from_slice(&digest);
    encode_base32_lower_no_pad(&cid)
}

fn encode_base32_lower_no_pad(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";

    let mut accumulator = 0_u32;
    let mut bits = 0_u32;
    let mut encoded = String::with_capacity(1 + (bytes.len() * 8).div_ceil(5));
    encoded.push('b');
    for byte in bytes {
        accumulator = (accumulator << 8) | u32::from(*byte);
        bits += 8;
        while bits >= 5 {
            let index = ((accumulator >> (bits - 5)) & 0x1f) as usize;
            encoded.push(char::from(ALPHABET[index]));
            bits -= 5;
        }
        accumulator = if bits == 0 {
            0
        } else {
            accumulator & ((1_u32 << bits) - 1)
        };
    }
    if bits > 0 {
        let index = ((accumulator << (5 - bits)) & 0x1f) as usize;
        encoded.push(char::from(ALPHABET[index]));
    }
    encoded
}

fn is_canonical_cid_v1(value: &str) -> bool {
    if value.len() < 2
        || value.len() > MAX_IPFS_CID_BYTES
        || !value.starts_with('b')
        || !value[1..]
            .bytes()
            .all(|byte| matches!(byte, b'a'..=b'z' | b'2'..=b'7'))
    {
        return false;
    }
    let Some(bytes) = decode_base32_lower_no_pad(&value[1..]) else {
        return false;
    };
    let Some((version, version_len)) = decode_canonical_uvarint(&bytes) else {
        return false;
    };
    if version != 1 {
        return false;
    }
    let Some((codec, codec_len)) = decode_canonical_uvarint(&bytes[version_len..]) else {
        return false;
    };
    if codec == 0 {
        return false;
    }
    let multihash_offset = version_len.saturating_add(codec_len);
    let Some((multihash, multihash_len)) = decode_canonical_uvarint(&bytes[multihash_offset..])
    else {
        return false;
    };
    if multihash == 0 {
        return false;
    }
    let digest_len_offset = multihash_offset.saturating_add(multihash_len);
    let Some((digest_len, digest_len_bytes)) =
        decode_canonical_uvarint(&bytes[digest_len_offset..])
    else {
        return false;
    };
    if digest_len == 0 || digest_len > 64 {
        return false;
    }
    let digest_offset = digest_len_offset.saturating_add(digest_len_bytes);
    let Ok(digest_len) = usize::try_from(digest_len) else {
        return false;
    };
    digest_offset
        .checked_add(digest_len)
        .is_some_and(|end| end == bytes.len())
}

fn decode_base32_lower_no_pad(value: &str) -> Option<Vec<u8>> {
    let mut accumulator = 0_u32;
    let mut bits = 0_u32;
    let mut bytes = Vec::with_capacity((value.len() * 5) / 8);
    for byte in value.bytes() {
        let digit = match byte {
            b'a'..=b'z' => u32::from(byte - b'a'),
            b'2'..=b'7' => 26 + u32::from(byte - b'2'),
            _ => return None,
        };
        accumulator = (accumulator << 5) | digit;
        bits += 5;
        while bits >= 8 {
            bytes.push(((accumulator >> (bits - 8)) & 0xff) as u8);
            bits -= 8;
        }
        accumulator = if bits == 0 {
            0
        } else {
            accumulator & ((1_u32 << bits) - 1)
        };
    }
    if bits > 0 {
        let mask = (1_u32 << bits) - 1;
        if accumulator & mask != 0 {
            return None;
        }
    }
    (!bytes.is_empty()).then_some(bytes)
}

fn decode_canonical_uvarint(bytes: &[u8]) -> Option<(u64, usize)> {
    let mut value = 0_u64;
    for (index, byte) in bytes.iter().copied().take(10).enumerate() {
        let payload = u64::from(byte & 0x7f);
        if index == 9 && payload > 1 {
            return None;
        }
        value |= payload << (index * 7);
        if byte & 0x80 == 0 {
            if index > 0 && payload == 0 {
                return None;
            }
            return Some((value, index + 1));
        }
    }
    None
}

async fn ipfs_add_verified(
    endpoint: &PinnedEndpoint,
    name: &str,
    bytes: &[u8],
    max_request_bytes: u64,
    max_response_bytes: u64,
) -> Result<String, GovernanceDagServiceError> {
    if bytes.is_empty() || bytes.len() as u64 > max_request_bytes {
        return Err(GovernanceDagServiceError::Network(
            "local IPFS object violates the configured request bound".to_owned(),
        ));
    }
    let url = endpoint.ipfs_url(
        "api/v0/add",
        &[
            ("pin", "false"),
            ("cid-version", "1"),
            ("hash", "sha2-256"),
            ("raw-leaves", "true"),
            ("wrap-with-directory", "false"),
            ("quieter", "true"),
        ],
    )?;
    let (boundary, body) = canonical_ipfs_multipart_body(name, bytes)?;
    let request = endpoint
        .request(Method::POST, url)?
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(body);
    let response = endpoint.execute(request, "IPFS add request failed").await?;
    if !response.status().is_success() {
        let status = response.status();
        let _ = read_bounded_response(response, max_response_bytes).await;
        return Err(GovernanceDagServiceError::Network(format!(
            "IPFS add returned HTTP {status}"
        )));
    }
    let body = read_bounded_response(response, max_response_bytes).await?;
    let value: JsonValue = json::from_slice(&body).map_err(|_| {
        GovernanceDagServiceError::Network("IPFS add returned malformed JSON".to_owned())
    })?;
    let cid = value
        .get("Hash")
        .and_then(JsonValue::as_str)
        .ok_or_else(|| {
            GovernanceDagServiceError::Network("IPFS add response has no Hash".to_owned())
        })?;
    let cid = validate_ipfs_cid_for_bytes(cid, bytes)?;
    ipfs_pin(endpoint, &cid, max_response_bytes).await?;
    ipfs_verify_pin(endpoint, &cid, max_response_bytes).await?;
    let readback = ipfs_cat(endpoint, &cid, bytes.len() as u64, max_request_bytes).await?;
    if readback != bytes {
        return Err(GovernanceDagServiceError::Network(
            "IPFS readback bytes do not match the published object".to_owned(),
        ));
    }
    Ok(cid)
}

fn canonical_ipfs_multipart_body(
    name: &str,
    bytes: &[u8],
) -> Result<(String, Vec<u8>), GovernanceDagServiceError> {
    if name.is_empty()
        || name.len() > 160
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
    {
        return Err(GovernanceDagServiceError::Network(
            "IPFS multipart filename is not a bounded ASCII token".to_owned(),
        ));
    }
    let digest = hex::encode(blake3_array(bytes));
    let digest_prefix = &digest[..32];
    let boundary = (0_u8..=16)
        .map(|attempt| {
            if attempt == 0 {
                format!("{IPFS_MULTIPART_BOUNDARY_PREFIX}-{digest_prefix}")
            } else {
                format!("{IPFS_MULTIPART_BOUNDARY_PREFIX}-{digest_prefix}-{attempt}")
            }
        })
        .find(|candidate| {
            let marker = format!("--{candidate}");
            !bytes
                .windows(marker.len())
                .any(|window| window == marker.as_bytes())
        })
        .ok_or_else(|| {
            GovernanceDagServiceError::Network(
                "IPFS object conflicts with every deterministic multipart boundary".to_owned(),
            )
        })?;
    let prelude = format!(
        "--{boundary}\r\n\
         Content-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\n\
         Content-Type: application/vnd.ipld.raw\r\n\r\n"
    );
    let epilogue = format!("\r\n--{boundary}--\r\n");
    let capacity = prelude
        .len()
        .checked_add(bytes.len())
        .and_then(|length| length.checked_add(epilogue.len()))
        .ok_or_else(|| {
            GovernanceDagServiceError::Network(
                "IPFS multipart body length exceeds host limits".to_owned(),
            )
        })?;
    let mut body = Vec::with_capacity(capacity);
    body.extend_from_slice(prelude.as_bytes());
    body.extend_from_slice(bytes);
    body.extend_from_slice(epilogue.as_bytes());
    Ok((boundary, body))
}

async fn ipfs_pin(
    endpoint: &PinnedEndpoint,
    cid: &str,
    max_response_bytes: u64,
) -> Result<(), GovernanceDagServiceError> {
    let url = endpoint.ipfs_url("api/v0/pin/add", &[("arg", cid), ("recursive", "true")])?;
    let request = endpoint.request(Method::POST, url)?;
    let response = endpoint.execute(request, "IPFS pin request failed").await?;
    if !response.status().is_success() {
        let status = response.status();
        let _ = read_bounded_response(response, max_response_bytes).await;
        return Err(GovernanceDagServiceError::Network(format!(
            "IPFS pin returned HTTP {status}"
        )));
    }
    let _ = read_bounded_response(response, max_response_bytes).await?;
    Ok(())
}

async fn ipfs_verify_pin(
    endpoint: &PinnedEndpoint,
    cid: &str,
    max_response_bytes: u64,
) -> Result<(), GovernanceDagServiceError> {
    let url = endpoint.ipfs_url("api/v0/pin/ls", &[("arg", cid), ("type", "recursive")])?;
    let request = endpoint.request(Method::POST, url)?;
    let response = endpoint
        .execute(request, "IPFS pin verification failed")
        .await?;
    if !response.status().is_success() {
        let status = response.status();
        let _ = read_bounded_response(response, max_response_bytes).await;
        return Err(GovernanceDagServiceError::Network(format!(
            "IPFS pin verification returned HTTP {status}"
        )));
    }
    let body = read_bounded_response(response, max_response_bytes).await?;
    let value: JsonValue = json::from_slice(&body).map_err(|_| {
        GovernanceDagServiceError::Network("IPFS pin verification JSON is invalid".to_owned())
    })?;
    if value
        .get("Keys")
        .and_then(JsonValue::as_object)
        .is_none_or(|keys| !keys.contains_key(cid))
    {
        return Err(GovernanceDagServiceError::Network(
            "IPFS object is not recursively pinned".to_owned(),
        ));
    }
    Ok(())
}

async fn ipfs_cat(
    endpoint: &PinnedEndpoint,
    cid: &str,
    expected_max: u64,
    configured_max: u64,
) -> Result<Vec<u8>, GovernanceDagServiceError> {
    let url = endpoint.ipfs_url("api/v0/cat", &[("arg", cid)])?;
    let request = endpoint.request(Method::POST, url)?;
    let response = endpoint.execute(request, "IPFS cat request failed").await?;
    if !response.status().is_success() {
        let status = response.status();
        let _ = read_bounded_response(response, configured_max).await;
        return Err(GovernanceDagServiceError::Network(format!(
            "IPFS cat returned HTTP {status}"
        )));
    }
    read_bounded_response(response, expected_max.min(configured_max)).await
}

fn validate_remote_head(
    bytes: &[u8],
    source: &SourceSnapshot,
    config: &RuntimeConfig,
) -> Result<GovernanceDagHeadV1, GovernanceDagServiceError> {
    let head: GovernanceDagHeadV1 = decode_canonical(bytes, "public Governance DAG head")?;
    head.validate().map_err(|err| {
        GovernanceDagServiceError::Conflict(format!("public head is invalid: {err}"))
    })?;
    let source_block_count = u64::try_from(source.blocks.len()).map_err(|_| {
        GovernanceDagServiceError::State("source block count exceeds u64".to_owned())
    })?;
    if head.head_signature.algorithm != GovernanceSignatureAlgorithm::Ed25519
        || head.block_count == 0
        || head.block_count > source_block_count
    {
        return Err(GovernanceDagServiceError::Conflict(
            "public head algorithm or block count is incompatible with the source chain".to_owned(),
        ));
    }
    let block_count = usize::try_from(head.block_count).map_err(|_| {
        GovernanceDagServiceError::Conflict("public head count exceeds host limits".to_owned())
    })?;
    let blocks = source.blocks[..block_count]
        .iter()
        .map(|block| block.block.clone())
        .collect::<Vec<_>>();
    validate_source_head_chain(&head, &blocks).map_err(|err| {
        GovernanceDagServiceError::Conflict(format!(
            "public head is not a verified prefix of the local chain: {err}"
        ))
    })?;
    if head.generated_at
        > current_unix_timestamp_seconds().saturating_add(config.max_future_skew_secs)
    {
        return Err(GovernanceDagServiceError::Conflict(
            "public head is not a verified prefix of the local chain".to_owned(),
        ));
    }
    Ok(head)
}

async fn fetch_signed_http_head(
    endpoint: &PinnedEndpoint,
    max_response_bytes: u64,
) -> Result<PublicHead, GovernanceDagServiceError> {
    let request = endpoint.request(Method::GET, endpoint.url.clone())?;
    let response = endpoint.execute(request, "signed-head GET failed").await?;
    if response.status() == StatusCode::NOT_FOUND {
        let _ = read_bounded_response(response, max_response_bytes).await?;
        return Ok(PublicHead::Missing);
    }
    if !response.status().is_success() {
        let status = response.status();
        let _ = read_bounded_response(response, max_response_bytes).await;
        return Err(GovernanceDagServiceError::Network(format!(
            "signed-head GET returned HTTP {status}"
        )));
    }
    let etag = response
        .headers()
        .get(header::ETAG)
        .and_then(|value| value.to_str().ok())
        .filter(|value| value.starts_with('"') && value.ends_with('"'))
        .filter(|value| value.len() <= MAX_PUBLIC_TOKEN_BYTES)
        .ok_or_else(|| {
            GovernanceDagServiceError::Network("signed-head GET has no canonical ETag".to_owned())
        })?
        .to_owned();
    let bytes = read_bounded_response(response, max_response_bytes).await?;
    Ok(PublicHead::Present { bytes, token: etag })
}

async fn put_signed_http_head(
    endpoint: &PinnedEndpoint,
    bytes: &[u8],
    current: &PublicHead,
    allow_bootstrap: bool,
    max_response_bytes: u64,
) -> Result<PublicHead, GovernanceDagServiceError> {
    let mut request = endpoint
        .request(Method::PUT, endpoint.url.clone())?
        .header(header::CONTENT_TYPE, "application/vnd.iroha.norito")
        .body(bytes.to_vec());
    match current {
        PublicHead::Present { token, .. } => {
            request = request.header(header::IF_MATCH, token);
        }
        PublicHead::Missing if allow_bootstrap => {
            request = request.header(header::IF_NONE_MATCH, "*");
        }
        PublicHead::Missing => {
            return Err(GovernanceDagServiceError::Conflict(
                "public signed head is missing and bootstrap is disabled".to_owned(),
            ));
        }
    }
    let response = endpoint.execute(request, "signed-head PUT failed").await?;
    if matches!(
        response.status(),
        StatusCode::CONFLICT | StatusCode::PRECONDITION_FAILED
    ) {
        let _ = read_bounded_response(response, max_response_bytes).await;
        return Err(GovernanceDagServiceError::Conflict(
            "signed-head conditional update lost a concurrent-writer race".to_owned(),
        ));
    }
    if !response.status().is_success() {
        let status = response.status();
        let _ = read_bounded_response(response, max_response_bytes).await;
        return Err(GovernanceDagServiceError::Network(format!(
            "signed-head PUT returned HTTP {status}"
        )));
    }
    let _ = read_bounded_response(response, max_response_bytes).await?;
    let readback = fetch_signed_http_head(endpoint, max_response_bytes).await?;
    if !matches!(&readback, PublicHead::Present { bytes: observed, .. } if observed == bytes) {
        return Err(GovernanceDagServiceError::Conflict(
            "signed-head readback does not match the conditional update".to_owned(),
        ));
    }
    Ok(readback)
}

async fn resolve_ipns_head(
    ipfs: &PinnedEndpoint,
    name: &str,
    max_response_bytes: u64,
) -> Result<PublicHead, GovernanceDagServiceError> {
    let url = ipfs.ipfs_url(
        "api/v0/name/resolve",
        &[("arg", name), ("recursive", "true"), ("nocache", "true")],
    )?;
    let request = ipfs.request(Method::POST, url)?;
    let response = ipfs.execute(request, "IPNS resolve failed").await?;
    if !response.status().is_success() {
        let status = response.status();
        let body = read_bounded_response(response, max_response_bytes).await?;
        if is_authenticated_ipns_absence(status, &body) {
            return Ok(PublicHead::Missing);
        }
        return Err(GovernanceDagServiceError::Network(format!(
            "IPNS resolve returned HTTP {status}"
        )));
    }
    let body = read_bounded_response(response, max_response_bytes).await?;
    let value: JsonValue = json::from_slice(&body).map_err(|_| {
        GovernanceDagServiceError::Network("IPNS resolve JSON is invalid".to_owned())
    })?;
    let path = value
        .get("Path")
        .and_then(JsonValue::as_str)
        .and_then(|value| value.strip_prefix("/ipfs/"))
        .ok_or_else(|| {
            GovernanceDagServiceError::Network("IPNS resolve path is invalid".to_owned())
        })?;
    let cid = validate_ipfs_cid(path)?;
    let bytes = ipfs_cat(ipfs, &cid, max_response_bytes, max_response_bytes).await?;
    Ok(PublicHead::Present { bytes, token: cid })
}

fn is_authenticated_ipns_absence(status: StatusCode, body: &[u8]) -> bool {
    if status == StatusCode::NOT_FOUND {
        return true;
    }
    if status != StatusCode::INTERNAL_SERVER_ERROR {
        return false;
    }
    let Ok(value) = json::from_slice::<JsonValue>(body) else {
        return false;
    };
    let Some(object) = value.as_object() else {
        return false;
    };
    object.len() == 3
        && object
            .get("Message")
            .and_then(JsonValue::as_str)
            .is_some_and(|message| message == "could not resolve name")
        && object.get("Code").and_then(JsonValue::as_u64) == Some(0)
        && object
            .get("Type")
            .and_then(JsonValue::as_str)
            .is_some_and(|kind| kind == "error")
}

struct IpnsHeadPublishRequest<'a> {
    name: &'a str,
    key_name: &'a str,
    head_cid: &'a str,
    bytes: &'a [u8],
    initial: &'a PublicHead,
    allow_bootstrap: bool,
    max_response_bytes: u64,
}

async fn publish_ipns_head(
    ipfs: &PinnedEndpoint,
    request: IpnsHeadPublishRequest<'_>,
) -> Result<PublicHead, GovernanceDagServiceError> {
    let IpnsHeadPublishRequest {
        name,
        key_name,
        head_cid,
        bytes,
        initial,
        allow_bootstrap,
        max_response_bytes,
    } = request;
    let before = resolve_ipns_head(ipfs, name, max_response_bytes).await?;
    if public_head_identity(&before) != public_head_identity(initial) {
        return Err(GovernanceDagServiceError::Conflict(
            "IPNS name moved before publication".to_owned(),
        ));
    }
    if matches!(before, PublicHead::Missing) && !allow_bootstrap {
        return Err(GovernanceDagServiceError::Conflict(
            "IPNS name is unresolved and bootstrap is disabled".to_owned(),
        ));
    }
    let target = format!("/ipfs/{head_cid}");
    let url = ipfs.ipfs_url(
        "api/v0/name/publish",
        &[
            ("arg", target.as_str()),
            ("key", key_name),
            ("allow-offline", "false"),
            ("lifetime", "24h"),
        ],
    )?;
    let request = ipfs.request(Method::POST, url)?;
    let response = ipfs.execute(request, "IPNS publish failed").await?;
    if !response.status().is_success() {
        let status = response.status();
        let _ = read_bounded_response(response, max_response_bytes).await;
        return Err(GovernanceDagServiceError::Network(format!(
            "IPNS publish returned HTTP {status}"
        )));
    }
    let _ = read_bounded_response(response, max_response_bytes).await?;
    let after = resolve_ipns_head(ipfs, name, max_response_bytes).await?;
    if !matches!(&after, PublicHead::Present { bytes: observed, token } if observed == bytes && token == head_cid)
    {
        return Err(GovernanceDagServiceError::Conflict(
            "IPNS readback does not match the published head".to_owned(),
        ));
    }
    Ok(after)
}

fn public_head_identity(head: &PublicHead) -> Option<([u8; 32], String)> {
    match head {
        PublicHead::Missing => None,
        PublicHead::Present { bytes, token } => Some((blake3_array(bytes), token.clone())),
    }
}

fn public_head_digest(head: &PublicHead) -> Option<[u8; 32]> {
    match head {
        PublicHead::Missing => None,
        PublicHead::Present { bytes, .. } => Some(blake3_array(bytes)),
    }
}

impl Service {
    fn refresh_durable_state(&mut self) -> Result<(), GovernanceDagServiceError> {
        let (checkpoint, checkpoint_revision) = load_checkpoint(&self.checkpoint_store)?;
        if self.checkpoint.is_some() && checkpoint.is_none() {
            return Err(GovernanceDagServiceError::State(
                "sealed checkpoint store removed the active checkpoint".to_owned(),
            ));
        }
        if checkpoint
            .as_ref()
            .is_some_and(|checkpoint| checkpoint.generation < self.checkpoint_generation_floor)
        {
            return Err(GovernanceDagServiceError::State(
                "sealed checkpoint store rolled back below the process generation floor".to_owned(),
            ));
        }
        let (intent, intent_revision) = load_publish_intent(&self.checkpoint_store)?;
        if self.intent.is_some() && intent.is_none() {
            return Err(GovernanceDagServiceError::State(
                "sealed checkpoint store removed the active publish intent".to_owned(),
            ));
        }
        if intent
            .as_ref()
            .is_some_and(|intent| intent.generation < self.intent_generation_floor)
        {
            return Err(GovernanceDagServiceError::State(
                "sealed publish-intent store replayed an older generation".to_owned(),
            ));
        }
        self.checkpoint_generation_floor = checkpoint
            .as_ref()
            .map_or(self.checkpoint_generation_floor, |checkpoint| {
                checkpoint.generation
            });
        self.intent_generation_floor = intent
            .as_ref()
            .map_or(self.intent_generation_floor, |intent| intent.generation);
        self.checkpoint = checkpoint;
        self.checkpoint_revision = checkpoint_revision;
        self.intent = intent;
        self.intent_revision = intent_revision;
        Ok(())
    }

    fn assert_durable_state_unchanged(&self) -> Result<(), GovernanceDagServiceError> {
        let (_, checkpoint_revision) = load_checkpoint(&self.checkpoint_store)?;
        let (_, intent_revision) = load_publish_intent(&self.checkpoint_store)?;
        if checkpoint_revision != self.checkpoint_revision
            || intent_revision != self.intent_revision
        {
            return Err(GovernanceDagServiceError::State(
                "sealed checkpoint or publish intent changed during initial reconciliation"
                    .to_owned(),
            ));
        }
        Ok(())
    }

    async fn validate_initial_state(&mut self) -> Result<(), GovernanceDagServiceError> {
        self.refresh_durable_state()?;
        let source = load_committed_source_snapshot(&self.config, &self.checkpoint_store)?;
        validate_checkpoint_against_source(self.checkpoint.as_ref(), &source)?;
        if let Some(intent) = &self.intent {
            validate_intent_against_source(
                intent,
                self.checkpoint.as_ref(),
                &source,
                &self.config,
            )?;
        }

        // Initial reconciliation must not publish. It establishes that the
        // authenticated public head is one of the durable crash-recovery
        // states the first reconciliation is permitted to advance.
        let public = self.fetch_public_head().await?;
        if let PublicHead::Present { bytes, .. } = &public {
            validate_remote_head(bytes, &source, &self.config)?;
        } else if !self.config.allow_head_bootstrap {
            return Err(GovernanceDagServiceError::Conflict(
                "no public head exists and bootstrap is disabled".to_owned(),
            ));
        }
        self.assert_durable_state_unchanged()?;

        match (&self.checkpoint, &self.intent) {
            (Some(checkpoint), Some(intent))
                if checkpoint.generation == intent.generation
                    && checkpoint.head_block_cid == intent.target_head_block_cid =>
            {
                if checkpoint.head_bytes_blake3 != intent.target_head_blake3 {
                    return Err(GovernanceDagServiceError::State(
                        "checkpoint and publish intent disagree on the installed target head"
                            .to_owned(),
                    ));
                }
                require_public_matches_checkpoint(&public, checkpoint)
            }
            (checkpoint, Some(intent)) => {
                if let Some(checkpoint) = checkpoint
                    && intent.previous_public_head_blake3 != Some(checkpoint.head_bytes_blake3)
                {
                    return Err(GovernanceDagServiceError::State(
                        "publish intent predecessor does not match the authenticated checkpoint"
                            .to_owned(),
                    ));
                }
                let observed = public_head_digest(&public);
                if observed != intent.previous_public_head_blake3
                    && observed != Some(intent.target_head_blake3)
                {
                    return Err(GovernanceDagServiceError::Conflict(
                        "public head is neither the durable publish-intent predecessor nor target"
                            .to_owned(),
                    ));
                }
                Ok(())
            }
            (Some(checkpoint), None) => require_public_matches_checkpoint(&public, checkpoint),
            (None, None) => Ok(()),
        }
    }

    async fn fetch_public_head(&self) -> Result<PublicHead, GovernanceDagServiceError> {
        match &self.head_mode {
            HeadMode::SignedHttp(endpoint) => {
                fetch_signed_http_head(endpoint, self.config.max_response_bytes).await
            }
            HeadMode::Ipns { name, .. } => {
                resolve_ipns_head(&self.ipfs, name, self.config.max_response_bytes).await
            }
        }
    }

    async fn install_public_head(
        &self,
        bytes: &[u8],
        head_cid: &str,
        current: &PublicHead,
    ) -> Result<PublicHead, GovernanceDagServiceError> {
        match &self.head_mode {
            HeadMode::SignedHttp(endpoint) => {
                put_signed_http_head(
                    endpoint,
                    bytes,
                    current,
                    self.config.allow_head_bootstrap,
                    self.config.max_response_bytes,
                )
                .await
            }
            HeadMode::Ipns { name, key_name } => {
                publish_ipns_head(
                    &self.ipfs,
                    IpnsHeadPublishRequest {
                        name,
                        key_name,
                        head_cid,
                        bytes,
                        initial: current,
                        allow_bootstrap: self.config.allow_head_bootstrap,
                        max_response_bytes: self.config.max_response_bytes,
                    },
                )
                .await
            }
        }
    }

    async fn reconcile_once(&mut self) -> Result<(), GovernanceDagServiceError> {
        self.state_lock.verify().map_err(|error| {
            GovernanceDagServiceError::Filesystem(format!(
                "service lock binding changed before reconciliation: {error}"
            ))
        })?;
        self.config.revalidate_state_root()?;
        self.refresh_durable_state()?;
        let source = load_committed_source_snapshot(&self.config, &self.checkpoint_store)?;
        self.config.revalidate_state_root()?;
        validate_checkpoint_against_source(self.checkpoint.as_ref(), &source)?;
        if let Some(intent) = &self.intent {
            validate_intent_against_source(
                intent,
                self.checkpoint.as_ref(),
                &source,
                &self.config,
            )?;
        }

        if let Some(checkpoint) = &self.checkpoint
            && checkpoint.head_block_cid == source.head.head_block_cid
            && self.intent.is_none()
        {
            self.verify_steady_state(&source, checkpoint).await?;
            self.publish_api_snapshot(&source, checkpoint, false)
                .await?;
            return Ok(());
        }

        if self.intent.is_none() {
            let current = self.fetch_public_head().await?;
            if let PublicHead::Present { bytes, .. } = &current {
                validate_remote_head(bytes, &source, &self.config)?;
            } else if !self.config.allow_head_bootstrap {
                return Err(GovernanceDagServiceError::Conflict(
                    "no public head exists and bootstrap is disabled".to_owned(),
                ));
            }
            if let Some(checkpoint) = &self.checkpoint {
                require_public_matches_checkpoint(&current, checkpoint)?;
            }
            let previous_public_head_blake3 = match &current {
                PublicHead::Missing => None,
                PublicHead::Present { bytes, .. } => Some(blake3_array(bytes)),
            };
            let start = match self.checkpoint.as_ref() {
                Some(checkpoint) => usize::try_from(checkpoint.block_count).map_err(|_| {
                    GovernanceDagServiceError::State(
                        "checkpoint block count exceeds host limits".to_owned(),
                    )
                })?,
                None => 0,
            };
            let generation = match self.checkpoint.as_ref() {
                Some(checkpoint) => checkpoint.generation.checked_add(1).ok_or_else(|| {
                    GovernanceDagServiceError::State("checkpoint generation exhausted".to_owned())
                })?,
                None => 1,
            };
            let blocks = source.blocks[start..]
                .iter()
                .map(|block| {
                    Ok(IntentBlockV1 {
                        sequence: block.block.sequence,
                        governance_block_cid: block.block.block_cid.clone(),
                        governance_node_cid: block.block.node.node_cid.clone(),
                        payload_kind: block.payload_kind.clone(),
                        timestamp: block.block.timestamp,
                        encoded_blake3: block.encoded_blake3,
                        encoded_len: u64::try_from(block.bytes.len()).map_err(|_| {
                            GovernanceDagServiceError::State(
                                "source block length exceeds u64 while preparing intent".to_owned(),
                            )
                        })?,
                        ipfs_cid: None,
                    })
                })
                .collect::<Result<Vec<_>, GovernanceDagServiceError>>()?;
            if blocks.is_empty() {
                return Err(GovernanceDagServiceError::State(
                    "source head changed without adding a block".to_owned(),
                ));
            }
            let intent = PublishIntentBodyV1 {
                version: PUBLISH_INTENT_VERSION_V1,
                generation,
                target_head_block_cid: source.head.head_block_cid.clone(),
                target_block_count: source.head.block_count,
                target_head_bytes: source.head_bytes.clone(),
                target_head_blake3: blake3_array(&source.head_bytes),
                target_source_index_blake3: source.index_blake3,
                previous_public_head_blake3,
                created_at_unix: current_unix_timestamp_seconds(),
                blocks,
                head_ipfs_cid: None,
            };
            self.intent_revision = Some(save_publish_intent(
                &self.checkpoint_store,
                self.intent_revision,
                &intent,
            )?);
            self.intent_generation_floor = intent.generation;
            self.intent = Some(intent);
        }

        let mut intent = self.intent.take().ok_or_else(|| {
            GovernanceDagServiceError::State(
                "durable publish intent disappeared before execution".to_owned(),
            )
        })?;
        if let Some(checkpoint) = &self.checkpoint
            && checkpoint.generation == intent.generation
            && checkpoint.head_block_cid == intent.target_head_block_cid
        {
            let current = self.fetch_public_head().await?;
            require_public_matches_checkpoint(&current, checkpoint)?;
            verify_or_recover_mirror_file(&self.config, checkpoint, &source)?;
            delete_publish_intent(&self.checkpoint_store, self.intent_revision)?;
            self.intent_revision = None;
            self.intent = None;
            self.publish_api_snapshot(&source, checkpoint, false)
                .await?;
            return Ok(());
        }

        let mut published_bytes = 0_u64;
        let mut pin_lag = 0_u64;
        for position in 0..intent.blocks.len() {
            if intent.blocks[position].ipfs_cid.is_some() {
                continue;
            }
            let sequence = usize::try_from(intent.blocks[position].sequence).map_err(|_| {
                GovernanceDagServiceError::State("intent sequence exceeds host limits".to_owned())
            })?;
            let source_block = source.blocks.get(sequence).ok_or_else(|| {
                GovernanceDagServiceError::State(
                    "intent block no longer exists in the source".to_owned(),
                )
            })?;
            let cid = ipfs_add_verified(
                &self.ipfs,
                &format!(
                    "governance-dag-block-{:020}.to",
                    source_block.block.sequence
                ),
                &source_block.bytes,
                self.config.max_request_bytes,
                self.config.max_response_bytes,
            )
            .await?;
            intent.blocks[position].ipfs_cid = Some(cid);
            published_bytes = published_bytes.saturating_add(source_block.bytes.len() as u64);
            pin_lag = pin_lag
                .max(current_unix_timestamp_seconds().saturating_sub(source_block.block.timestamp));
            self.intent_revision = Some(save_publish_intent(
                &self.checkpoint_store,
                self.intent_revision,
                &intent,
            )?);
            self.intent_generation_floor = intent.generation;
        }
        if intent.head_ipfs_cid.is_none() {
            let cid = ipfs_add_verified(
                &self.ipfs,
                "governance-dag-head.to",
                &intent.target_head_bytes,
                self.config.max_request_bytes,
                self.config.max_response_bytes,
            )
            .await?;
            published_bytes = published_bytes.saturating_add(intent.target_head_bytes.len() as u64);
            intent.head_ipfs_cid = Some(cid);
            self.intent_revision = Some(save_publish_intent(
                &self.checkpoint_store,
                self.intent_revision,
                &intent,
            )?);
            self.intent_generation_floor = intent.generation;
        }
        let head_ipfs_cid = intent.head_ipfs_cid.clone().ok_or_else(|| {
            GovernanceDagServiceError::State(
                "head IPFS CID is missing after verified publication".to_owned(),
            )
        })?;

        let current = self.fetch_public_head().await?;
        if let PublicHead::Present { bytes, .. } = &current {
            validate_remote_head(bytes, &source, &self.config)?;
        }
        let current_digest = public_head_digest(&current);
        let target_already_installed = current_digest == Some(intent.target_head_blake3);
        if !target_already_installed && current_digest != intent.previous_public_head_blake3 {
            self.intent = Some(intent);
            return Err(GovernanceDagServiceError::Conflict(
                "public head moved away from the durable publish intent".to_owned(),
            ));
        }
        let installed = if target_already_installed {
            current
        } else {
            self.install_public_head(&intent.target_head_bytes, &head_ipfs_cid, &current)
                .await?
        };
        let public_token = match &installed {
            PublicHead::Present { bytes, token }
                if blake3_array(bytes) == intent.target_head_blake3 =>
            {
                token.clone()
            }
            _ => {
                self.intent = Some(intent);
                return Err(GovernanceDagServiceError::Conflict(
                    "public head installation did not converge".to_owned(),
                ));
            }
        };

        let published_blocks = merge_published_blocks(
            self.checkpoint.as_ref(),
            &intent,
            &source,
            self.config.mirror_max_entries,
            self.config.mirror_max_bytes,
        )?;
        let published_at = current_unix_timestamp_seconds();
        let mirror = mirror_index_value(
            &source,
            &published_blocks,
            intent.generation,
            &head_ipfs_cid,
            &public_token,
            published_at,
        )?;
        let mirror_bytes = json::to_json_pretty(&mirror)
            .map_err(|err| {
                GovernanceDagServiceError::State(format!("mirror JSON encode failed: {err}"))
            })?
            .into_bytes();
        self.config.revalidate_state_root()?;
        write_rooted_atomic_secret(
            &self.config.state_root_guard,
            Path::new(MIRROR_INDEX_FILE),
            &mirror_bytes,
        )?;
        self.config.revalidate_state_root()?;
        let checkpoint = CheckpointBodyV1 {
            version: CHECKPOINT_VERSION_V1,
            generation: intent.generation,
            head_block_cid: intent.target_head_block_cid.clone(),
            block_count: intent.target_block_count,
            head_bytes_blake3: intent.target_head_blake3,
            head_ipfs_cid,
            public_head_token: public_token,
            source_index_blake3: intent.target_source_index_blake3,
            mirror_blake3: blake3_array(&mirror_bytes),
            published_at_unix: published_at,
            mirror_blocks: published_blocks,
        };
        self.checkpoint_revision = Some(save_checkpoint(
            &self.checkpoint_store,
            self.checkpoint_revision,
            &checkpoint,
        )?);
        self.checkpoint_generation_floor = checkpoint.generation;
        delete_publish_intent(&self.checkpoint_store, self.intent_revision)?;
        self.intent_revision = None;
        self.checkpoint = Some(checkpoint.clone());
        self.intent = None;
        {
            let mut state = self.api.0.write().await;
            state.metrics.publish_success_total =
                state.metrics.publish_success_total.saturating_add(1);
            state.metrics.published_bytes_total = state
                .metrics
                .published_bytes_total
                .saturating_add(published_bytes);
            state.metrics.last_publish_timestamp_seconds = published_at;
            state.metrics.ipfs_pin_lag_seconds = pin_lag;
            if matches!(&self.head_mode, HeadMode::Ipns { .. }) {
                state.metrics.ipns_update_success_total =
                    state.metrics.ipns_update_success_total.saturating_add(1);
                state.metrics.last_ipns_update_timestamp_seconds = published_at;
            }
        }
        self.publish_api_snapshot(&source, &checkpoint, true).await
    }

    async fn verify_steady_state(
        &self,
        source: &SourceSnapshot,
        checkpoint: &CheckpointBodyV1,
    ) -> Result<(), GovernanceDagServiceError> {
        let public = self.fetch_public_head().await?;
        require_public_matches_checkpoint(&public, checkpoint)?;
        if let PublicHead::Present { bytes, .. } = &public {
            validate_remote_head(bytes, source, &self.config)?;
        }
        ipfs_verify_pin(
            &self.ipfs,
            &checkpoint.head_ipfs_cid,
            self.config.max_response_bytes,
        )
        .await?;
        let public_bytes = match public {
            PublicHead::Present { bytes, .. } => bytes,
            PublicHead::Missing => {
                return Err(GovernanceDagServiceError::Conflict(
                    "public head disappeared while verifying the checkpoint".to_owned(),
                ));
            }
        };
        let readback = ipfs_cat(
            &self.ipfs,
            &checkpoint.head_ipfs_cid,
            public_bytes.len() as u64,
            self.config.max_response_bytes,
        )
        .await?;
        if readback != public_bytes {
            return Err(GovernanceDagServiceError::State(
                "checkpoint head IPFS readback drifted".to_owned(),
            ));
        }
        verify_or_recover_mirror_file(&self.config, checkpoint, source)
    }

    async fn publish_api_snapshot(
        &self,
        source: &SourceSnapshot,
        checkpoint: &CheckpointBodyV1,
        just_published: bool,
    ) -> Result<(), GovernanceDagServiceError> {
        self.config.revalidate_state_root()?;
        let bytes = read_rooted_file(
            &self.config.state_root_guard,
            Path::new(MIRROR_INDEX_FILE),
            MUTABLE_STATE_MAX_BYTES,
            true,
        )?
        .into_bytes();
        self.config.revalidate_state_root()?;
        let mirror: JsonValue = json::from_slice(&bytes).map_err(|err| {
            GovernanceDagServiceError::State(format!("mirror JSON decode failed: {err}"))
        })?;
        let mut state = self.api.0.write().await;
        state.live = true;
        state.ready = true;
        state.last_error = None;
        state.mirror = Some(mirror);
        state.checkpoint = Some(checkpoint.clone());
        state.metrics.backlog = source
            .head
            .block_count
            .saturating_sub(checkpoint.block_count);
        state.metrics.head_age_seconds =
            current_unix_timestamp_seconds().saturating_sub(source.head.generated_at);
        state.metrics.mirror_drift = 0;
        if !just_published && state.metrics.last_publish_timestamp_seconds == 0 {
            state.metrics.last_publish_timestamp_seconds = checkpoint.published_at_unix;
        }
        Ok(())
    }
}

fn validate_checkpoint_against_source(
    checkpoint: Option<&CheckpointBodyV1>,
    source: &SourceSnapshot,
) -> Result<(), GovernanceDagServiceError> {
    let Some(checkpoint) = checkpoint else {
        return Ok(());
    };
    let source_block_count = u64::try_from(source.blocks.len()).map_err(|_| {
        GovernanceDagServiceError::State("source block count exceeds u64".to_owned())
    })?;
    if checkpoint.block_count > source_block_count {
        return Err(GovernanceDagServiceError::Conflict(
            "source chain rolled back behind the authenticated checkpoint".to_owned(),
        ));
    }
    if checkpoint.block_count == source_block_count
        && checkpoint.source_index_blake3 != source.index_blake3
    {
        return Err(GovernanceDagServiceError::Conflict(
            "authenticated checkpoint source-index digest does not match the verified source"
                .to_owned(),
        ));
    }
    let position = usize::try_from(checkpoint.block_count - 1).map_err(|_| {
        GovernanceDagServiceError::State("checkpoint count exceeds host limits".to_owned())
    })?;
    if source.blocks[position].block.block_cid != checkpoint.head_block_cid {
        return Err(GovernanceDagServiceError::Conflict(
            "source chain forked from the authenticated checkpoint".to_owned(),
        ));
    }
    for published in &checkpoint.mirror_blocks {
        let position = usize::try_from(published.sequence).map_err(|_| {
            GovernanceDagServiceError::State("mirror sequence exceeds host limits".to_owned())
        })?;
        let source_block = source.blocks.get(position).ok_or_else(|| {
            GovernanceDagServiceError::Conflict(
                "checkpoint mirror points outside the source chain".to_owned(),
            )
        })?;
        let source_encoded_len = u64::try_from(source_block.bytes.len()).map_err(|_| {
            GovernanceDagServiceError::State("source block length exceeds u64".to_owned())
        })?;
        if source_block.block.block_cid != published.governance_block_cid
            || source_block.block.node.node_cid != published.governance_node_cid
            || source_block.payload_kind != published.payload_kind
            || source_block.encoded_blake3 != published.encoded_blake3
            || source_encoded_len != published.encoded_len
        {
            return Err(GovernanceDagServiceError::Conflict(
                "checkpoint mirror no longer matches the verified source chain".to_owned(),
            ));
        }
    }
    Ok(())
}

fn validate_intent_against_source(
    intent: &PublishIntentBodyV1,
    checkpoint: Option<&CheckpointBodyV1>,
    source: &SourceSnapshot,
    config: &RuntimeConfig,
) -> Result<(), GovernanceDagServiceError> {
    validate_publish_intent(intent)?;
    let source_block_count = u64::try_from(source.blocks.len()).map_err(|_| {
        GovernanceDagServiceError::State("source block count exceeds u64".to_owned())
    })?;
    if intent.target_block_count > source_block_count {
        return Err(GovernanceDagServiceError::Conflict(
            "source rolled back behind the durable publish intent".to_owned(),
        ));
    }
    if intent.target_block_count == source_block_count
        && intent.target_source_index_blake3 != source.index_blake3
    {
        return Err(GovernanceDagServiceError::Conflict(
            "durable publish-intent source-index digest does not match the verified source"
                .to_owned(),
        ));
    }
    let target_position = usize::try_from(intent.target_block_count - 1).map_err(|_| {
        GovernanceDagServiceError::State("intent count exceeds host limits".to_owned())
    })?;
    if source.blocks[target_position].block.block_cid != intent.target_head_block_cid
        || blake3_array(&intent.target_head_bytes) != intent.target_head_blake3
    {
        return Err(GovernanceDagServiceError::Conflict(
            "source forked from the durable publish intent".to_owned(),
        ));
    }
    let target_head = validate_remote_head(&intent.target_head_bytes, source, config)?;
    if target_head.block_count != intent.target_block_count
        || target_head.head_block_cid != intent.target_head_block_cid
    {
        return Err(GovernanceDagServiceError::State(
            "durable intent head metadata is inconsistent".to_owned(),
        ));
    }
    let expected_generation = match checkpoint {
        Some(checkpoint) if checkpoint.head_block_cid == intent.target_head_block_cid => {
            checkpoint.generation
        }
        Some(checkpoint) => checkpoint.generation.checked_add(1).ok_or_else(|| {
            GovernanceDagServiceError::State("checkpoint generation exhausted".to_owned())
        })?,
        None => 1,
    };
    if intent.generation != expected_generation {
        return Err(GovernanceDagServiceError::State(
            "publish intent generation is not monotonic".to_owned(),
        ));
    }
    for block in &intent.blocks {
        let position = usize::try_from(block.sequence).map_err(|_| {
            GovernanceDagServiceError::State("intent sequence exceeds host limits".to_owned())
        })?;
        let source_block = source.blocks.get(position).ok_or_else(|| {
            GovernanceDagServiceError::Conflict("intent block is absent from the source".to_owned())
        })?;
        let source_encoded_len = u64::try_from(source_block.bytes.len()).map_err(|_| {
            GovernanceDagServiceError::State("source block length exceeds u64".to_owned())
        })?;
        if source_block.block.block_cid != block.governance_block_cid
            || source_block.block.node.node_cid != block.governance_node_cid
            || source_block.payload_kind != block.payload_kind
            || source_block.encoded_blake3 != block.encoded_blake3
            || source_encoded_len != block.encoded_len
        {
            return Err(GovernanceDagServiceError::Conflict(
                "durable intent block no longer matches source bytes".to_owned(),
            ));
        }
    }
    Ok(())
}

fn require_public_matches_checkpoint(
    public: &PublicHead,
    checkpoint: &CheckpointBodyV1,
) -> Result<(), GovernanceDagServiceError> {
    match public {
        PublicHead::Present { bytes, .. }
            if blake3_array(bytes) == checkpoint.head_bytes_blake3 =>
        {
            Ok(())
        }
        PublicHead::Missing => Err(GovernanceDagServiceError::Conflict(
            "public head disappeared after an authenticated checkpoint".to_owned(),
        )),
        PublicHead::Present { .. } => Err(GovernanceDagServiceError::Conflict(
            "public head diverges from the authenticated checkpoint".to_owned(),
        )),
    }
}

fn merge_published_blocks(
    checkpoint: Option<&CheckpointBodyV1>,
    intent: &PublishIntentBodyV1,
    source: &SourceSnapshot,
    max_entries: usize,
    max_bytes: u64,
) -> Result<Vec<PublishedBlockV1>, GovernanceDagServiceError> {
    let mut by_sequence = BTreeMap::<u64, PublishedBlockV1>::new();
    if let Some(checkpoint) = checkpoint {
        for block in &checkpoint.mirror_blocks {
            by_sequence.insert(block.sequence, block.clone());
        }
    }
    for block in &intent.blocks {
        let ipfs_cid = block.ipfs_cid.clone().ok_or_else(|| {
            GovernanceDagServiceError::State(
                "intent block was not pinned before checkpointing".to_owned(),
            )
        })?;
        by_sequence.insert(
            block.sequence,
            PublishedBlockV1 {
                sequence: block.sequence,
                governance_block_cid: block.governance_block_cid.clone(),
                governance_node_cid: block.governance_node_cid.clone(),
                payload_kind: block.payload_kind.clone(),
                timestamp: block.timestamp,
                encoded_blake3: block.encoded_blake3,
                encoded_len: block.encoded_len,
                ipfs_cid,
            },
        );
    }
    if max_entries == 0 || max_bytes == 0 {
        return Err(GovernanceDagServiceError::State(
            "mirror retention bounds must be non-zero".to_owned(),
        ));
    }
    let mut retained_sequences = Vec::new();
    let mut retained_bytes = 0_u64;
    for source_block in source.blocks.iter().rev() {
        if retained_sequences.len() == max_entries {
            break;
        }
        let encoded_len = u64::try_from(source_block.bytes.len()).map_err(|_| {
            GovernanceDagServiceError::State("source block length exceeds u64".to_owned())
        })?;
        let next = retained_bytes.checked_add(encoded_len).ok_or_else(|| {
            GovernanceDagServiceError::State("mirror byte count overflow".to_owned())
        })?;
        if next > max_bytes {
            if retained_sequences.is_empty() {
                return Err(GovernanceDagServiceError::State(
                    "the head block alone exceeds mirror_max_bytes".to_owned(),
                ));
            }
            break;
        }
        retained_sequences.push(source_block.block.sequence);
        retained_bytes = next;
    }
    retained_sequences.reverse();
    retained_sequences
        .into_iter()
        .map(|sequence| {
            by_sequence.get(&sequence).cloned().ok_or_else(|| {
                GovernanceDagServiceError::State(
                    "retained source suffix has no authenticated IPFS mapping".to_owned(),
                )
            })
        })
        .collect()
}

fn mirror_index_value(
    source: &SourceSnapshot,
    blocks: &[PublishedBlockV1],
    generation: u64,
    head_ipfs_cid: &str,
    public_token: &str,
    published_at: u64,
) -> Result<JsonValue, GovernanceDagServiceError> {
    if blocks.is_empty() {
        return Err(GovernanceDagServiceError::State(
            "mirror index cannot be empty".to_owned(),
        ));
    }
    let mut block_values = Vec::with_capacity(blocks.len());
    let mut by_block_cid = JsonMap::new();
    let mut by_node_cid = JsonMap::new();
    let mut by_digest = JsonMap::new();
    let mut by_kind_positions = BTreeMap::<String, Vec<JsonValue>>::new();
    for (position, block) in blocks.iter().enumerate() {
        let block_cid_hex = hex::encode(&block.governance_block_cid);
        let node_cid_hex = hex::encode(&block.governance_node_cid);
        let digest_hex = hex::encode(block.encoded_blake3);
        by_block_cid.insert(block_cid_hex.clone(), JsonValue::from(position as u64));
        by_node_cid.insert(node_cid_hex.clone(), JsonValue::from(position as u64));
        by_digest.insert(digest_hex.clone(), JsonValue::from(position as u64));
        by_kind_positions
            .entry(block.payload_kind.clone())
            .or_default()
            .push(JsonValue::from(position as u64));
        let mut value = JsonMap::new();
        value.insert("position".into(), JsonValue::from(position as u64));
        value.insert("sequence".into(), JsonValue::from(block.sequence));
        value.insert("timestamp".into(), JsonValue::from(block.timestamp));
        value.insert(
            "payload_kind".into(),
            JsonValue::from(block.payload_kind.clone()),
        );
        value.insert("block_cid_hex".into(), JsonValue::from(block_cid_hex));
        value.insert("node_cid_hex".into(), JsonValue::from(node_cid_hex));
        value.insert("blake3".into(), JsonValue::from(digest_hex));
        value.insert("encoded_len".into(), JsonValue::from(block.encoded_len));
        value.insert("ipfs_cid".into(), JsonValue::from(block.ipfs_cid.clone()));
        block_values.push(JsonValue::Object(value));
    }
    let by_kind = by_kind_positions
        .into_iter()
        .map(|(kind, positions)| (kind, JsonValue::Array(positions)))
        .collect::<JsonMap>();
    let mut head = JsonMap::new();
    head.insert(
        "head_block_cid_hex".into(),
        JsonValue::from(hex::encode(&source.head.head_block_cid)),
    );
    head.insert(
        "block_count".into(),
        JsonValue::from(source.head.block_count),
    );
    head.insert(
        "generated_at".into(),
        JsonValue::from(source.head.generated_at),
    );
    head.insert("ipfs_cid".into(), JsonValue::from(head_ipfs_cid));
    head.insert("public_token".into(), JsonValue::from(public_token));
    head.insert(
        "blake3".into(),
        JsonValue::from(hex::encode(blake3_array(&source.head_bytes))),
    );
    let mut root = JsonMap::new();
    root.insert("schema".into(), JsonValue::from(MIRROR_INDEX_SCHEMA));
    root.insert("generation".into(), JsonValue::from(generation));
    root.insert("generated_at".into(), JsonValue::from(published_at));
    root.insert("head".into(), JsonValue::Object(head));
    root.insert(
        "block_count".into(),
        JsonValue::from(source.head.block_count),
    );
    root.insert(
        "indexed_block_count".into(),
        JsonValue::from(block_values.len() as u64),
    );
    root.insert("blocks".into(), JsonValue::Array(block_values));
    root.insert("by_block_cid_hex".into(), JsonValue::Object(by_block_cid));
    root.insert("by_node_cid_hex".into(), JsonValue::Object(by_node_cid));
    root.insert("by_encoded_blake3".into(), JsonValue::Object(by_digest));
    root.insert("by_payload_kind".into(), JsonValue::Object(by_kind));
    Ok(JsonValue::Object(root))
}

fn verify_mirror_file(
    config: &RuntimeConfig,
    checkpoint: &CheckpointBodyV1,
) -> Result<(), GovernanceDagServiceError> {
    config.revalidate_state_root()?;
    let bytes = read_rooted_file(
        &config.state_root_guard,
        Path::new(MIRROR_INDEX_FILE),
        MUTABLE_STATE_MAX_BYTES,
        true,
    )?
    .into_bytes();
    config.revalidate_state_root()?;
    if blake3_array(&bytes) != checkpoint.mirror_blake3 {
        return Err(GovernanceDagServiceError::State(
            "mirror index digest does not match the authenticated checkpoint".to_owned(),
        ));
    }
    let value: JsonValue = json::from_slice(&bytes).map_err(|err| {
        GovernanceDagServiceError::State(format!("mirror index JSON is invalid: {err}"))
    })?;
    let expected_head_cid = hex::encode(&checkpoint.head_block_cid);
    if value.get("schema").and_then(JsonValue::as_str) != Some(MIRROR_INDEX_SCHEMA)
        || value.get("generation").and_then(JsonValue::as_u64) != Some(checkpoint.generation)
        || value
            .get("head")
            .and_then(|head| head.get("head_block_cid_hex"))
            .and_then(JsonValue::as_str)
            != Some(expected_head_cid.as_str())
    {
        return Err(GovernanceDagServiceError::State(
            "mirror index metadata is inconsistent with the checkpoint".to_owned(),
        ));
    }
    Ok(())
}

fn verify_or_recover_mirror_file(
    config: &RuntimeConfig,
    checkpoint: &CheckpointBodyV1,
    source: &SourceSnapshot,
) -> Result<(), GovernanceDagServiceError> {
    config.revalidate_state_root()?;
    match config
        .state_root_guard
        .rooted_directory()
        .private_file_identity(OsStr::new(MIRROR_INDEX_FILE))
    {
        Ok(Some(_)) => return verify_mirror_file(config, checkpoint),
        Ok(None) => {}
        Err(error) => {
            return Err(GovernanceDagServiceError::Filesystem(format!(
                "cannot inspect rooted mirror index during recovery: {error}"
            )));
        }
    }
    config.revalidate_state_root()?;
    if source.head.head_block_cid != checkpoint.head_block_cid
        || source.head.block_count != checkpoint.block_count
        || blake3_array(&source.head_bytes) != checkpoint.head_bytes_blake3
    {
        return Err(GovernanceDagServiceError::State(
            "missing mirror cannot be rebuilt from a source at a different head".to_owned(),
        ));
    }
    let mirror = mirror_index_value(
        source,
        &checkpoint.mirror_blocks,
        checkpoint.generation,
        &checkpoint.head_ipfs_cid,
        &checkpoint.public_head_token,
        checkpoint.published_at_unix,
    )?;
    let bytes = json::to_json_pretty(&mirror)
        .map_err(|err| {
            GovernanceDagServiceError::State(format!("mirror recovery encode failed: {err}"))
        })?
        .into_bytes();
    if blake3_array(&bytes) != checkpoint.mirror_blake3 {
        return Err(GovernanceDagServiceError::State(
            "deterministic mirror recovery does not match the checkpoint digest".to_owned(),
        ));
    }
    config.revalidate_state_root()?;
    write_rooted_atomic_secret(
        &config.state_root_guard,
        Path::new(MIRROR_INDEX_FILE),
        &bytes,
    )?;
    config.revalidate_state_root()?;
    verify_mirror_file(config, checkpoint)
}

fn service_router(state: ApiState) -> Router {
    Router::new()
        .route("/healthz", get(health_handler))
        .route("/readyz", get(readiness_handler))
        .route("/metrics", get(metrics_handler))
        .route(
            "/v1/sorafs/governance/dag/dashboard",
            get(dashboard_handler),
        )
        .route("/v1/sorafs/governance/dag/head", get(head_handler))
        .route(
            "/v1/sorafs/governance/dag/blocks/{block_cid_hex}",
            get(block_handler),
        )
        .route(
            "/v1/sorafs/governance/dag/nodes/{node_cid_hex}",
            get(node_handler),
        )
        .route(
            "/v1/sorafs/governance/dag/digests/{encoded_blake3_hex}",
            get(digest_handler),
        )
        .route(
            "/v1/sorafs/governance/dag/checkpoint",
            get(checkpoint_handler),
        )
        .with_state(state)
}

async fn health_handler(State(state): State<ApiState>) -> Response {
    let snapshot = state.0.read().await;
    let mut value = JsonMap::new();
    value.insert(
        "schema".into(),
        JsonValue::from("sorafs.governance_dag.health.v1"),
    );
    value.insert("live".into(), JsonValue::from(snapshot.live));
    json_response(
        if snapshot.live {
            StatusCode::OK
        } else {
            StatusCode::SERVICE_UNAVAILABLE
        },
        JsonValue::Object(value),
        &HeaderMap::new(),
    )
}

async fn readiness_handler(State(state): State<ApiState>) -> Response {
    let snapshot = state.0.read().await;
    let mut value = JsonMap::new();
    value.insert(
        "schema".into(),
        JsonValue::from("sorafs.governance_dag.readiness.v1"),
    );
    value.insert("ready".into(), JsonValue::from(snapshot.ready));
    value.insert(
        "error".into(),
        snapshot
            .last_error
            .as_ref()
            .map_or(JsonValue::Null, |error| JsonValue::from(error.clone())),
    );
    json_response(
        if snapshot.ready {
            StatusCode::OK
        } else {
            StatusCode::SERVICE_UNAVAILABLE
        },
        JsonValue::Object(value),
        &HeaderMap::new(),
    )
}

async fn metrics_handler(State(state): State<ApiState>) -> Response {
    let snapshot = state.0.read().await;
    let metrics = snapshot.metrics.clone();
    let mut body = format!(
        "# TYPE sorafs_governance_dag_publish_total counter\n\
sorafs_governance_dag_publish_total{{sink=\"ipfs\",result=\"success\"}} {}\n\
sorafs_governance_dag_publish_total{{sink=\"ipfs\",result=\"failure\"}} {}\n\
# TYPE sorafs_governance_dag_published_bytes_total counter\n\
sorafs_governance_dag_published_bytes_total{{sink=\"ipfs\"}} {}\n\
# TYPE sorafs_governance_dag_last_publish_timestamp_seconds gauge\n\
sorafs_governance_dag_last_publish_timestamp_seconds{{sink=\"public\"}} {}\n\
# TYPE sorafs_governance_dag_backlog gauge\n\
sorafs_governance_dag_backlog{{sink=\"ipfs\"}} {}\n\
# TYPE sorafs_governance_dag_head_age_seconds gauge\n\
sorafs_governance_dag_head_age_seconds{{sink=\"public\"}} {}\n\
# TYPE sorafs_governance_dag_ipfs_pin_lag_seconds gauge\n\
sorafs_governance_dag_ipfs_pin_lag_seconds {}\n\
# TYPE sorafs_governance_dag_ipns_update_total counter\n\
sorafs_governance_dag_ipns_update_total{{result=\"success\"}} {}\n\
sorafs_governance_dag_ipns_update_total{{result=\"failure\"}} {}\n\
# TYPE sorafs_governance_dag_last_ipns_update_timestamp_seconds gauge\n\
sorafs_governance_dag_last_ipns_update_timestamp_seconds {}\n\
# TYPE sorafs_governance_dag_validation_failure_total counter\n\
sorafs_governance_dag_validation_failure_total {}\n\
# TYPE sorafs_governance_dag_mirror_drift gauge\n\
sorafs_governance_dag_mirror_drift {}\n",
        metrics.publish_success_total,
        metrics.publish_failure_total,
        metrics.published_bytes_total,
        metrics.last_publish_timestamp_seconds,
        metrics.backlog,
        metrics.head_age_seconds,
        metrics.ipfs_pin_lag_seconds,
        metrics.ipns_update_success_total,
        metrics.ipns_update_failure_total,
        metrics.last_ipns_update_timestamp_seconds,
        metrics.validation_failure_total,
        metrics.mirror_drift,
    );
    let mut kind_counts = BTreeMap::<String, u64>::new();
    if let Some(blocks) = snapshot
        .mirror
        .as_ref()
        .and_then(|mirror| mirror.get("blocks"))
        .and_then(JsonValue::as_array)
    {
        for block in blocks {
            if let Some(kind) = block.get("payload_kind").and_then(JsonValue::as_str) {
                let count = kind_counts.entry(kind.to_owned()).or_default();
                *count = count.saturating_add(1);
            }
        }
    }
    body.push_str("# TYPE sorafs_governance_dag_blocks gauge\n");
    for (kind, count) in kind_counts {
        body.push_str(&format!(
            "sorafs_governance_dag_blocks{{payload_kind=\"{kind}\"}} {count}\n"
        ));
    }
    drop(snapshot);
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = StatusCode::OK;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; version=0.0.4"),
    );
    response
}

async fn dashboard_handler(State(state): State<ApiState>, headers: HeaderMap) -> Response {
    let snapshot = state.0.read().await;
    let Some(mirror) = &snapshot.mirror else {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "mirror is not ready");
    };
    let blocks = mirror
        .get("blocks")
        .and_then(JsonValue::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut counts = BTreeMap::<String, u64>::new();
    for block in blocks {
        if let Some(kind) = block.get("payload_kind").and_then(JsonValue::as_str) {
            let count = counts.entry(kind.to_owned()).or_default();
            *count = count.saturating_add(1);
        }
    }
    let counts = counts
        .into_iter()
        .map(|(kind, count)| (kind, JsonValue::from(count)))
        .collect::<JsonMap>();
    let mut value = JsonMap::new();
    value.insert(
        "schema".into(),
        JsonValue::from("sorafs.governance_dag.dashboard.v1"),
    );
    value.insert(
        "head".into(),
        mirror.get("head").cloned().unwrap_or(JsonValue::Null),
    );
    value.insert(
        "block_count".into(),
        mirror
            .get("block_count")
            .cloned()
            .unwrap_or(JsonValue::Null),
    );
    value.insert(
        "indexed_block_count".into(),
        JsonValue::from(blocks.len() as u64),
    );
    value.insert("payload_kind_counts".into(), JsonValue::Object(counts));
    json_response(StatusCode::OK, JsonValue::Object(value), &headers)
}

async fn head_handler(State(state): State<ApiState>, headers: HeaderMap) -> Response {
    let snapshot = state.0.read().await;
    let Some(head) = snapshot
        .mirror
        .as_ref()
        .and_then(|mirror| mirror.get("head"))
        .cloned()
    else {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "mirror is not ready");
    };
    let mut value = JsonMap::new();
    value.insert(
        "schema".into(),
        JsonValue::from("sorafs.governance_dag.head.v1"),
    );
    value.insert("head".into(), head);
    json_response(StatusCode::OK, JsonValue::Object(value), &headers)
}

async fn block_handler(
    State(state): State<ApiState>,
    headers: HeaderMap,
    AxumPath(cid): AxumPath<String>,
) -> Response {
    lookup_handler(state, headers, cid, "block_cid_hex", "block").await
}

async fn node_handler(
    State(state): State<ApiState>,
    headers: HeaderMap,
    AxumPath(cid): AxumPath<String>,
) -> Response {
    lookup_handler(state, headers, cid, "node_cid_hex", "node").await
}

async fn lookup_handler(
    state: ApiState,
    headers: HeaderMap,
    cid: String,
    field: &str,
    query: &str,
) -> Response {
    if !is_canonical_digest_hex(&cid) {
        return json_error(
            StatusCode::BAD_REQUEST,
            "lookup CID must be lowercase 32-byte hex",
        );
    }
    let snapshot = state.0.read().await;
    let block = snapshot
        .mirror
        .as_ref()
        .and_then(|mirror| mirror.get("blocks"))
        .and_then(JsonValue::as_array)
        .and_then(|blocks| {
            blocks
                .iter()
                .find(|block| block.get(field).and_then(JsonValue::as_str) == Some(cid.as_str()))
        })
        .cloned();
    let Some(block) = block else {
        return json_error(StatusCode::NOT_FOUND, "governance DAG lookup was not found");
    };
    let mut value = JsonMap::new();
    value.insert(
        "schema".into(),
        JsonValue::from("sorafs.governance_dag.lookup.v1"),
    );
    value.insert("query".into(), JsonValue::from(query));
    value.insert("cid_hex".into(), JsonValue::from(cid));
    value.insert("found".into(), JsonValue::from(true));
    value.insert("block".into(), block);
    json_response(StatusCode::OK, JsonValue::Object(value), &headers)
}

async fn digest_handler(
    State(state): State<ApiState>,
    headers: HeaderMap,
    AxumPath(digest): AxumPath<String>,
) -> Response {
    if !is_canonical_digest_hex(&digest) {
        return json_error(
            StatusCode::BAD_REQUEST,
            "encoded digest must be lowercase 32-byte hex",
        );
    }
    let snapshot = state.0.read().await;
    let blocks = snapshot
        .mirror
        .as_ref()
        .and_then(|mirror| mirror.get("blocks"))
        .and_then(JsonValue::as_array)
        .map(|blocks| {
            blocks
                .iter()
                .filter(|block| {
                    block.get("blake3").and_then(JsonValue::as_str) == Some(digest.as_str())
                })
                .cloned()
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if blocks.is_empty() {
        return json_error(StatusCode::NOT_FOUND, "governance DAG digest was not found");
    }
    let mut value = JsonMap::new();
    value.insert(
        "schema".into(),
        JsonValue::from("sorafs.governance_dag.digest.lookup.v1"),
    );
    value.insert("encoded_blake3_hex".into(), JsonValue::from(digest));
    value.insert("count".into(), JsonValue::from(blocks.len() as u64));
    value.insert("blocks".into(), JsonValue::Array(blocks));
    json_response(StatusCode::OK, JsonValue::Object(value), &headers)
}

async fn checkpoint_handler(State(state): State<ApiState>, headers: HeaderMap) -> Response {
    let snapshot = state.0.read().await;
    let Some(checkpoint) = &snapshot.checkpoint else {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "checkpoint is not ready");
    };
    let mut value = JsonMap::new();
    value.insert(
        "schema".into(),
        JsonValue::from("sorafs.governance_dag.checkpoint.public.v1"),
    );
    value.insert("generation".into(), JsonValue::from(checkpoint.generation));
    value.insert(
        "head_block_cid_hex".into(),
        JsonValue::from(hex::encode(&checkpoint.head_block_cid)),
    );
    value.insert(
        "block_count".into(),
        JsonValue::from(checkpoint.block_count),
    );
    value.insert(
        "head_ipfs_cid".into(),
        JsonValue::from(checkpoint.head_ipfs_cid.clone()),
    );
    value.insert(
        "head_blake3_hex".into(),
        JsonValue::from(hex::encode(checkpoint.head_bytes_blake3)),
    );
    value.insert(
        "mirror_blake3_hex".into(),
        JsonValue::from(hex::encode(checkpoint.mirror_blake3)),
    );
    value.insert(
        "published_at_unix".into(),
        JsonValue::from(checkpoint.published_at_unix),
    );
    json_response(StatusCode::OK, JsonValue::Object(value), &headers)
}

fn is_canonical_digest_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn json_error(status: StatusCode, message: &str) -> Response {
    let mut value = JsonMap::new();
    value.insert("error".into(), JsonValue::from(message));
    json_response(status, JsonValue::Object(value), &HeaderMap::new())
}

fn json_response(status: StatusCode, value: JsonValue, request_headers: &HeaderMap) -> Response {
    let body = match json::to_json(&value) {
        Ok(body) => body,
        Err(_) => {
            return empty_response(StatusCode::INTERNAL_SERVER_ERROR);
        }
    };
    let etag = format!("\"{}\"", hex::encode(blake3_array(body.as_bytes())));
    let etag_header = match HeaderValue::from_str(&etag) {
        Ok(value) => value,
        Err(_) => return empty_response(StatusCode::INTERNAL_SERVER_ERROR),
    };
    if request_headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        == Some(etag.as_str())
    {
        let mut response = empty_response(StatusCode::NOT_MODIFIED);
        response.headers_mut().insert(header::ETAG, etag_header);
        return response;
    }
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response.headers_mut().insert(header::ETAG, etag_header);
    response
}

fn empty_response(status: StatusCode) -> Response {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = status;
    response
}

#[cfg(test)]
mod tests;
