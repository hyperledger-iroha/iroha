//! Retained contract fixture for direct permission grant and revoke vectors.
use super::*;
use iroha_core::smartcontracts::Execute;
use iroha_data_model::{
    NetworkId,
    isi::smart_contract_code::{
        AcceptContractOwnership, DeactivateContractInstance, OfferContractOwnership,
    },
    smart_contract::{
        ContractAddress, ContractArtifactId, ContractLifecycleOwnerV1, manifest::ContractManifest,
    },
};
use iroha_executor_data_model::permission::smart_contract::CanUseContractPermission;
use iroha_model_base::topology::DataSpaceId;

/// Stable, distinct canonical identifiers for the addresses in the model. The executor looks up
/// the committed binding by this address and derives its subject from the address itself.
fn address(n: u64) -> ContractAddress {
    let namespace = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
        Hash::new(b"conformance contract address namespace"),
    ));
    ContractAddress::derive(&namespace, &account(1), n, DataSpaceId::UNIVERSAL)
        .expect("fixture contract address")
}

pub(super) fn subject() -> AccountId {
    address(1).subject_id()
}

pub(super) fn token(scope: &[u64]) -> Permission {
    if scope.is_empty() {
        return Permission::new("CanUseContractPermission".into(), Json::new(()));
    }
    let [contract, declaration] = scope else {
        panic!("contract token scope")
    };
    let name = match declaration {
        1 => "write",
        2 => "ChainAdmin",
        3 => "unknown",
        other => panic!("unmapped declaration {other}"),
    };
    CanUseContractPermission {
        contract: address(*contract),
        permission: name.parse().expect("declaration name"),
    }
    .into()
}

fn manifest() -> &'static ContractManifest {
    static MANIFEST: std::sync::OnceLock<ContractManifest> = std::sync::OnceLock::new();
    MANIFEST.get_or_init(|| {
        let (_, manifest) = kotodama_lang::compiler::Compiler::new()
            .compile_source_with_manifest(
                r#"seiyaku PermissionFixture {
                permission write;
                import permission "CanSetParameters" as ChainAdmin;
                kotoage fn update() authorize(write) {}
            }"#,
            )
            .expect("compile instance and chain declarations");
        manifest
    })
}

pub(super) fn seed(stx: &mut StateTransaction<'_, '_>, setup: &Value) {
    let Some(fixture) = field(setup, "contract").as_str() else {
        return;
    };
    let addr = address(1);
    let owner = account(1);
    if fixture == "unactivated" {
        stx.world
            .bind_inactive_contract_subject_for_testing(addr, owner);
        return;
    }
    assert!(matches!(fixture, "active" | "no_manifest" | "suspended"));
    let manifest = manifest();
    let hash = manifest.code_hash.expect("compiled code hash");
    stx.world
        .bind_active_contract_subject_for_testing(addr.clone(), hash);
    OfferContractOwnership {
        contract_address: addr.clone(),
        expected_revision: 1,
        new_owner: ContractLifecycleOwnerV1::Account(owner.clone()),
    }
    .execute(&addr.subject_id(), stx)
    .expect("offer to the model owner");
    AcceptContractOwnership {
        contract_address: addr.clone(),
        expected_revision: 2,
    }
    .execute(&owner, stx)
    .expect("accept model ownership");
    if fixture != "no_manifest" {
        stx.world.contract_manifests_mut_for_testing().insert(
            ContractArtifactId::for_address(&addr, hash).expect("contract artifact id"),
            manifest.clone(),
        );
    }
    if fixture == "suspended" {
        DeactivateContractInstance {
            contract_address: addr,
            expected_revision: 3,
            reason: None,
        }
        .execute(&owner, stx)
        .expect("suspend and retain the catalog");
    }
    // Genesis installs the role before the retained catalog exists. Add its scoped
    // permission here so the instruction under test sees the complete fixture.
    for spec in items(setup, "roles") {
        for granted in items(spec, "permissions")
            .iter()
            .filter(|p| text(p, "permission") == "CanUseContractPermission")
        {
            Grant::role_permission(permission(granted), role(number(spec, "id")))
                .execute(&owner, stx)
                .expect("seed scoped role token");
        }
    }
}
