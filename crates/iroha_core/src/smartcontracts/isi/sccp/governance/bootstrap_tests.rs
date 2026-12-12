//! TON bootstrap lifetime at Parliament submission, attempt creation and actual enactment.

use super::*;
use crate::smartcontracts::isi::sccp::test_support::{authority, blank_state};
use iroha_data_model::{
    block::BlockHeader,
    sccp::{
        light_client::{SccpLcInitExpectationV1, SccpLightClientParamsV1},
        params::SccpParametersV1,
    },
};
use iroha_sccp::{
    light_client::profile::TON_FRESHNESS_MARGIN_MS,
    test_support::ton::{SYNTHETIC_STAKE_HELD_FOR, SyntheticTonChainV1},
};

const SOURCE_SECONDS: u32 = 1_790_000_000;
const UNTIL_SECONDS: u32 = SOURCE_SECONDS + 65_536;
const NOW: u64 = SOURCE_SECONDS as u64 * 1_000 + 2_000;
const STALE_FROM: u64 =
    (UNTIL_SECONDS as u64 + SYNTHETIC_STAKE_HELD_FOR as u64) * 1_000 - TON_FRESHNESS_MARGIN_MS;

fn header(time_ms: u64) -> BlockHeader {
    BlockHeader::new(
        std::num::NonZeroU64::new(5).unwrap(),
        None,
        None,
        time_ms,
        0,
    )
}

fn initialization(
    tx: &StateTransaction<'_, '_>,
    network: SccpNetworkV1,
) -> SccpGovernanceProposalV1 {
    let chain = match network {
        SccpNetworkV1::TonMainnet => SyntheticTonChainV1::new([0x54; 32]),
        SccpNetworkV1::TonTestnet => SyntheticTonChainV1::testnet([0x54; 32]),
        _ => panic!("TON network required"),
    };
    let proposal = SccpGovernanceProposalV1 {
        network_id: *tx.network_id(),
        base_revisions: vec![(SccpGovernanceSubjectV1::LightClient(network), 0).into()],
        actions: vec![SccpGovernanceActionV1::InitializeLightClient(
            SccpInitializeLightClientActionV1 {
                network,
                expected: SccpLcInitExpectationV1::Absent,
                params: SccpLightClientParamsV1::defaults_for(network).unwrap(),
                bootstrap: chain.bootstrap(100, 0, SOURCE_SECONDS, UNTIL_SECONDS),
            },
        )],
    };
    proposal.validate_static(tx.network_id()).unwrap();
    proposal
}

#[test]
fn a_ton_attempt_requires_qualified_latency_inside_the_original_epoch() {
    for network in [SccpNetworkV1::TonMainnet, SccpNetworkV1::TonTestnet] {
        let state = blank_state();
        let mut block = state.block(header(NOW));
        let proposal = initialization(&block.transaction(), network);
        let mut tx = block.transaction();
        assert_eq!(
            preflight_rejection_in(tx.world(), &proposal),
            Some(PreflightRejection::TonLatencyUnavailable)
        );
        assert!(preflight_attempt(&mut tx, &proposal).is_err());
        for latency in [None, Some(0), Some(u64::MAX), Some(STALE_FROM - NOW)] {
            assert!(preflight_parliament(&mut tx, &proposal, latency).is_err());
        }
        assert!(!tx.is_execution_deferred());
        drop(tx);
        let latency = Some(STALE_FROM - NOW - 1);
        let mut tx = block.transaction();
        preflight_parliament(&mut tx, &proposal, latency).expect("fresh at the last millisecond");
        assert!(store::light_clients::get(tx.world(), &network).is_none());
        assert!(store::light_client_sets::get(tx.world(), &(network, 100)).is_none());
        drop(tx);
        drop(block);
        let mut later = state.block(header(NOW + 1));
        let mut retry = later.transaction();
        preflight_parliament(&mut retry, &proposal, latency)
            .expect_err("a retry has to open the same epoch again at the later block time");
        assert!(!retry.is_execution_deferred());
    }
}

#[test]
fn immediate_operator_effect_still_checks_actual_ton_bootstrap_freshness() {
    let network = SccpNetworkV1::TonTestnet;
    for time in [STALE_FROM - 1, STALE_FROM] {
        let state = blank_state();
        let mut block = state.block(header(time));
        let mut tx = block.transaction();
        store::parameters::set(&mut tx, Some(SccpParametersV1::taira_default()));
        escrow::create_route_escrows(&mut tx).unwrap();
        let proposal = initialization(&tx, network);
        preflight_parliament(&mut tx, &proposal, None)
            .expect_err("no qualified Parliament latency");
        let effect = enact_as_operator(&mut tx, &authority(31), &proposal);
        if time < STALE_FROM {
            effect.expect("immediate effect has no Parliament wait");
        } else {
            effect.expect_err("stale at the actual block");
        }
        assert_eq!(
            store::light_clients::get(tx.world(), &network).is_some(),
            time < STALE_FROM
        );
        assert!(!tx.is_execution_deferred());
    }
}
