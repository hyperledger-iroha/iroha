//! Direct account adapter for mobile payments. Only payment routes are available here.
//! No SDK configuration files, environment credentials or operator keys are read.

use iroha_crypto::{HashOf, KeyPair};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    isi::{SettleAtomic, SettlementId},
    transaction::{FeePaymentIntent, SignedTransaction, TransactionPayload},
};
use iroha_model_base::chain::ChainId;
use std::num::NonZeroU64;
use zeroize::Zeroizing;

use crate::{
    client::{
        AuthorityContextError, CarrierLocation, NativePaymentObservationError, PaymentAccount,
        PaymentBackend, PaymentLocator, PaymentProof, PaymentSource, workflow_ledger::binding_for,
    },
    workflow::{StepFailure, WorkflowBindingV1, WorkflowFuture},
};

mod dispatch;
mod http;
mod reads;

/// Explicit, runtime-only payment settings consumed when binding an account.
#[cfg_attr(test, derive(Clone))]
pub struct PaymentConfig {
    /// Exact genesis identity used by signed queries and transactions.
    pub network_id: NetworkId,
    /// Expected chain label for the independent verification root.
    pub chain: ChainId,
    /// Single-key authority that must control the payment.
    pub account: AccountId,
    /// Local key pair for this account only.
    pub key_pair: KeyPair,
    /// Torii API base URL, including any deployment prefix.
    pub torii_url: url::Url,
    /// Optional listener token. Never placed in a workflow record.
    pub api_token: Option<Zeroizing<String>>,
}

struct MobileAccount {
    binding: WorkflowBindingV1,
    network_id: NetworkId,
    chain: String,
    authority: AccountId,
    key_pair: KeyPair,
    http: http::PaymentHttp,
}

impl PaymentConfig {
    /// Bind the exact signer before opening journals or accepting any operation.
    /// # Errors
    /// Refuses an unbound authority, invalid endpoint or malformed listener token.
    pub fn bind(self) -> crate::Result<PaymentAccount> {
        self.bind_account().map(PaymentAccount::new)
    }

    fn bind_account(self) -> crate::Result<MobileAccount> {
        self.account
            .bind_signer_key(self.key_pair.public_key())
            .map_err(|_| AuthorityContextError::AccountSigningKeyMismatch)?;
        let binding = binding_for(&self.network_id, &self.account).map_err(|_| {
            crate::Error::InvalidRequest {
                operation: "payment.account",
                details: "invalid canonical account binding".into(),
            }
        })?;
        let http = http::PaymentHttp::new(self.torii_url, self.api_token).map_err(|_| {
            crate::Error::InvalidRequest {
                operation: "payment.account",
                details: "invalid payment endpoint or headers".into(),
            }
        })?;
        Ok(MobileAccount {
            binding,
            network_id: self.network_id,
            chain: self.chain.to_string(),
            authority: self.account,
            key_pair: self.key_pair,
            http,
        })
    }
}

impl PaymentBackend for MobileAccount {
    fn network_id(&self) -> &NetworkId {
        &self.network_id
    }
    fn chain(&self) -> &str {
        &self.chain
    }
    fn authority(&self) -> &AccountId {
        &self.authority
    }
    fn prepare(
        &self,
        intent: &SettleAtomic,
        fee: &FeePaymentIntent,
    ) -> Result<TransactionPayload, StepFailure> {
        MobileAccount::prepare(self, intent, fee)
    }
}

impl PaymentSource for MobileAccount {
    fn settlement<'a>(
        &'a self,
        id: &'a SettlementId,
    ) -> WorkflowFuture<'a, Result<Option<PaymentLocator>, NativePaymentObservationError>> {
        Box::pin(MobileAccount::settlement(self, id))
    }
    fn carrier(
        &self,
        hash: HashOf<SignedTransaction>,
    ) -> WorkflowFuture<'_, Result<CarrierLocation, NativePaymentObservationError>> {
        Box::pin(MobileAccount::carrier(self, hash))
    }
    fn proof(
        &self,
        height: NonZeroU64,
    ) -> WorkflowFuture<'_, Result<PaymentProof, NativePaymentObservationError>> {
        Box::pin(MobileAccount::proof(self, height))
    }
}

#[cfg(test)]
pub(crate) fn test_network_id() -> NetworkId {
    use iroha_crypto::Hash;
    NetworkId::from_genesis_hash(
        HashOf::<iroha_data_model::block::BlockHeader>::from_untyped_unchecked(Hash::prehashed(
            [0xA5; Hash::LENGTH],
        )),
    )
}

#[cfg(test)]
pub(crate) fn test_config() -> PaymentConfig {
    let key_pair = KeyPair::from_seed(vec![12; 32], iroha_crypto::Algorithm::Ed25519);
    PaymentConfig {
        network_id: test_network_id(),
        chain: "payment-test".parse().unwrap(),
        account: AccountId::new(key_pair.public_key().clone()),
        key_pair,
        torii_url: "http://mock.local/".parse().unwrap(),
        api_token: None,
    }
}
