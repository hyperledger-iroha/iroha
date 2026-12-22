//! A genuine certified chain holding real recorded outbound SCCP messages, shared by the core
//! message producer tests and the Torii proof route tests (`iroha-core-tests` feature).
//!
//! Route/generation preconditions are installed in the existing pristine State fixture seam
//! before genesis execution. This qualifies the proof producer, not route establishment:
//! `RegisterRoute` remains fail-closed. No State writes occur after native certification.
//! Height 2 records three Ethereum messages (revision 1, nonces 0-2), height 3 a fourth (nonce 3)
//! and a `Log` that makes the `branch` variant an alternate certified block with the same history.
use super::*;
use crate::{
    smartcontracts::isi::sccp::{
        escrow,
        generation_record::RetainedSccpGeneration,
        test_support::{ONE_XOR, outbound_record},
    },
    state::World,
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    IntoKeyValue, Registrable,
    account::{Account, AccountId},
    asset::{Asset, AssetBalancePolicy, AssetDefinition, AssetId},
    block::consensus::SumeragiRootScope,
    isi::InstructionBox,
    parameter::{
        Parameter,
        system::{SumeragiConsensusMode, SumeragiNposParameters},
    },
    sccp::{
        deployment::{SccpCommitteePinV1, SccpDeploymentV1, SccpEvmDeploymentV1},
        escrow::sccp_taira_xor_asset_definition_id,
        generation::{SccpCommitteeGenerationV1, SccpGenerationCauseV1},
        params::SccpParametersV1,
        registry::{SccpRouteActivationV1, SccpRouteRevisionV1, SccpRouteV1},
    },
    transaction::{FeePaymentIntent, SignedTransaction, TransactionBuilder},
};
use std::sync::Arc;

/// The fixture's only route network.
pub const ETH: SccpNetworkV1 = SccpNetworkV1::EthereumMainnet;

/// Certify the original (or, with `branch`, the alternate) chain described in the module docs.
#[inline(never)]
pub fn message_chain(branch: bool) -> Box<CertifiedTestChain> {
    let key = KeyPair::from_seed(vec![0xce; 32], Algorithm::Ed25519);
    let sender = AccountId::new(key.public_key().clone());
    let xor = sccp_taira_xor_asset_definition_id();
    let definition = AssetDefinition::new(
        xor.clone(),
        "XOR",
        iroha_primitives::numeric::NumericSpec::fractional(9),
        AssetBalancePolicy::Global,
        None,
    )
    .build(&sender);
    let mut world = World::with_assets(
        [],
        [Account::new(sender.clone()).build(&sender)],
        [definition],
        [Asset::new(
            AssetId::of(xor, sender.clone()),
            escrow::xor_quantity(100 * ONE_XOR).unwrap(),
        )],
        [],
    );
    let params = SccpParametersV1::taira_default();
    world.sccp_parameters = mv::cell::Cell::new(Some(params));
    world.sccp_reset_nonce = mv::cell::Cell::new(Some([1; 32]));
    let mut config = TestChainConfig::new(world, 1_000);
    config.genesis_key = key.clone();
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
    let mut staking = crate::sumeragi::test_chain::staking_fixture_policy(
        sccp_taira_xor_asset_definition_id().clone(),
    );
    staking.unbonding_delay_ms =
        crate::smartcontracts::isi::sccp::test_support::SCCP_UNBONDING_DELAY_MS;
    staking.max_slash_bps = 10_000;
    crate::sumeragi::test_chain::replace_original_staking_parameter(&mut config, &staking);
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
        members: vec![None; keys.len()],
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
    let escrow_id = escrow::escrow_account(&epoch.network_id, ETH).unwrap();
    let (id, account) = Account::new(escrow_id.clone())
        .build(&escrow_id)
        .into_key_value();
    state.world.accounts.insert(id, account);
    let mut route = SccpRouteV1::empty(ETH, escrow_id).unwrap();
    let mut revision = SccpRouteRevisionV1::staged(
        1,
        SccpDeploymentV1::Evm(SccpEvmDeploymentV1 {
            address: [0xc0; 20],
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
    state.world.sccp_routes.insert(ETH, route);
    assert_eq!(state.view().height(), 0);
    let mut chain =
        CertifiedTestChain::from_prepared(prepared).expect("execute and certify original genesis");
    let first = sign_paid_messages(
        &chain,
        &key,
        [
            outbound_record(1, [0x11; 20]).into(),
            outbound_record(2, [0x12; 20]).into(),
            outbound_record(3, [0x13; 20]).into(),
        ],
        2_000,
    );
    assert_eq!(
        chain.commit_at(2_000, vec![first]),
        [true],
        "original transaction output: {:?}",
        chain.committed(2).block().network_output_at(0)
    );
    let second = sign_paid_messages(
        &chain,
        &key,
        [
            outbound_record(4, [0x14; 20]).into(),
            iroha_data_model::isi::Log::new(
                iroha_logger::Level::INFO,
                if branch {
                    "alternate certified branch"
                } else {
                    "original certified branch"
                }
                .to_owned(),
            )
            .into(),
        ],
        3_000,
    );
    assert_eq!(
        chain.commit_at(3_000, vec![second]),
        [true],
        "original transaction output: {:?}",
        chain.committed(3).block().network_output_at(0)
    );
    for height in [2, 3] {
        let committed = chain.committed(height);
        let output = committed.block().network_output_at(0).unwrap().1;
        let fee = output
            .result
            .nexus_fee_receipt()
            .expect("signed message work pays its fee");
        assert_eq!(fee.block_height, height);
        assert_eq!(fee.fee_asset_id, sccp_taira_xor_asset_definition_id());
        assert_eq!(
            fee.debit_source,
            iroha_data_model::nexus::FeeDebitSource::Account(sender.clone())
        );
        assert_eq!(
            fee.settlement,
            iroha_data_model::block::consensus::NexusFeeSettlementV1::Burn
        );
        assert!(!fee.fee_amount.is_zero());
    }
    Box::new(chain)
}

/// Sign `instructions` from `key` with the exact quoted fee intent at `created_ms`.
pub fn sign_paid_messages(
    chain: &CertifiedTestChain,
    key: &KeyPair,
    instructions: impl IntoIterator<Item = InstructionBox>,
    created_ms: u64,
) -> SignedTransaction {
    let mut builder = TransactionBuilder::new(
        chain.network_id(),
        AccountId::new(key.public_key().clone()),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions(instructions);
    builder.set_creation_time(std::time::Duration::from_millis(created_ms));
    let draft = builder.clone().sign(key.private_key());
    let view = chain.state().view();
    let quote = crate::executor::quote_nexus_fee_admission_draft(
        view.world(),
        view.nexus(),
        view.pipeline(),
        &view.zk().gas,
        draft.payload(),
        created_ms,
        crate::smartcontracts::isi::sccp::hold::committed_time_ms(&view)
            .expect("original committed fixture time"),
        chain.height() + 1,
        Some(iroha_model_base::topology::DataSpaceId::UNIVERSAL),
    )
    .expect("the original funded sender can pay exact signed message fee bounds");
    assert!(!quote.recommended_intent.charge_limits().is_empty());
    builder
        .with_fee_payment_intent(quote.recommended_intent)
        .sign(key.private_key())
}
