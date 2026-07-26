//! Native contract-only asset-transfer mandate instructions.

use super::*;

isi! {
    /// Register an exact, bounded contract-only asset-transfer mandate.
    #[cfg_attr(
        feature = "json",
        derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)
    )]
    #[norito(decode_from_slice)]
    pub struct RegisterContractAssetTransferMandateV1 {
        /// Caller-computed id, checked against the immutable intent by Core.
        pub mandate_id:
            crate::contract_asset_transfer_mandate::ContractAssetTransferMandateIdV1,
        /// Complete immutable user authorization.
        pub intent:
            crate::contract_asset_transfer_mandate::ContractAssetTransferMandateIntentV1,
    }
}

impl RegisterContractAssetTransferMandateV1 {
    /// Stable wire identifier.
    pub const WIRE_ID: &'static str = "iroha.contract_asset_transfer_mandate.register.v1";

    /// Construct a registration with the canonical id derived from `intent`.
    #[must_use]
    pub fn new(
        intent: crate::contract_asset_transfer_mandate::ContractAssetTransferMandateIntentV1,
    ) -> Self {
        let mandate_id = intent.id();
        Self { mandate_id, intent }
    }
}

impl crate::seal::Instruction for RegisterContractAssetTransferMandateV1 {}

isi! {
    /// Revoke an active contract mandate using exact revision compare-and-set.
    #[cfg_attr(
        feature = "json",
        derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)
    )]
    #[norito(decode_from_slice)]
    pub struct RevokeContractAssetTransferMandateV1 {
        /// Mandate to revoke.
        pub mandate_id:
            crate::contract_asset_transfer_mandate::ContractAssetTransferMandateIdV1,
        /// Exact current revision observed by the grantor.
        pub expected_revision: u64,
    }
}

impl RevokeContractAssetTransferMandateV1 {
    /// Stable wire identifier.
    pub const WIRE_ID: &'static str = "iroha.contract_asset_transfer_mandate.revoke.v1";

    /// Construct a compare-and-set revocation.
    #[must_use]
    pub const fn new(
        mandate_id: crate::contract_asset_transfer_mandate::ContractAssetTransferMandateIdV1,
        expected_revision: u64,
    ) -> Self {
        Self {
            mandate_id,
            expected_revision,
        }
    }
}

impl crate::seal::Instruction for RevokeContractAssetTransferMandateV1 {}

isi! {
    /// Atomically transfer funds and consume one revision of a contract mandate.
    ///
    /// Core accepts this instruction only inside the exact deployed contract
    /// frame committed by the mandate. The dedicated IVM syscall is the public
    /// construction path; a top-level transaction carrying this instruction is
    /// rejected before execution.
    #[cfg_attr(
        feature = "json",
        derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)
    )]
    #[norito(decode_from_slice)]
    pub struct ExecuteContractAssetTransferMandateV1 {
        /// Mandate to consume.
        pub mandate_id:
            crate::contract_asset_transfer_mandate::ContractAssetTransferMandateIdV1,
        /// Exact source repeated to prevent any contract-side rebinding.
        pub source: crate::asset::AssetId,
        /// Exact destination selected from the grantor's allowlist.
        pub destination: crate::account::AccountId,
        /// Exact transfer amount for this execution.
        pub amount: iroha_primitives::numeric::Quantity,
        /// Canonical digest of the evidence authorizing this exact execution.
        pub evidence_digest: iroha_crypto::Hash,
        /// Exact current mandate revision.
        pub expected_revision: u64,
    }
}

impl ExecuteContractAssetTransferMandateV1 {
    /// Stable wire identifier.
    pub const WIRE_ID: &'static str = "iroha.contract_asset_transfer_mandate.execute.v1";

    /// Construct an exact compare-and-set execution.
    #[must_use]
    pub fn new(
        mandate_id: crate::contract_asset_transfer_mandate::ContractAssetTransferMandateIdV1,
        source: crate::asset::AssetId,
        destination: crate::account::AccountId,
        amount: iroha_primitives::numeric::Quantity,
        evidence_digest: iroha_crypto::Hash,
        expected_revision: u64,
    ) -> Self {
        Self {
            mandate_id,
            source,
            destination,
            amount,
            evidence_digest,
            expected_revision,
        }
    }
}

impl crate::seal::Instruction for ExecuteContractAssetTransferMandateV1 {}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use iroha_crypto::{Algorithm, Hash, KeyPair};
    use norito::core::DecodeFromSlice;

    use super::*;
    use crate::{
        asset::{AssetBalanceScope, AssetDefinitionId},
        contract_asset_transfer_mandate::ContractAssetTransferMandateIntentV1,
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
                    9,
                    DataSpaceId::UNIVERSAL,
                )
                .expect("contract address"),
                code_hash: Hash::new(b"court-code"),
                entrypoint: "execute_order".to_owned(),
            },
            allowed_destinations: BTreeSet::from([account(3)]),
            per_use_limit: Quantity::from(10_u32),
            aggregate_limit: Quantity::from(20_u32),
            initial_uses: 2,
            valid_from_ms: 1,
            expires_at_ms: 100,
            authorization_digest: Hash::new(b"authorization"),
            nonce: 1,
        }
    }

    fn assert_roundtrip<T>(value: T)
    where
        T: Clone + PartialEq + core::fmt::Debug + norito::codec::Encode,
        for<'a> T: DecodeFromSlice<'a>,
    {
        let encoded = value.encode();
        let (decoded, used) = T::decode_from_slice(&encoded).expect("decode");
        assert_eq!(used, encoded.len());
        assert_eq!(decoded, value);
    }

    #[test]
    fn mandate_instructions_roundtrip_from_slice() {
        let register = RegisterContractAssetTransferMandateV1::new(intent());
        let source = register.intent.source.clone();
        let destination = register
            .intent
            .allowed_destinations
            .iter()
            .next()
            .expect("destination")
            .clone();
        assert_roundtrip(register.clone());
        assert_roundtrip(RevokeContractAssetTransferMandateV1::new(
            register.mandate_id,
            0,
        ));
        assert_roundtrip(ExecuteContractAssetTransferMandateV1::new(
            register.mandate_id,
            source,
            destination,
            Quantity::from(5_u32),
            Hash::new(b"court-order"),
            0,
        ));
    }
}
