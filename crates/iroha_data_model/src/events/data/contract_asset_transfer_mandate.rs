//! Events emitted by contract-only asset-transfer mandates.

use iroha_crypto::Hash;
use iroha_primitives::numeric::Quantity;
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};

use crate::{account::AccountId, contract_asset_transfer_mandate::ContractAssetTransferMandateV1};

/// Audit payload for one successful mandate execution.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Decode, Encode, IntoSchema)]
#[cfg_attr(
    feature = "json",
    derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)
)]
pub struct ContractAssetTransferMandateExecutionV1 {
    /// Post-execution mandate record.
    pub mandate: ContractAssetTransferMandateV1,
    /// Exact destination selected for this execution.
    pub destination: AccountId,
    /// Exact amount transferred.
    pub amount: Quantity,
    /// Digest of the evidence authorizing this execution.
    pub evidence_digest: Hash,
    /// Revision that the contract compared before execution.
    pub previous_revision: u64,
}

/// Native contract asset-transfer mandate lifecycle events.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    iroha_data_model_derive::EventSet,
    Decode,
    Encode,
    IntoSchema,
)]
#[cfg_attr(
    feature = "json",
    derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)
)]
#[cfg_attr(feature = "json", norito(tag = "event", content = "payload"))]
pub enum ContractAssetTransferMandateEventV1 {
    /// A source owner registered an exact contract authorization.
    Registered(ContractAssetTransferMandateV1),
    /// The source owner revoked the remaining budget.
    Revoked(ContractAssetTransferMandateV1),
    /// The exact contract frame atomically transferred funds and consumed budget.
    Executed(ContractAssetTransferMandateExecutionV1),
}

impl ContractAssetTransferMandateEventV1 {
    /// Return the post-transition mandate carried by this event.
    #[must_use]
    pub const fn mandate(&self) -> &ContractAssetTransferMandateV1 {
        match self {
            Self::Registered(mandate) | Self::Revoked(mandate) => mandate,
            Self::Executed(execution) => &execution.mandate,
        }
    }
}

/// Prelude exports for contract asset-transfer mandate events.
pub mod prelude {
    pub use super::{
        ContractAssetTransferMandateEventV1, ContractAssetTransferMandateEventV1Set,
        ContractAssetTransferMandateExecutionV1,
    };
}
