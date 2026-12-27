//! Signed original-payment references shared by native execution and receipt verification.

use std::num::NonZeroU64;

use iroha_crypto::{Hash, HashOf};
use norito::derive::{JsonDeserialize, JsonSerialize};

use super::SettlementId;
use crate::{NetworkId, account::AccountId, transaction::SignedTransaction};

/// Exact original committed by a receiver signing a reverse payment.
#[derive(Clone, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct NativePaymentReturnLink {
    /// Original genesis-derived network.
    #[norito(rename = "original_network")]
    pub network: NetworkId,
    /// Payer-scoped successful settlement.
    pub original_settlement_id: SettlementId,
    /// Exact successful signed carrier, excluding retries.
    pub original_transaction: HashOf<SignedTransaction>,
    /// Hash of the complete original signed atomic terms.
    pub original_intent_hash: Hash,
}

/// A receiver-assigned part number names one partial return across all gateways.
#[derive(Clone, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct NativePaymentPartialReturnLink {
    /// Original successful payment.
    pub original: NativePaymentReturnLink,
    /// Stable one-use part number. Changing the amount does not change this identity.
    pub part: NonZeroU64,
}

impl NativePaymentReturnLink {
    /// Native-only consensus rows under the host's reserved physical namespace.
    pub const STATE_ROOT: &'static str = "sc/native/payment_return_v1/";

    /// Key of the canonical (successful signed transaction hash, remaining principal) row.
    /// The original intent hash already commits to the network and payer-scoped identity.
    #[must_use]
    pub fn allowance_path(original_intent_hash: Hash) -> iroha_model_base::state_path::StatePath {
        format!(
            "{}{}",
            Self::STATE_ROOT,
            hex::encode(original_intent_hash.as_ref())
        )
        .parse()
        .expect("fixed-size native payment return key")
    }

    /// Derive the receiver-owned reverse settlement ID. A full return uses no part number.
    ///
    /// # Errors
    /// Returns a canonical identity encoding or invalid reference error.
    pub fn settlement_id(
        &self,
        receiver: AccountId,
        part: Option<NonZeroU64>,
    ) -> Result<SettlementId, norito::Error> {
        let original = self.original_settlement_id.clone();
        let (domain, identity): (&[u8], _) = match part {
            None => (
                b"iroha:native-payment:full-return-id:v1\0",
                norito::encode_canonical(&(self.network, original, self.original_transaction))?,
            ),
            Some(part) => (
                b"iroha:native-payment:partial-return-id:v1\0",
                norito::encode_canonical(&(
                    self.network,
                    original,
                    self.original_transaction,
                    part,
                ))?,
            ),
        };
        let digest = Hash::new_from_chunks(&[domain, &identity]);
        let reference = format!("return_{}", hex::encode(digest.as_ref()))
            .parse()
            .map_err(|_| norito::Error::Message("invalid native return reference".into()))?;
        Ok(SettlementId::new(receiver, reference))
    }
}
