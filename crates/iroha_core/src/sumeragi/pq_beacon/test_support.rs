//! Native PQ test helpers. The two independent World and Kura instances
//! execute the same signed genesis bytes and retain separate staging areas.

use crate::{
    state::{StateReadOnly, World, WorldReadOnly},
    sumeragi::{
        epoch_beacon::producer::{NativeBeaconError, NativeBeaconProducer},
        finality::{NativeFinalityAtHeightV1, NativeFinalityCursorV1},
        test_chain::{
            CertifiedTestChain, PreparedTestChainConfig, TestChainConfig,
            prepare_configured_genesis,
        },
    },
};
use iroha_allocation::AllocationBudget;
use iroha_data_model::{
    IntoKeyValue, Registrable,
    account::{Account, AccountId},
    crypto_admission_policy::CryptoAdmissionPolicyV1,
    domain::Domain,
    sumeragi_finality::core_epoch,
};
use iroha_sumeragi::{
    api::{ApplicationControlContext, ControlWitnessContext},
    types::ControlWitness,
};
use std::{
    num::{NonZeroU16, NonZeroU64},
    time::{Duration, Instant},
};

/// Native ML-DSA committee with the first signed freeze at H2.
pub(crate) fn native_config() -> (TestChainConfig, CryptoAdmissionPolicyV1) {
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::{
        asset::{AssetBalancePolicy, AssetDefinition},
        isi::Register,
        parameter::{
            Parameter,
            system::{SumeragiConsensusMode, SumeragiNposParameters, SumeragiParameter},
        },
        sumeragi_finality::{pq_beacon::fixture, pq_beacon_parameter_v1},
    };
    use iroha_primitives::numeric::NumericSpec;

    let mut config = TestChainConfig::new(World::new(), 1_000);
    let key = KeyPair::from_seed(vec![0x51; 32], Algorithm::MlDsa);
    config.genesis_key = key;
    config.validator_keys = Some(fixture::validators());
    config.consensus_mode = SumeragiConsensusMode::Npos;
    let policy = SumeragiNposParameters {
        epoch_length_blocks: NonZeroU64::new(4).unwrap(),
        max_validators: 4,
        finality_margin_blocks: 1,
        evidence_horizon_blocks: 4,
        activation_lag_blocks: 1,
        slashing_delay_blocks: 4,
        ..Default::default()
    };
    config.genesis_instructions.push(
        Register::asset_definition(AssetDefinition::new(
            policy.xor_asset_definition_id.clone(),
            "Network XOR",
            NumericSpec::fractional(9),
            AssetBalancePolicy::Global,
            None,
        ))
        .into(),
    );
    config.genesis_parameters.extend([
        Parameter::Sumeragi(SumeragiParameter::EpochLengthBlocks(
            policy.epoch_length_blocks,
        )),
        Parameter::Custom(policy.into_custom_parameter()),
        Parameter::Custom(pq_beacon_parameter_v1()),
    ]);
    let crypto = CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519, Algorithm::MlDsa]).unwrap();
    (config, crypto)
}

/// Apply one authored signed genesis to two separately initialized Worlds.
/// Supply the same original application rows in each World. Deployment,
/// clock and genesis bootstrap are repeated before either chain commits H2.
pub(crate) fn replicas(
    config: TestChainConfig,
    policy: CryptoAdmissionPolicyV1,
    mut world: World,
) -> (CertifiedTestChain, CertifiedTestChain) {
    // The fixture's optional Nexus/ZK authoring path generates fresh genesis
    // signatures. These tests exercise the exact original global root.
    assert!(config.nexus.is_none() && config.zk.is_none());
    let key = config.genesis_key.clone();
    let mode = config.consensus_mode;
    let time_ms = config.genesis_time_ms;
    let clock_in_genesis = config.clock_bootstrap_in_genesis;
    let pipeline = config.pipeline.clone();
    let fraud_monitoring = config.fraud_monitoring.clone();
    let governance = config.governance.clone();
    let crypto = config.crypto.clone();
    let lane_manifests = config.lane_manifests.clone();
    let prepared = CertifiedTestChain::prepare_with_crypto_policy(config, policy).unwrap();

    // Match the test chain's ordinary account and domain bootstrap, without
    // replacing any application-owned rows or copying an executed World.
    let genesis_account = AccountId::new(key.public_key().clone());
    let id = iroha_genesis::GENESIS_DOMAIN_ID.clone();
    if world.domains.view().get(&id).is_none() {
        world.insert_domain_for_testing(id.clone(), Domain::new(id).build(&genesis_account));
    }
    let clock_account = AccountId::new(prepared.clock.public_key().clone());
    for account in [&genesis_account, &clock_account] {
        if clock_in_genesis && account == &clock_account {
            continue;
        }
        if world.accounts.view().get(account).is_none() {
            let (id, value) = Account::new(account.clone())
                .build(account)
                .into_key_value();
            world.accounts.insert(id, value);
        }
    }
    let chain = CertifiedTestChain::from_prepared(PreparedTestChainConfig {
        genesis: prepared.genesis.clone(),
        manifest: prepared.manifest.clone(),
        validator_keys: prepared.validator_keys.clone(),
        clock: prepared.clock.clone(),
        lane_blocks: prepared.lane_blocks.clone(),
        state: prepared.state,
        kura: prepared.kura,
    })
    .unwrap();
    let (original, manifest, state, kura) = prepare_configured_genesis(
        world,
        prepared.manifest.chain_id(),
        &key,
        chain.validators(),
        prepared.genesis.block().clone(),
        prepared.manifest.clone(),
        mode,
        time_ms,
        &pipeline,
        &fraud_monitoring,
        None,
        None,
        governance.as_ref(),
        crypto.as_ref(),
        lane_manifests.as_ref(),
    )
    .unwrap();
    assert_eq!(
        original.encode_wire().unwrap(),
        prepared.genesis.canonical_wire()
    );
    let replay = CertifiedTestChain::from_prepared(PreparedTestChainConfig {
        genesis: prepared.genesis,
        manifest,
        state,
        kura,
        validator_keys: prepared.validator_keys,
        clock: prepared.clock,
        lane_blocks: prepared.lane_blocks,
    })
    .unwrap();
    (chain, replay)
}

/// Drive the ordinary producer from the latest applied tip and current staging.
pub(crate) fn control(
    chain: &CertifiedTestChain,
    producer: &mut NativeBeaconProducer,
) -> Result<ControlWitness, NativeBeaconError> {
    let state = chain.state();
    let view = state.view();
    let tip = view.native_execution_tip().unwrap();
    let height = tip.height() + 1;
    let current = &view
        .world()
        .consensus_schedule()
        .ready(height)
        .unwrap()
        .epoch;
    let epoch = core_epoch(current).unwrap().id;
    let context = ApplicationControlContext {
        instance: chain.instance(),
        epoch,
        height,
        parent_hash: tip.core_hash(),
        parent_result: tip.result(),
    };
    producer.observe_staging(state, &view, &context, state.state_view_generation());
    assert!(
        producer
            .drive(&view, &context, (tip.height(), tip.core_hash()))?
            .is_none()
    );
    producer.build(&ControlWitnessContext {
        height,
        epoch,
        view: 0,
        parent_hash: tip.core_hash(),
        parent_result: tip.result(),
    })
}

/// Authenticate a non-genesis tip from the original Kura through the native cursor.
pub(crate) fn receipt(chain: &CertifiedTestChain) -> NativeFinalityAtHeightV1 {
    NativeFinalityCursorV1::new(chain.root_scope())
        .advance_to_height(
            &chain.state().view(),
            NonZeroU64::new(chain.height()).unwrap(),
            &AllocationBudget::new(2 * 1024 * 1024 * 1024),
            Instant::now() + Duration::from_secs(90),
            NonZeroU16::new(64).unwrap(),
        )
        .unwrap()
        .unwrap()
}
