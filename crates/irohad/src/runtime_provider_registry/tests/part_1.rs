use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

use super::*;
use iroha_config_base::{toml::TomlSource, util::Bytes};
use iroha_crypto::{Algorithm, KeyPair};

struct EmptyRegistry;

impl IrohaRuntimeProviderRegistryV1 for EmptyRegistry {
    fn resolve(
        &self,
        _bindings: &IrohaRuntimeProviderBindingsV1,
    ) -> Result<IrohaRuntimeDeps, IrohaRuntimeProviderRegistryErrorV1> {
        Ok(IrohaRuntimeDeps::default())
    }
}

struct FixedRegistry(IrohaRuntimeDeps);

impl IrohaRuntimeProviderRegistryV1 for FixedRegistry {
    fn resolve(
        &self,
        _bindings: &IrohaRuntimeProviderBindingsV1,
    ) -> Result<IrohaRuntimeDeps, IrohaRuntimeProviderRegistryErrorV1> {
        Ok(self.0.clone())
    }
}

const GOVERNANCE_IPFS_HANDLE: &str = "vault://governance/ipfs-primary";
const GOVERNANCE_HEAD_HANDLE: &str = "vault://governance/head-primary";
const GOVERNANCE_CHECKPOINT_HANDLE: &str = "kms://governance/checkpoint-primary";
const GOVERNANCE_SIGNER_HANDLE: &str = "hsm://governance/producer-signer-primary";
const GOVERNANCE_PUBLISHER_PEER_ID: &str = "12D3KooWGovernanceProducerPrimary";
const GOVERNANCE_QUALIFICATION: sorafs_node::GovernanceDagRuntimeProviderQualificationV1 =
    sorafs_node::GovernanceDagRuntimeProviderQualificationV1::new(7, [0x71; 32]);
const EVIDENCE_CHECKPOINT_HANDLE: &str = "sealed://sorafs/evidence-viewer/checkpoint-primary";
const EVIDENCE_CHECKPOINT_QUALIFICATION:
    sorafs_node::evidence_viewer::EvidenceViewerRuntimeProviderQualificationV1 =
    sorafs_node::evidence_viewer::EvidenceViewerRuntimeProviderQualificationV1::new(15, [0xA5; 32]);
const EVIDENCE_ARCHIVE_HANDLE: &str = "object-lock://sorafs/evidence-viewer/archive-primary";
const EVIDENCE_ARCHIVE_ID: [u8; 32] = [0xA7; 32];
const EVIDENCE_ARCHIVE_QUALIFICATION:
    sorafs_node::evidence_viewer::EvidenceViewerRuntimeProviderQualificationV1 =
    sorafs_node::evidence_viewer::EvidenceViewerRuntimeProviderQualificationV1::new(16, [0xA8; 32]);
const EVIDENCE_TRANSPARENCY_PUBLISHER_HANDLE: &str =
    "transparency://sorafs/evidence-viewer/publisher-primary";
const EVIDENCE_TRANSPARENCY_PUBLISHER_QUALIFICATION:
    sorafs_node::evidence_viewer::EvidenceViewerRuntimeProviderQualificationV1 =
    sorafs_node::evidence_viewer::EvidenceViewerRuntimeProviderQualificationV1::new(17, [0xA9; 32]);
const TRANSPARENCY_LEADER_LEASE_HANDLE: &str = "sealed-cas:transparency:leader-primary";
const TRANSPARENCY_LEADER_LEASE_QUALIFICATION:
    sorafs_node::TransparencyRuntimeProviderQualificationV1 =
    sorafs_node::TransparencyRuntimeProviderQualificationV1::new(11, [0xF1; 32]);
const FENCED_PRIVACY_HANDLE: &str = "governance-cas:transparency:privacy-primary";
const FENCED_PRIVACY_QUALIFICATION: sorafs_node::GovernanceDagRuntimeProviderQualificationV1 =
    sorafs_node::GovernanceDagRuntimeProviderQualificationV1::new(13, [0x91; 32]);
const REPUTATION_CHECKPOINT_HANDLE: &str = "sealed://sorafs/reputation/journal-checkpoint-primary";
const REPUTATION_CHECKPOINT_QUALIFICATION:
    sorafs_node::reputation::runtime::ReputationRuntimeProviderQualificationV1 =
    sorafs_node::reputation::runtime::ReputationRuntimeProviderQualificationV1::new(
        sorafs_node::reputation::runtime::REPUTATION_RUNTIME_PROVIDER_QUALIFICATION_REVISION_V1,
        [0xA4; 32],
    );

#[derive(Debug)]
struct ReputationJournalCheckpointProvider {
    handle: &'static str,
    first: sorafs_node::reputation::runtime::ReputationRuntimeProviderQualificationV1,
    later: Option<sorafs_node::reputation::runtime::ReputationRuntimeProviderQualificationV1>,
    qualification_calls: AtomicUsize,
    load_error:
        Option<sorafs_node::reputation::runtime::ReputationJournalCheckpointExternalErrorV1>,
}

impl ReputationJournalCheckpointProvider {
    fn exact() -> Self {
        Self {
            handle: REPUTATION_CHECKPOINT_HANDLE,
            first: REPUTATION_CHECKPOINT_QUALIFICATION,
            later: None,
            qualification_calls: AtomicUsize::new(0),
            load_error: None,
        }
    }
}

impl sorafs_node::reputation::runtime::ReputationRuntimeProviderV1
    for ReputationJournalCheckpointProvider
{
    fn handle(&self) -> &str {
        self.handle
    }

    fn qualification(
        &self,
    ) -> Result<
        sorafs_node::reputation::runtime::ReputationRuntimeProviderQualificationV1,
        sorafs_node::reputation::runtime::ReputationExternalFailureV1,
    > {
        let call = self.qualification_calls.fetch_add(1, Ordering::Relaxed);
        Ok(if call == 0 {
            self.first
        } else {
            self.later.unwrap_or(self.first)
        })
    }
}

impl sorafs_node::reputation::runtime::ReputationJournalCheckpointRuntimeV1
    for ReputationJournalCheckpointProvider
{
    fn load_latest(
        &self,
    ) -> Result<
        Option<sorafs_node::reputation::runtime::ReputationJournalSealedCheckpointRecordV1>,
        sorafs_node::reputation::runtime::ReputationJournalCheckpointExternalErrorV1,
    > {
        self.load_error.map_or(Ok(None), Err)
    }

    fn compare_and_swap_latest(
        &self,
        _expected_revision: Option<[u8; 32]>,
        _next: &sorafs_node::reputation::runtime::ReputationJournalSealedCheckpointRecordV1,
    ) -> Result<(), sorafs_node::reputation::runtime::ReputationJournalCheckpointExternalErrorV1>
    {
        Err(sorafs_node::reputation::runtime::ReputationJournalCheckpointExternalErrorV1::Rejected)
    }
}

fn evidence_archive_public_key() -> [u8; 32] {
    let key_pair = KeyPair::try_from_seed(vec![0x63; 32], Algorithm::Ed25519)
        .expect("evidence-viewer archive signer key");
    let public_key = key_pair.public_key().to_bytes().1;
    let mut bytes = [0_u8; 32];
    bytes.copy_from_slice(&public_key);
    bytes
}

fn governance_signer_keypair(seed: u8) -> KeyPair {
    KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).expect("Governance DAG signer key")
}

fn governance_signer_public_key(seed: u8) -> [u8; 32] {
    governance_signer_keypair(seed)
        .public_key()
        .to_bytes()
        .1
        .try_into()
        .expect("Ed25519 public key has 32 bytes")
}

fn por_archive_binding(seed: u8) -> sorafs_node::PorFinalizedReplayArchiveBindingV1 {
    let key_pair =
        KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).expect("test Ed25519 keypair");
    let public_key = key_pair.public_key().to_bytes().1;
    let mut signing_public_key = [0_u8; 32];
    signing_public_key.copy_from_slice(&public_key);
    sorafs_node::PorFinalizedReplayArchiveBindingV1::try_new(
        [0xB1; 32],
        17,
        [0xB2; 32],
        signing_public_key,
    )
    .expect("valid test replay-archive binding")
}

fn por_archive_config(
    binding: sorafs_node::PorFinalizedReplayArchiveBindingV1,
) -> iroha_config::parameters::actual::SorafsPorReplayArchive {
    iroha_config::parameters::actual::SorafsPorReplayArchive {
        handle: "hsm://sorafs/por-replay-archive/primary".to_owned(),
        archive_id: binding.archive_id,
        revision: binding.revision,
        policy_digest: binding.policy_digest,
        signing_public_key: binding.signing_public_key,
        poll_interval: Duration::from_secs(1),
        max_records_per_tick: 64,
        max_successor_receipts: 1_024,
        max_successor_proof_bytes: 1_048_576,
    }
}

fn por_archive_request(
    binding: sorafs_node::PorFinalizedReplayArchiveBindingV1,
) -> IrohaRuntimeProviderBindingsV1 {
    let archive = por_archive_config(binding);
    IrohaRuntimeProviderBindingsV1 {
        chain_id: "por-replay-test-chain".to_owned(),
        bindings: vec![
            IrohaRuntimeProviderBindingV1::try_new_por_replay_archive(&archive)
                .expect("valid archive request"),
        ],
    }
}

#[derive(Debug)]
struct PorReplayArchive {
    handle: &'static str,
    first_binding: sorafs_node::PorFinalizedReplayArchiveBindingV1,
    later_binding: Option<sorafs_node::PorFinalizedReplayArchiveBindingV1>,
    binding_calls: AtomicUsize,
    readiness_error: Option<sorafs_node::PorFinalizedReplayArchiveExternalErrorV1>,
}

impl PorReplayArchive {
    fn exact(binding: sorafs_node::PorFinalizedReplayArchiveBindingV1) -> Self {
        Self {
            handle: "hsm://sorafs/por-replay-archive/primary",
            first_binding: binding,
            later_binding: None,
            binding_calls: AtomicUsize::new(0),
            readiness_error: None,
        }
    }
}

impl sorafs_node::PorFinalizedReplayArchiveV1 for PorReplayArchive {
    fn runtime_handle(&self) -> &str {
        self.handle
    }

    fn binding(
        &self,
    ) -> Result<
        sorafs_node::PorFinalizedReplayArchiveBindingV1,
        sorafs_node::PorFinalizedReplayArchiveExternalErrorV1,
    > {
        let call = self.binding_calls.fetch_add(1, Ordering::Relaxed);
        Ok(if call == 0 {
            self.first_binding
        } else {
            self.later_binding.unwrap_or(self.first_binding)
        })
    }

    fn check_readiness(&self) -> Result<(), sorafs_node::PorFinalizedReplayArchiveExternalErrorV1> {
        self.readiness_error.map_or(Ok(()), Err)
    }

    fn current_head(
        &self,
    ) -> Result<
        Option<sorafs_node::PorFinalizedReplayArchiveReceiptV1>,
        sorafs_node::PorFinalizedReplayArchiveExternalErrorV1,
    > {
        Ok(None)
    }

    fn append(
        &self,
        _record: &sorafs_node::PorFinalizedReplayArchiveRecordV1,
        _expected_previous_head: Option<[u8; 32]>,
    ) -> Result<
        sorafs_node::PorFinalizedReplayArchiveReceiptV1,
        sorafs_node::PorFinalizedReplayArchiveExternalErrorV1,
    > {
        Err(sorafs_node::PorFinalizedReplayArchiveExternalErrorV1::Rejected)
    }

    fn lookup(
        &self,
        _challenge_id: [u8; 32],
        _expected_checkpoint_head: sorafs_node::PorFinalizedReplayArchiveReceiptV1,
        _proof_bounds: sorafs_node::PorFinalizedReplayArchiveProofBoundsV1,
    ) -> Result<
        sorafs_node::PorFinalizedReplayArchiveLookupV1,
        sorafs_node::PorFinalizedReplayArchiveExternalErrorV1,
    > {
        Err(sorafs_node::PorFinalizedReplayArchiveExternalErrorV1::Rejected)
    }
}

#[test]
fn runtime_provider_slot_wire_ids_are_stable_and_ordered() {
    use IrohaRuntimeProviderSlotV1 as Slot;

    let slots = [
        Slot::ModerationQuarantineKeyWrapper,
        Slot::PrivacyCyclePrfProvider,
        Slot::PrivacyReleaseAnchor,
        Slot::TransparencyLeaderLease,
        Slot::FencedPrivacyPublisher,
        Slot::FencedPrivacyHeadReader,
        Slot::GovernanceDagSigner,
        Slot::GovernanceDagIpfsAuthenticator,
        Slot::GovernanceDagHeadAuthenticator,
        Slot::GovernanceDagCheckpointStore,
        Slot::StreamTokenSigner,
        Slot::AppealFinanceTransactionSigner,
        Slot::AppealFinanceCheckpoint,
        Slot::ProofOutcomeTransactionSigner,
        Slot::RepairTransactionSigner,
        Slot::ReserveTransactionSigner,
        Slot::OrderbookTransactionSigner,
        Slot::ModerationTransactionSigner,
        Slot::ModerationSettlementHandoff,
        Slot::ModerationPublicationHandoff,
        Slot::ModerationPanelNotification,
        Slot::EvidenceViewerWebAuthn,
        Slot::EvidenceViewerGrantAuthority,
        Slot::EvidenceViewerReceiptSigner,
        Slot::EvidenceViewerErasure,
        Slot::EvidenceViewerCheckpointStore,
        Slot::PopCredentialProviderRegistry,
        Slot::PotrGatewaySigner,
        Slot::PotrProviderSigner,
        Slot::GatewayAcmeClient,
        Slot::GatewayComplianceFeedTransport,
        Slot::ReputationJournalTransactionSubmitter,
        Slot::ReputationThresholdSigner,
        Slot::ReputationGovernanceDag,
        Slot::BillingFinalizedQuery,
        Slot::BillingJournalVerifier,
        Slot::BillingStatementSigner,
        Slot::BillingStatementPublisher,
        Slot::BillingAcknowledgementAuthority,
        Slot::BillingEpochWitnessStore,
        Slot::ProviderIngestAuthenticatedSource,
        Slot::ProviderIngestCompletionSignerResolver,
        Slot::ProviderIngestCompletionSigner,
        Slot::ProviderIngestCheckpointStore,
        Slot::ProviderIngestRetentionAuthority,
        Slot::PorFinalizedReplayArchive,
        Slot::EvidenceViewerCompactionArchive,
        Slot::ReputationFinalizedArchiveRetentionAuthority,
        Slot::SoracloudRuntimeMutationSigner,
        Slot::ReputationJournalCheckpoint,
        Slot::SoracloudHfInferenceCredentialProvider,
        Slot::ModerationCheckpointStore,
        Slot::EvidenceViewerTransparencyPublisher,
        Slot::StreamTokenGatewayAdmission,
    ];
    for (index, slot) in slots.into_iter().enumerate() {
        assert_eq!(
            usize::from(slot.wire_id()),
            index + 1,
            "V1 broker role identifiers must stay contiguous and immutable"
        );
    }
}

#[test]
fn soracloud_runtime_signer_projects_only_exact_public_metadata() {
    let key_pair = KeyPair::try_from_seed(vec![0xD1; 32], Algorithm::Ed25519).expect("test key");
    let configured = iroha_config::parameters::actual::SoracloudRuntimeMutationSignerBinding {
        handle: "hsm://soracloud/runtime-primary".to_owned(),
        authority: iroha_data_model::account::AccountId::new(key_pair.public_key().clone()),
        algorithm: Algorithm::Ed25519,
        public_key: key_pair.public_key().clone(),
        revision: 11,
        policy_digest: [0xD2; 32],
    };
    let projected = IrohaRuntimeProviderBindingV1::try_new_soracloud_runtime_signer(&configured)
        .expect("valid public signer binding");

    assert_eq!(
        projected.slot(),
        IrohaRuntimeProviderSlotV1::SoracloudRuntimeMutationSigner
    );
    assert_eq!(projected.handle(), configured.handle);
    assert_eq!(projected.revision(), Some(configured.revision));
    assert_eq!(projected.policy_digest(), Some(configured.policy_digest));
    let exact = projected
        .soracloud_runtime_signer_binding()
        .expect("exact signer metadata");
    assert_eq!(exact.authority(), &configured.authority);
    assert_eq!(exact.public_key(), &configured.public_key);
    assert!(exact.qualification().active());
    assert!(!exact.qualification().test_only());

    let mut test_marked = configured;
    test_marked.handle = "hsm://soracloud/test".to_owned();
    assert_eq!(
        IrohaRuntimeProviderBindingV1::try_new_soracloud_runtime_signer(&test_marked),
        Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
            IrohaRuntimeProviderSlotV1::SoracloudRuntimeMutationSigner,
        ))
    );
}

#[derive(Debug)]
struct HfCredentialProvider {
    handle: &'static str,
    qualification: crate::soracloud_hf_credential::SoracloudHfCredentialProviderQualificationV1,
}

impl crate::soracloud_hf_credential::SoracloudHfInferenceCredentialProviderV1
    for HfCredentialProvider
{
    fn handle(&self) -> &str {
        self.handle
    }

    fn qualification(
        &self,
    ) -> Result<
        crate::soracloud_hf_credential::SoracloudHfCredentialProviderQualificationV1,
        crate::soracloud_hf_credential::SoracloudHfCredentialProviderProbeErrorV1,
    > {
        Ok(self.qualification)
    }

    fn check_readiness(
        &self,
    ) -> Result<(), crate::soracloud_hf_credential::SoracloudHfCredentialProviderProbeErrorV1> {
        Ok(())
    }

    fn execute_authenticated(
        &self,
        request: &crate::soracloud_hf_credential::SoracloudHfAuthenticatedInferenceRequestV1,
    ) -> Result<
        crate::soracloud_hf_credential::SoracloudHfAuthenticatedInferenceResponseV1,
        crate::soracloud_hf_credential::SoracloudHfCredentialProviderOperationErrorV1,
    > {
        crate::soracloud_hf_credential::SoracloudHfAuthenticatedInferenceResponseV1::try_new(
            200,
            Some("application/json".to_owned()),
            None,
            request.body().to_vec(),
            request.maximum_response_bytes(),
        )
    }
}

fn hf_credential_config()
-> iroha_config::parameters::actual::SoracloudRuntimeHfCredentialProviderBinding {
    iroha_config::parameters::actual::SoracloudRuntimeHfCredentialProviderBinding {
        handle: "kms://soracloud/hf-inference-primary".to_owned(),
        revision: 7,
        policy_digest: [0xA7; 32],
    }
}

fn hf_credential_catalog(
    configured: &iroha_config::parameters::actual::SoracloudRuntimeHfCredentialProviderBinding,
) -> IrohaRuntimeProviderBindingsV1 {
    IrohaRuntimeProviderBindingsV1 {
        chain_id: "hf-credential-registry-test".to_owned(),
        bindings: vec![
            IrohaRuntimeProviderBindingV1::try_new_soracloud_hf_credential_provider(configured)
                .expect("valid HF credential-provider binding"),
        ],
    }
}

#[test]
fn hf_credential_provider_projects_only_public_identity() {
    let configured = hf_credential_config();
    let projected =
        IrohaRuntimeProviderBindingV1::try_new_soracloud_hf_credential_provider(&configured)
            .expect("valid HF credential-provider binding");

    assert_eq!(
        projected.slot(),
        IrohaRuntimeProviderSlotV1::SoracloudHfInferenceCredentialProvider
    );
    assert_eq!(projected.handle(), configured.handle);
    assert_eq!(projected.revision(), Some(configured.revision));
    assert_eq!(projected.policy_digest(), Some(configured.policy_digest));
}

#[test]
fn registry_rejects_missing_substituted_stale_and_test_hf_credential_providers() {
    let configured = hf_credential_config();
    let catalog = hf_credential_catalog(&configured);
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&catalog, Some(&EmptyRegistry)),
        Err(IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution)
    ));

    let provider = |handle, revision, test_only| {
        Arc::new(HfCredentialProvider {
            handle,
            qualification:
                crate::soracloud_hf_credential::SoracloudHfCredentialProviderQualificationV1::new(
                    revision,
                    configured.policy_digest,
                    true,
                    test_only,
                ),
        })
    };
    let substituted = FixedRegistry(
        IrohaRuntimeDeps::default().with_soracloud_hf_inference_credential_provider(provider(
            "kms://soracloud/hf-inference-secondary",
            configured.revision,
            false,
        )),
    );
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&catalog, Some(&substituted)),
        Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch)
    ));

    let stale = FixedRegistry(
        IrohaRuntimeDeps::default().with_soracloud_hf_inference_credential_provider(provider(
            "kms://soracloud/hf-inference-primary",
            configured.revision + 1,
            false,
        )),
    );
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&catalog, Some(&stale)),
        Err(IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked)
    ));

    let test_marked = FixedRegistry(
        IrohaRuntimeDeps::default().with_soracloud_hf_inference_credential_provider(provider(
            "kms://soracloud/hf-inference-primary",
            configured.revision,
            true,
        )),
    );
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&catalog, Some(&test_marked)),
        Err(IrohaRuntimeProviderRegistryErrorV1::TestProviderRejected)
    ));
}

fn pop_registry_config() -> iroha_config::parameters::actual::SorafsPopCredentialService {
    let issuer = KeyPair::try_from_seed(vec![0x91; 32], Algorithm::Ed25519)
        .expect("derive PoP issuer test key");
    let issuer_public_key = issuer
        .public_key()
        .to_bytes()
        .1
        .try_into()
        .expect("Ed25519 public key width");
    iroha_config::parameters::actual::SorafsPopCredentialService {
        issuer_state_dir: std::path::PathBuf::from("/runtime/pop/issuer"),
        wallet_state_dir: std::path::PathBuf::from("/runtime/pop/wallet"),
        issuer_policy_digest: [0x92; 32],
        issuer_id: "pop-issuer-production-primary".to_owned(),
        issuer_hsm_key_id: "pkcs11:pop/issuer:primary".to_owned(),
        issuer_public_key,
        enrollment_recipient_key_id: "kms:pop/enrollment:primary".to_owned(),
        enrollment_recipient_public_key_digest: [0x94; 32],
        wallet_wrapping_key_id: "kms:pop/wallet:primary".to_owned(),
        runtime_provider_registry_handle: "runtime://sorafs/pop/provider-registry-primary"
            .to_owned(),
        runtime_provider_registry_revision: 7,
        runtime_provider_registry_policy_digest: [0x93; 32],
        approval_quorum: 2,
        approval_signers: Vec::new(),
        max_pending_enrollments: 16,
        max_outbox_entries: 16,
        max_dead_letters: 16,
        max_seen_nullifiers: 16,
        max_submission_attempts: 3,
        worker_interval: Duration::from_secs(1),
        max_finalized_time_skew: Duration::from_secs(30),
    }
}

#[test]
fn pop_registry_binding_projects_only_exact_non_secret_public_metadata() {
    let config = pop_registry_config();
    let binding = IrohaRuntimeProviderBindingV1::try_new_pop_credential_registry(&config)
        .expect("canonical PoP registry binding");
    assert_eq!(
        binding.slot(),
        IrohaRuntimeProviderSlotV1::PopCredentialProviderRegistry
    );
    assert_eq!(
        binding.handle(),
        "runtime://sorafs/pop/provider-registry-primary"
    );
    assert_eq!(binding.revision(), Some(7));
    assert_eq!(binding.policy_digest(), Some([0x93; 32]));
    let exact = binding
        .pop_credential_runtime_binding()
        .expect("exact PoP public metadata");
    assert_eq!(exact.issuer_policy_digest, [0x92; 32]);
    assert_eq!(exact.issuer_id, "pop-issuer-production-primary");
    assert_eq!(exact.issuer_hsm_key_id, "pkcs11:pop/issuer:primary");
    assert_eq!(exact.issuer_public_key, config.issuer_public_key);
    assert_eq!(
        exact.enrollment_recipient_key_id,
        "kms:pop/enrollment:primary"
    );
    assert_eq!(exact.enrollment_recipient_public_key_digest, [0x94; 32]);
    assert_eq!(exact.wallet_wrapping_key_id, "kms:pop/wallet:primary");

    for invalid in [
        {
            let mut value = config.clone();
            value.issuer_policy_digest = [0; 32];
            value
        },
        {
            let mut value = config.clone();
            value.issuer_id.push('\n');
            value
        },
        {
            let mut value = config.clone();
            value.issuer_hsm_key_id = "pkcs11:pop/test".to_owned();
            value
        },
        {
            let mut value = config.clone();
            value.enrollment_recipient_key_id = "kms://pop/mock/enrollment".to_owned();
            value
        },
        {
            let mut value = config.clone();
            value.enrollment_recipient_public_key_digest = [0; 32];
            value
        },
        {
            let mut value = config.clone();
            value.wallet_wrapping_key_id = "kms://pop/fake/wallet".to_owned();
            value
        },
        {
            let mut value = config.clone();
            value.issuer_public_key = [0; 32];
            value
        },
    ] {
        assert_eq!(
            IrohaRuntimeProviderBindingV1::try_new_pop_credential_registry(&invalid),
            Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
                IrohaRuntimeProviderSlotV1::PopCredentialProviderRegistry,
            ))
        );
    }
}

fn resolve_por_archive(
    requested: &IrohaRuntimeProviderBindingsV1,
    archive: PorReplayArchive,
) -> Result<IrohaRuntimeDeps, IrohaRuntimeProviderRegistryErrorV1> {
    let archive: Arc<dyn sorafs_node::PorFinalizedReplayArchiveV1> = Arc::new(archive);
    let registry = FixedRegistry(
        IrohaRuntimeDeps::default().with_sorafs_por_finalized_replay_archive(archive),
    );
    resolve_runtime_deps_from_bindings(requested, Some(&registry))
}

#[test]
fn por_replay_archive_slot_projects_and_qualifies_the_exact_public_binding() {
    let binding = por_archive_binding(0xB3);
    let requested = por_archive_request(binding);
    let projected = requested
        .iter()
        .find(|candidate| candidate.slot() == IrohaRuntimeProviderSlotV1::PorFinalizedReplayArchive)
        .expect("archive request");

    assert_eq!(
        IrohaRuntimeProviderSlotV1::PorFinalizedReplayArchive.wire_id(),
        46
    );
    assert_eq!(
        projected.handle(),
        "hsm://sorafs/por-replay-archive/primary"
    );
    assert_eq!(projected.revision(), Some(binding.revision));
    assert_eq!(projected.policy_digest(), Some(binding.policy_digest));
    assert_eq!(projected.por_replay_archive_binding(), Some(binding));
    assert_eq!(
        projected.por_replay_archive_proof_limits(),
        Some(PorReplayArchiveProofLimitsV1 {
            max_successor_receipts: 1_024,
            max_successor_proof_bytes: 1_048_576,
        })
    );
    assert!(resolve_por_archive(&requested, PorReplayArchive::exact(binding)).is_ok());

    let mut config = default_runtime_config();
    config.torii.sorafs_storage.por_replay_archive = Some(por_archive_config(binding));
    let from_config = IrohaRuntimeProviderBindingsV1::try_from_config(&config)
        .expect("project archive through the sanitized config collector");
    assert!(from_config.iter().any(|candidate| {
        candidate.slot() == IrohaRuntimeProviderSlotV1::PorFinalizedReplayArchive
            && candidate.por_replay_archive_binding() == Some(binding)
            && candidate.por_replay_archive_proof_limits()
                == Some(PorReplayArchiveProofLimitsV1 {
                    max_successor_receipts: 1_024,
                    max_successor_proof_bytes: 1_048_576,
                })
    }));
}

#[test]
fn por_replay_archive_projection_rejects_zero_and_excessive_proof_limits() {
    let binding = por_archive_binding(0xB7);
    let mut zero_receipts = por_archive_config(binding);
    zero_receipts.max_successor_receipts = 0;
    let mut zero_bytes = por_archive_config(binding);
    zero_bytes.max_successor_proof_bytes = 0;
    let mut excessive_receipts = por_archive_config(binding);
    excessive_receipts.max_successor_receipts =
            iroha_config::parameters::defaults::sorafs::storage::por_replay_archive::
                MAX_SUCCESSOR_RECEIPTS_LIMIT
                + 1;
    let mut excessive_bytes = por_archive_config(binding);
    excessive_bytes.max_successor_proof_bytes =
            iroha_config::parameters::defaults::sorafs::storage::por_replay_archive::
                MAX_SUCCESSOR_PROOF_BYTES_LIMIT
                + 1;

    for invalid in [
        zero_receipts,
        zero_bytes,
        excessive_receipts,
        excessive_bytes,
    ] {
        assert_eq!(
            IrohaRuntimeProviderBindingV1::try_new_por_replay_archive(&invalid),
            Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
                IrohaRuntimeProviderSlotV1::PorFinalizedReplayArchive,
            ))
        );
    }
}

#[test]
fn por_replay_archive_resolution_rejects_missing_and_unrequested_dependencies() {
    let binding = por_archive_binding(0xB4);
    let requested = por_archive_request(binding);
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&requested, Some(&EmptyRegistry)),
        Err(IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution)
    ));

    let empty = IrohaRuntimeProviderBindingsV1 {
        chain_id: "por-replay-test-chain".to_owned(),
        bindings: Vec::new(),
    };
    assert!(matches!(
        resolve_por_archive(&empty, PorReplayArchive::exact(binding)),
        Err(IrohaRuntimeProviderRegistryErrorV1::UnexpectedProviders)
    ));
}

#[test]
fn por_replay_archive_resolution_rejects_substitution_staleness_and_drift() {
    let binding = por_archive_binding(0xB5);
    let requested = por_archive_request(binding);
    let mut substituted = PorReplayArchive::exact(binding);
    substituted.first_binding = sorafs_node::PorFinalizedReplayArchiveBindingV1::try_new(
        [0xB6; 32],
        binding.revision,
        binding.policy_digest,
        binding.signing_public_key,
    )
    .expect("valid substituted binding");
    assert!(matches!(
        resolve_por_archive(&requested, substituted),
        Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch)
    ));

    let mut test_marked = PorReplayArchive::exact(binding);
    test_marked.handle = "hsm://sorafs/por-replay-archive/test-provider";
    assert!(matches!(
        resolve_por_archive(&requested, test_marked),
        Err(IrohaRuntimeProviderRegistryErrorV1::TestProviderRejected)
    ));

    let mut stale = PorReplayArchive::exact(binding);
    stale.readiness_error = Some(sorafs_node::PorFinalizedReplayArchiveExternalErrorV1::Rejected);
    assert!(matches!(
        resolve_por_archive(&requested, stale),
        Err(IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked)
    ));

    let mut drifted = PorReplayArchive::exact(binding);
    drifted.later_binding = Some(
        sorafs_node::PorFinalizedReplayArchiveBindingV1::try_new(
            binding.archive_id,
            binding.revision + 1,
            binding.policy_digest,
            binding.signing_public_key,
        )
        .expect("valid later binding"),
    );
    assert!(matches!(
        resolve_por_archive(&requested, drifted),
        Err(IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked)
    ));
}

#[derive(Debug)]
struct FencedPrivacyRuntime {
    handle: &'static str,
    qualification: Option<sorafs_node::GovernanceDagRuntimeProviderQualificationV1>,
}

impl FencedPrivacyRuntime {
    const fn exact() -> Self {
        Self {
            handle: FENCED_PRIVACY_HANDLE,
            qualification: Some(FENCED_PRIVACY_QUALIFICATION),
        }
    }
}

impl sorafs_node::FencedTransparencyPublisherV1 for FencedPrivacyRuntime {
    fn handle(&self) -> &str {
        self.handle
    }

    fn qualification(
        &self,
    ) -> Result<sorafs_node::GovernanceDagRuntimeProviderQualificationV1, String> {
        self.qualification
            .ok_or_else(|| "redacted test qualification failure".to_owned())
    }

    fn compare_and_append_privacy(
        &self,
        _request: &sorafs_node::FencedPrivacyPublicationRequestV1,
    ) -> Result<
        sorafs_node::FencedPrivacyPublicationReceiptV1,
        sorafs_node::FencedTransparencyPublishErrorV1,
    > {
        Err(sorafs_node::FencedTransparencyPublishErrorV1::Rejected)
    }
}

impl sorafs_node::FencedTransparencyAuthoritativeHeadReaderV1 for FencedPrivacyRuntime {
    fn handle(&self) -> &str {
        self.handle
    }

    fn qualification(
        &self,
    ) -> Result<sorafs_node::GovernanceDagRuntimeProviderQualificationV1, String> {
        self.qualification
            .ok_or_else(|| "redacted test qualification failure".to_owned())
    }

    fn read_authoritative_head_with_ancestry(
        &self,
        required_ancestors: &[sorafs_node::FencedTransparencyTargetHeadV1],
        required_publications: &[sorafs_node::FencedTransparencyPublicationInclusionV1],
    ) -> Result<sorafs_node::FencedTransparencyHeadAncestryProofV1, String> {
        if !required_ancestors.is_empty() || !required_publications.is_empty() {
            return Err(
                    "fresh fused privacy registry target cannot prove retained ancestry or publication inclusion"
                        .to_owned(),
                );
        }
        sorafs_node::FencedTransparencyHeadAncestryProofV1::try_new(
            None,
            Vec::new(),
            Vec::new(),
            [0xFA; 32],
        )
        .map_err(|_| {
            "fresh fused privacy registry target returned a malformed genesis proof".to_owned()
        })
    }
}

fn fenced_privacy_dependencies(
    writer: Option<Arc<FencedPrivacyRuntime>>,
    reader: Option<Arc<FencedPrivacyRuntime>>,
) -> IrohaRuntimeDeps {
    let mut dependencies = IrohaRuntimeDeps::default();
    if let Some(writer) = writer {
        let writer: Arc<dyn sorafs_node::FencedTransparencyPublisherV1> = writer;
        dependencies = dependencies.with_sorafs_fenced_transparency_publisher(writer);
    }
    if let Some(reader) = reader {
        let reader: Arc<dyn sorafs_node::FencedTransparencyAuthoritativeHeadReaderV1> = reader;
        dependencies = dependencies.with_sorafs_fenced_transparency_head_reader(reader);
    }
    dependencies
}

fn configure_fenced_privacy_runtime(config: &mut Config) {
    config
        .torii
        .sorafs_storage
        .privacy_aggregates
        .fenced_privacy_publisher = Some(
        iroha_config::parameters::actual::SorafsTransparencyRuntimeProviderBinding {
            handle: FENCED_PRIVACY_HANDLE.to_owned(),
            revision: FENCED_PRIVACY_QUALIFICATION.revision,
            policy_digest: FENCED_PRIVACY_QUALIFICATION.policy_digest,
        },
    );
}

struct TransparencyLeaderLeaseProvider;

impl sorafs_node::ProductionTransparencyRuntimeProviderV1 for TransparencyLeaderLeaseProvider {
    fn handle(&self) -> &str {
        TRANSPARENCY_LEADER_LEASE_HANDLE
    }

    fn qualification(
        &self,
    ) -> Result<sorafs_node::TransparencyRuntimeProviderQualificationV1, String> {
        Ok(TRANSPARENCY_LEADER_LEASE_QUALIFICATION)
    }
}

impl sorafs_node::TransparencyLeaderLeaseProviderV1 for TransparencyLeaderLeaseProvider {
    fn acquire(
        &self,
        _request: &sorafs_node::TransparencyLeaderLeaseAcquireRequestV1,
    ) -> Result<
        sorafs_node::TransparencyLeaderLeaseGrantV1,
        sorafs_node::TransparencyLeaderLeaseProviderErrorV1,
    > {
        Err(sorafs_node::TransparencyLeaderLeaseProviderErrorV1::Unavailable)
    }

    fn renew(
        &self,
        _request: &sorafs_node::TransparencyLeaderLeaseRenewRequestV1,
    ) -> Result<
        sorafs_node::TransparencyLeaderLeaseGrantV1,
        sorafs_node::TransparencyLeaderLeaseProviderErrorV1,
    > {
        Err(sorafs_node::TransparencyLeaderLeaseProviderErrorV1::Unavailable)
    }

    fn release(
        &self,
        _request: &sorafs_node::TransparencyLeaderLeaseReleaseRequestV1,
    ) -> Result<
        sorafs_node::TransparencyLeaderLeaseReleaseReceiptV1,
        sorafs_node::TransparencyLeaderLeaseProviderErrorV1,
    > {
        Err(sorafs_node::TransparencyLeaderLeaseProviderErrorV1::Unavailable)
    }
}

#[derive(Debug)]
struct GovernanceAuthenticator {
    handle: &'static str,
    key_handle: &'static str,
    nonce: AtomicU64,
}

impl GovernanceAuthenticator {
    fn new(handle: &'static str) -> Self {
        Self {
            handle,
            key_handle: handle,
            nonce: AtomicU64::new(0),
        }
    }

    fn with_key_from(mut self, handle: &'static str) -> Self {
        self.key_handle = handle;
        self
    }
}

#[derive(Debug)]
struct GovernanceSigner {
    handle: &'static str,
    later_handle: Option<&'static str>,
    handle_calls: AtomicUsize,
    publisher_peer_id: Vec<u8>,
    later_publisher_peer_id: Option<Vec<u8>>,
    publisher_peer_id_calls: AtomicUsize,
    key_pair: KeyPair,
    signing_key_pair: Option<KeyPair>,
    sign_error: bool,
    first_qualification: sorafs_node::GovernanceDagRuntimeProviderQualificationV1,
    later_qualification: Option<sorafs_node::GovernanceDagRuntimeProviderQualificationV1>,
    qualification_calls: AtomicUsize,
    later_public_key: Option<[u8; 32]>,
    public_key_calls: AtomicUsize,
}

impl GovernanceSigner {
    fn exact() -> Self {
        Self {
            handle: GOVERNANCE_SIGNER_HANDLE,
            later_handle: None,
            handle_calls: AtomicUsize::new(0),
            publisher_peer_id: GOVERNANCE_PUBLISHER_PEER_ID.as_bytes().to_vec(),
            later_publisher_peer_id: None,
            publisher_peer_id_calls: AtomicUsize::new(0),
            key_pair: governance_signer_keypair(0x73),
            signing_key_pair: None,
            sign_error: false,
            first_qualification: GOVERNANCE_QUALIFICATION,
            later_qualification: None,
            qualification_calls: AtomicUsize::new(0),
            later_public_key: None,
            public_key_calls: AtomicUsize::new(0),
        }
    }
}

impl sorafs_node::GovernanceDagRuntimeSigner for GovernanceSigner {
    fn handle(&self) -> &str {
        let call = self.handle_calls.fetch_add(1, Ordering::Relaxed);
        if call == 0 {
            self.handle
        } else {
            self.later_handle.unwrap_or(self.handle)
        }
    }

    fn qualification(
        &self,
    ) -> Result<sorafs_node::GovernanceDagRuntimeProviderQualificationV1, String> {
        let call = self.qualification_calls.fetch_add(1, Ordering::Relaxed);
        Ok(if call == 0 {
            self.first_qualification
        } else {
            self.later_qualification.unwrap_or(self.first_qualification)
        })
    }

    fn publisher_peer_id(&self) -> &[u8] {
        let call = self.publisher_peer_id_calls.fetch_add(1, Ordering::Relaxed);
        if call == 0 {
            &self.publisher_peer_id
        } else {
            self.later_publisher_peer_id
                .as_deref()
                .unwrap_or(&self.publisher_peer_id)
        }
    }

    fn public_key(&self) -> [u8; 32] {
        let first = self
            .key_pair
            .public_key()
            .to_bytes()
            .1
            .try_into()
            .expect("Ed25519 public key has 32 bytes");
        let call = self.public_key_calls.fetch_add(1, Ordering::Relaxed);
        if call == 0 {
            first
        } else {
            self.later_public_key.unwrap_or(first)
        }
    }

    fn sign(&self, payload: &[u8]) -> Result<[u8; 64], String> {
        if self.sign_error {
            return Err("redacted Governance DAG signing failure".to_owned());
        }
        let key_pair = self.signing_key_pair.as_ref().unwrap_or(&self.key_pair);
        iroha_crypto::Signature::try_new(key_pair.private_key(), payload)
            .map_err(|_| "redacted Governance DAG signing failure".to_owned())?
            .payload()
            .try_into()
            .map_err(|_| "redacted Governance DAG signature width failure".to_owned())
    }
}

fn governance_auth_keypair(handle: &str) -> KeyPair {
    let seed = if handle == GOVERNANCE_IPFS_HANDLE {
        0x71
    } else {
        0x72
    };
    KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
        .expect("Governance DAG request-auth test key")
}

fn governance_auth_public_key(handle: &str) -> [u8; 32] {
    let keypair = governance_auth_keypair(handle);
    let public_key = keypair.public_key().to_bytes().1;
    let mut bytes = [0_u8; 32];
    bytes.copy_from_slice(&public_key);
    bytes
}

impl sorafs_node::GovernanceDagRequestAuthenticator for GovernanceAuthenticator {
    fn handle(&self) -> &str {
        self.handle
    }

    fn qualification(
        &self,
    ) -> Result<sorafs_node::GovernanceDagRuntimeProviderQualificationV1, String> {
        Ok(GOVERNANCE_QUALIFICATION)
    }

    fn public_key(&self) -> [u8; 32] {
        governance_auth_public_key(self.key_handle)
    }

    fn authenticate(
        &self,
        request: &sorafs_node::GovernanceDagCanonicalRequestV1,
    ) -> Result<sorafs_node::GovernanceDagRequestAuthenticationEnvelopeV1, String> {
        let issued_at_unix_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| "redacted request-auth clock failure".to_owned())?
            .as_secs();
        let expires_at_unix_secs = issued_at_unix_secs
            .checked_add(30)
            .ok_or_else(|| "redacted request-auth clock failure".to_owned())?;
        let sequence = self
            .nonce
            .fetch_add(1, Ordering::Relaxed)
            .checked_add(1)
            .ok_or_else(|| "redacted request-auth nonce exhaustion".to_owned())?;
        let mut nonce = request.request_digest();
        nonce[..8].copy_from_slice(&sequence.to_be_bytes());
        let public_key = self.public_key();
        let payload = sorafs_node::GovernanceDagRequestAuthenticationEnvelopeV1::signing_payload(
            request,
            issued_at_unix_secs,
            expires_at_unix_secs,
            nonce,
            public_key,
        );
        let signature = iroha_crypto::Signature::try_new(
            governance_auth_keypair(self.key_handle).private_key(),
            &payload,
        )
        .map_err(|_| "redacted request-auth signing failure".to_owned())?;
        let mut signature_bytes = [0_u8; 64];
        signature_bytes.copy_from_slice(signature.payload());
        sorafs_node::GovernanceDagRequestAuthenticationEnvelopeV1::try_new(
            request,
            issued_at_unix_secs,
            expires_at_unix_secs,
            nonce,
            public_key,
            signature_bytes,
        )
        .map_err(str::to_owned)
    }
}

#[derive(Debug, Default)]
struct GovernanceCheckpointStoreState {
    checkpoint: Option<sorafs_node::GovernanceDagSealedStateRecord>,
    publish_intent: Option<sorafs_node::GovernanceDagSealedStateRecord>,
    producer_checkpoint: Option<sorafs_node::GovernanceDagSealedStateRecord>,
    producer_publish_intent: Option<sorafs_node::GovernanceDagSealedStateRecord>,
    ipfs_request_replay: Option<sorafs_node::GovernanceDagSealedStateRecord>,
    signed_head_request_replay: Option<sorafs_node::GovernanceDagSealedStateRecord>,
    checkpoint_generation_floor: u64,
    publish_intent_generation_floor: u64,
    producer_checkpoint_generation_floor: u64,
    producer_publish_intent_generation_floor: u64,
    ipfs_request_replay_generation_floor: u64,
    signed_head_request_replay_generation_floor: u64,
}

impl GovernanceCheckpointStoreState {
    fn slot(
        &self,
        slot: sorafs_node::GovernanceDagSealedStateSlot,
    ) -> &Option<sorafs_node::GovernanceDagSealedStateRecord> {
        match slot {
            sorafs_node::GovernanceDagSealedStateSlot::Checkpoint => &self.checkpoint,
            sorafs_node::GovernanceDagSealedStateSlot::PublishIntent => &self.publish_intent,
            sorafs_node::GovernanceDagSealedStateSlot::ProducerCheckpoint => {
                &self.producer_checkpoint
            }
            sorafs_node::GovernanceDagSealedStateSlot::ProducerPublishIntent => {
                &self.producer_publish_intent
            }
            sorafs_node::GovernanceDagSealedStateSlot::IpfsRequestReplay => {
                &self.ipfs_request_replay
            }
            sorafs_node::GovernanceDagSealedStateSlot::SignedHeadRequestReplay => {
                &self.signed_head_request_replay
            }
        }
    }

    fn slot_mut(
        &mut self,
        slot: sorafs_node::GovernanceDagSealedStateSlot,
    ) -> &mut Option<sorafs_node::GovernanceDagSealedStateRecord> {
        match slot {
            sorafs_node::GovernanceDagSealedStateSlot::Checkpoint => &mut self.checkpoint,
            sorafs_node::GovernanceDagSealedStateSlot::PublishIntent => &mut self.publish_intent,
            sorafs_node::GovernanceDagSealedStateSlot::ProducerCheckpoint => {
                &mut self.producer_checkpoint
            }
            sorafs_node::GovernanceDagSealedStateSlot::ProducerPublishIntent => {
                &mut self.producer_publish_intent
            }
            sorafs_node::GovernanceDagSealedStateSlot::IpfsRequestReplay => {
                &mut self.ipfs_request_replay
            }
            sorafs_node::GovernanceDagSealedStateSlot::SignedHeadRequestReplay => {
                &mut self.signed_head_request_replay
            }
        }
    }

    const fn generation_floor(&self, slot: sorafs_node::GovernanceDagSealedStateSlot) -> u64 {
        match slot {
            sorafs_node::GovernanceDagSealedStateSlot::Checkpoint => {
                self.checkpoint_generation_floor
            }
            sorafs_node::GovernanceDagSealedStateSlot::PublishIntent => {
                self.publish_intent_generation_floor
            }
            sorafs_node::GovernanceDagSealedStateSlot::ProducerCheckpoint => {
                self.producer_checkpoint_generation_floor
            }
            sorafs_node::GovernanceDagSealedStateSlot::ProducerPublishIntent => {
                self.producer_publish_intent_generation_floor
            }
            sorafs_node::GovernanceDagSealedStateSlot::IpfsRequestReplay => {
                self.ipfs_request_replay_generation_floor
            }
            sorafs_node::GovernanceDagSealedStateSlot::SignedHeadRequestReplay => {
                self.signed_head_request_replay_generation_floor
            }
        }
    }

    fn set_generation_floor(
        &mut self,
        slot: sorafs_node::GovernanceDagSealedStateSlot,
        generation: u64,
    ) {
        match slot {
            sorafs_node::GovernanceDagSealedStateSlot::Checkpoint => {
                self.checkpoint_generation_floor = generation;
            }
            sorafs_node::GovernanceDagSealedStateSlot::PublishIntent => {
                self.publish_intent_generation_floor = generation;
            }
            sorafs_node::GovernanceDagSealedStateSlot::ProducerCheckpoint => {
                self.producer_checkpoint_generation_floor = generation;
            }
            sorafs_node::GovernanceDagSealedStateSlot::ProducerPublishIntent => {
                self.producer_publish_intent_generation_floor = generation;
            }
            sorafs_node::GovernanceDagSealedStateSlot::IpfsRequestReplay => {
                self.ipfs_request_replay_generation_floor = generation;
            }
            sorafs_node::GovernanceDagSealedStateSlot::SignedHeadRequestReplay => {
                self.signed_head_request_replay_generation_floor = generation;
            }
        }
    }
}

#[derive(Debug, Default)]
struct GovernanceCheckpointStore {
    state: Mutex<GovernanceCheckpointStoreState>,
}

impl sorafs_node::GovernanceDagSealedCheckpointStore for GovernanceCheckpointStore {
    fn handle(&self) -> &str {
        GOVERNANCE_CHECKPOINT_HANDLE
    }

    fn qualification(
        &self,
    ) -> Result<sorafs_node::GovernanceDagRuntimeProviderQualificationV1, String> {
        Ok(GOVERNANCE_QUALIFICATION)
    }

    fn load(
        &self,
        slot: sorafs_node::GovernanceDagSealedStateSlot,
    ) -> Result<Option<sorafs_node::GovernanceDagSealedStateRecord>, String> {
        let state = self
            .state
            .lock()
            .map_err(|_| "governance checkpoint store lock poisoned".to_owned())?;
        Ok(state.slot(slot).clone())
    }

    fn compare_and_swap(
        &self,
        slot: sorafs_node::GovernanceDagSealedStateSlot,
        expected_revision: Option<[u8; 32]>,
        next: sorafs_node::GovernanceDagSealedStateRecord,
    ) -> Result<(), String> {
        if next.generation == 0 || !next.has_valid_revision(slot) {
            return Err("invalid governance sealed-state record".to_owned());
        }
        let mut state = self
            .state
            .lock()
            .map_err(|_| "governance checkpoint store lock poisoned".to_owned())?;
        let current = state.slot(slot);
        if current.as_ref().map(|record| record.revision) != expected_revision {
            return Err("governance checkpoint compare-and-swap conflict".to_owned());
        }
        let floor = state.generation_floor(slot);
        let generation_is_valid = match slot {
            sorafs_node::GovernanceDagSealedStateSlot::Checkpoint
            | sorafs_node::GovernanceDagSealedStateSlot::ProducerCheckpoint
            | sorafs_node::GovernanceDagSealedStateSlot::IpfsRequestReplay
            | sorafs_node::GovernanceDagSealedStateSlot::SignedHeadRequestReplay => {
                next.generation > floor
            }
            sorafs_node::GovernanceDagSealedStateSlot::PublishIntent
            | sorafs_node::GovernanceDagSealedStateSlot::ProducerPublishIntent
                if current.is_some() =>
            {
                next.generation >= floor
            }
            sorafs_node::GovernanceDagSealedStateSlot::PublishIntent
            | sorafs_node::GovernanceDagSealedStateSlot::ProducerPublishIntent => {
                next.generation > floor
            }
        };
        if !generation_is_valid {
            return Err("governance checkpoint generation rollback".to_owned());
        }
        state.set_generation_floor(slot, next.generation);
        *state.slot_mut(slot) = Some(next);
        Ok(())
    }

    fn delete(
        &self,
        slot: sorafs_node::GovernanceDagSealedStateSlot,
        expected_revision: [u8; 32],
    ) -> Result<(), String> {
        if matches!(
            slot,
            sorafs_node::GovernanceDagSealedStateSlot::Checkpoint
                | sorafs_node::GovernanceDagSealedStateSlot::ProducerCheckpoint
                | sorafs_node::GovernanceDagSealedStateSlot::IpfsRequestReplay
                | sorafs_node::GovernanceDagSealedStateSlot::SignedHeadRequestReplay
        ) {
            return Err("governance checkpoint record is not transient".to_owned());
        }
        let mut state = self
            .state
            .lock()
            .map_err(|_| "governance checkpoint store lock poisoned".to_owned())?;
        if state.slot(slot).as_ref().map(|record| record.revision) != Some(expected_revision) {
            return Err("governance checkpoint compare-and-swap conflict".to_owned());
        }
        *state.slot_mut(slot) = None;
        Ok(())
    }
}

#[test]
fn governance_checkpoint_store_keeps_sealed_state_slots_isolated_and_monotonic() {
    use sorafs_node::{
        GovernanceDagSealedCheckpointStore as _, GovernanceDagSealedStateRecord,
        GovernanceDagSealedStateSlot as Slot,
    };

    let store = GovernanceCheckpointStore::default();
    let records = [
        (
            Slot::Checkpoint,
            GovernanceDagSealedStateRecord::new(Slot::Checkpoint, 1, vec![0x11]),
        ),
        (
            Slot::PublishIntent,
            GovernanceDagSealedStateRecord::new(Slot::PublishIntent, 1, vec![0x22]),
        ),
        (
            Slot::ProducerCheckpoint,
            GovernanceDagSealedStateRecord::new(Slot::ProducerCheckpoint, 1, vec![0x33]),
        ),
        (
            Slot::ProducerPublishIntent,
            GovernanceDagSealedStateRecord::new(Slot::ProducerPublishIntent, 1, vec![0x44]),
        ),
    ];

    for (slot, record) in &records {
        store
            .compare_and_swap(*slot, None, record.clone())
            .expect("install independent sealed-state record");
    }
    for (slot, record) in &records {
        assert_eq!(
            store.load(*slot).expect("load sealed-state slot"),
            Some(record.clone())
        );
    }

    for slot in [Slot::Checkpoint, Slot::ProducerCheckpoint] {
        let current = store
            .load(slot)
            .expect("load checkpoint")
            .expect("checkpoint exists");
        let replacement = GovernanceDagSealedStateRecord::new(slot, 1, vec![0x55]);
        assert!(
            store
                .compare_and_swap(slot, Some(current.revision), replacement)
                .is_err(),
            "checkpoint generations must strictly advance"
        );
        assert!(
            store.delete(slot, current.revision).is_err(),
            "durable checkpoints are not transient"
        );
    }

    for slot in [Slot::PublishIntent, Slot::ProducerPublishIntent] {
        let current = store
            .load(slot)
            .expect("load publish intent")
            .expect("publish intent exists");
        let replacement = GovernanceDagSealedStateRecord::new(slot, 1, vec![0x66]);
        store
            .compare_and_swap(slot, Some(current.revision), replacement.clone())
            .expect("an active intent may advance at the same generation");
        store
            .delete(slot, replacement.revision)
            .expect("delete exact transient intent revision");
        assert!(
            store
                .compare_and_swap(
                    slot,
                    None,
                    GovernanceDagSealedStateRecord::new(slot, 1, vec![0x77]),
                )
                .is_err(),
            "deleting an intent must retain its monotonic generation floor"
        );
        store
            .compare_and_swap(
                slot,
                None,
                GovernanceDagSealedStateRecord::new(slot, 2, vec![0x88]),
            )
            .expect("a later intent generation may follow deletion");
    }
}

#[derive(Debug)]
struct EvidenceViewerCheckpointStore;

impl sorafs_node::evidence_viewer::EvidenceViewerRuntimeProviderV1
    for EvidenceViewerCheckpointStore
{
    fn handle(&self) -> &str {
        EVIDENCE_CHECKPOINT_HANDLE
    }

    fn qualification(
        &self,
    ) -> Result<
        sorafs_node::evidence_viewer::EvidenceViewerRuntimeProviderQualificationV1,
        sorafs_node::evidence_viewer::EvidenceViewerRuntimeProviderReadinessErrorV1,
    > {
        Ok(EVIDENCE_CHECKPOINT_QUALIFICATION)
    }
}

impl sorafs_node::evidence_viewer::EvidenceViewerCheckpointStoreV1
    for EvidenceViewerCheckpointStore
{
    fn load_latest(
        &self,
    ) -> Result<
        Option<sorafs_node::evidence_viewer::EvidenceViewerCheckpointStoreRecordV1>,
        sorafs_node::evidence_viewer::EvidenceViewerCheckpointStoreExternalErrorV1,
    > {
        Ok(None)
    }

    fn compare_and_swap_latest(
        &self,
        _expected_revision: Option<[u8; 32]>,
        _next: &sorafs_node::evidence_viewer::EvidenceViewerCheckpointStoreRecordV1,
    ) -> Result<(), sorafs_node::evidence_viewer::EvidenceViewerCheckpointStoreExternalErrorV1>
    {
        Ok(())
    }
}

#[derive(Debug)]
struct EvidenceViewerCompactionArchive {
    handle: &'static str,
    archive_id: [u8; 32],
    public_key: [u8; 32],
    first_qualification: sorafs_node::evidence_viewer::EvidenceViewerRuntimeProviderQualificationV1,
    later_qualification:
        Option<sorafs_node::evidence_viewer::EvidenceViewerRuntimeProviderQualificationV1>,
    qualification_error:
        Option<sorafs_node::evidence_viewer::EvidenceViewerRuntimeProviderReadinessErrorV1>,
    qualification_calls: AtomicUsize,
}

impl EvidenceViewerCompactionArchive {
    fn exact() -> Self {
        Self {
            handle: EVIDENCE_ARCHIVE_HANDLE,
            archive_id: EVIDENCE_ARCHIVE_ID,
            public_key: evidence_archive_public_key(),
            first_qualification: EVIDENCE_ARCHIVE_QUALIFICATION,
            later_qualification: None,
            qualification_error: None,
            qualification_calls: AtomicUsize::new(0),
        }
    }
}

impl sorafs_node::evidence_viewer::EvidenceViewerRuntimeProviderV1
    for EvidenceViewerCompactionArchive
{
    fn handle(&self) -> &str {
        self.handle
    }

    fn qualification(
        &self,
    ) -> Result<
        sorafs_node::evidence_viewer::EvidenceViewerRuntimeProviderQualificationV1,
        sorafs_node::evidence_viewer::EvidenceViewerRuntimeProviderReadinessErrorV1,
    > {
        if let Some(error) = self.qualification_error {
            return Err(error);
        }
        let call = self.qualification_calls.fetch_add(1, Ordering::Relaxed);
        Ok(if call == 0 {
            self.first_qualification
        } else {
            self.later_qualification.unwrap_or(self.first_qualification)
        })
    }
}

impl sorafs_node::evidence_viewer::EvidenceViewerCompactionArchiveV1
    for EvidenceViewerCompactionArchive
{
    fn archive_id(&self) -> [u8; 32] {
        self.archive_id
    }

    fn signing_public_key(&self) -> [u8; 32] {
        self.public_key
    }

    fn install(
        &self,
        _operation_id: [u8; 32],
        _receipt_message: [u8; 32],
        _canonical_artifact: &[u8],
    ) -> Result<[u8; 64], sorafs_node::evidence_viewer::EvidenceViewerExternalErrorV1> {
        Err(sorafs_node::evidence_viewer::EvidenceViewerExternalErrorV1::Rejected)
    }

    fn read(
        &self,
        _operation_id: [u8; 32],
    ) -> Result<
        Option<sorafs_node::evidence_viewer::EvidenceViewerCompactionArchiveReadbackV1>,
        sorafs_node::evidence_viewer::EvidenceViewerExternalErrorV1,
    > {
        Err(sorafs_node::evidence_viewer::EvidenceViewerExternalErrorV1::Rejected)
    }
}

#[derive(Debug)]
struct EvidenceViewerTransparencyPublisher {
    handle: &'static str,
    public_key: [u8; 32],
    qualification: sorafs_node::evidence_viewer::EvidenceViewerRuntimeProviderQualificationV1,
    qualification_error:
        Option<sorafs_node::evidence_viewer::EvidenceViewerRuntimeProviderReadinessErrorV1>,
}

impl EvidenceViewerTransparencyPublisher {
    fn exact() -> Self {
        Self {
            handle: EVIDENCE_TRANSPARENCY_PUBLISHER_HANDLE,
            public_key: evidence_archive_public_key(),
            qualification: EVIDENCE_TRANSPARENCY_PUBLISHER_QUALIFICATION,
            qualification_error: None,
        }
    }
}

impl sorafs_node::evidence_viewer::EvidenceViewerRuntimeProviderV1
    for EvidenceViewerTransparencyPublisher
{
    fn handle(&self) -> &str {
        self.handle
    }

    fn qualification(
        &self,
    ) -> Result<
        sorafs_node::evidence_viewer::EvidenceViewerRuntimeProviderQualificationV1,
        sorafs_node::evidence_viewer::EvidenceViewerRuntimeProviderReadinessErrorV1,
    > {
        if let Some(error) = self.qualification_error {
            Err(error)
        } else {
            Ok(self.qualification)
        }
    }
}

impl sorafs_node::evidence_viewer::transparency_producer::EvidenceViewerTransparencyPublisherV1
    for EvidenceViewerTransparencyPublisher
{
    fn public_key(&self) -> [u8; 32] {
        self.public_key
    }

        fn load_head(
            &self,
        ) -> Result<
            Option<
                sorafs_node::evidence_viewer::transparency_producer::
                    EvidenceViewerSignedTransparencyHeadV1,
            >,
            sorafs_node::evidence_viewer::transparency_producer::
                EvidenceViewerTransparencyPublisherExternalErrorV1,
    >{
        Ok(None)
    }

        fn compare_and_publish(
            &self,
            _body: &sorafs_node::evidence_viewer::transparency_producer::
                EvidenceViewerTransparencyHeadBodyV1,
        ) -> Result<
            (),
            sorafs_node::evidence_viewer::transparency_producer::
                EvidenceViewerTransparencyPublisherExternalErrorV1,
    >{
        Ok(())
    }
}

fn configure_governance_service(config: &mut Config, head_mode: &str) {
    let service = &mut config.torii.sorafs_storage.governance_dag_service;
    service.enabled = true;
    service.head_mode = head_mode.to_owned();
    service.ipfs_authenticator_handle = Some(GOVERNANCE_IPFS_HANDLE.to_owned());
    service.ipfs_authenticator_revision = Some(GOVERNANCE_QUALIFICATION.revision);
    service.ipfs_authenticator_policy_digest = Some(GOVERNANCE_QUALIFICATION.policy_digest);
    service.ipfs_request_auth_public_key = Some(governance_auth_public_key(GOVERNANCE_IPFS_HANDLE));
    service.checkpoint_store_handle = Some(GOVERNANCE_CHECKPOINT_HANDLE.to_owned());
    service.checkpoint_store_revision = Some(GOVERNANCE_QUALIFICATION.revision);
    service.checkpoint_store_policy_digest = Some(GOVERNANCE_QUALIFICATION.policy_digest);
    if head_mode == "signed_http" {
        service.head_authenticator_handle = Some(GOVERNANCE_HEAD_HANDLE.to_owned());
        service.head_authenticator_revision = Some(GOVERNANCE_QUALIFICATION.revision);
        service.head_authenticator_policy_digest = Some(GOVERNANCE_QUALIFICATION.policy_digest);
        service.head_request_auth_public_key =
            Some(governance_auth_public_key(GOVERNANCE_HEAD_HANDLE));
    } else {
        service.head_authenticator_handle = None;
        service.head_authenticator_revision = None;
        service.head_authenticator_policy_digest = None;
        service.head_request_auth_public_key = None;
    }
}

fn governance_service_projection(
    signed_head: bool,
) -> GovernanceDagServiceBindingProjectionV1<'static> {
    GovernanceDagServiceBindingProjectionV1 {
        ipfs_authenticator: GovernanceDagRequestAuthBindingProjectionV1 {
            handle: GOVERNANCE_IPFS_HANDLE,
            qualification: GOVERNANCE_QUALIFICATION,
            public_key: governance_auth_public_key(GOVERNANCE_IPFS_HANDLE),
        },
        head_authenticator: signed_head.then(|| GovernanceDagRequestAuthBindingProjectionV1 {
            handle: GOVERNANCE_HEAD_HANDLE,
            qualification: GOVERNANCE_QUALIFICATION,
            public_key: governance_auth_public_key(GOVERNANCE_HEAD_HANDLE),
        }),
        request_auth_max_body_bytes: 65_536,
        checkpoint_store_handle: GOVERNANCE_CHECKPOINT_HANDLE,
        checkpoint_store_qualification: GOVERNANCE_QUALIFICATION,
    }
}

fn configure_governance_producer(config: &mut Config) {
    let storage = &mut config.torii.sorafs_storage;
    storage.enabled = true;
    storage.governance_dag_dir = Some("/var/lib/iroha/governance-producer".into());
    storage.governance_dag_publisher_peer_id = Some(GOVERNANCE_PUBLISHER_PEER_ID.to_owned());
    storage.governance_dag_signer_handle = Some(GOVERNANCE_SIGNER_HANDLE.to_owned());
    storage.governance_dag_signer_revision = Some(GOVERNANCE_QUALIFICATION.revision);
    storage.governance_dag_signer_policy_digest = Some(GOVERNANCE_QUALIFICATION.policy_digest);
    storage.governance_dag_publisher_public_key_hex =
        Some(hex::encode(governance_signer_public_key(0x73)));

    let service = &mut storage.governance_dag_service;
    service.enabled = false;
    service.checkpoint_store_handle = Some(GOVERNANCE_CHECKPOINT_HANDLE.to_owned());
    service.checkpoint_store_revision = Some(GOVERNANCE_QUALIFICATION.revision);
    service.checkpoint_store_policy_digest = Some(GOVERNANCE_QUALIFICATION.policy_digest);
}

fn governance_service_dependencies(include_head: bool) -> IrohaRuntimeDeps {
    let dependencies = IrohaRuntimeDeps::default()
        .with_sorafs_governance_dag_ipfs_authenticator(Arc::new(GovernanceAuthenticator::new(
            GOVERNANCE_IPFS_HANDLE,
        )))
        .with_sorafs_governance_dag_checkpoint_store(
            Arc::new(GovernanceCheckpointStore::default()),
        );
    if include_head {
        dependencies.with_sorafs_governance_dag_head_authenticator(Arc::new(
            GovernanceAuthenticator::new(GOVERNANCE_HEAD_HANDLE),
        ))
    } else {
        dependencies
    }
}

macro_rules! define_explicit_test_signer {
    ($name:ident, $role:ident, $handle:literal, $seed:literal, $signer_trait:ident, $error:ident) => {
        struct $name {
            public_key: iroha_crypto::PublicKey,
        }

        impl $name {
            fn new() -> Self {
                let keypair = iroha_crypto::KeyPair::try_from_seed(
                    vec![$seed; 32],
                    iroha_crypto::Algorithm::Ed25519,
                )
                .expect("derive explicit runtime-signer fixture");
                Self {
                    public_key: keypair.public_key().clone(),
                }
            }

            fn expected_binding(&self) -> iroha_torii::SorafsNativeTransactionSignerBindingV1 {
                iroha_torii::SorafsNativeTransactionSignerBindingV1::try_new(
                    iroha_torii::SorafsNativeTransactionSignerRoleV1::$role,
                    $handle,
                    iroha_data_model::account::AccountId::new(self.public_key.clone()),
                    self.public_key.clone(),
                    iroha_torii::SorafsNativeTransactionSignerQualificationV1::new(1, [$seed; 32]),
                )
                .expect("valid explicit runtime-signer binding")
            }
        }

        impl iroha_torii::SorafsNativeTransactionSignerProviderV1 for $name {
            fn role(&self) -> iroha_torii::SorafsNativeTransactionSignerRoleV1 {
                iroha_torii::SorafsNativeTransactionSignerRoleV1::$role
            }

            fn handle(&self) -> &str {
                $handle
            }

            fn authority(&self) -> iroha_data_model::account::AccountId {
                iroha_data_model::account::AccountId::new(self.public_key.clone())
            }

            fn public_key(
                &self,
            ) -> Result<
                iroha_crypto::PublicKey,
                iroha_torii::SorafsNativeTransactionSignerProbeErrorV1,
            > {
                Ok(self.public_key.clone())
            }

            fn qualification(
                &self,
            ) -> Result<
                iroha_torii::SorafsNativeTransactionSignerQualificationV1,
                iroha_torii::SorafsNativeTransactionSignerProbeErrorV1,
            > {
                Ok(iroha_torii::SorafsNativeTransactionSignerQualificationV1::new(1, [$seed; 32]))
            }
        }

        impl iroha_torii::$signer_trait for $name {
            fn sign(
                &self,
                _payload: iroha_data_model::transaction::TransactionPayload,
            ) -> Result<iroha_data_model::transaction::SignedTransaction, iroha_torii::$error> {
                Err(iroha_torii::$error::Refused)
            }
        }
    };
}

define_explicit_test_signer!(
    ProofOutcomeTestSigner,
    ProofOutcome,
    "hsm://registry/proof-outcome/primary",
    0x31,
    SoraFsProofOutcomeTransactionSigner,
    SoraFsProofOutcomeSigningError
);
define_explicit_test_signer!(
    RepairTestSigner,
    Repair,
    "hsm://registry/repair/primary",
    0x32,
    SoraFsRepairTransactionSigner,
    SoraFsRepairTransactionSigningError
);
define_explicit_test_signer!(
    ReserveTestSigner,
    Reserve,
    "hsm://registry/reserve/primary",
    0x33,
    SoraFsReserveTransactionSigner,
    SoraFsReserveTransactionSigningError
);
define_explicit_test_signer!(
    OrderbookTestSigner,
    Orderbook,
    "hsm://registry/orderbook/primary",
    0x34,
    SoraFsOrderbookTransactionSigner,
    SoraFsOrderbookTransactionSigningError
);

struct RoleConfusedProofOutcomeSigner(ProofOutcomeTestSigner);

impl iroha_torii::SorafsNativeTransactionSignerProviderV1 for RoleConfusedProofOutcomeSigner {
    fn role(&self) -> iroha_torii::SorafsNativeTransactionSignerRoleV1 {
        iroha_torii::SorafsNativeTransactionSignerRoleV1::Repair
    }

    fn handle(&self) -> &str {
        iroha_torii::SorafsNativeTransactionSignerProviderV1::handle(&self.0)
    }

    fn authority(&self) -> iroha_data_model::account::AccountId {
        iroha_torii::SorafsNativeTransactionSignerProviderV1::authority(&self.0)
    }

    fn public_key(
        &self,
    ) -> Result<iroha_crypto::PublicKey, iroha_torii::SorafsNativeTransactionSignerProbeErrorV1>
    {
        iroha_torii::SorafsNativeTransactionSignerProviderV1::public_key(&self.0)
    }

    fn qualification(
        &self,
    ) -> Result<
        iroha_torii::SorafsNativeTransactionSignerQualificationV1,
        iroha_torii::SorafsNativeTransactionSignerProbeErrorV1,
    > {
        iroha_torii::SorafsNativeTransactionSignerProviderV1::qualification(&self.0)
    }
}

impl iroha_torii::SoraFsProofOutcomeTransactionSigner for RoleConfusedProofOutcomeSigner {
    fn sign(
        &self,
        _payload: iroha_data_model::transaction::TransactionPayload,
    ) -> Result<
        iroha_data_model::transaction::SignedTransaction,
        iroha_torii::SoraFsProofOutcomeSigningError,
    > {
        Err(iroha_torii::SoraFsProofOutcomeSigningError::Refused)
    }
}

fn default_runtime_config() -> Config {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../defaults/kagami/iroha3-dev/config.toml");
    Config::from_toml_source(
        TomlSource::from_file(path).expect("read checked-in default daemon config"),
    )
    .expect("resolve checked-in default daemon config")
}

fn configure_moderation_runtime(config: &mut Config) {
    let maintenance_key = KeyPair::try_from_seed(vec![0xC1; 32], Algorithm::Ed25519)
        .expect("moderation maintenance key");
    let strict_qualification =
        iroha_torii::sorafs::moderation_runtime::torii_moderation_strict_ingress_qualification_v1();
    config.torii.sorafs_storage.moderation_orchestrator = Some(
        iroha_config::parameters::actual::SorafsModerationOrchestrator {
            checkpoint_path: Path::new("/var/lib/iroha/sorafs/moderation.to").to_path_buf(),
            checkpoint_store_handle: "sealed://sorafs/moderation/checkpoint-primary".to_owned(),
            checkpoint_store_revision: 7,
            checkpoint_store_policy_digest: [0xC7; 32],
            maintenance_authority: iroha_data_model::account::AccountId::new(
                maintenance_key.public_key().clone(),
            ),
            transaction_signer_handle: "hsm://sorafs/moderation/signer-primary".to_owned(),
            transaction_signer_revision: 8,
            transaction_signer_policy_digest: [0xC8; 32],
            strict_ingress_handle:
                iroha_torii::sorafs::moderation_runtime::TORII_MODERATION_STRICT_INGRESS_HANDLE_V1
                    .to_owned(),
            strict_ingress_revision: strict_qualification.revision(),
            strict_ingress_policy_digest: strict_qualification.policy_digest(),
            settlement_handoff_handle: "queue://sorafs/moderation/settlement-primary".to_owned(),
            settlement_handoff_revision: 9,
            settlement_handoff_policy_digest: [0xC9; 32],
            publication_handoff_handle: "dag://sorafs/moderation/publication-primary".to_owned(),
            publication_handoff_revision: 10,
            publication_handoff_policy_digest: [0xCA; 32],
            panel_notification_handle: "queue://sorafs/moderation/notification-primary".to_owned(),
            panel_notification_revision: 11,
            panel_notification_policy_digest: [0xCB; 32],
            max_cases: 128,
            max_events: 512,
            max_outbox_entries: 128,
            max_idempotency_records: 512,
            max_handoffs: 128,
            max_submit_attempts: 4,
            checkpoint_max_bytes: Bytes(4 * 1024 * 1024),
            worker_interval: Duration::from_secs(1),
            maintenance_batch_limit: 64,
        },
    );
}

#[test]
fn moderation_strict_ingress_is_qualified_during_catalog_projection() {
    let mut config = default_runtime_config();
    configure_moderation_runtime(&mut config);

    let bindings = IrohaRuntimeProviderBindingsV1::try_from_config(&config)
        .expect("qualify Torii strict ingress before broker projection");
    assert!(bindings.iter().all(|binding| {
        binding.handle()
            != iroha_torii::sorafs::moderation_runtime::TORII_MODERATION_STRICT_INGRESS_HANDLE_V1
    }));
}

#[test]
fn moderation_strict_ingress_preflight_rejects_missing_substituted_stale_and_test_bindings() {
    for (mutation, expected) in [
        (0, IrohaRuntimeProviderRegistryErrorV1::BindingMismatch),
        (1, IrohaRuntimeProviderRegistryErrorV1::BindingMismatch),
        (2, IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked),
        (3, IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked),
        (4, IrohaRuntimeProviderRegistryErrorV1::TestProviderRejected),
    ] {
        let mut config = default_runtime_config();
        configure_moderation_runtime(&mut config);
        let moderation = config
            .torii
            .sorafs_storage
            .moderation_orchestrator
            .as_mut()
            .expect("configured moderation runtime");
        match mutation {
            0 => moderation.strict_ingress_handle.clear(),
            1 => {
                moderation.strict_ingress_handle =
                    "torii.sorafs.moderation-strict-ingress.secondary".to_owned();
            }
            2 => moderation.strict_ingress_revision += 1,
            3 => moderation.strict_ingress_policy_digest = [0xD1; 32],
            4 => {
                moderation.strict_ingress_handle =
                    "torii.sorafs.moderation-test-ingress.v1".to_owned();
            }
            _ => unreachable!(),
        }

        assert!(matches!(
            resolve_runtime_deps(&config, Some(&EmptyRegistry)),
            Err(error) if error == expected
        ));
    }
}

fn configure_provider_ingest_runtime(config: &mut Config) {
    let completion_signer =
        iroha_crypto::KeyPair::try_from_seed(vec![0x61; 32], iroha_crypto::Algorithm::Ed25519)
            .expect("provider-ingest completion signer key");
    config.torii.sorafs_storage.provider_ingest_runtime = Some(
        iroha_config::parameters::actual::SorafsProviderIngestRuntime {
            authenticated_source_fetch_handle: "network://sorafs/provider-ingest/source-primary"
                .to_owned(),
            authenticated_source_fetch_revision: 5,
            authenticated_source_fetch_policy_digest: [0xB1; 32],
            completion_signer_resolver_handle: "hsm://sorafs/provider-ingest/resolver-primary"
                .to_owned(),
            completion_signer_resolver_revision: 6,
            completion_signer_resolver_policy_digest: [0xB2; 32],
            completion_signer_handle: "pkcs11://sorafs/provider-ingest/signer-primary".to_owned(),
            completion_signer_adapter_revision: 3,
            completion_signer_policy: sorafs_node::ProviderIngestCompletionSignerPolicyV1 {
                policy_id: [0xA1; 32],
                revision: 1,
                predecessor_digest: None,
                policy_digest: [0xA2; 32],
            },
            completion_signer_algorithm: iroha_crypto::Algorithm::Ed25519,
            completion_signer_public_key: completion_signer.public_key().clone(),
            checkpoint_store_handle: "sealed://sorafs/provider-ingest/checkpoint-primary"
                .to_owned(),
            checkpoint_store_revision: 7,
            checkpoint_store_policy_digest: [0xA7; 32],
            scan_interval_ms: 1_000,
            max_page_rows: 64,
            max_pages_per_tick: 4,
            max_source_jobs_per_tick: 32,
            max_source_providers: 1_024,
            source_operation_timeout_ms: 30_000,
            source_lease_renew_interval_ms: 5_000,
            signer_timeout_ms: 10_000,
            ingress_timeout_ms: 10_000,
            completion_transaction_ttl_ms: 30_000,
            finalized_archive:
                iroha_config::parameters::actual::SorafsProviderIngestFinalizedArchive {
                    relative_root: "provider-ingest-finalized-archive-v1".into(),
                    max_record_bytes: 128 * 1024 * 1024,
                    max_archive_entries: 1_000_000,
                    max_total_bytes: 64 * 1024 * 1024 * 1024,
                    max_providers_per_anchor: 1_024,
                    max_orders_per_provider: 256,
                    max_total_orders_per_anchor: 256,
                    max_page_rows: 64,
                    max_kura_tip_lag_blocks: 2,
                    retention_authority: None,
                },
            outbox: iroha_config::parameters::actual::SorafsProviderIngestOutbox {
                max_active_entries: 32,
                max_terminal_entries: 4_096,
                max_attempts: 8,
                checkpoint_max_bytes: Bytes(160 * 1024 * 1024),
                checkpoint_operation_timeout_ms: 30_000,
                source_lease_ttl_ms: 30_000,
                retry_base_delay_ms: 1_000,
                retry_max_delay_ms: 60_000,
                terminal_retention_blocks: 100_000,
                max_signed_transaction_bytes: Bytes(1024 * 1024),
                max_status_page_size: 256,
            },
        },
    );
}

fn configure_reputation_runtime(config: &mut Config) {
    config.torii.sorafs_storage.reputation_runtime = Some(
            iroha_config::parameters::actual::SorafsReputationRuntime {
                state_dir: Path::new("/var/lib/iroha/sorafs/reputation").to_path_buf(),
                finalized_archive_root: Path::new(
                    "/var/lib/iroha/sorafs/reputation-finalized-archive",
                )
                .to_path_buf(),
                finalized_archive_max_record_bytes: 4 * 1024 * 1024,
                finalized_archive_max_entries: 4_096,
                finalized_archive_max_total_bytes: 256 * 1024 * 1024,
                finalized_archive_max_kura_tip_lag_blocks: 2,
                finalized_archive_retention_authority: Some(
                    iroha_config::parameters::actual::
                        SorafsReputationFinalizedArchiveRetentionAuthority {
                            handle: "sealed://sorafs/reputation/retention-primary".to_owned(),
                            revision: 9,
                            policy_digest: [0xC9; 32],
                        },
                ),
                window_start_height: 1,
                window_end_height: 10,
                finalized_query_handle: "ledger://sorafs/reputation/finalized-primary".to_owned(),
                journal_checkpoint_provider_handle:
                    "sealed://sorafs/reputation/journal-primary".to_owned(),
                journal_checkpoint_provider_revision: 1,
                journal_checkpoint_provider_policy_digest: [0x60; 32],
                journal_transaction_submitter_handle:
                    "queue://sorafs/reputation/journal-primary".to_owned(),
                journal_transaction_submitter_revision: 11,
                journal_transaction_submitter_policy_digest: [0x61; 32],
                threshold_signer_handle: "hsm://sorafs/reputation/threshold-primary".to_owned(),
                threshold_signer_revision: 12,
                threshold_signer_policy_digest: [0x62; 32],
                governance_dag_handle: "dag://sorafs/reputation/publisher-primary".to_owned(),
                governance_dag_revision: 13,
                governance_dag_policy_digest: [0x63; 32],
                governance_publisher_peer_id: b"12D3KooWProductionPublisher".to_vec(),
                governance_publisher_public_key: [0x73; 32],
                poll_interval: Duration::from_secs(1),
                page_items: 64,
                max_pages_per_batch: 4_096,
                max_providers: 65_536,
                max_pending_events: 65_536,
                max_replay_receipts: 262_144,
                max_material_delivery_failures: 64,
                ingest_checkpoint_max_bytes: Bytes(64 * 1024 * 1024),
                publication_checkpoint_max_bytes: Bytes(32 * 1024 * 1024),
                por_success_bps: 2_200,
                pdp_success_bps: 2_000,
                potr_success_bps: 1_800,
                latency_bps: 1_500,
                dispute_bps: 1_000,
                token_violation_bps: 500,
                repair_breach_bps: 1_000,
            },
        );
}

fn configure_evidence_viewer(config: &mut Config) {
    config.torii.sorafs_storage.evidence_viewer =
        Some(iroha_config::parameters::actual::SorafsEvidenceViewer {
            checkpoint_path: Path::new("/var/lib/iroha/sorafs/evidence-viewer.to").to_path_buf(),
            checkpoint_max_bytes: Bytes(64 * 1024 * 1024),
            checkpoint_store_handle: EVIDENCE_CHECKPOINT_HANDLE.to_owned(),
            checkpoint_store_revision: EVIDENCE_CHECKPOINT_QUALIFICATION.revision(),
            checkpoint_store_policy_digest: EVIDENCE_CHECKPOINT_QUALIFICATION.policy_digest(),
            session_ttl: Duration::from_secs(15 * 60),
            grant_ttl: Duration::from_secs(5 * 60),
            challenge_ttl: Duration::from_secs(60),
            max_range_bytes: Bytes(64 * 1024 * 1024),
            max_challenges: 1_024,
            max_sessions: 1_024,
            max_receipts: 4_096,
            max_idempotency_records: 4_096,
            retention_after_expiry: Duration::from_secs(24 * 60 * 60),
            webauthn_rp_id: "review.example".to_owned(),
            webauthn_allowed_origins: vec!["https://review.example".to_owned()],
            webauthn_handle: "webauthn://sorafs/evidence-viewer/primary".to_owned(),
            webauthn_revision: 11,
            webauthn_policy_digest: [0xA1; 32],
            grant_handle: "kms://sorafs/evidence-viewer/grants-primary".to_owned(),
            grant_revision: 12,
            grant_policy_digest: [0xA2; 32],
            erasure_handle: "kms://sorafs/evidence-viewer/erasure-primary".to_owned(),
            erasure_revision: 13,
            erasure_policy_digest: [0xA3; 32],
            compaction_archive_handle: EVIDENCE_ARCHIVE_HANDLE.to_owned(),
            compaction_archive_id: EVIDENCE_ARCHIVE_ID,
            compaction_archive_revision: EVIDENCE_ARCHIVE_QUALIFICATION.revision(),
            compaction_archive_policy_digest: EVIDENCE_ARCHIVE_QUALIFICATION.policy_digest(),
            compaction_archive_public_key: evidence_archive_public_key(),
            compaction_interval: Duration::from_secs(60),
            compaction_max_records: 256,
            receipt_signer_handle: "hsm://sorafs/evidence-viewer/receipts-primary".to_owned(),
            receipt_signer_revision: 14,
            receipt_signer_policy_digest: [0xA4; 32],
            receipt_signer_public_key: evidence_archive_public_key(),
            transparency_publisher_handle: EVIDENCE_TRANSPARENCY_PUBLISHER_HANDLE.to_owned(),
            transparency_publisher_revision: EVIDENCE_TRANSPARENCY_PUBLISHER_QUALIFICATION
                .revision(),
            transparency_publisher_policy_digest: EVIDENCE_TRANSPARENCY_PUBLISHER_QUALIFICATION
                .policy_digest(),
            transparency_publisher_public_key: evidence_archive_public_key(),
        });
}

fn evidence_archive_request() -> IrohaRuntimeProviderBindingsV1 {
    let mut config = default_runtime_config();
    configure_evidence_viewer(&mut config);
    let viewer = config
        .torii
        .sorafs_storage
        .evidence_viewer
        .as_ref()
        .expect("configured evidence viewer");
    IrohaRuntimeProviderBindingsV1 {
        chain_id: "evidence-viewer-archive-test-chain".to_owned(),
        bindings: vec![
            IrohaRuntimeProviderBindingV1::try_new_evidence_viewer_archive(viewer)
                .expect("valid evidence-viewer archive request"),
        ],
    }
}

fn evidence_transparency_publisher_request() -> IrohaRuntimeProviderBindingsV1 {
    let mut config = default_runtime_config();
    configure_evidence_viewer(&mut config);
    let viewer = config
        .torii
        .sorafs_storage
        .evidence_viewer
        .as_ref()
        .expect("configured evidence viewer");
    IrohaRuntimeProviderBindingsV1 {
        chain_id: "evidence-viewer-transparency-test-chain".to_owned(),
        bindings: vec![
            IrohaRuntimeProviderBindingV1::try_new_evidence_viewer_transparency_publisher(viewer)
                .expect("valid evidence-viewer transparency publisher request"),
        ],
    }
}

fn actual_native_signer_binding(
    binding: &iroha_torii::SorafsNativeTransactionSignerBindingV1,
) -> iroha_config::parameters::actual::SorafsNativeTransactionSignerBinding {
    iroha_config::parameters::actual::SorafsNativeTransactionSignerBinding {
        handle: binding.handle().to_owned(),
        authority: binding.authority().clone(),
        algorithm: binding
            .public_key()
            .try_algorithm()
            .expect("fixture key algorithm"),
        public_key: binding.public_key().clone(),
        revision: binding.qualification().revision(),
        policy_digest: binding.qualification().policy_digest(),
    }
}

fn observed_native_signer_binding(
    provider: &(impl iroha_torii::SorafsNativeTransactionSignerProviderV1 + ?Sized),
) -> iroha_torii::SorafsNativeTransactionSignerBindingV1 {
    iroha_torii::SorafsNativeTransactionSignerBindingV1::try_new(
        provider.role(),
        provider.handle(),
        provider.authority(),
        provider
            .public_key()
            .expect("qualified provider public key"),
        provider
            .qualification()
            .expect("qualified provider qualification"),
    )
    .expect("qualified provider exposes a valid immutable binding")
}

fn native_signer_catalog(
    entries: impl IntoIterator<
        Item = (
            IrohaRuntimeProviderSlotV1,
            iroha_torii::SorafsNativeTransactionSignerBindingV1,
        ),
    >,
) -> IrohaRuntimeProviderBindingsV1 {
    let mut bindings = entries
        .into_iter()
        .map(|(slot, binding)| {
            IrohaRuntimeProviderBindingV1::try_new_native_signer(slot, binding)
                .expect("valid native signer catalog entry")
        })
        .collect::<Vec<_>>();
    bindings.sort_unstable_by_key(IrohaRuntimeProviderBindingV1::slot);
    IrohaRuntimeProviderBindingsV1 {
        chain_id: "production-chain".to_owned(),
        bindings,
    }
}

fn one_binding_catalog() -> IrohaRuntimeProviderBindingsV1 {
    IrohaRuntimeProviderBindingsV1 {
        chain_id: "production-chain".to_owned(),
        bindings: vec![
            IrohaRuntimeProviderBindingV1::try_new(
                IrohaRuntimeProviderSlotV1::BillingStatementSigner,
                "kms://billing/statement-primary",
                Some(1),
                Some([0x51; 32]),
            )
            .expect("valid production binding"),
        ],
    }
}

#[test]
fn production_handle_filter_rejects_test_markers_and_noncanonical_text() {
    for rejected in [
        "",
        "kms://cluster/test/signer",
        "mock.signer",
        "provider placeholder",
        "provider\nprimary",
        "https://operator:secret@host",
        "https://host/source?token=secret",
        "https://host/source#fragment",
        "https://host/%73ource",
    ] {
        assert!(!is_production_runtime_handle(rejected), "{rejected:?}");
    }
    assert!(is_production_runtime_handle(
        "pkcs11://cluster-a/sorafs-primary"
    ));
}

#[test]
fn binding_rejects_partial_or_zero_qualification() {
    let slot = IrohaRuntimeProviderSlotV1::BillingStatementSigner;
    for (revision, digest) in [
        (Some(0), Some([1; 32])),
        (Some(1), Some([0; 32])),
        (Some(1), None),
        (None, Some([1; 32])),
    ] {
        assert_eq!(
            IrohaRuntimeProviderBindingV1::try_new(
                slot,
                "kms://billing/statement-primary",
                revision,
                digest,
            ),
            Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot))
        );
    }
}

#[test]
fn registry_errors_do_not_echo_handles_or_provider_diagnostics() {
    for error in [
        IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
            IrohaRuntimeProviderSlotV1::GatewayAcmeClient,
        ),
        IrohaRuntimeProviderRegistryErrorV1::MissingRegistry,
        IrohaRuntimeProviderRegistryErrorV1::Unavailable,
        IrohaRuntimeProviderRegistryErrorV1::BindingMismatch,
        IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked,
        IrohaRuntimeProviderRegistryErrorV1::TestProviderRejected,
        IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution,
        IrohaRuntimeProviderRegistryErrorV1::UnexpectedProviders,
    ] {
        let rendered = error.to_string();
        assert!(!rendered.contains("pkcs11"));
        assert!(!rendered.contains("credential"));
        assert!(!rendered.contains("private"));
    }
}

#[test]
fn disabled_services_need_no_registry() {
    let bindings = IrohaRuntimeProviderBindingsV1 {
        chain_id: "default-chain".to_owned(),
        bindings: Vec::new(),
    };

    let dependencies =
        resolve_runtime_deps_from_bindings(&bindings, None).expect("empty default resolution");

    assert!(dependencies.is_empty());
}

#[test]
fn configured_provider_binding_requires_registry() {
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&one_binding_catalog(), None),
        Err(IrohaRuntimeProviderRegistryErrorV1::MissingRegistry)
    ));
}

#[test]
fn configured_provider_binding_rejects_empty_resolution() {
    let registry: Arc<dyn IrohaRuntimeProviderRegistryV1> = Arc::new(EmptyRegistry);
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&one_binding_catalog(), Some(registry.as_ref())),
        Err(IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution)
    ));
}

#[test]
fn evidence_viewer_catalog_projects_exact_checkpoint_store_qualification() {
    let mut config = default_runtime_config();
    configure_evidence_viewer(&mut config);

    let bindings = IrohaRuntimeProviderBindingsV1::try_from_config(&config)
        .expect("project evidence-viewer provider bindings");
    assert_eq!(
        bindings
            .iter()
            .filter(|binding| matches!(
                binding.slot(),
                IrohaRuntimeProviderSlotV1::EvidenceViewerWebAuthn
                    | IrohaRuntimeProviderSlotV1::EvidenceViewerGrantAuthority
                    | IrohaRuntimeProviderSlotV1::EvidenceViewerReceiptSigner
                    | IrohaRuntimeProviderSlotV1::EvidenceViewerErasure
                    | IrohaRuntimeProviderSlotV1::EvidenceViewerCheckpointStore
                    | IrohaRuntimeProviderSlotV1::EvidenceViewerCompactionArchive
                    | IrohaRuntimeProviderSlotV1::EvidenceViewerTransparencyPublisher
            ))
            .count(),
        7
    );
    let webauthn = bindings
        .iter()
        .find(|binding| binding.slot() == IrohaRuntimeProviderSlotV1::EvidenceViewerWebAuthn)
        .expect("WebAuthn binding");
    assert_eq!(
        webauthn.evidence_viewer_webauthn_binding(),
        Some(&EvidenceViewerWebAuthnBindingV1 {
            rp_id: "review.example".to_owned(),
            allowed_origins: vec!["https://review.example".to_owned()],
            challenge_ttl_ms: 60_000,
        })
    );
    let grants = bindings
        .iter()
        .find(|binding| binding.slot() == IrohaRuntimeProviderSlotV1::EvidenceViewerGrantAuthority)
        .expect("grant binding");
    assert_eq!(grants.evidence_viewer_grant_ttl_ms(), Some(300_000));
    let receipt_signer = bindings
        .iter()
        .find(|binding| binding.slot() == IrohaRuntimeProviderSlotV1::EvidenceViewerReceiptSigner)
        .expect("receipt-signer binding");
    assert_eq!(
        receipt_signer.evidence_viewer_receipt_signer_public_key(),
        Some(evidence_archive_public_key())
    );
    let checkpoint_store = bindings
        .iter()
        .find(|binding| binding.slot() == IrohaRuntimeProviderSlotV1::EvidenceViewerCheckpointStore)
        .expect("checkpoint-store binding");

    assert_eq!(checkpoint_store.handle(), EVIDENCE_CHECKPOINT_HANDLE);
    assert_eq!(
        checkpoint_store.revision(),
        Some(EVIDENCE_CHECKPOINT_QUALIFICATION.revision())
    );
    assert_eq!(
        checkpoint_store.policy_digest(),
        Some(EVIDENCE_CHECKPOINT_QUALIFICATION.policy_digest())
    );
    assert_eq!(
        checkpoint_store.evidence_viewer_checkpoint_max_bytes(),
        Some(64 * 1024 * 1024)
    );
    let archive = bindings
        .iter()
        .find(|binding| {
            binding.slot() == IrohaRuntimeProviderSlotV1::EvidenceViewerCompactionArchive
        })
        .expect("compaction-archive binding");
    assert_eq!(archive.handle(), EVIDENCE_ARCHIVE_HANDLE);
    assert_eq!(
        archive.revision(),
        Some(EVIDENCE_ARCHIVE_QUALIFICATION.revision())
    );
    assert_eq!(
        archive.policy_digest(),
        Some(EVIDENCE_ARCHIVE_QUALIFICATION.policy_digest())
    );
    assert_eq!(
        archive.evidence_viewer_archive_id(),
        Some(EVIDENCE_ARCHIVE_ID)
    );
    assert_eq!(
        archive.evidence_viewer_archive_public_key(),
        Some(evidence_archive_public_key())
    );
    assert_eq!(
        archive.evidence_viewer_archive_max_bytes(),
        Some(64 * 1024 * 1024 + 16 * 1024)
    );
    let transparency_publisher = bindings
        .iter()
        .find(|binding| {
            binding.slot() == IrohaRuntimeProviderSlotV1::EvidenceViewerTransparencyPublisher
        })
        .expect("transparency-publisher binding");
    assert_eq!(
        transparency_publisher.handle(),
        EVIDENCE_TRANSPARENCY_PUBLISHER_HANDLE
    );
    assert_eq!(
        transparency_publisher.revision(),
        Some(EVIDENCE_TRANSPARENCY_PUBLISHER_QUALIFICATION.revision())
    );
    assert_eq!(
        transparency_publisher.policy_digest(),
        Some(EVIDENCE_TRANSPARENCY_PUBLISHER_QUALIFICATION.policy_digest())
    );
    assert_eq!(
        transparency_publisher.evidence_viewer_transparency_publisher_public_key(),
        Some(evidence_archive_public_key())
    );
}

#[test]
fn evidence_viewer_catalog_rejects_test_marked_checkpoint_store() {
    let mut config = default_runtime_config();
    configure_evidence_viewer(&mut config);
    config
        .torii
        .sorafs_storage
        .evidence_viewer
        .as_mut()
        .expect("configured evidence viewer")
        .checkpoint_store_handle = "sealed://sorafs/evidence-viewer/test".to_owned();

    assert!(matches!(
        IrohaRuntimeProviderBindingsV1::try_from_config(&config),
        Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
            IrohaRuntimeProviderSlotV1::EvidenceViewerCheckpointStore
        ))
    ));
}

#[test]
fn evidence_viewer_checkpoint_store_resolution_is_exactly_scoped() {
    let binding = IrohaRuntimeProviderBindingV1::try_new(
        IrohaRuntimeProviderSlotV1::EvidenceViewerCheckpointStore,
        EVIDENCE_CHECKPOINT_HANDLE,
        Some(EVIDENCE_CHECKPOINT_QUALIFICATION.revision()),
        Some(EVIDENCE_CHECKPOINT_QUALIFICATION.policy_digest()),
    )
    .expect("valid evidence-viewer checkpoint-store binding");
    let requested = IrohaRuntimeProviderBindingsV1 {
        chain_id: "production-chain".to_owned(),
        bindings: vec![binding],
    };
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&requested, Some(&EmptyRegistry)),
        Err(IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution)
    ));

    let checkpoint_store = Arc::new(EvidenceViewerCheckpointStore);
    let registry = FixedRegistry(
        IrohaRuntimeDeps::default()
            .with_sorafs_evidence_viewer_checkpoint_store(checkpoint_store.clone()),
    );
    let resolved = resolve_runtime_deps_from_bindings(&requested, Some(&registry))
        .expect("resolve the requested checkpoint-store dependency");
    assert!(resolved.sorafs_evidence_viewer_checkpoint_store.is_some());

    let unrequested = IrohaRuntimeProviderBindingsV1 {
        chain_id: "production-chain".to_owned(),
        bindings: Vec::new(),
    };
    let registry = FixedRegistry(
        IrohaRuntimeDeps::default().with_sorafs_evidence_viewer_checkpoint_store(checkpoint_store),
    );
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&unrequested, Some(&registry)),
        Err(IrohaRuntimeProviderRegistryErrorV1::UnexpectedProviders)
    ));
}

#[test]
fn evidence_viewer_archive_resolution_is_exactly_scoped_and_qualified() {
    let requested = evidence_archive_request();
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&requested, Some(&EmptyRegistry)),
        Err(IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution)
    ));

    let archive = Arc::new(EvidenceViewerCompactionArchive::exact());
    let registry = FixedRegistry(
        IrohaRuntimeDeps::default().with_sorafs_evidence_viewer_compaction_archive(archive.clone()),
    );
    let resolved = resolve_runtime_deps_from_bindings(&requested, Some(&registry))
        .expect("resolve exact evidence-viewer compaction archive");
    assert!(resolved.sorafs_evidence_viewer_compaction_archive.is_some());

    let unrequested = IrohaRuntimeProviderBindingsV1 {
        chain_id: "production-chain".to_owned(),
        bindings: Vec::new(),
    };
    let registry = FixedRegistry(
        IrohaRuntimeDeps::default().with_sorafs_evidence_viewer_compaction_archive(archive),
    );
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&unrequested, Some(&registry)),
        Err(IrohaRuntimeProviderRegistryErrorV1::UnexpectedProviders)
    ));
}

#[test]
fn evidence_viewer_archive_resolution_rejects_substitution_staleness_and_drift() {
    let requested = evidence_archive_request();

    let mut substituted = EvidenceViewerCompactionArchive::exact();
    substituted.archive_id = [0xF1; 32];
    let registry = FixedRegistry(
        IrohaRuntimeDeps::default()
            .with_sorafs_evidence_viewer_compaction_archive(Arc::new(substituted)),
    );
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&requested, Some(&registry)),
        Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch)
    ));

    let mut stale = EvidenceViewerCompactionArchive::exact();
    stale.qualification_error =
        Some(sorafs_node::evidence_viewer::EvidenceViewerRuntimeProviderReadinessErrorV1::Rejected);
    let registry = FixedRegistry(
        IrohaRuntimeDeps::default().with_sorafs_evidence_viewer_compaction_archive(Arc::new(stale)),
    );
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&requested, Some(&registry)),
        Err(IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked)
    ));

    let mut drifting = EvidenceViewerCompactionArchive::exact();
    drifting.later_qualification = Some(
        sorafs_node::evidence_viewer::EvidenceViewerRuntimeProviderQualificationV1::new(
            EVIDENCE_ARCHIVE_QUALIFICATION.revision() + 1,
            EVIDENCE_ARCHIVE_QUALIFICATION.policy_digest(),
        ),
    );
    let registry = FixedRegistry(
        IrohaRuntimeDeps::default()
            .with_sorafs_evidence_viewer_compaction_archive(Arc::new(drifting)),
    );
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&requested, Some(&registry)),
        Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch)
            | Err(IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked)
    ));
}

#[test]
fn evidence_viewer_transparency_publisher_resolution_is_exact_and_fail_closed() {
    let requested = evidence_transparency_publisher_request();
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&requested, Some(&EmptyRegistry)),
        Err(IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution)
    ));

    let publisher = Arc::new(EvidenceViewerTransparencyPublisher::exact());
    let registry = FixedRegistry(
        IrohaRuntimeDeps::default()
            .with_sorafs_evidence_viewer_transparency_publisher(publisher.clone()),
    );
    let resolved = resolve_runtime_deps_from_bindings(&requested, Some(&registry))
        .expect("resolve exact evidence-viewer transparency publisher");
    assert!(
        resolved
            .sorafs_evidence_viewer_transparency_publisher
            .is_some()
    );

    let unrequested = IrohaRuntimeProviderBindingsV1 {
        chain_id: "production-chain".to_owned(),
        bindings: Vec::new(),
    };
    let registry = FixedRegistry(
        IrohaRuntimeDeps::default().with_sorafs_evidence_viewer_transparency_publisher(publisher),
    );
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&unrequested, Some(&registry)),
        Err(IrohaRuntimeProviderRegistryErrorV1::UnexpectedProviders)
    ));

    let mut substituted = EvidenceViewerTransparencyPublisher::exact();
    substituted.public_key = [0xF1; 32];
    let registry = FixedRegistry(
        IrohaRuntimeDeps::default()
            .with_sorafs_evidence_viewer_transparency_publisher(Arc::new(substituted)),
    );
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&requested, Some(&registry)),
        Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch)
    ));

    let mut stale = EvidenceViewerTransparencyPublisher::exact();
    stale.qualification_error =
        Some(sorafs_node::evidence_viewer::EvidenceViewerRuntimeProviderReadinessErrorV1::Rejected);
    let registry = FixedRegistry(
        IrohaRuntimeDeps::default()
            .with_sorafs_evidence_viewer_transparency_publisher(Arc::new(stale)),
    );
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&requested, Some(&registry)),
        Err(IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked)
    ));
}
