//! Signed paid-native producer fixture. Only route, committee and client preconditions are
//! staged in the pristine State. These tests exercise outbound locks and proof production,
//! without qualifying external-chain bootstrap or the governance that installs a route.
use super::*;
use crate::{
    smartcontracts::isi::sccp::{
        escrow,
        test_support::{ONE_XOR, SCCP_UNBONDING_DELAY_MS, exposure_client},
    },
    state::World,
    sumeragi::test_chain::{
        CertifiedTestChain, PreparedTestChainConfig, TestChainConfig, fixture_keys,
    },
};
use iroha_crypto::KeyPair;
use iroha_data_model::{
    IntoKeyValue, Registrable,
    account::{Account, AccountId},
    asset::{AssetBalancePolicy, AssetDefinition, AssetId},
    isi::{Mint, Register, RegisterPublicLaneValidator},
    nexus::PublicLaneMonetaryPlanV1,
    parameter::{
        Parameter,
        system::{SumeragiConsensusMode, SumeragiNposParameters},
    },
    sccp::{
        deployment::{SccpCommitteePinV1, SccpDeploymentV1, SccpEvmDeploymentV1},
        escrow::sccp_taira_xor_asset_definition_id,
        generation::{SccpCommitteeGenerationV1, SccpGenerationCauseV1, SccpGenerationMemberV1},
        params::SccpParametersV1,
        registry::{SccpRouteActivationV1, SccpRouteRevisionV1, SccpRouteV1},
    },
};
use iroha_model_base::{peer::PeerId, topology::LaneId};
use std::sync::Arc;

#[inline(never)]
pub(super) fn prepare_routes(
    key: &KeyPair,
    balance: u128,
    networks: &[SccpNetworkV1],
) -> (PreparedTestChainConfig, NetworkId) {
    let sender = AccountId::new(key.public_key().clone());
    let xor = sccp_taira_xor_asset_definition_id();
    let validators = fixture_keys();
    let mut staking = crate::sumeragi::test_chain::staking_fixture_policy(xor.clone());
    staking.unbonding_delay_ms = SCCP_UNBONDING_DELAY_MS;
    staking.max_slash_bps = 10_000;
    let accounts = validators
        .iter()
        .map(|key| AccountId::new(key.public_key().clone()))
        .chain([sender.clone(), staking.stake_escrow_account_id.clone()])
        .map(|id| Account::new(id).build(&sender));
    let mut world = World::with([], accounts, []);
    let params = SccpParametersV1::taira_default();
    world.sccp_parameters = mv::cell::Cell::new(Some(params));
    world.sccp_reset_nonce = mv::cell::Cell::new(Some([1; 32]));
    crate::runtime::activate_additions_for_testing(&world, "iroha.sccp.risk.v1").unwrap();
    let mut config = TestChainConfig::new(world, 1_000);
    config.genesis_key = key.clone();
    // Asset registration, minting and self-bonds all execute in signed G1. The two
    // weakest of four validators cover the two live route caps exactly.
    config.genesis_instructions.extend([
        Register::asset_definition(AssetDefinition::new(
            xor.clone(),
            "XOR",
            iroha_primitives::numeric::NumericSpec::fractional(9),
            AssetBalancePolicy::Global,
            None,
        ))
        .into(),
        Mint::asset_quantity(
            escrow::unit_quantity(balance).unwrap(),
            AssetId::of(xor.clone(), sender),
        )
        .into(),
    ]);
    let bond = escrow::unit_quantity(1_000 * ONE_XOR).unwrap();
    for key in &validators {
        let validator = AccountId::new(key.public_key().clone());
        let source = AssetId::of(xor.clone(), validator.clone());
        let target = AssetId::of(xor.clone(), staking.stake_escrow_account_id.clone());
        config
            .genesis_instructions
            .push(Mint::asset_quantity(bond.clone(), source.clone()).into());
        config.genesis_instructions.push(
            RegisterPublicLaneValidator {
                lane_id: LaneId::SINGLE,
                validator: validator.clone(),
                peer_id: PeerId::new(key.public_key().clone()),
                stake_account: validator,
                initial_stake: bond.clone(),
                metadata: iroha_model_base::metadata::Metadata::default(),
                monetary_plan: PublicLaneMonetaryPlanV1::genesis_registration(
                    source,
                    target,
                    bond.clone(),
                ),
            }
            .into(),
        );
    }
    config.validator_keys = Some(validators);
    config.consensus_mode = SumeragiConsensusMode::Npos;
    config.genesis_parameters.push(Parameter::Custom(
        SumeragiNposParameters::default().into_custom_parameter(),
    ));
    config.genesis_block_cadence_ms = 1_000.try_into().unwrap();
    let mut fees = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
    fees.fee_asset_id = sccp_taira_xor_asset_definition_id().clone();
    config
        .genesis_parameters
        .push(Parameter::Custom(fees.into_custom_parameter().unwrap()));
    crate::smartcontracts::isi::sccp::forgery::tests::replace_original_staking_parameter(
        &mut config,
        &staking,
    );
    let mut prepared = CertifiedTestChain::prepare(config).expect("original signed Global genesis");
    let original = crate::sumeragi::epoch::authenticated_genesis(prepared.genesis.block()).unwrap();
    let (epoch, scope) = original.into_parts();
    assert_eq!(scope, SumeragiRootScope::Global);
    let time = prepared.genesis.block().header().creation_time_ms;
    let keys = epoch
        .committee
        .iter()
        .map(|member| {
            member
                .validator
                .public_key()
                .try_to_bytes()
                .unwrap()
                .1
                .try_into()
                .unwrap()
        })
        .collect::<Vec<[u8; 48]>>();
    let root =
        iroha_data_model::sumeragi_finality::certified_result::committee_root(&keys).unwrap();
    let generation = SccpCommitteeGenerationV1 {
        generation: 1,
        committee_root: root,
        members: epoch
            .committee
            .iter()
            .map(|member| {
                Some(SccpGenerationMemberV1 {
                    lane_id: LaneId::SINGLE,
                    validator: AccountId::new(member.validator.public_key().clone()),
                    activation_height: 1,
                })
            })
            .collect(),
        keys,
        cause: SccpGenerationCauseV1::Genesis,
        start_height: 1,
        start_timestamp_ms: time,
        start_lc: time,
        validity_ms: params.committee_validity_ms,
        deadline_ms: time + params.committee_validity_ms,
        grace_ms: params.forgery_evidence_grace_ms,
        progress_cap_ms: params.destination_progress_cap_ms,
        liable_until_lc: time + params.committee_validity_ms + params.forgery_evidence_grace_ms,
        dest_cleared_lc: None,
        end: None,
    };
    let state = Arc::get_mut(&mut prepared.state).expect("pristine fixture is uniquely owned");
    let budget = state.ivm_execution_budget();
    let retained = RetainedSccpGeneration::admit(&generation, &budget).unwrap();
    state
        .world
        .sccp_committee_generations
        .try_with_admitted_block(|block| {
            block
                .try_insert_admitted(1, retained)
                .map(|_| ())
                .map_err(|(_, error)| error)
        })
        .unwrap();
    state.world.sccp_committee_current = mv::cell::CellInitialization::try_reserve(&budget)
        .unwrap()
        .initialize(1, None);
    state.world.sccp_liability_clock = mv::cell::CellInitialization::try_reserve(&budget)
        .unwrap()
        .initialize(time, None);
    for &network in networks {
        state
            .world
            .sccp_light_clients
            .insert(network, exposure_client(network));
        let escrow_id = escrow::escrow_account(&epoch.network_id, network).unwrap();
        let (id, account) = Account::new(escrow_id.clone())
            .build(&escrow_id)
            .into_key_value();
        state.world.accounts.insert(id, account);
        let mut route = SccpRouteV1::empty(network, escrow_id).unwrap();
        let mut revision = SccpRouteRevisionV1::staged(
            1,
            SccpDeploymentV1::Evm(SccpEvmDeploymentV1 {
                address: [if network == SccpNetworkV1::EthereumMainnet {
                    0xc0
                } else {
                    0xc1
                }; 20],
                runtime_code_hash: [0x34; 32],
            }),
            SccpCommitteePinV1 {
                generation: 1,
                committee_root: root,
                start_height: 1,
                until_ms: generation.deadline_ms,
            },
            1_000 * ONE_XOR,
            1,
        );
        revision.activation = SccpRouteActivationV1::Bidirectional;
        revision.ever_activated = true;
        route.revisions.insert(1, revision);
        state.world.sccp_routes.insert(network, route);
    }
    assert_eq!(state.view().height(), 0);
    (prepared, epoch.network_id)
}
