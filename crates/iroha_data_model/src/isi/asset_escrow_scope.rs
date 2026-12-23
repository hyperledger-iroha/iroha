//! One-use, exact-owner initialization of native escrow completeness.
use super::*;
use crate::nexus::AxtAssetIncarnationV1;
isi! {
    /// Derive a scope from canonical escrow rows; callers cannot supply a count.
    #[derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)]
    #[norito_schema(name = "iroha_data_model::isi::asset_escrow_scope::InitializeAssetEscrowReadScopeV1")]
    pub struct InitializeAssetEscrowReadScopeV1 {
        /// Exact definition whose current owner authorizes initialization.
        pub asset_definition_id: AssetDefinitionId,
        /// Exact live native incarnation, obtained from authenticated evidence.
        pub expected_incarnation: AxtAssetIncarnationV1,
        /// Must be zero and the native scope must be absent.
        pub expected_revision: u64,
    }
}
impl InitializeAssetEscrowReadScopeV1 {
    /// Stable first-release instruction identity.
    pub const WIRE_ID: &'static str = "iroha.asset.escrow.read_scope.initialize.v1";
}
impl crate::seal::Instruction for InitializeAssetEscrowReadScopeV1 {}
super::impl_aos_decode_from_slice!(InitializeAssetEscrowReadScopeV1 {
    asset_definition_id: AssetDefinitionId,
    expected_incarnation: AxtAssetIncarnationV1,
    expected_revision: u64,
});
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn escrow_scope_initialization_has_exact_registry_and_slice_identity() {
        let value = InitializeAssetEscrowReadScopeV1 {
            asset_definition_id: "61CtjvNd9T3THAR65GsMVHr82Bjc".parse().unwrap(),
            expected_incarnation: AxtAssetIncarnationV1::try_from_bytes(
                *iroha_crypto::Hash::new("scope").as_ref(),
            )
            .unwrap(),
            expected_revision: 0,
        };
        crate::isi::test_support::assert_slice_roundtrip(value.clone());
        crate::isi::test_support::assert_registry_decodes(
            &crate::isi::registry::default(),
            InitializeAssetEscrowReadScopeV1::WIRE_ID,
            value,
        );
    }
}
