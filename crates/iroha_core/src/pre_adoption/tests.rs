//! Public DATA fixtures for source consistency, finite backing and strict authored policy.

use super::*;
use crate::pipeline_gas_policy::{RetainedStateParameters, StateParameters};
use iroha_data_model::parameter::CustomParameter;
use iroha_primitives::json::Json;

#[test]
fn selected_source_requires_one_coherent_raw_and_typed_profile() {
    let _scope = iroha_data_model::account::address::ChainDiscriminantGuard::enter(369);
    let profile = fixture::profile();
    require_profile_consistency(&profile).unwrap();
    let original = profile_identity(&profile).unwrap();
    let mut changed = profile.clone();
    changed.crypto.allowed_curve_ids.push(3);
    assert!(require_profile_consistency(&changed).is_err());
    assert_ne!(profile_identity(&changed).unwrap(), original);
    let mut changed = profile.clone();
    changed.staking.policy.unbonding_delay_ms += 1;
    assert!(require_profile_consistency(&changed).is_err());
    assert_ne!(profile_identity(&changed).unwrap(), original);
    let mut changed = profile;
    changed.staking.stake_escrow_account_id = "not an account".into();
    assert!(require_profile_consistency(&changed).is_err());
}

#[test]
fn funded_source_refuses_foreign_network_pool_and_policy_substitution() {
    let profile = fixture::profile();
    let (source, native_source) = fixture::source(&profile);
    let crypto = json::to_json(&profile.crypto.policy).unwrap();
    let staking = json::to_json(&profile.staking.policy).unwrap();
    let pool = AllocationBudget::new(1 << 22);
    let other = AllocationBudget::new(1 << 22);
    let (mut foreign_source, _) = fixture::source(&profile);
    foreign_source.0.network =
        NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(b"foreign source")));
    assert!(
        AdmittedPreAdoptionParametersV1::try_admit(
            &foreign_source,
            &native_source,
            &profile,
            &crypto,
            &staking,
            &pool
        )
        .is_err()
    );
    assert_eq!(pool.reserved_bytes(), 0);
    foreign_source.0.network = native_source.network_id();
    foreign_source.0.root_scope = SumeragiRootScope::Dataspace {
        parent_network_id: native_source.network_id(),
        dataspace_id: iroha_model_base::topology::DataSpaceId::new(17),
    };
    assert!(
        AdmittedPreAdoptionParametersV1::try_admit(
            &foreign_source,
            &native_source,
            &profile,
            &crypto,
            &staking,
            &pool
        )
        .is_err()
    );
    assert_eq!(pool.reserved_bytes(), 0);
    let changed = CryptoAdmissionPolicyV1::new(vec![
        iroha_crypto::Algorithm::Ed25519,
        iroha_crypto::Algorithm::Secp256k1,
    ])
    .unwrap();
    assert!(
        AdmittedPreAdoptionParametersV1::try_admit(
            &source,
            &native_source,
            &profile,
            &json::to_json(&changed).unwrap(),
            &staking,
            &pool
        )
        .is_err()
    );
    assert_eq!(pool.reserved_bytes(), 0);
    let owner = AdmittedPreAdoptionParametersV1::try_admit(
        &source,
        &native_source,
        &profile,
        &crypto,
        &staking,
        &pool,
    )
    .unwrap();
    assert!(owner.require_scope(&native_source, &pool).is_ok());
    let private_original = crate::sumeragi::epoch::tests::genesis_fixture_with_scope(
        iroha_data_model::parameter::system::SumeragiConsensusMode::Permissioned,
        1,
        false,
        SumeragiRootScope::Dataspace {
            parent_network_id: native_source.network_id(),
            dataspace_id: iroha_model_base::topology::DataSpaceId::new(17),
        },
    );
    let private_source = authenticated_genesis(&private_original).unwrap();
    assert!(matches!(
        owner.require_scope(&private_source, &pool),
        Err(ParameterRetentionError::ForeignPreAdoptionScope)
    ));
    assert!(matches!(
        owner.require_scope(&native_source, &other),
        Err(ParameterRetentionError::ForeignPool)
    ));
    assert!(owner.same_owner(&owner.clone()));
    let retained = owner.clone();
    drop(owner);
    assert!(pool.reserved_bytes() > 0);
    drop(retained);
    assert_eq!(pool.reserved_bytes(), 0);
}
#[test]
fn source_refusal_refunds_shell_and_preserves_original_decoder_attempt() {
    use norito::core::{DecodeAttemptErrorKind, DecodeBudgetContext};
    let profile = fixture::profile();
    let (source, native_source) = fixture::source(&profile);
    let crypto = json::to_json(&profile.crypto.policy).unwrap();
    let staking = json::to_json(&profile.staking.policy).unwrap();
    let pool = AllocationBudget::new(0);
    assert!(
        AdmittedPreAdoptionParametersV1::try_admit(
            &source,
            &native_source,
            &profile,
            &crypto,
            &staking,
            &pool
        )
        .is_err()
    );
    assert_eq!(pool.reserved_bytes(), 0);
    pool.set_limit_bytes(1 << 22);
    let limits = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
    let context = DecodeBudgetContext::new(limits);
    let failure = context
        .with(|| {
            crate::pipeline_gas_policy::ParameterIngressAttemptError::observe(|| {
                AdmittedPreAdoptionParametersV1::try_admit(
                    &source,
                    &native_source,
                    &profile,
                    &crypto,
                    &staking,
                    &pool,
                )
            })
        })
        .err()
        .unwrap();
    let crate::pipeline_gas_policy::ParameterIngressAttemptError::Codec(attempt) = failure else {
        panic!("original decoder refusal required")
    };
    assert_eq!(attempt.kind(), DecodeAttemptErrorKind::EnclosingLimit);
    assert!(attempt.local_refusal().is_some());
    assert!(
        crate::snapshot::TryReadError::StateParameterDecode(attempt).halts_restore(),
        "the actual observed local decoder refusal cannot select an older generation"
    );
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn ordinary_absence_stays_strict_and_source_never_fabricates_canonical_policy() {
    let pool = AllocationBudget::new(1 << 24);
    let ordinary = RetainedStateParameters::try_protocol_default(&pool).unwrap();
    assert!(ordinary.require_crypto_policy().is_err());
    assert!(ordinary.require_staking_policy().is_err());
    assert!(ordinary.pre_adoption_recipe_profile().unwrap().is_none());
    let (native_source, source) = fixture::owner(&pool);
    let selected =
        RetainedStateParameters::try_pre_adoption_default(&pool, &native_source, &source).unwrap();
    assert_eq!(selected.require_crypto_policy().unwrap(), source.crypto());
    assert_eq!(selected.require_staking_policy().unwrap(), source.staking());
    let recipe = selected.pre_adoption_recipe_profile().unwrap().unwrap();
    assert_eq!(
        recipe.crypto.default_hash,
        source.recipe_profile().unwrap().crypto.default_hash
    );
    assert!(std::ptr::eq(
        recipe.crypto.default_hash.as_ptr(),
        source
            .recipe_profile()
            .unwrap()
            .crypto
            .default_hash
            .as_ptr()
    ));
    assert_eq!(
        json::to_json(&selected).unwrap(),
        json::to_json(&ordinary).unwrap()
    );
    assert!(
        selected
            .custom()
            .get(&CryptoAdmissionPolicyV1::parameter_id())
            .is_none()
    );
    assert!(
        selected
            .custom()
            .get(&PublicLaneStakingPolicy::parameter_id())
            .is_none()
    );
    assert!(
        ordinary.require_crypto_policy().is_err(),
        "one selected owner cannot change its neighbor"
    );
}

#[test]
fn source_cannot_mask_malformed_authored_policy_or_removal_after_initialization() {
    let pool = AllocationBudget::new(1 << 24);
    let (native_source, source) = fixture::owner(&pool);
    let selected =
        RetainedStateParameters::try_pre_adoption_default(&pool, &native_source, &source).unwrap();
    let malformed = CustomParameter::new(
        CryptoAdmissionPolicyV1::parameter_id(),
        Json::new(norito::json!({"allowed_algorithms": []})),
    );
    assert!(
        selected
            .prepare_custom_parameter(&malformed, &pool)
            .is_err()
    );
    assert_eq!(selected.require_crypto_policy().unwrap(), source.crypto());
    let authored = CryptoAdmissionPolicyV1::new(vec![
        iroha_crypto::Algorithm::Ed25519,
        iroha_crypto::Algorithm::Secp256k1,
    ])
    .unwrap();
    let prepared = selected
        .prepare_parameter(&authored.clone().into_parameter().unwrap(), &pool)
        .unwrap();
    let next = prepared.into_successor(&selected, &pool).unwrap();
    assert_eq!(next.require_crypto_policy().unwrap(), &authored);
    assert!(
        next.prepare_custom_removal(&CryptoAdmissionPolicyV1::parameter_id(), &pool)
            .is_err()
    );
    assert_eq!(next.require_crypto_policy().unwrap(), &authored);
    assert_eq!(selected.require_crypto_policy().unwrap(), source.crypto());
    assert!(StateParameters::default().require_crypto_policy().is_err());
}

#[test]
fn production_admission_requires_the_maintained_native_signed_root_owner() {
    use iroha_data_model::parameter::system::SumeragiConsensusMode;
    // Reuse the maintained public deterministic source fixture. The local policy capability
    // below is structural cfg(test) DATA; this does not authenticate the Taira source/profile.
    let original = crate::sumeragi::epoch::tests::genesis_fixture(
        SumeragiConsensusMode::Permissioned,
        1,
        false,
    );
    let global = authenticated_genesis(&original).unwrap();
    let profile = fixture::profile();
    let (mut source, _native_fixture) = fixture::source(&profile);
    source.0.network = global.network_id();
    source.0.genesis = global.network_id().into_genesis_hash();
    source.0.root_scope = global.metadata().sumeragi_context.root_scope;
    let crypto = json::to_json(&profile.crypto.policy).unwrap();
    let staking = json::to_json(&profile.staking.policy).unwrap();
    let pool = AllocationBudget::new(1 << 22);
    let owner = AdmittedPreAdoptionParametersV1::try_admit(
        &source, &global, &profile, &crypto, &staking, &pool,
    )
    .unwrap();
    assert!(owner.belongs_to(&pool));
    drop(owner);
    assert_eq!(pool.reserved_bytes(), 0);
    let private_original = crate::sumeragi::epoch::tests::genesis_fixture_with_scope(
        SumeragiConsensusMode::Permissioned,
        1,
        false,
        SumeragiRootScope::Dataspace {
            parent_network_id: global.network_id(),
            dataspace_id: iroha_model_base::topology::DataSpaceId::new(17),
        },
    );
    let private = authenticated_genesis(&private_original).unwrap();
    assert!(
        AdmittedPreAdoptionParametersV1::try_admit(
            &source, &private, &profile, &crypto, &staking, &pool,
        )
        .is_err()
    );
    // Even a matching synthetic network identity cannot hide a different Native root scope.
    source.0.network = private.network_id();
    source.0.genesis = private.network_id().into_genesis_hash();
    assert!(
        AdmittedPreAdoptionParametersV1::try_admit(
            &source, &private, &profile, &crypto, &staking, &pool,
        )
        .is_err()
    );
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn original_fee_comparison_keeps_native_writer_decoder_refusal() {
    let profile = fixture::profile();
    let fees = RootFeePolicy {
        fee_asset_id: profile.staking.policy.stake_asset_id.clone(),
        fee_sink_account_id: profile.staking.policy.slash_sink_account_id.clone(),
        sponsor_vault_custody_account_id: profile.staking.policy.stake_escrow_account_id.clone(),
        successful_claim_fee_exempt_authorities: Default::default(),
        base_fee: 1_u64.into(),
        per_byte_fee: 0_u64.into(),
        per_instruction_fee: 0_u64.into(),
        per_gas_unit_fee: 1_u64.into(),
    };
    let expected = original_fee_parameter(&fees).unwrap();
    let limits = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
    let context = norito::core::DecodeBudgetContext::new(limits);
    let error = context.with(|| original_fee_parameter(&fees)).unwrap_err();
    let BlockValidationError::ExecutionDeferred(refusal) = error else {
        panic!("original local refusal must not become malformed fee policy")
    };
    assert!(refusal.decode_refusal().is_some());
    assert_eq!(original_fee_parameter(&fees).unwrap(), expected);
}

#[test]
fn exact_original_recipe_bytes_are_funded_shared_and_survive_configuration_retirement() {
    let mut profile = fixture::profile();
    profile.crypto.default_hash = "BLAKE2B-256".into();
    profile.crypto.sm2_distid_default = "exact public original 🌊".into();
    let (source, native) = fixture::source(&profile);
    let crypto = json::to_json(&profile.crypto.policy).unwrap();
    let staking = json::to_json(&profile.staking.policy).unwrap();
    let fees = RootFeePolicy {
        fee_asset_id: profile.staking.policy.stake_asset_id.clone(),
        fee_sink_account_id: profile.staking.policy.slash_sink_account_id.clone(),
        sponsor_vault_custody_account_id: profile.staking.policy.stake_escrow_account_id.clone(),
        successful_claim_fee_exempt_authorities: Default::default(),
        base_fee: 1_u64.into(),
        per_byte_fee: 0_u64.into(),
        per_instruction_fee: 0_u64.into(),
        per_gas_unit_fee: 1_u64.into(),
    };
    let nexus = actual::Nexus::default();
    let pipeline = actual::Pipeline::default();
    let original_nexus = actual::pre_adoption_nexus_consensus_policy_preimage_v1(
        &nexus,
        &fees,
        None,
        None,
        profile.recipe_ref(),
    )
    .unwrap();
    let original_amx = actual::pre_adoption_sumeragi_nexus_amx_context_preimage_v1(
        &nexus,
        &fees,
        &pipeline,
        &[],
        &[],
        profile.recipe_ref(),
    );
    // Reuse the maintained public node-configuration fixture for unrelated recipe inputs.
    // It is fixture DATA only; no live config, State, server or original source is opened.
    let configuration = iroha_config::base::read::ConfigReader::new()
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
    let original_nexus_digest: [u8; 32] =
        Hash::new_from_chunks(&[b"iroha:nexus:consensus-policy:v1\0", &original_nexus]).into();
    let original_execution = actual::pre_adoption_execution_policy_digest_v1(
        &pipeline,
        &configuration.oracle,
        &configuration.fraud_monitoring,
        &configuration.gov,
        &configuration.content,
        &configuration.settlement,
        original_nexus_digest,
        [0x22; 32],
        profile.recipe_ref(),
    );
    let pool = AllocationBudget::new(1 << 22);
    let owner = AdmittedPreAdoptionParametersV1::try_admit(
        &source, &native, &profile, &crypto, &staking, &pool,
    )
    .unwrap();
    let charged = pool.reserved_bytes();
    let retained = owner.clone();
    assert_eq!(
        pool.reserved_bytes(),
        charged,
        "sharing makes no replacement allocation or pool"
    );
    drop(owner);
    drop(profile);
    let _other_rendering_scope =
        iroha_data_model::account::address::ChainDiscriminantGuard::enter(0);
    let view = retained.recipe_profile().unwrap();
    assert_eq!(view.crypto.default_hash, "BLAKE2B-256");
    assert_eq!(view.crypto.sm2_distid_default, "exact public original 🌊");
    assert!(view.staking.stake_escrow_account_id.starts_with("testu"));
    assert_eq!(
        actual::pre_adoption_nexus_consensus_policy_preimage_v1(&nexus, &fees, None, None, view)
            .unwrap(),
        original_nexus
    );
    assert_eq!(
        actual::pre_adoption_sumeragi_nexus_amx_context_preimage_v1(
            &nexus,
            &fees,
            &pipeline,
            &[],
            &[],
            view
        ),
        original_amx
    );
    let retained_nexus =
        actual::pre_adoption_nexus_consensus_policy_preimage_v1(&nexus, &fees, None, None, view)
            .unwrap();
    let retained_nexus_digest: [u8; 32] =
        Hash::new_from_chunks(&[b"iroha:nexus:consensus-policy:v1\0", &retained_nexus]).into();
    assert_eq!(
        actual::pre_adoption_execution_policy_digest_v1(
            &pipeline,
            &configuration.oracle,
            &configuration.fraud_monitoring,
            &configuration.gov,
            &configuration.content,
            &configuration.settlement,
            retained_nexus_digest,
            [0x22; 32],
            view,
        ),
        original_execution,
        "execution recipe remains exact after source configuration retires"
    );
    assert!(retained.belongs_to(&pool));
    drop(retained);
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn exact_original_recipe_buffer_refusal_refunds_and_changed_raw_terms_cannot_rebind() {
    let profile = fixture::profile();
    let (source, native) = fixture::source(&profile);
    let crypto = json::to_json(&profile.crypto.policy).unwrap();
    let staking = json::to_json(&profile.staking.policy).unwrap();
    let measured = AllocationBudget::new(1 << 22);
    let owner = AdmittedPreAdoptionParametersV1::try_admit(
        &source, &native, &profile, &crypto, &staking, &measured,
    )
    .unwrap();
    let peak = measured.peak_reserved_bytes();
    drop(owner);
    assert_eq!(measured.reserved_bytes(), 0);
    let pool = AllocationBudget::new(peak - 1);
    assert!(
        AdmittedPreAdoptionParametersV1::try_admit(
            &source, &native, &profile, &crypto, &staking, &pool
        )
        .is_err()
    );
    assert_eq!(pool.reserved_bytes(), 0);
    pool.set_limit_bytes(peak);
    let mut substituted = profile.clone();
    substituted.crypto.sm2_distid_default.push('X');
    assert!(
        AdmittedPreAdoptionParametersV1::try_admit(
            &source,
            &native,
            &substituted,
            &crypto,
            &staking,
            &pool
        )
        .is_err()
    );
    assert_eq!(pool.reserved_bytes(), 0);
    drop(
        AdmittedPreAdoptionParametersV1::try_admit(
            &source, &native, &profile, &crypto, &staking, &pool,
        )
        .unwrap(),
    );
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn raw_recipe_backing_has_its_own_exact_refusal_boundary_and_full_refund() {
    use iroha_allocation::ChargedBufferError;
    let profile = fixture::profile();
    let (source, native) = fixture::source(&profile);
    let raw_bytes = profile.crypto.default_hash.len()
        + profile.crypto.sm2_distid_default.len()
        + profile.staking.stake_asset_id.len()
        + profile.staking.stake_escrow_account_id.len()
        + profile.staking.slash_sink_account_id.len()
        + profile.crypto.allowed_curve_ids.len();
    let shell_bytes = ChargedShared::<PreAdoptionGraph>::allocation_layout().size();
    let pool = AllocationBudget::new(shell_bytes + raw_bytes - 1);
    let result = AdmittedPreAdoptionParametersV1::try_admit(
        &source,
        &native,
        &profile,
        "intentionally not JSON",
        "also not JSON",
        &pool,
    );
    let Err(ParameterIngressError::Allocation(ChargedBufferError::Admission(
        AllocationRefusal::Capacity {
            requested_bytes,
            reserved_bytes,
            limit_bytes,
            ..
        },
    ))) = result
    else {
        panic!("raw original buffer must refuse before either invalid policy decoder")
    };
    assert_eq!(requested_bytes, raw_bytes);
    assert_eq!(reserved_bytes, shell_bytes);
    assert_eq!(limit_bytes, shell_bytes + raw_bytes - 1);
    assert_eq!(
        pool.reserved_bytes(),
        0,
        "raw buffer refusal refunds the already allocated original shell"
    );
    let raw_pool = AllocationBudget::new(raw_bytes);
    let original = RetainedRecipeOriginals::try_retain(&profile, &raw_pool).unwrap();
    assert_eq!(original.bytes.as_slice().len(), raw_bytes);
    assert_eq!(raw_pool.reserved_bytes(), raw_bytes);
    assert_eq!(
        original.original_text(0).unwrap(),
        profile.crypto.default_hash
    );
    drop(original);
    assert_eq!(raw_pool.reserved_bytes(), 0);
}

#[test]
fn selected_inspection_and_snapshot_context_keep_exact_source_profile_and_pool() {
    let profile = fixture::profile();
    let (original, source, native) = fixture::source_with_original(&profile);
    let calls = std::cell::Cell::new(0);
    source
        .with_crypto_policy(&profile, |policy| {
            calls.set(calls.get() + 1);
            assert_eq!(policy, &profile.crypto.policy);
        })
        .unwrap();
    let mut changed = profile.clone();
    changed.crypto.sm2_distid_default.push('x');
    assert!(
        source
            .with_crypto_policy(&changed, |_| calls.set(calls.get() + 1))
            .is_err()
    );
    assert_eq!(calls.get(), 1);
    let pool = AllocationBudget::new(1 << 24);
    let crypto = json::to_json(&profile.crypto.policy).unwrap();
    let staking = json::to_json(&profile.staking.policy).unwrap();
    let context = source
        .snapshot_context(&original, &native, &profile, &crypto, &staking, &pool)
        .unwrap();
    assert_eq!(context.network_id(), native.network_id());
    context.require_destination(&pool).unwrap();
    let foreign_pool = AllocationBudget::new(1 << 24);
    assert!(matches!(
        context.require_destination(&foreign_pool),
        Err(ParameterRetentionError::ForeignPool)
    ));
    let selected =
        RetainedStateParameters::try_pre_adoption_default(&pool, &native, context.parts().1)
            .unwrap();
    let restored_context = PreAdoptionSnapshotContextV1::from_retained(&native, &selected, &pool)
        .unwrap()
        .unwrap();
    assert!(context.owner.same_owner(&restored_context.owner));
    assert!(
        source
            .snapshot_context(&original, &native, &changed, &crypto, &staking, &pool)
            .is_err()
    );
    drop(restored_context);
    drop(selected);
    drop(context);
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn recipe_borrow_invariant_is_distinct_from_pool_or_decoder_failure() {
    let pool = AllocationBudget::new(1 << 20);
    let profile = fixture::profile();
    let mut originals = RetainedRecipeOriginals::try_retain(&profile, &pool).unwrap();
    originals.spans[0].end = usize::MAX;
    assert_eq!(
        originals.original_text(0).unwrap_err(),
        PreAdoptionRecipeInvariant
    );
    assert_eq!(
        originals.original_bytes(99).unwrap_err(),
        PreAdoptionRecipeInvariant
    );
    drop(originals);
    assert_eq!(pool.reserved_bytes(), 0);
}
