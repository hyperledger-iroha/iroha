use super::build_line_tests::{minimal_config_table, multilane_config_table};
#[allow(unused_imports)]
use super::*;
use iroha_config_base::toml::TomlSource;

const GOVERNANCE_DAG_PUBLISHER_HANDLE: &str = "pkcs11:governance-dag-publisher";
const GOVERNANCE_DAG_PUBLISHER_PEER_ID: &str = "governance-dag-publisher";
const GOVERNANCE_DAG_PUBLISHER_POLICY_DIGEST: [u8; 32] = [0xA5; 32];
const GOVERNANCE_DAG_CHECKPOINT_STORE_HANDLE: &str = "sealed:governance-dag:producer-checkpoint";
const GOVERNANCE_DAG_CHECKPOINT_STORE_POLICY_DIGEST: [u8; 32] = [0xA6; 32];

#[derive(Debug)]
struct GovernanceDagPublisherBindingSigner {
    key_pair: iroha_crypto::KeyPair,
}

impl GovernanceDagPublisherBindingSigner {
    fn from_seed(seed: u8) -> Self {
        Self {
            key_pair: iroha_crypto::KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
                .expect("derive Governance DAG publisher key"),
        }
    }

    fn public_key_bytes(&self) -> [u8; 32] {
        self.key_pair
            .public_key()
            .to_bytes()
            .1
            .try_into()
            .expect("Ed25519 public key has 32 bytes")
    }
}

impl sorafs_node::GovernanceDagRuntimeSigner for GovernanceDagPublisherBindingSigner {
    fn handle(&self) -> &'static str {
        GOVERNANCE_DAG_PUBLISHER_HANDLE
    }

    fn qualification(
        &self,
    ) -> Result<sorafs_node::GovernanceDagRuntimeProviderQualificationV1, String> {
        Ok(
            sorafs_node::GovernanceDagRuntimeProviderQualificationV1::new(
                1,
                GOVERNANCE_DAG_PUBLISHER_POLICY_DIGEST,
            ),
        )
    }

    fn publisher_peer_id(&self) -> &[u8] {
        GOVERNANCE_DAG_PUBLISHER_PEER_ID.as_bytes()
    }

    fn public_key(&self) -> [u8; 32] {
        self.public_key_bytes()
    }

    fn sign(&self, payload: &[u8]) -> Result<[u8; 64], String> {
        iroha_crypto::Signature::try_new(self.key_pair.private_key(), payload)
            .map_err(|_| "deterministic Governance DAG signer refused request".to_owned())?
            .payload()
            .try_into()
            .map_err(|_| "deterministic Governance DAG signature width changed".to_owned())
    }
}

#[derive(Debug)]
struct GovernanceDagCheckpointBindingStore;

impl sorafs_node::GovernanceDagSealedCheckpointStore for GovernanceDagCheckpointBindingStore {
    fn handle(&self) -> &str {
        GOVERNANCE_DAG_CHECKPOINT_STORE_HANDLE
    }

    fn qualification(
        &self,
    ) -> Result<sorafs_node::GovernanceDagRuntimeProviderQualificationV1, String> {
        Ok(
            sorafs_node::GovernanceDagRuntimeProviderQualificationV1::new(
                1,
                GOVERNANCE_DAG_CHECKPOINT_STORE_POLICY_DIGEST,
            ),
        )
    }

    fn load(
        &self,
        _slot: sorafs_node::GovernanceDagSealedStateSlot,
    ) -> Result<Option<sorafs_node::GovernanceDagSealedStateRecord>, String> {
        Ok(None)
    }

    fn compare_and_swap(
        &self,
        _slot: sorafs_node::GovernanceDagSealedStateSlot,
        _expected_revision: Option<[u8; 32]>,
        _next: sorafs_node::GovernanceDagSealedStateRecord,
    ) -> Result<(), String> {
        Ok(())
    }

    fn delete(
        &self,
        _slot: sorafs_node::GovernanceDagSealedStateSlot,
        _expected_revision: [u8; 32],
    ) -> Result<(), String> {
        Ok(())
    }
}

fn governance_dag_publisher_public_key(seed: u8) -> [u8; 32] {
    GovernanceDagPublisherBindingSigner::from_seed(seed).public_key_bytes()
}

fn governance_dag_service_storage(
    public_key: [u8; 32],
) -> iroha_config::parameters::actual::SorafsStorage {
    let public_key_hex = hex::encode(public_key);
    let mut storage = iroha_config::parameters::actual::SorafsStorage::default();
    storage.enabled = true;
    storage.governance_dag_dir = Some(std::path::PathBuf::from("/var/lib/iroha/sorafs/governance"));
    storage.governance_dag_publisher_peer_id = Some(GOVERNANCE_DAG_PUBLISHER_PEER_ID.to_owned());
    storage.governance_dag_signer_handle = Some(GOVERNANCE_DAG_PUBLISHER_HANDLE.to_owned());
    storage.governance_dag_signer_revision = Some(1);
    storage.governance_dag_signer_policy_digest = Some(GOVERNANCE_DAG_PUBLISHER_POLICY_DIGEST);
    storage.governance_dag_service.enabled = true;
    storage.governance_dag_service.checkpoint_store_handle =
        Some(GOVERNANCE_DAG_CHECKPOINT_STORE_HANDLE.to_owned());
    storage.governance_dag_service.checkpoint_store_revision = Some(1);
    storage
        .governance_dag_service
        .checkpoint_store_policy_digest = Some(GOVERNANCE_DAG_CHECKPOINT_STORE_POLICY_DIGEST);
    storage.governance_dag_publisher_public_key_hex = Some(public_key_hex.clone());
    storage.governance_dag_service.publisher_public_key_hex = Some(public_key_hex);
    storage
}

fn startup_test_args(config: PathBuf, genesis_manifest_json: Option<PathBuf>) -> Args {
    Args {
        config: Some(config),
        genesis_manifest_json,
        startup: StartupArgs {
            check_config: false,
            write_kagemusha_catalog_qualification_seal: None,
            trace_config: false,
        },
        terminal_colors: false,
        language: None,
        sora: false,
        fastpq_execution_mode: None,
        fastpq_poseidon_mode: None,
        fastpq_device_class: None,
        fastpq_chip_family: None,
        fastpq_gpu_kind: None,
    }
}

fn compact_main_source() -> String {
    include_str!("../../main.rs")
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect()
}

fn reputation_startup_source() -> &'static str {
    include_str!("../../main.rs")
        .split_once(
            "let sorafs_reputation_runtime = if let Some(reputation_config) = \
                 sorafs_reputation_config",
        )
        .expect("reputation startup branch")
        .1
        .split_once("let sorafs_hedging_billing_runtime")
        .expect("reputation startup branch boundary")
        .0
}

#[cfg(target_os = "macos")]
struct MacosAclGuard {
    path: PathBuf,
}

#[cfg(target_os = "macos")]
impl Drop for MacosAclGuard {
    fn drop(&mut self) {
        let _ = std::process::Command::new("/bin/chmod")
            .arg("-N")
            .arg(&self.path)
            .status();
    }
}

#[cfg(target_os = "macos")]
fn add_macos_acl(path: &Path, entry: &str) -> MacosAclGuard {
    let output = std::process::Command::new("/bin/chmod")
        .arg("+a")
        .arg(entry)
        .arg(path)
        .output()
        .expect("run macOS chmod");
    assert!(
        output.status.success(),
        "chmod +a failed for {}: {}",
        path.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    MacosAclGuard {
        path: path.to_path_buf(),
    }
}

#[test]
fn high_priority_relay_subscribes_to_consensus_safety() {
    use iroha_p2p::network::{SubscriberFilter, message::Topic};

    assert_eq!(
        high_priority_relay_filter(),
        SubscriberFilter::topics([Topic::ConsensusSafety, Topic::Consensus, Topic::Control,])
    );
}

#[test]
fn standard_launcher_does_not_derive_six_sorafs_authority_signers_from_node_key() {
    let dependencies = IrohaRuntimeDeps::default();

    assert!(dependencies.sorafs_stream_token_signer.is_none());
    assert!(dependencies.sorafs_proof_outcome_signer.is_none());
    assert!(dependencies.sorafs_repair_transaction_signer.is_none());
    assert!(dependencies.sorafs_reserve_transaction_signer.is_none());
    assert!(dependencies.sorafs_orderbook_transaction_signer.is_none());
    assert!(dependencies.sorafs_moderation_transaction_signer.is_none());
    assert!(dependencies.sorafs_moderation_settlement_handoff.is_none());
    assert!(dependencies.sorafs_moderation_publication_handoff.is_none());
    assert!(dependencies.sorafs_moderation_panel_notification.is_none());
    assert!(
        dependencies
            .sorafs_governance_dag_ipfs_authenticator
            .is_none()
    );
    assert!(
        dependencies
            .sorafs_governance_dag_head_authenticator
            .is_none()
    );
    assert!(
        dependencies
            .sorafs_governance_dag_checkpoint_store
            .is_none()
    );
    assert!(
        dependencies
            .sorafs_appeal_finance_checkpoint_runtime
            .is_none()
    );
    assert!(dependencies.sorafs_evidence_viewer_webauthn.is_none());
    assert!(dependencies.sorafs_evidence_viewer_grants.is_none());
    assert!(dependencies.sorafs_evidence_viewer_receipt_signer.is_none());
    assert!(dependencies.sorafs_evidence_viewer_erasure.is_none());
    assert!(
        dependencies
            .sorafs_evidence_viewer_checkpoint_store
            .is_none()
    );
    assert!(
        dependencies
            .sorafs_evidence_viewer_compaction_archive
            .is_none()
    );
    assert!(
        dependencies
            .sorafs_pop_credential_provider_registry
            .is_none()
    );
    assert!(
        dependencies
            .sorafs_provider_ingest_checkpoint_runtime
            .is_none()
    );
    assert!(
        dependencies
            .sorafs_provider_ingest_retention_authority
            .is_none()
    );
    assert!(dependencies.sorafs_reputation_retention_authority.is_none());
}

#[test]
fn governance_dag_service_accepts_exact_embedded_publisher_binding() {
    let signer = Arc::new(GovernanceDagPublisherBindingSigner::from_seed(0x51));
    let public_key = signer.public_key_bytes();
    let storage = governance_dag_service_storage(public_key);
    let runtime_deps = IrohaRuntimeDeps::default().with_sorafs_governance_dag_signer(signer);

    validate_governance_dag_service_publisher_binding(
        &storage,
        runtime_deps.sorafs_governance_dag_signer.as_deref(),
    )
    .expect("service, producer configuration, and runtime signer must cross-bind");
    assert_eq!(
        storage.governance_dag_signer_handle.as_deref(),
        Some(GOVERNANCE_DAG_PUBLISHER_HANDLE)
    );
    assert_eq!(storage.governance_dag_signer_revision, Some(1));
    assert_eq!(
        storage.governance_dag_signer_policy_digest,
        Some(GOVERNANCE_DAG_PUBLISHER_POLICY_DIGEST)
    );
    assert_eq!(
        storage.governance_dag_publisher_peer_id.as_deref(),
        Some(GOVERNANCE_DAG_PUBLISHER_PEER_ID)
    );
    assert!(storage.governance_dag_dir.is_some());
}

#[test]
fn disabled_governance_dag_service_leaves_shared_checkpoint_store_for_local_producer() {
    let signer = Arc::new(GovernanceDagPublisherBindingSigner::from_seed(0x57));
    let mut storage = governance_dag_service_storage(signer.public_key_bytes());
    storage.governance_dag_service.enabled = false;
    storage.governance_dag_service.publisher_public_key_hex = None;
    let runtime_deps = IrohaRuntimeDeps::default()
        .with_sorafs_governance_dag_signer(signer)
        .with_sorafs_governance_dag_checkpoint_store(Arc::new(GovernanceDagCheckpointBindingStore));

    let launch = resolve_governance_dag_service_launch(&storage, &runtime_deps)
        .expect("disabled public service must leave producer-owned roles available");

    assert!(
        launch.is_none(),
        "disabled public service must not start a supervised service"
    );
    assert!(
        runtime_deps
            .sorafs_governance_dag_checkpoint_store
            .is_some(),
        "the same resolved checkpoint store remains available for NodeRuntimeDeps"
    );
}

#[test]
fn governance_dag_publisher_binding_signer_produces_valid_ed25519_signatures() {
    let signer = GovernanceDagPublisherBindingSigner::from_seed(0x50);
    let payload = b"irohad-governance-dag-publisher-binding";
    let signature =
        sorafs_node::GovernanceDagRuntimeSigner::sign(&signer, payload).expect("sign payload");
    let repeated =
        sorafs_node::GovernanceDagRuntimeSigner::sign(&signer, payload).expect("repeat signing");

    assert_eq!(signature, repeated);
    assert_eq!(
        sorafs_node::GovernanceDagRuntimeSigner::handle(&signer),
        GOVERNANCE_DAG_PUBLISHER_HANDLE
    );
    iroha_crypto::Signature::from_bytes(&signature)
        .verify(signer.key_pair.public_key(), payload)
        .expect("deterministic Governance DAG signature must verify");
}

#[test]
fn governance_dag_service_rejects_substituted_publisher_configuration() {
    let signer = GovernanceDagPublisherBindingSigner::from_seed(0x52);
    let producer_public_key = signer.public_key_bytes();
    let mut storage = governance_dag_service_storage(producer_public_key);
    storage.governance_dag_service.publisher_public_key_hex =
        Some(hex::encode(governance_dag_publisher_public_key(0x53)));

    let error = validate_governance_dag_service_publisher_binding(&storage, Some(&signer))
        .expect_err("substituted service publisher key must fail before state access");
    assert!(
        error
            .to_string()
            .contains("does not match the embedded producer configuration")
    );
}

#[test]
fn governance_dag_service_rejects_missing_or_substituted_runtime_signer() {
    let public_key = governance_dag_publisher_public_key(0x54);
    let storage = governance_dag_service_storage(public_key);

    let missing = resolve_governance_dag_service_launch(&storage, &IrohaRuntimeDeps::default())
        .expect_err("missing embedded producer signer must fail before state access");
    assert!(
        missing
            .to_string()
            .contains("requires the embedded producer runtime signer")
    );

    let substituted = GovernanceDagPublisherBindingSigner::from_seed(0x55);
    let error = validate_governance_dag_service_publisher_binding(&storage, Some(&substituted))
        .expect_err("substituted runtime signer must fail before state access");
    assert!(
        error
            .to_string()
            .contains("does not match the embedded producer runtime signer")
    );
}

#[test]
fn governance_dag_service_rejects_missing_embedded_producer_configuration() {
    let signer = GovernanceDagPublisherBindingSigner::from_seed(0x56);
    let public_key = signer.public_key_bytes();
    let mut storage = governance_dag_service_storage(public_key);
    storage.governance_dag_publisher_public_key_hex = None;

    let error = validate_governance_dag_service_publisher_binding(&storage, Some(&signer))
        .expect_err("missing embedded producer binding must fail before state access");
    assert!(
        error
            .to_string()
            .contains("requires the embedded producer public-key binding")
    );
}

#[test]
fn repository_iroha3_dev_default_config_requests_no_runtime_providers() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../defaults/kagami/iroha3-dev/config.toml");
    let config = Config::from_toml_source(
        TomlSource::from_file(path).expect("read checked-in iroha3-dev default config"),
    )
    .expect("resolve checked-in iroha3-dev default config");
    let bindings = IrohaRuntimeProviderBindingsV1::try_from_config(&config)
        .expect("project default provider bindings");

    assert!(
        bindings.is_empty(),
        "stock newcomer defaults must not require a deployment registry"
    );
}

#[test]
fn reputation_runtime_provider_presence_fails_closed_in_both_modes() {
    assert!(validate_reputation_runtime_provider_presence(false, [false; 4]).is_ok());
    for provider_presence in [
        [true, false, false, false],
        [false, true, false, false],
        [false, false, true, false],
        [false, false, false, true],
    ] {
        assert_eq!(
            validate_reputation_runtime_provider_presence(false, provider_presence),
            Err("disabled SoraFS reputation runtime rejects unexpected runtime providers")
        );
    }
    assert!(
        validate_reputation_runtime_provider_presence(true, [true; 4]).is_ok(),
        "enabled reputation runtime passes presence validation before exact qualification"
    );
    for (provider_presence, expected_error) in [
        (
            [false, true, true, true],
            "enabled SoraFS reputation runtime requires an injected monotonic journal-checkpoint provider",
        ),
        (
            [true, false, true, true],
            "enabled SoraFS reputation runtime requires an injected authenticated journal-transaction submitter",
        ),
        (
            [true, true, false, true],
            "enabled SoraFS reputation runtime requires an injected external threshold signer",
        ),
        (
            [true, true, true, false],
            "enabled SoraFS reputation runtime requires an injected authenticated Governance DAG adapter",
        ),
    ] {
        assert_eq!(
            validate_reputation_runtime_provider_presence(true, provider_presence),
            Err(expected_error)
        );
    }
}

#[test]
fn reputation_archive_presence_matches_runtime_enablement() {
    assert!(validate_reputation_archive_presence(false, false).is_ok());
    assert!(validate_reputation_archive_presence(true, true).is_ok());
    assert_eq!(
        validate_reputation_archive_presence(true, false),
        Err(
            "enabled SoraFS reputation runtime requires its daemon-owned archive before Sumeragi startup"
        )
    );
    assert_eq!(
        validate_reputation_archive_presence(false, true),
        Err("disabled SoraFS reputation runtime rejects an unexpected Sumeragi archive")
    );
}

#[test]
fn provider_ingest_archive_presence_matches_runtime_enablement() {
    assert!(validate_provider_ingest_archive_presence(false, false).is_ok());
    assert!(validate_provider_ingest_archive_presence(true, true).is_ok());
    assert_eq!(
        validate_provider_ingest_archive_presence(true, false),
        Err(
            "enabled SoraFS provider-ingest runtime requires its daemon-owned archive before Sumeragi startup"
        )
    );
    assert_eq!(
        validate_provider_ingest_archive_presence(false, true),
        Err("disabled SoraFS provider-ingest runtime rejects an unexpected finalized archive")
    );
}

#[test]
fn provider_ingest_archive_is_qualified_and_installed_before_runtime_startup() {
    let source = include_str!("../../main.rs");
    let preparation = source
        .find("prepare_provider_ingest_finalized_archive_v1")
        .expect("provider-ingest archive preparation");
    let sumeragi_start = source
        .find("let (sumeragi, child) = SumeragiStartArgs")
        .expect("Sumeragi startup");
    assert!(
        preparation < sumeragi_start,
        "provider-ingest archive qualification must fail closed before consensus starts"
    );
    let provider_runtime_start = source
        .find("let sorafs_provider_ingest_runtime = if let Some")
        .expect("provider-ingest runtime startup");
    assert!(
        sumeragi_start < provider_runtime_start,
        "the commit-capturing archive must be installed before its runtime reader starts"
    );
    let sumeragi_wiring = &source[sumeragi_start..provider_runtime_start];
    assert!(
        sumeragi_wiring.contains("provider_ingest_finalized_archive:"),
        "Sumeragi startup must receive the exact prepared provider-ingest archive"
    );
    let runtime_wiring = &source[provider_runtime_start..];
    assert!(
        runtime_wiring.contains("sorafs_provider_ingest_finalized_query"),
        "provider ingest must consume the archive-only finalized query"
    );
}

#[test]
fn enabled_reputation_runtime_has_no_validator_key_submitter_fallback() {
    let reputation_startup = reputation_startup_source();
    assert!(
        !reputation_startup.contains("config.common.key_pair"),
        "the standard launcher must never adapt the validator key into reputation authority"
    );
    assert!(
        reputation_startup
            .contains("sorafs_reputation_journal_transaction_submitter_override.ok_or_else"),
        "enabled reputation startup must explicitly require the injected submitter"
    );
    assert!(
        reputation_startup.contains("sorafs_reputation_journal_checkpoint_provider"),
        "enabled reputation startup must pass the injected monotonic journal checkpoint provider"
    );
}

#[test]
fn reputation_runtime_defers_assembly_until_archive_activation() {
    let reputation_startup = reputation_startup_source();
    assert!(
        reputation_startup
            .contains("let reputation_archive_active = reputation_archive_activation")
            && reputation_startup.contains(".activation_ready()"),
        "reputation startup must evaluate the prepared archive activation gate"
    );
    assert!(
        reputation_startup.contains("sorafs_reputation_runtime::start_deferred"),
        "an unactivated archive must use nonblocking deferred runtime assembly"
    );
    assert!(
        reputation_startup.contains("ReputationRuntimeActivationProbeV1"),
        "deferred assembly must retain the exact prepared activation probe"
    );
}

#[test]
fn configured_appeal_finance_roles_have_exact_ordered_bindings() {
    use iroha_config::parameters::actual::{
        SorafsAppealFinanceCheckpointBinding, SorafsAppealFinanceSignerBinding,
    };
    use iroha_crypto::KeyPair;

    let mut config = Config::from_toml_source(TomlSource::inline(minimal_config_table()))
        .expect("resolve repository default config");
    let signer_a = KeyPair::try_from_seed(vec![0xA1; 32], Algorithm::Ed25519)
        .expect("derive first appeal-finance signer");
    let signer_b = KeyPair::try_from_seed(vec![0xA2; 32], Algorithm::Ed25519)
        .expect("derive rotated appeal-finance signer");
    let checkpoint = KeyPair::try_from_seed(vec![0xA3; 32], Algorithm::Ed25519)
        .expect("derive independent checkpoint signer");
    let appeal_finance = &mut config.torii.sorafs_appeal_finance_settlement;
    appeal_finance.submitter_signers = vec![
        SorafsAppealFinanceSignerBinding {
            handle: "pkcs11:appeal-finance-a".to_owned(),
            authority: AccountId::new(signer_a.public_key().clone()),
            public_key: signer_a.public_key().clone(),
            revision: 7,
            policy_digest: [0xA7; 32],
            valid_from_block_height: 1,
            revoked_at_block_height: Some(10),
        },
        SorafsAppealFinanceSignerBinding {
            handle: "pkcs11:appeal-finance-b".to_owned(),
            authority: AccountId::new(signer_b.public_key().clone()),
            public_key: signer_b.public_key().clone(),
            revision: 8,
            policy_digest: [0xA8; 32],
            valid_from_block_height: 10,
            revoked_at_block_height: None,
        },
    ];
    appeal_finance.checkpoint_provider = Some(SorafsAppealFinanceCheckpointBinding {
        handle: "kms:appeal-finance-checkpoint".to_owned(),
        public_key: checkpoint.public_key().clone(),
        revision: 3,
        policy_digest: [0xA3; 32],
    });

    let bindings = IrohaRuntimeProviderBindingsV1::try_from_config(&config)
        .expect("project configured appeal-finance provider bindings");
    let observed: Vec<_> = bindings
        .iter()
        .map(|binding| {
            (
                binding.slot(),
                binding.handle().to_owned(),
                binding.revision(),
                binding.policy_digest(),
            )
        })
        .collect();

    assert_eq!(
        observed,
        vec![
            (
                IrohaRuntimeProviderSlotV1::AppealFinanceTransactionSigner,
                "pkcs11:appeal-finance-a".to_owned(),
                Some(7),
                Some([0xA7; 32]),
            ),
            (
                IrohaRuntimeProviderSlotV1::AppealFinanceTransactionSigner,
                "pkcs11:appeal-finance-b".to_owned(),
                Some(8),
                Some([0xA8; 32]),
            ),
            (
                IrohaRuntimeProviderSlotV1::AppealFinanceCheckpoint,
                "kms:appeal-finance-checkpoint".to_owned(),
                Some(3),
                Some([0xA3; 32]),
            ),
        ]
    );
    assert_eq!(
        bindings
            .iter()
            .filter(|binding| {
                binding.slot() == IrohaRuntimeProviderSlotV1::AppealFinanceTransactionSigner
            })
            .count(),
        2,
        "multiple bindings for the appeal-finance signer role are intentional"
    );
}

#[test]
fn standard_launcher_resolves_and_forwards_deployment_runtime_dependencies() {
    let compact_source = compact_main_source();
    let run_main_source = compact_source
        .split_once("fnrun_main(")
        .expect("run_main source")
        .1
        .split_once("fnvalidate_config_for_check(")
        .expect("run_main source boundary")
        .0;
    let run_node_source = compact_source
        .split_once("asyncfnrun_node(")
        .expect("run_node source")
        .1
        .split_once("fnlog_norito_banner(")
        .expect("run_node source boundary")
        .0;

    assert!(
        run_main_source.contains(
            "runtime_provider_registry::resolve_runtime_deps(&config,runtime_provider_registry)"
        ),
        "standard CLI startup must resolve the sanitized deployment registry request"
    );
    assert!(
            run_main_source.contains(
                "(!bindings.is_empty()).then(runtime_provider_broker::StockRuntimeProviderBrokerRegistryV1::new)"
            ),
            "the stock broker registry must be instantiated only for a non-empty binding catalog"
        );
    assert!(
        run_main_source.contains(
            "runtime_provider_registry.or_else(||{stock_runtime_provider_registry.as_ref()"
        ),
        "an explicitly injected deployment registry must remain authoritative"
    );
    assert!(
        run_main_source.contains("rt.block_on(run_node(config,genesis,runtime_deps))"),
        "standard CLI startup must forward the resolved dependency set"
    );
    assert!(
        run_node_source.contains(
            "Iroha::start_with_runtime_deps(config,genesis,logger,shutdown_on_panic,runtime_deps)"
        ),
        "daemon startup must consume the resolved dependency set"
    );
    assert!(
        !run_main_source
            .contains("letruntime_deps=IrohaRuntimeDeps::default();rt.block_on(run_node("),
        "standard CLI startup must not replace registry output with Default"
    );

    let validation = run_main_source
        .find("validate_config_offline(&config).change_context(MainError::Config)?")
        .expect("offline validation in run_main");
    let binding_projection = run_main_source
        .find("IrohaRuntimeProviderBindingsV1::try_from_config(&config)")
        .expect("runtime-provider binding projection in run_main");
    let stock_broker = run_main_source
        .find("StockRuntimeProviderBrokerRegistryV1::new")
        .expect("stock runtime-provider broker construction in run_main");
    let resolution = run_main_source
        .find("runtime_provider_registry::resolve_runtime_deps(&config,runtime_provider_registry)")
        .expect("provider resolution in run_main");
    let runtime_start = run_main_source
        .find("tokio::runtime::Builder::new_multi_thread()")
        .expect("Tokio runtime construction in run_main");
    assert!(
        validation < binding_projection
            && binding_projection < stock_broker
            && stock_broker < resolution
            && resolution < runtime_start,
        "fixed-binding preflight must precede broker construction, and provider resolution must precede Tokio/node startup"
    );
}

#[test]
fn standard_launcher_source_forbids_six_node_key_sorafs_signer_adaptations() {
    let compact_source = compact_main_source();
    for builder in [
        "with_sorafs_stream_token_signer",
        "with_sorafs_proof_outcome_signer",
        "with_sorafs_repair_transaction_signer",
        "with_sorafs_reserve_transaction_signer",
        "with_sorafs_orderbook_transaction_signer",
        "with_sorafs_moderation_transaction_signer",
    ] {
        let forbidden = [".", builder, "(Arc::new(config.common.key_pair.clone()))"].concat();
        assert!(
            !compact_source.contains(&forbidden),
            "standard launcher must not adapt the node key through {builder}"
        );
    }
}

#[test]
fn standard_launcher_forwards_external_sorafs_runtime_dependencies() {
    let compact_source = compact_main_source();
    for (field, builder) in [
        (
            "sorafs_appeal_finance_checkpoint_runtime",
            "with_sorafs_appeal_finance_checkpoint_runtime",
        ),
        (
            "sorafs_evidence_viewer_webauthn",
            "with_sorafs_evidence_viewer_webauthn",
        ),
        (
            "sorafs_moderation_panel_notification",
            "with_sorafs_moderation_panel_notification",
        ),
        (
            "sorafs_evidence_viewer_grants",
            "with_sorafs_evidence_viewer_grants",
        ),
        (
            "sorafs_evidence_viewer_receipt_signer",
            "with_sorafs_evidence_viewer_receipt_signer",
        ),
        (
            "sorafs_evidence_viewer_erasure",
            "with_sorafs_evidence_viewer_erasure",
        ),
        (
            "sorafs_evidence_viewer_checkpoint_store",
            "with_sorafs_evidence_viewer_checkpoint_store",
        ),
        (
            "sorafs_evidence_viewer_compaction_archive",
            "with_sorafs_evidence_viewer_compaction_archive",
        ),
        (
            "sorafs_evidence_viewer_transparency_publisher",
            "with_sorafs_evidence_viewer_transparency_publisher",
        ),
        (
            "sorafs_gateway_acme_client",
            "with_sorafs_gateway_acme_client",
        ),
        (
            "sorafs_gateway_compliance_feed_transport",
            "with_sorafs_gateway_compliance_feed_transport",
        ),
    ] {
        let clone_from_external = ["runtime_deps.", field, ".clone()"].concat();
        let forward_to_torii = [".", builder, "("].concat();
        assert!(
            compact_source.contains(&clone_from_external),
            "standard launcher must clone external dependency `{field}` before Torii dependency assembly"
        );
        assert!(
            compact_source.contains(&forward_to_torii),
            "standard launcher must forward `{field}` through `{builder}`"
        );
    }
    assert!(
        compact_source.contains("runtime_deps.sorafs_pop_credential_provider_registry.clone()"),
        "standard launcher must clone the deployment-owned PoP provider registry"
    );
    assert!(
        compact_source.contains("sorafs_pop_runtime::build("),
        "standard launcher must build the config-bound PoP runtime"
    );
    assert!(
        compact_source.contains(".with_sorafs_pop_credentials("),
        "standard launcher must forward only the qualified PoP runtime to Torii"
    );
    let forbidden_gateway_fallback =
        ["ProductionGatewayComplianceFeedTransport", "::try_new"].concat();
    assert!(
        !compact_source.contains(&forbidden_gateway_fallback),
        "standard launcher must not replace a missing deployment-owned compliance transport with an in-process fallback"
    );
    assert!(
            compact_source.contains(
                "enabledSoraFSgatewaycompliancerequirestheexactdeployment-ownedauthenticatedfeedtransport"
            ),
            "enabled gateway compliance must fail before Torii startup when its deployment transport is absent"
        );
    assert!(
        compact_source.contains(
            "configuredSoraFSgatewayACMEautomationrequirestheexactdeployment-ownedACMEclient"
        ),
        "configured ACME automation must fail before Torii startup when its deployment client is absent"
    );
    assert!(
        compact_source.contains("disabledSoraFSgatewaycompliancerejectsanunexpectedfeedtransport"),
        "disabled gateway compliance must reject an injected transport"
    );
    assert!(
        compact_source.contains("unconfiguredSoraFSgatewayACMEautomationrejectsanunexpectedclient"),
        "unconfigured ACME automation must reject an injected client"
    );
}

#[test]
fn standard_launcher_forwards_and_supervises_por_replay_archival() {
    let compact_source = compact_main_source();
    let clone = compact_source
        .find("runtime_deps.sorafs_por_finalized_replay_archive.clone()")
        .expect("launcher clones the deployment-owned PoR replay archive");
    let inject = compact_source
        .find(".with_por_finalized_replay_archive(Arc::clone(archive))")
        .expect("launcher injects the archive into NodeRuntimeDeps");
    let node = compact_source
        .find("sorafs_node::NodeHandle::try_new_with_policies_and_runtime_deps(")
        .expect("launcher constructs the archive-aware node");
    let reputation = compact_source
        .find("letsorafs_reputation_runtime=ifletSome(reputation_config)")
        .expect("launcher starts the committed reputation runtime");
    let worker = compact_source
        .find("sorafs_por_replay_archive_runtime::start(")
        .expect("launcher starts the supervised reconciliation/compaction worker");
    let reputation_only_worker = compact_source
        .find("sorafs_por_replay_archive_runtime::start_reputation_reconciliation(")
        .expect("launcher starts PoR reputation reconciliation without optional archival");

    assert!(
        clone < inject
            && inject < node
            && node < reputation
            && reputation < worker
            && reputation < reputation_only_worker,
        "the exact archive must enter the node before routes are built, and bounded compaction must start only after durable reputation admission"
    );
    assert!(
        compact_source
            .contains("dynsorafs_node::reputation::runtime::ReputationNativeOutcomeAdmissionApiV1")
    );
    assert!(
        compact_source.contains("reputation_config.poll_interval,reputation_config.page_items"),
        "the reputation-only callback worker must use validated bounded runtime policy"
    );
}

#[test]
fn standard_launcher_forwards_both_fenced_privacy_roles_to_the_node() {
    let source = include_str!("../../main.rs");
    let launcher_start = source
        .find("pub(crate) async fn start_with_runtime_deps(")
        .expect("standard launcher function");
    let launcher_end = source[launcher_start..]
        .find("\n    /// Read-only handle to the world state view.")
        .map(|offset| launcher_start + offset)
        .expect("end of standard launcher function");
    let compact_source: String = source[launcher_start..launcher_end]
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    for field in [
        "sorafs_fenced_transparency_publisher",
        "sorafs_fenced_transparency_head_reader",
        "sorafs_governance_dag_signer",
        "sorafs_governance_dag_checkpoint_store",
    ] {
        assert!(
            compact_source.contains(&["runtime_deps.", field, ".clone()"].concat()),
            "standard launcher must clone deployment-owned `{field}`"
        );
    }
    let writer = compact_source
        .find(".with_fenced_transparency_publisher(Arc::clone(publisher))")
        .expect("launcher forwards the fused privacy writer");
    let reader = compact_source
        .find(".with_fenced_transparency_head_reader(Arc::clone(reader))")
        .expect("launcher forwards the authenticated head reader");
    let signer = compact_source
        .find(".with_governance_dag_signer(Arc::clone(signer))")
        .expect("launcher forwards the signed Governance DAG publisher");
    let checkpoint_store = compact_source
        .find(".with_governance_dag_checkpoint_store(Arc::clone(checkpoint_store))")
        .expect("launcher forwards the sealed Governance DAG producer checkpoint store");
    let node = compact_source
        .find("sorafs_node::NodeHandle::try_new_with_policies_and_runtime_deps(")
        .expect("launcher constructs the embedded SoraFS node");
    assert!(
        writer < reader && reader < signer && signer < checkpoint_store && checkpoint_store < node,
        "the fused privacy role pair, signed Governance publisher, and sealed producer store must enter NodeRuntimeDeps before node construction"
    );
    let torii_deps = compact_source
        .find("let runtime_deps=iroha_torii::ToriiRuntimeDeps::new(")
        .expect("launcher assembles Torii dependencies");
    let torii_start = compact_source[torii_deps..]
        .find("let torii=Torii::new_with_handle(")
        .map(|offset| torii_deps + offset)
        .expect("launcher constructs Torii");
    assert!(
        !compact_source[torii_deps..torii_start]
            .contains("with_sorafs_governance_dag_checkpoint_store"),
        "irohad must retain the raw producer checkpoint store inside its prebuilt node instead of injecting it into Torii a second time"
    );
}

#[test]
fn standard_launcher_qualifies_and_supervises_governance_dag_service_adapters() {
    let compact_source = compact_main_source();
    let qualification = compact_source
        .find("letsorafs_governance_dag_service_launch=resolve_governance_dag_service_launch(")
        .expect("launcher qualifies Governance DAG providers");
    let supervisor = compact_source
        .find("sorafs_node::prepare_governance_dag_service_from_view(view,providers)")
        .expect("launcher prepares the Governance DAG service");
    let state_open = compact_source
        .find("Kura::new_with_configured_lane_catalog_and_snapshot_bootstrap_and_sumeragi_limits(")
        .expect("launcher contains the persistent-state startup corridor");
    assert!(
        qualification < state_open && state_open < supervisor,
        "provider and publisher qualification must precede state access, while service preparation remains a startup-fatal step"
    );
    assert!(
        compact_source
            .contains("runner.run_until(asyncmove{service_shutdown.receive().await}).await"),
        "the embedded service must receive the existing supervisor shutdown signal"
    );
    assert!(
        compact_source.contains("panic!(\"supervisedGovernanceDAGservicefailed:{error}\")"),
        "a runner error must remain fatal to the supervisor"
    );
    for (field, builder) in [
        (
            "sorafs_governance_dag_ipfs_authenticator",
            "with_ipfs_authenticator",
        ),
        (
            "sorafs_governance_dag_head_authenticator",
            "with_head_authenticator",
        ),
        (
            "sorafs_governance_dag_checkpoint_store",
            "with_checkpoint_store",
        ),
    ] {
        assert!(
            compact_source.contains(&["runtime_deps.", field, ".as_ref()"].concat()),
            "launcher must consume registry dependency `{field}`"
        );
        assert!(
            compact_source.contains(&["providers=providers.", builder, "("].concat()),
            "launcher must forward `{field}` through `{builder}`"
        );
    }
}

#[test]
fn standard_launcher_binds_kura_local_peer_before_start() {
    let compact_source = compact_main_source();
    let construct = compact_source
        .find("Kura::new_with_configured_lane_catalog_and_snapshot_bootstrap_and_sumeragi_limits(")
        .expect("standard launcher constructs Kura");
    let bind = compact_source
        .find("kura.bind_local_peer_id(PeerId::new(config.common.key_pair.public_key().clone()))")
        .expect("standard launcher binds the configured node identity to Kura");
    let start = compact_source
        .find("Kura::start(kura.clone(),supervisor.shutdown_signal())")
        .expect("standard launcher starts Kura");
    assert!(
        construct < bind && bind < start,
        "Kura eviction authority must bind the configured local PeerId exactly once before its runtime starts"
    );
}

#[test]
fn standard_launcher_pop_runtime_uses_only_config_and_the_injected_registry() {
    let compact_source = compact_main_source();
    let corridor = compact_source
        .split_once("letsorafs_pop_credentials=sorafs_pop_runtime::build(")
        .map(|(_, suffix)| suffix)
        .expect("standard launcher must build the PoP runtime");
    let corridor = corridor
        .split_once("//Logdetailedbacktraces")
        .map(|(corridor, _)| corridor)
        .expect("PoP startup corridor must end before daemon subsystem startup");
    assert!(
            corridor.starts_with(
                "config.torii.sorafs_storage.pop_credentials.as_ref(),runtime_deps.sorafs_pop_credential_provider_registry.clone(),)"
            ),
            "PoP startup must use only public config and the injected registry"
        );
    for forbidden in [
        "config.common.key_pair",
        "private_key",
        "std::env",
        "env::",
        "std::fs",
        "fs::",
        "SystemTime",
        "PopCredentialRuntimeSecretsV1",
        "PopCredentialToriiRuntimeV1::open",
    ] {
        assert!(
            !corridor.contains(forbidden),
            "standard PoP startup corridor must not contain `{forbidden}`"
        );
    }
}

mod scheduler_banner {
    use super::*;

    #[test]
    fn formats_core_count() {
        assert_eq!(scheduler_banner_line(1), "Using 1 core");
        assert_eq!(scheduler_banner_line(4), "Using 4 cores");
    }

    #[test]
    fn clamps_zero_to_one_core() {
        assert_eq!(scheduler_banner_line(0), "Using 1 core");
    }
}

mod replay_startup_config {
    use super::*;

    #[test]
    fn installs_actual_zk_and_settlement_config_before_kura_replay() {
        let config_table = toml::toml! {
            chain = "00000000-0000-0000-0000-000000000000"
            public_key = "ea01309060D021340617E9554CCBC2CF3CC3DB922A9BA323ABDF7C271FCC6EF69BE7A8DEBCA7D9E96C0F0089ABA22CDAADE4A2"
            private_key = "8926201CA347641228C3B79AA43839DEDC85FA51C0E8B9B6A00F6B0D6B0423E902973F"

            [network]
            address = "addr:127.0.0.1:1337#8F78"
            public_address = "addr:127.0.0.1:1337#8F78"

            [genesis]
            public_key = "ed01204164BF554923ECE1FD412D241036D863A6AE430476C898248B8237D77534CFC4"
            file = "./genesis.signed.nrt"

            [streaming]
            identity_public_key = "ed01208BA62848CF767D72E7F7F4B9D2D7BA07FEE33760F79ABE5597A51520E292A0CB"
            identity_private_key = "8026208F4C15E5D664DA3F13778801D23D4E89B76E94C1B94B389544168B6CB894F84F"

            [torii]
            address = "addr:127.0.0.1:8080#8942"
        };
        let mut config = ConfigReader::new()
            .with_toml_source(TomlSource::inline(config_table))
            .read_and_complete::<UserConfig>()
            .expect("sample config should be readable")
            .parse()
            .expect("sample config should parse");
        config.zk.sccp.max_pending_outbound_messages =
            std::num::NonZeroU64::new(7).expect("nonzero message cap");
        config.zk.sccp.max_pending_outbound_payload_bytes =
            std::num::NonZeroU64::new(11).expect("nonzero byte cap");
        let offline_asset_definition_id = AssetDefinitionId::new(
            iroha_data_model::domain::DomainId::try_new("boi", "is").expect("offline asset domain"),
            "ds".parse().expect("offline asset name"),
        );
        let offline_escrow_account_id = iroha_test_samples::ALICE_ID.clone();
        config.settlement.offline.escrow_accounts.insert(
            offline_asset_definition_id.clone(),
            offline_escrow_account_id.clone(),
        );

        let kura = Kura::blank_kura_for_testing();
        let query = LiveQueryStore::start_test();
        let mut state = State::new_for_testing(World::new(), kura, query);

        install_zk_config_before_kura_replay(&mut state, &config)
            .expect("fresh state accepts actual ZK configuration");
        apply_state_runtime_config_before_snapshot_auth(&mut state, &config);

        let installed = state.zk_snapshot();
        assert_eq!(
            installed.sccp.max_pending_outbound_messages,
            config.zk.sccp.max_pending_outbound_messages
        );
        assert_eq!(
            installed.sccp.max_pending_outbound_payload_bytes,
            config.zk.sccp.max_pending_outbound_payload_bytes
        );
        assert_eq!(
            state
                .settlement()
                .offline
                .escrow_accounts
                .get(&offline_asset_definition_id),
            Some(&offline_escrow_account_id),
            "the exact offline escrow catalog must be installed before Kura replay",
        );
    }
}

mod fastpq_overrides {
    use super::*;
    use iroha_config::parameters::actual::{Fastpq, FastpqExecutionMode, FastpqPoseidonMode};

    #[test]
    fn maps_metal_overrides_from_config() {
        let cfg = Fastpq {
            execution_mode: FastpqExecutionMode::Cpu,
            poseidon_mode: FastpqPoseidonMode::Cpu,
            proof_sidecar_queue_cap:
                iroha_config::parameters::defaults::zk::fastpq::PROOF_SIDECAR_QUEUE_CAP,
            proof_sidecar_max_bytes:
                iroha_config::parameters::defaults::zk::fastpq::PROOF_SIDECAR_MAX_BYTES,
            proof_sidecar_max_retries:
                iroha_config::parameters::defaults::zk::fastpq::PROOF_SIDECAR_MAX_RETRIES,
            device_class: None,
            chip_family: None,
            gpu_kind: None,
            metal_queue_fanout: None,
            metal_queue_column_threshold: None,
            metal_max_in_flight: Some(8),
            metal_threadgroup_width: Some(128),
            metal_trace: true,
            metal_debug_enum: true,
            metal_debug_fused: false,
        };

        let overrides = fastpq_metal_overrides_from_config(&cfg);
        assert_eq!(overrides.max_in_flight, Some(8));
        assert_eq!(overrides.threadgroup_size, Some(128));
        assert!(overrides.dispatch_trace);
        assert!(overrides.debug_enum);
        assert!(!overrides.debug_fused);
    }

    #[cfg(feature = "fastpq-gpu")]
    #[test]
    fn poseidon_word_preflight_respects_fastpq_config() {
        let mut cfg = Fastpq {
            execution_mode: FastpqExecutionMode::Cpu,
            poseidon_mode: FastpqPoseidonMode::Cpu,
            proof_sidecar_queue_cap:
                iroha_config::parameters::defaults::zk::fastpq::PROOF_SIDECAR_QUEUE_CAP,
            proof_sidecar_max_bytes:
                iroha_config::parameters::defaults::zk::fastpq::PROOF_SIDECAR_MAX_BYTES,
            proof_sidecar_max_retries:
                iroha_config::parameters::defaults::zk::fastpq::PROOF_SIDECAR_MAX_RETRIES,
            device_class: None,
            chip_family: None,
            gpu_kind: None,
            metal_queue_fanout: None,
            metal_queue_column_threshold: None,
            metal_max_in_flight: None,
            metal_threadgroup_width: None,
            metal_trace: false,
            metal_debug_enum: false,
            metal_debug_fused: false,
        };

        assert!(!fastpq_poseidon_word_preflight_enabled(&cfg));
        cfg.poseidon_mode = FastpqPoseidonMode::Gpu;
        assert!(fastpq_poseidon_word_preflight_enabled(&cfg));
        cfg.poseidon_mode = FastpqPoseidonMode::Cpu;
        assert!(!fastpq_poseidon_word_preflight_enabled(&cfg));
    }
}

mod torii_receipt_signer_selection {
    use super::*;

    #[test]
    fn default_is_stable_and_domain_separated_from_node_identity() {
        let node = KeyPair::random_with_algorithm(Algorithm::Ed25519);
        let first = torii_receipt_signer_or_derived(None, &node)
            .expect("checked receipt signer derivation should succeed");
        let second = torii_receipt_signer_or_derived(None, &node)
            .expect("checked receipt signer derivation should be repeatable");
        assert_eq!(first.algorithm(), Algorithm::Secp256k1);
        assert_eq!(first.public_key(), second.public_key());
        assert_ne!(first.public_key(), node.public_key());
    }

    #[test]
    fn different_node_identities_derive_different_receipt_signers() {
        let first_node = KeyPair::random_with_algorithm(Algorithm::Ed25519);
        let second_node = KeyPair::random_with_algorithm(Algorithm::Ed25519);
        let first = torii_receipt_signer_or_derived(None, &first_node)
            .expect("first checked receipt signer derivation should succeed");
        let second = torii_receipt_signer_or_derived(None, &second_node)
            .expect("second checked receipt signer derivation should succeed");
        assert_ne!(first.public_key(), second.public_key());
    }

    #[test]
    fn preserves_configured_receipt_signer() {
        let configured = KeyPair::random_with_algorithm(Algorithm::Ed25519);
        let unrelated_node = KeyPair::random_with_algorithm(Algorithm::Ed25519);
        let signer = torii_receipt_signer_or_derived(Some(configured.clone()), &unrelated_node)
            .expect("configured receipt signer should not require derivation");
        assert_eq!(signer.public_key(), configured.public_key());
        assert_eq!(signer.algorithm(), Algorithm::Ed25519);
    }
}

mod relay_ingress {
    use super::*;
    use iroha_core::torii_proxy::{
        TORII_PROXY_REQUEST_VERSION_V5, TORII_PROXY_RESPONSE_VERSION_V1, ToriiProxyHttpResponseV1,
        ToriiProxyRequestKindV4, ToriiProxyRequestV5, ToriiProxyResponseFormatV1,
        ToriiProxyResponseV1, ToriiReadEndpointV1, ToriiReadProxyRequestV1, ToriiRouteHintV1,
    };
    use iroha_crypto::Hash;
    use iroha_data_model::nexus::{DataSpaceId, LaneId};

    #[test]
    fn torii_proxy_frames_are_not_low_priority() {
        let route = ToriiRouteHintV1 {
            lane_id: LaneId::new(0),
            dataspace_id: DataSpaceId::new(0),
        };
        let request =
            iroha_core::NetworkMessage::ToriiProxyRequest(Box::new(ToriiProxyRequestV5 {
                schema_version: TORII_PROXY_REQUEST_VERSION_V5,
                request_id: Hash::new(b"torii-proxy-request"),
                hop_count: 1,
                max_hops: 3,
                visited_peer_ids: Vec::new(),
                request: ToriiProxyRequestKindV4::Read(ToriiReadProxyRequestV1 {
                    endpoint: ToriiReadEndpointV1::AccountsList,
                    expected_route: route,
                    path_args: Vec::new(),
                    query_string: None,
                    body: Vec::new(),
                    response_format: ToriiProxyResponseFormatV1::Json,
                }),
            }));
        let response =
            iroha_core::NetworkMessage::ToriiProxyResponse(Box::new(ToriiProxyResponseV1 {
                schema_version: TORII_PROXY_RESPONSE_VERSION_V1,
                request_id: Hash::new(b"torii-proxy-response"),
                response: ToriiProxyHttpResponseV1 {
                    status_code: 200,
                    headers: Vec::new(),
                    body: Vec::new(),
                },
            }));

        assert!(!NetworkRelayShared::should_apply_low_priority_ingress(
            &request
        ));
        assert!(!NetworkRelayShared::should_apply_low_priority_ingress(
            &response
        ));
    }
}

mod norito_archive_len {
    use super::*;

    fn base_config() -> Config {
        let table = toml::toml! {
            chain = "00000000-0000-0000-0000-000000000000"
            public_key = "ea01309060D021340617E9554CCBC2CF3CC3DB922A9BA323ABDF7C271FCC6EF69BE7A8DEBCA7D9E96C0F0089ABA22CDAADE4A2"
            private_key = "8926201CA347641228C3B79AA43839DEDC85FA51C0E8B9B6A00F6B0D6B0423E902973F"
            trusted_peers_pop = [
              { public_key = "ea01309060D021340617E9554CCBC2CF3CC3DB922A9BA323ABDF7C271FCC6EF69BE7A8DEBCA7D9E96C0F0089ABA22CDAADE4A2", pop_hex = "8515da750f81182aaba5c22fc9f03a01e81ed85e4495a2ca6b29a71c0c8549537e31e79cddf6ff285b9e22d0d9dc17ce0f46e7d0cf78b2ef9feab50c849a1ea8e1e4f07e966f6113faa8a999317545d9f111b8e08a7273913710b43a20b19c08" }
            ]

            [network]
            address = "addr:127.0.0.1:1337#8F78"
            public_address = "addr:127.0.0.1:1337#8F78"

            [torii]
            address = "addr:127.0.0.1:8080#8942"

            [genesis]
            public_key = "ed0120CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03"

            [streaming]
            identity_public_key = "ed01208BA62848CF767D72E7F7F4B9D2D7BA07FEE33760F79ABE5597A51520E292A0CB"
            identity_private_key = "8026208F4C15E5D664DA3F13778801D23D4E89B76E94C1B94B389544168B6CB894F84F"
        };

        Config::from_toml_source(TomlSource::inline(table)).expect("base config")
    }

    #[test]
    fn resolves_to_network_frame_when_larger() {
        let mut config = base_config();
        config.norito.max_archive_len = 32 * 1024 * 1024;
        config.network.max_frame_bytes = 128 * 1024 * 1024;

        let resolved = resolve_norito_max_archive_len(&config);

        assert_eq!(resolved, 128 * 1024 * 1024);
    }

    #[test]
    fn preserves_requested_when_already_largest() {
        let mut config = base_config();
        config.norito.max_archive_len = 256 * 1024 * 1024;
        config.network.max_frame_bytes = 64 * 1024 * 1024;

        let resolved = resolve_norito_max_archive_len(&config);

        assert_eq!(resolved, 256 * 1024 * 1024);
    }
}

mod consensus_ingress_limits {
    use super::*;
    use std::num::NonZeroU32;

    #[test]
    fn bulk_scale_factor_scales_for_faster_block_time() {
        let scale = ConsensusIngressLimiter::bulk_scale_factor(Duration::from_millis(50));
        assert_eq!(scale, 20);
    }

    #[test]
    fn bulk_scale_factor_clamps_for_slower_pipelines() {
        let scale = ConsensusIngressLimiter::bulk_scale_factor(Duration::from_secs(5));
        assert_eq!(scale, 1);
    }

    #[test]
    fn bucket_config_scaled_multiplies_rate_and_burst() {
        let cfg = BucketConfig {
            rate_per_sec: NonZeroU32::new(2).expect("non-zero"),
            burst: NonZeroU32::new(3).expect("non-zero"),
        };
        let scaled = cfg.scaled(2);
        assert_eq!(scaled.rate_per_sec.get(), 4);
        assert_eq!(scaled.burst.get(), 6);
    }
}
