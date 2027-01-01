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
fn progress_and_client_changes_are_separate_effects_on_the_same_client() {
    progress_stays_apart_from_client_changes(SccpNetworkV1::TonMainnet, SccpNetworkV1::TonMainnet);
    // The KUSD route has no client of its own. It reads the one of TON testnet.
    progress_stays_apart_from_client_changes(
        SccpNetworkV1::TonTestnetKusd,
        SccpNetworkV1::TonTestnet,
    );
}

fn progress_stays_apart_from_client_changes(route: SccpNetworkV1, chain: SccpNetworkV1) {
    use iroha_data_model::sccp::governance::{
        SccpActivateLightClientProfileActionV1, SccpAttestDeploymentProgressActionV1,
        SccpDeploymentProgressV1,
    };
    let state = blank_state();
    let mut block = state.block(header(NOW));
    let mut tx = block.transaction();
    store::parameters::set(&mut tx, Some(SccpParametersV1::taira_default()));
    let mut replacement = initialization(&tx, chain).actions.remove(0);
    let SccpGovernanceActionV1::InitializeLightClient(init) = &mut replacement else {
        unreachable!();
    };
    init.expected = SccpLcInitExpectationV1::Unusable;
    let activation = |network| {
        SccpGovernanceActionV1::ActivateLightClientProfile(SccpActivateLightClientProfileActionV1 {
            network,
            version: 2,
            profile_hash: [3; 32],
        })
    };
    let id = *tx.network_id();
    let proposal = |actions| {
        let mut p = SccpGovernanceProposalV1 {
            network_id: id,
            base_revisions: Vec::new(),
            actions,
        };
        p.base_revisions = p.subjects().into_iter().map(|s| (s, 0).into()).collect();
        p.validate_static(&id).unwrap();
        p
    };
    let anchor = GovernanceAnchorV1 {
        height: 1,
        position: 0,
        timestamp_ms: NOW,
    };
    for at in [
        SccpDeploymentProgressV1::Frozen,
        SccpDeploymentProgressV1::Generation {
            generation: 2,
            committee_root: [4; 32],
        },
    ] {
        let attest = SccpGovernanceActionV1::AttestSccpDeploymentProgress(
            SccpAttestDeploymentProgressActionV1 {
                network: route,
                revision: 1,
                at,
            },
        );
        for change in [&replacement, &activation(chain)] {
            for actions in [
                vec![attest.clone(), change.clone()],
                vec![change.clone(), attest.clone()],
            ] {
                let p = proposal(actions);
                assert_eq!(
                    preflight_rejection_in(tx.world(), &p),
                    Some(PreflightRejection::MixedClientProgress)
                );
                for result in [
                    preflight_attempt(&mut tx, &p),
                    enact_as_operator(&mut tx, &authority(31), &p),
                    enact(&mut tx, [1; 32], [2; 32], anchor, &p),
                ] {
                    let error = result.expect_err("cannot attest across a client change");
                    assert!(error.to_string().contains("same light client"), "{error}");
                }
            }
        }
        let unrelated = proposal(vec![attest, activation(SccpNetworkV1::EthereumMainnet)]);
        preflight_attempt(&mut tx, &unrelated).expect("different networks are independent");
    }
    assert!(store::light_clients::get(tx.world(), &chain).is_none());
    assert_eq!(
        store::governance_revision(tx.world(), &SccpGovernanceSubjectV1::LightClient(chain)),
        0
    );
    assert!(!tx.is_execution_deferred());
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
        crate::smartcontracts::isi::sccp::test_support::initialize_route_escrows(&state);
        let mut block = state.block(header(time));
        let mut tx = block.transaction();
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
