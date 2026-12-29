use iroha_crypto::{Algorithm, KeyPair, PublicKey};
use iroha_data_model::{
    account::AccountId,
    transaction::{SignedTransaction, TransactionBuilder, TransactionPayload},
};

use super::*;

const QUALIFICATION: SorafsNativeTransactionSignerQualificationV1 =
    SorafsNativeTransactionSignerQualificationV1::new(9, [0x59; 32]);

#[test]
fn storage_enabled_requires_native_signers_independently_of_generation_flags() {
    assert!(sorafs_native_signer_role_required(true, false));
    assert!(sorafs_native_signer_role_required(true, true));
    assert!(sorafs_native_signer_role_required(false, true));
    assert!(!sorafs_native_signer_role_required(false, false));
}

struct ProofSigner {
    handle: String,
    key_pair: KeyPair,
}

impl ProofSigner {
    fn new(handle: impl Into<String>, seed: u8) -> Self {
        Self {
            handle: handle.into(),
            key_pair: KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
                .expect("derive native signer startup fixture"),
        }
    }

    fn configured_binding(
        &self,
    ) -> iroha_config::parameters::actual::SorafsNativeTransactionSignerBinding {
        let public_key = self.key_pair.public_key().clone();
        iroha_config::parameters::actual::SorafsNativeTransactionSignerBinding {
            handle: self.handle.clone(),
            authority: AccountId::new(public_key.clone()),
            algorithm: Algorithm::Ed25519,
            public_key,
            revision: QUALIFICATION.revision(),
            policy_digest: QUALIFICATION.policy_digest(),
        }
    }
}

impl SorafsNativeTransactionSignerProviderV1 for ProofSigner {
    fn role(&self) -> SorafsNativeTransactionSignerRoleV1 {
        SorafsNativeTransactionSignerRoleV1::ProofOutcome
    }

    fn handle(&self) -> &str {
        &self.handle
    }

    fn authority(&self) -> AccountId {
        AccountId::new(self.key_pair.public_key().clone())
    }

    fn public_key(&self) -> Result<PublicKey, SorafsNativeTransactionSignerProbeErrorV1> {
        Ok(self.key_pair.public_key().clone())
    }

    fn qualification(
        &self,
    ) -> Result<
        SorafsNativeTransactionSignerQualificationV1,
        SorafsNativeTransactionSignerProbeErrorV1,
    > {
        Ok(QUALIFICATION)
    }
}

impl SoraFsProofOutcomeTransactionSigner for ProofSigner {
    fn sign(
        &self,
        payload: TransactionPayload,
    ) -> Result<SignedTransaction, SoraFsProofOutcomeSigningError> {
        TransactionBuilder::from_payload(payload)
            .and_then(|builder| builder.try_sign(self.key_pair.private_key()))
            .map_err(|_| SoraFsProofOutcomeSigningError::Refused)
    }
}

#[test]
fn required_native_signer_role_rejects_missing_binding_and_provider() {
    let error = qualify_configured_sorafs_native_transaction_signer_for_startup::<
        dyn SoraFsProofOutcomeTransactionSigner,
    >(
        SorafsNativeTransactionSignerRoleV1::ProofOutcome,
        true,
        None,
        None,
        qualify_sorafs_proof_outcome_transaction_signer_v1,
    )
    .err()
    .expect("required role must fail without a configured binding");

    assert!(error.contains("missing its configured binding"));
}

#[test]
fn inactive_native_signer_role_rejects_injected_provider() {
    let provider: Arc<dyn SoraFsProofOutcomeTransactionSigner> = Arc::new(ProofSigner::new(
        "hsm://sorafs/proof-outcome/unrequested",
        0x11,
    ));
    let error = qualify_configured_sorafs_native_transaction_signer_for_startup(
        SorafsNativeTransactionSignerRoleV1::ProofOutcome,
        false,
        None,
        Some(provider),
        qualify_sorafs_proof_outcome_transaction_signer_v1,
    )
    .err()
    .expect("inactive role must reject an injected provider");

    assert!(error.contains("rejects an injected runtime provider"));
}

#[test]
fn native_signer_startup_qualifies_exact_configured_provider() {
    let provider = Arc::new(ProofSigner::new("hsm://sorafs/proof-outcome/primary", 0x21));
    let configured = provider.configured_binding();
    let provider: Arc<dyn SoraFsProofOutcomeTransactionSigner> = provider;

    let qualified = qualify_configured_sorafs_native_transaction_signer_for_startup(
        SorafsNativeTransactionSignerRoleV1::ProofOutcome,
        true,
        Some(&configured),
        Some(provider),
        qualify_sorafs_proof_outcome_transaction_signer_v1,
    )
    .expect("exact configured provider must qualify")
    .expect("enabled role returns its qualified facade");

    assert_eq!(qualified.handle(), configured.handle);
    assert_eq!(qualified.authority(), configured.authority);
    assert_eq!(qualified.public_key(), Ok(configured.public_key));
    assert_eq!(qualified.qualification(), Ok(QUALIFICATION));
}

#[test]
fn native_signer_startup_rejects_substituted_provider() {
    let expected = ProofSigner::new("hsm://sorafs/proof-outcome/primary", 0x31);
    let configured = expected.configured_binding();
    let substituted: Arc<dyn SoraFsProofOutcomeTransactionSigner> = Arc::new(ProofSigner::new(
        "hsm://sorafs/proof-outcome/substituted",
        0x32,
    ));

    let error = qualify_configured_sorafs_native_transaction_signer_for_startup(
        SorafsNativeTransactionSignerRoleV1::ProofOutcome,
        true,
        Some(&configured),
        Some(substituted),
        qualify_sorafs_proof_outcome_transaction_signer_v1,
    )
    .err()
    .expect("substituted provider must fail startup qualification");

    assert!(error.contains("substituted"));
}
