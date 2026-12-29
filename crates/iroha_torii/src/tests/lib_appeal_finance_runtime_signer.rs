use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

use super::*;
use iroha_data_model::transaction::TransactionBuilder;
use sorafs_node::appeal_finance_transaction_forwarder::{
    APPEAL_FINANCE_TRANSACTION_MAX_CANONICAL_BYTES_V1, AppealFinanceCheckpointExternalError,
    AppealFinanceCheckpointRuntime, AppealFinanceCheckpointRuntimeIdentityV1,
    AppealFinanceSealedCheckpointRecordV1, AppealFinanceTransactionForwarder,
    AppealFinanceTransactionForwarderPolicyV1,
};

struct TestSigner {
        handle: String,
        keypair: KeyPair,
        qualification: sorafs_node::appeal_finance_transaction_forwarder::AppealFinanceRuntimeProviderQualificationV1,
    }

impl SoraFsAppealFinanceTransactionSigner for TestSigner {
    fn handle(&self) -> &str {
        &self.handle
    }

    fn public_key(&self) -> Result<PublicKey, SoraFsAppealFinanceSigningError> {
        Ok(self.keypair.public_key().clone())
    }

        fn qualification(
            &self,
        ) -> Result<
            sorafs_node::appeal_finance_transaction_forwarder::AppealFinanceRuntimeProviderQualificationV1,
            SoraFsAppealFinanceSigningError,
    >{
        Ok(self.qualification)
    }

    fn sign(
        &self,
        payload: TransactionPayload,
    ) -> Result<SignedTransaction, SoraFsAppealFinanceSigningError> {
        TransactionBuilder::from_payload(payload)
            .and_then(|builder| builder.try_sign(self.keypair.private_key()))
            .map_err(|_| SoraFsAppealFinanceSigningError::Refused)
    }
}

struct PostSignQualificationDriftingSigner {
        handle: String,
        keypair: KeyPair,
        qualification: Mutex<
            sorafs_node::appeal_finance_transaction_forwarder::AppealFinanceRuntimeProviderQualificationV1,
        >,
    }

impl SoraFsAppealFinanceTransactionSigner for PostSignQualificationDriftingSigner {
    fn handle(&self) -> &str {
        &self.handle
    }

    fn public_key(&self) -> Result<PublicKey, SoraFsAppealFinanceSigningError> {
        Ok(self.keypair.public_key().clone())
    }

        fn qualification(
            &self,
        ) -> Result<
            sorafs_node::appeal_finance_transaction_forwarder::AppealFinanceRuntimeProviderQualificationV1,
            SoraFsAppealFinanceSigningError,
    >{
        self.qualification
            .lock()
            .map(|qualification| *qualification)
            .map_err(|_| SoraFsAppealFinanceSigningError::Unavailable)
    }

    fn sign(
        &self,
        _payload: TransactionPayload,
    ) -> Result<SignedTransaction, SoraFsAppealFinanceSigningError> {
        *self
                .qualification
                .lock()
                .map_err(|_| SoraFsAppealFinanceSigningError::Unavailable)? =
                sorafs_node::appeal_finance_transaction_forwarder::AppealFinanceRuntimeProviderQualificationV1::new(
                    2, [0xA2; 32],
                );
        Err(SoraFsAppealFinanceSigningError::Refused)
    }
}

fn key(seed: u8) -> KeyPair {
    KeyPair::try_from_seed(vec![seed; 32], iroha_crypto::Algorithm::Ed25519)
        .expect("test Ed25519 key")
}

fn signer_binding(
    handle: &str,
    keypair: &KeyPair,
    authority: AccountId,
    valid_from_block_height: u64,
    revoked_at_block_height: Option<u64>,
) -> iroha_config::parameters::actual::SorafsAppealFinanceSignerBinding {
    iroha_config::parameters::actual::SorafsAppealFinanceSignerBinding {
        handle: handle.to_owned(),
        authority,
        public_key: keypair.public_key().clone(),
        revision: 1,
        policy_digest: [0xA1; 32],
        valid_from_block_height,
        revoked_at_block_height,
    }
}

fn provider(handle: &str, keypair: KeyPair) -> Arc<dyn SoraFsAppealFinanceTransactionSigner> {
    Arc::new(TestSigner {
            handle: handle.to_owned(),
            keypair,
            qualification:
                sorafs_node::appeal_finance_transaction_forwarder::AppealFinanceRuntimeProviderQualificationV1::new(
                    1, [0xA1; 32],
                ),
        })
}

#[derive(Debug, Default)]
struct CheckpointRuntimeStub {
    identity: Option<AppealFinanceCheckpointRuntimeIdentityV1>,
    identity_called: AtomicBool,
}

impl AppealFinanceCheckpointRuntime for CheckpointRuntimeStub {
    fn identity(
        &self,
    ) -> Result<AppealFinanceCheckpointRuntimeIdentityV1, AppealFinanceCheckpointExternalError>
    {
        self.identity_called.store(true, Ordering::SeqCst);
        self.identity
            .clone()
            .ok_or(AppealFinanceCheckpointExternalError::Unavailable)
    }

    fn sign_digest(
        &self,
        _digest: [u8; 32],
    ) -> Result<[u8; 64], AppealFinanceCheckpointExternalError> {
        Err(AppealFinanceCheckpointExternalError::Unavailable)
    }

    fn load_latest(
        &self,
    ) -> Result<Option<AppealFinanceSealedCheckpointRecordV1>, AppealFinanceCheckpointExternalError>
    {
        Err(AppealFinanceCheckpointExternalError::Unavailable)
    }

    fn compare_and_swap_latest(
        &self,
        _expected_revision: Option<[u8; 32]>,
        _next: &AppealFinanceSealedCheckpointRecordV1,
    ) -> Result<(), AppealFinanceCheckpointExternalError> {
        Err(AppealFinanceCheckpointExternalError::Unavailable)
    }
}

fn submitter(
    bindings: Vec<iroha_config::parameters::actual::SorafsAppealFinanceSignerBinding>,
    providers: Vec<Arc<dyn SoraFsAppealFinanceTransactionSigner>>,
) -> SoraFsAppealSettlementSubmitter {
    SoraFsAppealSettlementSubmitter {
        bindings,
        runtime_signers: Some(Arc::new(
            SoraFsAppealFinanceRuntimeSignersV1::new(providers)
                .expect("valid runtime signer registry"),
        )),
        forwarder: AppealFinanceTransactionForwarder::in_memory(
            AppealFinanceTransactionForwarderPolicyV1 {
                max_pending: 8,
                max_completed: 8,
                max_dead_letters: 8,
                max_attempts: 2,
                max_transaction_bytes: APPEAL_FINANCE_TRANSACTION_MAX_CANONICAL_BYTES_V1,
                checkpoint_max_bytes: 8 * 1024 * 1024,
            },
        )
        .expect("in-memory appeal-finance forwarder"),
        worker_scan_interval: Duration::from_secs(1),
    }
}

#[test]
fn registry_rejects_duplicate_opaque_handles() {
    let result = SoraFsAppealFinanceRuntimeSignersV1::new(vec![
        provider("hsm:appeal", key(1)),
        provider("hsm:appeal", key(2)),
    ]);
    assert!(matches!(
        result,
        Err(SoraFsAppealFinanceRuntimeSignerRegistryError::DuplicateHandle)
    ));
}

#[test]
fn registry_handles_use_central_production_grammar() {
    SoraFsAppealFinanceRuntimeSignersV1::new(vec![provider(
        "hsm://appeal-finance/primary.v1_slot-a",
        key(2),
    )])
    .expect("canonical production runtime handle");

    for handle in [
        "hsm:test:appeal",
        "https://operator:secret@appeal-signer",
        "https://appeal-signer/path?credential=secret",
        "https://appeal-signer/path#fragment",
        "hsm://appeal-finance/%70rimary",
        "hsm:\\appeal-finance\\primary",
    ] {
        let result = SoraFsAppealFinanceRuntimeSignersV1::new(vec![provider(handle, key(2))]);
        assert!(matches!(
            result,
            Err(SoraFsAppealFinanceRuntimeSignerRegistryError::InvalidHandle)
        ));
    }
}

#[test]
fn post_sign_qualification_drift_discards_transaction_bytes() {
    let configured = key(12);
    let authority = AccountId::new(configured.public_key().clone());
    let binding = signer_binding(
        "hsm:appeal-qualified",
        &configured,
        authority.clone(),
        1,
        None,
    );
    let signer: Arc<dyn SoraFsAppealFinanceTransactionSigner> =
            Arc::new(PostSignQualificationDriftingSigner {
                handle: binding.handle.clone(),
                keypair: configured,
                qualification: Mutex::new(
                    sorafs_node::appeal_finance_transaction_forwarder::AppealFinanceRuntimeProviderQualificationV1::new(
                        binding.revision,
                        binding.policy_digest,
                    ),
                ),
            });
    let signer = SoraFsAppealFinanceQualifiedSignerV1::try_new(&binding, signer)
        .expect("initial signer qualification");
    let chain_id: ChainId = "appeal-finance-qualification-drift"
        .parse()
        .expect("chain id");
    let payload = TransactionBuilder::new(
        chain_id,
        authority,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .into_payload()
    .expect("transaction payload");

    assert!(matches!(
        signer.sign(payload),
        Err(SoraFsAppealFinanceSigningError::QualificationChanged)
    ));
}

#[test]
fn startup_qualification_rejects_missing_registry() {
    let configured = key(6);
    let authority = AccountId::new(configured.public_key().clone());
    let bindings = vec![signer_binding(
        "hsm:appeal-current",
        &configured,
        authority,
        1,
        None,
    )];

    assert!(matches!(
        qualify_appeal_finance_runtime_signer_inventory(&bindings, None, 7),
        Err(SoraFsAppealFinanceRuntimeSignerQualificationError::RegistryMissing)
    ));
}

#[test]
fn construction_rejects_missing_registry_before_checkpoint_or_state_access() {
    let configured = key(6);
    let authority = AccountId::new(configured.public_key().clone());
    let mut config = iroha_config::parameters::actual::SorafsAppealFinanceSettlement::default();
    config.submitter_signers = vec![signer_binding(
        "hsm:appeal-current",
        &configured,
        authority,
        1,
        None,
    )];
    let storage_dir = tempfile::tempdir().expect("temporary storage directory");
    let checkpoint_runtime = Arc::new(CheckpointRuntimeStub::default());

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe({
        let checkpoint_runtime = checkpoint_runtime.clone();
        || {
            SoraFsAppealSettlementSubmitter::from_config(
                &config,
                storage_dir.path(),
                None,
                1,
                checkpoint_runtime,
            )
        }
    }));

    assert!(result.is_err(), "missing registry must reject construction");
    assert!(
        !checkpoint_runtime.identity_called.load(Ordering::SeqCst),
        "checkpoint runtime must remain untouched"
    );
    assert!(
        !storage_dir
            .path()
            .join("appeal-finance-transaction-forwarder")
            .exists(),
        "durable state must not be opened before signer qualification"
    );
}

#[test]
fn construction_rejects_substituted_checkpoint_binding_before_state_access() {
    let transaction_key = key(13);
    let checkpoint_key = key(14);
    let authority = AccountId::new(transaction_key.public_key().clone());
    let mut config = iroha_config::parameters::actual::SorafsAppealFinanceSettlement::default();
    config.submitter_signers = vec![signer_binding(
        "hsm:appeal-current",
        &transaction_key,
        authority,
        1,
        None,
    )];
    config.checkpoint_provider = Some(
        iroha_config::parameters::actual::SorafsAppealFinanceCheckpointBinding {
            handle: "kms:appeal-checkpoint".to_owned(),
            public_key: checkpoint_key.public_key().clone(),
            revision: 4,
            policy_digest: [0xC4; 32],
        },
    );
    let runtime_signers = Arc::new(
        SoraFsAppealFinanceRuntimeSignersV1::new(vec![provider(
            "hsm:appeal-current",
            transaction_key,
        )])
        .expect("qualified transaction signer"),
    );
    let checkpoint_public_key: [u8; 32] = checkpoint_key
        .public_key()
        .try_to_bytes()
        .expect("checkpoint public key bytes")
        .1
        .try_into()
        .expect("Ed25519 public key width");
    let checkpoint_runtime = Arc::new(CheckpointRuntimeStub {
        identity: Some(AppealFinanceCheckpointRuntimeIdentityV1 {
            provider_handle: "kms:appeal-checkpoint-substituted".to_owned(),
            public_key: checkpoint_public_key,
            qualification:
                sorafs_node::appeal_finance_transaction_forwarder::AppealFinanceRuntimeProviderQualificationV1::new(
                    4, [0xC4; 32],
                ),
        }),
        identity_called: AtomicBool::new(false),
    });
    let storage_dir = tempfile::tempdir().expect("temporary storage directory");

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        SoraFsAppealSettlementSubmitter::from_config(
            &config,
            storage_dir.path(),
            Some(runtime_signers),
            1,
            checkpoint_runtime,
        )
    }));

    assert!(result.is_err(), "substituted checkpoint must fail startup");
    assert!(
        !storage_dir
            .path()
            .join("appeal-finance-transaction-forwarder")
            .exists(),
        "state must not be opened before checkpoint qualification"
    );
}

#[test]
fn startup_qualification_rejects_missing_active_or_future_provider() {
    let configured = key(7);
    let authority = AccountId::new(configured.public_key().clone());
    let bindings = vec![
        signer_binding(
            "hsm:appeal-current",
            &configured,
            authority.clone(),
            1,
            Some(10),
        ),
        signer_binding("hsm:appeal-future", &configured, authority, 10, None),
    ];
    let only_future = SoraFsAppealFinanceRuntimeSignersV1::new(vec![provider(
        "hsm:appeal-future",
        configured.clone(),
    )])
    .expect("valid future-only registry");
    assert!(matches!(
        qualify_appeal_finance_runtime_signer_inventory(
            &bindings,
            Some(&only_future),
            5
        ),
        Err(
            SoraFsAppealFinanceRuntimeSignerQualificationError::ProviderMissing {
                handle
            }
        ) if handle == "hsm:appeal-current"
    ));

    let only_current =
        SoraFsAppealFinanceRuntimeSignersV1::new(vec![provider("hsm:appeal-current", configured)])
            .expect("valid current-only registry");
    assert!(matches!(
        qualify_appeal_finance_runtime_signer_inventory(
            &bindings,
            Some(&only_current),
            5
        ),
        Err(
            SoraFsAppealFinanceRuntimeSignerQualificationError::ProviderMissing {
                handle
            }
        ) if handle == "hsm:appeal-future"
    ));
}

#[test]
fn startup_qualification_rejects_key_and_account_substitution() {
    let configured = key(8);
    let substituted = key(9);
    let authority = AccountId::new(configured.public_key().clone());
    let binding = signer_binding(
        "hsm:appeal-current",
        &configured,
        authority.clone(),
        1,
        None,
    );
    let substituted_key_registry = SoraFsAppealFinanceRuntimeSignersV1::new(vec![provider(
        "hsm:appeal-current",
        substituted.clone(),
    )])
    .expect("valid substituted-key registry");
    assert!(matches!(
        qualify_appeal_finance_runtime_signer_inventory(
            std::slice::from_ref(&binding),
            Some(&substituted_key_registry),
            1
        ),
        Err(SoraFsAppealFinanceRuntimeSignerQualificationError::PublicKeyMismatch { .. })
    ));

    let substituted_account_binding =
        iroha_config::parameters::actual::SorafsAppealFinanceSignerBinding {
            authority: AccountId::new(substituted.public_key().clone()),
            ..binding
        };
    let configured_registry =
        SoraFsAppealFinanceRuntimeSignersV1::new(vec![provider("hsm:appeal-current", configured)])
            .expect("valid configured-key registry");
    assert!(matches!(
        qualify_appeal_finance_runtime_signer_inventory(
            std::slice::from_ref(&substituted_account_binding),
            Some(&configured_registry),
            1
        ),
        Err(SoraFsAppealFinanceRuntimeSignerQualificationError::AccountIdMismatch { .. })
    ));
}

#[test]
fn startup_qualification_allows_omitted_revoked_historical_provider() {
    let configured = key(10);
    let authority = AccountId::new(configured.public_key().clone());
    let bindings = vec![
        signer_binding(
            "hsm:appeal-retired",
            &configured,
            authority.clone(),
            1,
            Some(10),
        ),
        signer_binding("hsm:appeal-current", &configured, authority, 10, None),
    ];
    let registry =
        SoraFsAppealFinanceRuntimeSignersV1::new(vec![provider("hsm:appeal-current", configured)])
            .expect("valid current registry");

    qualify_appeal_finance_runtime_signer_inventory(&bindings, Some(&registry), 10)
        .expect("already-revoked historical providers may be omitted");
}

#[test]
fn startup_qualification_accepts_complete_rotation_inventory() {
    let configured = key(11);
    let authority = AccountId::new(configured.public_key().clone());
    let bindings = vec![
        signer_binding(
            "hsm:appeal-retired",
            &configured,
            authority.clone(),
            1,
            Some(10),
        ),
        signer_binding(
            "hsm:appeal-current",
            &configured,
            authority.clone(),
            10,
            Some(20),
        ),
        signer_binding("hsm:appeal-future", &configured, authority, 20, None),
    ];
    let registry = SoraFsAppealFinanceRuntimeSignersV1::new(vec![
        provider("hsm:appeal-current", configured.clone()),
        provider("hsm:appeal-future", configured),
    ])
    .expect("valid rotation registry");

    qualify_appeal_finance_runtime_signer_inventory(&bindings, Some(&registry), 10)
        .expect("current and future rotation providers qualify at startup");
}

#[test]
fn selection_rejects_provider_key_substitution() {
    let configured = key(3);
    let authority = AccountId::new(configured.public_key().clone());
    let submitter = submitter(
        vec![signer_binding(
            "hsm:appeal",
            &configured,
            authority.clone(),
            1,
            None,
        )],
        vec![provider("hsm:appeal", key(4))],
    );
    assert!(matches!(
        submitter.signer_for(&authority, 1),
        Err(SoraFsAppealFinanceSignerSelectionError::IdentityMismatch)
    ));
}

#[test]
fn active_binding_observation_does_not_require_runtime_signer_provider() {
    let configured = key(4);
    let authority = AccountId::new(configured.public_key().clone());
    let submitter = submitter(
        vec![signer_binding(
            "hsm:appeal-offline",
            &configured,
            authority.clone(),
            1,
            None,
        )],
        Vec::new(),
    );
    assert_eq!(
        submitter
            .active_binding_for(&authority, 1)
            .expect("configured binding remains active")
            .handle,
        "hsm:appeal-offline"
    );
    assert!(matches!(
        submitter.signer_for(&authority, 1),
        Err(SoraFsAppealFinanceSignerSelectionError::ProviderMissing)
    ));
}

#[test]
fn selection_obeys_rotation_and_revocation_boundaries() {
    let configured = key(5);
    let authority = AccountId::new(configured.public_key().clone());
    let submitter = submitter(
        vec![
            signer_binding(
                "hsm:appeal-old",
                &configured,
                authority.clone(),
                1,
                Some(10),
            ),
            signer_binding(
                "hsm:appeal-new",
                &configured,
                authority.clone(),
                10,
                Some(20),
            ),
        ],
        vec![
            provider("hsm:appeal-old", configured.clone()),
            provider("hsm:appeal-new", configured),
        ],
    );
    assert!(matches!(
        submitter.signer_for(&authority, 0),
        Err(SoraFsAppealFinanceSignerSelectionError::NotYetActive)
    ));
    assert_eq!(
        submitter
            .signer_for(&authority, 9)
            .expect("old signer active")
            .handle,
        "hsm:appeal-old"
    );
    assert_eq!(
        submitter
            .signer_for(&authority, 10)
            .expect("new signer active")
            .handle,
        "hsm:appeal-new"
    );
    assert!(matches!(
        submitter.signer_for(&authority, 20),
        Err(SoraFsAppealFinanceSignerSelectionError::NoActiveBinding)
    ));
}
