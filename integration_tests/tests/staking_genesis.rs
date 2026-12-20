//! Verify the signed staking policy, funded validator registrations and election
//! schedule of a deterministic four-validator genesis without starting daemons.
use std::{num::NonZeroU64, time::Duration};

use eyre::{Result, eyre};
use iroha_config::parameters::defaults;
use iroha_core::state::derive_committee_key_id;
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    asset::AssetDefinitionId,
    block::consensus::PublicLaneStakingPolicy,
    isi::{
        Grant,
        consensus_keys::RegisterConsensusKey,
        staking::{ActivatePublicLaneValidator, RegisterPublicLaneValidator},
    },
    parameter::{Parameters, SumeragiParameter, system::SumeragiNposParameters},
    prelude::*,
};
use iroha_executor_data_model::permission::peer::CanManagePeers;
use iroha_genesis::GenesisTopologyEntry;
use iroha_model_base::{domain::DomainId, metadata::Metadata, peer::PeerId, topology::LaneId};
use iroha_test_network::{
    NetworkBuilder, genesis_participant_committee_key_instructions, init_instruction_registry,
    unexecuted_genesis_factory_with_post_topology,
};

const VALIDATOR_COUNT: usize = 4;
const FIXTURE_EPOCH_LENGTH_BLOCKS: u64 = 8;
const NETWORK_SEED: &str = "integration-tests-staking-genesis";
const XOR_ASSET_DEFINITION_ID: &str = "6TEAJqbb8oEPmLncoNiMRbLEK6tw";

fn validator_keypair(index: usize) -> KeyPair {
    KeyPair::try_from_seed(
        format!("{NETWORK_SEED}-peer-{index}").into_bytes(),
        Algorithm::Ed25519,
    )
    .expect("derive deterministic staking validator signer")
}

fn staking_custody_account() -> AccountId {
    AccountId::new(
        KeyPair::try_from_seed(
            format!("{NETWORK_SEED}-staking-custody").into_bytes(),
            Algorithm::Ed25519,
        )
        .expect("derive fixture custody identity")
        .public_key()
        .clone(),
    )
}

fn stake_asset_definition_id() -> AssetDefinitionId {
    let definition: AssetDefinitionId = XOR_ASSET_DEFINITION_ID
        .parse()
        .expect("canonical network XOR asset");
    assert_eq!(
        definition,
        defaults::nexus::fees::fee_asset_id()
            .parse()
            .expect("canonical Nexus fee XOR asset"),
        "genesis staking and fees must use one real XOR definition"
    );
    assert_eq!(definition.to_string(), XOR_ASSET_DEFINITION_ID);
    definition
}

fn genesis_staking_policy() -> PublicLaneStakingPolicy {
    let custody = staking_custody_account();
    iroha_genesis::default_staking_policy(stake_asset_definition_id(), custody.clone(), custody)
}

#[test]
fn staking_and_fees_use_the_network_xor() {
    assert_eq!(
        stake_asset_definition_id(),
        SumeragiNposParameters::default().xor_asset_definition_id
    );
}

fn custom_genesis_post_topology(
    topology: &[PeerId],
    topology_entries: &[GenesisTopologyEntry],
) -> Vec<Vec<InstructionBox>> {
    assert_eq!(
        topology.len(),
        VALIDATOR_COUNT,
        "custom genesis requires exactly four BLS validator peers"
    );
    assert_eq!(
        topology_entries.len(),
        topology.len(),
        "every genesis peer needs a proof-of-possession entry"
    );
    let stake_asset_id = stake_asset_definition_id();
    let stake = SumeragiNposParameters::default().min_self_bond().clone();
    let two_stakes = stake
        .checked_add(&stake)
        .expect("two validator self-stakes must be representable");
    let mut fees = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
    fees.fee_asset_id = stake_asset_id.clone();
    fees.fee_sink_account_id = staking_custody_account();
    fees.base_fee = 0_u32.into();
    fees.per_byte_fee = 0_u32.into();
    fees.per_instruction_fee = 0_u32.into();
    fees.per_gas_unit_fee = 0_u32.into();
    let mut bootstrap: Vec<InstructionBox> = vec![
        SetParameter::new(Parameter::Custom(
            fees.into_custom_parameter()
                .expect("canonical original fee policy"),
        ))
        .into(),
        Register::account(Account::new(staking_custody_account())).into(),
        Register::domain(Domain::new(
            DomainId::try_new("universal", "universal").expect("XOR domain"),
        ))
        .into(),
        Register::asset_definition(AssetDefinition::new(
            stake_asset_id.clone(),
            "XOR".to_owned(),
            iroha_primitives::numeric::NumericSpec::fractional(9),
            iroha_data_model::asset::AssetBalancePolicy::Global,
            None,
        ))
        .into(),
    ];
    let mut default_lane_validators: Vec<InstructionBox> = Vec::with_capacity(VALIDATOR_COUNT * 2);
    bootstrap.extend(genesis_participant_committee_key_instructions(
        topology_entries,
        topology,
    ));
    for (index, peer_id) in topology.iter().enumerate() {
        let validator = AccountId::new(validator_keypair(index).public_key().clone());
        bootstrap.push(Register::account(Account::new(validator.clone())).into());
        bootstrap.push(
            Mint::asset_quantity(
                two_stakes.clone(),
                AssetId::new(stake_asset_id.clone(), validator.clone()),
            )
            .into(),
        );
        bootstrap.push(Grant::account_permission(CanManagePeers, validator.clone()).into());
        default_lane_validators.push(
            RegisterPublicLaneValidator::new(
                LaneId::SINGLE,
                validator.clone(),
                peer_id.clone(),
                validator.clone(),
                stake.clone(),
                Metadata::default(),
                iroha_data_model::nexus::PublicLaneMonetaryPlanV1::genesis_registration(
                    AssetId::new(stake_asset_id.clone(), validator.clone()),
                    AssetId::new(stake_asset_id.clone(), staking_custody_account()),
                    stake.clone(),
                ),
            )
            .into(),
        );
        default_lane_validators
            .push(ActivatePublicLaneValidator::new(LaneId::SINGLE, validator).into());
    }
    for instruction in &default_lane_validators {
        if let Some(registration) = instruction
            .as_any()
            .downcast_ref::<RegisterPublicLaneValidator>()
        {
            assert_eq!(
                registration.monetary_plan,
                iroha_data_model::nexus::PublicLaneMonetaryPlanV1::genesis_registration(
                    AssetId::new(
                        stake_asset_definition_id(),
                        registration.stake_account.clone()
                    ),
                    AssetId::new(stake_asset_definition_id(), staking_custody_account()),
                    registration.initial_stake.clone(),
                ),
                "fixture registration must agree with its explicitly authored staking policy"
            );
        }
    }
    vec![bootstrap, default_lane_validators]
}

fn staking_genesis_builder() -> Result<NetworkBuilder> {
    init_instruction_registry();
    let npos = SumeragiNposParameters {
        xor_asset_definition_id: stake_asset_definition_id(),
        max_validators: u32::try_from(VALIDATOR_COUNT)?,
        epoch_length_blocks: NonZeroU64::new(FIXTURE_EPOCH_LENGTH_BLOCKS)
            .expect("non-zero fixture epoch"),
        finality_margin_blocks: 2,
        evidence_horizon_blocks: 16,
        slashing_delay_blocks: 8,
        ..Default::default()
    };
    npos.validate()
        .map_err(|error| eyre!("invalid four-validator NPoS fixture parameters: {error}"))?;
    let builder = NetworkBuilder::new()
        .with_peers(VALIDATOR_COUNT)
        .with_base_seed(NETWORK_SEED)
        .with_auto_populated_trusted_peers()
        .with_npos_consensus()
        .without_npos_genesis_bootstrap()
        .with_genesis_block(|topology, topology_entries| {
            unexecuted_genesis_factory_with_post_topology(
                Vec::new(),
                custom_genesis_post_topology(topology.as_ref(), &topology_entries),
                topology,
                topology_entries,
                genesis_staking_policy(),
            )
        })
        .with_genesis_instruction(SetParameter::new(Parameter::Sumeragi(
            SumeragiParameter::EpochLengthBlocks(npos.epoch_length_blocks),
        )))
        .with_genesis_instruction(SetParameter::new(Parameter::Custom(
            npos.into_custom_parameter(),
        )))
        .with_block_cadence(Duration::from_secs(1));
    Ok(builder)
}

#[test]
fn genesis_commits_the_registration_epoch() -> Result<()> {
    let network = staking_genesis_builder()?.build();
    let mut parameters = Parameters::default();
    for transaction in network.genesis().0.external_transactions() {
        for instruction in transaction.instructions().explicit_instructions() {
            if let Some(parameter) = instruction.as_any().downcast_ref::<SetParameter>() {
                parameters.set_parameter(parameter.inner().clone());
            }
        }
    }
    let npos = parameters
        .custom()
        .get(&SumeragiNposParameters::parameter_id())
        .map(SumeragiNposParameters::from_custom_parameter)
        .transpose()?
        .flatten()
        .ok_or_else(|| eyre!("missing NPoS election schedule"))?;
    assert_eq!(npos.epoch_length_blocks.get(), FIXTURE_EPOCH_LENGTH_BLOCKS);
    assert_eq!(
        parameters.sumeragi().epoch_length_blocks,
        npos.epoch_length_blocks
    );
    Ok(())
}

#[test]
fn genesis_staking_plans_bind_funded_validators_to_signed_custody() {
    init_instruction_registry();
    let entries = (0..4)
        .map(|index| {
            let key = iroha_crypto::KeyPair::try_from_seed(
                vec![index + 1; 32],
                iroha_crypto::Algorithm::BlsNormal,
            )
            .expect("deterministic genesis staking validator");
            GenesisTopologyEntry::new(
                PeerId::new(key.public_key().clone()),
                iroha_crypto::bls_normal_pop_prove(key.private_key())
                    .expect("deterministic genesis staking validator PoP"),
            )
        })
        .collect::<Vec<_>>();
    let topology = entries
        .iter()
        .map(|entry| entry.peer.clone())
        .collect::<Vec<_>>();
    let transactions = custom_genesis_post_topology(&topology, &entries);
    let staking_policy = genesis_staking_policy();
    let genesis = unexecuted_genesis_factory_with_post_topology(
        Vec::new(),
        transactions.clone(),
        topology.iter().cloned().collect(),
        entries,
        staking_policy.clone(),
    );
    iroha_data_model::sumeragi_finality::authenticated_genesis(&genesis.0)
        .expect("the original genesis authenticates its exact fixture instructions");
    let mut signed_staking_policies = Vec::new();
    for transaction in genesis.0.external_transactions() {
        for instruction in transaction.instructions().explicit_instructions() {
            let Some(parameter) = instruction.as_any().downcast_ref::<SetParameter>() else {
                continue;
            };
            let Parameter::Custom(custom) = parameter.inner() else {
                continue;
            };
            if custom.id() == &PublicLaneStakingPolicy::parameter_id() {
                signed_staking_policies.push(
                    PublicLaneStakingPolicy::from_custom_parameter(custom)
                        .expect("canonical signed fixture staking policy"),
                );
            }
        }
    }
    assert_eq!(
        signed_staking_policies,
        vec![staking_policy],
        "the original genesis must contain exactly the fixture's authored staking policy"
    );
    let fees = iroha_genesis::signed_genesis_root_fee_policy(&genesis.0)
        .expect("the original genesis contains one authenticated fee policy");
    assert_eq!(fees.fee_asset_id, stake_asset_definition_id());
    assert_eq!(fees.fee_sink_account_id, staking_custody_account());
    for rate in [
        fees.base_fee,
        fees.per_byte_fee,
        fees.per_instruction_fee,
        fees.per_gas_unit_fee,
    ] {
        assert!(rate.is_zero(), "fixture transaction fee rates remain zero");
    }
    let committee_registrations = transactions
        .iter()
        .flatten()
        .filter_map(|instruction| instruction.as_any().downcast_ref::<RegisterConsensusKey>())
        .collect::<Vec<_>>();
    assert_eq!(committee_registrations.len(), VALIDATOR_COUNT);
    for (registration, peer) in committee_registrations.iter().zip(&topology) {
        assert_eq!(registration.id, derive_committee_key_id(peer.public_key()));
        assert_eq!(registration.record.public_key, peer.public_key().clone());
    }
    let registrations = transactions
        .iter()
        .flatten()
        .filter_map(|instruction| {
            instruction
                .as_any()
                .downcast_ref::<RegisterPublicLaneValidator>()
        })
        .collect::<Vec<_>>();
    assert_eq!(registrations.len(), 4);
    for registration in registrations {
        assert_eq!(
            registration.monetary_plan.network_scope,
            iroha_data_model::nexus::PublicLaneMonetaryScopeV1::Genesis
        );
        assert_eq!(registration.monetary_plan.valid_until_height, 1);
        assert_eq!(
            registration.monetary_plan.source_asset,
            iroha_data_model::asset::AssetId::new(
                stake_asset_definition_id(),
                registration.validator.clone()
            )
        );
        assert_eq!(
            registration.monetary_plan.destination_asset,
            iroha_data_model::asset::AssetId::new(
                stake_asset_definition_id(),
                staking_custody_account()
            )
        );
        assert_eq!(
            registration.monetary_plan.amount,
            registration.initial_stake
        );
        assert_eq!(
            registration.monetary_plan.precondition,
            iroha_data_model::nexus::PublicLaneMonetaryPreconditionV1::Registration(
                iroha_data_model::nexus::PublicLaneMonetaryRegistrationV1 {
                    activation_height: 1
                }
            )
        );
    }
}
