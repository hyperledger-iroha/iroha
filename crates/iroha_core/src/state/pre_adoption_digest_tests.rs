//! Structural source-owner DATA regressions; no actual Taira profile or execution qualification.

use super::*;
use crate::pipeline_gas_policy::RetainedStateParameters;
use iroha_config::parameters::actual::{self, NexusConsensusPolicyDigestError};

fn fee_successor(
    original: &RetainedStateParameters,
    fees: &iroha_data_model::block::consensus::RootFeePolicy,
    pool: &iroha_allocation::AllocationBudget,
) -> RetainedStateParameters {
    let parameter = iroha_data_model::parameter::Parameter::Custom(
        fees.clone().into_custom_parameter().unwrap(),
    );
    original
        .prepare_parameter(&parameter, pool)
        .unwrap()
        .into_successor(original, pool)
        .map_err(|(_, error)| error)
        .unwrap()
}

#[test]
fn ordinary_absence_keeps_exact_digest_and_historical_absence_is_typed() {
    let nexus = actual::Nexus::default();
    let ordinary = StateParameters::default();
    let (digest, recipe) =
        compute_nexus_policy_digest_and_recipe_v1(&nexus, &ordinary, None, None).unwrap();
    assert!(recipe.is_none());
    assert_eq!(
        digest,
        actual::nexus_consensus_policy_digest_with_runtime_policies(&nexus, None, None, None)
            .unwrap()
    );
    assert!(ordinary.require_crypto_policy().is_err());
    let pool = iroha_allocation::AllocationBudget::new(1 << 24);
    let (native, source) = crate::pre_adoption::fixture::owner(&pool);
    let selected =
        RetainedStateParameters::try_pre_adoption_default(&pool, &native, &source).unwrap();
    assert!(matches!(
        compute_nexus_policy_digest_and_recipe_v1(&nexus, &selected, None, None),
        Err(NexusConsensusPolicyDigestError::MissingPreAdoptionRootFees)
    ));
}

#[test]
fn frozen_recipe_and_fees_belong_to_the_same_actual_mv_version() {
    let pool = iroha_allocation::AllocationBudget::new(1 << 26);
    let profile = crate::pre_adoption::fixture::profile();
    let (native, source) = crate::pre_adoption::fixture::owner(&pool);
    let bare = RetainedStateParameters::try_pre_adoption_default(&pool, &native, &source).unwrap();
    let nexus = actual::Nexus::default();
    let fees_a = nexus.fees.clone();
    let a = fee_successor(&bare, &fees_a, &pool);
    let controls =
        mv::cell::CellInitialization::<RetainedStateParameters>::try_reserve(&pool).unwrap();
    let mut world = World::try_with_execution_budget([], [], [], &pool).unwrap();
    world.parameters = controls.initialize(a, None);
    let mut scope = crate::state::parameter_cell_block_for_testing(&world).unwrap();
    let mut fees_b = fees_a.clone();
    fees_b.base_fee = 17_u64.into();
    let b = fee_successor(scope.get(), &fees_b, &pool);
    *scope.get_mut() = b;
    let (frozen, recipe) = compute_nexus_policy_digest_and_recipe_v1(
        &nexus,
        scope.get_before_block(),
        None,
        Some([19; 32]),
    )
    .unwrap();
    let (current, _) =
        compute_nexus_policy_digest_and_recipe_v1(&nexus, scope.get(), None, Some([19; 32]))
            .unwrap();
    assert!(recipe.is_some());
    let expected = actual::pre_adoption_nexus_consensus_policy_preimage_v1(
        &nexus,
        &fees_a,
        None,
        Some([19; 32]),
        profile.recipe_ref(),
    )
    .unwrap();
    let expected_hash: [u8; 32] =
        Hash::new_from_chunks(&[b"iroha:nexus:consensus-policy:v1\0", &expected]).into();
    assert_eq!(frozen, expected_hash);
    assert_ne!(
        frozen, current,
        "latest fee version cannot replace the frozen predecessor"
    );
    assert!(
        scope
            .get_before_block()
            .pre_adoption_owner()
            .unwrap()
            .same_owner(scope.get().pre_adoption_owner().unwrap())
    );
}

#[test]
fn selected_execution_uses_the_same_funded_original_recipe() {
    let pool = iroha_allocation::AllocationBudget::new(1 << 26);
    let profile = crate::pre_adoption::fixture::profile();
    let (native, source) = crate::pre_adoption::fixture::owner(&pool);
    let bare = RetainedStateParameters::try_pre_adoption_default(&pool, &native, &source).unwrap();
    let nexus = actual::Nexus::default();
    let selected = fee_successor(&bare, &nexus.fees, &pool);
    let pipeline = actual::Pipeline::default();
    let configuration = iroha_config_base::read::ConfigReader::new()
        .without_env()
        .read_toml_with_extends(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../iroha_config/tests/fixtures/base.toml"),
        )
        .unwrap()
        .read_and_complete::<iroha_config::parameters::user::Root>()
        .unwrap()
        .parse()
        .unwrap();
    let oracle = configuration.oracle;
    let fraud = configuration.fraud_monitoring;
    let governance = configuration.gov;
    let content = configuration.content;
    let settlement = configuration.settlement;
    let zk = configuration.zk;
    let manifests = LaneManifestRegistry::from_statuses(BTreeMap::new());
    let (nexus_hash, _) = compute_nexus_policy_digest_and_recipe_v1(
        &nexus,
        &selected,
        None,
        Some(manifests.baseline_consensus_policy_digest()),
    )
    .unwrap();
    let expected = actual::pre_adoption_execution_policy_digest_v1(
        &pipeline,
        &oracle,
        &fraud,
        &governance,
        &content,
        &settlement,
        nexus_hash,
        compute_zk_consensus_policy_hash(&zk),
        profile.recipe_ref(),
    );
    assert_eq!(
        compute_execution_policy_digest_v1(
            &pipeline,
            &oracle,
            &nexus,
            &selected,
            &manifests,
            None,
            &fraud,
            &zk,
            &governance,
            &content,
            &settlement,
        )
        .unwrap(),
        expected
    );
}
