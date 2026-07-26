//! Contract-only, bounded authorization for native asset transfers.

use std::collections::BTreeSet;

use iroha_crypto::Hash;
use iroha_primitives::numeric::Quantity;
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};

use crate::{account::AccountId, asset::AssetId, smart_contract::ContractEntrypointScopeV1};

/// Domain separator used when deriving mandate identifiers.
pub const CONTRACT_ASSET_TRANSFER_MANDATE_ID_DOMAIN_V1: &[u8] =
    b"iroha:contract-asset-transfer-mandate:id:v1:";

/// Maximum number of destinations in one mandate.
pub const MAX_CONTRACT_ASSET_TRANSFER_MANDATE_DESTINATIONS_V1: usize = 32;

/// Maximum execution budget in one mandate.
pub const MAX_CONTRACT_ASSET_TRANSFER_MANDATE_USES_V1: u32 = 1_000_000;

/// Maximum UTF-8 byte length of the exact contract entrypoint.
pub const MAX_CONTRACT_ASSET_TRANSFER_MANDATE_ENTRYPOINT_BYTES_V1: usize = 128;

/// Stable identifier of a contract asset-transfer mandate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Decode, Encode, IntoSchema)]
#[cfg_attr(
    feature = "json",
    derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)
)]
pub struct ContractAssetTransferMandateIdV1(pub Hash);

impl ContractAssetTransferMandateIdV1 {
    /// Construct an identifier from its consensus hash.
    #[must_use]
    pub const fn new(hash: Hash) -> Self {
        Self(hash)
    }

    /// Return the consensus hash.
    #[must_use]
    pub const fn as_hash(&self) -> &Hash {
        &self.0
    }
}

/// Immutable user authorization for one exact deployed contract.
///
/// The execution amount is intentionally selected per call. Consensus bounds it
/// by both `per_use_limit` and the remaining aggregate budget. The execution
/// evidence digest is likewise supplied per call, while `authorization_digest`
/// commits the off-chain instrument under which the user registered this
/// mandate.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Decode, Encode, IntoSchema)]
#[cfg_attr(
    feature = "json",
    derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)
)]
pub struct ContractAssetTransferMandateIntentV1 {
    /// Source owner granting the authority.
    pub grantor: AccountId,
    /// Exact source asset, including the owner and balance scope.
    pub source: AssetId,
    /// Exact immutable contract address, active code hash, and entrypoint.
    pub contract_scope: ContractEntrypointScopeV1,
    /// Non-empty set of exact destination accounts allowed by the user.
    pub allowed_destinations: BTreeSet<AccountId>,
    /// Maximum amount transferred by one execution.
    pub per_use_limit: Quantity,
    /// Maximum amount transferred over the complete mandate lifetime.
    pub aggregate_limit: Quantity,
    /// Maximum number of successful executions.
    pub initial_uses: u32,
    /// Inclusive ledger timestamp in milliseconds at which execution becomes valid.
    pub valid_from_ms: u64,
    /// Exclusive ledger timestamp in milliseconds at which execution expires.
    pub expires_at_ms: u64,
    /// Digest of the user-visible authorization instrument.
    pub authorization_digest: Hash,
    /// Grantor-selected uniqueness value included in the id commitment.
    pub nonce: u64,
}

impl ContractAssetTransferMandateIntentV1 {
    /// Derive the domain-separated identifier for this exact immutable intent.
    #[must_use]
    pub fn id(&self) -> ContractAssetTransferMandateIdV1 {
        let encoded = self.encode();
        let mut preimage =
            Vec::with_capacity(CONTRACT_ASSET_TRANSFER_MANDATE_ID_DOMAIN_V1.len() + encoded.len());
        preimage.extend_from_slice(CONTRACT_ASSET_TRANSFER_MANDATE_ID_DOMAIN_V1);
        preimage.extend_from_slice(&encoded);
        ContractAssetTransferMandateIdV1(Hash::new(preimage))
    }

    /// Validate context-free consensus invariants.
    pub fn validate(&self) -> Result<(), ContractAssetTransferMandateValidationErrorV1> {
        if self.source.account() != &self.grantor {
            return Err(ContractAssetTransferMandateValidationErrorV1::GrantorIsNotSourceOwner);
        }
        if self.allowed_destinations.is_empty() {
            return Err(ContractAssetTransferMandateValidationErrorV1::NoDestinations);
        }
        if self.allowed_destinations.len() > MAX_CONTRACT_ASSET_TRANSFER_MANDATE_DESTINATIONS_V1 {
            return Err(ContractAssetTransferMandateValidationErrorV1::TooManyDestinations);
        }
        if self.per_use_limit.is_zero() {
            return Err(ContractAssetTransferMandateValidationErrorV1::ZeroPerUseLimit);
        }
        if self.aggregate_limit.is_zero() {
            return Err(ContractAssetTransferMandateValidationErrorV1::ZeroAggregateLimit);
        }
        if self.per_use_limit > self.aggregate_limit {
            return Err(ContractAssetTransferMandateValidationErrorV1::PerUseExceedsAggregateLimit);
        }
        if self.initial_uses == 0 {
            return Err(ContractAssetTransferMandateValidationErrorV1::ZeroUses);
        }
        if self.initial_uses > MAX_CONTRACT_ASSET_TRANSFER_MANDATE_USES_V1 {
            return Err(ContractAssetTransferMandateValidationErrorV1::TooManyUses);
        }
        if self.valid_from_ms >= self.expires_at_ms {
            return Err(ContractAssetTransferMandateValidationErrorV1::InvalidTimeWindow);
        }
        let entrypoint = self.contract_scope.entrypoint.as_str();
        if entrypoint.is_empty()
            || entrypoint.trim() != entrypoint
            || entrypoint.len() > MAX_CONTRACT_ASSET_TRANSFER_MANDATE_ENTRYPOINT_BYTES_V1
        {
            return Err(ContractAssetTransferMandateValidationErrorV1::InvalidEntrypoint);
        }
        Ok(())
    }
}

/// Context-free mandate validation failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContractAssetTransferMandateValidationErrorV1 {
    /// The source asset is not owned by the declared grantor.
    GrantorIsNotSourceOwner,
    /// No destination was authorized.
    NoDestinations,
    /// More than the consensus destination bound was authorized.
    TooManyDestinations,
    /// Per-use transfer limit is zero.
    ZeroPerUseLimit,
    /// Aggregate transfer limit is zero.
    ZeroAggregateLimit,
    /// Per-use limit exceeds the aggregate budget.
    PerUseExceedsAggregateLimit,
    /// Execution count is zero.
    ZeroUses,
    /// Execution count exceeds the consensus bound.
    TooManyUses,
    /// The validity interval is empty or reversed.
    InvalidTimeWindow,
    /// Contract entrypoint is non-canonical or exceeds the byte bound.
    InvalidEntrypoint,
}

impl core::fmt::Display for ContractAssetTransferMandateValidationErrorV1 {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str(match self {
            Self::GrantorIsNotSourceOwner => "mandate grantor must own the exact source asset",
            Self::NoDestinations => "mandate must authorize at least one exact destination",
            Self::TooManyDestinations => "mandate destination set exceeds the consensus limit",
            Self::ZeroPerUseLimit => "mandate per-use limit must be non-zero",
            Self::ZeroAggregateLimit => "mandate aggregate limit must be non-zero",
            Self::PerUseExceedsAggregateLimit => {
                "mandate per-use limit must not exceed its aggregate limit"
            }
            Self::ZeroUses => "mandate initial uses must be non-zero",
            Self::TooManyUses => "mandate initial uses exceed the consensus limit",
            Self::InvalidTimeWindow => "mandate valid-from timestamp must precede its expiry",
            Self::InvalidEntrypoint => {
                "mandate contract entrypoint must be canonical and within the byte limit"
            }
        })
    }
}

impl std::error::Error for ContractAssetTransferMandateValidationErrorV1 {}

/// Lifecycle status of a contract asset-transfer mandate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Decode, Encode, IntoSchema)]
#[cfg_attr(
    feature = "json",
    derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)
)]
#[cfg_attr(feature = "json", norito(tag = "status", content = "value"))]
#[repr(u8)]
pub enum ContractAssetTransferMandateStatusV1 {
    /// The mandate may be consumed by its exact bound contract frame.
    Active,
    /// The source owner revoked the remaining authority.
    Revoked,
    /// The execution-count or aggregate-amount budget is exhausted.
    Consumed,
}

/// Consensus record for a contract-only asset-transfer mandate.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Decode, Encode, IntoSchema)]
#[cfg_attr(
    feature = "json",
    derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)
)]
pub struct ContractAssetTransferMandateV1 {
    /// Stable record identifier.
    pub id: ContractAssetTransferMandateIdV1,
    /// Source owner that granted the authority.
    pub grantor: AccountId,
    /// Exact source asset.
    pub source: AssetId,
    /// Exact mandatory deployed-contract scope.
    pub contract_scope: ContractEntrypointScopeV1,
    /// Exact authorized destination set.
    pub allowed_destinations: BTreeSet<AccountId>,
    /// Per-execution amount ceiling.
    pub per_use_limit: Quantity,
    /// Original aggregate amount ceiling.
    pub aggregate_limit: Quantity,
    /// Aggregate amount budget that remains.
    pub remaining_amount: Quantity,
    /// Original execution-count ceiling.
    pub initial_uses: u32,
    /// Execution-count budget that remains.
    pub remaining_uses: u32,
    /// Inclusive validity start.
    pub valid_from_ms: u64,
    /// Exclusive expiry.
    pub expires_at_ms: u64,
    /// Digest of the grantor's authorization instrument.
    pub authorization_digest: Hash,
    /// Grantor-selected uniqueness value.
    pub nonce: u64,
    /// Compare-and-set revision, incremented on every execute or revoke.
    pub revision: u64,
    /// Current lifecycle status.
    pub status: ContractAssetTransferMandateStatusV1,
    /// Ledger timestamp at registration.
    pub created_at_ms: u64,
    /// Ledger timestamp of the latest lifecycle transition.
    pub updated_at_ms: u64,
}

impl ContractAssetTransferMandateV1 {
    /// Materialize the canonical active record for a validated immutable intent.
    #[must_use]
    pub fn from_intent(intent: ContractAssetTransferMandateIntentV1, created_at_ms: u64) -> Self {
        let id = intent.id();
        Self {
            id,
            grantor: intent.grantor,
            source: intent.source,
            contract_scope: intent.contract_scope,
            allowed_destinations: intent.allowed_destinations,
            per_use_limit: intent.per_use_limit,
            aggregate_limit: intent.aggregate_limit.clone(),
            remaining_amount: intent.aggregate_limit,
            initial_uses: intent.initial_uses,
            remaining_uses: intent.initial_uses,
            valid_from_ms: intent.valid_from_ms,
            expires_at_ms: intent.expires_at_ms,
            authorization_digest: intent.authorization_digest,
            nonce: intent.nonce,
            revision: 0,
            status: ContractAssetTransferMandateStatusV1::Active,
            created_at_ms,
            updated_at_ms: created_at_ms,
        }
    }

    /// Reconstruct the immutable intent committed by this record.
    #[must_use]
    pub fn intent(&self) -> ContractAssetTransferMandateIntentV1 {
        ContractAssetTransferMandateIntentV1 {
            grantor: self.grantor.clone(),
            source: self.source.clone(),
            contract_scope: self.contract_scope.clone(),
            allowed_destinations: self.allowed_destinations.clone(),
            per_use_limit: self.per_use_limit.clone(),
            aggregate_limit: self.aggregate_limit.clone(),
            initial_uses: self.initial_uses,
            valid_from_ms: self.valid_from_ms,
            expires_at_ms: self.expires_at_ms,
            authorization_digest: self.authorization_digest,
            nonce: self.nonce,
        }
    }

    /// Validate the immutable commitment and mutable lifecycle invariants.
    pub fn validate(&self) -> Result<(), ContractAssetTransferMandateRecordErrorV1> {
        self.intent()
            .validate()
            .map_err(ContractAssetTransferMandateRecordErrorV1::Intent)?;
        if self.id != self.intent().id() {
            return Err(ContractAssetTransferMandateRecordErrorV1::IdentifierMismatch);
        }
        if self.remaining_uses > self.initial_uses {
            return Err(ContractAssetTransferMandateRecordErrorV1::RemainingUsesExceedInitial);
        }
        if self.remaining_amount > self.aggregate_limit {
            return Err(ContractAssetTransferMandateRecordErrorV1::RemainingAmountExceedsAggregate);
        }
        let successful_executions = u64::from(self.initial_uses - self.remaining_uses);
        let expected_revision = successful_executions
            + u64::from(self.status == ContractAssetTransferMandateStatusV1::Revoked);
        if self.revision != expected_revision {
            return Err(ContractAssetTransferMandateRecordErrorV1::RevisionMismatch);
        }
        if self.updated_at_ms < self.created_at_ms {
            return Err(ContractAssetTransferMandateRecordErrorV1::UpdatedBeforeCreated);
        }
        let exhausted = self.remaining_uses == 0 || self.remaining_amount.is_zero();
        match self.status {
            ContractAssetTransferMandateStatusV1::Active if exhausted => {
                Err(ContractAssetTransferMandateRecordErrorV1::ActiveWithoutBudget)
            }
            ContractAssetTransferMandateStatusV1::Consumed if !exhausted => {
                Err(ContractAssetTransferMandateRecordErrorV1::ConsumedWithBudget)
            }
            _ => Ok(()),
        }
    }
}

/// Persisted mandate validation failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContractAssetTransferMandateRecordErrorV1 {
    /// Immutable intent is malformed.
    Intent(ContractAssetTransferMandateValidationErrorV1),
    /// Stored identifier does not match its immutable intent.
    IdentifierMismatch,
    /// Mutable execution budget exceeds its initial bound.
    RemainingUsesExceedInitial,
    /// Mutable amount budget exceeds its aggregate bound.
    RemainingAmountExceedsAggregate,
    /// Revision does not equal successful executions plus an optional revocation.
    RevisionMismatch,
    /// Latest lifecycle timestamp predates registration.
    UpdatedBeforeCreated,
    /// An active record has no execution or amount budget.
    ActiveWithoutBudget,
    /// A consumed record retains both execution and amount budget.
    ConsumedWithBudget,
}

impl core::fmt::Display for ContractAssetTransferMandateRecordErrorV1 {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Intent(error) => write!(formatter, "{error}"),
            Self::IdentifierMismatch => {
                formatter.write_str("mandate id does not match its immutable intent")
            }
            Self::RemainingUsesExceedInitial => {
                formatter.write_str("mandate remaining uses exceed initial uses")
            }
            Self::RemainingAmountExceedsAggregate => {
                formatter.write_str("mandate remaining amount exceeds its aggregate limit")
            }
            Self::RevisionMismatch => formatter
                .write_str("mandate revision must equal successful executions plus one revocation"),
            Self::UpdatedBeforeCreated => {
                formatter.write_str("mandate update timestamp predates registration")
            }
            Self::ActiveWithoutBudget => {
                formatter.write_str("active mandate must retain execution and amount budget")
            }
            Self::ConsumedWithBudget => {
                formatter.write_str("consumed mandate must exhaust execution or amount budget")
            }
        }
    }
}

impl std::error::Error for ContractAssetTransferMandateRecordErrorV1 {}

/// Prelude exports for contract asset-transfer mandates.
pub mod prelude {
    pub use super::{
        CONTRACT_ASSET_TRANSFER_MANDATE_ID_DOMAIN_V1, ContractAssetTransferMandateIdV1,
        ContractAssetTransferMandateIntentV1, ContractAssetTransferMandateRecordErrorV1,
        ContractAssetTransferMandateStatusV1, ContractAssetTransferMandateV1,
        ContractAssetTransferMandateValidationErrorV1,
        MAX_CONTRACT_ASSET_TRANSFER_MANDATE_DESTINATIONS_V1,
        MAX_CONTRACT_ASSET_TRANSFER_MANDATE_ENTRYPOINT_BYTES_V1,
        MAX_CONTRACT_ASSET_TRANSFER_MANDATE_USES_V1,
    };
}

#[cfg(test)]
mod tests {
    use iroha_crypto::{Algorithm, KeyPair};

    use super::*;
    use crate::{
        asset::{AssetBalanceScope, AssetDefinitionId},
        domain::DomainId,
        nexus::DataSpaceId,
        smart_contract::{ContractAddress, ContractEntrypointScopeV1},
    };

    fn account(seed: u8) -> AccountId {
        AccountId::new(
            KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
                .expect("fixture key")
                .public_key()
                .clone(),
        )
    }

    fn intent() -> ContractAssetTransferMandateIntentV1 {
        let grantor = account(1);
        ContractAssetTransferMandateIntentV1 {
            grantor: grantor.clone(),
            source: AssetId::with_scope(
                AssetDefinitionId::new(
                    DomainId::try_new("cbdc", "universal").expect("domain"),
                    "ils".parse().expect("name"),
                ),
                grantor,
                AssetBalanceScope::Dataspace(DataSpaceId::UNIVERSAL),
            ),
            contract_scope: ContractEntrypointScopeV1 {
                contract_address: ContractAddress::derive(
                    crate::account::address::chain_discriminant(),
                    &account(2),
                    1,
                    DataSpaceId::UNIVERSAL,
                )
                .expect("contract address"),
                code_hash: Hash::new(b"court-contract"),
                entrypoint: "execute_order".to_owned(),
            },
            allowed_destinations: BTreeSet::from([account(3), account(4)]),
            per_use_limit: Quantity::from(50_u32),
            aggregate_limit: Quantity::from(100_u32),
            initial_uses: 2,
            valid_from_ms: 100,
            expires_at_ms: 200,
            authorization_digest: Hash::new(b"user-authorization"),
            nonce: 7,
        }
    }

    #[test]
    fn id_commits_to_destinations_limits_scope_and_authorization() {
        let baseline = intent();
        let mut changed = baseline.clone();
        changed.allowed_destinations.insert(account(5));
        assert_ne!(baseline.id(), changed.id());
        let mut changed = baseline.clone();
        changed.per_use_limit = Quantity::from(49_u32);
        assert_ne!(baseline.id(), changed.id());
        let mut changed = baseline.clone();
        changed.contract_scope.entrypoint = "other".to_owned();
        assert_ne!(baseline.id(), changed.id());
        let mut changed = baseline.clone();
        changed.authorization_digest = Hash::new(b"other-authorization");
        assert_ne!(baseline.id(), changed.id());
    }

    #[test]
    fn validation_rejects_unbounded_or_ambiguous_intents() {
        let mut value = intent();
        value.grantor = account(9);
        assert_eq!(
            value.validate(),
            Err(ContractAssetTransferMandateValidationErrorV1::GrantorIsNotSourceOwner)
        );

        let mut value = intent();
        value.allowed_destinations.clear();
        assert_eq!(
            value.validate(),
            Err(ContractAssetTransferMandateValidationErrorV1::NoDestinations)
        );

        let mut value = intent();
        value.allowed_destinations = (0..=MAX_CONTRACT_ASSET_TRANSFER_MANDATE_DESTINATIONS_V1)
            .map(|index| account(u8::try_from(index + 10).expect("small fixture")))
            .collect();
        assert_eq!(
            value.validate(),
            Err(ContractAssetTransferMandateValidationErrorV1::TooManyDestinations)
        );

        let mut value = intent();
        value.per_use_limit = Quantity::from(101_u32);
        assert_eq!(
            value.validate(),
            Err(ContractAssetTransferMandateValidationErrorV1::PerUseExceedsAggregateLimit)
        );

        let mut value = intent();
        value.per_use_limit = Quantity::zero();
        assert_eq!(
            value.validate(),
            Err(ContractAssetTransferMandateValidationErrorV1::ZeroPerUseLimit)
        );

        let mut value = intent();
        value.aggregate_limit = Quantity::zero();
        assert_eq!(
            value.validate(),
            Err(ContractAssetTransferMandateValidationErrorV1::ZeroAggregateLimit)
        );

        let mut value = intent();
        value.initial_uses = 0;
        assert_eq!(
            value.validate(),
            Err(ContractAssetTransferMandateValidationErrorV1::ZeroUses)
        );

        let mut value = intent();
        value.valid_from_ms = value.expires_at_ms;
        assert_eq!(
            value.validate(),
            Err(ContractAssetTransferMandateValidationErrorV1::InvalidTimeWindow)
        );

        let mut value = intent();
        value.contract_scope.entrypoint = " execute_order".to_owned();
        assert_eq!(
            value.validate(),
            Err(ContractAssetTransferMandateValidationErrorV1::InvalidEntrypoint)
        );
    }

    #[test]
    fn canonical_record_starts_at_revision_zero_with_full_budgets() {
        let intent = intent();
        let record = ContractAssetTransferMandateV1::from_intent(intent.clone(), 120);
        assert_eq!(record.id, intent.id());
        assert_eq!(record.revision, 0);
        assert_eq!(record.remaining_uses, 2);
        assert_eq!(record.remaining_amount, Quantity::from(100_u32));
        assert_eq!(record.status, ContractAssetTransferMandateStatusV1::Active);
        assert!(record.validate().is_ok());
    }

    #[cfg(feature = "json")]
    #[test]
    fn exact_query_json_shape_is_stable_and_typed() {
        use crate::query::{QueryResponse, SingularQueryOutputBox};

        let record = ContractAssetTransferMandateV1::from_intent(intent(), 120);
        let id_hash_json =
            norito::json::to_json(record.id.as_hash()).expect("serialize mandate hash");
        let id_json = norito::json::to_json(&record.id).expect("serialize mandate id");
        assert_eq!(id_json, format!("[{id_hash_json}]"));

        let hash_literal = id_hash_json
            .strip_prefix("\"hash:")
            .and_then(|literal| literal.strip_suffix('"'))
            .expect("canonical checked hash literal");
        let (body, checksum) = hash_literal.split_once('#').expect("literal checksum");
        assert_eq!(body.len(), 64);
        assert!(body.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert!(!body.bytes().any(|byte| byte.is_ascii_lowercase()));
        assert_eq!(checksum.len(), 4);
        assert!(checksum.bytes().all(|byte| byte.is_ascii_hexdigit()));

        assert_eq!(
            norito::json::to_json(&record.status).expect("serialize status"),
            r#"{"status":"Active","value":null}"#
        );
        assert_eq!(
            norito::json::to_json(&record.per_use_limit).expect("serialize quantity"),
            r#""50""#
        );

        let scope_json =
            norito::json::to_json(&record.contract_scope).expect("serialize contract scope");
        let expected_scope = format!(
            r#"{{"contract_address":{},"code_hash":{},"entrypoint":"execute_order"}}"#,
            norito::json::to_json(&record.contract_scope.contract_address)
                .expect("serialize address"),
            norito::json::to_json(&record.contract_scope.code_hash).expect("serialize code hash"),
        );
        assert_eq!(scope_json, expected_scope);

        let record_json = norito::json::to_json(&record).expect("serialize mandate record");
        let response = QueryResponse::Singular(
            SingularQueryOutputBox::ContractAssetTransferMandateV1(record),
        );
        assert_eq!(
            norito::json::to_json(&response).expect("serialize query response"),
            format!(
                r#"{{"kind":"Singular","content":{{"kind":"ContractAssetTransferMandateV1","content":{record_json}}}}}"#
            )
        );
    }
}
